//! The live effects an operation's intent names, run against the host and
//! recorded through `record-outcome`.
//!
//! A transition persists an intent and returns [`crate::ops::Effect`]; this
//! module turns that intent into a real launch, stop or succession on the
//! fleet's tmux server through `agent-runtime`, observes how far it got, and
//! applies a [`agent_runtime::journal::RecordOutcome`] with the outcome it saw. It starts
//! no process of its own beyond that crate's one runner, reads process and
//! native-session identity only through it, and never kills by name: a stop
//! whose recorded identity no longer matches records `unconfirmed`, never a
//! second effect.
//!
//! Every effect runs through one [`agent_runtime::effects::Operation`] handle per intent:
//! the handle owns the intent's recorded obligation set and
//! every primitive that acts on the host, writes the record before each
//! action and before each wait, and is consumed by
//! the one terminal outcome the effect reaches. Nothing in `launch` or `stop`
//! names an obligation, builds a set or calls a tmux, process, observe,
//! session, receipt or job primitive: the set and its tokens are private to
//! that handle, which `lane_operation` alone opens here, and the compiler's
//! `disallowed-methods` list (`clippy.toml`) refuses the primitives outside it. The pane an effect
//! opens registers itself;
//! every process and pane read is three-valued;
//! the identity a receipt proves, or the judge first reads, is the one
//! identity every later read, publication and retirement of that attempt
//! uses; the one reading that confirms a launch or lets a brief be delivered
//! is the judge's `idle` or `working` with the harness itself in the pane's
//! foreground. A delivered brief is confirmed from the runner's
//! own native session file, bound once before the paste.
//!
//! A launch confirms when
//! the harness holds the pane and is drawn at its composer or working within
//! the bound, fails when its pane is gone (the exec'd harness exited), and is
//! unconfirmed when the pane stands but neither was read within the bound. A
//! stop confirms when the recorded identity is gone after the exact
//! TERM/KILL, and is unconfirmed on an identity mismatch. A succession
//! checks every precondition and brings its runner to the composer before it
//! retires the predecessor, so a failure there leaves the predecessor in
//! control (`failed`); after retirement it delivers the held brief, confirms
//! the runner recorded that turn in its own session file, reads the runner's
//! identity and publishes it, and a failure there is a
//! recoverable stopped transition (`unconfirmed` with the runner kept), never
//! a second controller.
//!
//! The effects are grouped by what they do to the host: `launch` opens a
//! lane's window and confirms the harness in it, `stop` ends a lane's owned
//! processes and window, and a controller's start, stop or succession goes to
//! agent-runtime's controller engine (`controller::run`). This module
//! holds what they share: the run context, the dispatch, the launch spec and
//! command, the reconcile dispatch and the record reads. Every enum read
//! here is matched by its variants; the lint below holds that over the whole
//! module tree.

#![deny(clippy::wildcard_enum_match_arm)]

mod close;
mod coverage;
mod grants;
pub mod lane_model;
#[allow(
    clippy::disallowed_methods,
    reason = "the lane operation is orch's one opener of the engine's handle and the owner of a close's worktree, validation and lane store acts"
)]
mod lane_operation;
mod launch;
pub mod relaunch;
mod stop;

pub use close::{Closed, Word as CloseWord, close_lane, owned_landing};
pub(crate) use close::{LandingGithub, account_room, owned_landing_with_github, room_measured};
pub use grants::hosted_worker_token;
pub(crate) use grants::{
    claude_credential_forked, linked_seats, seat_view_path, writable_beside_checkout,
};
pub use lane_operation::follow_base;
pub(crate) use lane_operation::{
    FRESH_PRESERVE_REFUSAL, preservation_held, provider_close_pending, retire_preserve_refusal,
};
pub(crate) use launch::start_brief;

pub(crate) fn legacy_mailbox_root<'a>(
    checkout: &'a crate::state::LaunchCheckout,
    view: &Path,
) -> Result<Option<&'a Path>> {
    use lane_operation::{LaneOperation, ViewCheckout};

    let git = LaneOperation::view_checkout(&checkout.root, view)?;
    if checkout.common.is_none() && !matches!(git, ViewCheckout::Direct(_)) {
        return Ok(None);
    }
    LaneOperation::view_mailbox_destination(&checkout.root, checkout.common.as_deref(), &git, view)
        .map(|destination| Some(destination.unwrap_or(&checkout.root)))
}

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use agent_runtime::harness::Harness;
use agent_runtime::protocol::Outcome;
use agent_runtime::reading::Reading;
use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::ops::lane::TmuxLaunchRoute;
use crate::ops::{self, Applied, OutcomeRecorded, Report, Request};
use crate::settings::Settings;
use crate::state::{self, Lane, LaneMembers, LaneStatus};
use crate::watch::hosted;
use agent_runtime::clock::Clock;
use agent_runtime::controller::effect as controller;
use agent_runtime::intent::EffectOp;
use agent_runtime::intent::Intent;
use agent_runtime::intent::TmuxEndpoint;
use agent_runtime::journal::Effect;
use agent_runtime::journal::Env;
use agent_runtime::record::Locking;
use agent_runtime::settings::LaunchHost;

use agent_runtime::effects::prepare::OpenerEnv;
use agent_runtime::effects::{Claimant, EffectOutcome, Identity, Target, job, read_intent};

/// The refusal `key` with its fields, as orch's error.
fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    Error::from(agent_runtime::Error::refused(key, fields))
}

/// What one effect run or reconcile acts with: the engine's run, which
/// every generic act reaches through the operation handle, and orch's
/// settings, which the lane and launch acts read.
struct Run<'a> {
    engine: agent_runtime::effects::Run<'a>,
    settings: &'a Settings,
    close_reads: lane_operation::CloseReads,
    confirmed_close: RefCell<Option<ConfirmedClose>>,
}

impl<'a> Run<'a> {
    fn new(
        path: &'a Path,
        settings: &'a Settings,
        env: &'a Env,
        locking: Locking,
        clock: &'a dyn Clock,
    ) -> Result<Run<'a>> {
        Ok(Self::with_reach(
            path,
            settings,
            fleet_reach(settings)?,
            env,
            locking,
            clock,
        ))
    }

    fn with_reach(
        path: &'a Path,
        settings: &'a Settings,
        reach: agent_runtime::effects::Reach,
        env: &'a Env,
        locking: Locking,
        clock: &'a dyn Clock,
    ) -> Self {
        Self {
            engine: engine_run(path, settings, reach, env, locking, clock),
            settings,
            close_reads: lane_operation::CloseReads::default(),
            confirmed_close: RefCell::default(),
        }
    }

    /// The recording boundary an outcome's operation names: a lane
    /// intent's is the lane operation's, a controller intent's the engine's.
    fn apply_outcome(&self, outcome: EffectOutcome) -> Result<Applied> {
        let written = match outcome.op() {
            EffectOp::LaunchSession | EffectOp::CloseResources => {
                lane_operation::apply_outcome(self, outcome)
            }
            EffectOp::RequestTransfer | EffectOp::StartController | EffectOp::StopController => {
                agent_runtime::effects::apply_outcome(&self.engine, outcome).map_err(Error::from)
            }
        }?;
        let applied = ops::outcome_applied(written)?;
        if let Report::RecordOutcome(recorded) = &applied.report
            && recorded.intent.op == EffectOp::CloseResources
            && recorded.recorded_now
            && recorded.reconciled.is_none()
            && recorded.intent.outcome == Outcome::Confirmed
            && let Some(lane) = recorded
                .lane
                .as_ref()
                .filter(|lane| lane.status == LaneStatus::Done)
        {
            // Only the writer that confirmed this attempt can post its saved gap.
            let members = LaneMembers::of(self.engine.path, &recorded.intent)?;
            let mut box_notes = Vec::new();
            if let (Some(gap), Some(comment)) = (members.box_gap, members.box_gap_comment) {
                box_notes.push(gap.note);
                box_notes.push(close::post_gap(self.settings, &comment));
            }
            let host_line = lane.provider_hosted().then(|| {
                hosted::closed_line(
                    recorded.intent.observation.as_ref(),
                    lane.extra.get("kept").and_then(Value::as_str),
                )
            });
            if host_line.is_some() || !box_notes.is_empty() {
                self.confirmed_close.replace(Some(ConfirmedClose {
                    item: lane.item.clone(),
                    host_line,
                    box_notes,
                }));
            }
        }
        Ok(applied)
    }
}

/// Follow-up from the write that confirmed a close, not from a later read of Done.
#[derive(Debug, Serialize)]
pub struct ConfirmedClose {
    pub item: String,
    pub host_line: Option<String>,
    pub box_notes: Vec<String>,
}

/// The engine's run over the record at `path`, filled from orch's settings:
/// the engine's own keys as the one load read them, and orch's state
/// directory, close grace and the reach it was given as the arguments the
/// engine takes.
fn engine_run<'a>(
    path: &'a Path,
    settings: &'a Settings,
    reach: agent_runtime::effects::Reach,
    env: &'a Env,
    locking: Locking,
    clock: &'a dyn Clock,
) -> agent_runtime::effects::Run<'a> {
    agent_runtime::effects::Run {
        speaker: "orch-runtime",
        path,
        settings: &settings.engine,
        state_dir: settings.state_dir.clone(),
        close_grace: settings.close_grace.clone(),
        reach,
        env,
        locking,
        clock,
        outcome_arm: ops::engine_outcome_arm,
        job_words,
    }
}

/// The fleet's own mailbox, with no server: what a watch's start named; in
/// any other process the mailbox program and main checkout of the checkout
/// these settings were read for. A validation notice needs no server, so a
/// caller that sends only notices reads no environment and asks nothing.
pub fn fleet_mailbox(settings: &Settings) -> agent_runtime::effects::Reach {
    match &settings.reach {
        Some(reach) => agent_runtime::effects::Reach {
            socket: None,
            ..reach.clone()
        },
        None => agent_runtime::effects::Reach {
            mail_program: settings.lane_mail_cli.clone(),
            mail_root: settings.roots.common.clone(),
            notice_to: agent_runtime::effects::NoticeAudience::Owner,
            socket: None,
        },
    }
}

/// The fleet's own mailbox and tmux server: what a watch's start named;
/// in any other process [`fleet_mailbox`] and the server its own `$TMUX`
/// names, else the user's default. A watch is started detached and inherits
/// its directory and environment from whatever started it, so only its
/// start names them. A server that cannot be read refuses
/// `tmux-server-unnamed` with the read's cause before any server is asked.
pub fn fleet_reach(settings: &Settings) -> Result<agent_runtime::effects::Reach> {
    let socket = match &settings.reach {
        Some(reach) => reach.socket.clone(),
        None => Some(
            agent_runtime::host::ambient_socket()
                .map_err(|e| refused("tmux-server-unnamed", &[("cause", e.key())]))?,
        ),
    };
    Ok(agent_runtime::effects::Reach {
        socket,
        ..fleet_mailbox(settings)
    })
}

enum LaunchEndpoint {
    Exact {
        server: agent_runtime::host::Server,
        create_session: bool,
    },
    Restart {
        previous: agent_runtime::host::Server,
        controller: Option<agent_runtime::host::Server>,
    },
}

/// The exact endpoint a local launch was admitted to use. `None` keeps
/// the run's original reach and its startup contract.
#[allow(
    clippy::disallowed_methods,
    reason = "a legacy controller socket needs a read to distinguish an absent server from an unbound live one"
)]
fn local_launch_endpoint(
    run: &Run<'_>,
    route: TmuxLaunchRoute,
    overseer: Option<&agent_runtime::controller::Overseer>,
    departed: &[TmuxEndpoint],
    restart: bool,
) -> Result<Option<LaunchEndpoint>> {
    if let Some(relaunch::LaunchReach::Preflight(server)) = &run.settings.lane_relaunch {
        return Ok(Some(LaunchEndpoint::Exact {
            server: server.clone(),
            create_session: false,
        }));
    }
    if matches!(route, TmuxLaunchRoute::Fresh)
        && run
            .settings
            .reach
            .as_ref()
            .is_some_and(|reach| reach.socket.is_some())
    {
        return Ok(None);
    }
    use agent_runtime::effects::{Observed, endpoint_server, fleet_sockets, overseer_socket};
    let socket = overseer.and_then(overseer_socket);
    let controller = overseer
        .map(agent_runtime::controller::Overseer::tmux_endpoint)
        .transpose()?
        .flatten()
        .map(|endpoint| endpoint.server())
        .transpose()?;
    match route {
        TmuxLaunchRoute::Recorded { server } => {
            let on_controller = socket.as_ref() == Some(&server.socket);
            Ok(Some(if restart && on_controller {
                LaunchEndpoint::Restart {
                    previous: server,
                    controller,
                }
            } else {
                LaunchEndpoint::Exact {
                    server,
                    create_session: on_controller,
                }
            }))
        }
        TmuxLaunchRoute::Legacy { pid, start } => {
            if restart
                && let Some(server) = controller.filter(|server| {
                    u64::from(server.pid) == pid && start.is_none_or(|start| start == server.start)
                })
            {
                return Ok(Some(LaunchEndpoint::Restart {
                    previous: server.clone(),
                    controller: Some(server),
                }));
            }
            let candidates =
                fleet_sockets(departed, socket.clone(), run.engine.reach.socket.clone());
            match candidates.server(pid, start)? {
                Observed::Present(server) => Ok(Some(LaunchEndpoint::Exact {
                    create_session: socket.as_ref() == Some(&server.socket),
                    server,
                })),
                Observed::Gone { cause } | Observed::Unobservable { cause } => {
                    Err(refused(cause, &[("server", &pid.to_string())]))
                }
            }
        }
        TmuxLaunchRoute::Unread => Err(refused("lane-tmux-reach-unread", &[])),
        TmuxLaunchRoute::Fresh => {
            if let Some(overseer) = overseer
                && overseer.herdr()?.is_some()
            {
                // The newest departure still standing keeps the fleet
                // together; one that ended is passed over, and with none
                // left the run's own reach serves.
                for endpoint in departed {
                    match endpoint_server(endpoint) {
                        Observed::Present(server) => {
                            return Ok(Some(LaunchEndpoint::Exact {
                                server,
                                create_session: true,
                            }));
                        }
                        Observed::Gone { .. } => {}
                        Observed::Unobservable { cause } => {
                            return Err(refused(
                                cause,
                                &[("socket", &endpoint.socket.display().to_string())],
                            ));
                        }
                    }
                }
                return Ok(None);
            }
            let Some(socket) =
                socket.filter(|socket| run.engine.reach.socket.as_ref() != Some(socket))
            else {
                return Ok(None);
            };
            if let Some(server) = controller {
                return Ok(Some(LaunchEndpoint::Exact {
                    server,
                    create_session: true,
                }));
            }
            agent_runtime::host::server(&socket)?;
            Err(refused(
                "controller-tmux-reach-unread",
                &[("socket", &socket.display().to_string())],
            ))
        }
    }
}

fn recorded_controller_reach(path: &Path) -> Result<agent_runtime::effects::ControllerReach> {
    recorded_watch(path).map(|(reach, _)| reach)
}

/// The fleet record's controller reach and, where it binds an engine
/// terminal, that terminal; a missing record records neither.
fn recorded_watch(
    path: &Path,
) -> Result<(
    agent_runtime::effects::ControllerReach,
    Option<agent_runtime::host::HerdrTerminal>,
)> {
    match agent_runtime::effects::fleet_view(path) {
        Ok(view) => {
            let bound = match &view.overseer {
                Some(overseer) => overseer.herdr()?.map(|binding| binding.terminal),
                None => None,
            };
            Ok((view.controller_reach()?, bound))
        }
        Err(agent_runtime::Error::RecordMissing { .. }) => Ok(Default::default()),
        Err(error) => Err(error.into()),
    }
}

fn controller_reach(
    settings: &Settings,
    socket: Option<&Path>,
    host: LaunchHost,
) -> Result<agent_runtime::effects::Reach> {
    let named = settings
        .reach
        .as_ref()
        .and_then(|reach| reach.socket.clone());
    let socket = socket.map(Path::to_path_buf).or(named);
    if socket.is_none() && host == LaunchHost::Tmux {
        return fleet_reach(settings);
    }
    Ok(agent_runtime::effects::Reach {
        socket,
        ..fleet_mailbox(settings)
    })
}

/// A watch with explicit reach can run away from the fleet. Its lane
/// duties still check each target's exact recorded server.
pub fn watch_reach(path: &Path, settings: &Settings) -> Result<agent_runtime::effects::Reach> {
    watch_route(path, settings).map(|(reach, _)| reach)
}

/// The controller a watch reaches, as its readiness judges it.
#[derive(Debug, Clone)]
pub enum WatchController {
    Tmux,
    /// On the engine: the terminal the fleet record binds, whose core the
    /// watch reads, or none where the record binds none.
    Engine(Option<agent_runtime::host::HerdrTerminal>),
}

/// [`watch_reach`] with the controller it resolved, read from the one
/// record, so the watch's readiness judges the controller its delivery
/// reaches.
pub fn watch_route(
    path: &Path,
    settings: &Settings,
) -> Result<(agent_runtime::effects::Reach, WatchController)> {
    let (recorded, bound) = recorded_watch(path)?;
    let host = reached_host(&recorded, settings)?;
    let reach = watch_controller_reach(settings, &recorded, host)?;
    Ok((reach, watch_controller_on(host, bound)))
}

/// The controller the watch over the fleet record at `path` reaches, as
/// [`watch_route`] resolves it.
pub fn watch_controller(path: &Path, settings: &Settings) -> Result<WatchController> {
    let (recorded, bound) = recorded_watch(path)?;
    Ok(watch_controller_on(
        reached_host(&recorded, settings)?,
        bound,
    ))
}

fn watch_controller_on(
    host: LaunchHost,
    bound: Option<agent_runtime::host::HerdrTerminal>,
) -> WatchController {
    match host {
        LaunchHost::Tmux => WatchController::Tmux,
        LaunchHost::Herdr => WatchController::Engine(bound),
    }
}

/// The recorded controller's host, else the launch preference where the
/// record names none.
fn reached_host(
    recorded: &agent_runtime::effects::ControllerReach,
    settings: &Settings,
) -> Result<LaunchHost> {
    match recorded.current_host() {
        Some(host) => Ok(host),
        None => Ok(settings.engine.launch_host.get()?),
    }
}

fn watch_controller_reach(
    settings: &Settings,
    recorded: &agent_runtime::effects::ControllerReach,
    host: LaunchHost,
) -> Result<agent_runtime::effects::Reach> {
    let socket = settings
        .reach
        .as_ref()
        .and_then(|reach| reach.socket.as_deref())
        .or_else(|| recorded.fleet_socket())
        .or_else(|| recorded.current_socket());
    let reach = controller_reach(settings, socket, host)?;
    if host == LaunchHost::Tmux {
        reach.socket()?;
    }
    Ok(reach)
}

/// orch's own `job` command for an intent's detached job, after the
/// executable: the job reaches the mailbox and the server its launcher was
/// given, named on its own command line.
fn job_words(run: &agent_runtime::effects::Run, intent: &str) -> Vec<String> {
    let mut words = vec![
        "--state-dir".to_owned(),
        run.state_dir.display().to_string(),
        "job".to_owned(),
        "--file".to_owned(),
        run.path.display().to_string(),
        "--intent".to_owned(),
        intent.to_owned(),
    ];
    words.extend(agent_runtime::controller::run::reach_words(&run.reach));
    words
}

/// How far a request's live effect got in this process: its outcome
/// recorded here, or handed to the detached job that runs a transfer or a
/// stop, whose outcome a later read or reconcile
/// sees. Serialized as the record-outcome transition or as the job's start,
/// untagged, so a recorded effect reads as the transition itself.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Effected {
    Recorded(Applied),
    Started(job::JobStarted),
}

/// Whether `request` names a live effect: one this module runs or hands to
/// a job once the request's transition persisted it.
fn has_live_effect(request: &Request) -> bool {
    match request {
        Request::LaunchLane(_)
        | Request::CloseOwnedResources(_)
        | Request::RequestTransfer(_)
        | Request::StartController(_)
        | Request::StopController(_) => true,
        Request::BeginRound(_)
        | Request::RecordValidationAdmission(_)
        | Request::ClaimIntent(_)
        | Request::AcceptResult(_)
        | Request::RecordVerification(_)
        | Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::CloseLane(_)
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
        | Request::RecordQaDecision(_)
        | Request::RecoverLaneModel(_)
        | Request::StopModelPredecessor(_) => false,
    }
}

/// Send the notices earlier outcomes still owe, before a request with a
/// live effect is persisted: the continuation a crash
/// between an outcome's write and its send left behind. It runs before the
/// request's own transition, so its mark is a write of its own and never
/// part of the request's; a mark the store refused is returned for the
/// reply and never fails the request. A request with
/// no live effect walks nothing.
pub fn send_owed_notices(
    path: &Path,
    request: &Request,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<Vec<job::NoticeUnmarked>> {
    if !has_live_effect(request) {
        return Ok(Vec::new());
    }
    let run = engine_run(path, settings, fleet_mailbox(settings), env, locking, clock);
    job::send_owed_notices(&run).map_err(Error::from)
}

/// Send once more the notices whose send got no answer, the watch
/// heartbeat's retry; a mark the store refused is returned for its line.
pub fn send_unanswered_notices(
    path: &Path,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<Vec<job::NoticeUnmarked>> {
    let run = Run::new(path, settings, env, locking, clock)?;
    job::send_unanswered_notices(&run.engine).map_err(Error::from)
}

/// What a reconcile answers: the committed outcome of every open intent it
/// completed or marked, the open intents it could not, and the owed
/// notices of closed intents it sent whose mark the store refused.
#[derive(Debug, Serialize)]
pub struct ReconcileRun {
    pub reconciled: Vec<Applied>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub confirmed_closes: Vec<ConfirmedClose>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<IntentRefused>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices_unmarked: Vec<job::NoticeUnmarked>,
    // The directive sends settled from their kept receipts, and the owed
    // ones no kept receipt could settle.
    #[serde(flatten)]
    pub directive_sends: crate::send::Settled,
    /// Absent where the controller record had nothing to heal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller: Option<ControllerHeal>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ControllerHeal {
    Healed(agent_runtime::controller::ControllerAdopted),
    Refused { refusal: String, detail: String },
}

/// Run the effect a just-persisted intent names and record its outcome, or
/// reconcile an intent a repeated request found open, or hand a transfer to
/// its detached job. The returned value is the `record-outcome` transition,
/// so a caller sees the committed record, or the job's start. A request
/// with no live effect returns `None`.
pub fn run(
    path: &Path,
    request: &Request,
    report: &Report,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<Option<Effected>> {
    let mut launch;
    let request = if let (Request::RequestTransfer(original), Report::RequestTransfer(transfer)) =
        (request, report)
        && let Effect::Persisted { intent } = &transfer.effect
    {
        let mut prepared = original.clone();
        prepared.successor = transfer.pending.clone();
        launch = Request::RequestTransfer(prepared);
        if let Some(brief) = crate::ops::successor::overseer_defaults(&mut launch, path)? {
            brief.write().map_err(|error| Error::Persisted {
                intent: intent.id.clone(),
                error: Box::new(error),
            })?;
        }
        &launch
    } else {
        request
    };
    let Some(effect) = live_effect(report) else {
        return Ok(None);
    };
    let run = if matches!(
        request,
        Request::StartController(_) | Request::StopController(_) | Request::RequestTransfer(_)
    ) {
        let recorded = recorded_controller_reach(path)?;
        let (host, socket) = if matches!(
            (request, effect),
            (Request::StartController(_), Effect::Persisted { .. })
        ) {
            (settings.engine.launch_host.get()?, recorded.fleet_socket())
        } else {
            (
                recorded.current_host().unwrap_or(LaunchHost::Tmux),
                recorded.current_socket(),
            )
        };
        Run::with_reach(
            path,
            settings,
            controller_reach(settings, socket, host)?,
            env,
            locking,
            clock,
        )
    } else {
        Run::new(path, settings, env, locking, clock)?
    };
    run_effect(&run, request, effect).map(Some)
}

fn run_configured<'a>(
    request: &Request,
    report: &Report,
    run: impl FnOnce() -> Result<Run<'a>>,
) -> Result<(Option<Effected>, Option<ConfirmedClose>)> {
    let Some(effect) = live_effect(report) else {
        return Ok((None, None));
    };
    let run = run()?;
    let effected = run_effect(&run, request, effect)?;
    Ok((Some(effected), run.confirmed_close.into_inner()))
}

/// The CLI waits for a newly admitted provider launch's reply while the
/// job owns the provider's process tree and the persisted intent.
pub struct HostedLaunchAnswer {
    pub reply: crate::protocol::Reply<Applied>,
    pub stderr: Option<std::fs::File>,
}

pub fn start_hosted_launch(
    path: &Path,
    request: &Request,
    report: &Report,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<Option<HostedLaunchAnswer>> {
    if let (Request::LaunchLane(request), Some(Effect::Persisted { intent })) =
        (request, live_effect(report))
        && request.hosted()
    {
        let run = Run::new(path, settings, env, locking, clock)?;
        return lane_operation::start_hosted_job(&run, intent, request).map(Some);
    }
    Ok(None)
}

/// The job runs the effect of the intent its caller already persisted.
pub fn run_hosted_launch_job(
    path: &Path,
    intent_id: &str,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<()> {
    let intent = read_intent(path, intent_id)?;
    if intent.op != EffectOp::LaunchSession {
        return Err(refused("job-intent-invalid", &[("intent", intent_id)]));
    }
    let run = Run::new(path, settings, env, locking, clock)?;
    lane_operation::run_hosted_job(&run, &intent)
}

/// The intent a persisted request's report names, where its operation has
/// a live effect.
pub fn persisted_intent(report: &Report) -> Option<&str> {
    live_effect(report).map(|effect| match effect {
        Effect::Reconciled { intent }
        | Effect::Persisted { intent }
        | Effect::Supersedes { intent } => intent.id.as_str(),
    })
}

fn live_effect(report: &Report) -> Option<&Effect> {
    Some(match report {
        Report::LaunchLane(l) => &l.effect,
        Report::CloseOwnedResources(c) => &c.effect,
        Report::RequestTransfer(t) => &t.effect,
        Report::StartController(s) => &s.effect,
        Report::StopController(s) => &s.effect,
        Report::Joined(_)
        | Report::BeginRound(_)
        | Report::RecordValidationAdmission(_)
        | Report::AdoptController(_)
        | Report::ClaimIntent(_)
        | Report::AcceptResult(_)
        | Report::RecordVerification(_)
        | Report::ReconcileRound(_)
        | Report::RecordHandoff(_)
        | Report::ResumeHandoff(_)
        | Report::ParkLane(_)
        | Report::ReserveLane(_)
        | Report::ReleaseLane(_)
        | Report::RecordOutcome(_)
        | Report::RecordPhase(_)
        | Report::RecordProgress(_)
        | Report::RecordLaneProgress(_)
        | Report::RecordDirectiveSend(_)
        | Report::RecordWallPauses(_)
        | Report::AdmitPaths(_)
        | Report::PruneRecords(_)
        | Report::Validate(_)
        | Report::RecordQueueWatch(_)
        | Report::RecoverLaneModel(_)
        | Report::StopModelPredecessor(_) => return None,
    })
}

/// The live effect `effect` names, run and recorded, or handed to its job.
fn run_effect(run: &Run, request: &Request, effect: &Effect) -> Result<Effected> {
    if let Some(hand_over) = hand_over_request(request) {
        return with_controller(run, |ctl| {
            agent_runtime::controller::run::live_effect(ctl, &hand_over, effect)
        })
        .map(|effected| match effected {
            agent_runtime::controller::run::Effected::Recorded(r) => {
                Effected::Recorded(recorded(*r))
            }
            agent_runtime::controller::run::Effected::Started(started) => {
                Effected::Started(started)
            }
        });
    }
    let intent = match effect {
        // A repeated request found an open intent: reconcile it rather than
        // start a second effect.
        Effect::Reconciled { intent } => {
            let Reconciled {
                applied,
                stale,
                done_sandbox,
                ..
            } = reconcile_intent(run, &intent.id, None)?;
            if intent.op == agent_runtime::intent::EffectOp::CloseResources
                && LaneMembers::of(run.engine.path, intent)?
                    .close
                    .as_ref()
                    .and_then(state::CloseGround::done_sandbox)
                    .is_some()
            {
                if let Some(sandbox) = done_sandbox {
                    let outcome = stop::stop_effect(run, &intent.id, &stale, Some(sandbox))?;
                    return run.apply_outcome(outcome).map(Effected::Recorded);
                }
                return Ok(Effected::Recorded(applied));
            }
            // A close whose reconcile still reads a stop to run, the
            // recorded identity live and unchanged or a recorded pane
            // present, is a stop never completed. The request asked for that
            // stop, and the stop is exact on the identity it reads, so the
            // repeat runs it rather than leaving the target with no route.
            if stop_route_open(&applied) {
                let outcome = match request {
                    // The stop this request reruns takes the reconcile's stale
                    // readings: one request counts each identity once.
                    Request::CloseOwnedResources(_) => {
                        Some(stop::stop_effect(run, &intent.id, &stale, None)?)
                    }
                    Request::LaunchLane(_) => None,
                    Request::RequestTransfer(_)
                    | Request::StartController(_)
                    | Request::StopController(_) => {
                        unreachable!("a controller request's effect is the hand-over's")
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
                    | Request::CloseLane(_)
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
                    | Request::RecordQaDecision(_)
                    | Request::RecoverLaneModel(_)
                    | Request::StopModelPredecessor(_) => {
                        unreachable!("a request without a live effect reports no effect")
                    }
                };
                if let Some(outcome) = outcome {
                    return run.apply_outcome(outcome).map(Effected::Recorded);
                }
            }
            return Ok(Effected::Recorded(applied));
        }
        // A close over an open launch intent.
        Effect::Supersedes { intent } => {
            let Request::CloseOwnedResources(close) = request else {
                unreachable!("only a close supersedes a launch")
            };
            return supersede_launch(run, close, &intent.id).map(Effected::Recorded);
        }
        Effect::Persisted { intent } => intent.clone(),
    };
    let outcome = match request {
        Request::LaunchLane(r) => launch::launch_effect(run, &intent, r),
        Request::CloseOwnedResources(_) => stop::stop_effect(run, &intent.id, &[], None),
        Request::RequestTransfer(_) | Request::StartController(_) | Request::StopController(_) => {
            unreachable!("a controller request's effect is the hand-over's")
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
        | Request::CloseLane(_)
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
        | Request::RecordQaDecision(_)
        | Request::RecoverLaneModel(_)
        | Request::StopModelPredecessor(_) => {
            unreachable!("a request without a live effect reports no effect")
        }
    }?;
    let applied = run.apply_outcome(outcome)?;
    Ok(Effected::Recorded(applied))
}

/// The job's side of a transfer or a stop, the hand-over's own: the intent
/// claimed and its effect run from the request the caller wrote beside the
/// record, reaching the mailbox and the server its launcher named.
pub fn run_job(
    path: &Path,
    intent_id: &str,
    reach: agent_runtime::effects::Reach,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<Applied> {
    let run = Run {
        engine: engine_run(path, settings, reach, env, locking, clock),
        settings,
        close_reads: lane_operation::CloseReads::default(),
        confirmed_close: RefCell::default(),
    };
    with_controller(&run, |ctl| {
        agent_runtime::controller::run::run_job(ctl, intent_id)
    })
    .map(recorded)
}

/// Register the controller a person opened by hand in the caller's own
/// pane after reading the fleet, then report the notices its turn-end
/// coverage owes.
pub fn register_controller(
    path: &Path,
    account: Option<&str>,
    settings: &Settings,
    locking: Locking,
) -> Result<Value> {
    load(path)?.into_fleet_matching(path, |_| false)?;
    let (mut reply, harness) = agent_runtime::effects::register_controller(
        path,
        account,
        &settings.engine,
        &settings.roots.common,
        locking,
    )?;
    // The command's reply names the adoption as the dispatcher reports it.
    let adopted: agent_runtime::controller::ControllerAdopted =
        serde_json::from_value(reply["adopted"].take())?;
    reply["adopted"] = serde_json::to_value(ops::adoption_applied(adopted))?;
    // A record proven to name this pane keeps fields the request left out,
    // so the coverage is judged on the record as written.
    let recorded: Option<agent_runtime::controller::Overseer> =
        agent_runtime::record::field(path, &load(path)?.doc, "controller")?;
    let word = |key: &str| {
        recorded
            .as_ref()
            .and_then(|o| o.extra.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let cwd = word("cwd").unwrap_or_default();
    let notices = coverage::coverage_notices(settings, harness, word("home").as_deref(), &cwd);
    if let Some(list) = reply["notices"].as_array_mut() {
        list.extend(notices.into_iter().map(Value::String));
    }
    Ok(reply)
}

/// Whether a reconciled close left a stop to run: the recorded identity
/// live under its recorded start (`stop: pending`), or a recorded pane
/// present whose foreground the close stops by (`pane: present`).
fn stop_route_open(applied: &Applied) -> bool {
    let Report::RecordOutcome(r) = &applied.report else {
        return false;
    };
    if r.intent.outcome != Outcome::Unconfirmed {
        return false;
    }
    let read = |key: &str| {
        r.intent
            .observation
            .as_ref()
            .and_then(|o| o.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    read("stop").as_deref() == Some("pending")
        || read("pane").as_deref() == Some("present")
        // The harness ended but the worktree's validation runs could not be
        // stopped, or its detached wake turn still runs: the repeat runs
        // that stop again.
        || read("validate").as_deref() == Some("stop-failed")
        || read("wake").as_deref() == Some("live")
        // The item's files or the provider's close the close's ground owes,
        // which only the close itself discharges.
        || read("close_out").as_deref() == Some("owed")
}

/// A close asked for over an open launch intent. The launch
/// is reconciled first: an outcome of its own leaves the lane as any close
/// finds it. One still unconfirmed with its pane present is closed `failed`
/// with `superseded-by-close`, since a hung launch would otherwise have
/// neither a close nor a relaunch, and the close then stops what that pane
/// holds. So is a cloud create the reconcile holds with its answer unknown,
/// which has no local process to stop: the close is the person's
/// settlement, its line naming the worktree whose session to check on
/// claude.ai/code and the time the create's bound ends, before which a
/// session it makes may still appear; and a cloud lane's worktree create or
/// push held so, its line naming the step and where it was asked. A launch
/// whose owner still runs, or cannot be read, is its owner's: a create it
/// is still inside may yet answer, so the close refuses `intent-open`, as it
/// does for one whose pane cannot be observed, which leaves nothing to stop
/// by. The close is then persisted through `operation`, the one store entry
/// of the effect files.
fn supersede_launch(
    run: &Run,
    close: &ops::CloseOwnedResources,
    launch_id: &str,
) -> Result<Applied> {
    let reconciled = reconcile_intent(run, launch_id, None)?;
    let Report::RecordOutcome(launch) = &reconciled.applied.report else {
        unreachable!("record-outcome returns its own report")
    };
    if launch.intent.open() {
        if reconciled.deferred {
            return Err(Error::Runtime(agent_runtime::Error::IntentOpen {
                intent: launch.intent.id.clone(),
                op: launch.intent.op.word(),
                target: launch.intent.target.clone(),
            }));
        }
        let present = launch
            .intent
            .observation
            .as_ref()
            .and_then(|o| o.get("observed"))
            .and_then(Value::as_str)
            == Some("present");
        let (cloud, answer_by) = if let Some(agent_runtime::intent::Phase::CloudCreate {
            worktree,
            answer_by,
        }) = &launch.intent.phase
        {
            (Some(worktree.clone()), answer_by.clone())
        } else {
            (None, None)
        };
        let preparing = if let Some(agent_runtime::intent::Phase::Preparing { step, at }) =
            &launch.intent.phase
        {
            Some(json!({"step": step, "at": at}))
        } else {
            None
        };
        if !present && cloud.is_none() && preparing.is_none() {
            return Err(Error::Runtime(agent_runtime::Error::IntentOpen {
                intent: launch.intent.id.clone(),
                op: launch.intent.op.word(),
                target: launch.intent.target.clone(),
            }));
        }
        let pane = launch
            .intent
            .phase
            .as_ref()
            .and_then(|p| p.opened())
            .and_then(|opened| opened.tmux())
            .map(|pane| pane.pane.clone());
        // The pane passes to the close that follows, which stops what it
        // holds: nothing is closed or signalled here, so the
        // launch intent ends refused with its handles untouched.
        let operation = lane_operation::open(run, &launch.intent)?;
        let mut outcome = operation.refuse(
            "superseded-by-close",
            json!({"reconcile": "launch", "pane": pane, "cloud_create": cloud, "answer_by": answer_by, "preparing": preparing}),
        );
        launch::keep_launcher_readings(&mut outcome, launch.intent.observation.as_ref());
        run.apply_outcome(outcome)?;
    }
    // The launch intent is closed either way: the close now persists its
    // own intent and runs, as a close with nothing open does.
    let applied = lane_operation::persist_close(run, close)?;
    let Report::CloseOwnedResources(persisted) = &applied.report else {
        unreachable!("a close request reports a close")
    };
    let Effect::Persisted { intent } = &persisted.effect else {
        unreachable!("the launch intent was closed above and no close stood open")
    };
    let outcome = stop::stop_effect(run, &intent.id, &[], None)?;
    run.apply_outcome(outcome)
}

/// The launcher's record of the fleet watch's start, beside the fleet state.
const WATCH_RUNNER_FILE: &str = "oversee-watch.runner";
/// The watch's stderr file beside the fleet state, appended on every start.
pub(crate) const WATCH_ERR_FILE: &str = "oversee-watch.err";

/// The fleet watch's files as a controller start's companion keeps them,
/// beside the fleet state at `path`, its claim the watch's own record there.
fn watch_files(path: &Path) -> agent_runtime::Result<controller::CompanionFiles> {
    let paths = crate::watch::claim::Paths::of(path)?;
    Ok(controller::CompanionFiles {
        record: paths.dir.join(WATCH_RUNNER_FILE),
        stderr: paths.dir.join(WATCH_ERR_FILE),
        claim: Claimant {
            path: paths.pid,
            state: paths.state.display().to_string(),
        },
    })
}

/// The fleet watch's command line over the fleet state at `path`:
/// `program`, `watch run --file <path>`, `flags`, then the reach
/// [`fleet_reach`] answers in this process.
pub fn watch_argv(
    path: &Path,
    settings: &Settings,
    program: &[String],
    flags: &[String],
) -> Result<Vec<String>> {
    let reach = watch_reach(path, settings)?;
    Ok(watch_words(path, program, flags)
        .into_iter()
        .chain(agent_runtime::controller::run::reach_words(&reach))
        .collect())
}

/// `program`'s `watch run` over the fleet state at `path` with `flags`,
/// before any reach words: the words a controller start's request carries,
/// which [`companion_reach`] gives its reach.
pub fn watch_words(path: &Path, program: &[String], flags: &[String]) -> Vec<String> {
    let file = path.display().to_string();
    program
        .iter()
        .cloned()
        .chain(["watch", "run", "--file", &file].map(str::to_owned))
        .chain(flags.iter().cloned())
        .collect()
}

/// Start the fleet watch, [`watch_argv`], detached under the files a
/// controller start's companion keeps, launched as the recorded job `name`.
/// The launch's answer and its record.
pub fn start_watch(
    path: &Path,
    settings: &Settings,
    program: &[String],
    flags: &[String],
    name: &str,
) -> Result<(job::Launch, PathBuf)> {
    let argv = watch_argv(path, settings, program, flags)?;
    let files = watch_files(path)?;
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let launch = job::launch_command(name, &files.record, &argv, Some(&files.stderr));
    Ok((launch, files.record))
}

/// A controller start's companion watch reaches the mailbox and server the
/// start reaches: their flags join the watch words the request names, so
/// the detached watch finds neither from the directory or environment it
/// inherits. A start continuing no native session is a fleet's first start,
/// and its watch is told so with `--fresh`: the effect launches it only
/// once the controller stands and only where no watch lives, so the log an
/// earlier fleet left is emptied there and never under a live reader.
pub fn companion_reach(path: &Path, request: &mut Request, settings: &Settings) -> Result<()> {
    if let Request::StartController(r) = request
        && let Some(words) = &mut r.watch
    {
        let recorded = recorded_controller_reach(path)?;
        let host = recorded.launch_host(EffectOp::StartController, &settings.engine.launch_host)?;
        let reach = watch_controller_reach(settings, &recorded, host)?;
        words.extend(agent_runtime::controller::run::reach_words(&reach));
        if r.controller.resume.is_none() {
            words.push("--fresh".to_owned());
        }
    }
    Ok(())
}

/// The model a session declares to second-opinion's review, which judges
/// independence by it: a harness that fronts a selectable model (Copilot
/// CLI, Pi) has no other identity the review can read.
const REVIEW_MODEL: &str = "SECOND_OPINION_CURRENT_MODEL";

/// The variable a Codex session's turn-end context reader takes the
/// compaction settings of its own command from (`turnend/marks.rs`).
const COMPACTION_OVERRIDES: &str = "ORCH_COMPACTION_OVERRIDES";

/// What every orch launch hands its session beside the builder's words:
/// the opener's own declaration cleared, so a session
/// never answers as its opener, and the model the launch pins declared to
/// the review where the review cannot detect the harness itself. Claude
/// Code and Codex it detects, and a declaration there could only add a
/// refusal on an alias it does not fold to its harness. A launch pinning no
/// model declares none, and the review names that rather than guess.
fn opener_env(harness: Harness, model: Option<&str>) -> OpenerEnv {
    let mut opener = OpenerEnv {
        env: Default::default(),
        env_remove: vec![REVIEW_MODEL.to_owned()],
        compaction_env: Some(COMPACTION_OVERRIDES.to_owned()),
    };
    let review_detects = match harness {
        Harness::Claude | Harness::Codex => true,
        Harness::Copilot | Harness::Pi => false,
    };
    if !review_detects && let Some(model) = model.filter(|m| !m.is_empty()) {
        opener.env.insert(REVIEW_MODEL.to_owned(), model.to_owned());
    }
    opener
}

/// orch's settings as the hand-over reads them.
fn controller_settings(settings: &Settings) -> controller::Settings<'_> {
    controller::Settings {
        engine: &settings.engine,
        launch: &settings.launch,
        controller: &settings.controller,
        inherited: settings.inherited(),
        opener: opener_env,
        opener_session: lanes_session,
    }
}

/// The session the fleet's lanes open in, the record's `tmux.session`: the
/// one a controller opens in where neither its request nor the setting
/// names one.
fn lanes_session(path: &Path) -> agent_runtime::Result<Option<String>> {
    fleet_tmux_session(path).map_err(agent_runtime::Error::from)
}

/// The keys a controller request's effect reads, judged by the hand-over's
/// own list over orch's settings; a lane's or an item's request is none of
/// its.
pub fn judge_controller_settings(request: &Request, settings: &Settings) -> Result<()> {
    let Some(hand_over) = hand_over_request(request) else {
        return Ok(());
    };
    agent_runtime::controller::run::judge_settings(
        &controller_settings(settings),
        &settings.close_grace,
        &hand_over,
    )
    .map_err(Error::from)
}

/// `act` run over the hand-over's run on the same record: orch's settings
/// as the hand-over reads them, and the fleet watch as a start's companion.
fn with_controller<T>(
    run: &Run,
    act: impl FnOnce(&controller::Run) -> agent_runtime::Result<T>,
) -> Result<T> {
    let settings = controller_settings(run.settings);
    let ctl = controller::Run {
        engine: engine_run(
            run.engine.path,
            run.settings,
            run.engine.reach.clone(),
            run.engine.env,
            run.engine.locking,
            run.engine.clock,
        ),
        settings: &settings,
        companion: watch_files,
    };
    act(&ctl).map_err(Error::from)
}

/// orch's controller request as the hand-over's own, its body unchanged; a
/// lane's or an item's is none.
fn hand_over_request(request: &Request) -> Option<agent_runtime::controller::transition::Request> {
    use agent_runtime::controller::transition::Request as HandOver;
    match request {
        Request::RequestTransfer(r) => Some(HandOver::RequestTransfer(r.clone())),
        Request::StartController(r) => Some(HandOver::StartController(r.clone())),
        Request::StopController(r) => Some(HandOver::StopController(r.clone())),
        Request::LaunchLane(_)
        | Request::CloseOwnedResources(_)
        | Request::BeginRound(_)
        | Request::RecordValidationAdmission(_)
        | Request::ClaimIntent(_)
        | Request::AcceptResult(_)
        | Request::RecordVerification(_)
        | Request::VerifyHead(_)
        | Request::VerifyPr(_)
        | Request::VerifyReview(_)
        | Request::ApproveHead(_)
        | Request::CloseLane(_)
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
        | Request::RecordQaDecision(_)
        | Request::RecoverLaneModel(_)
        | Request::StopModelPredecessor(_) => None,
    }
}

/// The hand-over's outcome as orch's `record-outcome` report.
fn recorded(r: agent_runtime::controller::transition::OutcomeRecorded) -> Applied {
    Applied {
        kind: state::Kind::Fleet,
        report: Report::RecordOutcome(Box::new(OutcomeRecorded {
            intent: r.intent,
            recorded_now: r.recorded_now,
            lane: None,
            generation: r.generation,
            reconciled: r.reconciled,
        })),
    }
}

/// Re-observe every open intent on `path` by its recorded phase and
/// identity and complete or mark each, then send the notice any closed
/// intent still records owed. Nothing starts here that the intent did not
/// already record as its next step. An intent whose reconcile refused or
/// failed is reported in the reply by its cause and the walk goes on to
/// the next: one intent's refused write never fails
/// the verb or holds the others back.
pub fn reconcile(
    path: &Path,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
) -> Result<ReconcileRun> {
    let fleet = load(path)?.into_fleet_matching(path, |_| true)?;
    let recorded = engine_controller_reach(&fleet)?;
    let mut reconciled = Vec::new();
    let mut confirmed_closes = Vec::new();
    let mut refused = Vec::new();
    let mut listings = stop::HostListings::new();
    let mailbox = Run::with_reach(path, settings, fleet_mailbox(settings), env, locking, clock);
    let controller = controller_reach(
        settings,
        recorded.current_socket(),
        recorded.current_host().unwrap_or(LaunchHost::Tmux),
    )
    .map(|reach| Run::with_reach(path, settings, reach, env, locking, clock));
    let tmux = Run::new(path, settings, env, locking, clock);
    for intent in fleet.intents {
        let outcome = if intent.open() {
            let run = if intent.op.on_controller() {
                &controller
            } else {
                &tmux
            };
            let run = run.as_ref().map_err(|error| Error::Artifact {
                key: "intent-reach",
                cause: error.to_string(),
            });
            run.and_then(|run| {
                let outcome = reconcile_intent(run, &intent.id, Some(&mut listings))?;
                confirmed_closes.extend(run.confirmed_close.take());
                Ok(Some(outcome.applied))
            })
        } else {
            lane_operation::finish_abandoned_hosted_job(&mailbox, &intent).map(|_| None)
        };
        match outcome {
            Ok(Some(applied)) => reconciled.push(applied),
            Ok(None) => {}
            Err(e) => refused.push(IntentRefused {
                intent: intent.id,
                refusal: e.key().to_owned(),
                detail: e.to_string(),
            }),
        }
    }
    // The closed intents whose outcome still owes its notice are walked
    // too: the continuation a crash between the outcome's write and the
    // send left behind is run once here; a mark the
    // store refused goes into the reply.
    let notices_unmarked = job::send_owed_notices(&mailbox.engine)?;
    // A directive send whose mark the store refused stands owed with
    // its receipt kept beside the state; it is stamped here, never sent
    // again.
    let directive_sends = crate::send::settle(path, settings, env, locking)?;
    let controller = match agent_runtime::effects::heal_controller(
        path,
        &settings.engine,
        controller
            .as_ref()
            .ok()
            .and_then(|run| run.engine.reach.socket.as_deref()),
        locking,
    ) {
        Ok(None) => None,
        Ok(Some(adopted)) => Some(ControllerHeal::Healed(adopted)),
        Err(e) => Some(ControllerHeal::Refused {
            refusal: e.key().to_owned(),
            detail: e.to_string(),
        }),
    };
    Ok(ReconcileRun {
        reconciled,
        confirmed_closes,
        refused,
        notices_unmarked,
        directive_sends,
        controller,
    })
}

fn engine_controller_reach(
    fleet: &state::FleetState,
) -> Result<agent_runtime::effects::ControllerReach> {
    Ok(
        agent_runtime::effects::ControllerReach::recorded_with_departures(
            fleet.overseer.as_ref(),
            &fleet.intents,
            &fleet.lane_tmux_servers,
        )?,
    )
}

/// An open intent a reconcile could not complete or mark: the refusal's
/// key and its message, recorded in the reply. The
/// intent stands as it was for the next reconcile.
#[derive(Debug, Serialize)]
pub struct IntentRefused {
    pub intent: String,
    pub refusal: String,
    pub detail: String,
}

/// One intent reconciled: the committed outcome, and the identities the
/// reconcile read stale, which the stop the same request reruns takes as
/// already read.
struct Reconciled {
    applied: Applied,
    stale: Vec<Identity>,
    /// A matching Done sandbox observed without a provider effect.
    done_sandbox: Option<crate::watch::hosted::ListedSandbox>,
    /// The owner was live or unreadable: the reconcile recorded nothing and
    /// the intent stays the owner's.
    deferred: bool,
}

fn reconcile_intent(
    run: &Run,
    intent_id: &str,
    listings: Option<&mut stop::HostListings>,
) -> Result<Reconciled> {
    let mut intent = read_intent(run.engine.path, intent_id)?;
    if intent.op.on_controller() {
        return with_controller(run, |ctl| {
            agent_runtime::controller::run::reconcile_intent(ctl, intent_id)
        })
        .map(|r| Reconciled {
            applied: recorded(r),
            stale: Vec::new(),
            done_sandbox: None,
            deferred: false,
        });
    }
    if lane_operation::finish_abandoned_hosted_job(run, &intent)? {
        // The worker might have settled its intent before teardown won.
        intent = read_intent(run.engine.path, intent_id)?;
        if !intent.open() {
            return Ok(Reconciled {
                applied: ops::outcome_applied(agent_runtime::journal::OutcomeWritten {
                    intent,
                    recorded_now: false,
                    reconciled: None,
                    target: Default::default(),
                })?,
                stale: Vec::new(),
                done_sandbox: None,
                deferred: false,
            });
        }
    }
    // The owner the intent recorded at persist: a reconcile
    // that finds that process still live defers to it and records only the
    // observation, so a contender racing the owner before its first phase
    // never fails the intent out from under it. One it
    // cannot read defers the same way, with the cause. A dead
    // or absent owner (an intent may record none) lets the reconcile proceed,
    // and so does the reconciling process itself: the watch, which persists
    // a terminal close or a transfer and reconciles on the one runner thread
    // that ran the effect, has no effect of its own in flight beside it.
    let own = intent.owner.is_some() && intent.owner == run.engine.env.owner;
    match agent_runtime::effects::owner(&intent) {
        Reading::Live(_) if own => {}
        Reading::Live(_) => {
            return deferred(
                run,
                intent,
                json!({"note": agent_runtime::intent::OWNER_LIVE, "owner": "live"}),
            )
            .map(|applied| Reconciled {
                applied,
                stale: Vec::new(),
                done_sandbox: None,
                deferred: true,
            });
        }
        Reading::Unreadable { cause } => {
            return deferred(
                run,
                intent,
                json!({"note": agent_runtime::intent::OWNER_UNREAD, "owner": "unreadable", "cause": cause}),
            )
            .map(|applied| Reconciled {
                applied,
                stale: Vec::new(),
                done_sandbox: None,
                deferred: true,
            });
        }
        Reading::Gone => {}
    }
    let mut done_sandbox = None;
    let outcome = match intent.op {
        agent_runtime::intent::EffectOp::LaunchSession => {
            // The recorded launch can still be stopping its provider
            // descendants after its worker identity has gone.
            let runner = agent_runtime::record::job_record_path(&run.engine.state_dir, &intent.id);
            if !matches!(job::caller_bound_live(&runner), Reading::Gone) {
                return deferred(run, intent, json!({"note": "launch-job-unsettled"})).map(
                    |applied| Reconciled {
                        applied,
                        stale: Vec::new(),
                        done_sandbox: None,
                        deferred: true,
                    },
                );
            }
            launch::reconcile_launch(run, &intent)?
        }
        agent_runtime::intent::EffectOp::CloseResources => {
            stop::reconcile_close(run, &intent, listings, &mut done_sandbox)?
        }
        agent_runtime::intent::EffectOp::RequestTransfer
        | agent_runtime::intent::EffectOp::StartController
        | agent_runtime::intent::EffectOp::StopController => {
            unreachable!("a controller intent's reconcile is the hand-over's")
        }
    };
    let stale = outcome.stale_read();
    Ok(Reconciled {
        applied: run.apply_outcome(outcome)?,
        stale,
        done_sandbox,
        deferred: false,
    })
}

/// The reply a reconcile gives when it defers to the owner: the intent as
/// it stands, `unconfirmed` with `observation` on
/// it, and nothing written. The owner is live or unreadable, so the record
/// is its to move; a reconcile that wrote even its observation would move
/// the file under the owner for no change the owner made.
fn deferred(run: &Run, intent: Intent, observation: Value) -> Result<Applied> {
    let snapshot = load(run.engine.path)?;
    let mut intent = intent;
    intent.outcome = Outcome::Unconfirmed;
    intent.observation = Some(observation);
    Ok(Applied {
        kind: snapshot.kind,
        report: Report::RecordOutcome(Box::new(OutcomeRecorded {
            intent,
            recorded_now: false,
            lane: None,
            generation: None,
            reconciled: None,
        })),
    })
}

/// A state file as the effect files read it, `None` where no file stands:
/// their one entry to the store's reader outside the engine.
#[allow(
    clippy::disallowed_methods,
    reason = "the effect files' one read of a state file outside the engine's own"
)]
fn snapshot(path: &Path) -> Result<Option<state::Snapshot>> {
    state::load(path)
}

fn load(path: &Path) -> Result<state::Snapshot> {
    snapshot(path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing {
            path: path.to_path_buf(),
        })
    })
}

fn fleet(path: &Path) -> Result<state::FleetState> {
    load(path)?.into_fleet(path)
}

fn fleet_tmux_session(path: &Path) -> Result<Option<String>> {
    let snapshot = load(path)?;
    Ok(snapshot
        .doc
        .get("tmux")
        .and_then(|t| t.get("session"))
        .and_then(Value::as_str)
        .map(str::to_owned))
}

fn lane_for_intent(path: &Path, intent_id: &str) -> Result<(Lane, String)> {
    let read = lane_snapshot_for_intent(path, intent_id)?;
    Ok((read.lane, read.intent.target))
}

struct LaneIntentSnapshot {
    lane: Lane,
    intent: Intent,
    fleet_log: Vec<Value>,
    overseer: Option<agent_runtime::controller::Overseer>,
    lane_tmux_servers: Vec<TmuxEndpoint>,
}

fn lane_snapshot_for_intent(path: &Path, intent_id: &str) -> Result<LaneIntentSnapshot> {
    let body = load(path)?.into_fleet_matching(path, |intent| intent.id == intent_id)?;
    let intent = body.intents.into_iter().next().ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::IntentUnknown {
            id: intent_id.to_owned(),
        })
    })?;
    let lane = body
        .lanes
        .into_iter()
        .find(|l| l.item == intent.target)
        .ok_or_else(|| Error::LaneMissing {
            item: intent.target.clone(),
        })?;
    Ok(LaneIntentSnapshot {
        lane,
        intent,
        fleet_log: body.fleet_log,
        overseer: body.overseer,
        lane_tmux_servers: body.lane_tmux_servers,
    })
}

fn launch_intents_of(path: &Path, item: &str) -> Result<Vec<Intent>> {
    Ok(load(path)?
        .into_fleet_matching(path, |intent| {
            intent.op == EffectOp::LaunchSession && intent.target == item
        })?
        .intents)
}

/// Which harness runs the lane's pane: the one its launch intent selected,
/// which the lane records only once that launch confirms, else the lane's
/// own word; a lane relaunched keeps its earlier word until then.
fn pane_harness(path: &Path, lane: &Lane, launch: Option<&Intent>) -> Result<Option<Harness>> {
    let selection = match launch {
        Some(intent) => LaneMembers::of(path, intent)?.selection,
        None => None,
    };
    Ok(selection
        .as_ref()
        .map(|s| s.harness.as_str())
        .or(lane.harness.as_deref())
        .and_then(Harness::parse))
}
