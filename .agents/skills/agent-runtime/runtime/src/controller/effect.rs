//! The controller effects. A succession: every precondition before
//! retirement, the waiting runner holding its pane on the account its
//! launch named with its harness's own record of its session's start, the
//! screen read before the paste only to refuse a state the judge recognises
//! and as the logged last resort where no start record stands, the held
//! brief delivered and confirmed in the runner's own session file and the
//! runner still holding its pane after that turn, signed in,
//! all while the predecessor still runs; then the predecessor retired and
//! confirmed terminal, the runner's identity read and published. A start
//! runs the same steps with no predecessor to retire. A predecessor
//! with no recorded identity is proven terminal by the generation-bound exit
//! record or by its pane gone on the proven recorded server, never by
//! absence on a server that is not proven. The explicit stop
//! retires the controller exactly by identity. A transfer's and a stop's
//! effect run in the detached job of `crate::effects::job`; the controller cells
//! of the reconcile matrix complete any of them from the recorded phase. The
//! predecessor's recorded handles join the intent's set at the start of its
//! retirement, before the first signal, and every terminal outcome after
//! that consumes them with the runner's.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::transition::{PreLaunch, RequestTransfer, StartController, overseer_target};
use super::{Overseer, TransferCause};
use crate::accounts::{PickAnswer, PickRequest};
use crate::effects::Runner;
use crate::effects::prepare::{
    GATE_REFUSED, Inherited, Kept, LaunchHome, LaunchPurpose, Spec, Unready, accountless_kept,
    build_launch, build_runtimes, check_directory, check_program, idle, launch_home,
    pending_observation, read_brief,
};
use crate::effects::{
    Binding, Bootstrap, Claimant, Companion, ControllerRecovered as Recovered, EffectOutcome,
    Foreground, Identity, Observed, OpenRefusal, Operation, PaneRetirement, Polled, ProcessRead,
    Proof, Published, Recorded, Server, SessionFloor, State, Stop, Target, TurnConfirm,
    WindowClose, Wire, Word, close_idle_shell, opening_observation, overseer_target_of,
    read_intent, read_overseer,
};
use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::host;
use crate::intent::{
    BoundSession, EffectOp, Intent, LaunchIdentity, OpenedPane, Phase, TransferAbort, TransferStop,
};
use crate::launch::{
    AttemptedModel, COPILOT_MODEL_LIST_UNAVAILABLE, ClaudeSignIn, Compaction, LaunchCommand,
    Permission, Resume,
};
use crate::observe::{self, WallKind};
use crate::reading::Reading;
use crate::settings::LaunchHost;
use crate::settings::{ControllerSettings, EngineSettings, LaunchSettings};
use crate::stop::Kind;

/// What a controller effect reads beside the engine's run: the engine's,
/// the launch's and the hand-over's settings as the opener's load read
/// them, the homes an accountless launch inherits, and the opener's
/// environment for the launch the effect makes, asked with the harness and
/// the model that launch pins.
pub struct Settings<'a> {
    pub engine: &'a EngineSettings,
    pub launch: &'a LaunchSettings,
    pub controller: &'a ControllerSettings,
    pub inherited: Inherited<'a>,
    pub opener: fn(Harness, Option<&str>) -> crate::effects::prepare::OpenerEnv,
    /// The session the opener's own windows open in beside the record at
    /// the path, where neither the request nor the setting names one: read
    /// before the session the predecessor's pane stands in, `None` for an
    /// opener with no such session.
    pub opener_session: fn(&Path) -> Result<Option<String>>,
}

impl Settings<'_> {
    fn inherited(&self) -> Inherited<'_> {
        self.inherited
    }
}

/// Where a start's companion job keeps its launcher record, its stderr and
/// its claim, beside the record at the path it is given: the opener's,
/// since the companion is the opener's own job.
pub struct CompanionFiles {
    pub record: PathBuf,
    pub stderr: PathBuf,
    pub claim: Claimant,
}

type PickAccount<'a> = dyn Fn(&PickRequest) -> Result<PickAnswer> + 'a;

/// What one controller effect run or reconcile acts with: the engine's run,
/// which every generic act reaches through the operation handle, the
/// settings the launch reads, and where a start's companion keeps its
/// files.
pub struct Run<'a> {
    pub engine: crate::effects::Run<'a>,
    pub settings: &'a Settings<'a>,
    pub companion: fn(&Path) -> Result<CompanionFiles>,
    /// The account judge used by the opener's controller preference walk.
    pub pick_account: Box<PickAccount<'a>>,
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    Error::refused(key, fields)
}

fn launch_class(pending: &super::Pending) -> Result<Option<&str>> {
    let Some(class) = pending.extra.get("launch_model") else {
        return Ok(None);
    };
    let class = class.as_str().filter(|class| !class.is_empty());
    if class.is_none()
        || class != pending.class.as_deref()
        || !matches!(
            pending.harness.as_deref().and_then(Harness::parse),
            Some(Harness::Codex | Harness::Copilot)
        )
    {
        return Err(refused("launch-class-mismatch", &[]));
    }
    Ok(class)
}

fn class_account_room(run: &Run, pending: &super::Pending, model: Option<&str>) -> Result<()> {
    let Some(account) = &pending.account else {
        return Ok(());
    };
    let harness = Harness::named(pending.harness.as_deref().unwrap_or_default())?;
    let answer = (run.pick_account)(&PickRequest {
        model: model.map(str::to_owned),
        for_overseer: true,
        projected: true,
        lane: Some(account.clone()),
        binding_floor: true,
        opens_here: true,
        ..PickRequest::new(harness)
    })?;
    let reply = answer.reply();
    let cause = match &answer {
        PickAnswer::Lane(judged) | PickAnswer::Walled(judged) | PickAnswer::Unmeasured(judged) => {
            // A named controller read uses incumbent policy. Check the row's
            // standing for a new placement, as the replacement gate does.
            match super::views::placement_refusal(&judged.row, run.engine.env.now_secs) {
                Some(cause) => cause,
                None if judged.row.plan_ended() => "plan_ended",
                None => match &answer {
                    PickAnswer::Lane(_) => return Ok(()),
                    _ if model.is_none() => return Ok(()),
                    PickAnswer::Unmeasured(_)
                        if matches!(
                            pending.extra.get("scope").and_then(Value::as_str),
                            Some("unread" | "unmeasured")
                        ) =>
                    {
                        return Ok(());
                    }
                    _ => reply["answer"].as_str().unwrap_or("account-unjudged"),
                },
            }
        }
        _ => reply["record"]["cause"]
            .as_str()
            .or_else(|| reply["answer"].as_str())
            .unwrap_or("account-unjudged"),
    };
    Err(refused(
        "controller-model-account-unavailable",
        &[
            ("account", account),
            ("model", model.unwrap_or("class")),
            ("cause", cause),
        ],
    ))
}

/// The operation handle over a controller intent, its set started from the
/// controller operation's own bootstrap.
fn open<'a>(run: &'a Run<'a>, intent: &Intent) -> Result<Operation<'a>> {
    let Some(bootstrap) = Bootstrap::controller(intent.op) else {
        unreachable!("a controller operation has its own start")
    };
    Operation::open(&run.engine, intent, bootstrap)
}

/// The companion a start's request names, `words` its command line,
/// launched beside the record under the opener's files.
fn watch_companion<'w>(run: &Run, words: &'w [String]) -> Result<Companion<'w>> {
    let files = (run.companion)(run.engine.path)?;
    Ok(Companion {
        argv: words,
        name: format!("watch-{}", run.engine.env.iso().replace(['-', ':'], "")),
        record: files.record,
        stderr: files.stderr,
        claim: files.claim,
    })
}

/// Which controller lifetime a succession effect serves: a transfer retires
/// the recorded predecessor; a start has none to retire and refuses over a
/// controller it reads live.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Transfer,
    Start,
}

impl Mode {
    fn of(op: EffectOp) -> Mode {
        match op {
            EffectOp::RequestTransfer => Mode::Transfer,
            EffectOp::StartController => Mode::Start,
            EffectOp::LaunchSession | EffectOp::CloseResources | EffectOp::StopController => {
                unreachable!("a succession reconcile is dispatched for a transfer or a start")
            }
        }
    }

    fn answer_wait(self, settings: &EngineSettings) -> Result<Option<Duration>> {
        match self {
            // The controller job budget includes the launch margin beyond
            // short pane checks. A model response can take that long even
            // after the composer records the prompt.
            Self::Transfer => super::run::job_bound(settings).map(Some),
            Self::Start => Ok(None),
        }
    }
}

/// A `failed` succession outcome before retirement, the predecessor left in
/// control: the `record-outcome` transfer-failed arm restores the pending
/// this request overwrote, since `retired` is false. The set the succession
/// recorded must be discharged, else the intent holds with what stands.
fn failed_before_retirement(operation: Operation, note: &str) -> EffectOutcome {
    operation.settle(Word::Failed, json!({"retired": false, "note": note}))
}

/// The same, with the reading's cause beside the note.
fn failed_before_retirement_cause(operation: Operation, note: &str, cause: &str) -> EffectOutcome {
    operation.settle(
        Word::Failed,
        json!({"retired": false, "note": note, "cause": cause}),
    )
}

/// A refusal a precondition met, as the outcome: its key is the note and
/// the values it acted on (the program and operation of an external
/// failure, the path of a missing directory) stand beside it, so the record
/// says what failed without the host's own text.
fn failed_before_retirement_refused(operation: Operation, e: &Error) -> EffectOutcome {
    let fields: serde_json::Map<String, Value> = crate::protocol::Refusal::from(e)
        .fields
        .into_iter()
        .map(|(k, v)| (k, Value::from(v)))
        .collect();
    operation.settle(
        Word::Failed,
        json!({"retired": false, "note": e.key(), "fields": fields}),
    )
}

/// The runner's identities, where the attempt recorded any, each read through
/// the one identity reader and discharged by its own read, never by the
/// pane's disappearance.
fn read_runner(
    operation: &mut Operation,
    opened: &OpenedPane,
    runner: Option<&Identity>,
) -> Result<()> {
    let mut read = Vec::new();
    for identity in opened.identity.iter().chain(runner) {
        if read.contains(&identity) {
            continue;
        }
        read.push(identity);
        operation.read_process(identity)?;
    }
    Ok(())
}

/// The runner's pane and identity on the wire, so `record-outcome` keeps
/// them for a reconcile.
fn runner_wire(opened: &OpenedPane, identity: Option<&Identity>) -> LaunchIdentity {
    LaunchIdentity {
        pane: opened.tmux().map(|tmux| tmux.pane.clone()),
        server: opened.tmux().map(|tmux| tmux.server),
        server_start: opened.tmux().map(|tmux| tmux.server_start),
        pid: identity.map(|i| i.pid as u64),
        start: identity.map(|i| i.start.clone()),
    }
}

fn held_runner_wire(operation: &Operation, opened: &OpenedPane, runner: Option<&Identity>) -> Wire {
    let phase = operation.controller_phase();
    let opened = phase.and_then(Phase::opened).unwrap_or(opened);
    let identity = phase.and_then(recorded_runner);
    Wire {
        launch: Some(runner_wire(opened, identity.as_ref().or(runner))),
        session_id: phase
            .and_then(Phase::bound_session_id)
            .map(str::to_owned)
            .or_else(|| opened.session_id.clone()),
        server_start: opened.tmux().map(|tmux| tmux.server_start),
        server_socket: opened.tmux().map(|tmux| tmux.socket.clone()),
        ..Wire::default()
    }
}

/// The outcome of abandoning the waiting runner before retirement with the
/// predecessor in control: the runner stopped exactly and its window closed
/// through the handle, then `failed` once every obligation is discharged
/// (`runner` says what the stop found), `unconfirmed` with the cause while
/// any stands, the runner's pane and identity kept on the intent for a later
/// reconcile.
fn abandoned_before_retirement(
    operation: Operation,
    opened: &OpenedPane,
    identity: Option<&Identity>,
    pane: &Runner,
    target: Option<&Target>,
    note: &str,
) -> Result<EffectOutcome> {
    abandon_runner(
        operation,
        opened,
        identity,
        pane,
        target,
        TransferAbort::new(note, note),
    )
}

fn abandon_runner(
    mut operation: Operation,
    opened: &OpenedPane,
    identity: Option<&Identity>,
    pane: &Runner,
    target: Option<&Target>,
    abort: TransferAbort,
) -> Result<EffectOutcome> {
    let abort = record_transfer_abort(&mut operation, abort)?;
    let wire = held_runner_wire(&operation, opened, identity);
    let stop = stop_runner(&mut operation, pane, target, identity)?;
    let cleanup = operation.cleanup_cause().map(str::to_owned);
    operation.read_receipt()?;
    let mut observation = abort_fields(&abort);
    observation["retired"] = json!(false);
    observation["runner"] = json!(stop);
    if let Some(progress) = operation.transfer() {
        observation["predecessor_stop"] = json!(progress.stop);
    }
    if let Some(cause) = cleanup {
        observation["cleanup"] = json!({"cause": cause});
    }
    let mut outcome = operation.settle(Word::Failed, observation);
    if !outcome.ended() {
        outcome.annotate("runner", json!("unsettled"));
        outcome = outcome.with_wire(wire);
    }
    Ok(outcome)
}

/// The abandon before retirement with the fields of `observation` beside
/// its note.
fn abandoned_noting(
    operation: Operation,
    opened: &OpenedPane,
    runner: &Identity,
    pane: &Runner,
    target: &Target,
    note: &str,
    observation: Value,
) -> Result<EffectOutcome> {
    abandon_runner(
        operation,
        opened,
        Some(runner),
        pane,
        Some(target),
        abort_with_observation(note, observation),
    )
}

/// The runner's pane read gone before retirement: `failed` once the runner's
/// identity is read gone with it, the predecessor in control; the identity
/// read live or unread holds the intent with it.
fn runner_gone_before_retirement(
    mut operation: Operation,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    note: &str,
    cause: &'static str,
) -> Result<EffectOutcome> {
    read_runner(&mut operation, opened, runner)?;
    operation.read_receipt()?;
    operation.read_standing_processes()?;
    Ok(operation.settle(
        Word::Failed,
        json!({"retired": false, "note": note, "runner": "gone", "cause": cause}),
    ))
}

/// The runner's pane read gone after retirement, the whole recorded set
/// consumed: the runner's identity read, its pane closed where it still
/// stands, the predecessor's identity read and its own window closed on the
/// proven server, each discharged by its own evidence. `successor-exited`
/// once every one settles, else the set kept `unconfirmed` with the cause.
fn successor_exited(
    mut operation: Operation,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    session_id: Option<String>,
    retired: &Retired,
    cause: &'static str,
) -> Result<EffectOutcome> {
    read_runner(&mut operation, opened, runner)?;
    let mut observation = json!({"cause": cause, "note": "successor-exited"});
    if let Observed::Present(Runner::Tmux(pane)) = operation.observe_runner(opened)?
        && let Ok(token) = operation.standing_pane(pane)
        && let Some(cause) = operation.retire_pane(token)?.unreadable_cause()
    {
        observation["cleanup"] = json!({"cause": cause});
    }
    failed_after_retirement(
        operation,
        opened,
        runner,
        session_id,
        retired,
        observation,
        false,
    )
}

fn failed_after_retirement(
    mut operation: Operation,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    session_id: Option<String>,
    retired: &Retired,
    mut observation: Value,
    keep_recovery: bool,
) -> Result<EffectOutcome> {
    let mut wire = held_runner_wire(&operation, opened, runner);
    wire.session_id = wire.session_id.or(session_id);
    operation.read_receipt()?;
    operation.read_standing_processes()?;
    if let Some(prior) = crate::effects::predecessor_identity(retired.overseer) {
        operation.read_process(&prior)?;
    }
    if keep_recovery {
        operation.return_recovery_pane(retired.overseer)?;
    } else {
        operation.close_overseer_window(retired.overseer)?;
    }
    observation["retired"] = json!(true);
    observation["retired_by"] = json!(retired.by);
    let mut outcome = operation.settle(Word::Failed, observation);
    if !outcome.ended() {
        outcome = outcome.with_wire(wire);
    }
    Ok(outcome)
}

/// An `unconfirmed` succession outcome after retirement: a recoverable
/// stopped transition, the runner carried under `overseer.pending.runner`
/// for a reconcile.
fn unconfirmed_after_retirement(
    operation: Operation,
    opened: &OpenedPane,
    identity: Option<&Identity>,
    session_id: Option<String>,
    note: &str,
    by: &str,
    observation: Value,
) -> EffectOutcome {
    let mut observation = observation;
    observation["retired"] = json!(true);
    observation["retired_by"] = json!(by);
    observation["note"] = json!(note);
    let mut wire = held_runner_wire(&operation, opened, identity);
    wire.session_id = wire.session_id.or(session_id);
    operation.hold(observation).with_wire(wire)
}

fn successor_turn_refusal(
    successor: &Successor,
    kind: Option<Kind>,
    reason: &'static str,
) -> TransferAbort {
    match kind {
        Some(Kind::Auth) => TransferAbort {
            account: successor
                .named_account()
                .1
                .or_else(|| successor.seat.clone()),
            ..TransferAbort::new("successor-not-signed-in", "auth-wall")
        },
        Some(Kind::Usage) => TransferAbort {
            stop_kind: kind,
            ..TransferAbort::new("successor-not-up", "usage-wall")
        },
        kind => {
            let note = if kind == Some(Kind::Provider) {
                "successor-not-up"
            } else {
                "successor-turn-failed"
            };
            TransferAbort {
                stop_kind: kind,
                ..TransferAbort::new(note, reason)
            }
        }
    }
}

fn abort_with_observation(note: &str, observation: Value) -> TransferAbort {
    let Value::Object(mut diagnostics) = observation else {
        return TransferAbort::new(note, note);
    };
    diagnostics.remove("note");
    let cause = diagnostics.remove("cause");
    let cause = cause.as_ref().and_then(Value::as_str).unwrap_or(note);
    TransferAbort {
        account: diagnostics
            .remove("account")
            .and_then(|v| v.as_str().map(str::to_owned)),
        stop_kind: diagnostics
            .remove("stop_kind")
            .and_then(|v| serde_json::from_value(v).ok()),
        diagnostics,
        ..TransferAbort::new(note, cause)
    }
}

fn abort_fields(abort: &TransferAbort) -> Value {
    let mut fields = Value::Object(abort.diagnostics.clone());
    fields["note"] = json!(abort.note);
    if abort.note != "successor-not-ready" || abort.cause != abort.note {
        fields["cause"] = json!(abort.cause);
    }
    if let Some(account) = &abort.account {
        fields["account"] = json!(account);
    }
    if let Some(kind) = abort.stop_kind {
        fields["stop_kind"] = json!(kind);
    }
    fields
}

fn startup_evidence(note: &str, observation: Value, noted: &Map<String, Value>) -> TransferAbort {
    let mut abort = abort_with_observation(note, observation);
    for (field, value) in noted {
        abort
            .diagnostics
            .entry(field.clone())
            .or_insert_with(|| value.clone());
    }
    abort
}

fn startup_refusal(
    operation: &Operation,
    successor: &Successor,
    opened: &OpenedPane,
    polled: &Polled,
    noted: &Map<String, Value>,
) -> TransferAbort {
    let (note, observation) = match polled {
        Polled::Pending {
            state: State::Asking { dialog },
            ..
        } if *dialog != observe::Dialog::AutoModeMigration && dialog.step().is_some() => (
            "successor-asking",
            json!({"step": dialog.step(), "account": successor.named_account().1}),
        ),
        Polled::Pending {
            reading,
            state,
            screen_tail,
            ..
        } => {
            let mut observation = pending_observation(reading, state);
            if state.auto_mode_migration() {
                observation["cause"] = json!(observe::AUTO_MODE_MIGRATION_OPEN);
            }
            observation["screen_tail"] = json!(screen_tail);
            if let (Some(fields), Value::Object(session)) = (
                observation.as_object_mut(),
                successor.session_now(operation, opened),
            ) {
                fields.extend(session);
            }
            ("successor-not-ready", observation)
        }
        Polled::Gone => ("successor-exited", json!({"cause": "pane-gone"})),
        Polled::Unobservable { cause } => ("successor-unobservable", json!({"cause": cause})),
        Polled::Ready { .. } => unreachable!("a ready runner has no startup refusal"),
    };
    startup_evidence(note, observation, noted)
}

/// The home a successor keeps where no account names one, the lane
/// launch's own rule (`launch::accountless_kept`) deciding it: the
/// pending's `home` first, in the mode the pending names it, which is the Pi
/// root a Pi successor keeps whatever account bills it, or for the other
/// harnesses the home a resumed session stands under (the pending's own
/// rule); `served` is the home the fleet server hands its panes. An
/// account names its own home, but a resumed Claude session's implicit
/// default, which its account names as a path (`successor::resumed`).
fn kept(
    settings: &Settings,
    pending: &crate::controller::Pending,
    harness: Harness,
    served: Option<&Path>,
) -> Option<Kept> {
    let home = pending.home.as_deref().map(|home| Kept {
        home: PathBuf::from(home),
        named: !pending.home_implicit,
    });
    match (harness, pending.account.is_some()) {
        (Harness::Pi, _) => accountless_kept(&settings.inherited(), harness, home, served),
        (Harness::Claude, true) => home.filter(|kept| !kept.named && pending.resume.is_some()),
        (Harness::Codex | Harness::Copilot, true) => None,
        (Harness::Claude | Harness::Codex | Harness::Copilot, false) => accountless_kept(
            &settings.inherited(),
            harness,
            home.filter(|_| pending.resume.is_some()),
            served,
        ),
    }
}

/// What a succession resolved about its successor before anything opened,
/// and what a reconcile rebuilds from the record: the harness, the home its
/// native session is read under, the home the launch names and the account
/// it bills, its working directory and the typed launch fields the command
/// is built from.
#[derive(Clone)]
struct Successor {
    harness: Harness,
    target: Target,
    home: PathBuf,
    named: Option<PathBuf>,
    /// The launch clears the harness's home variable (`LaunchHome.cleared`).
    cleared: bool,
    account: Option<PathBuf>,
    cwd: PathBuf,
    model: Option<String>,
    effort: Option<String>,
    permission: Option<Permission>,
    extra_args: Vec<String>,
    /// The native session the launch continues, where the pending names
    /// one: its file must stand under `home` before the window opens.
    resume: Option<String>,
    /// That session's file, which a Pi launch continues by.
    resume_file: Option<PathBuf>,
    /// The account the pending names, the one the published controller's
    /// seat is on, and the account records' root it is recorded under.
    seat: Option<String>,
    account_state: crate::settings::Judged<PathBuf>,
    /// The sign-in of the named Claude account the launch bills, the one
    /// answer the succession judged it by.
    claude_sign_in: Option<ClaudeSignIn>,
}

impl Successor {
    /// The successor `pending` names, with every precondition a succession
    /// reads before retirement: the harness word, the working directory and
    /// the account it spends, which must exist, and the home it runs under,
    /// prepared by the lane launch's own rule (`launch::launch_home`) with
    /// its trust record and harness gate, on the home it keeps (`kept`):
    /// `served` is the home the fleet server its window opens on hands its
    /// panes. A named account billing Claude, a Pi `pi-claude/` seat among
    /// them, or Codex must hold a sign-in at `now`
    /// ([`crate::accounts::usage::sign_in`]) before any trust record is
    /// written into it, so an account with none is no candidate and is left
    /// as it was, and a refusal names a declared file; a sign-in nothing
    /// here reads is the first turn's to judge, said in the note that comes
    /// back. The launch signs in by the answer the judgement read. The
    /// program and brief are checked by the effect that builds the command.
    fn from_pending(
        settings: &Settings,
        pending: &crate::controller::Pending,
        served: Option<&Path>,
        now: u64,
    ) -> std::result::Result<(Successor, Option<Value>), Unready> {
        use crate::accounts::usage::{self, SignIn, TokenFiles};
        let (harness, cwd) = Self::checked(pending)?;
        let billed = harness.billed(pending.model.as_deref().unwrap_or_default());
        let (note, claude_sign_in) = match (billed, pending.account.as_deref()) {
            (Some(billed @ (Harness::Claude | Harness::Codex)), Some(account)) => {
                let files = match billed {
                    Harness::Claude => usage::token_files(&settings.controller.account_tokens)?,
                    Harness::Codex | Harness::Copilot | Harness::Pi => TokenFiles::none(),
                };
                let answer = usage::sign_in(billed, account, &files, now);
                let note = match &answer {
                    SignIn::TokenFile(file) => {
                        Some(json!({"token_file": file.display().to_string()}))
                    }
                    SignIn::Unjudged { cause } => Some(json!({"unjudged": cause})),
                    SignIn::StoredLogin | SignIn::Missing { .. } => None,
                };
                let launch = answer.launch(account, &files)?;
                (note, (billed == Harness::Claude).then_some(launch))
            }
            (Some(Harness::Claude | Harness::Codex | Harness::Copilot | Harness::Pi) | None, _) => {
                (None, None)
            }
        };
        let kept = kept(settings, pending, harness, served);
        // A Claude launch on a kept implicit default names no config dir,
        // whatever account bills it.
        let homed = match (harness, &kept) {
            (Harness::Claude, Some(_)) => None,
            (Harness::Claude | Harness::Codex | Harness::Copilot | Harness::Pi, _) => {
                pending.account.as_deref()
            }
        };
        let mut homes = launch_home(
            &settings.inherited(),
            harness,
            homed,
            pending.model.as_deref(),
            kept.as_ref(),
            &cwd,
            LaunchPurpose::Controller {
                bypass: crate::launch::full_bypass(
                    harness,
                    pending
                        .permission
                        .map_or_else(|| settings.launch.permission.get(), Ok)?,
                    &pending.extra_args,
                ),
            },
        )?;
        // The implicit default a resumed session ran on is its store, which
        // the `HOME` its command pins makes the child's.
        if homes.cleared
            && pending.resume.is_some()
            && let Some(kept) = &kept
        {
            homes.sessions = Some(kept.home.clone());
        }
        let successor = Successor {
            claude_sign_in,
            ..Self::of(settings, pending, harness, cwd, homes)?
        };
        Ok((successor, note))
    }

    /// The successor `pending` names once its runner opened, for a
    /// reconcile: the same preconditions and the home its launch recorded
    /// on the opening (an opening that recorded none, the pending's
    /// account). The opening also preserves an implicit Claude home; the
    /// pending record names any seat billed separately from that home.
    /// Reconcile neither prepares trust nor builds a launch command.
    fn opened(
        settings: &Settings,
        pending: &crate::controller::Pending,
        opened: &OpenedPane,
    ) -> Result<Successor> {
        let (harness, cwd) = Self::checked(pending)?;
        let home = opened
            .home
            .as_deref()
            .or(pending.account.as_deref())
            .map(PathBuf::from)
            .or_else(|| crate::effects::default_home(harness));
        let account = if harness.account_var(pending.model.as_deref()) != harness.home_var() {
            pending.account.as_deref().map(PathBuf::from)
        } else {
            None
        };
        let homes = LaunchHome {
            sessions: home.clone(),
            named: if opened.home_implicit { None } else { home },
            cleared: opened.home_implicit,
            account,
            trust: None,
        };
        Self::of(settings, pending, harness, cwd, homes)
    }

    /// The harness word and the working directory, and the account where
    /// the pending names one, each standing.
    fn checked(pending: &crate::controller::Pending) -> Result<(Harness, PathBuf)> {
        let harness = pending
            .harness
            .as_deref()
            .and_then(Harness::parse)
            .ok_or_else(|| {
                refused(
                    "harness-unknown",
                    &[("harness", pending.harness.as_deref().unwrap_or_default())],
                )
            })?;
        let cwd = PathBuf::from(pending.cwd.clone().unwrap_or_default());
        check_directory("cwd-missing", &cwd)?;
        if let Some(account) = pending.account.as_deref() {
            check_directory("account-missing", Path::new(account))?;
        }
        Ok((harness, cwd))
    }

    fn of(
        settings: &Settings,
        pending: &crate::controller::Pending,
        harness: Harness,
        cwd: PathBuf,
        homes: LaunchHome,
    ) -> Result<Successor> {
        let home = homes
            .sessions
            .ok_or_else(|| refused("home-unresolved", &[("harness", harness.name())]))?;
        Ok(Successor {
            harness,
            target: Target::new(&settings.engine.harness_binaries, harness)?,
            home,
            named: homes.named,
            cleared: homes.cleared,
            account: homes.account,
            cwd,
            model: pending.model.clone(),
            effort: pending.effort.clone(),
            permission: pending.permission,
            extra_args: pending.extra_args.clone(),
            resume: pending.resume.clone(),
            resume_file: pending.resume_file.as_deref().map(PathBuf::from),
            seat: pending.account.clone().filter(|a| !a.is_empty()),
            account_state: settings.engine.account_state.clone(),
            claude_sign_in: None,
        })
    }

    /// Record the seat of the controller published into the record at
    /// `record`, its harness `leader`, where its pending names an account.
    fn sit(&self, record: &Path, leader: &Identity) -> Result<()> {
        let Some(account) = &self.seat else {
            return Ok(());
        };
        crate::group::seat(&self.account_state.get()?, record, leader, account)
    }

    /// The launch the successor runs, built from its typed fields through
    /// agent-runtime's one builder: the prepared home and the billed account
    /// as the launch's rule resolved them; the caller's permission posture
    /// and words are kept, the
    /// harness's own compaction off where it has a word for it, since orch's
    /// handoff mark judges the window, and the brief held for delivery once
    /// the runner is at its composer. A resume continues the recorded session in the
    /// harness's own resume form and fixes no fresh id. The account's
    /// sign-in rides to the builder, which clears what would outrank it and
    /// exports a declared token file for the harness alone.
    fn command(
        &self,
        settings: &Settings,
        session_id: Option<&str>,
        copilot: Option<&crate::confine::CopilotLaunch>,
        operation: &Operation,
        class: Option<&str>,
    ) -> Result<(LaunchCommand, Option<AttemptedModel>)> {
        let compaction = match self.harness.compaction_off_words() {
            Some(_) => Compaction::Off,
            None => Compaction::Native,
        };
        let (mut intent, _) = build_launch(
            settings.launch,
            settings.engine,
            &Spec {
                harness: self.harness,
                home: self.named.as_deref(),
                account: self.account.as_deref(),
                model: self.model.as_deref(),
                effort: self.effort.as_deref(),
                agent: Some(crate::launch::CONTROLLER_AGENT),
                cwd: &self.cwd,
                brief: None,
                permission: self.permission,
                question_tool: settings.controller.question_tool.get()?.for_controller(),
                compaction,
                session_id: match &self.resume {
                    Some(_) => None,
                    None => session_id,
                },
                extra_args: &self.extra_args,
                opener: &(settings.opener)(self.harness, self.model.as_deref()),
                claude_sign_in: self.claude_sign_in.clone(),
            },
        )?;
        if let Some(copilot) = copilot {
            intent.program = Some(copilot.program().to_owned());
        }
        if self.cleared {
            intent.env_remove.push(self.harness.home_var().to_owned());
            // The implicit default is read under `HOME`: a resumed session
            // keeps the store and `.claude.json` it ran with, whatever
            // `HOME` the resume's caller or the fleet server holds.
            if self.resume.is_some() {
                let user_home = self.home.parent().ok_or_else(|| {
                    refused("home-unresolved", &[("harness", self.harness.name())])
                })?;
                intent
                    .env
                    .insert("HOME".to_owned(), user_home.display().to_string());
            }
        }
        if let Some(id) = &self.resume {
            intent.resume = Some(Resume {
                session_id: id.clone(),
                session_file: self.resume_file.clone(),
            });
        }
        let Some(class) = class else {
            return Ok((operation.build_local(&mut intent)?, None));
        };
        if self.harness == Harness::Copilot {
            intent.use_copilot_stored_login(&self.home);
        }
        let account = self
            .seat
            .as_deref()
            .or(self.home.to_str())
            .unwrap_or("native-default");
        let model = operation.resolve_local_launch_model(&mut intent, class, account)?;
        intent.model = Some(model.selector.clone());
        intent
            .env
            .extend((settings.opener)(self.harness, intent.model.as_deref()).env);
        if self.harness == Harness::Copilot {
            intent.use_copilot_stored_login(&self.home);
        }
        Ok((crate::launch::build(&intent)?, Some(model)))
    }

    /// The runner's own native session file: the file its id names, or the
    /// one lead session for its cwd that appeared since the window opened
    /// and stood in no baseline before it. A neighbour in the same home and
    /// directory is never a candidate.
    fn bind_session(&self, operation: &Operation, opened: &OpenedPane) -> Result<Binding> {
        let Some(id) = &opened.session_id else {
            return operation.appeared_session(self.harness, &self.home, &self.cwd, opened);
        };
        // A harness that fixes the id names a fresh session's file before it
        // exists. A resumed session's is the file its id finds, which the
        // resume's own check found and may stand in another project folder
        // than the fixed path. Any other id names its file only once it is
        // found by that id, read three-valued within the launch bound.
        let Some(fixed) = crate::effects::fixed_file(self.harness, &self.home, &self.cwd, id)
        else {
            return operation.id_session(self.harness, &self.home, &self.cwd, id);
        };
        let file = match &self.resume {
            None => fixed,
            Some(_) => match crate::effects::fixed_id_file(self.harness, &self.home, &self.cwd, id)
            {
                Reading::Live(found) => found,
                Reading::Gone => fixed,
                Reading::Unreadable { cause } => return Ok(Binding::Unreadable { cause }),
            },
        };
        Ok(Binding::Bound(BoundSession {
            session_id: id.clone(),
            file: file.display().to_string(),
        }))
    }

    /// The runner's harness session id as one read finds it, with no wait:
    /// the id the launch fixed, else the one lead session that appeared since
    /// its window opened. Where neither names one, `session_unread` says why.
    fn session_now(&self, operation: &Operation, opened: &OpenedPane) -> Value {
        let unread = |why: Value| json!({"session_id": null, "session_unread": why});
        if let Some(id) = &opened.session_id {
            return json!({"session_id": id});
        }
        match operation.appeared_now(self.harness, &self.home, &self.cwd, opened) {
            Binding::Bound(bound) => json!({"session_id": bound.session_id}),
            Binding::Absent => unread(json!("absent")),
            Binding::Ambiguous(ids) => unread(json!({"ambiguous": ids})),
            Binding::Unreadable { cause } => unread(json!(cause)),
        }
    }

    /// The variable that carries the account this launch bills, and the
    /// directory the launch names in it: the home where the account's
    /// variable is the home's, else the billed account; none where the
    /// launch clears the variable.
    fn named_account(&self) -> (&'static str, Option<String>) {
        let var = self.harness.account_var(self.model.as_deref());
        let named = if var == self.harness.home_var() {
            &self.named
        } else {
            &self.account
        };
        (var, named.as_ref().map(|dir| dir.display().to_string()))
    }

    /// The account the runner `pid` runs on as its environment holds it,
    /// against the one its launch named.
    fn read_back(&self, pid: u32) -> AccountRead {
        let (var, named) = self.named_account();
        match crate::effects::process_var(pid, var) {
            Ok(found) if found == named => AccountRead::Named,
            Ok(found) => AccountRead::Other(json!({"account": named, "found": found})),
            Err(cause) => AccountRead::Unread { cause },
        }
    }
}

/// The runner's account as its own environment holds it.
enum AccountRead {
    Named,
    Other(Value),
    Unread { cause: &'static str },
}

// ---------------------------------------------------------------------------
// The predecessor's terminal state
// ---------------------------------------------------------------------------

/// What a succession has to retire, settled before anything opens.
enum Predecessor {
    /// A recorded identity, retired exactly after the runner is ready.
    Identity(Identity),
    /// Nothing to retire: no controller runs, established `by` the reading
    /// named.
    Absent { by: &'static str },
}

/// The predecessor as `mode` needs it, or the note and cause the effect
/// fails with before retirement. A transfer retires a recorded identity, or
/// takes the terminal proof, which a pane holding only shells gives; one
/// with a pane standing under anything else and no identity is an unknown
/// stop, which cannot authorize a second controller. A start refuses
/// `overseer-live` over an identity read live or a pane so standing on the
/// proven server, and proceeds over an empty record. A record that
/// names a session nothing can resolve refuses `predecessor-unproven` under
/// both: unproven is not absent, and the remedy is
/// adoption from its pane. A `live` transfer refuses `predecessor-not-live`
/// over a predecessor whose identity reads gone or that the proof shows
/// ended: a controller that ended is the dead recovery's, never a live
/// succession's. A stale or unreadable identity is the retirement's to
/// read.
fn resolve_predecessor(
    operation: &mut Operation,
    overseer: &Overseer,
    mode: Mode,
    live: bool,
) -> Result<std::result::Result<Predecessor, (&'static str, Option<&'static str>)>> {
    if let Some(binding) = overseer.herdr()? {
        return Ok(match operation.read_predecessor_herdr(&binding)? {
            Ok(host::HerdrRetirement::Standing) if mode == Mode::Start => {
                Err(("overseer-live", None))
            }
            Ok(host::HerdrRetirement::Standing) => match binding.require_retirement_target() {
                Ok(()) => Ok(Predecessor::Identity(binding.foreground)),
                Err(error) => Err(("predecessor-unreadable", Some(error.key()))),
            },
            Ok(_) if live => Err(("predecessor-not-live", None)),
            Ok(disposition) => Ok(Predecessor::Absent {
                by: disposition.word(),
            }),
            Err(cause) => Err(("predecessor-unreadable", Some(cause))),
        });
    }
    if let Some(reading) = operation.read_predecessor_tmux() {
        use crate::effects::TmuxRetirement;
        match reading {
            TmuxRetirement::Standing => {}
            TmuxRetirement::Ended { .. } if live => {
                return Ok(Err(("predecessor-not-live", None)));
            }
            TmuxRetirement::Ended { by } => return Ok(Ok(Predecessor::Absent { by })),
            TmuxRetirement::Unproven { cause } => {
                return Ok(Err(("predecessor-unreadable", Some(cause))));
            }
        }
    }
    Ok(
        match (mode, crate::effects::predecessor_identity(overseer)) {
            (Mode::Transfer, Some(identity)) if live => match operation.read_process(&identity)? {
                ProcessRead::Gone => Err(("predecessor-not-live", None)),
                ProcessRead::Live | ProcessRead::Stale { .. } | ProcessRead::Unreadable { .. } => {
                    Ok(Predecessor::Identity(identity))
                }
            },
            (Mode::Transfer, Some(identity)) => Ok(Predecessor::Identity(identity)),
            (Mode::Start, Some(identity)) => match operation.read_process(&identity)? {
                ProcessRead::Live => Err(("overseer-live", None)),
                ProcessRead::Gone | ProcessRead::Stale { .. } => Ok(Predecessor::Absent {
                    by: "identity-gone",
                }),
                ProcessRead::Unreadable { cause } => Err(("overseer-unreadable", Some(cause))),
            },
            (mode, None) => match operation.terminal_proof(overseer)? {
                Proof::Proven { .. } if live => Err(("predecessor-not-live", None)),
                Proof::Proven { by } => Ok(Predecessor::Absent { by }),
                Proof::Standing { .. } => Err(match mode {
                    Mode::Transfer => ("predecessor-identity-missing", None),
                    Mode::Start => ("overseer-live", None),
                }),
                Proof::Empty => match mode {
                    Mode::Transfer => Err(("predecessor-unproven", Some("record-empty"))),
                    Mode::Start => Ok(Predecessor::Absent { by: "record-empty" }),
                },
                Proof::Unproven { cause } => Err(("predecessor-unproven", Some(cause))),
                Proof::Unreadable { cause } => Err(match mode {
                    Mode::Transfer => ("predecessor-unreadable", Some(cause)),
                    Mode::Start => ("overseer-unreadable", Some(cause)),
                }),
            },
        },
    )
}

/// The runner waiting for its readiness before anything is retired, and
/// the predecessor the succession would retire for it.
struct Waiting<'a> {
    opened: &'a OpenedPane,
    runner: &'a Identity,
    pane: &'a Runner,
    target: &'a Target,
    predecessor: &'a Predecessor,
}

impl Waiting<'_> {
    /// A runner that cannot serve, whatever a later reading says: refused,
    /// the runner stopped and the predecessor left in control.
    fn refused(
        self,
        operation: Operation,
        note: &str,
        observation: Value,
    ) -> Result<EffectOutcome> {
        abandoned_noting(
            operation,
            self.opened,
            self.runner,
            self.pane,
            self.target,
            note,
            observation,
        )
    }

    /// A runner that did not show ready within the bound. With a
    /// predecessor to retire it is abandoned and the predecessor keeps
    /// control; with none (a first start, or a predecessor proven ended) no
    /// controller waits on it, so the succession holds with the runner kept
    /// for a reconcile to complete from the recorded phase.
    fn unready(
        self,
        operation: Operation,
        session_id: Option<String>,
        note: &str,
        observation: Value,
    ) -> Result<EffectOutcome> {
        match self.predecessor {
            Predecessor::Identity(_) => self.refused(operation, note, observation),
            Predecessor::Absent { by } => Ok(unconfirmed_after_retirement(
                operation,
                self.opened,
                Some(self.runner),
                session_id,
                note,
                by,
                observation,
            )),
        }
    }
}

/// What a reconcile reads of the predecessor's retirement: never asserted,
/// always from the identity or the terminal proof.
enum Retirement {
    Retired {
        by: &'static str,
    },
    Standing,
    /// The recorded pid holds another process: one reading towards the stale
    /// count, the second settling the identity as gone.
    Stale {
        readings: u64,
    },
    /// The record names a session nothing resolves.
    Unproven {
        cause: &'static str,
    },
    Unreadable {
        cause: &'static str,
    },
}

/// The predecessor's retirement as the identity or the terminal proof reads
/// it; a stale reading's count is written on `observation`.
fn read_retirement(
    operation: &mut Operation,
    overseer: &Overseer,
    mode: Mode,
    observation: &mut Value,
) -> Result<Retirement> {
    if let Some(binding) = overseer.herdr()? {
        return Ok(match operation.read_predecessor_herdr(&binding)? {
            Ok(host::HerdrRetirement::Standing) => Retirement::Standing,
            Ok(disposition) => Retirement::Retired {
                by: disposition.word(),
            },
            Err(cause) => Retirement::Unreadable { cause },
        });
    }
    let by = match mode {
        Mode::Transfer => "identity",
        Mode::Start => "identity-gone",
    };
    Ok(match crate::effects::predecessor_identity(overseer) {
        Some(identity) => match operation.read_process(&identity)? {
            ProcessRead::Live => Retirement::Standing,
            ProcessRead::Gone => Retirement::Retired { by },
            ProcessRead::Stale { .. } => {
                let readings = operation.count_stale(&identity, observation)?;
                if readings >= 2 {
                    Retirement::Retired { by }
                } else {
                    Retirement::Stale { readings }
                }
            }
            ProcessRead::Unreadable { cause } => Retirement::Unreadable { cause },
        },
        None => match operation.terminal_proof(overseer)? {
            Proof::Proven { by } => Retirement::Retired { by },
            Proof::Standing { .. } => Retirement::Standing,
            Proof::Empty => match mode {
                Mode::Transfer => Retirement::Unproven {
                    cause: "record-empty",
                },
                Mode::Start => Retirement::Retired { by: "record-empty" },
            },
            Proof::Unproven { cause } => Retirement::Unproven { cause },
            Proof::Unreadable { cause } => Retirement::Unreadable { cause },
        },
    })
}

/// The predecessor as retired, carried to the publication: what retired it, the record whose handles the publication settles,
/// and the close of its window where this run already attempted one. A
/// reconcile closes the window at publication.
struct Retired<'a> {
    by: &'a str,
    overseer: &'a Overseer,
    window: Option<WindowClose>,
}

// ---------------------------------------------------------------------------
// The succession
// ---------------------------------------------------------------------------

pub fn transfer_effect(run: &Run, intent_id: &str, r: &RequestTransfer) -> Result<EffectOutcome> {
    noted_outcome(|noted| {
        succeed(
            run,
            intent_id,
            Mode::Transfer,
            r.brief_file.as_deref(),
            r.session.as_deref(),
            &PreLaunch::default(),
            noted,
        )
    })
}

pub fn start_effect(run: &Run, intent_id: &str, r: &StartController) -> Result<EffectOutcome> {
    noted_outcome(|noted| {
        succeed(
            run,
            intent_id,
            Mode::Start,
            r.brief_file.as_deref(),
            r.session.as_deref(),
            &r.pre_launch,
            noted,
        )
    })
}

/// The outcome `effect` settles on, with what its gate before the paste
/// noted written beside it: whichever outcome follows that gate carries why
/// the screen was read, or the screen a paste on the harness's start record
/// saw.
fn noted_outcome(
    effect: impl FnOnce(&mut Map<String, Value>) -> Result<EffectOutcome>,
) -> Result<EffectOutcome> {
    let mut noted = Map::new();
    let mut outcome = effect(&mut noted)?;
    for (key, value) in noted {
        outcome.annotate(&key, value);
    }
    Ok(outcome)
}

/// Whether the record names a pane on `server`, by its pid and start.
fn names_pane_on(overseer: &Overseer, server: &Server) -> bool {
    let number = |key: &str| overseer.extra.get(key).and_then(crate::effects::pid_value);
    overseer.extra.contains_key("pane")
        && number("server") == Some(u64::from(server.pid))
        && number("server_start") == Some(server.start)
}

fn retire_predecessor<T>(
    successor: &Runner,
    overseer: &Overseer,
    retire: impl FnOnce() -> Result<T>,
) -> Result<T> {
    // Move viewers before tmux can pick a fallback window on retirement.
    // Focus is best effort and does not decide retirement.
    if let (Some(pane), Some(previous)) = (
        successor.tmux(),
        overseer.extra.get("pane").and_then(Value::as_str),
    ) && names_pane_on(overseer, &pane.server)
    {
        host::follow_window(pane, previous);
    }
    retire()
}

/// The idle shell the publication closes: the session's one pane where it
/// is an idle shell ([`host::sole_idle_shell`]), read before the
/// controller's window opens beside it, for a start and a transfer alike.
/// None where the record names a pane on that server: that pane is the
/// predecessor's, whose window the retirement closes. A stopped record names
/// none, and one written before its server restarted names a pane on
/// another. A listing that does not answer names none, so the shell stands.
fn idle_shell(overseer: &Overseer, server: &Server, session: &str) -> Option<String> {
    if names_pane_on(overseer, server) {
        return None;
    }
    match host::sole_idle_shell(server, session) {
        Reading::Live(Some(shell)) => Some(shell.id),
        Reading::Live(None) | Reading::Gone | Reading::Unreadable { .. } => None,
    }
}

fn succeed(
    run: &Run,
    intent_id: &str,
    mode: Mode,
    brief: Option<&Path>,
    named_session: Option<&str>,
    pre_launch: &PreLaunch,
    noted: &mut Map<String, Value>,
) -> Result<EffectOutcome> {
    let intent = read_intent(run.engine.path, intent_id)?;
    let mut operation = open(run, &intent)?;
    let overseer = read_overseer(run.engine.path)?;
    if mode == Mode::Transfer && intent.target != overseer_target(overseer.generation.unwrap_or(0))
    {
        return Ok(operation.settle(
            Word::Failed,
            json!({"retired": false, "note": "target-moved", "cause": "target-moved"}),
        ));
    }
    if mode == Mode::Transfer && !operation.transfer_stop_binding_matches(&overseer)? {
        return Ok(operation.hold(json!({
            "retired": false, "note": "predecessor-binding-changed",
        })));
    }
    // --- Preconditions, all before retirement. A failure here is `failed`,
    // the predecessor in control, no waiting runner opened. ---
    // What there is to retire: an identity, or nothing proven to run. An
    // unknown stop cannot authorize a second controller.
    let live = mode == Mode::Transfer && intent.cause.unwrap_or_default() == TransferCause::Live;
    let predecessor = match resolve_predecessor(&mut operation, &overseer, mode, live)? {
        Ok(predecessor) => predecessor,
        Err((note, None)) => return Ok(failed_before_retirement(operation, note)),
        Err((note, Some(cause))) => {
            return Ok(failed_before_retirement_cause(operation, note, cause));
        }
    };
    let retired = match &predecessor {
        Predecessor::Absent { by } => Some(*by),
        Predecessor::Identity(_) => None,
    };
    // Nothing runs that the step could move under: a start's predecessor
    // is judged absent here, and the runner's runtimes and window, which
    // the step prepares for, come after it.
    pre_launch.run();
    let Some(pending) = overseer.pending.clone() else {
        return Ok(failed_before_retirement(operation, "pending-missing"));
    };
    let class = match launch_class(&pending).and_then(|class| {
        if class.is_some() {
            class_account_room(run, &pending, None)?;
        }
        Ok(class)
    }) {
        Ok(class) => class,
        Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
    };
    let launch_host = match mode {
        Mode::Transfer if intent.transfer_core().is_some() => LaunchHost::Herdr,
        Mode::Transfer => LaunchHost::Tmux,
        // The start's own intent stands open with no host recorded, so the
        // one answer `controller host` read is the setting's.
        Mode::Start => match crate::effects::fleet_view(run.engine.path)
            .and_then(|view| view.controller_reach())
            .and_then(|reach| {
                reach.launch_host(EffectOp::StartController, &run.settings.engine.launch_host)
            }) {
            Ok(host) => host,
            Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
        },
    };
    let mux = if launch_host == LaunchHost::Tmux {
        let named_session = match intent.mixed_reach() {
            Some(crate::intent::MixedReach::HerdrToTmux { session, .. }) => Some(session.as_str()),
            _ => named_session,
        };
        let unnamed = named_session.is_none() && run.engine.settings.tmux_session.is_none();
        let fallback = if unnamed {
            match (run.settings.opener_session)(run.engine.path) {
                Ok(session) => session.or_else(|| {
                    overseer
                        .extra
                        .get("pane")
                        .and_then(Value::as_str)
                        .and_then(|pane| operation.pane_session(pane))
                }),
                Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
            }
        } else {
            None
        };
        match operation.fleet_server(named_session, fallback.as_deref()) {
            Ok(resolved) => Some(resolved),
            Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
        }
    } else {
        None
    };
    let served = match (
        mux.as_ref(),
        pending.harness.as_deref().and_then(Harness::parse),
    ) {
        (Some((server, session)), Some(harness @ (Harness::Claude | Harness::Codex)))
            if pending.account.is_none() =>
        {
            match crate::effects::server_home(server, session, harness) {
                Ok(served) => served,
                Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
            }
        }
        _ => None,
    };
    let (successor, sign_in_note) = match Successor::from_pending(
        run.settings,
        &pending,
        served.as_deref(),
        operation.wall_secs(),
    ) {
        Ok(successor) => successor,
        Err(Unready::Refused(e)) => return Ok(failed_before_retirement_refused(operation, &e)),
        Err(Unready::Gate(cause)) => {
            return Ok(failed_before_retirement_cause(
                operation,
                GATE_REFUSED,
                &cause,
            ));
        }
    };
    let copilot = if successor.harness == Harness::Copilot && successor.resume.is_none() {
        let read = || {
            let binaries = run.settings.engine.harness_binaries.get()?;
            crate::confine::CopilotLaunch::read(
                binaries.get(&Harness::Copilot).map(PathBuf::as_path),
                false,
            )
        };
        match read() {
            Ok(launch) => Some(launch),
            Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
        }
    } else {
        None
    };
    // The runner's session is fixed, or the sessions that already stand
    // are read, before the window opens. A resume's session is the fixed
    // one, and its file must already stand under the home: a session the
    // home never held fails here, nothing opened. A Pi resume continues by
    // the file the pending names, which must be that session's own; one that
    // names none is refused by the launch builder.
    let floor = match &successor.resume {
        Some(id) => {
            match crate::effects::fixed_id_file(
                successor.harness,
                &successor.home,
                &successor.cwd,
                id,
            ) {
                Reading::Live(found)
                    if successor.harness != Harness::Pi
                        || successor
                            .resume_file
                            .as_ref()
                            .is_none_or(|named| *named == found) =>
                {
                    SessionFloor::Fixed(id.clone())
                }
                Reading::Live(_) | Reading::Gone => {
                    return Ok(failed_before_retirement_refused(
                        operation,
                        &refused("session-missing", &[("session", id)]),
                    ));
                }
                Reading::Unreadable { cause } => {
                    return Ok(failed_before_retirement_refused(
                        operation,
                        &refused("session-store-unreadable", &[("cause", cause)]),
                    ));
                }
            }
        }
        None => match operation.session_floor(
            successor.harness,
            &successor.home,
            &successor.cwd,
            copilot.as_ref(),
        ) {
            Ok(floor) => floor,
            Err(e) => return Ok(failed_before_retirement_refused(operation, &e)),
        },
    };
    // The brief is held, not spelled into the launch: the waiting runner
    // opens at its prompt and is delivered the handoff there, so its own
    // session file is bound before the turn that proves it.
    let (command, model) = match successor
        .command(
            run.settings,
            floor.session_id(),
            copilot.as_ref(),
            &operation,
            class,
        )
        .and_then(|(command, model)| {
            if let Some(model) = &model {
                class_account_room(run, &pending, Some(&model.selector))?;
            }
            build_runtimes(run.settings.inherited().setups, &command)?;
            check_program(&command)?;
            Ok((command, model))
        }) {
        Ok(command) => command,
        Err(e) => return Ok(failed_before_retirement_refused(operation, &e)),
    };
    // A controller opens on the brief its request names; the request was
    // admitted only with one. The intent holds its own copy: the caller's
    // file may go once the effect returns, and a reconcile of an unconfirmed
    // delivery still matches its turn against the brief.
    let Some(handed) = brief else {
        return Ok(failed_before_retirement_refused(
            operation,
            &refused("brief-missing", &[("field", "brief_file")]),
        ));
    };
    let held_file = match read_brief(handed).and_then(|text| operation.hold_brief(text.trim_end()))
    {
        Ok(held_file) => held_file,
        Err(e) => return Ok(failed_before_retirement_refused(operation, &e)),
    };
    let held = held_file.as_path();
    let brief = Some(held);
    if let Some(model) = &model {
        operation.record_attempted_model(model)?;
    }

    // --- Prepare the waiting runner: open its window and bring it to its
    // composer. It has no controller-mail authority, since the fleet record
    // still publishes the predecessor's generation. ---
    // The server and floor are recorded before the window opens; a
    // reconcile at `opening` with a dead owner adopts the runner by
    // its receipt, and before retirement that is still an
    // abandon.
    let opening = match &mux {
        Some((server, session)) => match operation.opening(
            server,
            &floor,
            brief,
            Some(&successor.home),
            successor.cleared,
        ) {
            Ok(mut opening) => {
                if let crate::intent::TerminalHost::Tmux(tmux) = &mut opening.host
                    && !operation.preserves_destination_shell()
                {
                    tmux.idle_shell = idle_shell(&overseer, server, session);
                }
                opening
            }
            Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
        },
        None => {
            let saved = match mode {
                Mode::Transfer => intent.transfer_core().cloned(),
                Mode::Start if pending.resume.is_some() => {
                    overseer.herdr()?.map(|binding| binding.terminal.core)
                }
                Mode::Start => None,
            };
            let core = match saved.map_or_else(crate::host::HerdrCore::local_guarded, |core| {
                core.checked_guarded()
            }) {
                Ok(core) => core,
                Err(error) => return Ok(failed_before_retirement_refused(operation, &error)),
            };
            operation.herdr_opening(
                core,
                &floor,
                brief,
                Some(&successor.home),
                successor.cleared,
            )
        }
    };
    operation.record_phase(Phase::Opening {
        opening: opening.clone(),
    })?;
    let opened = match &mux {
        Some((server, session)) => operation
            .open_controller_window(server, session, pending.window(), &command, &opening)?
            .map(|pane| {
                let host = opening
                    .tmux()
                    .expect("the tmux opener records a tmux opening")
                    .opened(pane.id.clone());
                (Runner::Tmux(pane), opening.opened(host, None))
            }),
        None => operation
            .open_herdr(&opening, &command, pending.repo())?
            .map(|opened| {
                let crate::intent::TerminalHost::Herdr { herdr } = &opened.host else {
                    unreachable!("the guarded opener returns a Herdr terminal");
                };
                (Runner::Herdr(herdr.clone()), opened)
            }),
    };
    let (pane, mut opened) = match opened {
        Ok(opened) => opened,
        // Refused before the launcher was asked: `arm` failed before the
        // receipt or window was recorded, so nothing stands and the
        // succession fails with the predecessor in control.
        Err(OpenRefusal::Refused(e)) => {
            return Ok(failed_before_retirement_refused(operation, &e));
        }
        // The launcher was asked and did not answer: a window may stand
        // that nothing registers; the intent stays open
        // with that obligation for the reconcile.
        Err(OpenRefusal::Unanswered { refusal }) => {
            return Ok(operation.hold(json!({
                "retired": false,
                "note": "window-unread",
                "cause": refusal.key(),
            })));
        }
        // A window that opened and could not be typed into: closed again by
        // its exact id, the failure completes; a close the host did not
        // answer leaves the recorded pane for the reconcile at `opening`.
        Err(OpenRefusal::LineUnsent { refusal }) => {
            let mut outcome = operation.settle(
                Word::Failed,
                json!({
                    "retired": false,
                    "note": "launch-line-unsent",
                    "refusal": refusal.key(),
                }),
            );
            if !outcome.notes("cause") {
                outcome.annotate("cause", json!("launch-line-unsent"));
            }
            return Ok(outcome);
        }
    };
    let refuse_migration = |mut operation: Operation, opened: &OpenedPane, abort| {
        record_transfer_abort(&mut operation, abort)?;
        finish_transfer_abort(
            operation,
            run,
            &overseer,
            opened,
            opened.identity.as_ref(),
            Some(&successor.target),
            retired,
            false,
        )
    };
    // The tmux receipt still stands after the launch line was typed.
    if pane.tmux().is_some() {
        operation.record_phase(Phase::WindowOpened {
            opened: opened.clone(),
        })?;
    }
    // One bound from the window's opening covers the harness taking its pane
    // and recording its session's start.
    let deadline = operation.verify_deadline()?;
    let owns = |name: &str| successor.target.owns(name);
    let polled = match ready_to_paste(
        &mut operation,
        &successor,
        &pane,
        &mut opened,
        None,
        deadline,
        noted,
    )? {
        PasteGate::Pane(polled) => polled,
        PasteGate::WrongAccount {
            identity,
            observation,
        } => {
            operation.record_identity(&mut opened, &identity)?;
            return abandon_runner(
                operation,
                &opened,
                Some(identity.identity()),
                &pane,
                Some(&successor.target),
                startup_evidence("successor-wrong-account", observation, noted),
            );
        }
    };
    let runner = match polled {
        Polled::Ready { identity } => identity,
        // A runner that exited or never reached its composer is a failure
        // before retirement: the predecessor keeps control.
        Polled::Gone => {
            return runner_gone_before_retirement(
                operation,
                &opened,
                None,
                "successor-exited",
                "pane-gone",
            );
        }
        polled => {
            let abort = startup_refusal(&operation, &successor, &opened, &polled, noted);
            if mode == Mode::Transfer && abort.cause == observe::AUTO_MODE_MIGRATION_OPEN {
                return refuse_migration(operation, &opened, abort);
            }
            let runner = reserved_decline_foreground(&operation);
            return abandon_runner(
                operation,
                &opened,
                runner.as_ref(),
                &pane,
                Some(&successor.target),
                abort,
            );
        }
    };
    // The runner's identity is the attempt's from here: every later phase
    // carries it, and the retirement and publication use no other. It is
    // recorded once the runner is ready for its brief: a caller waiting on
    // the effect reads a recorded identity as the runner up.
    operation.record_identity(&mut opened, &runner)?;

    // --- Prove the runner ready while the predecessor still runs: the
    // account its launch named read back in its environment, its own
    // session file bound, and the held brief taken there. A transfer also
    // needs its first model output: a session can accept a prompt and
    // still show a sign-in refusal instead of answering. No predecessor is retired
    // for a runner that fails here (`Waiting`). ---
    let runner_id = runner.identity();
    let waiting = Waiting {
        opened: &opened,
        runner: runner_id,
        pane: &pane,
        target: &successor.target,
        predecessor: &predecessor,
    };
    let (turns_before, session) =
        match deliver_brief(&mut operation, &successor, &pane, &opened, held)? {
            Ok(delivered) => delivered,
            Err(undelivered) if undelivered.migration_open() && mode == Mode::Transfer => {
                let abort = abort_with_observation(&undelivered.note, undelivered.observation);
                return refuse_migration(operation, &opened, abort);
            }
            Err(undelivered) => {
                return waiting.unready(
                    operation,
                    undelivered.session_id,
                    &undelivered.note,
                    undelivered.observation,
                );
            }
        };
    let file = PathBuf::from(&session.file);
    let turn = operation.await_delivered_turn(
        successor.harness,
        (&pane, Some(runner_id)),
        &file,
        turns_before,
        &read_brief(held)?,
        mode.answer_wait(run.settings.engine)?,
    )?;
    let pane = if mode == Mode::Transfer {
        match transfer_turn(
            &mut operation,
            turn,
            &opened,
            Some(runner_id),
            &successor,
            &pane,
        )? {
            TransferDecision::Ready(pane) => pane,
            TransferDecision::Wait(observation) => {
                return Ok(hold_transfer(
                    operation,
                    &opened,
                    Some(runner_id),
                    retired,
                    observation,
                ));
            }
            TransferDecision::Abort(abort) => {
                record_transfer_abort(&mut operation, abort)?;
                return finish_transfer_abort(
                    operation,
                    run,
                    &overseer,
                    &opened,
                    Some(runner_id),
                    Some(&successor.target),
                    retired,
                    false,
                );
            }
        }
    } else {
        let unconfirmed = match turn {
            TurnConfirm::Recorded => None,
            TurnConfirm::TurnFailed { kind, reason } => {
                let abort = successor_turn_refusal(&successor, kind, reason);
                return waiting.refused(operation, &abort.note, abort_fields(&abort));
            }
            TurnConfirm::PaneGone => {
                return runner_gone_before_retirement(
                    operation,
                    &opened,
                    Some(runner_id),
                    "successor-exited",
                    "pane-gone",
                );
            }
            TurnConfirm::PaneUnobservable { cause } => {
                Some(("pane-unobservable", json!({"cause": cause})))
            }
            TurnConfirm::Unconfirmed { observation } => Some(("brief-unconfirmed", observation)),
            TurnConfirm::Pending { .. } => unreachable!("the detached transfer owns the wait"),
        };
        if let Some((note, observation)) = unconfirmed {
            return waiting.unready(operation, Some(session.session_id), note, observation);
        }
        // After the recorded turn the harness still holds its pane; a screen the
        // judge recognises as holding the runner waits for the bound, and a
        // login wall below that turn refuses at once, since no wait signs the
        // account in.
        let wall = std::cell::Cell::new(false);
        let holds = |state: &State| match state {
            State::Walled {
                kind: WallKind::Auth,
                ..
            } => {
                wall.set(true);
                false
            }
            State::Idle
            | State::Working
            | State::Asking { .. }
            | State::RateLimitSwitch
            | State::Walled {
                kind: WallKind::Usage,
                ..
            }
            | State::ManagedPolicyFailed
            | State::Exited
            | State::Unjudged { .. } => blocks(state),
        };
        let deadline = operation.verify_deadline()?;
        let unready = match operation.await_held(
            &pane,
            successor.harness,
            &owns,
            Some(runner_id),
            Some(&holds),
            deadline,
        )? {
            Polled::Ready { .. } if wall.get() => {
                let abort =
                    successor_turn_refusal(&successor, Some(Kind::Auth), "first-turn-failed");
                return waiting.refused(operation, &abort.note, abort_fields(&abort));
            }
            Polled::Ready { .. } => None,
            Polled::Gone => {
                return runner_gone_before_retirement(
                    operation,
                    &opened,
                    Some(runner_id),
                    "successor-exited",
                    "pane-gone",
                );
            }
            Polled::Pending { reading, state, .. } => {
                Some(("successor-not-up", pending_observation(&reading, &state)))
            }
            Polled::Unobservable { cause } => Some(("pane-unobservable", json!({"cause": cause}))),
        };
        if let Some((note, observation)) = unready {
            return waiting.unready(operation, Some(session.session_id), note, observation);
        }

        pane
    };

    // --- Retire the predecessor and confirm its exact terminal state.
    // A signalled stop must resolve before either controller takes over. ---
    // The process that asked for the succession answers from the
    // predecessor's own pane as often as not; retiring that pane ends it.
    // It has only its reply left to make once the job holds the lease, so
    // the job lets it exit first, within the bound.
    operation.await_caller_gone()?;
    // The predecessor's recorded handles become obligations of the intent at
    // the start of its retirement, written before the first signal; the
    // publication or a failure after retirement consumes them.
    if mode != Mode::Transfer || matches!(predecessor, Predecessor::Absent { .. }) {
        operation.begin_retirement(&overseer)?;
    }
    let retired_by = match predecessor {
        Predecessor::Identity(identity) => {
            let text = crate::session::normalize_user_text(&read_brief(held)?);
            if !matches!(
                crate::session::brief_progress(successor.harness, &file, turns_before, &text,)?,
                crate::session::BriefProgress::Answered
            ) {
                return Ok(operation.hold(json!({
                    "retired": false, "note": "successor-first-turn-unproved",
                })));
            }
            let predecessor_target =
                overseer_target_of(&run.settings.engine.harness_binaries, &overseer)?;
            let owns = |name: &str| predecessor_target.as_ref().is_some_and(|t| t.owns(name));
            let stop = match transfer_foreground(&mut operation, &opened, runner_id, &successor)? {
                TransferDecision::Ready(ready) => {
                    if !transfer_binding_current(run, &operation, &overseer, &identity)? {
                        return Ok(operation.hold(json!({
                            "retired": false,
                            "note": "predecessor-binding-changed",
                        })));
                    }
                    let answer = retire_predecessor(&ready, &overseer, || {
                        operation.stop_transfer_predecessor(&overseer, &identity, &owns)
                    })?;
                    if operation
                        .transfer()
                        .is_some_and(|state| state.abort.is_some())
                    {
                        return finish_transfer_abort(
                            operation,
                            run,
                            &overseer,
                            &opened,
                            Some(runner_id),
                            Some(&successor.target),
                            None,
                            false,
                        );
                    }
                    answer
                }
                TransferDecision::Abort(abort) => {
                    record_transfer_abort(&mut operation, abort)?;
                    return finish_transfer_abort(
                        operation,
                        run,
                        &overseer,
                        &opened,
                        Some(runner_id),
                        Some(&successor.target),
                        None,
                        false,
                    );
                }
                TransferDecision::Wait(observation) => {
                    return Ok(hold_transfer(
                        operation,
                        &opened,
                        Some(runner_id),
                        None,
                        observation,
                    ));
                }
            };
            if let Some(cause) = pending_transfer_stop(&operation) {
                return Ok(operation.hold(json!({
                    "retired": false, "note": "predecessor-retiring", "cause": cause, "stop": stop,
                })));
            }
            let note = match &stop {
                Stop::Stopped { .. } | Stop::AlreadyGone => None,
                Stop::IdentityStale | Stop::Timeout { .. } => Some("predecessor-not-retired"),
                Stop::Unreadable { .. } => Some("predecessor-unreadable"),
            };
            let stale = matches!(stop, Stop::IdentityStale);
            if let Some(note) = note {
                // A signalled predecessor may still exit. Keep the runner
                // available for reconcile to publish once retirement resolves.
                if matches!(stop, Stop::Timeout { .. } | Stop::Unreadable { .. }) {
                    return Ok(operation
                        .hold(json!({"retired": false, "note": note, "stop": stop}))
                        .with_wire(Wire {
                            launch: Some(runner_wire(&opened, Some(runner.identity()))),
                            ..Wire::default()
                        }));
                }
                // A pid holding another process is one stale reading,
                // counted for the reconcile's second.
                let mut stale_obs = json!({});
                if stale {
                    operation.count_stale(&identity, &mut stale_obs)?;
                    stale_obs["identity"] = json!("stale");
                }
                return abandoned_noting(
                    operation,
                    &opened,
                    runner.identity(),
                    &pane,
                    &successor.target,
                    note,
                    stale_obs,
                );
            }
            "identity"
        }
        Predecessor::Absent { by } => {
            if let Some(prior) = crate::effects::predecessor_identity(&overseer)
                && let ProcessRead::Stale { .. } = operation.read_process(&prior)?
            {
                // The recorded pid holds another process: one reading that
                // cannot retire the record alone; the reconcile's second
                // reading settles it and completes the succession from the
                // runner left standing.
                let mut observation = json!({
                    "retired": false,
                    "note": "predecessor-stale",
                    "identity": "stale",
                });
                let readings = operation.count_stale(&prior, &mut observation)?;
                if readings < 2 {
                    return Ok(operation.hold(observation).with_wire(Wire {
                        launch: Some(runner_wire(&opened, Some(runner.identity()))),
                        ..Wire::default()
                    }));
                }
            }
            by
        }
    };
    // The predecessor's own window, closed by exact id on its proven server:
    // a handle of the record the publication settles.
    let window = retire_predecessor(&pane, &overseer, || {
        operation.close_overseer_window(&overseer)
    })?;

    // --- Retired. From here a failure is a recoverable stopped transition.
    // The phase stays `delivered`: a reconcile reads the retirement from the
    // predecessor itself and waits for the same turn before it publishes. ---
    let mut outcome = publish(
        operation,
        &successor,
        &pane,
        Some(runner.identity()),
        &opened,
        Some(session.session_id),
        Retired {
            by: retired_by,
            overseer: &overseer,
            window: Some(window),
        },
        intent
            .watch
            .as_deref()
            .map(|words| watch_companion(run, words))
            .transpose()?,
    )?;
    if let Some(note) = sign_in_note {
        outcome.annotate("sign_in", note);
    }
    if let Some(cause) = &command.copilot_model_list_unavailable {
        outcome.annotate(COPILOT_MODEL_LIST_UNAVAILABLE, json!(cause));
    }
    Ok(outcome)
}

/// Complete a succession a reconcile found with its predecessor retired:
/// from `window-opened` (a predecessor that ended by itself before the
/// brief) bring the runner to its composer and deliver the held brief; from
/// a delivery, confirm the brief in the runner's session and, on a transfer,
/// its model's answer. Then read its identity and publish it. Each step is recorded before the wait that
/// follows, so a reconcile resumes here from the phase it finds. `runner` is
/// the identity the caller already read, or `None` for a reconcile that
/// reads it afresh; `retired` is what retired the predecessor and the record
/// whose handles the publication settles; `watch` is the fleet watch's
/// launch line a start carries, launched before the publication.
#[allow(clippy::too_many_arguments)]
fn complete_transfer(
    mut operation: Operation,
    run: &Run,
    successor: &Successor,
    pane: &Runner,
    runner: Option<&Identity>,
    phase: &Phase,
    retired: Retired,
    watch: Option<Companion>,
    answer_wait: Option<Duration>,
    previous_wait: Option<&Value>,
    noted: &mut Map<String, Value>,
) -> Result<EffectOutcome> {
    let by = retired.by;
    // Reached only from `retired` on, or a `window-opened`/`identity-read`
    // reconcile; `opening` is resolved to `window-opened` before here.
    let opened = phase
        .opened()
        .expect("complete_transfer runs past the opening phase");
    let mut gated = None;
    let (turns_before, session) = match phase {
        Phase::Opening { .. } | Phase::CloudCreate { .. } | Phase::Preparing { .. } => {
            unreachable!(
                "opening is resolved before complete_transfer, and a transfer creates no cloud session and asks no preparation"
            )
        }
        Phase::WindowOpened { .. } => {
            let Some(brief) = &opened.brief else {
                // No handoff to deliver: the runner idle at its composer
                // is the successor once its identity is
                // read; a runner held at a dialog is not.
                return publish(
                    operation,
                    successor,
                    pane,
                    runner,
                    opened,
                    opened.session_id.clone(),
                    retired,
                    watch,
                );
            };
            // The runner must hold its pane, under the identity read before
            // retirement where there is one, and be ready for its brief by
            // the same gate as before retirement.
            let deadline = operation.verify_deadline()?;
            let gated = gated.insert(opened.clone());
            let polled = match ready_to_paste(
                &mut operation,
                successor,
                pane,
                gated,
                runner,
                deadline,
                noted,
            )? {
                PasteGate::Pane(polled) => polled,
                PasteGate::WrongAccount {
                    identity,
                    mut observation,
                } => {
                    let id = identity.identity();
                    if answer_wait.is_some() {
                        operation.record_identity(gated, &identity)?;
                        let abort = abort_with_observation("successor-wrong-account", observation);
                        record_transfer_abort(&mut operation, abort)?;
                        return finish_transfer_abort(
                            operation,
                            run,
                            retired.overseer,
                            gated,
                            Some(id),
                            Some(&successor.target),
                            Some(by),
                            false,
                        );
                    }
                    let stop =
                        stop_runner(&mut operation, pane, Some(&successor.target), Some(id))?;
                    observation["note"] = json!("successor-wrong-account");
                    observation["runner"] = json!(stop);
                    return failed_after_retirement(
                        operation,
                        opened,
                        Some(id),
                        None,
                        &retired,
                        observation,
                        true,
                    );
                }
            };
            let identity = match polled {
                Polled::Ready { identity } => identity,
                Polled::Gone => {
                    return successor_exited(
                        operation,
                        opened,
                        runner,
                        None,
                        &retired,
                        "pane-gone",
                    );
                }
                ref pending @ Polled::Pending {
                    ref state,
                    ref identity,
                    ..
                } if state.auto_mode_migration() && answer_wait.is_some() => {
                    let abort = startup_refusal(&operation, successor, gated, pending, noted);
                    record_transfer_abort(&mut operation, abort)?;
                    return finish_transfer_abort(
                        operation,
                        run,
                        retired.overseer,
                        gated,
                        identity.as_ref().map(Recorded::identity).or(runner),
                        Some(&successor.target),
                        Some(by),
                        false,
                    );
                }
                Polled::Pending { reading, state, .. } => {
                    return Ok(unconfirmed_after_retirement(
                        operation,
                        opened,
                        runner,
                        None,
                        "successor-not-idle",
                        by,
                        pending_observation(&reading, &state),
                    ));
                }
                Polled::Unobservable { cause } => {
                    return Ok(unconfirmed_after_retirement(
                        operation,
                        opened,
                        runner,
                        None,
                        "pane-unobservable",
                        by,
                        json!({"cause": cause}),
                    ));
                }
            };
            operation.record_identity(gated, &identity)?;
            match deliver_brief(&mut operation, successor, pane, gated, Path::new(brief))? {
                Ok(delivered) => delivered,
                Err(undelivered) if undelivered.migration_open() && answer_wait.is_some() => {
                    let abort = abort_with_observation(&undelivered.note, undelivered.observation);
                    record_transfer_abort(&mut operation, abort)?;
                    return finish_transfer_abort(
                        operation,
                        run,
                        retired.overseer,
                        gated,
                        Some(identity.identity()),
                        Some(&successor.target),
                        Some(by),
                        false,
                    );
                }
                Err(undelivered) => {
                    return Ok(unconfirmed_after_retirement(
                        operation,
                        opened,
                        Some(identity.identity()),
                        undelivered.session_id,
                        &undelivered.note,
                        by,
                        undelivered.observation,
                    ));
                }
            }
        }
        // A brief recorded as delivering may have been pasted: it is never
        // pasted again, and the turn is waited for as after a delivery. One
        // typed before its session could be bound binds it now, by the same
        // rule as before a paste.
        Phase::Delivering {
            turns_before,
            session: None,
            ..
        } => match bind_runner_session(&operation, successor, opened)? {
            Ok(session) => {
                operation.record_phase(Phase::Delivered {
                    opened: opened.clone(),
                    turns_before: *turns_before,
                    session: session.clone(),
                })?;
                (*turns_before, session)
            }
            Err(undelivered) => {
                return Ok(unconfirmed_after_retirement(
                    operation,
                    opened,
                    runner,
                    None,
                    &undelivered.note,
                    by,
                    undelivered.observation,
                ));
            }
        },
        Phase::Delivering {
            turns_before,
            session: Some(session),
            ..
        }
        | Phase::Delivered {
            turns_before,
            session,
            ..
        } => (*turns_before, session.clone()),
        Phase::IdentityRead { pid, start, .. } => {
            // The last read before publication: the identity stands or the
            // runner is gone, and then its window, the runner's own, is
            // closed by exact id before the failure completes, the whole
            // recorded set consumed.
            let id = Identity {
                pid: u32::try_from(*pid).unwrap_or(u32::MAX),
                start: start.clone(),
            };
            return match operation.read_process(&id)? {
                ProcessRead::Live => {
                    let pane = if answer_wait.is_some() && opened.brief.is_some() {
                        match transfer_foreground(&mut operation, opened, &id, successor)? {
                            TransferDecision::Ready(pane) => pane,
                            TransferDecision::Wait(observation) => {
                                return Ok(hold_transfer(
                                    operation,
                                    opened,
                                    Some(&id),
                                    Some(by),
                                    observation,
                                ));
                            }
                            TransferDecision::Abort(abort) => {
                                record_transfer_abort(&mut operation, abort)?;
                                return finish_transfer_abort(
                                    operation,
                                    run,
                                    retired.overseer,
                                    opened,
                                    Some(&id),
                                    Some(&successor.target),
                                    Some(by),
                                    false,
                                );
                            }
                        }
                    } else {
                        pane.clone()
                    };
                    publish(
                        operation,
                        successor,
                        &pane,
                        Some(&id),
                        opened,
                        opened.session_id.clone(),
                        retired,
                        watch,
                    )
                }
                ProcessRead::Gone | ProcessRead::Stale { .. } => successor_exited(
                    operation,
                    opened,
                    Some(&id),
                    opened.session_id.clone(),
                    &retired,
                    "pane-gone",
                ),
                ProcessRead::Unreadable { cause } => Ok(unconfirmed_after_retirement(
                    operation,
                    opened,
                    Some(&id),
                    opened.session_id.clone(),
                    "successor-unreadable",
                    by,
                    json!({"cause": cause}),
                )),
            };
        }
    };
    let opened = gated.as_ref().unwrap_or(opened);
    let runner = opened.identity.as_ref().or(runner);
    // The same brief proof holds when the predecessor ended on its own.
    let file = Path::new(&session.file);
    let brief = opened
        .brief
        .as_deref()
        .ok_or_else(|| Error::refused("brief-missing", &[]))?;
    let brief = read_brief(Path::new(brief))?;
    let confirmed = match answer_wait {
        Some(answer) => operation.observe_delivered_turn(
            successor.harness,
            pane,
            file,
            turns_before,
            &brief,
            answer,
            previous_wait,
            runner.map(|id| (id, &successor.target)),
        )?,
        None => operation.await_delivered_turn(
            successor.harness,
            (pane, runner),
            file,
            turns_before,
            &brief,
            None,
        )?,
    };
    if answer_wait.is_some() {
        return match transfer_turn(&mut operation, confirmed, opened, runner, successor, pane)? {
            TransferDecision::Ready(pane) => publish(
                operation,
                successor,
                &pane,
                runner,
                opened,
                Some(session.session_id),
                retired,
                watch,
            ),
            TransferDecision::Wait(observation) => Ok(hold_transfer(
                operation,
                opened,
                runner,
                Some(by),
                observation,
            )),
            TransferDecision::Abort(abort) => {
                record_transfer_abort(&mut operation, abort)?;
                finish_transfer_abort(
                    operation,
                    run,
                    retired.overseer,
                    opened,
                    runner,
                    Some(&successor.target),
                    Some(by),
                    false,
                )
            }
        };
    }
    match confirmed {
        TurnConfirm::Recorded => publish(
            operation,
            successor,
            pane,
            runner,
            opened,
            Some(session.session_id),
            retired,
            watch,
        ),
        TurnConfirm::TurnFailed { .. } => unreachable!("a cold start does not wait for an answer"),
        TurnConfirm::PaneGone => successor_exited(
            operation,
            opened,
            runner,
            Some(session.session_id),
            &retired,
            "pane-gone",
        ),
        TurnConfirm::PaneUnobservable { cause } => Ok(unconfirmed_after_retirement(
            operation,
            opened,
            runner,
            Some(session.session_id),
            "pane-unobservable",
            by,
            json!({"cause": cause, "turns_before": turns_before, "file": session.file}),
        )),
        TurnConfirm::Pending { observation } | TurnConfirm::Unconfirmed { observation } => {
            Ok(unconfirmed_after_retirement(
                operation,
                opened,
                runner,
                Some(session.session_id),
                "brief-unconfirmed",
                by,
                observation,
            ))
        }
    }
}

/// Why the gate before the paste read the screen as its last resort: the
/// reason a succession's outcome carries under `fallback`.
#[derive(Clone, Copy)]
enum Fallback {
    /// No harness process held the pane by the bound.
    HarnessNotUp,
    /// The harness records no start before it takes typed input.
    NoStartRecord,
    /// The harness held its pane but no start record stood by the bound.
    StartRecordAbsent,
    /// No overseer mailbox directory stands, so the session-start-row hook
    /// writes no row.
    StartRowsUnavailable,
    /// The start record, or where it would stand, could not be read.
    StartRecordUnreadable,
    /// The runner's account did not read back as the one its launch named.
    AccountNotNamed,
}

impl Fallback {
    fn word(self) -> &'static str {
        match self {
            Fallback::HarnessNotUp => "harness-not-up",
            Fallback::NoStartRecord => "no-start-record",
            Fallback::StartRecordAbsent => "start-record-absent",
            Fallback::StartRowsUnavailable => "start-rows-unavailable",
            Fallback::StartRecordUnreadable => "start-record-unreadable",
            Fallback::AccountNotNamed => "account-not-named",
        }
    }
}

/// Whether the screen read once before the paste lets the brief go in once
/// the harness's start record stands: its composer, or a screen no rule
/// knows. Every state the judge recognises as taking no input holds the
/// brief for the idle wait.
fn pastes(state: &State) -> bool {
    match state {
        State::Idle | State::Unjudged { .. } => true,
        State::Working
        | State::Asking { .. }
        | State::RateLimitSwitch
        | State::Walled { .. }
        | State::ManagedPolicyFailed
        | State::Exited => false,
    }
}

/// Whether a screen read after the brief's turn, or at the publication,
/// holds the runner: a dialog, a wall or a rate-limit switch the judge
/// recognises. A screen no rule knows holds nothing.
fn blocks(state: &State) -> bool {
    match state {
        State::Asking { .. }
        | State::RateLimitSwitch
        | State::Walled { .. }
        | State::ManagedPolicyFailed => true,
        State::Idle | State::Working | State::Exited | State::Unjudged { .. } => false,
    }
}

enum PasteGate {
    Pane(Polled),
    WrongAccount {
        identity: Recorded<Identity>,
        observation: Value,
    },
}

/// The shared pre-brief gate for a new launch and a WindowOpened reconcile.
/// Only a runner whose account reads back as named can use its start row
/// to type onto an unfamiliar screen. An unread account uses the idle
/// gate. Recheck the account after the screen read because a wrapper can
/// exec the harness under the same process identity with a different account.
fn ready_to_paste(
    operation: &mut Operation,
    successor: &Successor,
    pane: &Runner,
    opened: &mut OpenedPane,
    runner: Option<&Identity>,
    deadline: Instant,
    noted: &mut Map<String, Value>,
) -> Result<PasteGate> {
    let owns = |name: &str| successor.target.owns(name);
    let declined_for = reserved_decline_foreground(operation);
    let identity = match operation.await_held(
        pane,
        successor.harness,
        &owns,
        runner.or(declined_for.as_ref()),
        None,
        deadline,
    )? {
        Polled::Ready { identity } => identity,
        polled @ Polled::Pending { .. } => {
            noted.insert("fallback".to_owned(), json!(Fallback::HarnessNotUp.word()));
            return Ok(PasteGate::Pane(polled));
        }
        polled @ (Polled::Gone | Polled::Unobservable { .. }) => {
            return Ok(PasteGate::Pane(polled));
        }
    };
    let started = match successor.read_back(identity.identity().pid) {
        AccountRead::Named => start_record(operation, successor, pane, opened, deadline),
        AccountRead::Other(observation) => {
            return Ok(PasteGate::WrongAccount {
                identity,
                observation,
            });
        }
        AccountRead::Unread { cause } => {
            noted.insert("account_read".to_owned(), json!(cause));
            Err(Fallback::AccountNotNamed)
        }
    };
    let runner = identity.identity();
    match started {
        Ok(session_id) => {
            if let Some(id) = session_id {
                opened.session_id = Some(id);
                operation.record_phase(Phase::WindowOpened {
                    opened: opened.clone(),
                })?;
            }
            match operation.read_runner_screen(pane, successor.harness, &owns, Some(runner))? {
                Reading::Gone => return Ok(PasteGate::Pane(Polled::Gone)),
                Reading::Live((
                    Foreground {
                        harness: Some(identity),
                        ..
                    },
                    state,
                    screen,
                )) if pastes(&state) => match successor.read_back(identity.identity().pid) {
                    AccountRead::Named => {
                        noted.insert(
                            "paste_screen".to_owned(),
                            json!({"state": state, "screen_tail": observe::screen_tail(&screen)}),
                        );
                        return Ok(PasteGate::Pane(Polled::Ready { identity }));
                    }
                    AccountRead::Other(observation) => {
                        return Ok(PasteGate::WrongAccount {
                            identity,
                            observation,
                        });
                    }
                    AccountRead::Unread { cause } => {
                        noted.insert("account_read".to_owned(), json!(cause));
                        noted.insert(
                            "fallback".to_owned(),
                            json!(Fallback::AccountNotNamed.word()),
                        );
                    }
                },
                Reading::Live(_) | Reading::Unreadable { .. } => {}
            }
        }
        Err(fallback) => {
            noted.insert("fallback".to_owned(), json!(fallback.word()));
        }
    }
    await_paste_gate(operation, successor, pane, runner, noted)
}

/// The idle wait used before binding and at the paste boundary. A transfer
/// can reserve one decline, and waits for the same composer after it.
fn await_paste_gate(
    operation: &mut Operation,
    successor: &Successor,
    pane: &Runner,
    runner: &Identity,
    noted: &mut Map<String, Value>,
) -> Result<PasteGate> {
    let owns = |name: &str| successor.target.owns(name);
    let mut stop_at_migration = successor.harness == Harness::Claude
        && operation
            .transfer()
            .is_some_and(|transfer| transfer.auto_mode_decline.is_none());
    loop {
        let identity = match operation.await_brief_screen(
            pane,
            successor.harness,
            &owns,
            runner,
            stop_at_migration,
        )? {
            ControlFlow::Continue(polled) => {
                return Ok(checked_paste_gate(successor, polled, noted));
            }
            ControlFlow::Break(identity) => identity,
        };
        stop_at_migration = false;
        match successor.read_back(identity.identity().pid) {
            AccountRead::Named => {
                let account_matches = |pid| matches!(successor.read_back(pid), AccountRead::Named);
                if let Some(error) = operation.decline_auto_mode_migration(
                    pane,
                    &owns,
                    identity.identity(),
                    &account_matches,
                )? {
                    noted.insert("auto_mode_decline".to_owned(), json!(error.key()));
                }
            }
            AccountRead::Other(observation) => {
                return Ok(PasteGate::WrongAccount {
                    identity,
                    observation,
                });
            }
            AccountRead::Unread { cause } => {
                noted.insert("account_read".to_owned(), json!(cause));
            }
        }
    }
}

fn checked_paste_gate(
    successor: &Successor,
    polled: Polled,
    noted: &mut Map<String, Value>,
) -> PasteGate {
    if let Polled::Ready { identity } = polled {
        match successor.read_back(identity.identity().pid) {
            AccountRead::Named => {}
            AccountRead::Other(observation) => {
                return PasteGate::WrongAccount {
                    identity,
                    observation,
                };
            }
            AccountRead::Unread { cause } => {
                noted.insert("account_read".to_owned(), json!(cause));
            }
        }
        return PasteGate::Pane(Polled::Ready { identity });
    }
    PasteGate::Pane(polled)
}

/// The record the runner's harness wrote of this launch's session start,
/// waited for until `deadline`: the session-start-row hook's `SessionStart`
/// row in the rows file of the runner's pane, written by this harness since
/// the window opened and, where the launch fixed the session's id, naming
/// that id. Only a harness that writes it before it takes typed input has
/// one ([`Harness::records_start_before_input`]). `Ok` carries the session
/// id the row names where the launch fixed none; `Err` why none stands. The
/// rows file is read where the hook writes it, the overseer mailbox
/// directory under the checkout's common root, found by the same rule.
fn start_record(
    operation: &Operation,
    successor: &Successor,
    pane: &Runner,
    opened: &OpenedPane,
    deadline: Instant,
) -> std::result::Result<Option<String>, Fallback> {
    let harness = successor.harness;
    if !harness.records_start_before_input() {
        return Err(Fallback::NoStartRecord);
    }
    let dir = crate::settings::roots(&successor.cwd)
        .map_err(|_| Fallback::StartRecordUnreadable)?
        .common
        .join(crate::rows::OVERSEER_DIR);
    match std::fs::metadata(&dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(Fallback::StartRowsUnavailable),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Fallback::StartRowsUnavailable);
        }
        Err(_) => return Err(Fallback::StartRecordUnreadable),
    }
    let file = match pane {
        Runner::Tmux(pane) => crate::rows::session_file(&dir, pane.server.pid, &pane.id),
        Runner::Herdr(herdr) => {
            crate::rows::managed_herdr_session_file(&dir, &herdr.terminal.local_name())
                .map_err(|_| Fallback::StartRecordUnreadable)?
        }
    };
    let since = opened.since_ms / 1000;
    loop {
        let unreadable = match crate::rows::start_row(&file) {
            Reading::Live(row)
                if row.harness.as_deref() == Some(harness.name())
                    && row.at.is_some_and(|at| at >= since) =>
            {
                match (&opened.session_id, row.session_id) {
                    (None, id) => return Ok(id),
                    (Some(fixed), Some(id)) if *fixed == id => return Ok(None),
                    // Another session's start: not this launch's record.
                    (Some(_), _) => false,
                }
            }
            Reading::Live(_) | Reading::Gone => false,
            Reading::Unreadable { .. } => true,
        };
        if operation.now() >= deadline {
            return Err(if unreadable {
                Fallback::StartRecordUnreadable
            } else {
                Fallback::StartRecordAbsent
            });
        }
        operation.pause();
    }
}

/// What stopped a delivery: the note the outcome carries, the runner's
/// bound session where it got that far, and the observation beside it.
struct Undelivered {
    note: String,
    session_id: Option<String>,
    observation: Value,
}

impl Undelivered {
    fn migration_open(&self) -> bool {
        self.observation["cause"] == observe::AUTO_MODE_MIGRATION_OPEN
    }
}

fn undelivered(note: &str, session_id: Option<String>, observation: Value) -> Undelivered {
    Undelivered {
        note: note.to_owned(),
        session_id,
        observation,
    }
}

/// The runner's own session bound, or the refusal that stops its delivery:
/// a store that could not be read whole names its cause, and zero or
/// several candidates bind none.
fn bind_runner_session(
    operation: &Operation,
    successor: &Successor,
    opened: &OpenedPane,
) -> Result<std::result::Result<BoundSession, Undelivered>> {
    Ok(match successor.bind_session(operation, opened)? {
        Binding::Bound(session) => Ok(session),
        Binding::Unreadable { cause } => Err(undelivered(
            "session-store-unreadable",
            None,
            json!({"cause": cause}),
        )),
        Binding::Absent => Err(undelivered("session-unbound", None, json!({}))),
        Binding::Ambiguous(sessions) => Err(undelivered(
            "session-ambiguous",
            None,
            json!({"sessions": sessions}),
        )),
    })
}

/// Bind the runner's own session file and type the held `brief` into its
/// pane: the user turns that file held before the paste and the bound
/// session, or what stopped the delivery. The session is bound before the
/// paste, except for a fresh session of a harness that writes it only at
/// its first turn (`session_written_at_first_turn`): its brief is typed
/// first and the session its start record named, else the one session that
/// appeared since the window opened, is bound after, holding no turn before
/// the brief. Either way the turn that
/// confirms it is the runner's own; a store that could not be read whole
/// stops it with the cause, the runner live. The `delivering` phase is
/// written before the paste and `delivered` once the session is bound after
/// it: a brief refused before the paste leaves the phase as it stood, so a
/// repeat types it; one whose paste went unanswered, or whose session was
/// not yet bound, is never typed again, and its turn alone says whether it
/// went in.
fn deliver_brief(
    operation: &mut Operation,
    successor: &Successor,
    pane: &Runner,
    opened: &OpenedPane,
    brief: &Path,
) -> Result<std::result::Result<(u64, BoundSession), Undelivered>> {
    // A fresh session of a harness that writes its file at its first turn
    // has none yet, whether or not its start record named its id; a resumed
    // one's stands and is bound before the paste.
    let typed_first = successor.harness.session_written_at_first_turn()
        && match &opened.session_id {
            None => true,
            Some(id) => matches!(
                crate::effects::fixed_id_file(
                    successor.harness,
                    &successor.home,
                    &successor.cwd,
                    id
                ),
                Reading::Gone
            ),
        };
    let bound = if typed_first {
        None
    } else {
        match bind_runner_session(operation, successor, opened)? {
            Ok(session) => Some(session),
            Err(undelivered) => return Ok(Err(undelivered)),
        }
    };
    let turns_before = match &bound {
        Some(session) => operation.user_turns(successor.harness, Path::new(&session.file))?,
        None => 0,
    };
    let bound_id = || bound.as_ref().map(|s| s.session_id.clone());
    let text = match read_brief(brief) {
        Ok(text) => text,
        Err(e) => return Ok(Err(undelivered(e.key(), bound_id(), json!({})))),
    };
    let text = text.trim_end();
    let check_screen = successor.harness == Harness::Claude && operation.transfer().is_some();
    let delivered = operation.deliver_runner(
        pane,
        opened.identity.as_ref(),
        text,
        Phase::Delivering {
            opened: opened.clone(),
            turns_before,
            session: bound.clone(),
            lines: text.lines().count() as u64,
        },
        |operation| {
            if !check_screen {
                return Ok(Ok(()));
            }
            let Some(runner) = opened.identity.as_ref() else {
                return Ok(Err(undelivered(
                    "successor-identity-missing",
                    bound_id(),
                    json!({}),
                )));
            };
            let mut noted = Map::new();
            let abort = match await_paste_gate(operation, successor, pane, runner, &mut noted)? {
                PasteGate::Pane(Polled::Ready { .. }) => return Ok(Ok(())),
                PasteGate::Pane(polled) => {
                    startup_refusal(operation, successor, opened, &polled, &noted)
                }
                PasteGate::WrongAccount { observation, .. } => {
                    startup_evidence("successor-wrong-account", observation, &noted)
                }
            };
            Ok(Err(undelivered(
                &abort.note,
                bound_id(),
                abort_fields(&abort),
            )))
        },
    )?;
    let delivered = match delivered {
        Ok(delivered) => delivered,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let stopped = match delivered {
        crate::effects::Delivery::Pasted => None,
        crate::effects::Delivery::Unsent(e) => Some(("brief-unsent", e.key())),
        crate::effects::Delivery::Unanswered(e) => Some(("brief-undelivered", e.key())),
    };
    if let Some((note, cause)) = stopped {
        return Ok(Err(undelivered(note, bound_id(), json!({"cause": cause}))));
    }
    let session = match bound {
        Some(session) => session,
        None => match bind_runner_session(operation, successor, opened)? {
            Ok(session) => session,
            Err(undelivered) => return Ok(Err(undelivered)),
        },
    };
    operation.record_phase(Phase::Delivered {
        opened: opened.clone(),
        turns_before,
        session: session.clone(),
    })?;
    Ok(Ok((turns_before, session)))
}

/// Read the runner holding its pane and pass the screen check within the
/// bound, record its identity, settle the predecessor's recorded handles and
/// publish the runner as the successor. The identity is recorded before the
/// outcome, so a reconcile after this process ends publishes the same
/// process or reads it gone. With a delivered brief, `holds` rejects a
/// recognised dialog, wall or rate-limit switch. Without a brief, it
/// requires an idle composer. The predecessor's window is a
/// handle of the record the publication moves: a close the host did not
/// answer for keeps the succession `unconfirmed` at this phase, the
/// successor live and the brief delivered, and the reconcile closes it again
/// before it publishes. A start's fleet watch (`watch`) is
/// launched here, after the runner's identity is read and before the
/// publication, through the handle's job launch: a launch that refuses or
/// never claims holds the start `unconfirmed` naming it, the runner live
/// and the record naming no controller, and the reconcile runs the step
/// again; the watch found or launched goes on the wire as `overseer.watch`.
#[allow(clippy::too_many_arguments)]
#[allow(
    clippy::disallowed_methods,
    reason = "the session's idle shell closes once the controller is published and its pane kept, after the publication has consumed the operation handle"
)]
fn publish(
    mut operation: Operation,
    successor: &Successor,
    pane: &Runner,
    runner: Option<&Identity>,
    opened: &OpenedPane,
    session_id: Option<String>,
    retired: Retired,
    watch: Option<Companion>,
) -> Result<EffectOutcome> {
    let by = retired.by;
    let deadline = operation.verify_deadline()?;
    let (holds, not_accepted): (fn(&State) -> bool, _) = if opened.brief.is_some() {
        (blocks, "successor-not-up")
    } else {
        (|state| !idle(state), "successor-not-idle")
    };
    let identity = match operation.await_held(
        pane,
        successor.harness,
        &|name| successor.target.owns(name),
        runner,
        Some(&holds),
        deadline,
    )? {
        Polled::Ready { identity } => identity,
        Polled::Gone => {
            return successor_exited(operation, opened, runner, session_id, &retired, "pane-gone");
        }
        Polled::Pending { reading, state, .. } => {
            return Ok(unconfirmed_after_retirement(
                operation,
                opened,
                runner,
                session_id,
                not_accepted,
                by,
                pending_observation(&reading, &state),
            ));
        }
        Polled::Unobservable { cause } => {
            return Ok(unconfirmed_after_retirement(
                operation,
                opened,
                runner,
                session_id,
                "pane-unobservable",
                by,
                json!({"cause": cause}),
            ));
        }
    };
    // The bound session is recorded with the identity, so a reconcile at
    // this phase publishes it whatever bound it.
    let mut read = opened.clone();
    if session_id.is_some() {
        read.session_id = session_id.clone();
    }
    operation.record_phase(Phase::IdentityRead {
        opened: read,
        pid: identity.identity().pid as u64,
        start: identity.identity().start.clone(),
    })?;
    operation.read_receipt_with(pane.tmux().map(|pane| (pane, identity.identity())))?;
    // The whole recorded set is consumed. The predecessor's handles the
    // retirement added are discharged first: its identity by this run's
    // read, its window by the close made in this run or now. The runner's
    // pane and identity then pass to the record the publication writes.
    if let Some(recorded) = crate::effects::predecessor_identity(retired.overseer) {
        operation.read_process(&recorded)?;
    }
    let window = match retired.window {
        Some(window) => window,
        None => retire_predecessor(pane, retired.overseer, || {
            operation.close_overseer_window(retired.overseer)
        })?,
    };
    let window_word = window.word();
    if operation.mixed()
        && let Some(cause) = window.unreadable_cause()
    {
        return Ok(unconfirmed_after_retirement(
            operation,
            opened,
            Some(identity.identity()),
            session_id,
            "predecessor-cleanup-unreadable",
            by,
            json!({"cause": cause}),
        ));
    }
    let mut watch_job = None;
    if let Some(words) = watch {
        match operation.ensure_watch(&words)?.held() {
            Ok(job) => watch_job = Some(job),
            Err((note, mut observation)) => {
                observation["predecessor_window"] = json!(window_word);
                return Ok(unconfirmed_after_retirement(
                    operation,
                    opened,
                    Some(identity.identity()),
                    session_id,
                    note,
                    by,
                    observation,
                ));
            }
        }
    }
    // The controller's pane outlives its harness from here, past the last
    // poll of it: with no other window in its session, the dead pane is what
    // keeps the session the dead-overseer recovery opens the successor in. A
    // pane that cannot be kept is said on the outcome; it closes with its
    // harness.
    let kept = pane
        .tmux()
        .and_then(|pane| match operation.standing_pane(pane.clone()) {
            Ok(token) => operation
                .keep_pane(&token)
                .err()
                .map(|e| e.key().to_owned()),
            Err(_) => Some("pane-not-standing".to_owned()),
        });
    let observation = json!({
        "retired": true,
        "retired_by": by,
        "predecessor_window": window_word,
        "note": "successor-confirmed",
    });
    let mut members = serde_json::Map::new();
    if let Runner::Herdr(herdr) = pane {
        let binding = host::HerdrController {
            terminal: herdr.terminal.clone(),
            original: herdr.original.clone(),
            foreground: identity.identity().clone(),
        };
        if let Err(error) = binding.require_retirement_target() {
            return Ok(unconfirmed_after_retirement(
                operation,
                opened,
                Some(identity.identity()),
                session_id,
                "successor-unobservable",
                by,
                json!({"cause": error.key()}),
            ));
        }
        let dir = crate::settings::roots(&successor.cwd)?
            .common
            .join(crate::rows::OVERSEER_DIR);
        let rows = crate::rows::managed_herdr_session_file(&dir, &binding.terminal.local_name())?;
        members.insert("session_rows".to_owned(), json!(rows));
    } else if let Some(pane) = pane.tmux() {
        members.insert("tmux_session".to_owned(), json!(pane.session));
    }
    let shell = opened
        .tmux()
        .and_then(|tmux| tmux.idle_shell.as_deref())
        .filter(|_| kept.is_none());
    let shell = match shell {
        Some(_) if operation.preserves_destination_shell() => None,
        _ => shell,
    };
    let record = operation.record_path().to_path_buf();
    match operation.publish_controller(Published::Successor, opened, &identity, observation)? {
        Ok(mut outcome) => {
            // The session's idle shell goes only now, the controller
            // published and its pane kept: before, an abandon or the
            // runner's exit would take the session with a window that stood
            // alone. With its pane not kept the shell stands, so the
            // harness's exit leaves the session standing.
            if let Some(cause) =
                shell.and_then(|shell| pane.tmux().and_then(|pane| close_idle_shell(pane, shell)))
            {
                outcome.annotate("idle_shell", json!(cause));
            }
            if let Some(cause) = kept {
                outcome.annotate("pane_kept", json!(cause));
            }
            // The controller is published past its predecessor's retirement
            // either way: a seat that cannot be recorded is said on the
            // outcome.
            if let Err(e) = successor.sit(&record, identity.identity()) {
                outcome.annotate("seat", json!(e.key()));
            }
            Ok(outcome.with_wire(Wire {
                launch: Some(runner_wire(opened, Some(identity.identity()))),
                session_id,
                server_start: opened.tmux().map(|tmux| tmux.server_start),
                server_socket: opened.tmux().map(|tmux| tmux.socket.clone()),
                window: retired
                    .overseer
                    .herdr()?
                    .and_then(|_| pane.tmux().map(|pane| pane.window.clone())),
                home: Some(successor.home.display().to_string()),
                watch: watch_job,
                members,
            }))
        }
        Err(mut operation) => {
            let note = operation.publication_note();
            Ok(unconfirmed_after_retirement(
                *operation,
                opened,
                Some(identity.identity()),
                session_id,
                &note,
                by,
                json!({"predecessor_window": window_word}),
            ))
        }
    }
}

/// Stop a waiting runner exactly through the handle: the recorded
/// `identity` where the attempt carries one, else the pane's own process,
/// read by exact pane id and acquired as its own obligation before its stop;
/// then its window, the runner's own. Used when a failure before the
/// successor takes over must leave the predecessor in control, or when
/// nothing could publish it. With no `target` only that process is
/// signalled. Each process the stop names is discharged by its own stop and
/// nothing else: a recorded identity whose pid another process now holds
/// stays standing on that one stale reading. A stop that timed out or could
/// not read closes no window over it. The word is what the stop found.
fn stop_runner(
    operation: &mut Operation,
    pane: &Runner,
    target: Option<&Target>,
    identity: Option<&Identity>,
) -> Result<&'static str> {
    let owns = |name: &str| target.is_some_and(|t| t.owns(name));
    let pane = match pane {
        Runner::Tmux(pane) => pane,
        Runner::Herdr(herdr) => return operation.stop_managed_runner(herdr, identity, &owns),
    };
    // The pane's own process, read by exact pane id and acquired as its own
    // obligation before its stop; its token mints from that acquisition.
    let stop_pane_process = |operation: &mut Operation| -> Result<Option<Stop>> {
        Ok(match operation.pane_process(pane)? {
            Reading::Live(id) => match operation.standing_process(&id) {
                Some(token) => Some(operation.stop_process(token, &owns)?.answer().clone()),
                None => None,
            },
            Reading::Gone => Some(Stop::AlreadyGone),
            Reading::Unreadable { .. } => None,
        })
    };
    // The recorded identity where the attempt carries one. One that still
    // stands is stopped by its token; one already discharged (read gone) is
    // nothing to stop by, and its window is closed below. Only a reused pid
    // falls to the pane's own process.
    let stop = match identity {
        Some(id) => match operation.standing_process(id) {
            Some(token) => match operation.stop_process(token, &owns)?.answer().clone() {
                Stop::IdentityStale if operation.transfer().is_some() => Some(Stop::IdentityStale),
                Stop::IdentityStale => stop_pane_process(operation)?,
                stop @ (Stop::Stopped { .. }
                | Stop::AlreadyGone
                | Stop::Timeout { .. }
                | Stop::Unreadable { .. }) => Some(stop),
            },
            None => Some(Stop::AlreadyGone),
        },
        None => stop_pane_process(operation)?,
    };
    let Some(stop) = stop else {
        return Ok("unreadable");
    };
    let word = match &stop {
        Stop::Stopped { .. } => "stopped",
        Stop::AlreadyGone => "gone",
        Stop::IdentityStale => "stale",
        Stop::Timeout { .. } => "timeout",
        Stop::Unreadable { .. } => "unreadable",
    };
    match &stop {
        Stop::Stopped { .. } | Stop::AlreadyGone | Stop::IdentityStale => {
            // A pane closed alone is killed whatever runs in it, so a stop
            // that did not end the identity itself first proves the pane
            // still holds it.
            if operation.pane_retirement() == PaneRetirement::Pane
                && !matches!(stop, Stop::Stopped { .. })
            {
                match operation.pane_pid(pane)? {
                    Reading::Live(pid) if identity.is_some_and(|id| id.pid != pid) => {
                        return Ok("pane-foreground-changed");
                    }
                    Reading::Unreadable { cause } if cause != host::PANE_DEAD => return Ok(cause),
                    _ => {}
                }
            }
            if let Ok(token) = operation.standing_pane(pane.clone()) {
                match operation.retire_pane(token)? {
                    WindowClose::Preserved => return Ok("gone"),
                    WindowClose::Unobservable { cause } => return Ok(cause),
                    WindowClose::Window(host::Close::Unreadable { .. }) => {
                        return Ok("close-unreadable");
                    }
                    WindowClose::Window(host::Close::Closed | host::Close::AlreadyGone)
                    | WindowClose::Gone { .. }
                    | WindowClose::Unrecorded
                    | WindowClose::Herdr { .. } => {}
                }
            }
        }
        Stop::Timeout { .. } | Stop::Unreadable { .. } => {}
    }
    Ok(word)
}

// ---------------------------------------------------------------------------
// The explicit stop
// ---------------------------------------------------------------------------

/// The controller's recorded identity ended, or proven terminal with none
/// recorded: its window is closed through the handle, and the stop is
/// `confirmed` once every obligation of the record is discharged, else
/// `unconfirmed` with the cause and what stands, which the reconcile reads
/// again.
fn controller_retired(
    mut operation: Operation,
    overseer: &Overseer,
    mut observation: Value,
) -> Result<EffectOutcome> {
    let window = operation.close_overseer_window(overseer)?;
    observation["window"] = json!(window.word());
    Ok(operation.settle(Word::Confirmed, observation))
}

/// Retire the recorded controller exactly: its handles acquired at the
/// start, its identity stopped, or, with none recorded, proven terminal by
/// the terminal proof, then its window closed. A stale identity, a timeout or an
/// unreadable read is `unconfirmed`, never a name-based kill; a pane
/// standing under anything but shells with no identity is refused, since
/// nothing names what to stop. Runs
/// in the detached job: the process that asked answers from the controller's
/// own pane as often as not, so it is let exit before the pane is retired.
pub fn stop_controller_effect(run: &Run, intent_id: &str) -> Result<EffectOutcome> {
    let intent = read_intent(run.engine.path, intent_id)?;
    let mut operation = open(run, &intent)?;
    operation.await_caller_gone()?;
    let overseer = read_overseer(run.engine.path)?;
    if intent.target != overseer_target(overseer.generation.unwrap_or(0)) {
        return reconcile_stop(run, &intent);
    }
    operation.begin_retirement(&overseer)?;
    let target = overseer_target_of(&run.settings.engine.harness_binaries, &overseer)?;
    let owns = |name: &str| target.as_ref().is_some_and(|t| t.owns(name));
    if let Some(binding) = overseer.herdr()? {
        return retire_adopted(operation, &binding, Some(&owns));
    }
    match crate::effects::predecessor_identity(&overseer) {
        Some(identity) => {
            let Some(token) = operation.standing_process(&identity) else {
                return stop_without_identity(operation, &overseer, json!({}));
            };
            let stop = operation.stop_process(token, &owns)?;
            match stop.answer() {
                Stop::Stopped { .. } | Stop::AlreadyGone => controller_retired(
                    operation,
                    &overseer,
                    json!({"stop": "identity", "retired_by": "identity"}),
                ),
                Stop::IdentityStale => {
                    Ok(operation.hold(json!({"stop": "pending", "identity": "stale"})))
                }
                Stop::Timeout { pid } => Ok(operation
                    .hold(json!({"stop": "pending", "identity": "live", "timeout_pid": pid}))),
                Stop::Unreadable { pid, cause, .. } => Ok(operation.hold(json!({
                    "stop": "pending",
                    "identity": "unreadable",
                    "pid": pid,
                    "cause": cause,
                }))),
            }
        }
        None => stop_without_identity(operation, &overseer, json!({})),
    }
}

/// The read and exact stop for an adopted Herdr controller.
fn retire_herdr_binding(
    operation: &mut Operation,
    binding: &crate::host::HerdrController,
    stop: Option<&dyn Fn(&str) -> bool>,
) -> Result<std::result::Result<host::HerdrRetirement, String>> {
    use crate::host::HerdrRetirement::Standing;
    let disposition = match operation.read_herdr_retirement(binding)? {
        Ok(disposition) => disposition,
        Err(cause) => return Ok(Err(cause.to_owned())),
    };
    let disposition = match (disposition, stop) {
        (Standing, Some(owns)) => {
            let stopped = match operation.stop_adopted_foreground(binding, owns)? {
                Ok(stopped) => stopped,
                Err(cause) => return Ok(Err(cause.to_owned())),
            };
            let cause = match stopped.answer() {
                Stop::Stopped { .. } | Stop::AlreadyGone => None,
                Stop::IdentityStale => Some("identity-stale"),
                Stop::Timeout { .. } => Some("identity-timeout"),
                Stop::Unreadable { cause, .. } => Some(cause.as_str()),
            };
            if let Some(cause) = cause {
                return Ok(Err(cause.to_owned()));
            }
            match operation.read_herdr_retirement(binding)? {
                Ok(disposition) => disposition,
                Err(cause) => return Ok(Err(cause.to_owned())),
            }
        }
        (disposition, _) => disposition,
    };
    if operation.standing_process(&binding.foreground).is_some() {
        operation.read_process(&binding.foreground)?;
    }
    Ok(Ok(disposition))
}

fn retire_adopted(
    mut operation: Operation,
    binding: &crate::host::HerdrController,
    stop: Option<&dyn Fn(&str) -> bool>,
) -> Result<EffectOutcome> {
    let disposition = match retire_herdr_binding(&mut operation, binding, stop)? {
        Ok(disposition) => disposition,
        Err(cause) => {
            return Ok(operation.hold(json!({
                "stop": "pending", "terminal": "unconfirmed", "cause": cause,
            })));
        }
    };
    if matches!(disposition, host::HerdrRetirement::Standing) {
        return Ok(operation.hold(json!({"stop": "pending", "terminal": disposition.word()})));
    }
    Ok(operation.settle(
        Word::Confirmed,
        json!({"stop": "identity", "terminal": disposition.word(), "retired_by": "identity"}),
    ))
}

/// The stop's outcome for a record with no identity: the terminal proof
/// confirms it, a pane holding only shells among them; a pane standing
/// under anything else or a record nothing proves refuses it with
/// nothing signalled, an unreadable read holds it.
fn stop_without_identity(
    mut operation: Operation,
    overseer: &Overseer,
    mut observation: Value,
) -> Result<EffectOutcome> {
    Ok(match operation.terminal_proof(overseer)? {
        Proof::Proven { by } => {
            observation["stop"] = json!("none");
            observation["retired_by"] = json!(by);
            return controller_retired(operation, overseer, observation);
        }
        Proof::Standing { pid } => {
            observation["note"] = json!("identity-missing");
            observation["observed"] = json!("pane-present");
            observation["pid"] = json!(pid);
            operation.refuse("identity-missing", observation)
        }
        Proof::Empty => {
            observation["note"] = json!("identity-missing");
            operation.refuse("record-empty", observation)
        }
        Proof::Unproven { cause } => {
            observation["note"] = json!("identity-missing");
            operation.refuse(cause, observation)
        }
        Proof::Unreadable { cause } => {
            observation["stop"] = json!("pending");
            observation["note"] = json!("predecessor-unreadable");
            observation["cause"] = json!(cause);
            operation.hold(observation)
        }
    })
}

/// The stop cell of the reconcile matrix: the recorded identity read gone
/// confirms once its window is closed, live is a stop still to run (`stop:
/// pending`, which a repeated request runs), unreadable holds; with no
/// identity, the terminal proof decides as the effect does. A generation
/// moved past the intent's is `target-moved`.
pub fn reconcile_stop(run: &Run, intent: &Intent) -> Result<EffectOutcome> {
    let overseer = read_overseer(run.engine.path)?;
    let generation = overseer.generation.unwrap_or(0);
    let mut operation = open(run, intent)?;
    if intent.target != overseer_target(generation) {
        operation.read_standing(Some(&overseer))?;
        // The record the stop named has moved on: before any
        // signal it is refused; after one it retries on its own set alone
        // and settles once every handle is read gone,
        // else it holds.
        let observation = json!({"reconcile": "stop-controller", "generation": generation});
        if intent.obligations.as_ref().is_some_and(|set| {
            set.standing_obligations()
                .chain(set.discharged.iter().map(|entry| &entry.obligation))
                .any(|key| matches!(key, crate::intent::Obligation::HerdrTerminal { .. }))
        }) {
            return Ok(if operation.signalled() {
                operation.settle(Word::Failed, observation)
            } else {
                operation.refuse("target-moved", observation)
            });
        }
        return moved_target(operation, run, &overseer, observation);
    }
    let adopted = overseer.herdr()?;
    if adopted.is_none() {
        operation.read_standing(Some(&overseer))?;
    }
    // The outstanding-job predicate, the same both routes apply: a stop
    // handed to a detached job that never claimed stands as that job until it
    // claims or is read ended, so a repeated stop reconciles it rather than
    // starting a second job. Only once the job reads ended does the identity
    // judgement below let a repeat run the stop again.
    if operation.job_standing(intent)? {
        return Ok(
            operation.hold(json!({"reconcile": "stop-controller", "job": "possibly-started"}))
        );
    }
    // A stop that never began its retirement acquires the controller's
    // handles now: nothing below closes a window the record does not owe.
    if !operation.retirement_begun(&overseer)? {
        operation.begin_retirement(&overseer)?;
    }
    if let Some(binding) = adopted {
        return retire_adopted(operation, &binding, None);
    }
    let observation = json!({"reconcile": "stop-controller"});
    match crate::effects::predecessor_identity(&overseer) {
        Some(identity) => match operation.read_process(&identity)? {
            ProcessRead::Gone => controller_retired(
                operation,
                &overseer,
                json!({"reconcile": "stop-controller", "stop": "identity", "retired_by": "identity"}),
            ),
            ProcessRead::Stale { other } => {
                let mut observation = json!({
                    "reconcile": "stop-controller",
                    "stop": "pending",
                    "identity": "stale",
                    "observed_start": other.start,
                    "retired_by": "identity",
                });
                let readings = operation.count_stale(&identity, &mut observation)?;
                if readings >= 2 {
                    observation["stop"] = json!("identity");
                    controller_retired(operation, &overseer, observation)
                } else {
                    Ok(operation.hold(observation))
                }
            }
            ProcessRead::Live => Ok(operation.hold(
                json!({"reconcile": "stop-controller", "stop": "pending", "identity": "live"}),
            )),
            ProcessRead::Unreadable { cause } => Ok(operation.hold(json!({
                "reconcile": "stop-controller",
                "stop": "pending",
                "identity": "unreadable",
                "cause": cause,
            }))),
        },
        None => stop_without_identity(operation, &overseer, observation),
    }
}

// ---------------------------------------------------------------------------
// The succession cells of the reconcile matrix
// ---------------------------------------------------------------------------

/// The succession cells of the reconcile matrix, for a transfer and for a
/// start. The record moved past the intent's generation: refused before any
/// signal, retried on the intent's own set after one. Otherwise `retired` is
/// read from the
/// predecessor's identity or the terminal proof, never asserted. No phase,
/// or a runner opened with the predecessor still live: `failed` before
/// retirement, the runner stopped, the original pending restored. From
/// `retired` on, the succession completes as the effect would: the runner's
/// pane gone, or its server replaced or gone, is `failed`; an unanswering
/// server still running is `unconfirmed`; a successor the pending no longer
/// resolves is `unconfirmed` with the runner kept, and a pending gone
/// altogether stops the runner, since nothing could publish it; the brief,
/// turn and identity steps give `confirmed` or `unconfirmed` with the
/// runner kept.
pub fn reconcile_transfer(run: &Run, intent: &Intent) -> Result<EffectOutcome> {
    let deadline = intent
        .observation
        .as_ref()
        .and_then(|seen| seen.get("brief_wait"));
    let mut outcome = reconcile_transfer_with_deadline(run, intent, deadline)?;
    if let Some(deadline) = deadline
        && !outcome.ended()
        && !outcome.notes("brief_wait")
    {
        outcome.annotate("brief_wait", deadline.clone());
    }
    if matches!(
        intent.phase.as_ref(),
        Some(Phase::Delivering { opened, .. } | Phase::Delivered { opened, .. }
            | Phase::IdentityRead { opened, .. }) if opened.brief.is_some()
    ) && let Some(observation) = &intent.observation
    {
        for key in ["fallback", "paste_screen"] {
            if let Some(value) = observation.get(key) {
                outcome.annotate(key, value.clone());
            }
        }
    }
    Ok(outcome)
}

fn reconcile_transfer_with_deadline(
    run: &Run,
    intent: &Intent,
    previous_wait: Option<&Value>,
) -> Result<EffectOutcome> {
    let overseer = read_overseer(run.engine.path)?;
    let generation = overseer.generation.unwrap_or(0);
    let mode = Mode::of(intent.op);
    let mut operation = open(run, intent)?;
    // Every standing handle is read by its own key first.
    operation.read_standing(Some(&overseer))?;
    // The record moved past the generation the intent named, an
    // intent-stale reconciliation. Before any signal it is refused, nothing
    // signalled; after one it retries on its own set alone and settles once
    // every handle is read gone, else it holds with what stands.
    let binding_changed =
        mode == Mode::Transfer && !operation.transfer_stop_binding_matches(&overseer)?;
    if intent.target != overseer_target(generation) || binding_changed {
        if mode == Mode::Transfer {
            remember_transfer_abort(&mut operation, "target-moved", "target-moved")?;
            if let Some(Phase::Opening { opening }) = &intent.phase {
                let opened = match operation.recover_controller_opening(opening)? {
                    Recovered::Adopted { pane, identity, .. } => {
                        let tmux = opening.tmux().expect("a tmux receipt binds a tmux opening");
                        opening.opened(tmux.opened(pane.id), Some(identity))
                    }
                    Recovered::Herdr { opened } => *opened,
                    Recovered::Pending { note, cause } => {
                        return Ok(operation.hold(opening_observation(
                            "transfer",
                            note,
                            cause.as_deref(),
                        )));
                    }
                    Recovered::Failed { note, cause } => {
                        return Ok(operation
                            .settle(Word::Failed, opening_observation("transfer", note, cause)));
                    }
                };
                operation.record_phase(Phase::WindowOpened {
                    opened: opened.clone(),
                })?;
                return finish_transfer_abort(
                    operation,
                    run,
                    &overseer,
                    &opened,
                    opened.identity.as_ref(),
                    None,
                    None,
                    true,
                );
            }
            if let Some(opened) = intent.phase.as_ref().and_then(Phase::opened) {
                return finish_transfer_abort(
                    operation,
                    run,
                    &overseer,
                    opened,
                    recorded_runner_of(intent).as_ref(),
                    None,
                    None,
                    true,
                );
            }
            return Ok(operation.settle(
                Word::Failed,
                unbound_transfer_observation(
                    generation,
                    json!({"note": "target-moved", "cause": "target-moved"}),
                ),
            ));
        }
        let observation = unbound_transfer_observation(generation, json!({}));
        return moved_target(operation, run, &overseer, observation);
    }
    // Unread retirement cannot establish that the predecessor has ended.
    let mut stale = json!({});
    let retirement = read_retirement(&mut operation, &overseer, mode, &mut stale)?;
    if mode == Mode::Transfer
        && matches!(
            retirement,
            Retirement::Unreadable {
                cause: "hc-foreground-replaced"
            }
        )
    {
        remember_transfer_abort(
            &mut operation,
            "predecessor-replaced",
            "hc-foreground-replaced",
        )?;
        if let Some(opened) = intent.phase.as_ref().and_then(Phase::opened) {
            return finish_transfer_abort(
                operation,
                run,
                &overseer,
                opened,
                recorded_runner_of(intent).as_ref(),
                None,
                None,
                true,
            );
        }
        if intent.phase.is_none() {
            return Ok(operation.settle(
                Word::Failed,
                json!({"retired": false, "note":"predecessor-replaced"}),
            ));
        }
        // An opening can still own an unanswered host call. Reconcile that
        // receipt below before letting a later generation bind the terminal.
    }
    if mode == Mode::Transfer
        && let Some(opened) = intent.phase.as_ref().and_then(Phase::opened)
    {
        let runner = recorded_runner_of(intent);
        if operation
            .transfer()
            .is_some_and(|progress| progress.abort.is_none())
            && let Some(runner) = &runner
            && let Some(cause) = transfer_successor_end(&mut operation, opened, runner)?
        {
            remember_transfer_abort(&mut operation, "successor-exited", cause)?;
        }
        if operation
            .transfer()
            .is_some_and(|progress| progress.abort.is_some())
        {
            let retired = match retirement {
                Retirement::Retired { by } => Some(by),
                _ => None,
            };
            let successor = overseer
                .pending
                .as_ref()
                .and_then(|pending| Successor::opened(run.settings, pending, opened).ok());
            return finish_transfer_abort(
                operation,
                run,
                &overseer,
                opened,
                runner.as_ref(),
                successor.as_ref().map(|successor| &successor.target),
                retired,
                false,
            );
        }
    }
    if let Some(cause) = pending_transfer_stop(&operation) {
        return Ok(operation.hold(json!({
            "retired": false, "note": "predecessor-retiring", "cause": cause,
        })));
    }
    let (retirement, unproven) = match retirement {
        Retirement::Retired { by } => (Some(by), None),
        Retirement::Standing => (None, None),
        Retirement::Unproven { cause } => (None, Some(cause)),
        Retirement::Stale { readings } => {
            let mut outcome = unbound_transfer_unconfirmed(
                operation,
                generation,
                json!({
                    "note": "predecessor-stale",
                    "identity": "stale",
                    "readings": readings,
                    "retired": false,
                }),
            );
            if let Some(opened) = intent.phase.as_ref().and_then(Phase::opened) {
                outcome = outcome.with_wire(Wire {
                    launch: Some(runner_wire(opened, recorded_runner_of(intent).as_ref())),
                    ..Wire::default()
                });
            }
            return Ok(outcome);
        }
        Retirement::Unreadable { cause } => {
            return Ok(unbound_transfer_unconfirmed(
                operation,
                generation,
                json!({"note": "predecessor-unreadable", "cause": cause}),
            ));
        }
    };
    let retired = retirement.is_some();
    let Some(phase) = &intent.phase else {
        let mut observation = json!({"retired": retired, "note": "nothing-opened"});
        if let Some(by) = retirement {
            observation["retired_by"] = json!(by);
        }
        if let Some(cause) = unproven {
            observation["cause"] = json!(cause);
        }
        // No phase: the job that would write one has not. The outstanding-job
        // predicate reads the recorded set's job obligations: one the launcher
        // was asked for and that never claimed stands until its unit or group
        // reads ended; one never asked for, or one that claimed and died, left
        // nothing standing.
        if operation.job_standing(intent)? {
            observation["job"] = json!("possibly-started");
        } else if operation.job_ended() {
            observation["job"] = json!("ended");
        }
        return Ok(operation.settle(
            Word::Failed,
            unbound_transfer_observation(generation, observation),
        ));
    };
    // At `opening` the runner's window may or may not have opened before
    // this process ended: adopt the pane the intent's receipt names and
    // record it `window-opened`, fail the recorded pane that never
    // registered, or fail `nothing-opened`. Before retirement
    // an adopted runner is abandoned below, as a `window-opened` reconcile
    // abandons it. A pending reading binds no runner: the pending and the
    // panes stand as found, whether or not the predecessor retired, since
    // `record-outcome` moves nothing on an `unconfirmed` that names no
    // launch.
    let resolved;
    let mut receipted = None;
    let phase: &Phase = match phase {
        Phase::Opening { opening } => match operation.recover_controller_opening(opening)? {
            Recovered::Adopted {
                pane,
                identity,
                registered,
            } => {
                let opened = opening.opened(
                    opening.tmux().unwrap().opened(pane.id.clone()),
                    Some(identity),
                );
                operation.record_phase(Phase::WindowOpened {
                    opened: opened.clone(),
                })?;
                resolved = Phase::WindowOpened { opened };
                receipted = Some(registered);
                &resolved
            }
            Recovered::Herdr { opened } => {
                receipted = Some(json!({"herdr": opened.host}));
                resolved = Phase::WindowOpened { opened: *opened };
                &resolved
            }
            Recovered::Pending { note, cause } => {
                let mut observation = opening_observation("transfer", note, cause.as_deref());
                observation["retired"] = json!(retired);
                return Ok(unbound_transfer_unconfirmed(
                    operation,
                    generation,
                    observation,
                ));
            }
            Recovered::Failed { note, cause } => {
                let mut observation = opening_observation("transfer", note, cause);
                observation["retired"] = json!(retired);
                return Ok(operation.settle(
                    Word::Failed,
                    unbound_transfer_observation(generation, observation),
                ));
            }
        },
        resolved @ (Phase::WindowOpened { .. }
        | Phase::Delivering { .. }
        | Phase::Delivered { .. }
        | Phase::IdentityRead { .. }) => resolved,
        Phase::CloudCreate { .. } | Phase::Preparing { .. } => {
            unreachable!("a transfer creates no cloud session and asks no preparation")
        }
    };
    let mut outcome = judge_resolved(
        operation,
        run,
        &overseer,
        mode,
        retirement,
        unproven,
        phase,
        intent
            .watch
            .as_deref()
            .map(|words| watch_companion(run, words))
            .transpose()?,
        previous_wait,
    )?;
    if let Some(registered) = receipted {
        outcome.annotate("registered", registered);
    }
    Ok(outcome)
}

/// An `unconfirmed` transfer outcome that binds no runner: what stands as the
/// record holds it.
fn unbound_transfer_unconfirmed(
    operation: Operation,
    generation: u64,
    observation: Value,
) -> EffectOutcome {
    operation.hold(unbound_transfer_observation(generation, observation))
}

/// A controller target whose generation moved past the intent's: before
/// any signal the intent refuses `target-moved` with no
/// effect; after one it retries on its own recorded set alone, every standing
/// process stopped by its own token and every standing pane closed by its
/// full key, then settles `failed` once nothing stands, else holds. Nothing
/// the record names now is read or acted on; the harness word the record
/// carries only names the processes an exact stop may reach below a recorded
/// root.
fn moved_target(
    mut operation: Operation,
    run: &Run,
    overseer: &Overseer,
    mut observation: Value,
) -> Result<EffectOutcome> {
    if !operation.signalled() {
        return Ok(operation.refuse("target-moved", observation));
    }
    let target = overseer_target_of(&run.settings.engine.harness_binaries, overseer)?;
    let owns = |name: &str| target.as_ref().is_some_and(|t| t.owns(name));
    if let Some(cause) = operation.stop_standing_processes(&owns, None)? {
        observation["stop"] = json!(cause);
    }
    operation.close_standing_panes(Some(overseer))?;
    observation["cause"] = json!("target-moved");
    observation["signalled"] = json!(true);
    Ok(operation.settle(Word::Failed, observation))
}

/// The reconcile's word and the generation it read, on the observation.
fn unbound_transfer_observation(generation: u64, observation: Value) -> Value {
    let mut observation = observation;
    observation["reconcile"] = json!("transfer");
    observation["generation"] = json!(generation);
    observation
}

/// Judge a succession intent whose phase names a pane. Before retirement,
/// the brief delivered or not, a runner present is abandoned, unless the
/// retirement has begun, in which case the predecessor's handles stand
/// until they are read; once the predecessor reads retired the succession
/// completes as the effect would, or stops the runner where nothing could
/// publish it. `unproven` is the cause a record nothing
/// resolves read with, which abandons a runner opened
/// before retirement under it.
#[allow(clippy::too_many_arguments)]
fn judge_resolved(
    mut operation: Operation,
    run: &Run,
    overseer: &Overseer,
    mode: Mode,
    retirement: Option<&'static str>,
    unproven: Option<&'static str>,
    phase: &Phase,
    watch: Option<Companion>,
    previous_wait: Option<&Value>,
) -> Result<EffectOutcome> {
    let generation = overseer.generation.unwrap_or(0);
    let opened = phase
        .opened()
        .expect("a resolved transfer phase names a pane");
    let observed = operation.observe_runner(opened)?;
    let runner = recorded_runner(phase).or_else(|| reserved_decline_foreground(&operation));
    // The successor the pending names, with its preconditions; what a
    // failure here does with the runner depends on what stands below.
    let successor = match overseer.pending.as_ref() {
        None => Err("pending-missing"),
        Some(pending) => Successor::opened(run.settings, pending, opened).map_err(|e| e.key()),
    };
    if mode == Mode::Transfer && retirement.is_none() && unproven.is_none() {
        return resume_live_transfer(
            operation,
            run,
            overseer,
            phase,
            successor,
            watch,
            previous_wait,
        );
    }
    let by = match (retirement, phase) {
        (Some(by), _) => by,
        (None, Phase::WindowOpened { .. } | Phase::Delivering { .. } | Phase::Delivered { .. }) => {
            // The runner was opened, its brief typed or not, and the
            // predecessor still runs, or
            // nothing resolves it. Where this intent began the retirement,
            // the predecessor's handles stand signalled in its set: nothing
            // is abandoned over them, and the next reconcile reads them
            // again. Otherwise the abandon every refusal before the commit
            // point takes: the runner stopped exactly and the predecessor in
            // control. A pane the host did not answer for is left as it
            // stands, the intent open; one gone has nothing to stop.
            if operation.retirement_begun(overseer)? && unproven.is_none() {
                // The retirement began and the predecessor still reads live:
                // its stop is run again through the signalling method; one
                // that ends it lets the succession go on from the runner, any
                // other answer holds.
                let predecessor_target =
                    overseer_target_of(&run.settings.engine.harness_binaries, overseer)?;
                let owns = |name: &str| predecessor_target.as_ref().is_some_and(|t| t.owns(name));
                let token = crate::effects::predecessor_identity(overseer)
                    .and_then(|id| operation.standing_process(&id));
                let stopped = match token {
                    Some(token) => matches!(
                        operation.stop_process(token, &owns)?.answer(),
                        Stop::Stopped { .. } | Stop::AlreadyGone
                    ),
                    None => false,
                };
                if !stopped {
                    return Ok(operation.hold(json!({
                        "reconcile": "transfer",
                        "generation": generation,
                        "retired": false,
                        "note": "predecessor-retiring",
                    })));
                }
                "identity"
            } else {
                let note = match (&successor, mode, unproven) {
                    (_, _, Some(_)) => "predecessor-unproven",
                    (Ok(_), Mode::Transfer, None) => "abandoned-before-retirement",
                    (Ok(_), Mode::Start, None) => "overseer-live",
                    (Err(note), _, None) => note,
                };
                return match observed {
                    Observed::Present(pane) => abandoned_before_retirement(
                        operation,
                        opened,
                        runner.as_ref(),
                        &pane,
                        successor.as_ref().ok().map(|s| &s.target),
                        note,
                    ),
                    Observed::Gone { cause } => runner_gone_before_retirement(
                        operation,
                        opened,
                        runner.as_ref(),
                        note,
                        cause,
                    ),
                    Observed::Unobservable { cause } => Ok(operation.hold(json!({
                        "retired": false,
                        "note": note,
                        "runner": "unobservable",
                        "cause": cause,
                    }))),
                };
            }
        }
        // At `identity-read` the predecessor was confirmed terminal when the
        // phase was written; a reading that now finds a controller standing
        // is carried to the publication, which settles the record's handles
        // and so publishes nothing over a live identity.
        (
            None,
            Phase::Opening { .. }
            | Phase::CloudCreate { .. }
            | Phase::Preparing { .. }
            | Phase::IdentityRead { .. },
        ) => "recorded",
    };
    // What retired the predecessor and the handles its record names, settled
    // at the publication or a failure after retirement; an intent recorded
    // before the handles were acquired at retirement acquires them now.
    if !operation.retirement_begun(overseer)? {
        operation.begin_retirement(overseer)?;
        if let Some(prior) = crate::effects::predecessor_identity(overseer) {
            operation.read_process(&prior)?;
        }
    }
    let retired = Retired {
        by,
        overseer,
        window: None,
    };
    let successor = match successor {
        Ok(successor) => successor,
        // No pending: nothing can be published, so the live runner is
        // stopped exactly rather than left standing with no record, the
        // predecessor's handles consumed with the runner's.
        Err("pending-missing") => {
            let word = match observed {
                Observed::Present(pane) => {
                    stop_runner(&mut operation, &pane, None, runner.as_ref())?
                }
                Observed::Gone { .. } => {
                    read_runner(&mut operation, opened, runner.as_ref())?;
                    "gone"
                }
                Observed::Unobservable { cause } => {
                    return Ok(unconfirmed_after_retirement(
                        operation,
                        opened,
                        runner.as_ref(),
                        opened.session_id.clone(),
                        "pending-missing",
                        by,
                        json!({"reconcile": "transfer", "runner": "unobservable", "cause": cause}),
                    ));
                }
            };
            operation.read_receipt()?;
            if let Some(prior) = crate::effects::predecessor_identity(overseer) {
                operation.read_process(&prior)?;
            }
            operation.close_overseer_window(overseer)?;
            let mut outcome = operation.settle(
                Word::Failed,
                unbound_transfer_observation(
                    generation,
                    json!({"retired": true, "retired_by": by, "note": "pending-missing", "runner": word}),
                ),
            );
            if !outcome.ended() {
                outcome = outcome.with_wire(Wire {
                    launch: Some(runner_wire(opened, runner.as_ref())),
                    session_id: opened.session_id.clone(),
                    server_start: opened.tmux().map(|tmux| tmux.server_start),
                    server_socket: opened.tmux().map(|tmux| tmux.socket.clone()),
                    ..Wire::default()
                });
            }
            return Ok(outcome);
        }
        // The pending stands but no longer resolves (its directory or home
        // gone, its harness word unknown): the runner is kept under
        // `pending.runner` for a reconcile once it does.
        Err(note) => {
            return Ok(unconfirmed_after_retirement(
                operation,
                opened,
                runner.as_ref(),
                opened.session_id.clone(),
                note,
                by,
                json!({"reconcile": "transfer"}),
            ));
        }
    };
    let pane = match observed {
        Observed::Unobservable { cause } => {
            return Ok(unconfirmed_after_retirement(
                operation,
                opened,
                runner.as_ref(),
                opened.session_id.clone(),
                "pane-unobservable",
                by,
                json!({"reconcile": "transfer", "cause": cause}),
            ));
        }
        Observed::Gone { cause } => {
            return successor_exited(
                operation,
                opened,
                runner.as_ref(),
                opened.session_id.clone(),
                &retired,
                cause,
            );
        }
        Observed::Present(pane) => pane,
    };
    let answer_wait = mode.answer_wait(run.settings.engine)?;
    noted_outcome(|noted| {
        complete_transfer(
            operation,
            run,
            &successor,
            &pane,
            runner.as_ref(),
            phase,
            retired,
            watch,
            answer_wait,
            previous_wait,
            noted,
        )
    })
}

/// Replay the recorded delivery and judge the same successor before any
/// signal. An interruption can lose a stop receipt but cannot grant a new
/// stop without this proof.
fn resume_live_transfer(
    mut operation: Operation,
    run: &Run,
    overseer: &Overseer,
    phase: &Phase,
    successor: std::result::Result<Successor, &'static str>,
    watch: Option<Companion>,
    previous_wait: Option<&Value>,
) -> Result<EffectOutcome> {
    let opened = phase.opened().expect("live replay has a resolved opening");
    let mut runner = recorded_runner(phase).or_else(|| reserved_decline_foreground(&operation));
    let awaiting = |operation: Operation, cause| {
        operation.hold(json!({"retired": false, "note": "successor-unreadable", "cause": cause}))
    };
    let successor = match successor {
        Ok(successor) => successor,
        Err(cause) => {
            remember_transfer_abort(&mut operation, cause, cause)?;
            return finish_transfer_abort(
                operation,
                run,
                overseer,
                opened,
                runner.as_ref(),
                None,
                None,
                false,
            );
        }
    };
    let observed = operation.observe_runner(opened)?;
    let pane = match observed {
        Observed::Present(pane) => pane,
        Observed::Unobservable { cause } => {
            return Ok(operation.hold(json!({
                "retired": false,
                "note": "successor-unreadable",
                "runner": "unobservable",
                "cause": cause,
            })));
        }
        Observed::Gone { cause } => {
            if let Some(id) = &runner
                && !matches!(operation.read_transfer_runner(id)?, ProcessRead::Gone)
            {
                return Ok(awaiting(operation, "successor-identity-unsettled"));
            }
            remember_transfer_abort(&mut operation, "successor-exited", cause)?;
            return finish_transfer_abort(
                operation,
                run,
                overseer,
                opened,
                runner.as_ref(),
                Some(&successor.target),
                None,
                false,
            );
        }
    };
    let Some(brief) = opened.brief.as_deref() else {
        return abandoned_before_retirement(
            operation,
            opened,
            runner.as_ref(),
            &pane,
            Some(&successor.target),
            "abandoned-before-retirement",
        );
    };
    let mut opened = opened.clone();
    let bound = match phase {
        Phase::WindowOpened { .. } => {
            let deadline = operation.verify_deadline()?;
            let mut noted = Map::new();
            let gate = ready_to_paste(
                &mut operation,
                &successor,
                &pane,
                &mut opened,
                runner.as_ref(),
                deadline,
                &mut noted,
            )?;
            match gate {
                PasteGate::Pane(Polled::Ready { identity }) => {
                    operation.record_identity(&mut opened, &identity)?;
                    runner = Some(identity.identity().clone());
                    match deliver_brief(
                        &mut operation,
                        &successor,
                        &pane,
                        &opened,
                        Path::new(brief),
                    )? {
                        Ok(bound) => bound,
                        Err(undelivered) => {
                            let abort =
                                abort_with_observation(&undelivered.note, undelivered.observation);
                            record_transfer_abort(&mut operation, abort)?;
                            return finish_transfer_abort(
                                operation,
                                run,
                                overseer,
                                &opened,
                                runner.as_ref(),
                                Some(&successor.target),
                                None,
                                false,
                            );
                        }
                    }
                }
                PasteGate::Pane(Polled::Unobservable { cause }) => {
                    return Ok(awaiting(operation, cause));
                }
                gate => {
                    let abort = match gate {
                        PasteGate::WrongAccount {
                            identity,
                            observation,
                        } => {
                            operation.record_identity(&mut opened, &identity)?;
                            runner = Some(identity.identity().clone());
                            startup_evidence("successor-wrong-account", observation, &noted)
                        }
                        PasteGate::Pane(polled) => {
                            startup_refusal(&operation, &successor, &opened, &polled, &noted)
                        }
                    };
                    record_transfer_abort(&mut operation, abort)?;
                    return finish_transfer_abort(
                        operation,
                        run,
                        overseer,
                        &opened,
                        runner.as_ref(),
                        Some(&successor.target),
                        None,
                        false,
                    );
                }
            }
        }
        Phase::Delivering {
            session: None,
            turns_before,
            ..
        } => match bind_runner_session(&operation, &successor, &opened)? {
            Ok(session) => {
                operation.record_phase(Phase::Delivered {
                    opened: opened.clone(),
                    turns_before: *turns_before,
                    session: session.clone(),
                })?;
                (*turns_before, session)
            }
            Err(undelivered) => {
                let verify_ms = u64::try_from(run.settings.engine.verify.get()?.as_millis())
                    .unwrap_or(u64::MAX);
                if operation
                    .transfer_clock_ms()
                    .saturating_sub(opened.since_ms)
                    < verify_ms
                {
                    return Ok(operation.hold(json!({
                        "retired": false,
                        "note": undelivered.note,
                        "session": undelivered.observation,
                    })));
                }
                let abort = abort_with_observation(&undelivered.note, undelivered.observation);
                record_transfer_abort(&mut operation, abort)?;
                return finish_transfer_abort(
                    operation,
                    run,
                    overseer,
                    &opened,
                    runner.as_ref(),
                    Some(&successor.target),
                    None,
                    false,
                );
            }
        },
        Phase::Delivering {
            session: Some(session),
            turns_before,
            ..
        }
        | Phase::Delivered {
            session,
            turns_before,
            ..
        } => (*turns_before, session.clone()),
        Phase::IdentityRead { .. } => {
            return Ok(awaiting(operation, "predecessor-identity-still-live"));
        }
        Phase::Opening { .. } | Phase::CloudCreate { .. } | Phase::Preparing { .. } => {
            unreachable!("live replay has a resolved opening");
        }
    };
    let Some(runner) = runner.as_ref() else {
        return Ok(awaiting(operation, "successor-identity-missing"));
    };
    let answer = Mode::Transfer
        .answer_wait(run.settings.engine)?
        .expect("transfer checks answer");
    let text = read_brief(Path::new(brief))?;
    let turn = operation.observe_delivered_turn(
        successor.harness,
        &pane,
        Path::new(&bound.1.file),
        bound.0,
        &text,
        answer,
        previous_wait,
        Some((runner, &successor.target)),
    )?;
    let pane = match transfer_turn(
        &mut operation,
        turn,
        &opened,
        Some(runner),
        &successor,
        &pane,
    )? {
        TransferDecision::Ready(pane) => pane,
        TransferDecision::Wait(observation) => {
            return Ok(hold_transfer(
                operation,
                &opened,
                Some(runner),
                None,
                observation,
            ));
        }
        TransferDecision::Abort(abort) => {
            record_transfer_abort(&mut operation, abort)?;
            return finish_transfer_abort(
                operation,
                run,
                overseer,
                &opened,
                Some(runner),
                Some(&successor.target),
                None,
                false,
            );
        }
    };
    let Some(predecessor) = crate::effects::predecessor_identity(overseer) else {
        return Ok(awaiting(operation, "predecessor-identity-missing"));
    };
    if !transfer_binding_current(run, &operation, overseer, &predecessor)?
        || !operation.transfer_stop_binding_matches(overseer)?
    {
        return Ok(awaiting(operation, "predecessor-binding-changed"));
    }
    let predecessor_target = overseer_target_of(&run.settings.engine.harness_binaries, overseer)?;
    let owns = |name: &str| {
        predecessor_target
            .as_ref()
            .is_some_and(|target| target.owns(name))
    };
    let stop = retire_predecessor(&pane, overseer, || {
        operation.stop_transfer_predecessor(overseer, &predecessor, &owns)
    })?;
    if let Some(cause) = pending_transfer_stop(&operation) {
        return Ok(operation.hold(json!({
            "retired": false, "note": "predecessor-retiring", "cause": cause, "stop": stop,
        })));
    }
    match stop {
        Stop::Stopped { .. } | Stop::AlreadyGone => {}
        _ if operation
            .transfer()
            .is_some_and(|progress| progress.abort.is_some()) =>
        {
            return finish_transfer_abort(
                operation,
                run,
                overseer,
                &opened,
                Some(runner),
                Some(&successor.target),
                None,
                false,
            );
        }
        answer => {
            return Ok(operation.hold(json!({
                "retired": false, "note": "predecessor-retiring", "stop": answer,
            })));
        }
    }
    publish(
        operation,
        &successor,
        &pane,
        Some(runner),
        &opened,
        Some(bound.1.session_id),
        Retired {
            by: "identity",
            overseer,
            window: None,
        },
        watch,
    )
}

fn transfer_successor_end(
    operation: &mut Operation,
    opened: &OpenedPane,
    runner: &Identity,
) -> Result<Option<&'static str>> {
    let terminal = match operation.observe_runner(opened)? {
        Observed::Gone { cause } => Some(cause),
        Observed::Present(pane) => match operation.runner_pid(&pane)? {
            Reading::Gone => Some("pane-gone"),
            Reading::Unreadable {
                cause: host::PANE_DEAD,
            } => Some(host::PANE_DEAD),
            _ => None,
        },
        Observed::Unobservable { .. } => None,
    };
    if terminal.is_some() && matches!(operation.read_transfer_runner(runner)?, ProcessRead::Gone) {
        Ok(terminal)
    } else {
        Ok(None)
    }
}

fn hold_transfer(
    operation: Operation,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    retired: Option<&str>,
    mut observation: Value,
) -> EffectOutcome {
    let wire = held_runner_wire(&operation, opened, runner);
    observation["retired"] = json!(retired.is_some());
    if let Some(by) = retired {
        observation["retired_by"] = json!(by);
    }
    operation.hold(observation).with_wire(wire)
}

enum TransferDecision {
    Ready(Runner),
    Abort(TransferAbort),
    Wait(Value),
}

impl TransferDecision {
    fn unread(cause: &str) -> Self {
        Self::Wait(json!({"note": "successor-unreadable", "cause": cause}))
    }
}

fn transfer_turn(
    operation: &mut Operation,
    turn: TurnConfirm,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    successor: &Successor,
    pane: &Runner,
) -> Result<TransferDecision> {
    Ok(match turn {
        TurnConfirm::Recorded => match runner {
            Some(runner) => return transfer_foreground(operation, opened, runner, successor),
            // A legacy retired record can reach publication before it bound
            // its runner. Publication must still prove the foreground there.
            None => TransferDecision::Ready(pane.clone()),
        },
        TurnConfirm::Pending { mut observation } => {
            observation["note"] = json!("brief-unconfirmed");
            TransferDecision::Wait(observation)
        }
        TurnConfirm::TurnFailed { kind, reason } => {
            TransferDecision::Abort(successor_turn_refusal(successor, kind, reason))
        }
        TurnConfirm::Unconfirmed { observation } => {
            let note = if observation["cause"] == "delivery-screen-unreadable" {
                "brief-screen-unreadable"
            } else {
                "brief-unconfirmed"
            };
            TransferDecision::Abort(abort_with_observation(note, observation))
        }
        TurnConfirm::PaneUnobservable { cause } if cause != host::PANE_DEAD => {
            TransferDecision::unread(&cause)
        }
        TurnConfirm::PaneGone | TurnConfirm::PaneUnobservable { .. } => {
            let Some(runner) = runner else {
                return Ok(TransferDecision::unread("successor-identity-missing"));
            };
            match transfer_foreground(operation, opened, runner, successor)? {
                TransferDecision::Ready(_) => {
                    TransferDecision::unread("successor-terminal-changed")
                }
                decision => decision,
            }
        }
    })
}

fn transfer_foreground(
    operation: &mut Operation,
    opened: &OpenedPane,
    runner: &Identity,
    successor: &Successor,
) -> Result<TransferDecision> {
    let observed = operation.observe_runner(opened)?;
    let ended = |operation: &mut Operation, cause| -> Result<TransferDecision> {
        Ok(match operation.read_transfer_runner(runner)? {
            ProcessRead::Gone => {
                TransferDecision::Abort(TransferAbort::new("successor-exited", cause))
            }
            ProcessRead::Live => TransferDecision::unread("successor-identity-still-live"),
            ProcessRead::Stale { .. } => TransferDecision::unread("successor-identity-stale"),
            ProcessRead::Unreadable { cause } => TransferDecision::unread(cause),
        })
    };
    let pane = match observed {
        Observed::Present(pane) => pane,
        Observed::Gone { cause } => return ended(operation, cause),
        Observed::Unobservable { cause } => return Ok(TransferDecision::unread(cause)),
    };
    let owns = |name: &str| successor.target.owns(name);
    Ok(
        match operation.read_runner_screen(&pane, successor.harness, &owns, Some(runner))? {
            Reading::Gone => return ended(operation, "pane-gone"),
            Reading::Unreadable {
                cause: host::PANE_DEAD,
            } => return ended(operation, host::PANE_DEAD),
            Reading::Unreadable { cause } => TransferDecision::unread(cause),
            Reading::Live((foreground, state, _)) => match foreground.harness {
                Some(identity) if identity.identity() == runner => {
                    match (successor.read_back(runner.pid), state) {
                        (AccountRead::Other(_), _) => TransferDecision::Abort(TransferAbort::new(
                            "successor-wrong-account",
                            "successor-wrong-account",
                        )),
                        (_, state) if state.auto_mode_migration() => {
                            TransferDecision::Abort(TransferAbort::new(
                                "successor-not-ready",
                                observe::AUTO_MODE_MIGRATION_OPEN,
                            ))
                        }
                        (_, State::Asking { .. } | State::RateLimitSwitch) => {
                            TransferDecision::unread("successor-dialog-open")
                        }
                        (_, State::Walled { kind, .. }) => {
                            TransferDecision::Abort(successor_turn_refusal(
                                successor,
                                Some(kind.into()),
                                "first-turn-failed",
                            ))
                        }
                        (AccountRead::Unread { cause }, state) if !idle(&state) => {
                            TransferDecision::unread(cause)
                        }
                        _ => {
                            if let Runner::Herdr(herdr) = &pane {
                                let binding = host::HerdrController {
                                    terminal: herdr.terminal.clone(),
                                    original: herdr.original.clone(),
                                    foreground: runner.clone(),
                                };
                                if let Err(error) = binding.require_retirement_target() {
                                    return Ok(TransferDecision::unread(error.key()));
                                }
                            }
                            TransferDecision::Ready(pane)
                        }
                    }
                }
                _ if matches!(operation.read_transfer_runner(runner)?, ProcessRead::Gone) => {
                    TransferDecision::Abort(TransferAbort::new(
                        "successor-replaced",
                        "successor-foreground-mismatch",
                    ))
                }
                _ => TransferDecision::unread("successor-foreground-mismatch"),
            },
        },
    )
}

fn transfer_binding_current(
    run: &Run,
    operation: &Operation,
    overseer: &Overseer,
    id: &Identity,
) -> Result<bool> {
    let view = crate::effects::fleet_view_matching(run.engine.path, |_| false)?;
    let Some(current) = view.overseer else {
        return Ok(false);
    };
    Ok(current.generation == overseer.generation
        && current.extra.get("off").is_none_or(Value::is_null)
        && operation
            .admitted_lane_tmux_servers()
            .is_none_or(|endpoints| endpoints == view.lane_tmux_servers)
        && crate::effects::predecessor_identity(&current).as_ref() == Some(id)
        && current.herdr()? == overseer.herdr()?
        && ["pane", "server", "server_start", "server_socket"]
            .into_iter()
            .all(|key| current.extra.get(key) == overseer.extra.get(key)))
}

fn pending_transfer_stop(operation: &Operation) -> Option<&'static str> {
    let transfer = operation
        .transfer()
        .filter(|progress| progress.stop_in_progress)?;
    match operation.transfer_stop_end(&transfer) {
        Reading::Gone => None,
        Reading::Live(()) => Some("predecessor-stop-live"),
        Reading::Unreadable { cause } => Some(cause),
    }
}

fn remember_transfer_abort(operation: &mut Operation, note: &str, cause: &str) -> Result<()> {
    record_transfer_abort(operation, TransferAbort::new(note, cause)).map(|_| ())
}

fn record_transfer_abort(operation: &mut Operation, abort: TransferAbort) -> Result<TransferAbort> {
    let Some(mut transfer) = operation.transfer() else {
        return Ok(abort);
    };
    if let Some(saved) = transfer.abort {
        return Ok(saved);
    }
    transfer.abort = Some(abort.clone());
    operation.record_transfer(transfer)?;
    Ok(abort)
}

/// The abort decision survives changes to the successor and predecessor.
/// Only the exact runner is eligible for cleanup on this path.
#[allow(clippy::too_many_arguments)]
fn finish_transfer_abort(
    mut operation: Operation,
    run: &Run,
    overseer: &Overseer,
    opened: &OpenedPane,
    runner: Option<&Identity>,
    target: Option<&Target>,
    retired: Option<&str>,
    moved: bool,
) -> Result<EffectOutcome> {
    let mut transfer = operation
        .transfer()
        .expect("transfer abort owns transfer progress");
    let abort = transfer
        .abort
        .clone()
        .expect("abort is saved before cleanup");
    let reserved = transfer.auto_mode_decline.clone();
    let runner = runner.or(reserved.as_ref());
    let wire = held_runner_wire(&operation, opened, runner);
    if !moved
        && matches!(
            transfer.stop,
            TransferStop::Unsent | TransferStop::ProvedUnsent
        )
    {
        operation.return_transfer_predecessor(transfer.clone(), "not-signalled")?;
    }
    let mut cleanup = None;
    let runner_word = match operation.observe_runner(opened)? {
        Observed::Present(pane) => {
            let word = stop_runner(&mut operation, &pane, target, runner)?;
            if !matches!(word, "gone" | "stopped") {
                cleanup = Some(operation.cleanup_cause().unwrap_or(word).to_owned());
            }
            word
        }
        Observed::Gone { .. } => {
            read_runner(&mut operation, opened, runner)?;
            "gone"
        }
        Observed::Unobservable { cause } => {
            cleanup = Some(cause.to_owned());
            "unobservable"
        }
    };
    operation.read_receipt()?;
    let mut observation = abort_fields(&abort);
    observation["retired"] = json!(retired.is_some());
    observation["runner"] = json!(runner_word);
    if let Some(cause) = cleanup {
        observation["cleanup"] = json!({"cause": cause});
    }
    let mut hold = false;
    let pending_stop = if retired.is_some() || moved {
        pending_transfer_stop(&operation)
    } else {
        None
    };
    if let Some(cause) = pending_stop {
        observation["predecessor"] = json!({"cause": cause});
        hold = true;
    } else if let Some(by) = retired {
        observation["retired_by"] = json!(by);
        operation.return_recovery_pane(overseer)?;
    } else if moved {
        operation.return_transfer_predecessor(transfer, "target-moved")?;
    } else if matches!(transfer.stop, TransferStop::Uncertain | TransferStop::Sent) {
        let cause = match operation.transfer_stop_end(&transfer) {
            Reading::Live(()) => Some("stop-job-live"),
            Reading::Unreadable { cause } => Some(cause),
            Reading::Gone => match crate::effects::predecessor_identity(overseer) {
                Some(identity)
                    if transfer_binding_current(run, &operation, overseer, &identity)? =>
                {
                    match operation.read_process(&identity)? {
                        ProcessRead::Live => {
                            if let Some(binding) = overseer.herdr()?
                                && let Err(error) = binding.require_retirement_target()
                            {
                                observation["predecessor"] = json!({"cause": error.key()});
                                return Ok(operation.hold(observation).with_wire(wire));
                            }
                            let now = operation.transfer_clock_ms();
                            let grace = u64::try_from(run.engine.close_grace.get()?.as_millis())
                                .unwrap_or(u64::MAX);
                            let began = *transfer.job_ended_ms.get_or_insert(now);
                            if now.saturating_sub(began) >= grace {
                                transfer.stop = TransferStop::Survived;
                                transfer.stop_in_progress = false;
                                operation.return_transfer_predecessor(
                                    transfer.clone(),
                                    "predecessor-survived",
                                )?;
                                None
                            } else {
                                operation.record_transfer(transfer.clone())?;
                                Some("predecessor-stop-grace")
                            }
                        }
                        ProcessRead::Gone => Some("predecessor-end-recheck"),
                        ProcessRead::Stale { .. } => Some("predecessor-identity-stale"),
                        ProcessRead::Unreadable { cause } => Some(cause),
                    }
                }
                _ => Some("predecessor-binding-unreadable"),
            },
        };
        if let Some(cause) = cause {
            observation["predecessor"] = json!({"cause": cause});
            hold = true;
        }
        observation["predecessor_stop"] = json!(transfer.stop);
    } else {
        observation["predecessor_stop"] = json!(transfer.stop);
    }
    let outcome = if hold {
        operation.hold(observation)
    } else {
        operation.settle(Word::Failed, observation)
    };
    Ok(if outcome.ended() {
        outcome
    } else {
        outcome.with_wire(wire)
    })
}

/// The runner identity recorded by the phase or the reserved startup input.
fn recorded_runner_of(intent: &Intent) -> Option<Identity> {
    intent.phase.as_ref().and_then(recorded_runner).or_else(|| {
        intent
            .obligations
            .as_ref()?
            .tmux_transfer()?
            .auto_mode_decline
            .clone()
    })
}

fn reserved_decline_foreground(operation: &Operation) -> Option<Identity> {
    operation.transfer()?.auto_mode_decline
}

/// The runner identity a phase recorded, once one was read: the last read
/// before publication, else the one the pane carries since it was adopted or
/// first judged.
fn recorded_runner(phase: &Phase) -> Option<Identity> {
    match phase {
        Phase::IdentityRead { pid, start, .. } => Some(Identity {
            pid: u32::try_from(*pid).ok()?,
            start: start.clone(),
        }),
        Phase::WindowOpened { opened }
        | Phase::Delivering { opened, .. }
        | Phase::Delivered { opened, .. } => opened.identity.clone(),
        Phase::Opening { .. } | Phase::CloudCreate { .. } | Phase::Preparing { .. } => None,
    }
}
