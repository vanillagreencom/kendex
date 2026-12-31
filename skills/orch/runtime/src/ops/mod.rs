//! The domain operations over the workflow records. Each is one transition
//! performed under the record's lock through the write check: the result a
//! caller gets is derived from the state the write committed, never from a
//! later unlocked read.
//!
//! A transition reads typed views of the document and writes it back as a
//! patch: the keys the writer of the same transition writes, deletes or
//! appends, and nothing else. An operation that starts an external effect
//! persists its intent (operation, target, owner) in the same transition and
//! reports how far the effect got as agent-runtime's `Outcome`. One intent per
//! target may be open: a repeated request of the same operation reconciles it,
//! another operation on the target refuses. A transition never runs the effect
//! itself: it returns the persisted intent as [`Effect::Persisted`], the
//! `effects` module runs the effect against the host and records what it
//! observed through `record-outcome`, and a reconciliation re-observes an open
//! intent the same way.
//!
//! The transitions are grouped by the record they move: `item` (rounds,
//! validation admission, accepted results, verification), `lane` (launch,
//! adoption, close, phases and the lane outcome arms) and `controller`
//! (succession and its outcome arms). This module holds the request and report
//! envelopes, the dispatch, the intent contract every effect operation shares
//! and the `record-outcome` frame that closes an intent.

pub mod accept;
pub mod accounts;
pub(crate) mod admission;
pub mod approve;
pub mod artifact;
pub mod boxes;
pub mod copilot_wait;
pub mod cycle;
mod item;
pub(crate) mod lane;
pub mod lane_model;
pub mod mail;
mod occupancy;
pub mod private;
pub mod proof;
pub mod prune;
pub mod push;
pub mod qa;
pub mod queue_watch;
// The named record writes and the modules that own their fields.
mod findings;
mod ledger;
mod progress;
pub mod records;
pub mod review_artifact;
mod reviewers;
pub mod store;
pub mod successor;
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows' shared store entry point"
)]
mod testing;
pub mod tier;
pub mod validate;
pub mod verify_pr;
pub mod verify_review;
pub mod wake;
pub mod wall;

pub use accept::{SummaryPost, accept};
pub use admission::{AdmitPaths, Clis, ItemRead, PathsAdmitted, ReadFailure, ScopeRange};
pub use item::{
    AcceptResult, Attempt, BeginRound, EndSource, HandoffRecorded, HandoffResumed, OpenRun,
    ReconcileRound, RecordHandoff, RecordValidationAdmission, RecordVerification, Relaunch,
    ResultAccepted, ResumeHandoff, RoundBegun, RoundKind, RoundReconciled, RunCause, RunReconciled,
    RunState, ValidationAdmitted, Verdict, VerificationRecorded, VerifyHead,
};
pub use item::{PruneRound, RoundField, RoundPruned, prune_round};
// The stop's bounded wait reads the job by the item transitions' one identity
// reader.
pub(crate) use item::{job_ended, run_id_of};
pub use lane::{
    CloseIdentity, CloseLane, CloseMode, CloseOwnedResources, CloseRequested, Delivery, Ended,
    LaneJoined, LaneLaunched, LaneParked, LaneReleased, LaneReserved, LaunchLane, NoLanding,
    OwedPark, ParkLane, ParkWait, PhaseRecorded, RecordPhase, ReleaseLane, ReserveLane, Terminal,
    identity_fills, lane_moved,
};
pub use lane::{
    LaneDischarged, LaneObligation, LaneObligationRecord, LaneOutcome, RecordLaneProgress,
    WORKTREE_KEPT, WORKTREE_MAIL_KEPT,
};
pub(crate) use occupancy::CLOUD_KIND;
pub use occupancy::{Charge, ChargeReason, ChargeSource, Host, Occupancy};
pub use verify_pr::{PrVerified, VerifyPr};
pub use verify_review::{ReviewVerified, VerifyReview};

use agent_runtime::intent::Reconciled;
use agent_runtime::record::{self, Document, Locking};
use std::path::Path;

use lane::IntentTarget;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::{self, Kind, Lane, Snapshot};
use crate::watch::tracker::linear_identifier;
use crate::watch::verifying::{ReadingKey, reading_key};
use crate::watch::{claim, program};
use agent_runtime::confine::CopilotLaunch;
use agent_runtime::controller::ControllerAdopted;
use agent_runtime::controller::transition::{
    self as controller, ControllerStarted, RequestTransfer, StartController, StopController,
    StopRequested, TransferRequested,
};
use agent_runtime::intent::EffectOp;
use agent_runtime::intent::Intent;
use agent_runtime::journal::Effect;
use agent_runtime::journal::{
    self, ClaimIntent, Env, IntentClaimed, OutcomeWritten, ProgressRecorded, RecordOutcome,
    RecordProgress,
};

/// One operation request, tagged by `op`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    LaunchLane(Box<LaunchLane>),
    BeginRound(BeginRound),
    RecordValidationAdmission(RecordValidationAdmission),
    RequestTransfer(Box<RequestTransfer>),
    StartController(Box<StartController>),
    StopController(StopController),
    /// Take an open intent's owner lease: the detached job's first act.
    ClaimIntent(ClaimIntent),
    AcceptResult(AcceptResult),
    RecordVerification(RecordVerification),
    /// Read GitHub for a pinned head, then record; the `verify` module runs
    /// it, since the reads come before the one transition it makes.
    VerifyHead(VerifyHead),
    /// Read a pull request's current head, then verify it over the pinned
    /// evidence `verify-head` reads, under the pull request's event rule
    /// (`verify::selection`, step 2); `ops::verify_pr` runs it, since the
    /// reads come before the one transition it makes.
    VerifyPr(VerifyPr),
    /// Read a pull request's review state, make the one request its
    /// head owes, then record; `ops::verify_review` runs it, since the
    /// reads and the request come before its writes.
    VerifyReview(VerifyReview),
    ApproveHead(approve::ApproveHead),
    /// End one lane through its record, its host and its tracker;
    /// `effects::close` runs it, since its reads and its provider calls
    /// come before the close transition it makes.
    CloseLane(Box<CloseLane>),
    ReconcileRound(ReconcileRound),
    RecordHandoff(Box<RecordHandoff>),
    ResumeHandoff(ResumeHandoff),
    CloseOwnedResources(Box<CloseOwnedResources>),
    ParkLane(ParkLane),
    ReserveLane(ReserveLane),
    ReleaseLane(ReleaseLane),
    RecordOutcome(Box<RecordOutcome>),
    RecordPhase(RecordPhase),
    /// An effect's phase and obligation set, written before the wait that
    /// follows.
    RecordProgress(Box<RecordProgress>),
    RecordLaneProgress(Box<RecordLaneProgress>),
    /// A directive's send receipt onto the lane.
    RecordDirectiveSend(mail::RecordDirectiveSend),
    /// The lanes' walls as the observation duty read them this pass.
    RecordWallPauses(wall::RecordWallPauses),
    /// The admission judgement of a candidate's paths against the fleet's
    /// holders, under the launch lock.
    AdmitPaths(Box<AdmitPaths>),
    /// The retention duty's judged records leaving the fleet state.
    PruneRecords(prune::PruneRecords),
    /// The validation run's steps, tagged by `step`: built and applied in
    /// process by the validation start alone, so the command refuses one
    /// sent as a request.
    #[serde(skip_deserializing)]
    Validate(validate::Validate),
    /// The queue wait's memory, replaced whole on the item before its next
    /// poll.
    RecordQueueWatch(queue_watch::RecordQueueWatch),
    /// Push the item's worktree and reconcile its recorded commits; the
    /// `push` module runs it, since the push comes between its writes.
    RecordPush(push::RecordPush),
    /// The round's Cargo prune; `item::prune_round` runs it, since the
    /// cleanup comes between its record's writes.
    PruneRound(PruneRound),
    /// The review's QA routing; the `qa` module runs it, since the diff
    /// reads come before its write.
    RecordQaDecision(qa::RecordQaDecision),
    /// A fleet lane's model recovery; `effects::lane_model` runs it, since
    /// its claim comes before the job it starts and the job's marks.
    RecoverLaneModel(Box<lane_model::RecoverLaneModel>),
    /// A hosted lane's predecessor stop; `effects::lane_model` runs it,
    /// since its stop comes before the failure it keeps.
    StopModelPredecessor(Box<lane_model::StopModelPredecessor>),
}

impl Request {
    pub fn name(&self) -> &'static str {
        match self {
            Request::LaunchLane(_) => "launch-lane",
            Request::ParkLane(_) => "park-lane",
            Request::ReserveLane(_) => "reserve-lane",
            Request::ReleaseLane(_) => "release-lane",
            Request::BeginRound(_) => "begin-round",
            Request::RecordValidationAdmission(_) => "record-validation-admission",
            Request::RequestTransfer(_) => "request-transfer",
            Request::StartController(_) => "start-controller",
            Request::StopController(_) => "stop-controller",
            Request::ClaimIntent(_) => "claim-intent",
            Request::AcceptResult(_) => "accept-result",
            Request::RecordVerification(_) => "record-verification",
            Request::VerifyHead(_) => "verify-head",
            Request::VerifyPr(_) => "verify-pr",
            Request::VerifyReview(_) => "verify-review",
            Request::ApproveHead(_) => "approve-head",
            Request::CloseLane(_) => "close-lane",
            Request::ReconcileRound(_) => "reconcile-round",
            Request::RecordHandoff(_) => "record-handoff",
            Request::ResumeHandoff(_) => "resume-handoff",
            Request::CloseOwnedResources(_) => "close-owned-resources",
            Request::RecordOutcome(_) => "record-outcome",
            Request::RecordPhase(_) => "record-phase",
            Request::RecordProgress(_) => "record-progress",
            Request::RecordLaneProgress(_) => "record-lane-progress",
            Request::RecordDirectiveSend(_) => "record-directive-send",
            Request::RecordWallPauses(_) => "record-wall-pauses",
            Request::AdmitPaths(_) => "admit-paths",
            Request::PruneRecords(_) => "prune-records",
            Request::Validate(_) => "validate",
            Request::RecordQueueWatch(_) => "record-queue-watch",
            Request::RecordPush(_) => "record-push",
            Request::PruneRound(_) => "prune-round",
            Request::RecordQaDecision(_) => "record-qa-decision",
            Request::RecoverLaneModel(_) => "recover-lane-model",
            Request::StopModelPredecessor(_) => "stop-model-predecessor",
        }
    }

    /// The state file the operation transitions.
    pub fn kind(&self) -> Kind {
        match self {
            Request::BeginRound(_)
            | Request::RecordValidationAdmission(_)
            | Request::AcceptResult(_)
            | Request::RecordVerification(_)
            | Request::VerifyHead(_)
            | Request::VerifyPr(_)
            | Request::VerifyReview(_)
            | Request::ApproveHead(_)
            | Request::ReconcileRound(_)
            | Request::RecordHandoff(_)
            | Request::ResumeHandoff(_)
            | Request::Validate(_)
            | Request::RecordQueueWatch(_)
            | Request::RecordPush(_)
            | Request::PruneRound(_)
            | Request::RecordQaDecision(_)
            | Request::StopModelPredecessor(_) => Kind::Item,
            Request::LaunchLane(_)
            | Request::CloseLane(_)
            | Request::RequestTransfer(_)
            | Request::StartController(_)
            | Request::StopController(_)
            | Request::ClaimIntent(_)
            | Request::CloseOwnedResources(_)
            | Request::ParkLane(_)
            | Request::ReserveLane(_)
            | Request::ReleaseLane(_)
            | Request::RecordOutcome(_)
            | Request::RecordPhase(_)
            | Request::RecordProgress(_)
            | Request::RecordLaneProgress(_)
            | Request::RecordDirectiveSend(_)
            | Request::RecordWallPauses(_)
            | Request::AdmitPaths(_)
            | Request::PruneRecords(_)
            | Request::RecoverLaneModel(_) => Kind::Fleet,
        }
    }
}

/// An outcome written onto its intent and the record it moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutcomeRecorded {
    pub intent: Intent,
    /// False when the same outcome was already recorded.
    pub recorded_now: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Box<Lane>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// Set when the outcome closed the intent without moving its target,
    /// because the target's record had moved under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciled: Option<Reconciled>,
}

/// What orch's arm moved on its target's record: the lane as written, or
/// the controller record's generation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TargetMoved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Box<Lane>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

impl OutcomeRecorded {
    /// The dispatcher's report of the journal's outcome write.
    pub fn of(written: OutcomeWritten) -> Result<OutcomeRecorded> {
        let moved: TargetMoved = serde_json::from_value(Value::Object(written.target))?;
        Ok(OutcomeRecorded {
            intent: written.intent,
            recorded_now: written.recorded_now,
            lane: moved.lane,
            generation: moved.generation,
            reconciled: written.reconciled,
        })
    }
}

/// The command's reply to the journal's outcome write.
pub fn outcome_applied(written: OutcomeWritten) -> Result<Applied> {
    Ok(Applied {
        kind: Kind::Fleet,
        report: Report::RecordOutcome(Box::new(OutcomeRecorded::of(written)?)),
    })
}

/// The command's reply to an adoption.
pub fn adoption_applied(adopted: ControllerAdopted) -> Applied {
    Applied {
        kind: Kind::Fleet,
        report: Report::AdoptController(Box::new(adopted)),
    }
}

/// The typed result of one committed transition, tagged like its request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Report {
    LaunchLane(Box<LaneLaunched>),
    /// A `launch-lane` request joined to a running lane.
    Joined(Box<LaneJoined>),
    BeginRound(RoundBegun),
    RecordValidationAdmission(ValidationAdmitted),
    RequestTransfer(Box<TransferRequested>),
    StartController(Box<ControllerStarted>),
    AdoptController(Box<ControllerAdopted>),
    StopController(Box<StopRequested>),
    ClaimIntent(Box<IntentClaimed>),
    AcceptResult(ResultAccepted),
    RecordVerification(VerificationRecorded),
    ReconcileRound(RoundReconciled),
    RecordHandoff(HandoffRecorded),
    ResumeHandoff(HandoffResumed),
    CloseOwnedResources(Box<CloseRequested>),
    ParkLane(Box<LaneParked>),
    ReserveLane(Box<LaneReserved>),
    ReleaseLane(Box<LaneReleased>),
    RecordOutcome(Box<OutcomeRecorded>),
    RecordPhase(Box<PhaseRecorded>),
    RecordProgress(Box<ProgressRecorded>),
    RecordLaneProgress(Box<ProgressRecorded>),
    RecordDirectiveSend(mail::DirectiveSendRecorded),
    RecordWallPauses(wall::WallPausesRecorded),
    AdmitPaths(Box<PathsAdmitted>),
    PruneRecords(prune::RecordsPruned),
    /// The validation run's step reports, tagged by `step`.
    Validate(Box<validate::Validated>),
    RecordQueueWatch(queue_watch::QueueWatchRecorded),
    RecoverLaneModel(Box<lane_model::RecoveryRecorded>),
    StopModelPredecessor(Box<lane_model::StopFailureRecorded>),
}

/// What `apply` returns: the report of the transition the write committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub kind: Kind,
    pub report: Report,
}

/// Apply one request to the state file at `path`: read, transition the
/// document, write through the write check, report. A refused write reports
/// nothing. A request that judges live processes beside the record (a lane
/// launch, adoption or close) needs the host's facts and goes through
/// [`apply_on`]; here it refuses `op-not-transition`.
pub fn apply(path: &Path, request: &Request, env: &Env, locking: Locking) -> Result<Applied> {
    apply_host(path, request, env, locking, None)
}

/// [`apply`] with the host facts a fleet transition judges live processes
/// against: the lane cap, the claim store and the identity reads. The reads
/// happen between the snapshot and the write, and the write check requires
/// the record the transition judged, so the count and the row it admits
/// commit together.
pub fn apply_on(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    host: &Host,
) -> Result<Applied> {
    apply_host(path, request, env, locking, Some(host))
}

/// The manual relaunch reads this before it can close the previous lane.
/// The capability stays in this process until the launch transition.
pub fn preflight_local_copilot(
    path: &Path,
    request: &Request,
    settings: &Settings,
) -> Result<Option<CopilotLaunch>> {
    match request {
        Request::LaunchLane(launch) if launch.local_copilot() => {
            let copilot = read_copilot_launch(launch, settings)?;
            let fleet = loaded(path)?.into_fleet(path)?;
            let lane = fleet
                .lanes
                .iter()
                .find(|lane| lane.item == launch.item)
                .ok_or_else(|| Error::LaneMissing {
                    item: launch.item.clone(),
                })?;
            launch.judged_read_only(Some(lane), Some(&copilot))?;
            Ok(Some(copilot))
        }
        _ => Ok(None),
    }
}

fn read_copilot_launch(launch: &LaunchLane, settings: &Settings) -> Result<CopilotLaunch> {
    lane::check_launch_fields(launch)?;
    let copilot = crate::ready::copilot_launch(settings, Some(launch))?;
    crate::ready::admit_launch(launch, settings, Some(&copilot))?;
    Ok(copilot)
}

/// Apply the replacement using the preflight that authorized its close.
pub fn apply_preflighted_launch(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    host: &Host,
    copilot: &CopilotLaunch,
) -> Result<Applied> {
    apply_request_with_launch(
        path,
        request,
        env,
        locking,
        (Some(host), Some(copilot)),
        &|| {},
        |doc| item_transition(path, doc, request, env),
    )
}

fn apply_host(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    host: Option<&Host>,
) -> Result<Applied> {
    apply_interleaved(path, request, env, locking, host, &|| {})
}

/// [`apply_host`] with `between` run after the transition and before the
/// store on each attempt: the seam a test uses to land another writer's
/// commit in the gap. Production passes a no-op.
fn apply_interleaved(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    host: Option<&Host>,
    between: &dyn Fn(),
) -> Result<Applied> {
    apply_request(path, request, env, locking, host, between, |doc| {
        item_transition(path, doc, request, env)
    })
}

fn apply_request(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    host: Option<&Host>,
    between: &dyn Fn(),
    transition_item: impl Fn(&mut Document) -> Result<Report>,
) -> Result<Applied> {
    apply_request_with_launch(
        path,
        request,
        env,
        locking,
        (host, None),
        between,
        transition_item,
    )
}

/// An open launch can be reported from the same snapshot that proved it
/// open, even when today's executable cannot answer its capability probe.
#[allow(
    clippy::disallowed_methods,
    reason = "a local Copilot replay checks its exact launch intent under the same fleet launch lock and store compare as an admission"
)]
fn replay_copilot_launch(
    path: &Path,
    launch: &LaunchLane,
    env: &Env,
    locking: Locking,
    host: &Host,
) -> Result<Option<Applied>> {
    record::locked(&occupancy::launch_lock_base(path), locking, || {
        require_current_watch(path)?;
        record::reread(
            || {
                journal::commit(path, locking, &|| {}, |doc| {
                    state::queue_read(path, doc)?;
                    let intents = journal::intents(path, doc)?;
                    if journal::open_intent(&intents, EffectOp::LaunchSession, &launch.item)?
                        .is_none()
                    {
                        return Ok(None);
                    }
                    let report = lane::launch_lane(path, doc, launch, env, host, None)?;
                    Ok(Some(Applied {
                        kind: Kind::Fleet,
                        report,
                    }))
                })
            },
            Error::key,
        )
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the journal's one store write of every request and of a refused relaunch's capacity wait, and the lane and path admissions' fleet launch lock, held around those writes"
)]
fn apply_request_with_launch(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    launch_inputs: (Option<&Host>, Option<&CopilotLaunch>),
    between: &dyn Fn(),
    transition_item: impl Fn(&mut Document) -> Result<Report>,
) -> Result<Applied> {
    let kind = target_kind(path, request)?;
    let (host, prepared_copilot) = launch_inputs;
    // Keep the CLI's help process and wrapper trial outside the launch
    // lock. The transition records the same program and capability the
    // effect will use, including for a read-only lane.
    let copilot = if let (Request::LaunchLane(launch), Some(host), None) =
        (request, host, prepared_copilot)
        && launch.local_copilot()
        && let Some(settings) = host.accounts
    {
        if let Some(applied) = replay_copilot_launch(path, launch, env, locking, host)? {
            return Ok(applied);
        }
        match read_copilot_launch(launch, settings) {
            Ok(copilot) => Some(copilot),
            Err(error) => {
                return replay_copilot_launch(path, launch, env, locking, host)?.ok_or(error);
            }
        }
    } else {
        None
    };
    let copilot = prepared_copilot.or(copilot.as_ref());
    let transition = || -> Result<Result<Applied>> {
        let joined = std::cell::Cell::new(false);
        let applied = journal::commit_with_handoff(path, locking, between, |doc| match kind {
            Kind::Item => transition_item(doc).map(|report| (Ok(report), None)),
            Kind::Fleet => {
                state::queue_read(path, doc)?;
                let report = match (request, host, copilot) {
                    (Request::LaunchLane(r), Some(host), Some(copilot)) => {
                        lane::launch_lane(path, doc, r, env, host, Some(copilot))
                    }
                    _ => fleet_transition(path, doc, request, env, host),
                };
                let report = match report {
                    Err(refusal @ Error::LaunchOverlap { .. })
                        if matches!(request, Request::AdmitPaths(_)) =>
                    {
                        // The ask must commit under the launch lock before
                        // the caller sees the refusal.
                        return Ok((Err(refusal), None));
                    }
                    report => report?,
                };
                joined.set(matches!(report, Report::Joined(_)));
                let handoff = match (request, &report) {
                    (Request::RequestTransfer(request), Report::RequestTransfer(transfer))
                        if matches!(transfer.effect, Effect::Persisted { .. }) =>
                    {
                        successor::prepare_recovery_handoff(
                            path,
                            request,
                            transfer,
                            env,
                            host.and_then(|host| host.accounts),
                        )?
                    }
                    _ => None,
                };
                Ok((Ok(report), handoff))
            }
        })
        .map(|result| result.map(|report| Applied { kind, report }));
        // A join already sent its directive. Keep even a store refusal
        // terminal for that attempt, so a reread cannot send it again.
        if joined.get() {
            Ok(applied.and_then(std::convert::identity))
        } else {
            applied
        }
    };
    let rejudge = match request {
        // The journal's progress and outcome receipts can yield to a new
        // owner only when the writer supplied the owner it acted under.
        Request::RecordProgress(r) => r.while_owner.is_some(),
        Request::RecordLaneProgress(r) => r.while_owner.is_some(),
        Request::RecordOutcome(r) => r.while_owner.is_some(),
        // A hosted launch admits its intent before the job starts provider
        // setup. A fleet write here can rejudge admission alone.
        Request::LaunchLane(r) => r.hosted(),
        // Settlements belong to an earlier owed send. The sender also reads
        // the lane's delivery route before it records a new send as owed.
        Request::RecordDirectiveSend(_) => false,
        // These record observations supplied by the caller. Reapplying can
        // overwrite a receipt or observation the caller never saw.
        Request::RecordPhase(_)
        | Request::RecordVerification(_)
        | Request::RecordWallPauses(_)
        | Request::RecordQueueWatch(_)
        | Request::CloseOwnedResources(_)
        | Request::ParkLane(_) => false,
        // A superseding write or a resume can act on a handoff the caller
        // read before the transition. A replacement needs its own decision.
        Request::RecordHandoff(_) | Request::ResumeHandoff(_) => false,
        // Retention archives before it commits. A fresh snapshot may carry
        // old log rows outside that archive, so the next pass must replan.
        Request::PruneRecords(_) => false,
        // The effects for these requests own their writes.
        Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::CloseLane(_)
        | Request::RecordPush(_)
        | Request::PruneRound(_)
        | Request::RecordQaDecision(_) => false,
        // These judge the record they commit against. Effects, if any,
        // follow the store. Path admission checks holders without joining.
        Request::BeginRound(_)
        | Request::RecordValidationAdmission(_)
        | Request::RequestTransfer(_)
        | Request::StartController(_)
        | Request::StopController(_)
        | Request::ClaimIntent(_)
        | Request::AcceptResult(_)
        | Request::ReconcileRound(_)
        | Request::ReserveLane(_)
        | Request::ReleaseLane(_)
        | Request::AdmitPaths(_)
        | Request::RecoverLaneModel(_)
        | Request::StopModelPredecessor(_) => true,
        // An already closed or marked stage keeps the first result.
        Request::Validate(step) => match step {
            validate::Validate::Settle(_)
            | validate::Validate::Start(_)
            | validate::Validate::Launch(_)
            | validate::Validate::End(_)
            | validate::Validate::Mark(_)
            | validate::Validate::Stop(_)
            | validate::Validate::Refuse(_) => true,
        },
    };
    let commit = || {
        if rejudge {
            record::reread(transition, Error::key)?
        } else {
            transition()?
        }
    };
    if matches!(request, Request::LaunchLane(_) | Request::AdmitPaths(_)) {
        // A lane admission, and the path admission that judges against the
        // same holders, run under the fleet launch lock (`flock` on
        // `<fleet>.launch.lock`) from before the snapshot read through the
        // committed row, so two contenders on one path are judged one after
        // the other; the state file's own lock is taken inside, by the write.
        return record::locked(&occupancy::launch_lock_base(path), locking, || {
            require_current_watch(path)?;
            let applied = commit();
            if let (Request::LaunchLane(r), Err(refusal)) = (request, &applied)
                && lane::held_for_capacity(refusal)
            {
                // The refusal is the caller's answer whatever this write
                // answers: a wait that did not land stays lane time, and the
                // next refusal stamps it.
                let _unrecorded = record::reread(
                    || {
                        journal::commit(path, locking, &|| {}, |doc| {
                            lane::hold_for_capacity(path, doc, &r.item, &env.iso())
                        })
                    },
                    Error::key,
                );
            }
            applied
        });
    }
    commit()
}

/// A live predecessor can still narrow a hold with its own record format.
/// Compare the claim while the lock excludes its publication write.
fn require_current_watch(path: &Path) -> Result<()> {
    let paths = claim::Paths::of(path)?;
    let Some(standing) = claim::read(&paths)? else {
        return Ok(());
    };
    match claim::read_live(&standing) {
        agent_runtime::reading::Reading::Gone => return Ok(()),
        agent_runtime::reading::Reading::Unreadable { cause } => {
            return Err(crate::error::WatchError::ClaimUnreadable {
                path: paths.pid,
                pid: standing.pid,
                cause: cause.to_owned(),
            }
            .into());
        }
        agent_runtime::reading::Reading::Live(_) => {}
    }
    let exe = std::env::current_exe()
        .map_err(|error| agent_runtime::Error::io("exe", path.to_path_buf(), error))?;
    let (Some(writer), Some(watch)) = (
        program::key_of(&exe),
        program::key_of(Path::new(&standing.script)),
    ) else {
        return Err(agent_runtime::Error::refused(
            "fleet-watch-version-unreadable",
            &[
                ("pid", &standing.pid.to_string()),
                ("route", "watch-replace-or-stop"),
            ],
        )
        .into());
    };
    if writer != watch {
        return Err(agent_runtime::Error::refused(
            "fleet-watch-version-mismatch",
            &[
                ("pid", &standing.pid.to_string()),
                ("watch", watch),
                ("writer", writer),
                ("route", "watch-replace-or-stop"),
            ],
        )
        .into());
    }
    Ok(())
}

pub(crate) fn admit_launch_key(item: &str, tracker: Option<&str>) -> Result<()> {
    if tracker.is_none()
        && !linear_identifier(item)
        && !item.starts_with("issue-")
        && !reading_key(item).is_ok_and(|(key, _)| match key {
            ReadingKey::Linear(item) => linear_identifier(item),
            ReadingKey::GitHub(_) => true,
        })
    {
        return Err(agent_runtime::Error::refused(
            "launch-item-key-invalid",
            &[
                ("item", item),
                ("accepted", "TEAM-N, issue-*, or verify-ITEM-box-N"),
            ],
        )
        .into());
    }
    Ok(())
}

/// What the settings admit for a fresh request before its write: the
/// programs its duty needs ([`crate::ready`]), the keys its effect reads
/// ([`judge_effect_settings`]), and the hand-over's own admission.
pub fn admit(request: &Request, settings: &Settings) -> Result<()> {
    let duty = match request {
        Request::LaunchLane(r) => {
            admit_launch_key(&r.item, r.tracker.as_deref())?;
            // A local Copilot admission passes the CLI read straight to
            // its launch transition; all other launches keep their duty check here.
            if !r.local_copilot() {
                crate::ready::admit_launch(r, settings, None)?;
            }
            None
        }
        Request::StartController(_) => Some(crate::ready::Duty::Controller),
        Request::RequestTransfer(_) | Request::StopController(_) => Some(crate::ready::Duty::Job),
        Request::PruneRound(_) => Some(crate::ready::Duty::Prune),
        _ => None,
    };
    if let Some(duty) = duty {
        crate::ready::admit(duty, settings)?;
    }
    judge_effect_settings(request, settings)?;
    match request {
        Request::RequestTransfer(r) => controller::admit_transfer(r, &settings.controller)?,
        Request::StartController(r) => controller::admit_start(r)?,
        _ => {}
    }
    Ok(())
}

/// The keys a request's effect reads, judged before its intent persists, so
/// no intent stands under a value its effect would refuse: a lane effect's
/// bounds, posture and harness programs; a lane launch's output mode; a lane
/// close's grace. A controller request's keys are the hand-over's own list,
/// which its job judges again before the claim. A request with no effect
/// reads none of them.
pub fn judge_effect_settings(request: &Request, settings: &Settings) -> Result<()> {
    let effect = || -> Result<()> {
        settings.engine.verify.get()?;
        settings.close_grace.get()?;
        settings.launch.permission.get()?;
        settings.engine.harness_binaries.get()?;
        Ok(())
    };
    match request {
        Request::LaunchLane(launch) => {
            effect()?;
            settings.lane_output.get()?;
            if launch.hosted() {
                settings.engine.claim.get()?;
            }
            Ok(())
        }
        Request::CloseOwnedResources(_) => effect(),
        // The claim is spent where the replacement's launch could not run:
        // every key that launch reads. The limit is judged where the claim
        // reads it, before it is taken.
        Request::RecoverLaneModel(_) => {
            effect()?;
            settings.lane_output.get()?;
            Ok(())
        }
        Request::RequestTransfer(_) | Request::StartController(_) | Request::StopController(_) => {
            crate::effects::judge_controller_settings(request, settings)
        }
        Request::CloseLane(_) | Request::StopModelPredecessor(_) => {
            settings.close_grace.get()?;
            Ok(())
        }
        Request::BeginRound(_)
        | Request::RecordValidationAdmission(_)
        | Request::ClaimIntent(_)
        | Request::AcceptResult(_)
        | Request::RecordVerification(_)
        | Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::ReconcileRound(_)
        | Request::RecordHandoff(_)
        | Request::ResumeHandoff(_)
        | Request::ParkLane(_)
        | Request::ReserveLane(_)
        | Request::ReleaseLane(_)
        | Request::RecordOutcome(_)
        | Request::RecordPhase(_)
        | Request::RecordProgress(_)
        | Request::RecordLaneProgress(_)
        | Request::RecordDirectiveSend(_)
        | Request::RecordWallPauses(_)
        | Request::AdmitPaths(_)
        | Request::PruneRecords(_)
        | Request::Validate(_)
        | Request::RecordQueueWatch(_)
        | Request::RecordPush(_)
        | Request::PruneRound(_)
        | Request::RecordQaDecision(_) => Ok(()),
    }
}

/// The precondition every operation shares: the state file at `path` is
/// the kind the request acts on, returned for the transition. It reads
/// nothing, so a caller that reads an external system before its
/// transition runs it first.
pub fn target_kind(path: &Path, request: &Request) -> Result<Kind> {
    let kind = Kind::of_path(path);
    let wanted = request.kind();
    if kind != wanted {
        return Err(Error::OpKind {
            op: request.name(),
            path: path.to_path_buf(),
            kind,
            wanted,
        });
    }
    Ok(kind)
}

/// The snapshot a transition reads: the one read of the state module's
/// reader for every request, which the compiler boundary names.
#[allow(
    clippy::disallowed_methods,
    reason = "the transitions' one read of a state file, whose snapshot the write check commits against"
)]
pub(crate) fn loaded(path: &Path) -> Result<Snapshot> {
    state::load(path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing {
            path: path.to_path_buf(),
        })
    })
}

fn kind_error(request: &Request, path: &Path, wanted: Kind) -> Error {
    Error::OpKind {
        op: request.name(),
        path: path.to_path_buf(),
        kind: request.kind(),
        wanted,
    }
}

/// The item transitions on the document. A fleet request here is the
/// invariant `apply` checks, violated; it is returned, not assumed away.
pub fn item_transition(
    path: &Path,
    doc: &mut Document,
    request: &Request,
    env: &Env,
) -> Result<Report> {
    match request {
        Request::BeginRound(r) => Ok(Report::BeginRound(item::begin_round(path, doc, r, env)?)),
        Request::RecordValidationAdmission(r) => Ok(Report::RecordValidationAdmission(
            item::record_validation_admission(path, doc, r, env)?,
        )),
        Request::AcceptResult(r) => Ok(Report::AcceptResult(item::accept_result(
            path, doc, r, env, None,
        )?)),
        Request::RecordVerification(r) => Ok(Report::RecordVerification(
            item::record_verification(path, doc, r, env)?,
        )),
        Request::RecordHandoff(r) => Ok(Report::RecordHandoff(item::record_handoff(
            path, doc, r, env,
        )?)),
        Request::ResumeHandoff(r) => Ok(Report::ResumeHandoff(item::resume_handoff(
            path, doc, r, env,
        )?)),
        Request::ReconcileRound(r) => Ok(Report::ReconcileRound(item::reconcile_round(
            path, doc, r, env,
        )?)),
        Request::Validate(r) => Ok(Report::Validate(Box::new(validate::apply(
            path, doc, r, env,
        )?))),
        Request::RecordQueueWatch(r) => Ok(Report::RecordQueueWatch(queue_watch::record(doc, r)?)),
        Request::StopModelPredecessor(r) => Ok(Report::StopModelPredecessor(Box::new(
            lane_model::record_stop_failure(doc, r, env)?,
        ))),
        Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::RecordPush(_)
        | Request::PruneRound(_)
        | Request::RecordQaDecision(_) => Err(Error::OpNotTransition { op: request.name() }),
        Request::LaunchLane(_)
        | Request::RequestTransfer(_)
        | Request::StartController(_)
        | Request::StopController(_)
        | Request::ClaimIntent(_)
        | Request::CloseOwnedResources(_)
        | Request::ParkLane(_)
        | Request::ReserveLane(_)
        | Request::ReleaseLane(_)
        | Request::RecordOutcome(_)
        | Request::RecordPhase(_)
        | Request::RecordProgress(_)
        | Request::RecordLaneProgress(_)
        | Request::RecordDirectiveSend(_)
        | Request::RecordWallPauses(_)
        | Request::AdmitPaths(_)
        | Request::CloseLane(_)
        | Request::PruneRecords(_)
        | Request::RecoverLaneModel(_) => Err(kind_error(request, path, Kind::Item)),
    }
}

/// The fleet transitions on the document. `host` is what a transition that
/// judges live processes reads beside the record; one asked for without it
/// refuses `op-not-transition`, since it reads before it writes.
#[allow(
    clippy::disallowed_methods,
    reason = "the dispatcher's one application of the journal's claim, progress and outcome transitions"
)]
pub fn fleet_transition(
    path: &Path,
    doc: &mut Document,
    request: &Request,
    env: &Env,
    host: Option<&Host>,
) -> Result<Report> {
    let host = || host.ok_or(Error::OpNotTransition { op: request.name() });
    match request {
        Request::CloseLane(_) => Err(Error::OpNotTransition { op: request.name() }),
        Request::LaunchLane(r) => lane::launch_lane(path, doc, r, env, host()?, None),
        Request::ParkLane(r) => Ok(Report::ParkLane(Box::new(lane::park_lane(
            path, doc, r, env,
        )?))),
        Request::ReserveLane(r) => Ok(Report::ReserveLane(Box::new(lane::reserve_lane(
            path, doc, r, env,
        )?))),
        Request::ReleaseLane(r) => Ok(Report::ReleaseLane(Box::new(lane::release_lane(
            path, doc, r,
        )?))),
        Request::RequestTransfer(r) => Ok(Report::RequestTransfer(Box::new(
            controller::request_transfer_routed(path, doc, r, env, |current| {
                let Some(settings) = host().ok().and_then(|host| host.accounts) else {
                    return Ok::<_, Error>((
                        std::borrow::Cow::Borrowed(r),
                        controller::TransferReach::default(),
                    ));
                };
                let mut launch = request.clone();
                successor::overseer_defaults(&mut launch, path)?;
                admit(&launch, settings)?;
                let Request::RequestTransfer(mut launch) = launch else {
                    unreachable!("preparing a transfer preserves its operation");
                };
                agent_runtime::controller::successor::posture(
                    &mut launch.successor,
                    &settings.launch,
                )?;
                let host = settings.engine.launch_host.get()?;
                let socket = agent_runtime::effects::overseer_socket(current).or_else(|| {
                    settings
                        .reach
                        .as_ref()
                        .and_then(|reach| reach.socket.clone())
                });
                let socket =
                    if socket.is_none() && host == agent_runtime::settings::LaunchHost::Tmux {
                        crate::effects::fleet_reach(settings)
                            .ok()
                            .and_then(|reach| reach.socket)
                    } else {
                        socket
                    };
                let reach =
                    controller::TransferReach::resolve(host, socket, current, &settings.engine)?;
                Ok((std::borrow::Cow::Owned(*launch), reach))
            })?,
        ))),
        Request::StartController(r) => Ok(Report::StartController(Box::new(
            controller::start_controller(path, doc, r, env)?,
        ))),
        Request::StopController(r) => Ok(Report::StopController(Box::new(
            controller::stop_controller(path, doc, r, env)?,
        ))),
        Request::ClaimIntent(r) => Ok(Report::ClaimIntent(Box::new(journal::claim_intent(
            path, doc, r, env,
        )?))),
        Request::CloseOwnedResources(r) => Ok(Report::CloseOwnedResources(Box::new(
            lane::close_owned_resources(path, doc, r, env, host()?)?,
        ))),
        Request::RecordOutcome(r) => Ok(Report::RecordOutcome(Box::new(OutcomeRecorded::of(
            journal::record_outcome(path, doc, r, env, outcome_arm)?,
        )?))),
        Request::RecordPhase(r) => Ok(Report::RecordPhase(Box::new(lane::record_phase(
            path, doc, r,
        )?))),
        Request::RecordLaneProgress(r) => Ok(Report::RecordLaneProgress(Box::new(
            lane::record_lane_progress(path, doc, r)?,
        ))),
        Request::RecordProgress(r) => Ok(Report::RecordProgress(Box::new(
            journal::record_progress(path, doc, r)?,
        ))),
        Request::RecordDirectiveSend(r) => Ok(Report::RecordDirectiveSend(
            mail::record_directive_send(path, doc, r, env)?,
        )),
        Request::RecordWallPauses(r) => Ok(Report::RecordWallPauses(wall::record_wall_pauses(
            path, doc, r, env,
        )?)),
        Request::AdmitPaths(r) => Ok(Report::AdmitPaths(Box::new(admission::admit_paths(
            path,
            doc,
            r,
            env,
            host()?,
        )?))),
        Request::PruneRecords(r) => Ok(Report::PruneRecords(prune::prune_records(
            path, doc, r, env,
        )?)),
        Request::RecoverLaneModel(r) => Ok(Report::RecoverLaneModel(Box::new(
            lane_model::recover_lane_model(path, doc, r, env)?,
        ))),
        Request::BeginRound(_)
        | Request::RecordValidationAdmission(_)
        | Request::AcceptResult(_)
        | Request::RecordVerification(_)
        | Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::ReconcileRound(_)
        | Request::RecordHandoff(_)
        | Request::ResumeHandoff(_)
        | Request::Validate(_)
        | Request::RecordQueueWatch(_)
        | Request::RecordPush(_)
        | Request::PruneRound(_)
        | Request::RecordQaDecision(_)
        | Request::StopModelPredecessor(_) => Err(kind_error(request, path, Kind::Fleet)),
    }
}

fn lanes(path: &Path, doc: &Document) -> Result<Vec<Lane>> {
    Ok(record::field(path, doc, "lanes")?.unwrap_or_default())
}

fn lane_at(path: &Path, doc: &Document, index: usize) -> Result<Lane> {
    let lanes = lanes(path, doc)?;
    lanes.into_iter().nth(index).ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordShape {
            path: path.to_path_buf(),
            field: format!("lanes/{index}"),
            reason: agent_runtime::error::ShapeReason::NotObject,
            cause: "absent".to_owned(),
        })
    })
}

fn lane_doc_mut<'a>(path: &Path, doc: &'a mut Document, index: usize) -> Result<&'a mut Document> {
    let rows = record::array_mut(path, doc, "lanes")?;
    Ok(record::element_mut(path, rows, index, "lanes")?)
}

/// What stands open on a target when an operation arrives.
enum Standing {
    /// No open intent: the operation persists its own.
    Clear,
    /// The same operation's intent: the caller reconciles it.
    Same(Intent),
    /// A launch intent a close may supersede once its reconcile reads it still
    /// unconfirmed with a recorded pane.
    Supersedable(Intent),
}

/// The standing open intent on `target` against the operation `op` asks for:
/// a close over an open launch supersedes it, since a hung launch would
/// otherwise have neither a close nor a relaunch; every other pair is the
/// journal's one-open-intent rule.
fn open_intent(intents: &[Intent], op: EffectOp, target: &str) -> Result<Standing> {
    let first = intents.iter().find(|i| i.target == target && i.open());
    if op == EffectOp::CloseResources
        && let Some(launch) = first.filter(|i| i.op == EffectOp::LaunchSession)
    {
        return Ok(Standing::Supersedable(launch.clone()));
    }
    Ok(match journal::open_intent(intents, op, target)? {
        None => Standing::Clear,
        Some(intent) => Standing::Same(intent),
    })
}

fn string_or_null(value: &Option<String>) -> Value {
    match value {
        Some(s) => Value::from(s.as_str()),
        None => Value::Null,
    }
}

/// orch's arms of an outcome's transition, by the intent's operation: the
/// lane arms are `lane`'s, judged against the lane's stamp and launch keys;
/// the succession arms `controller`'s, judged against the controller
/// record's generation.
/// orch's arm as the engine's run carries it: the engine's error holds no
/// orch type, so an orch refusal crosses as agent-runtime's refusal with the
/// same key and fields.
pub fn engine_outcome_arm(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    r: &RecordOutcome,
    at: &str,
    terminal: bool,
    target: &mut Map<String, Value>,
) -> agent_runtime::Result<Option<Reconciled>> {
    outcome_arm(path, doc, intent, r, at, terminal, target).map_err(agent_runtime::Error::from)
}

pub fn outcome_arm(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    r: &RecordOutcome,
    at: &str,
    terminal: bool,
    target: &mut Map<String, Value>,
) -> Result<Option<Reconciled>> {
    let mut moved = TargetMoved::default();
    let recorded = &mut moved;
    let stale = match intent.op {
        EffectOp::LaunchSession | EffectOp::CloseResources => {
            match lane::intent_lane(path, doc, intent, r.principal_keys.as_ref())? {
                IntentTarget::Current { index } => {
                    if intent.op == EffectOp::LaunchSession {
                        lane::record_launch_outcome(path, doc, intent, r, at, index, recorded)?;
                    } else {
                        lane::record_close_outcome(path, doc, intent, r, at, index, recorded)?;
                    }
                    None
                }
                IntentTarget::Moved { observed } => {
                    lane::observe_status(path, doc, intent, observed)?;
                    terminal.then_some(Reconciled::IntentStale)
                }
            }
        }
        EffectOp::RequestTransfer | EffectOp::StartController | EffectOp::StopController => {
            let stale = controller::outcome_arm(path, doc, intent, r, at, terminal, target)?;
            if stale.is_none()
                && intent.op == EffectOp::StartController
                && r.outcome == agent_runtime::protocol::Outcome::Confirmed
                && let Some(session) = r.members.get("tmux_session").and_then(Value::as_str)
            {
                lane::record_tmux_session(path, doc, session)?;
            }
            return Ok(stale);
        }
    };
    if let Value::Object(moved) = serde_json::to_value(moved)? {
        *target = moved;
    }
    Ok(stale)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows drive the store through its entry points"
)]
mod tests {
    use std::fs;

    use agent_runtime::protocol::Outcome;
    use serde_json::Value;

    use super::testing::*;
    use super::*;
    use crate::error::Error;
    use crate::state::{self, LaneStatus, fixtures};
    use agent_runtime::intent::EffectOp;

    #[test]
    fn a_missing_file_refuses_as_record_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workflow-state-KEN-1.json");
        let err = run(
            &path,
            &Request::BeginRound(BeginRound {
                kind: RoundKind::Dev,
                body_revision: None,
                exception: None,
                group: None,
                checkpoint_base: None,
            }),
        )
        .unwrap_err();
        assert_eq!(err.key(), "record-missing");
    }

    #[test]
    fn recording_an_outcome_completes_each_effect_kind() {
        struct Row {
            name: &'static str,
            // Sets the fleet up and returns the intent id.
            setup: fn(&Path) -> String,
            outcome: Outcome,
            check: fn(&Path),
        }
        fn launched(path: &Path) -> String {
            intend(path, &launch("KEN-4468"))
        }
        fn closing(path: &Path) -> String {
            let id = launched(path);
            run(path, &outcome(&id, Outcome::Confirmed)).unwrap();
            intend(path, &close("KEN-4468"))
        }
        fn transferring(path: &Path) -> String {
            intend(path, &transfer(expected()))
        }
        let rows = [
            Row {
                name: "launch confirmed runs the lane",
                setup: launched,
                outcome: Outcome::Confirmed,
                check: |p| {
                    let l = lane(p, "KEN-4468");
                    assert_eq!(l.status, LaneStatus::Running);
                    assert_eq!(l.session_id.as_deref(), Some("native-1"));
                    assert_eq!(l.launch.unwrap().pid, Some(6000));
                    assert_eq!(l.running_at.as_deref(), Some("2026-01-29T15:20:00Z"));
                },
            },
            Row {
                name: "launch failed stops the lane",
                setup: launched,
                outcome: Outcome::Failed,
                check: |p| assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Stopped),
            },
            Row {
                name: "launch unconfirmed keeps the lane preparing",
                setup: launched,
                outcome: Outcome::Unconfirmed,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Preparing);
                    assert!(fleet(p).intents[0].completed_at.is_none());
                },
            },
            Row {
                name: "close confirmed ends the lane, drops its PR identities and logs it",
                setup: closing,
                outcome: Outcome::Confirmed,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Done);
                    let log = fleet(p).fleet_log;
                    assert_eq!(log.len(), 3);
                    assert_eq!(log[2]["kind"], Value::from("close"));
                    assert_eq!(log[2]["item"], Value::from("KEN-4468"));
                    assert_eq!(log[2]["at"], Value::from("2026-01-29T15:20:00Z"));
                },
            },
            Row {
                name: "close failed keeps the lane running",
                setup: closing,
                outcome: Outcome::Failed,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Running);
                    assert_eq!(fleet(p).fleet_log.len(), 2);
                },
            },
            Row {
                name: "transfer confirmed moves the generation",
                setup: transferring,
                outcome: Outcome::Confirmed,
                check: |p| {
                    let o = fleet(p).overseer.unwrap();
                    assert_eq!(o.generation, Some(4));
                    assert_eq!(o.pending, None);
                },
            },
            Row {
                name: "transfer failed leaves the predecessor in control",
                setup: transferring,
                outcome: Outcome::Failed,
                check: |p| {
                    let o = fleet(p).overseer.unwrap();
                    assert_eq!(o.generation, Some(3));
                    assert_eq!(o.pending, None);
                    assert_eq!(o.extra["harness"], Value::from("claude"));
                },
            },
        ];
        for row in &rows {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let id = (row.setup)(&path);
            let applied = run(&path, &outcome(&id, row.outcome)).unwrap();
            let Report::RecordOutcome(r) = &applied.report else {
                panic!("{}", row.name)
            };
            assert!(r.recorded_now, "{}", row.name);
            assert_eq!(r.intent.outcome, row.outcome, "{}", row.name);
            let stored = fleet(&path)
                .intents
                .into_iter()
                .find(|i| i.id == id)
                .unwrap();
            assert_eq!(stored.outcome, row.outcome, "{}", row.name);
            (row.check)(&path);
        }
    }

    /// Each sequence completes, every intent closed and no two sharing an
    /// id: an intent id that repeats on one target sticks the sequence.
    #[test]
    fn intent_sequences_on_one_target_complete() {
        struct Row {
            name: &'static str,
            steps: fn(&Path, &dyn Fn() -> String),
            intents: usize,
            check: fn(&Path),
        }
        let rows = [
            Row {
                name: "launch, failed, relaunch, confirmed",
                steps: |p, launch| {
                    let first = launch();
                    run(p, &outcome(&first, Outcome::Failed)).unwrap();
                    let second = launch();
                    assert_ne!(first, second);
                    run(p, &outcome(&second, Outcome::Confirmed)).unwrap();
                },
                intents: 2,
                check: |p| {
                    let l = lane(p, "KEN-4468");
                    assert_eq!(l.status, LaneStatus::Running);
                    assert_eq!(l.session_id.as_deref(), Some("native-1"));
                },
            },
            Row {
                name: "launch, confirmed, close, confirmed, relaunch, confirmed",
                steps: |p, launch| {
                    let first = launch();
                    run(p, &outcome(&first, Outcome::Confirmed)).unwrap();
                    let closing = intend(p, &close("KEN-4468"));
                    run(p, &outcome(&closing, Outcome::Confirmed)).unwrap();
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Done);
                    let third = launch();
                    assert_ne!(first, third);
                    run(p, &outcome(&third, Outcome::Confirmed)).unwrap();
                },
                intents: 3,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Running);
                    assert_eq!(fleet(p).lanes.len(), 2);
                },
            },
            Row {
                name: "transfer, failed, retry, confirmed",
                steps: |p, _| {
                    let first = intend(p, &transfer(expected()));
                    run(p, &outcome(&first, Outcome::Failed)).unwrap();
                    assert_eq!(fleet(p).overseer.unwrap().generation, Some(3));
                    let retry = intend(p, &transfer(expected()));
                    assert_ne!(first, retry);
                    run(p, &outcome(&retry, Outcome::Confirmed)).unwrap();
                },
                intents: 2,
                check: |p| {
                    let o = fleet(p).overseer.unwrap();
                    assert_eq!(o.generation, Some(4));
                    assert_eq!(o.pending, None);
                    assert_eq!(o.extra["harness"], Value::from("codex"));
                },
            },
        ];
        for row in &rows {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let settings = std::sync::OnceLock::new();
            let launch_one = || {
                let settings =
                    settings.get_or_init(|| admission::registered_fixture_settings(dir.path()));
                intent_id(&run_registered_launch(&path, launch("KEN-4468"), settings).unwrap())
            };
            (row.steps)(&path, &launch_one);
            let intents = fleet(&path).intents;
            assert_eq!(intents.len(), row.intents, "{}", row.name);
            assert!(
                intents.iter().all(|i| !i.open()),
                "{}: every intent closed",
                row.name
            );
            let mut ids: Vec<&str> = intents.iter().map(|i| i.id.as_str()).collect();
            ids.dedup();
            assert_eq!(ids.len(), row.intents, "{}: ids distinct", row.name);
            (row.check)(&path);
        }
    }

    /// A launch, close or succession persists no intent without the identity
    /// of the process asking. The refusal carries the stable key and the
    /// operation, and the file is left as it was.
    #[test]
    fn an_intent_is_never_persisted_without_the_owners_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let launch_host = Host {
            accounts: Some(&settings),
            ..host()
        };
        let default_host = host();
        // A lane the close can target: launched and failed, so it stands
        // `stopped` with no open intent.
        let launched =
            intent_id(&run_registered_launch(&path, launch("KEN-4468"), &settings).unwrap());
        run(&path, &outcome(&launched, Outcome::Failed)).unwrap();
        let unowned = Env {
            owner: None,
            ..env()
        };
        let before = fs::read_to_string(&path).unwrap();
        for (request, op, request_host) in [
            (
                Request::LaunchLane(Box::new(launch_in(&settings, "KEN-4468"))),
                "launch-session",
                &launch_host,
            ),
            (close("KEN-4468"), "close-resources", &default_host),
            (transfer(expected()), "request-transfer", &default_host),
        ] {
            let err = apply_on(&path, &request, &unowned, LOCK, request_host).unwrap_err();
            assert!(
                matches!(&err, Error::Runtime(agent_runtime::Error::OwnerUnreadable { op: refused }) if *refused == op),
                "{op}: {err}"
            );
            assert_eq!(err.key(), "owner-unreadable");
            assert_eq!(err.fields(), [("op".to_owned(), op.to_owned())]);
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                before,
                "{op}: nothing written"
            );
        }
        // The same requests with an owner persist, so the refusal is the
        // owner's absence and nothing else about the record.
        let owned =
            intent_id(&run_registered_launch(&path, launch("KEN-4468"), &settings).unwrap());
        assert_eq!(
            fleet(&path)
                .intents
                .into_iter()
                .find(|i| i.id == owned)
                .unwrap()
                .owner,
            Some(owner())
        );
    }

    /// `intent-duplicate` is reachable only by replaying one `Env` onto the
    /// same target, which a mint never does: a stamp that differs in its
    /// nonce or its nanoseconds appends. The refused write leaves the file
    /// as it was.
    #[test]
    fn a_replayed_stamp_refuses_intent_duplicate_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = admission::registered_fixture_settings(dir.path());
        let request = Request::LaunchLane(Box::new(launch_in(&settings, "KEN-4468")));
        let host = Host {
            accounts: Some(&settings),
            ..host()
        };
        let first = intent_id(&apply_on(&path, &request, &env(), LOCK, &host).unwrap());
        apply(&path, &outcome(&first, Outcome::Failed), &env(), LOCK).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let err = apply_on(&path, &request, &env(), LOCK, &host).unwrap_err();
        assert!(
            matches!(&err, Error::Runtime(agent_runtime::Error::IntentDuplicate { id }) if *id == first),
            "{err}"
        );
        assert_eq!(err.key(), "intent-duplicate");
        assert_eq!(err.fields(), [("intent_id".to_owned(), first.clone())]);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "nothing written"
        );
        for minted in [
            Env {
                nonce: env().nonce + 1,
                ..env()
            },
            Env {
                now_nanos: env().now_nanos + 1,
                ..env()
            },
        ] {
            fs::write(&path, &before).unwrap();
            let second = intent_id(&apply_on(&path, &request, &minted, LOCK, &host).unwrap());
            assert_ne!(second, first);
            assert_eq!(fleet(&path).intents.len(), 2);
        }
    }

    /// One open intent per target, and a late outcome on a lane whose record
    /// moved refuses.
    #[test]
    fn intents_on_one_target_exclude_each_other_and_late_outcomes_refuse() {
        struct Row {
            name: &'static str,
            steps: fn(&Path) -> Result<()>,
            refusal: Option<&'static str>,
            check: fn(&Path),
        }
        fn stopped(path: &Path) {
            fs::write(
                path,
                fixtures::FLEET.replacen("\"status\": \"done\"", "\"status\": \"stopped\"", 1),
            )
            .unwrap();
        }
        /// A writer's edit of the lane between two operations.
        fn writer_edit(path: &Path, item: &str, key: &str, value: Value) {
            let mut doc = object(path);
            let lanes = doc["lanes"].as_array_mut().unwrap();
            let lane = lanes.iter_mut().find(|l| l["item"] == item).unwrap();
            lane[key] = value;
            fs::write(
                path,
                serde_json::to_string_pretty(&Value::Object(doc)).unwrap(),
            )
            .unwrap();
        }
        let rows = [
            Row {
                name: "a launch while a close intent is open",
                steps: |p| {
                    stopped(p);
                    run(p, &close("KEN-4437"))?;
                    run(p, &launch("KEN-4437"))?;
                    Ok(())
                },
                refusal: Some("intent-open"),
                check: |p| {
                    assert_eq!(lane(p, "KEN-4437").status, LaneStatus::Stopped);
                    assert_eq!(fleet(p).intents.len(), 1);
                },
            },
            Row {
                // The close supersedes the launch rather than refusing; no
                // second intent is written until the launch intent is closed.
                name: "a close while a launch intent is open",
                steps: |p| {
                    run(p, &launch("KEN-4468"))?;
                    let applied = run(p, &close("KEN-4468"))?;
                    let Report::CloseOwnedResources(c) = &applied.report else {
                        panic!("{applied:?}")
                    };
                    assert!(
                        matches!(&c.effect, Effect::Supersedes { intent } if intent.op == EffectOp::LaunchSession)
                    );
                    Ok(())
                },
                refusal: None,
                check: |p| {
                    assert_eq!(fleet(p).intents.len(), 1);
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Preparing);
                },
            },
            Row {
                name: "the same launch repeated reconciles",
                steps: |p| {
                    run(p, &launch("KEN-4468"))?;
                    run(p, &launch("KEN-4468"))?;
                    Ok(())
                },
                refusal: None,
                check: |p| assert_eq!(fleet(p).intents.len(), 1),
            },
            Row {
                name: "launch, confirmed, close, confirmed",
                steps: |p| {
                    let id = intent_id(&run(p, &launch("KEN-4468"))?);
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    let id = intent_id(&run(p, &close("KEN-4468"))?);
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    Ok(())
                },
                refusal: None,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Done);
                    assert!(fleet(p).intents.iter().all(|i| !i.open()));
                },
            },
            Row {
                name: "a failed launch frees the target for the next launch, which confirms",
                steps: |p| {
                    let settings = admission::registered_fixture_settings(p.parent().unwrap());
                    let id = intent_id(&run_registered_launch(p, launch("KEN-4468"), &settings)?);
                    run(p, &outcome(&id, Outcome::Failed))?;
                    let id = intent_id(&run_registered_launch(p, launch("KEN-4468"), &settings)?);
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Preparing);
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    Ok(())
                },
                refusal: None,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Running);
                    let intents = fleet(p).intents;
                    assert_eq!(intents.len(), 2);
                    assert!(intents.iter().all(|i| !i.open()));
                    assert_eq!(intents[0].outcome, Outcome::Failed);
                    assert_eq!(intents[1].outcome, Outcome::Confirmed);
                },
            },
            // A close moved the lane to done under an open launch
            // intent. The launch's outcome reconciles the intent as
            // `intent-stale` with the observed status and leaves the lane as
            // that writer left it.
            Row {
                name: "a launch confirmed on a lane closed since reconciles stale",
                steps: |p| {
                    let id = intent_id(&run(p, &launch("KEN-4468"))?);
                    writer_edit(p, "KEN-4468", "status", Value::from("done"));
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    Ok(())
                },
                refusal: None,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Done);
                    let intent = &fleet(p).intents[0];
                    assert!(!intent.open(), "the intent is closed, not wedged");
                    assert_eq!(
                        intent.reconciled,
                        Some(agent_runtime::intent::Reconciled::IntentStale)
                    );
                    assert_eq!(
                        crate::state::LaneMembers::of(p, intent)
                            .unwrap()
                            .observed_status,
                        Some(LaneStatus::Done)
                    );
                },
            },
            // A lane relaunched under an open close intent. The close's
            // outcome reconciles the intent as stale and leaves the running
            // lane alone.
            Row {
                name: "a close confirmed on a lane relaunched since reconciles stale",
                steps: |p| {
                    let id = intent_id(&run(p, &launch("KEN-4468"))?);
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    let id = intent_id(&run(p, &close("KEN-4468"))?);
                    writer_edit(
                        p,
                        "KEN-4468",
                        "session_since",
                        Value::from("2026-01-29T16:00:00Z"),
                    );
                    run(p, &outcome(&id, Outcome::Confirmed))?;
                    Ok(())
                },
                refusal: None,
                check: |p| {
                    assert_eq!(lane(p, "KEN-4468").status, LaneStatus::Running);
                    let close = fleet(p)
                        .intents
                        .into_iter()
                        .find(|i| i.op == EffectOp::CloseResources)
                        .unwrap();
                    assert!(!close.open());
                    assert_eq!(
                        close.reconciled,
                        Some(agent_runtime::intent::Reconciled::IntentStale)
                    );
                },
            },
        ];
        for row in rows {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let result = (row.steps)(&path);
            match row.refusal {
                Some(key) => {
                    let err = result.expect_err(row.name);
                    assert_eq!(err.key(), key, "{}", row.name);
                    if key == "intent-open" {
                        assert_eq!(err.fields()[0].0, "intent", "{}", row.name);
                    }
                }
                None => result.unwrap_or_else(|e| panic!("{}: {e}", row.name)),
            }
            (row.check)(&path);
        }
    }

    #[test]
    fn an_outcome_is_recorded_once_and_not_started_is_not_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = &intend(&path, &launch("KEN-4468"));
        assert_eq!(
            run(&path, &outcome(id, Outcome::NotStarted))
                .unwrap_err()
                .key(),
            "outcome-invalid"
        );
        assert_eq!(
            run(&path, &outcome("nope", Outcome::Confirmed))
                .unwrap_err()
                .key(),
            "intent-unknown"
        );
        // Unconfirmed may be followed by the real outcome.
        run(&path, &outcome(id, Outcome::Unconfirmed)).unwrap();
        run(&path, &outcome(id, Outcome::Confirmed)).unwrap();
        let Report::RecordOutcome(r) = run(&path, &outcome(id, Outcome::Confirmed)).unwrap().report
        else {
            panic!()
        };
        assert!(!r.recorded_now);
        let err = run(&path, &outcome(id, Outcome::Failed)).unwrap_err();
        assert!(matches!(
            err,
            Error::Runtime(agent_runtime::Error::IntentComplete {
                outcome: Outcome::Confirmed,
                ..
            })
        ));
        // A confirmed launch is no longer an open intent, so a new launch of
        // the item is judged on the lane's status alone.
        let err = run(&path, &launch("KEN-4468")).unwrap_err();
        assert_eq!(err.key(), "lane-live");
    }

    /// Every fleet operation runs on a file whose `triaged` rows include the
    /// `item`-keyed and string shapes.
    #[test]
    fn fleet_operations_run_on_every_triaged_row_shape() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let triaged = object(&path)["triaged"].clone();
        assert!(triaged[1].get("item").is_some() && triaged[2].is_string());
        let id = intend(&path, &launch("KEN-4468"));
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let id = intend(&path, &close("KEN-4468"));
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        run(&path, &transfer(expected())).unwrap();
        assert_eq!(object(&path)["triaged"], triaged, "rows untouched");
    }

    #[test]
    fn the_report_is_the_committed_transition_not_a_later_read() {
        // Two writers hold the same snapshot; the second write refuses and
        // reports nothing, so no report ever describes a lost update.
        let dir = tempfile::tempdir().unwrap();
        let path = item_file(dir.path());
        let first = state::load(&path).unwrap().unwrap();
        let second = state::load(&path).unwrap().unwrap();
        let mut a = first.doc.clone();
        let report_a = item_transition(
            &path,
            &mut a,
            &Request::BeginRound(BeginRound {
                kind: RoundKind::Dev,
                body_revision: None,
                exception: None,
                group: None,
                checkpoint_base: None,
            }),
            &env(),
        )
        .unwrap();
        record::store(&path, &first.doc, &a, LOCK).unwrap();
        let mut b = second.doc.clone();
        let other = Env { nonce: 1, ..env() };
        item_transition(
            &path,
            &mut b,
            &Request::BeginRound(BeginRound {
                kind: RoundKind::Dev,
                body_revision: None,
                exception: None,
                group: None,
                checkpoint_base: None,
            }),
            &other,
        )
        .unwrap();
        let err = record::store(&path, &second.doc, &b, LOCK).unwrap_err();
        assert_eq!(err.key(), "record-changed");
        let Report::BeginRound(begun) = report_a else {
            panic!()
        };
        assert_eq!(
            item(&path).dev_round_id.as_deref(),
            Some(begun.round_id.as_str())
        );
    }

    #[test]
    fn requests_and_reports_round_trip_through_their_tagged_json() {
        let rows = [
            (launch("KEN-1"), "launch-lane"),
            (
                Request::BeginRound(BeginRound {
                    kind: RoundKind::Review,
                    body_revision: None,
                    exception: None,
                    group: None,
                    checkpoint_base: None,
                }),
                "begin-round",
            ),
            (transfer(expected()), "request-transfer"),
            (
                Request::RecordVerification(RecordVerification {
                    round_id: None,
                    head: "e".repeat(40),
                    verdict: "none".into(),
                    reason: "no CI configured".into(),
                    source: "verify-pr".into(),
                }),
                "record-verification",
            ),
            (
                Request::RecordOutcome(Box::new(RecordOutcome {
                    intent_id: "x".into(),
                    outcome: Outcome::Unconfirmed,
                    launch: None,
                    session_id: None,
                    server_start: None,
                    server_socket: None,
                    window: None,
                    home: None,
                    watch: None,
                    members: serde_json::Map::new(),
                    observation: None,
                    while_owner: None,
                    principal_keys: None,
                    notice: None,
                    set_revision: None,
                })),
                "record-outcome",
            ),
        ];
        for (request, op) in rows {
            let json = serde_json::to_value(&request).unwrap();
            assert_eq!(json["op"], Value::from(op));
            assert_eq!(request.name(), op);
            let back: Request = serde_json::from_value(json).unwrap();
            assert_eq!(back, request);
        }
        let bad: std::result::Result<Request, _> =
            serde_json::from_str(r#"{"op": "launch-lane", "item": "KEN-1"}"#);
        assert!(bad.is_err());
        // An expected overseer record names only the keys the requester saw.
        let sparse: Request = serde_json::from_str(
            r#"{"op": "request-transfer", "expected": {"generation": 3}, "successor": {"harness": "codex"}}"#,
        )
        .unwrap();
        let Request::RequestTransfer(t) = sparse else {
            panic!()
        };
        assert_eq!(t.expected.pane, Value::Null);
        assert_eq!(t.expected.pending, Value::Null);
    }

    #[test]
    fn a_launch_refuses_a_moved_fleet_record_and_keeps_the_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut doc = object(&path);
        doc["lanes"][0]["status"] = LaneStatus::Stopped.word().into();
        fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let reservation = state::Reservation {
            reason: "keep the slot".into(),
            until: "2026-01-29T16:20:00Z".into(),
        };
        let reserve = std::cell::Cell::new(Some(Request::ReserveLane(ReserveLane {
            item: "KEN-4437".into(),
            reason: reservation.reason.clone(),
            until: reservation.until.clone(),
        })));
        // A reservation can commit while the launch holds its launch lock.
        let refused = apply_interleaved(
            &path,
            &launch("KEN-4468"),
            &env(),
            LOCK,
            Some(&host()),
            &|| {
                if let Some(request) = reserve.take() {
                    run(&path, &request).unwrap();
                }
            },
        )
        .unwrap_err();
        assert_eq!(refused.key(), "record-changed");
        let stored = fleet(&path);
        assert_eq!(stored.lanes[0].reservation, Some(reservation));
        assert!(stored.intents.is_empty());
    }

    #[test]
    fn a_hosted_launch_judges_the_fleet_record_again_when_it_moves() {
        use agent_runtime::reading::Reading;
        use records::Record;

        #[derive(Clone, Copy, Debug)]
        enum Writer {
            Ledger,
            DisjointLaunch,
            OwnLane,
            OverlappingLane,
        }

        const ITEM: &str = "KEN-4468";
        const OTHER: &str = "KEN-4469";
        const REPO: &str = "owner/repo";
        const CLAIM: &str = "src/candidate.rs";
        for writer in [
            Writer::Ledger,
            Writer::DisjointLaunch,
            Writer::OwnLane,
            Writer::OverlappingLane,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let settings = crate::settings::load(
                &agent_runtime::settings::Roots {
                    project: dir.path().to_path_buf(),
                    common: dir.path().to_path_buf(),
                },
                &[],
                &crate::settings::Flags {
                    state_dir: Some(dir.path().to_path_buf()),
                    private_env: false,
                },
            )
            .unwrap();
            let hosted = |item: &str, claim: &str| {
                let brief = dir.path().join(format!("{item}.md"));
                fs::write(&brief, format!("- Location: `{claim}`\n")).unwrap();
                Request::LaunchLane(Box::new(LaunchLane {
                    host: Some("/opt/provider".into()),
                    repo: Some(REPO.into()),
                    account: Some("/accounts/claude".into()),
                    effort: Some("high".into()),
                    brief_file: Some(brief),
                    mail_root: dir.path().display().to_string(),
                    ..launch_fields(item)
                }))
            };
            // A parallel launch's admission takes the same launch lock. Its
            // hosted job can confirm its lane while this admission holds it.
            let parallel = matches!(writer, Writer::DisjointLaunch)
                .then(|| intend(&path, &hosted(OTHER, "src/other.rs")));
            let moved = std::cell::Cell::new(false);
            let host = Host {
                still_runs: &|id| match id.pid {
                    89 => Reading::Live(id.clone()),
                    _ => Reading::Gone,
                },
                ..host()
            };
            let result = apply_interleaved(
                &path,
                &hosted(ITEM, CLAIM),
                &env(),
                LOCK,
                Some(&host),
                &|| {
                    if moved.replace(true) {
                        return;
                    }
                    let record = match writer {
                        Writer::Ledger => Record::RecordOverseerLedger(
                            ledger::RecordOverseerLedger::BacklogAudit { backlog: 17 },
                        ),
                        Writer::DisjointLaunch => {
                            run(
                                &path,
                                &outcome(parallel.as_deref().unwrap(), Outcome::Confirmed),
                            )
                            .unwrap();
                            return;
                        }
                        Writer::OwnLane | Writer::OverlappingLane => {
                            let item = if matches!(writer, Writer::OwnLane) {
                                ITEM
                            } else {
                                OTHER
                            };
                            Record::RecordSurfaceLane(lane::RecordSurfaceLane::Create {
                                lane: serde_json::json!({
                                    "item": item, "repo": REPO, "surface": "channel",
                                    "status": "running", "touched": [CLAIM],
                                    "launch": {"pid": 89, "start": "ticks:89"},
                                }),
                            })
                        }
                    };
                    records::apply_record(&path, &record, &settings, &env(), LOCK).unwrap();
                },
            );
            assert!(moved.get(), "{writer:?}: {result:?}");
            let stored = fleet(&path);
            match writer {
                Writer::Ledger | Writer::DisjointLaunch => {
                    let id = intent_id(&result.unwrap());
                    assert!(
                        stored
                            .intents
                            .iter()
                            .any(|i| i.id == id && i.target == ITEM && i.open())
                    );
                    if let Some(parallel) = parallel {
                        assert!(
                            stored
                                .intents
                                .iter()
                                .any(|i| i.id == parallel && i.outcome == Outcome::Confirmed)
                        );
                    } else {
                        assert_eq!(object(&path)["last_backlog_audit"]["backlog"], 17);
                    }
                }
                Writer::OwnLane | Writer::OverlappingLane => {
                    let error = result.unwrap_err();
                    match writer {
                        Writer::OwnLane => assert!(
                            matches!(error, Error::LaneLive { item, status: LaneStatus::Running } if item == ITEM)
                        ),
                        _ => assert!(
                            matches!(error, Error::LaunchOverlap { item, file, holder, .. } if item == ITEM && file == CLAIM && holder == OTHER)
                        ),
                    }
                    assert!(stored.intents.is_empty());
                }
            }
        }
    }

    #[test]
    fn a_hosted_launch_never_repeats_a_join_send_after_a_moved_record() {
        use agent_runtime::reading::Reading;
        use records::Record;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fleet_file(root);
        let mut doc = object(&path);
        doc["lanes"][0]["status"] = LaneStatus::Running.word().into();
        doc["lanes"][0]["mail_root"] = serde_json::json!(root);
        doc["lanes"][0]["repo"] = "owner/repo".into();
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();

        let mail = root.join("lane-mail");
        // Count invocations at the mailbox program boundary. Its real
        // delivery key can hide duplicate sends from an inbox row count.
        crate::write_executable(
            &mail,
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> mail.calls || exit 1\nprintf 'lane-mail: sent item=KEN-4437 id=join-1 monitor=none\\n'\n",
        );
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.to_path_buf(),
                common: root.to_path_buf(),
            },
            &[(
                crate::settings::LANE_MAIL_CLI_KEY.into(),
                mail.into_os_string(),
            )],
            &crate::settings::Flags {
                state_dir: Some(root.to_path_buf()),
                private_env: false,
            },
        )
        .unwrap();
        let host = Host {
            still_runs: &|id| Reading::Live(id.clone()),
            admission: Some(admission::AdmissionReads {
                item: Box::new(|_: &Clis, _: &str, _: &str, _: Option<&str>| {
                    Ok(ItemRead {
                        blocked_by_launch: Some(vec!["KEN-4437".into()]),
                        ..ItemRead::default()
                    })
                }),
                ..no_reads()
            }),
            accounts: Some(&settings),
            ..host()
        };
        let launch = Request::LaunchLane(Box::new(LaunchLane {
            host: Some("/opt/provider".into()),
            tracker: Some("linear".into()),
            repo: Some("owner/repo".into()),
            account: Some("/accounts/claude".into()),
            effort: Some("high".into()),
            mail_root: root.display().to_string(),
            ..launch_fields("KEN-4468")
        }));
        let write = std::cell::Cell::new(Some(Record::RecordOverseerLedger(
            ledger::RecordOverseerLedger::BacklogAudit { backlog: 17 },
        )));
        let result = apply_interleaved(&path, &launch, &env(), LOCK, Some(&host), &|| {
            if let Some(record) = write.take() {
                records::apply_record(&path, &record, &settings, &env(), LOCK).unwrap();
            }
        });
        let calls = fs::read_to_string(root.join("mail.calls")).unwrap();
        assert_eq!(calls.lines().collect::<Vec<_>>(), ["send"]);
        assert_eq!(result.unwrap_err().key(), "record-changed");
        assert_eq!(object(&path)["last_backlog_audit"]["backlog"], 17);
        assert!(fleet(&path).lanes[0].carried.is_empty());
    }

    #[test]
    fn a_directive_settlement_cannot_follow_a_replaced_owed_record() {
        use mail::{Credit, DirectiveSend, DirectiveWrite, RecordDirectiveSend, SendResult, Word};

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut doc = object(&path);
        doc["lanes"][0]["kind"] = "claude-cloud".into();
        fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let request = |write| {
            Request::RecordDirectiveSend(RecordDirectiveSend {
                item: "KEN-4437".into(),
                write,
            })
        };
        let owed = |key: &str| {
            request(DirectiveWrite::Owed {
                text: key.into(),
                key: Some(key.into()),
            })
        };
        let settled = request(DirectiveWrite::Settled {
            at: NOW_SECS,
            send: DirectiveSend {
                result: SendResult::Sent,
                text: String::new(),
                credit: Credit::Unread(Word::Unread),
            },
        });
        let failed = request(DirectiveWrite::Failed {
            cause: "receipt missing".into(),
        });
        run(&path, &owed("first")).unwrap();
        for (settlement, next) in [(&settled, "second"), (&failed, "third")] {
            let replace = std::cell::Cell::new(true);
            let refused = apply_interleaved(&path, settlement, &env(), LOCK, None, &|| {
                if replace.replace(false) {
                    run(&path, &settled).unwrap();
                    run(&path, &owed(next)).unwrap();
                }
            })
            .unwrap_err();
            assert_eq!(refused.key(), "record-changed");
            let send = &object(&path)["lanes"][0]["directive_send"];
            assert_eq!(send["key"], next);
            assert_eq!(send["result"], mail::OWED);
        }
    }

    fn validation_awaits_its_launch(path: &Path, run_dir: &Path) -> validate::RecordEnd {
        let round_id = item(path).dev_round_id.unwrap();
        let run_dir = run_dir.to_str().unwrap().to_owned();
        let mut doc = object(path);
        doc["stages"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "kind": "validate", "round_id": round_id, "start": NOW_SECS - 10,
                "run_dir": run_dir, "job": {"record": validate::job_record(&run_dir)},
            }));
        fs::write(path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        validate::RecordEnd {
            round_id,
            notify: true,
            run_dir,
            outcome: state::StageOutcome::Pass,
            end: Some(NOW_SECS - 1),
            seconds: Some(0),
            selection: None,
        }
    }

    #[test]
    fn a_validation_job_closes_and_marks_when_its_launch_sets_the_runner() {
        use validate::{MarkNotice, RecordLaunch, Validate};

        for launch_at_close in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = item_file(dir.path());
            let end = validation_awaits_its_launch(&path, &dir.path().join("dev-validate-job"));
            let launch = Request::Validate(Validate::Launch(RecordLaunch {
                round_id: end.round_id.clone(),
                run_dir: end.run_dir.clone(),
                launch: agent_runtime::effects::job::Launch::Started {
                    runner: "systemd".into(),
                    unit: Some("validation.service".into()),
                    pid: None,
                    start: None,
                    line: "runner=systemd unit=validation.service".into(),
                },
            }));
            let launch = std::cell::Cell::new(Some(launch));
            let write_launch = || {
                if let Some(request) = launch.take() {
                    apply(&path, &request, &env(), LOCK).unwrap();
                }
            };
            let mark = Request::Validate(Validate::Mark(MarkNotice {
                round_id: end.round_id.clone(),
                run_dir: end.run_dir.clone(),
                owner: "sent".into(),
            }));
            let close = Request::Validate(Validate::End(end));
            let (close_writer, mark_writer): (&dyn Fn(), &dyn Fn()) = if launch_at_close {
                (&write_launch, &|| {})
            } else {
                (&|| {}, &write_launch)
            };
            apply_interleaved(&path, &close, &env(), LOCK, None, close_writer).unwrap();
            apply_interleaved(&path, &mark, &env(), LOCK, None, mark_writer).unwrap();
            let stage = item(&path).stages.pop().unwrap();
            assert_eq!(stage.end, Some(NOW_SECS - 1));
            assert_eq!(stage.outcome, Some(state::StageOutcome::Pass));
            assert_eq!(stage.notice.unwrap().owner, "sent");
            assert_eq!(
                stage.job.unwrap().unit.as_deref(),
                Some("validation.service")
            );
        }
    }

    #[test]
    fn a_validation_job_yields_to_a_reconcile_that_closes_first() {
        use validate::{Validate, Validated};

        let dir = tempfile::tempdir().unwrap();
        let path = item_file(dir.path());
        let end = validation_awaits_its_launch(&path, &dir.path().join("dev-validate-job"));
        let reconcile = Request::ReconcileRound(ReconcileRound {
            round_id: end.round_id.clone(),
        });
        let reconcile = std::cell::Cell::new(Some(reconcile));
        let first_close = std::cell::Cell::new(None);
        let close = Request::Validate(Validate::End(end));
        let result = apply_interleaved(&path, &close, &env(), LOCK, None, &|| {
            if let Some(request) = reconcile.take() {
                apply(&path, &request, &env(), LOCK).unwrap();
                first_close.set(item(&path).stages.pop());
            }
        })
        .unwrap();
        let Report::Validate(ended) = result.report else {
            panic!()
        };
        let Validated::End(ended) = *ended else {
            panic!()
        };
        assert!(!ended.closed_now);
        assert_eq!(ended.outcome, Some(state::StageOutcome::Stopped));
        let stage = item(&path).stages.pop().unwrap();
        assert_eq!(stage.end, Some(NOW_SECS));
        assert!(stage.notice.as_ref().unwrap().owed());
        assert_eq!(Some(stage), first_close.into_inner());
    }

    #[test]
    fn a_validation_job_honors_a_stop_recorded_before_its_close_commits() {
        use validate::{RecordStop, Validate};

        let dir = tempfile::tempdir().unwrap();
        let path = item_file(dir.path());
        let end = validation_awaits_its_launch(&path, &dir.path().join("dev-validate-job"));
        let stop = std::cell::Cell::new(Some(Request::Validate(Validate::Stop(RecordStop {
            round_id: end.round_id.clone(),
            run_dir: end.run_dir.clone(),
        }))));
        let close = Request::Validate(Validate::End(end));
        apply_interleaved(&path, &close, &env(), LOCK, None, &|| {
            if let Some(request) = stop.take() {
                apply(&path, &request, &env(), LOCK).unwrap();
            }
        })
        .unwrap();
        let stage = item(&path).stages.pop().unwrap();
        assert_eq!(stage.stop.unwrap().at, NOW_SECS);
        assert_eq!(stage.end, Some(NOW_SECS - 1));
        assert_eq!(stage.outcome, Some(state::StageOutcome::Stopped));
        let notice = stage.notice.unwrap();
        assert!(notice.owed());
        assert!(
            notice
                .text
                .split_whitespace()
                .any(|word| word == "state=stopped")
        );
    }

    /// A model recovery's claim, a predecessor stop's keep and a round's
    /// reconcile judge the record they commit against: where another writer
    /// moves it between the read and the store, the moved record is judged
    /// again and answers with that writer's state, never `record-changed`.
    #[test]
    fn a_transition_that_judges_its_record_judges_a_moved_snapshot_again() {
        let dir = tempfile::tempdir().unwrap();
        let bound = serde_json::json!({
            "launch": {"pid": 41, "start": "ticks:41"},
            "launched_at": "2026-11-12T10:00:00Z",
        });
        // Another writer's one edit of the record at `path`, in the gap.
        let moved = std::cell::Cell::new(false);
        let writer = |path: &Path, edit: fn(&mut Document)| {
            if !moved.replace(true) {
                let mut doc = object(path);
                edit(&mut doc);
                fs::write(path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
            }
        };

        // A claim whose switch another claimant started in the gap.
        let fleet_path = fleet_file(dir.path());
        let mut doc = object(&fleet_path);
        let mut lane = doc["lanes"][0].clone();
        lane["item"] = "KEN-R".into();
        lane["status"] = "running".into();
        lane["launch"] = bound["launch"].clone();
        lane["launched_at"] = bound["launched_at"].clone();
        lane["model_check"] = serde_json::json!({
            "outcome": "switched", "session_id": "current",
            "launch_identity": bound, "recovery_started": false,
        });
        doc.insert("lanes".to_owned(), Value::Array(vec![lane]));
        fs::write(&fleet_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let claim = Request::RecoverLaneModel(Box::new(lane_model::RecoverLaneModel {
            item: "KEN-R".to_owned(),
            session: "current".to_owned(),
            launch_identity: bound.clone(),
            mark: None,
            limit: Some(3),
        }));
        let refused = apply_interleaved(&fleet_path, &claim, &env(), LOCK, None, &|| {
            writer(&fleet_path, |doc| {
                doc["lanes"][0]["model_check"]["recovery_started"] = true.into();
            });
        })
        .unwrap_err();
        assert_eq!(refused.key(), "model-recovery-unbound", "{refused}");

        // A keep whose handoff another switch took in the gap.
        moved.set(false);
        let item_path = item_file(dir.path());
        let mut doc = object(&item_path);
        doc.insert(
            "handoff".to_owned(),
            serde_json::json!({"session_id": "current", "cause": "model-switched"}),
        );
        doc.insert(
            "model_checks".to_owned(),
            serde_json::json!({"current": {"launch_identity": bound}}),
        );
        fs::write(&item_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let keep = Request::StopModelPredecessor(Box::new(lane_model::StopModelPredecessor {
            session: "current".to_owned(),
            launch_identity: bound,
            file: dir.path().join("lane-host-pid"),
            leader: agent_runtime::process::Identity {
                pid: 41,
                start: "ticks:41".to_owned(),
            },
            job: true,
            failure: Some(lane_model::StopFailure {
                cause: "timeout".to_owned(),
                pid: Some(41),
                exit: 0,
            }),
        }));
        let applied = apply_interleaved(&item_path, &keep, &env(), LOCK, None, &|| {
            writer(&item_path, |doc| {
                doc["handoff"]["session_id"] = "later".into();
            });
        })
        .unwrap();
        let Report::StopModelPredecessor(kept) = applied.report else {
            panic!("{:?}", applied.report)
        };
        assert!(!kept.written, "{kept:?}");
        let doc = object(&item_path);
        assert_eq!(doc["handoff"]["session_id"], "later");
        assert!(doc["handoff"].get("stop_failure").is_none(), "{doc:?}");

        // A reconcile whose run's own job closed the stage in the gap, as a
        // job a `validate stop` signalled closes it beside the stop's
        // reconcile.
        moved.set(false);
        let dir = tempfile::tempdir().unwrap();
        let item_path = item_file(dir.path());
        let round_id = item(&item_path).dev_round_id.unwrap();
        let run_dir = dir.path().join("dev-validate-gone");
        let mut doc = object(&item_path);
        let stages = doc["stages"].as_array_mut().unwrap();
        stages.push(serde_json::json!({
            "kind": "validate", "round_id": round_id, "start": NOW_SECS - 10, "run_dir": run_dir,
        }));
        fs::write(&item_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let reconcile = Request::ReconcileRound(ReconcileRound {
            round_id: round_id.clone(),
        });
        let applied = apply_interleaved(&item_path, &reconcile, &env(), LOCK, None, &|| {
            writer(&item_path, |doc| {
                doc["stages"][1]["end"] = (NOW_SECS - 1).into();
                doc["stages"][1]["outcome"] = "pass".into();
            });
        })
        .unwrap();
        let Report::ReconcileRound(reconciled) = applied.report else {
            panic!("{:?}", applied.report)
        };
        assert!(reconciled.runs.is_empty(), "{reconciled:?}");
        let stage = &item(&item_path).stages[1];
        assert_eq!(stage.outcome, Some(state::StageOutcome::Pass));
        assert_eq!(stage.end, Some(NOW_SECS - 1));
    }
}
