//! The controller transitions, four operations. `start-controller` opens a
//! controller's lane with no predecessor to retire (first launch, and the
//! launch after an explicit `off`); `adopt-controller` binds a controller a
//! person opened by hand, from an identity the effects read in its pane;
//! `request-transfer` asks for a succession under a cause (live, dead,
//! walled, provider-move, refused-recovery), compared against the record the
//! requester saw; `stop-controller` is the explicit off. The `claim-intent`
//! transition hands an open intent's owner lease to the detached job that
//! runs a transfer or a stop. The outcome arms publish the successor,
//! restore the pending a failed request overwrote, keep a waiting runner, or
//! record `off`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::successor::provider;
use super::{
    HERDR_BINDING, MEMBER, OVERSEER_COMPARE_KEYS, Overseer, PREDECESSOR_SESSION_KEYS, Pending,
    SUCCESSOR_BINDING_KEYS, SUCCESSOR_IDENTITY_KEYS, TransferCause,
};
use crate::accounts::wall::canon;
use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::intent::{
    EffectOp, Held, Intent, MixedReach, Obligation, ObligationRecord, Phase, Reconciled, Role,
    TmuxEndpoint, TmuxTransfer,
};
use crate::journal::{
    self, ClaimIntent, Effect, Env, IntentClaimed, ProgressRecorded, RecordOutcome, RecordProgress,
    new_intent, push_intent,
};
use crate::protocol::Outcome;
use crate::record::{self, Document, Locking, null_held};
use crate::settings::{ControllerSettings, LaunchHost, Succession};

/// The overseer record the requester saw: the succession compare-and-swap
/// set. A key left out compares as `null`, which is what
/// an absent key reads as. `session_id` left out or empty matches any
/// recorded one; `pending` left out requires none to stand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverseerExpected {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub herdr: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub runtime: Value,
    #[serde(default)]
    pub server: Value,
    #[serde(default)]
    pub server_start: Value,
    #[serde(default)]
    pub pane: Value,
    #[serde(default)]
    pub generation: Value,
    #[serde(default)]
    pub launch_line: Value,
    #[serde(default)]
    pub cwd: Value,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub pending: Value,
}

impl OverseerExpected {
    fn compared(&self, key: &str) -> &Value {
        match key {
            "server" => &self.server,
            "server_start" => &self.server_start,
            "pane" => &self.pane,
            HERDR_BINDING => &self.herdr,
            "generation" => &self.generation,
            "launch_line" => &self.launch_line,
            "cwd" => &self.cwd,
            _ => unreachable!("OVERSEER_COMPARE_KEYS names the fields above"),
        }
    }
}

/// Ask for an overseer succession: record the successor as pending and the
/// intent to open it, when the record still is what the requester saw. The
/// successor is the judged input: the account judge picked it, or the watch
/// read it off the record as the held line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestTransfer {
    pub expected: OverseerExpected,
    pub successor: Pending,
    /// The successor's opening instruction, the handoff. Not a record
    /// field: the effect carries it to the launch.
    #[serde(default)]
    pub brief_file: Option<PathBuf>,
    /// The tmux session the successor opens in: this one, over
    /// `AGENT_RUNTIME_TMUX_SESSION`, over the opener's own session
    /// (`Settings.opener_session`), over the session the predecessor's pane
    /// stands in. A server that stands must hold it; where no server
    /// listens on the fleet's socket, the start makes one holding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Why the succession is asked for; `live` when left out.
    #[serde(default)]
    pub cause: TransferCause,
    /// A `walled` succession's spent account: the successor must not
    /// resolve to it.
    #[serde(default)]
    pub exclude_account: Option<String>,
    /// A `refused-recovery` succession's standing handoff names the session
    /// that wrote it; it must be the recorded controller's.
    #[serde(default)]
    pub handoff_session_id: Option<String>,
    /// A model recovery's binding: the record the recovery was acquired
    /// against (`recovery_bound`). The transition refuses
    /// `recovery-unbound` and writes nothing unless the record still
    /// carries that launch, a `model_check` that read
    /// `switched` for the recorded session, and the same launch identity.
    #[serde(default)]
    pub recovery: Option<Recovery>,
    /// A `dead` succession's cause where the watch read one: `memory-cap`,
    /// the OOM kill count of a cap on the controller's control-group path
    /// risen since its last live pass. Absent where nothing was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub death: Option<DeathCause>,
}

/// What a dead controller died of, where the watch read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeathCause {
    MemoryCap,
}

impl DeathCause {
    pub fn word(self) -> &'static str {
        match self {
            DeathCause::MemoryCap => "memory-cap",
        }
    }
}

/// A model recovery binds to these launch fields. A field left out
/// compares as `null`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Recovery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared: Option<PreparedRecovery>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub herdr: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub runtime: Value,
    #[serde(default)]
    pub server: Value,
    #[serde(default)]
    pub server_start: Value,
    #[serde(default)]
    pub pane: Value,
    #[serde(default)]
    pub generation: Value,
    #[serde(default)]
    pub launch_line: Value,
    #[serde(default)]
    pub cwd: Value,
    #[serde(default)]
    pub session_id: Value,
}

/// A switch the controller hook observed and the private body for its
/// handoff. The transfer reserves the launch and records this check together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedRecovery {
    #[serde(default)]
    pub expected_check: Value,
    pub check: super::model::Check,
    pub handoff_body: PathBuf,
}

/// The launch fields a model recovery must match.
pub const MODEL_LAUNCH_KEYS: &[&str] = &[
    HERDR_BINDING,
    "server",
    "server_start",
    "pane",
    "generation",
    "launch_line",
    "cwd",
    "session_id",
];

impl Recovery {
    pub fn launch_identity(&self) -> Value {
        super::model::controller_launch(|key| self.field(key))
    }

    fn field(&self, key: &str) -> &Value {
        match key {
            "server" => &self.server,
            "server_start" => &self.server_start,
            "pane" => &self.pane,
            HERDR_BINDING => &self.herdr,
            "runtime" => &self.runtime,
            "generation" => &self.generation,
            "launch_line" => &self.launch_line,
            "cwd" => &self.cwd,
            "session_id" => &self.session_id,
            _ => unreachable!("MODEL_LAUNCH_KEYS names the fields above"),
        }
    }
}

/// Whether the record as it stands still binds a recovery: the
/// record's launch is the request's, its `model_check` read `switched` for
/// the recorded session, and that check's `launch_identity` is the record's
/// launch. The cause names the first clause that fails.
fn recovery_bound(record: &Document, recovery: &Recovery) -> std::result::Result<(), &'static str> {
    let record_value = Value::Object(record.clone());
    let identity = super::model::launch_of(&super::model::Place::Controller, &record_value);
    if identity != recovery.launch_identity() {
        return Err("launch-changed");
    }
    if let Some(prepared) = &recovery.prepared {
        let check = &prepared.check;
        return if record.get("model_check").unwrap_or(&Value::Null) != &prepared.expected_check {
            Err("model-check-changed")
        } else if check.outcome != "switched" {
            Err("model-check-not-switched")
        } else if recovery.session_id.as_str() != Some(check.session.as_str()) {
            Err("model-check-session")
        } else if record.get("model").and_then(Value::as_str) != Some(check.launched.as_str()) {
            Err("model-check-identity")
        } else {
            Ok(())
        };
    }
    let Some(check) = record.get("model_check").filter(|v| v.is_object()) else {
        return Err("model-check-missing");
    };
    if check.get("outcome").and_then(Value::as_str) != Some("switched") {
        return Err("model-check-not-switched");
    }
    if check.get("session_id").unwrap_or(&Value::Null) != &recovery.session_id {
        return Err("model-check-session");
    }
    if check.get("launch_identity") != Some(&identity) {
        return Err("model-check-identity");
    }
    Ok(())
}

/// A succession recorded as pending.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferRequested {
    pub generation: u64,
    pub pending: Pending,
    pub effect: Effect,
}

/// Open a controller's lane where none runs: the first launch, or the launch
/// after an explicit `off`. `controller` is the launch identity and line the
/// launcher built; the effect refuses `overseer-live` over a controller it
/// reads live, so no record compare is asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartController {
    pub controller: Pending,
    #[serde(default)]
    pub brief_file: Option<PathBuf>,
    /// The tmux session the controller opens in: this one, over
    /// `AGENT_RUNTIME_TMUX_SESSION`, over the opener's own session
    /// (`Settings.opener_session`), over the session a recorded
    /// predecessor's pane stands in. A server that stands must hold it;
    /// where no server listens on the fleet's socket, the start makes one
    /// holding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The fleet watch's launch words: `orch-runtime watch run --file
    /// <fleet state>` with its flags, as the request names them. The effect
    /// launches them detached through its own job launcher once the
    /// controller's lane is confirmed, before the publication, and records
    /// the job on the controller record as `overseer.watch`; a launch that
    /// refuses or never claims leaves the start `unconfirmed` naming it. Left
    /// out, the caller holds the watch's start and the effect launches none.
    #[serde(default)]
    pub watch: Option<Vec<String>>,
    /// The in-process caller's step before the controller's window opens:
    /// run once, by a newly persisted start's effect, after its predecessor
    /// is judged absent and before anything is built or opened. A
    /// reconciled start and one that ends before that judgment never run
    /// it. A request file never carries it.
    #[serde(skip)]
    pub pre_launch: PreLaunch,
}

/// A start's pre-launch step ([`StartController::pre_launch`]), or none.
/// It is no part of the request's identity: equality ignores it, as serde
/// does.
#[derive(Clone, Default)]
pub struct PreLaunch(Option<std::sync::Arc<dyn Fn() + Send + Sync>>);

impl PreLaunch {
    pub fn new(step: impl Fn() + Send + Sync + 'static) -> PreLaunch {
        PreLaunch(Some(std::sync::Arc::new(step)))
    }

    /// The step run, where there is one.
    pub(crate) fn run(&self) {
        if let Some(step) = &self.0 {
            step();
        }
    }
}

impl std::fmt::Debug for PreLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            Some(_) => "PreLaunch(step)",
            None => "PreLaunch(none)",
        })
    }
}

impl PartialEq for PreLaunch {
    fn eq(&self, _: &PreLaunch) -> bool {
        true
    }
}

/// A start recorded, its controller pending until the launch confirms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControllerStarted {
    pub generation: u64,
    pub effect: Effect,
}

/// Retire the recorded controller exactly and record `off`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StopController {}

/// A stop asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StopRequested {
    pub generation: u64,
    pub effect: Effect,
}

/// A typed member's value as the record holds it.
fn value(path: &Path, member: impl Serialize) -> Result<Value> {
    serde_json::to_value(member).map_err(|source| Error::Json {
        path: path.to_path_buf(),
        source,
    })
}

/// What a transfer admits before any transition runs: under
/// `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off` it refuses `succession-off` and
/// persists nothing; it names its brief and its handoff ([`brief_named`]);
/// a live one also needs its predecessor's current snapshot
/// ([`handoff_current`]).
pub fn admit_transfer(r: &RequestTransfer, settings: &ControllerSettings) -> Result<()> {
    if settings.succession.get()? == Succession::Off {
        return Err(Error::SuccessionOff);
    }
    brief_named(&r.successor, r.brief_file.as_deref())?;
    let prepares_handoff = r
        .recovery
        .as_ref()
        .is_some_and(|recovery| recovery.prepared.is_some());
    if r.cause == TransferCause::Live && !prepares_handoff {
        handoff_current(r)?;
    }
    Ok(())
}

/// What a start admits before any transition runs: its brief and its
/// handoff named ([`brief_named`]).
pub fn admit_start(r: &StartController) -> Result<()> {
    brief_named(&r.controller, r.brief_file.as_deref())
}

/// A controller opens on the brief its opener names and the handoff its
/// pending names; the hand-over holds no default of either, so a start or
/// transfer naming none is refused `brief-missing` naming the field, before
/// any intent.
fn brief_named(pending: &Pending, brief_file: Option<&Path>) -> Result<()> {
    let missing = |field: &str| Error::refused("brief-missing", &[("field", field)]);
    if brief_file.is_none() {
        return Err(missing("brief_file"));
    }
    if pending.handoff.is_none() {
        return Err(missing("handoff"));
    }
    Ok(())
}

/// The successor's pane and server a transfer confirmation names, or
/// `launch-missing` for the member it lacks: the published record is the
/// successor's own, and its watch start keeps only a record naming its pane
/// on its server.
enum SuccessorBinding<'a> {
    Tmux { pane: &'a str, server: u64 },
    Herdr(crate::host::HerdrController),
}

fn successor_binding<'a>(intent: &Intent, r: &'a RecordOutcome) -> Result<SuccessorBinding<'a>> {
    let missing = |field| Error::LaunchMissing {
        intent: intent.id.clone(),
        field,
    };
    let launch = r.launch.as_ref().ok_or_else(|| missing("launch"))?;
    if intent.mixed_reach().is_some()
        && (r.session_id.as_deref().is_none_or(str::is_empty)
            || intent.transfer_core().is_some()
                != intent.phase.as_ref().is_some_and(Phase::is_herdr))
    {
        return Err(missing("proved-successor"));
    }
    if let Some(phase) = intent.phase.as_ref().filter(|phase| phase.is_herdr()) {
        let Phase::IdentityRead { opened, pid, start } = phase else {
            return Err(missing("identity-read"));
        };
        let herdr = opened.host.herdr().ok_or_else(|| missing("herdr"))?;
        if launch.pid != Some(*pid)
            || launch.start.as_deref() != Some(start)
            || r.session_id != opened.session_id
            || intent
                .transfer_core()
                .is_some_and(|core| core != &herdr.terminal.core)
        {
            return Err(missing("proved-successor"));
        }
        let pid = u32::try_from(*pid)
            .ok()
            .filter(|pid| *pid != 0)
            .ok_or_else(|| missing("pid"))?;
        return Ok(SuccessorBinding::Herdr(crate::host::HerdrController {
            terminal: herdr.terminal.clone(),
            original: herdr.original.clone(),
            foreground: crate::process::Identity {
                pid,
                start: start.clone(),
            },
        }));
    }
    let pane = launch.pane.as_deref().ok_or_else(|| missing("pane"))?;
    let server = launch.server.ok_or_else(|| missing("server"))?;
    if let Some(MixedReach::HerdrToTmux {
        destination,
        session,
        ..
    }) = intent.mixed_reach()
    {
        let Some(Phase::IdentityRead { opened, pid, start }) = &intent.phase else {
            return Err(missing("identity-read"));
        };
        let opened_tmux = opened.tmux().ok_or_else(|| missing("tmux"))?;
        if opened_tmux.pane != pane
            || opened_tmux.server != server
            || server != destination.pid
            || opened_tmux.server_start != destination.start
            || r.server_start != Some(destination.start)
            || std::path::Path::new(&opened_tmux.socket) != destination.socket
            || r.server_socket.as_ref() != Some(&opened_tmux.socket)
            || r.members.get("tmux_session").and_then(Value::as_str) != Some(session)
            || launch.pid != Some(*pid)
            || launch.start.as_deref() != Some(start)
            || r.session_id != opened.session_id
        {
            return Err(missing("proved-successor"));
        }
    }
    Ok(SuccessorBinding::Tmux { pane, server })
}

/// The overseer view and its document, or `overseer-missing`.
pub fn overseer(path: &Path, doc: &Document) -> Result<Overseer> {
    record::field::<Overseer>(path, doc, MEMBER)?.ok_or_else(|| Error::OverseerMissing {
        path: path.to_path_buf(),
    })
}

/// An open intent of another controller operation, or of this one on an
/// earlier generation, refuses: one controller operation at a time, on the
/// one overseer. The same operation on the same target is the caller's to
/// reconcile, read before this.
fn no_other_controller_intent(intents: &[Intent], op: EffectOp, target: &str) -> Result<()> {
    match intents
        .iter()
        .find(|i| i.open() && i.op.on_controller() && (i.op != op || i.target != target))
    {
        Some(intent) => Err(Error::IntentOpen {
            intent: intent.id.clone(),
            op: intent.op.word(),
            target: intent.target.clone(),
        }),
        None => Ok(()),
    }
}

/// A controller stopped on purpose refuses every succession:
/// only `start-controller` opens one again.
fn refuse_off(path: &Path, current: &Overseer) -> Result<()> {
    if current.extra.get("off").is_some_and(|off| !off.is_null()) {
        return Err(Error::ControllerOff {
            path: path.to_path_buf(),
            generation: current.generation.unwrap_or(0),
        });
    }
    Ok(())
}

/// A live succession hands over on a snapshot its predecessor wrote for
/// this generation: the handoff the successor's brief names carries
/// exactly one `Start here:` line and its `generation=` is that of the
/// record the requester saw, which the transition's compare-and-swap holds
/// the record to; else `handoff-stale` naming what was found (`several`,
/// `none` or the generation), and nothing is written. The watch's dead and
/// walled recoveries can replace a controller that never answered its brief
/// and could not write a snapshot, so only `live` asks. A
/// relative handoff is read under the successor's directory, else the
/// record's.
fn handoff_current(r: &RequestTransfer) -> Result<()> {
    let expected = match &r.expected.generation {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => "unknown".to_owned(),
    };
    let named = r.successor.handoff.clone().unwrap_or_default();
    let dir = r
        .successor
        .cwd
        .clone()
        .or_else(|| r.expected.cwd.as_str().map(str::to_owned));
    let file = match dir {
        Some(dir) if Path::new(&named).is_relative() => Path::new(&dir).join(&named),
        _ => PathBuf::from(&named),
    };
    let headers: Vec<String> = std::fs::read_to_string(&file)
        .map(|text| {
            text.lines()
                .filter(|l| l.starts_with("Start here:"))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let found = match headers.as_slice() {
        [] => "none".to_owned(),
        [header] => header
            .split_whitespace()
            .find_map(|w| w.strip_prefix("generation="))
            .filter(|g| !g.is_empty() && g.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or("none")
            .to_owned(),
        _ => "several".to_owned(),
    };
    if found == expected {
        return Ok(());
    }
    Err(Error::refused(
        "handoff-stale",
        &[
            ("path", &file.display().to_string()),
            ("expected", &expected),
            ("found", &found),
        ],
    ))
}

/// What a cause requires of the request beyond the compare-and-swap.
fn check_cause(r: &RequestTransfer, current: &Overseer) -> Result<()> {
    match r.cause {
        TransferCause::Live | TransferCause::Dead => Ok(()),
        TransferCause::Walled => {
            let spent = r
                .exclude_account
                .as_deref()
                .ok_or(Error::TransferFieldMissing {
                    cause: "walled",
                    field: "exclude_account",
                })?;
            let account = r
                .successor
                .account
                .as_deref()
                .or(r.successor.home.as_deref())
                .unwrap_or_default();
            if canon(account) == canon(spent) {
                return Err(Error::SuccessorAccountSpent {
                    account: account.to_owned(),
                });
            }
            Ok(())
        }
        TransferCause::ProviderMove => {
            let recorded = |key| {
                current
                    .extra
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            };
            let unknown = |side| Error::refused("transfer-provider-unknown", &[("side", side)]);
            let stopped = provider(Harness::named(recorded("harness"))?, recorded("model"))
                .ok_or_else(|| unknown("predecessor"))?;
            let successor = provider(
                Harness::named(r.successor.harness.as_deref().unwrap_or_default())?,
                r.successor.model.as_deref().unwrap_or_default(),
            )
            .ok_or_else(|| unknown("successor"))?;
            if successor == stopped {
                return Err(Error::refused(
                    "successor-provider-stopped",
                    &[("provider", stopped)],
                ));
            }
            Ok(())
        }
        TransferCause::RefusedRecovery => {
            let expected = r
                .handoff_session_id
                .as_deref()
                .ok_or(Error::TransferFieldMissing {
                    cause: "refused-recovery",
                    field: "handoff_session_id",
                })?;
            if current.session_id.as_deref() != Some(expected) {
                return Err(Error::HandoffSessionMismatch {
                    expected: expected.to_owned(),
                    recorded: current.session_id.clone(),
                });
            }
            Ok(())
        }
    }
}

/// A controller runs one of the four harnesses: a pending naming any other
/// is refused by its name before any intent, so no record names a harness
/// nothing launches.
fn pending_harness(pending: &Pending) -> Result<()> {
    if let Some(word) = &pending.harness {
        crate::harness::Harness::named(word)?;
    }
    Ok(())
}

/// Reach selected before a fresh transfer is dispatched to its job.
#[derive(Default)]
pub struct TransferReach {
    socket: Option<PathBuf>,
    core: Option<crate::host::HerdrCore>,
    source: Option<crate::host::HerdrRetirement>,
    tmux_session: Option<String>,
}

impl TransferReach {
    pub fn resolve(
        host: LaunchHost,
        socket: Option<PathBuf>,
        current: &Overseer,
        settings: &crate::settings::EngineSettings,
    ) -> Result<Self> {
        let predecessor = current.herdr()?;
        let core = match host {
            LaunchHost::Tmux if socket.is_none() => {
                return Err(Error::refused("tmux-server-unnamed", &[]));
            }
            LaunchHost::Tmux => None,
            LaunchHost::Herdr => Some(match &predecessor {
                Some(binding) => binding.terminal.core.checked_guarded()?,
                None => crate::host::HerdrCore::local_guarded()?,
            }),
        };
        let source = predecessor
            .as_ref()
            .map(|binding| crate::effects::herdr_transfer_retirement(binding, settings))
            .transpose()?;
        Ok(Self {
            socket,
            core,
            source,
            tmux_session: settings.tmux_session.clone(),
        })
    }
}

pub fn request_transfer(
    path: &Path,
    doc: &mut Document,
    r: &RequestTransfer,
    env: &Env,
) -> Result<TransferRequested> {
    request_transfer_prepared(path, doc, r, env, |_| {
        Ok((std::borrow::Cow::Borrowed(r), None))
    })
}

/// Prepare a fresh launch only after resolving open transfers, on the same
/// snapshot as the intent and pending successor the write binds.
pub fn request_transfer_prepared<'a, E: From<Error>>(
    path: &Path,
    doc: &mut Document,
    r: &'a RequestTransfer,
    env: &Env,
    prepare: impl FnOnce(
        &Overseer,
    ) -> std::result::Result<
        (std::borrow::Cow<'a, RequestTransfer>, Option<PathBuf>),
        E,
    >,
) -> std::result::Result<TransferRequested, E> {
    request_transfer_routed(path, doc, r, env, |current| {
        current.herdr()?.map_or(Ok(()), |_| {
            Err(Error::refused("hc-destination-unadmitted", &[]))
        })?;
        let (ready, socket) = prepare(current)?;
        Ok((
            ready,
            TransferReach {
                socket,
                ..TransferReach::default()
            },
        ))
    })
}

/// Resolve any open intent before admitting a fresh launch on its selected host.
pub fn request_transfer_routed<'a, E: From<Error>>(
    path: &Path,
    doc: &mut Document,
    r: &'a RequestTransfer,
    env: &Env,
    prepare: impl FnOnce(
        &Overseer,
    ) -> std::result::Result<
        (std::borrow::Cow<'a, RequestTransfer>, TransferReach),
        E,
    >,
) -> std::result::Result<TransferRequested, E> {
    let current = overseer(path, doc)?;
    let fleet_session = doc
        .get("tmux")
        .and_then(|tmux| tmux.get("session"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let generation = current.generation.unwrap_or(0);
    let target = overseer_target(generation);
    let intents = journal::intents_matching(path, doc, |_| true)?;
    if let Some(intent) = journal::open_intent(&intents, EffectOp::RequestTransfer, &target)? {
        return Ok(TransferRequested {
            generation,
            pending: current.pending.unwrap_or_else(|| r.successor.clone()),
            effect: Effect::Reconciled { intent },
        });
    }
    // An open operation on an earlier generation still owns its effects.
    no_other_controller_intent(&intents, EffectOp::RequestTransfer, &target)?;
    // Released before admission judges a destination against them, so a
    // server that ended frees its socket for its replacement.
    let recorded = crate::effects::lane_tmux_servers(path, doc)?;
    let open: Vec<Intent> = intents.into_iter().filter(Intent::open).collect();
    let lane_tmux_servers = retained_lane_servers(recorded.clone(), &open, None);
    if lane_tmux_servers != recorded {
        record::set(
            doc,
            crate::effects::LANE_TMUX_SERVERS,
            value(path, &lane_tmux_servers)?,
        );
    }
    let (ready, reach) = prepare(&current)?;
    let predecessor = current.herdr()?;
    let r = ready.as_ref();
    pending_harness(&r.successor)?;
    refuse_off(path, &current)?;
    check_cause(r, &current)?;
    if predecessor.is_some() {
        match reach.source {
            None => return Err(Error::refused("hc-source-unadmitted", &[]).into()),
            Some(crate::host::HerdrRetirement::Standing) => {}
            Some(_) if r.cause == TransferCause::Live => {
                return Err(Error::refused("predecessor-not-live", &[]).into());
            }
            Some(_) => {}
        }
    }
    // A model recovery's binding, judged in the same transition that
    // installs the pending, so a recovery whose authorization no longer
    // holds writes nothing.
    let record = record::object_mut(path, doc, MEMBER)?;
    if let Some(recovery) = &r.recovery
        && let Err(cause) = recovery_bound(record, recovery)
    {
        return Err(Error::RecoveryUnbound {
            path: path.to_path_buf(),
            cause,
        }
        .into());
    }
    // The succession compare-and-swap: the six identity
    // keys equal, `session_id` equal or not expected, `pending` equal. A
    // dead controller's recovery takes the held line as the successor, so
    // the standing `pending` is its input, not something it compares.
    let mut changed: Vec<String> = OVERSEER_COMPARE_KEYS
        .iter()
        .filter(|key| record.get(**key).unwrap_or(&Value::Null) != r.expected.compared(key))
        .map(|key| (*key).to_owned())
        .collect();
    if let Some(expected) = r.expected.session_id.as_deref().filter(|s| !s.is_empty())
        && current.session_id.as_deref() != Some(expected)
    {
        changed.push("session_id".to_owned());
    }
    if predecessor.is_some() {
        if record.get("runtime").unwrap_or(&Value::Null) != &r.expected.runtime {
            changed.push("runtime".to_owned());
        }
        if r.expected.session_id != current.session_id
            && !changed.iter().any(|key| key == "session_id")
        {
            changed.push("session_id".to_owned());
        }
    }
    let standing = record.get("pending").cloned().unwrap_or(Value::Null);
    if r.cause != TransferCause::Dead && standing != r.expected.pending {
        changed.push("pending".to_owned());
    }
    if !changed.is_empty() {
        return Err(Error::OverseerChanged {
            path: path.to_path_buf(),
            fields: changed,
        }
        .into());
    }
    let mut intent = new_intent(EffectOp::RequestTransfer, &target, env)?;
    let progress = TmuxTransfer {
        socket: reach
            .socket
            .or_else(|| crate::effects::overseer_socket(&current)),
        predecessor: crate::effects::predecessor_identity(&current),
        ..TmuxTransfer::default()
    };
    let mixed = match (predecessor, reach.core) {
        (None, Some(destination)) => {
            let (predecessor, pane, worker) = crate::effects::dedicated_tmux_predecessor(
                &current,
                r.cause == TransferCause::Dead,
            )?;
            Some(MixedReach::TmuxToHerdr {
                predecessor,
                pane,
                worker,
                destination,
            })
        }
        (Some(predecessor), None) => {
            let socket = progress
                .socket
                .as_deref()
                .ok_or_else(|| Error::refused("tmux-server-unnamed", &[]))?;
            let server = crate::host::server(socket)?;
            let session = r
                .session
                .as_deref()
                .or(reach.tmux_session.as_deref())
                .or(fleet_session.as_deref())
                .filter(|session| !session.is_empty())
                .ok_or_else(|| Error::refused("tmux-session-unnamed", &[]))?;
            if !crate::host::session_present(&server, session)? {
                return Err(Error::refused("tmux-session-missing", &[("session", session)]).into());
            }
            Some(MixedReach::HerdrToTmux {
                predecessor,
                destination: TmuxEndpoint::from(&server),
                session: session.to_owned(),
            })
        }
        (None, None) => None,
        (Some(predecessor), Some(destination))
            if predecessor.terminal.core.id() == destination.id() =>
        {
            Some(MixedReach::HerdrToHerdr {
                predecessor,
                destination,
            })
        }
        (Some(_), Some(_)) => return Err(Error::refused("hc-core-mismatch", &[]).into()),
    };
    let obligation = match mixed {
        Some(reach) => {
            crate::effects::validate_lane_tmux_servers(
                path,
                &lane_tmux_servers,
                reach.tmux_endpoint(),
            )?;
            Obligation::MixedTransfer {
                progress,
                reach: Box::new(reach),
                lane_tmux_servers,
            }
        }
        None => Obligation::TmuxTransfer { progress },
    };
    let prepared = r
        .recovery
        .as_ref()
        .and_then(|recovery| recovery.prepared.as_ref());
    let expected_check = prepared.map(|prepared| (prepared, Value::Object(record.clone())));
    record::set(record, "pending", value(path, &r.successor)?);
    if let Some((prepared, expected)) = expected_check {
        let place = super::model::Place::Controller;
        let result = super::model::record_model_check(
            path,
            doc,
            &env.iso(),
            &place,
            &prepared.check,
            &expected,
        )?;
        if result["result"] != "acquired" {
            return Err(Error::RecoveryUnbound {
                path: path.to_path_buf(),
                cause: "model-check-unacquired",
            }
            .into());
        }
        super::model::start_model_recovery(path, doc, &place, &prepared.check.session)?;
    }
    intent.obligations = Some(ObligationRecord {
        standing: vec![Held {
            obligation,
            role: Some(Role::Runner),
            harness: None,
        }],
        ..ObligationRecord::default()
    });
    intent.original_pending = Some(standing).filter(|v| !v.is_null());
    intent.cause = Some(r.cause);
    if r.cause == TransferCause::ProviderMove {
        // Older worktrees read the same intent and can retire the predecessor.
        intent.cause = Some(TransferCause::Walled);
        record::set(&mut intent.extra, "transfer_reason", r.cause.word());
    }
    push_intent(path, doc, &intent)?;
    Ok(TransferRequested {
        generation,
        pending: r.successor.clone(),
        effect: Effect::Persisted { intent },
    })
}

pub fn start_controller(
    path: &Path,
    doc: &mut Document,
    r: &StartController,
    env: &Env,
) -> Result<ControllerStarted> {
    pending_harness(&r.controller)?;
    let current: Option<Overseer> = record::field(path, doc, MEMBER)?;
    if let Some(current) = &current {
        current.herdr()?;
    }
    let generation = current.as_ref().and_then(|o| o.generation).unwrap_or(0);
    let target = overseer_target(generation);
    let intents = journal::intents_matching(path, doc, |_| true)?;
    if let Some(intent) = journal::open_intent(&intents, EffectOp::StartController, &target)? {
        return Ok(ControllerStarted {
            generation,
            effect: Effect::Reconciled { intent },
        });
    }
    no_other_controller_intent(&intents, EffectOp::StartController, &target)?;
    // A fleet that never recorded a controller gets the object the first
    // launch publishes into; the confirmation writes generation 1.
    if matches!(doc.get(MEMBER), None | Some(Value::Null)) {
        record::set(doc, MEMBER, json!({}));
    }
    let record = record::object_mut(path, doc, MEMBER)?;
    let standing = record.get("pending").cloned().unwrap_or(Value::Null);
    record::set(record, "pending", value(path, &r.controller)?);
    let mut intent = new_intent(EffectOp::StartController, &target, env)?;
    intent.original_pending = Some(standing).filter(|v| !v.is_null());
    intent.watch = r.watch.clone();
    push_intent(path, doc, &intent)?;
    Ok(ControllerStarted {
        generation,
        effect: Effect::Persisted { intent },
    })
}

pub fn stop_controller(
    path: &Path,
    doc: &mut Document,
    _r: &StopController,
    env: &Env,
) -> Result<StopRequested> {
    let current = overseer(path, doc)?;
    current.herdr()?;
    let generation = current.generation.unwrap_or(0);
    let target = overseer_target(generation);
    let intents = journal::intents_matching(path, doc, |_| true)?;
    if let Some(intent) = journal::open_intent(&intents, EffectOp::StopController, &target)? {
        return Ok(StopRequested {
            generation,
            effect: Effect::Reconciled { intent },
        });
    }
    no_other_controller_intent(&intents, EffectOp::StopController, &target)?;
    let intent = new_intent(EffectOp::StopController, &target, env)?;
    push_intent(path, doc, &intent)?;
    Ok(StopRequested {
        generation,
        effect: Effect::Persisted { intent },
    })
}

/// The target of a controller intent at `generation`.
pub fn overseer_target(generation: u64) -> String {
    format!("overseer:{generation}")
}

/// The generation a controller intent's target names.
pub fn target_generation(target: &str) -> Option<u64> {
    target.strip_prefix("overseer:")?.parse().ok()
}

/// Whether an observation says the succession's predecessor was retired.
fn retired(observation: Option<&Value>) -> bool {
    observation
        .and_then(|o| o.get("retired"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The controller arms of `record-outcome`, on an overseer whose generation
/// is still the one the intent names: a transfer or a start publishes,
/// restores or keeps its runner; a stop records `off`.
fn record_controller_outcome(
    path: &Path,
    doc: &mut Document,
    intent: &Intent,
    r: &RecordOutcome,
    at: &str,
    recorded: &mut Option<u64>,
) -> Result<()> {
    match intent.op {
        EffectOp::RequestTransfer | EffectOp::StartController => {
            record_transfer_outcome(path, doc, intent, r, at, recorded)
        }
        EffectOp::StopController => {
            let generation = overseer(path, doc)?.generation.unwrap_or(0);
            match r.outcome {
                Outcome::Confirmed => {
                    let record = record::object_mut(path, doc, MEMBER)?;
                    record::set(record, "off", json!({"at": at, "generation": generation}));
                    *recorded = Some(generation);
                }
                Outcome::Failed | Outcome::Unconfirmed | Outcome::NotStarted => {}
            }
            Ok(())
        }
        EffectOp::LaunchSession | EffectOp::CloseResources => {
            unreachable!("record_outcome routes the lane operations to the lane arms")
        }
    }
}

/// The notes of a failed attempt that leave its successor's account
/// unproved: the successor did not come up, sign in, read back as the
/// account its launch named, or take and answer its brief. A failure on the
/// predecessor's side says nothing of the account and marks none.
pub const UNPROVED_NOTES: &[&str] = &[
    "successor-not-ready",
    "successor-unobservable",
    "successor-exited",
    "successor-wrong-account",
    "successor-not-signed-in",
    "successor-not-up",
    "brief-unconfirmed",
    crate::effects::prepare::GATE_REFUSED,
];

/// Stamp the attempted pending's account in the record's `unproved` at
/// `at`, with the attempt's note and cause, where the note is one of
/// [`UNPROVED_NOTES`] and the pending names an account: one entry per
/// account, a later failure replacing it. The controller walk leaves an
/// account out while its stamp is within the hold
/// (`successor::UNPROVED_HOLD_SECS`), and the next confirmed hand-over
/// drops the member.
fn mark_unproved(record: &mut Document, observation: Option<&Value>, at: &str) {
    let field = |key: &str| observation.and_then(|o| o.get(key));
    let Some(note) = field("note")
        .and_then(Value::as_str)
        .filter(|note| UNPROVED_NOTES.contains(note))
    else {
        return;
    };
    // Waiting on model output or on Copilot's managed policy to load
    // proves no defect in the account.
    if note == "brief-unconfirmed"
        && matches!(
            field("cause").and_then(Value::as_str),
            Some("answer-unrecorded" | "submit-refused")
        )
    {
        return;
    }
    // A sign-in refused before any window opened read the account's files
    // and proved nothing of a session on it; the walk already leaves out an
    // account the same reader finds signed out. Only the launched runner's
    // login wall holds it.
    if note == "successor-not-signed-in"
        && field("cause").and_then(Value::as_str) != Some("auth-wall")
    {
        return;
    }
    let Some(account) = record
        .get("pending")
        .and_then(|pending| pending.get("account"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let entry = json!({
        "account": account,
        "note": note,
        "cause": field("cause").cloned().unwrap_or(Value::Null),
        "at": at,
    });
    match record.get_mut("unproved") {
        Some(Value::Array(marked)) => {
            let same = |e: &Value| {
                e.get("account")
                    .and_then(Value::as_str)
                    .is_some_and(|marked| canon(marked) == canon(&account))
            };
            marked.retain(|e| !same(e));
            marked.push(entry);
        }
        _ => record::set(record, "unproved", json!([entry])),
    }
}

/// The succession arms of `record-outcome`. `confirmed` publishes the
/// pending successor; `failed` before retirement restores the pending the
/// request overwrote; `unconfirmed` after retirement keeps the waiting
/// runner under `pending.runner` for a reconcile.
fn record_transfer_outcome(
    path: &Path,
    doc: &mut Document,
    intent: &Intent,
    r: &RecordOutcome,
    at: &str,
    recorded: &mut Option<u64>,
) -> Result<()> {
    match r.outcome {
        Outcome::Confirmed => {
            let binding = successor_binding(intent, r)?;
            let generation = overseer(path, doc)?.generation.unwrap_or(0);
            record_lane_departure(path, doc, intent)?;
            let record = record::object_mut(path, doc, MEMBER)?;
            let Some(Value::Object(pending)) = record.get("pending").cloned() else {
                return Err(Error::PendingMissing {
                    path: path.to_path_buf(),
                });
            };
            // A successor inherits its identity from `pending`,
            // `class` only where the pending carries one, the next
            // generation, the successor's own pane on its server, the
            // server start where the confirmation knows it, the binding its
            // watch start reads afresh nulled unless the confirmation
            // carries it, and the fields of the session that ended dropped.
            // Every other key keeps its value and place.
            for key in SUCCESSOR_IDENTITY_KEYS {
                record::set(
                    record,
                    key,
                    pending.get(*key).cloned().unwrap_or(Value::Null),
                );
            }
            // The home the successor's launch prepared, which the request
            // never decides.
            if let Some(home) = &r.home {
                record::set(record, "home", home.as_str());
            }
            // A Claude home's mode is the one the launch that prepared that
            // home opened under.
            let claude = pending.get("harness").and_then(Value::as_str)
                == Some(crate::harness::Harness::Claude.name());
            super::record_home_mode(
                record,
                intent
                    .phase
                    .as_ref()
                    .and_then(Phase::opened)
                    .filter(|opened| claude && r.home.is_some() && opened.home == r.home)
                    .map(|opened| opened.home_implicit),
            );
            // The handoff the successor's brief names, which the watch's
            // recoveries name again.
            if let Some(handoff) = pending.get("handoff").and_then(Value::as_str) {
                record::set(record, "handoff", handoff.to_owned());
            }
            // The seat whose hand-over the controller takes, which a start
            // names and every later succession keeps: a pending naming none
            // leaves the record's.
            if let Some(seat) = pending.get("seat").filter(|v| !v.is_null()) {
                record::set(record, "seat", seat.clone());
            }
            // The watch a start launched or found claimed; a succession
            // carries none and the field stands as it was.
            if let Some(watch) = &r.watch {
                record::set(record, "watch", value(path, watch)?);
            }
            // The class and the posture the successor launched under, its
            // permission and its own words, and the `scope` of an account
            // admitted with its model's window unread or nothing measuring
            // it, where the pending names them: the next succession carries
            // that posture, and a session inherits none of another's. The
            // launch is the posture's own source, so a predecessor's
            // unread permission goes with it.
            for key in ["class", "permission", "extra_args", "scope"] {
                match pending.get(key).filter(|v| !v.is_null()) {
                    Some(value) => record::set(record, key, value.clone()),
                    None => {
                        record::delete(record, key);
                    }
                }
            }
            record::delete(record, super::views::PERMISSION_UNREAD);
            record::set(record, "generation", generation + 1);
            let mixed = intent.mixed_reach().is_some();
            match binding {
                SuccessorBinding::Tmux { pane, server } => {
                    record::delete(record, HERDR_BINDING);
                    if record.get("runtime").and_then(Value::as_str) == Some("herdr") {
                        record::set(record, "runtime", "tmux");
                    }
                    record::set(record, "pane", pane);
                    record::set(record, "server", server.to_string());
                    match r.server_start {
                        Some(start) => record::set(record, "server_start", start),
                        None => null_held(record, "server_start"),
                    }
                    if mixed {
                        match r.members.get("tmux_session").and_then(Value::as_str) {
                            Some(session) => record::set(record, "tmux_session", session),
                            None => {
                                record::delete(record, "tmux_session");
                            }
                        }
                    }
                    if let Some(socket) = &r.server_socket {
                        record::set(record, "server_socket", socket.as_str());
                    }
                }
                SuccessorBinding::Herdr(binding) => {
                    for key in [
                        "pane",
                        "server",
                        "server_start",
                        "server_socket",
                        "tmux_session",
                        "window",
                        "session_rows",
                    ] {
                        record::delete(record, key);
                    }
                    record::set(record, "runtime", "herdr");
                    record::set(record, HERDR_BINDING, value(path, binding)?);
                }
            }
            for key in SUCCESSOR_BINDING_KEYS {
                match (*key, &r.window) {
                    ("window", Some(window)) => record::set(record, key, window.as_str()),
                    (_, _) if mixed => {
                        record::delete(record, key);
                    }
                    (_, _) => null_held(record, key),
                }
            }
            for key in PREDECESSOR_SESSION_KEYS {
                record::delete(record, key);
            }
            if record.get("runtime") == Some(&json!("herdr"))
                && let Some(rows) = r.members.get("session_rows").and_then(Value::as_str)
            {
                record::set(record, "session_rows", rows);
            }
            // The successor's own native session, where the confirmation
            // bound it: written as the heal appends it, so the turn-end hook
            // finds the binding rather than filling it later.
            if let Some(id) = &r.session_id {
                record::set(record, "session_id", id.as_str());
            }
            // A controller that runs is not off: the start after an
            // explicit stop clears the mark.
            record::delete(record, "off");
            // The runtime launched the successor and read its process
            // identity, so it writes `harness_pid`/`harness_start` now,
            // appended after the keys the record holds. The next
            // succession then has a predecessor identity to retire by. A
            // confirmation always carries them, since a launch with no
            // readable identity records `unconfirmed`.
            if let (Some(pid), Some(start)) = (
                r.launch.as_ref().and_then(|l| l.pid),
                r.launch.as_ref().and_then(|l| l.start.clone()),
            ) {
                record::set(record, "harness_pid", pid);
                record::set(record, "harness_start", start.as_str());
            }
            *recorded = Some(generation + 1);
        }
        Outcome::Failed => {
            // Failure before retirement leaves the predecessor in control
            // and puts back the pending this request overwrote, if any. A
            // failure after it leaves no controller: the pending line stays
            // as the recovery route's own, and the record names nothing
            // else.
            let generation = overseer(path, doc)?.generation;
            let record = record::object_mut(path, doc, MEMBER)?;
            mark_unproved(record, r.observation.as_ref(), at);
            // Read retirement from this outcome's observation, not the
            // intent's stored one, which a reconcile overwrites.
            if !retired(r.observation.as_ref()) {
                match &intent.original_pending {
                    Some(original) => record::set(record, "pending", original.clone()),
                    None => {
                        record::delete(record, "pending");
                    }
                }
            }
            *recorded = generation;
        }
        Outcome::Unconfirmed => {
            // A failure after retirement: the predecessor is gone and a
            // waiting runner stands. Keep the runner's identity under
            // `overseer.pending.runner` so a reconcile completes from it, and
            // leave the generation unmoved. Before retirement the effect
            // records `failed`, not this.
            if retired(r.observation.as_ref())
                && let Some(runner) = &r.launch
            {
                let record = record::object_mut(path, doc, MEMBER)?;
                if let Some(Value::Object(pending)) = record.get_mut("pending") {
                    let mut runner_obj = serde_json::Map::new();
                    if let Some(state) = intent.phase.as_ref().filter(|phase| phase.is_herdr()) {
                        if let Some(herdr) = state.opened().and_then(|opened| opened.host.herdr()) {
                            runner_obj.insert("herdr".to_owned(), json!(herdr));
                        }
                    } else {
                        runner_obj.insert("pane".to_owned(), json!(runner.pane));
                        runner_obj.insert("server".to_owned(), json!(runner.server));
                        runner_obj.insert("server_start".to_owned(), json!(r.server_start));
                        runner_obj.insert("socket".to_owned(), json!(r.server_socket));
                    }
                    runner_obj.insert(
                        "pid".to_owned(),
                        runner.pid.map(Value::from).unwrap_or(Value::Null),
                    );
                    runner_obj.insert("start".to_owned(), json!(runner.start));
                    runner_obj.insert("session_id".to_owned(), json!(r.session_id));
                    pending.insert("runner".to_owned(), Value::Object(runner_obj));
                }
            }
        }
        Outcome::NotStarted => {}
    }
    Ok(())
}

fn record_lane_departure(path: &Path, doc: &mut Document, intent: &Intent) -> Result<()> {
    let Some((reach, admitted)) = intent.mixed_transfer() else {
        return Ok(());
    };
    let endpoints = crate::effects::lane_tmux_servers(path, doc)?;
    if endpoints != admitted {
        return Err(Error::refused(
            "lane-tmux-reach-changed",
            &[("intent", &intent.id)],
        ));
    }
    let (departing, continuing) = match reach {
        MixedReach::TmuxToHerdr { predecessor, .. } => (Some(predecessor), None),
        MixedReach::HerdrToTmux { destination, .. } => (None, Some(destination)),
        MixedReach::HerdrToHerdr { .. } => (None, None),
    };
    let open = journal::intents_matching(path, doc, |row| row.open() && row.id != intent.id)?;
    // A recorded departure goes first and supplies its process start when
    // known. A dead recovery may lack that start, so keep the older evidence.
    let recorded_departure = departing.filter(|endpoint| endpoints.contains(endpoint));
    let mut candidates: Vec<TmuxEndpoint> = Vec::new();
    for endpoint in recorded_departure.into_iter().cloned().chain(endpoints) {
        if let Some(candidate) = candidates
            .iter_mut()
            .find(|candidate| **candidate == endpoint)
        {
            if candidate.process_start.is_none() {
                candidate.process_start = endpoint.process_start;
            }
        } else {
            candidates.push(endpoint);
        }
    }
    let mut kept = retained_lane_servers(candidates, &open, continuing);
    // An open intent can pin a recorded endpoint. A new departure that
    // already ended has no server to retain.
    if let Some(departure) = departing.filter(|_| recorded_departure.is_none())
        && !matches!(
            crate::effects::endpoint_server(departure),
            crate::effects::Observed::Gone { .. }
        )
    {
        kept.insert(0, departure.clone());
    }
    // Compared as written: a departure carrying the process start that an
    // older record of the same server lacks is still written.
    let kept = value(path, &kept)?;
    if kept != value(path, admitted)? {
        record::set(doc, crate::effects::LANE_TMUX_SERVERS, kept);
    }
    Ok(())
}

/// The one release of retained lane servers. An endpoint leaves once its
/// exact server reads gone and no open intent in `open` names it: a gone
/// server comes back for no lane, and a lane row keeps its own exact reach,
/// so neither a closed lane nor a same-socket replacement holds a dead entry.
/// An unread server stays, as does `continuing`, the endpoint the acting
/// transfer moves onto.
fn retained_lane_servers(
    endpoints: Vec<TmuxEndpoint>,
    open: &[Intent],
    continuing: Option<&TmuxEndpoint>,
) -> Vec<TmuxEndpoint> {
    endpoints
        .into_iter()
        .filter(|endpoint| {
            continuing == Some(endpoint)
                || open.iter().any(|row| row.references_tmux(endpoint))
                || !matches!(
                    crate::effects::endpoint_server(endpoint),
                    crate::effects::Observed::Gone { .. }
                )
        })
        .collect()
}

/// The controller arm of `record-outcome`, by the generation its intent
/// names: on the controller still at that generation a transfer or a start
/// publishes, restores or keeps its runner and a stop records `off`, the
/// generation it moved written into `target`; on one that moved, the
/// generation observed is noted on `intent` and a terminal word closes it
/// stale.
pub fn outcome_arm(
    path: &Path,
    doc: &mut Document,
    intent: &mut Intent,
    r: &RecordOutcome,
    at: &str,
    terminal: bool,
    target: &mut Map<String, Value>,
) -> Result<Option<Reconciled>> {
    let generation = overseer(path, doc)?.generation.unwrap_or(0);
    let binding_changed = match intent.mixed_reach() {
        Some(reach) => !crate::effects::mixed_predecessor_matches(reach, &overseer(path, doc)?)?,
        None => false,
    };
    if binding_changed && r.outcome == Outcome::Confirmed {
        return Err(Error::refused("predecessor-binding-changed", &[]));
    }
    let stale = target_generation(&intent.target) != Some(generation) || binding_changed;
    if stale {
        intent.observed_generation = Some(generation);
    } else {
        let mut moved = None;
        record_controller_outcome(path, doc, intent, r, at, &mut moved)?;
        if let Some(generation) = moved {
            target.insert("generation".to_owned(), Value::from(generation));
        }
    }
    if terminal {
        let strip = |obligation: &Obligation| {
            matches!(
                obligation,
                Obligation::TmuxTransfer { .. }
                    | Obligation::MixedTransfer { .. }
                    | Obligation::HerdrOpen { .. }
                    | Obligation::HerdrProgram { .. }
            )
        };
        let (index, _) = journal::find_intent(path, doc, &intent.id)?;
        let rows = record::array_mut(path, doc, "intents")?;
        let row = record::element_mut(path, rows, index, "intents")?;
        // The same write closes the effect and leaves history that the prior runtime decodes.
        if let Some(obligations) = &mut intent.obligations {
            obligations.standing.retain(|held| !strip(&held.obligation));
            obligations
                .discharged
                .retain(|held| !strip(&held.obligation));
            record::set(row, "obligations", value(path, obligations)?);
        }
        if intent.phase.as_ref().is_some_and(Phase::is_herdr) {
            intent.phase = None;
            record::delete(row, "phase");
        }
    }
    Ok((stale && terminal).then_some(Reconciled::IntentStale))
}

/// One controller request, tagged by `op`: the three transitions, and the
/// journal's claim, progress and outcome writes on a controller intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    RequestTransfer(Box<RequestTransfer>),
    StartController(Box<StartController>),
    StopController(StopController),
    ClaimIntent(ClaimIntent),
    RecordProgress(Box<RecordProgress>),
    RecordOutcome(Box<RecordOutcome>),
}

impl Request {
    /// The request's `op` word.
    pub fn name(&self) -> &'static str {
        match self {
            Request::RequestTransfer(_) => "request-transfer",
            Request::StartController(_) => "start-controller",
            Request::StopController(_) => "stop-controller",
            Request::ClaimIntent(_) => "claim-intent",
            Request::RecordProgress(_) => "record-progress",
            Request::RecordOutcome(_) => "record-outcome",
        }
    }
}

/// What a controller request admits before any transition runs: a
/// transfer's admission ([`admit_transfer`]) and a start's
/// ([`admit_start`]); the journal's writes admit as they stand.
pub fn admit(request: &Request, settings: &ControllerSettings) -> Result<()> {
    match request {
        Request::RequestTransfer(r) => admit_transfer(r, settings),
        Request::StartController(r) => admit_start(r),
        Request::StopController(_)
        | Request::ClaimIntent(_)
        | Request::RecordProgress(_)
        | Request::RecordOutcome(_) => Ok(()),
    }
}

/// An outcome written onto its controller intent, and the generation it
/// moved the record to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutcomeRecorded {
    pub intent: Intent,
    /// False when the same outcome was already recorded.
    pub recorded_now: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// Set when the outcome closed the intent without moving the record,
    /// because the record had moved under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciled: Option<Reconciled>,
}

impl OutcomeRecorded {
    /// The report of the journal's outcome write through [`outcome_arm`].
    pub fn of(written: journal::OutcomeWritten) -> OutcomeRecorded {
        OutcomeRecorded {
            generation: written.target.get("generation").and_then(Value::as_u64),
            intent: written.intent,
            recorded_now: written.recorded_now,
            reconciled: written.reconciled,
        }
    }
}

/// The typed result of one committed controller request, tagged like it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Report {
    RequestTransfer(Box<TransferRequested>),
    StartController(Box<ControllerStarted>),
    StopController(Box<StopRequested>),
    ClaimIntent(Box<IntentClaimed>),
    RecordProgress(Box<ProgressRecorded>),
    RecordOutcome(Box<OutcomeRecorded>),
}

/// The controller request on the record's document, inside the caller's
/// one commit.
#[allow(
    clippy::disallowed_methods,
    reason = "the controller requests' application of the journal's claim, progress and outcome transitions"
)]
pub fn transition(path: &Path, doc: &mut Document, request: &Request, env: &Env) -> Result<Report> {
    transition_at(path, doc, request, env, |_| Ok(TransferReach::default()))
}

fn transition_at(
    path: &Path,
    doc: &mut Document,
    request: &Request,
    env: &Env,
    prepare: impl FnOnce(&Overseer) -> Result<TransferReach>,
) -> Result<Report> {
    Ok(match request {
        Request::RequestTransfer(r) => Report::RequestTransfer(Box::new(request_transfer_routed(
            path,
            doc,
            r,
            env,
            |current| Ok::<_, Error>((std::borrow::Cow::Borrowed(r), prepare(current)?)),
        )?)),
        Request::StartController(r) => {
            Report::StartController(Box::new(start_controller(path, doc, r, env)?))
        }
        Request::StopController(r) => {
            Report::StopController(Box::new(stop_controller(path, doc, r, env)?))
        }
        Request::ClaimIntent(r) => {
            Report::ClaimIntent(Box::new(journal::claim_intent(path, doc, r, env)?))
        }
        Request::RecordProgress(r) => {
            Report::RecordProgress(Box::new(journal::record_progress(path, doc, r)?))
        }
        Request::RecordOutcome(r) => Report::RecordOutcome(Box::new(OutcomeRecorded::of(
            journal::record_outcome(path, doc, r, env, outcome_arm)?,
        ))),
    })
}

/// Apply one controller request to the record at `path` under its lock. A
/// transfer request, an owner-guarded progress or outcome write, and a
/// job's claim run again on the fresh record if another writer changes it
/// between the read and the store. The new attempt judges the controller
/// and its intents as they stand.
pub fn apply(path: &Path, request: &Request, env: &Env, locking: Locking) -> Result<Report> {
    apply_at(
        path,
        request,
        env,
        locking,
        |_| Ok(TransferReach::default()),
    )
}

pub(super) fn apply_at(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    prepare: impl Fn(&Overseer) -> Result<TransferReach>,
) -> Result<Report> {
    apply_interleaved_at(path, request, env, locking, prepare, &|| {})
}

/// [`apply`] with `between` run after the transition and before the store
/// on each attempt: the seam a row uses to land another writer's commit in
/// the gap. Production passes a no-op.
#[allow(
    clippy::disallowed_methods,
    reason = "the controller requests' one store write, the journal's commit"
)]
#[cfg(test)]
pub(super) fn apply_interleaved(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    between: &dyn Fn(),
) -> Result<Report> {
    apply_interleaved_at(
        path,
        request,
        env,
        locking,
        |_| Ok(TransferReach::default()),
        between,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the controller requests' one store write, the journal's commit"
)]
fn apply_interleaved_at(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    prepare: impl Fn(&Overseer) -> Result<TransferReach>,
    between: &dyn Fn(),
) -> Result<Report> {
    let commit = || {
        journal::commit(path, locking, between, |doc| {
            transition_at(path, doc, request, env, &prepare)
        })
    };
    let reread = match request {
        Request::RecordProgress(r) => r.while_owner.is_some(),
        Request::RecordOutcome(r) => r.while_owner.is_some(),
        Request::RequestTransfer(_) | Request::ClaimIntent(_) => true,
        Request::StartController(_) | Request::StopController(_) => false,
    };
    if reread {
        return record::reread(commit, Error::key);
    }
    commit()
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows drive the store through its entry points"
)]
mod tests {
    use std::fs;

    use crate::intent::{LaunchIdentity, Notice, ObligationRecord};
    use crate::journal::Progress;

    use super::super::testing::*;
    use super::*;

    #[test]
    fn request_transfer_rereads_after_a_failed_transfers_notice_is_marked() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let failed_id = intend(&path, &briefed(transfer(expected())));
        let Request::RecordOutcome(mut failed) = outcome(&failed_id, Outcome::Failed) else {
            unreachable!()
        };
        let owed = Notice {
            key: "successor-not-ready".into(),
            text: "The successor could not sign in.".into(),
            to: None,
            owner: crate::intent::NOTICE_OWED.into(),
        };
        failed.notice = Some(owed.clone());
        run(&path, &Request::RecordOutcome(failed)).unwrap();

        let sent = Notice {
            owner: "sent".into(),
            ..owed
        };
        // The detached job marks the closed transfer's notice after sending it.
        let mark = RecordProgress {
            seat_view: None,
            intent_id: failed_id.clone(),
            phase: None,
            obligations: None,
            while_owner: Some(owner()),
            notice: Some(sent.clone()),
        };
        let Request::RequestTransfer(mut next) = briefed(transfer(expected())) else {
            unreachable!()
        };
        next.successor.account = Some("/a/c3".into());
        next.successor.home = Some("/a/c3".into());
        let pending = next.successor.clone();
        let Report::RequestTransfer(applied) = apply_interleaved_at(
            &path,
            &Request::RequestTransfer(next),
            &env(),
            LOCK,
            |_| Ok(TransferReach::default()),
            &|| {
                journal::write_progress(&path, &mark, LOCK).unwrap();
            },
        )
        .expect("the next transfer survives the notice write") else {
            panic!("a transfer report");
        };
        let Effect::Persisted { intent } = applied.effect else {
            panic!("a new transfer intent");
        };
        let stored = fleet(&path);
        let [first, second] = &stored.intents[..] else {
            panic!("the failed and the next transfer intents");
        };
        assert_eq!(first.id, failed_id);
        assert_eq!(first.outcome, Outcome::Failed);
        assert_eq!(first.notice, Some(sent));
        assert_eq!(second, &intent);
        assert_eq!(second.op, EffectOp::RequestTransfer);
        assert!(second.open());
        assert_eq!(stored.overseer.unwrap().pending, Some(pending));
    }

    #[test]
    fn request_transfer_rereads_only_to_the_existing_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let log_len = fleet(&path).fleet_log.len();
        let error = apply_interleaved_at(
            &path,
            &briefed(transfer(expected())),
            &env(),
            LOCK,
            |_| Ok(TransferReach::default()),
            &|| {
                // An orch fleet-log append can land on each attempt.
                journal::commit::<_, Error>(&path, LOCK, &|| {}, |doc| {
                    record::array_mut(&path, doc, "fleet_log")?.push(json!({
                        "at": env().iso(), "kind": "note", "text": "competing write"
                    }));
                    Ok(())
                })
                .unwrap();
            },
        )
        .unwrap_err();
        assert_eq!(error.key(), "record-changed");
        let stored = fleet(&path);
        assert_eq!(
            stored.fleet_log.len(),
            log_len + 9,
            "one store and eight rereads"
        );
        assert!(stored.intents.is_empty());
        assert!(stored.overseer.unwrap().pending.is_none());
    }

    #[test]
    fn request_transfer_rereads_and_refuses_after_a_new_controller_is_published() {
        for competing in [briefed(transfer(expected())), briefed(start())] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let Request::RequestTransfer(mut losing) = briefed(transfer(expected())) else {
                unreachable!()
            };
            losing.successor.account = Some("/a/c3".into());
            losing.successor.home = Some("/a/c3".into());
            let first_result = std::cell::Cell::new(None);
            let error = apply_interleaved_at(
                &path,
                &Request::RequestTransfer(losing),
                &env(),
                LOCK,
                |_| Ok(TransferReach::default()),
                &|| {
                    // An open transfer on the same generation reconciles.
                    // The first operation publishes before the second can store.
                    let id = intend(&path, &competing);
                    run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
                    first_result.set(Some(object(&path)));
                },
            )
            .unwrap_err();
            let Error::OverseerChanged { fields, .. } = error else {
                panic!("{} left {error:?}", competing.name());
            };
            assert!(fields.iter().any(|field| field == "generation"));
            assert_eq!(object(&path), first_result.into_inner().unwrap());
            let stored = fleet(&path);
            let [winner] = &stored.intents[..] else {
                panic!("only the confirmed intent remains");
            };
            assert_eq!(winner.op.word(), competing.name());
            assert_eq!(winner.outcome, Outcome::Confirmed);
            let controller = stored.overseer.unwrap();
            assert_eq!(controller.generation, Some(4));
            assert!(controller.pending.is_none());
        }
    }

    #[test]
    fn mixed_publication_compares_retained_reach_and_commits_the_new_binding_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        // The departing server stands, its process start recorded as the
        // admission reads it.
        let departing = crate::host::Private::start(dir.path());
        let crate::reading::Reading::Live(server_process) =
            crate::process::identity(departing.0.pid)
        else {
            panic!("the departing server's process reads live");
        };
        let source = TmuxEndpoint {
            process_start: Some(server_process.start),
            ..TmuxEndpoint::from(&departing.0)
        };
        // A live process with no server answering on the socket reads
        // unobservable, which a publication keeps.
        let retained = TmuxEndpoint {
            socket: dir.path().join("b.sock"),
            pid: u64::from(std::process::id()),
            start: 20,
            process_start: None,
        };
        let core = json!({"id": "fixture-core", "socket": dir.path().join("core.sock")});
        let worker = json!({"pid": 301, "start": "ticks:3"});
        let terminal = json!({"core": core, "address": "t1"});
        let original = json!({"pid": 302, "start": "ticks:4"});
        let intent = "request-transfer:overseer:3:1-1";
        let body = json!({
            "controller": {
                "generation": 3, "server": source.pid, "server_start": source.start,
                "server_socket": source.socket, "pane": "%1", "harness_pid": worker["pid"],
                "harness_start": worker["start"], "pending": {"harness": "claude"},
            },
            "lane_tmux_servers": [retained],
            "intents": [{
                "id": intent, "op": "request-transfer", "target": "overseer:3",
                "created_at": "2026-12-05T10:00:00Z", "outcome": "unconfirmed",
                "phase": {"phase": "herdr", "state": {
                    "phase": "identity-read", "since_ms": 0, "session_id": "native-2",
                    "pid": original["pid"], "start": original["start"],
                    "herdr": {"terminal": terminal, "original": original, "attempt": "1-1"},
                }},
                "obligations": {"standing": [{
                    "kind": "mixed-transfer", "role": "runner",
                    "reach": {"direction": "tmux-to-herdr", "predecessor": source, "pane": "%1",
                        "worker": worker, "destination": core},
                    "progress": {"stop": {"state": "sent"}},
                    "lane_tmux_servers": [retained],
                }]},
            }],
        });
        let Request::RecordOutcome(mut confirmation) = outcome(intent, Outcome::Confirmed) else {
            unreachable!();
        };
        confirmation.launch = Some(LaunchIdentity {
            pid: original["pid"].as_u64(),
            start: original["start"].as_str().map(str::to_owned),
            pane: None,
            server: None,
            server_start: None,
        });
        confirmation.session_id = Some("native-2".into());
        let confirm = Request::RecordOutcome(confirmation);

        let mut moved = body.clone();
        moved["lane_tmux_servers"] = json!([]);
        fs::write(&path, moved.to_string()).unwrap();
        let error = run(&path, &confirm).unwrap_err();
        assert_eq!(error.key(), "lane-tmux-reach-changed", "{error:?}");
        assert_eq!(Value::Object(object(&path)), moved);

        fs::write(&path, body.to_string()).unwrap();
        let competing = || fs::write(&path, moved.to_string()).unwrap();
        let error =
            apply_interleaved(&path, &confirm, &env(), Locking::FLOCK, &competing).unwrap_err();
        assert_eq!(error.key(), "record-changed");
        assert_eq!(Value::Object(object(&path)), moved);

        fs::write(&path, body.to_string()).unwrap();
        run(&path, &confirm).unwrap();
        let written = Value::Object(object(&path));
        assert_eq!(written["controller"]["generation"], json!(4));
        assert_eq!(written["controller"]["herdr"]["terminal"], terminal);
        assert!(written["controller"].get("server_socket").is_none());
        assert_eq!(written["lane_tmux_servers"], json!([source, retained]));
        assert_eq!(written["intents"][0]["outcome"], "confirmed");
        assert!(written["intents"][0].get("phase").is_none());
        assert_eq!(written["intents"][0]["obligations"]["standing"], json!([]));
        run(&path, &confirm).unwrap();
        assert_eq!(Value::Object(object(&path)), written);

        // An older record of the departing server, written without its
        // process start, gives way to the departure that carries it.
        let legacy = TmuxEndpoint {
            process_start: None,
            ..source.clone()
        };
        let mut older = body.clone();
        older["lane_tmux_servers"] = json!([legacy, retained]);
        older["intents"][0]["obligations"]["standing"][0]["lane_tmux_servers"] =
            json!([legacy, retained]);
        fs::write(&path, older.to_string()).unwrap();
        run(&path, &confirm).unwrap();
        assert_eq!(
            object(&path)["lane_tmux_servers"],
            json!([source, retained])
        );

        // A dead recovery admits a departure whose server already ended,
        // recorded without its process start: the outcome does not keep it.
        let pid = departing.0.pid;
        drop(departing);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !matches!(crate::process::identity(pid), crate::reading::Reading::Gone) {
            assert!(std::time::Instant::now() < deadline, "the server ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut ended = body.clone();
        ended["intents"][0]["obligations"]["standing"][0]["reach"]["predecessor"] = json!(legacy);
        fs::write(&path, ended.to_string()).unwrap();
        run(&path, &confirm).unwrap();
        assert_eq!(object(&path)["lane_tmux_servers"], json!([retained]));

        // A lane launch can still owe an opening on the ended server, even
        // if that server was never retained.
        let mut pinned = ended;
        pinned["intents"].as_array_mut().unwrap().push(json!({
            "id": "launch-session:ken-2:1-1", "op": "launch-session", "target": "ken-2",
            "created_at": "2026-12-05T09:00:00Z", "outcome": "not-started",
            "phase": {"phase": "opening", "server": source.pid, "server_start": source.start,
                "socket": source.socket, "since_ms": 0},
        }));
        fs::write(&path, pinned.to_string()).unwrap();
        run(&path, &confirm).unwrap();
        assert_eq!(
            object(&path)["lane_tmux_servers"],
            json!([retained]),
            "an open launch does not add an ended server"
        );

        // If the open launch pins an already retained endpoint, the endpoint
        // keeps its known process start for later pruning.
        pinned["lane_tmux_servers"] = json!([retained, source]);
        pinned["intents"][0]["obligations"]["standing"][0]["lane_tmux_servers"] =
            json!([retained, source]);
        fs::write(&path, pinned.to_string()).unwrap();
        run(&path, &confirm).unwrap();
        assert_eq!(
            object(&path)["lane_tmux_servers"],
            json!([source, retained]),
            "an open launch pins the departed server with its known process start"
        );
    }

    /// Transfer pruning releases a retained server whose pid another live
    /// process now holds under another start, and keeps one whose own
    /// process still runs without answering its socket. An endpoint
    /// that records no process start is read by its pid alone and kept
    /// while any process holds it.
    #[test]
    fn transfer_pruning_releases_a_retained_server_whose_pid_another_process_holds() {
        let dir = tempfile::tempdir().unwrap();
        let me = std::process::id();
        let crate::reading::Reading::Live(own) = crate::process::identity(me) else {
            panic!("this test's own process reads live");
        };
        // No server answers here; this test's own process holds the pid.
        let endpoint = |process_start: Option<&str>| TmuxEndpoint {
            socket: dir.path().join("ended.sock"),
            pid: u64::from(me),
            start: 20,
            process_start: process_start.map(str::to_owned),
        };
        // A start in the `lstart:` form, read on every host, that no
        // process running now carries.
        let reused = "lstart:Thu Jan  1 00:00:00 1970";
        let rows = [
            ("pid reused", Some(reused), false),
            ("same server unanswering", Some(own.start.as_str()), true),
            ("recorded without its start", None, true),
        ];
        for (name, process_start, kept) in rows {
            let retained = endpoint(process_start);
            let after = retained_lane_servers(vec![retained.clone()], &[], None);
            assert_eq!(after == [retained], kept, "{name}");
        }
    }

    /// A retained server that ended no longer holds its socket: a return
    /// transfer onto the server that replaced it there is admitted, and
    /// the admission records the release with the intent.
    #[test]
    fn a_return_transfer_replaces_a_retained_server_that_ended_on_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let departed = crate::host::Private::start(dir.path());
        let gone = TmuxEndpoint::from(&departed.0);
        drop(departed);
        let replacement = crate::host::Private::start(dir.path());
        assert_eq!(replacement.0.socket, gone.socket);
        let herdr = json!({
            "terminal": {"core": {"id": "fixture-core"}, "address": "t1"},
            "original": {"pid": 302, "start": "ticks:4"},
            "foreground": {"pid": 303, "start": "ticks:5"},
        });
        fs::write(
            &path,
            json!({
                "controller": {"generation": 3, "herdr": herdr},
                "lanes": [{"status": "done", "tmux_reach": gone}],
                "lane_tmux_servers": [gone],
            })
            .to_string(),
        )
        .unwrap();
        let Request::RequestTransfer(mut request) = transfer(OverseerExpected {
            herdr,
            server: Value::Null,
            server_start: Value::Null,
            pane: Value::Null,
            launch_line: Value::Null,
            cwd: Value::Null,
            ..expected()
        }) else {
            unreachable!();
        };
        request.session = Some("t".into());
        let socket = gone.socket.clone();
        let applied = apply_interleaved_at(
            &path,
            &Request::RequestTransfer(request),
            &env(),
            LOCK,
            |_| {
                Ok(TransferReach {
                    socket: Some(socket.clone()),
                    source: Some(crate::host::HerdrRetirement::Standing),
                    ..TransferReach::default()
                })
            },
            &|| {},
        )
        .unwrap();
        let Report::RequestTransfer(requested) = applied else {
            panic!("{applied:?}");
        };
        let Effect::Persisted { intent } = &requested.effect else {
            panic!("{:?}", requested.effect);
        };
        let (reach, admitted) = intent.mixed_transfer().unwrap();
        assert_eq!(
            reach.tmux_endpoint(),
            Some(&TmuxEndpoint::from(&replacement.0))
        );
        assert!(admitted.is_empty(), "{admitted:?}");
        assert_eq!(object(&path)["lane_tmux_servers"], json!([]));
    }

    /// The compare-and-swap judges the recorded identity set, and a standing
    /// `pending` the requester names is overwritten and kept for restore.
    #[test]
    fn request_transfer_compares_the_recorded_identity_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let drifted = FLEET
            .replacen("\"pane\": \"%7\"", "\"pane\": \"%9\"", 1)
            .replacen("\"server\": \"41020\"", "\"server\": \"41999\"", 1);
        fs::write(&path, &drifted).unwrap();
        let err = run(&path, &transfer(expected())).unwrap_err();
        let Error::OverseerChanged { fields, .. } = &err else {
            panic!("{err:?}")
        };
        assert_eq!(fields, &["server", "pane"]);
        assert!(fleet(&path).intents.is_empty());
        assert!(fleet(&path).overseer.unwrap().pending.is_none());

        fs::write(&path, FLEET).unwrap();
        let mut wrong_generation = expected();
        wrong_generation.generation = json!(2);
        let err = run(&path, &transfer(wrong_generation)).unwrap_err();
        assert!(
            matches!(&err, Error::OverseerChanged { fields, .. } if fields == &["generation"]),
            "{err:?}"
        );
        let mut wrong_session = expected();
        wrong_session.session_id = Some("another-session".into());
        let err = run(&path, &transfer(wrong_session)).unwrap_err();
        assert!(
            matches!(&err, Error::OverseerChanged { fields, .. } if fields == &["session_id"]),
            "{err:?}"
        );
        let mut same_session = expected();
        same_session.session_id = Some("0f3d2c1b-9a8e-4d7c-b6a5-443322110000".into());
        let applied = run(&path, &transfer(same_session)).unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        assert_eq!(t.generation, 3);
        let Effect::Persisted { intent } = &t.effect else {
            panic!()
        };
        assert_eq!(intent.target, "overseer:3");
        assert_eq!(intent.original_pending, None);
        assert_eq!(intent.cause, Some(TransferCause::Live));
        let before = object(&path);
        let overseer = fleet(&path).overseer.unwrap();
        assert_eq!(overseer.pending, Some(successor()));
        assert_eq!(overseer.generation, Some(3));
        assert_eq!(overseer.extra["pane"], Value::from("%7"));
        let overseer_keys = keys(before[MEMBER].as_object().unwrap());
        assert_eq!(overseer_keys.last().unwrap(), "pending", "appended");
        // The repeat reconciles the open intent.
        let again = run(&path, &transfer(expected())).unwrap();
        let Report::RequestTransfer(t) = &again.report else {
            panic!()
        };
        assert!(matches!(&t.effect, Effect::Reconciled { .. }));
        assert_eq!(fleet(&path).intents.len(), 1);

        // A pending another writer left: the requester must name it, and the
        // original is kept on the intent for restore.
        let standing = FLEET.replacen(
            "\"generation\": 3,",
            "\"generation\": 3, \"pending\": {\"harness\": \"codex\"},",
            1,
        );
        fs::write(&path, &standing).unwrap();
        let err = run(&path, &transfer(expected())).unwrap_err();
        assert!(
            matches!(&err, Error::OverseerChanged { fields, .. } if fields == &["pending"]),
            "{err:?}"
        );
        let mut names_pending = expected();
        names_pending.pending = json!({"harness": "codex"});
        let applied = run(&path, &transfer(names_pending)).unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        let Effect::Persisted { intent } = &t.effect else {
            panic!()
        };
        assert_eq!(intent.original_pending, Some(json!({"harness": "codex"})));
        assert_eq!(fleet(&path).overseer.unwrap().pending, Some(successor()));
        // The failed transfer puts the original back.
        run(&path, &outcome(&intent.id, Outcome::Failed)).unwrap();
        let overseer = object(&path)[MEMBER].clone();
        assert_eq!(overseer["pending"], json!({"harness": "codex"}));
        assert_eq!(overseer["generation"], json!(3));

        let no_overseer = FLEET.replacen("\"controller\"", "\"overseer_was\"", 1);
        fs::write(&path, no_overseer).unwrap();
        let err = run(&path, &transfer(expected())).unwrap_err();
        assert_eq!(err.key(), "overseer-missing");
        assert_eq!(crate::protocol::Refusal::from(&err).fields[0].0, "path");
    }

    /// A transfer request under each cause and what the transition
    /// requires of it: `dead` takes the held line over
    /// a standing pending without comparing it; `walled` names the spent
    /// account and refuses a successor on it, by the canonical directory;
    /// `refused-recovery` names the handoff's session and refuses another
    /// controller's; every cause refuses an `off` controller and is carried
    /// on the intent for the effect and the reconcile.
    #[test]
    fn each_transfer_cause_requires_its_fields_and_refuses_what_it_must() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let with = |cause: TransferCause, patch: fn(&mut RequestTransfer)| {
            let Request::RequestTransfer(mut r) = transfer(expected()) else {
                panic!()
            };
            r.cause = cause;
            patch(&mut r);
            Request::RequestTransfer(r)
        };
        // dead: the standing pending is not compared, and is the original
        // kept for restore.
        let standing = FLEET.replacen(
            "\"generation\": 3,",
            "\"generation\": 3, \"pending\": {\"harness\": \"codex\", \"launch_line\": \"held\"},",
            1,
        );
        fs::write(&path, &standing).unwrap();
        let applied = run(&path, &with(TransferCause::Dead, |_| {})).unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        let Effect::Persisted { intent } = &t.effect else {
            panic!()
        };
        assert_eq!(intent.cause, Some(TransferCause::Dead));
        assert_eq!(
            intent.original_pending,
            Some(json!({"harness": "codex", "launch_line": "held"}))
        );
        assert_eq!(
            fleet(&path).intents[0].cause,
            Some(TransferCause::Dead),
            "the cause is on the record"
        );
        // walled: the spent account is required; a successor resolving to
        // it, by the canonical directory, refuses and writes nothing.
        fs::write(&path, FLEET).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let err = run(&path, &with(TransferCause::Walled, |_| {})).unwrap_err();
        assert!(
            matches!(
                &err,
                Error::TransferFieldMissing {
                    cause: "walled",
                    field: "exclude_account"
                }
            ),
            "{err:?}"
        );
        let spent_dir = dir.path().join("accounts").join("c2");
        fs::create_dir_all(&spent_dir).unwrap();
        let spent = spent_dir.display().to_string();
        let rows: [(&str, &str); 3] = [
            ("the account itself", &spent),
            ("the account with a trailing slash", &format!("{spent}/")),
            (
                "the account through a dot segment",
                &format!("{spent}/../c2"),
            ),
        ];
        for (name, exclude) in rows {
            let Request::RequestTransfer(mut r) = transfer(expected()) else {
                panic!()
            };
            r.cause = TransferCause::Walled;
            r.successor.account = Some(spent.clone());
            r.exclude_account = Some(exclude.to_owned());
            let err = run(&path, &Request::RequestTransfer(r)).unwrap_err();
            assert_eq!(err.key(), "successor-account-spent", "{name}: {err}");
            assert_eq!(fs::read_to_string(&path).unwrap(), before, "{name}");
        }
        let Request::RequestTransfer(mut r) = transfer(expected()) else {
            panic!()
        };
        r.cause = TransferCause::Walled;
        r.exclude_account = Some(spent.clone());
        let applied = run(&path, &Request::RequestTransfer(r)).unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        assert!(matches!(&t.effect, Effect::Persisted { .. }));
        assert_eq!(fleet(&path).intents[0].cause, Some(TransferCause::Walled));
        // refused-recovery: the handoff's session is required and must be
        // the recorded controller's.
        fs::write(&path, FLEET).unwrap();
        let err = run(&path, &with(TransferCause::RefusedRecovery, |_| {})).unwrap_err();
        assert_eq!(err.key(), "transfer-field-missing");
        let err = run(
            &path,
            &with(TransferCause::RefusedRecovery, |r| {
                r.handoff_session_id = Some("another-session".into());
            }),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::HandoffSessionMismatch { recorded: Some(s), .. } if s.starts_with("0f3d")),
            "{err:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        let applied = run(
            &path,
            &with(TransferCause::RefusedRecovery, |r| {
                r.handoff_session_id = Some("0f3d2c1b-9a8e-4d7c-b6a5-443322110000".into());
            }),
        )
        .unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        assert!(matches!(&t.effect, Effect::Persisted { .. }));
        // off: every cause refuses, and nothing is written.
        let off = FLEET.replacen(
            "\"generation\": 3,",
            "\"generation\": 3, \"off\": {\"at\": \"2026-10-26T10:00:00Z\", \"generation\": 3},",
            1,
        );
        fs::write(&path, &off).unwrap();
        for cause in [
            TransferCause::Live,
            TransferCause::Dead,
            TransferCause::Walled,
            TransferCause::ProviderMove,
            TransferCause::RefusedRecovery,
        ] {
            let err = run(
                &path,
                &with(cause, |r| {
                    r.exclude_account = Some("/elsewhere".into());
                    r.handoff_session_id = Some("0f3d2c1b-9a8e-4d7c-b6a5-443322110000".into());
                }),
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::ControllerOff { generation: 3, .. }),
                "{}: {err:?}",
                cause.word()
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), off, "{}", cause.word());
        }
    }

    #[test]
    fn provider_move_on_the_same_pi_root_must_leave_the_stopped_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut doc = object(&path);
        let root = dir.path().display().to_string();
        doc[MEMBER]["harness"] = json!("pi");
        doc[MEMBER]["account"] = json!(root);
        let anthropic = Some("anthropic/claude-sonnet-4-6");
        let copilot = Some("github-copilot/claude-sonnet-4.6");
        for (predecessor, model, refusal) in [
            (
                anthropic,
                Some("pi-claude/claude-sonnet-4-6"),
                Some("successor-provider-stopped"),
            ),
            (anthropic, None, Some("transfer-provider-unknown")),
            (None, copilot, Some("transfer-provider-unknown")),
            (anthropic, copilot, None),
        ] {
            doc[MEMBER]["model"] = json!(predecessor);
            let before = serde_json::to_string(&doc).unwrap();
            fs::write(&path, &before).unwrap();
            let Request::RequestTransfer(mut request) = transfer(expected()) else {
                panic!()
            };
            request.cause = TransferCause::ProviderMove;
            request.successor.harness = Some("pi".into());
            request.successor.account = Some(root.clone());
            request.successor.model = model.map(str::to_owned);
            let result = run(&path, &Request::RequestTransfer(request));
            if let Some(key) = refusal {
                assert_eq!(
                    result.unwrap_err().key(),
                    key,
                    "{predecessor:?} to {model:?}"
                );
                assert_eq!(fs::read_to_string(&path).unwrap(), before);
            } else {
                result.unwrap();
                let stored = &fleet(&path).intents[0];
                assert_eq!(stored.cause, Some(TransferCause::Walled));
                assert_eq!(stored.extra["transfer_reason"], "provider-move");
            }
        }
    }

    /// At the transition, `AGENT_RUNTIME_CONTROLLER_SUCCESSION=off`
    /// refuses a transfer before any transition and admits every other
    /// request.
    #[test]
    fn succession_off_admits_everything_but_a_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let off = settings(
            dir.path(),
            &[("AGENT_RUNTIME_CONTROLLER_SUCCESSION", "off")],
        );
        let on = settings(dir.path(), &[]);
        let err = admit(&transfer(expected()), &off).unwrap_err();
        assert_eq!(err.key(), "succession-off");
        let Request::RequestTransfer(mut dead) = transfer(expected()) else {
            unreachable!("transfer builds a request-transfer")
        };
        dead.cause = TransferCause::Dead;
        admit(&briefed(Request::RequestTransfer(dead)), &on).unwrap();
        admit(&briefed(start()), &off).unwrap();
        admit(&stop(), &off).unwrap();
    }

    /// `request` whose pending names the handoff its brief names.
    fn handed(mut request: Request) -> Request {
        match &mut request {
            Request::RequestTransfer(r) => {
                r.successor.handoff = Some("tmp/handoffs/OVERSEER-HANDOFF.md".to_owned());
            }
            _ => unreachable!("handed names a transfer's handoff"),
        }
        request
    }

    /// `request` naming a brief file and its pending a handoff.
    fn briefed(mut request: Request) -> Request {
        let (pending, brief_file) = match &mut request {
            Request::RequestTransfer(r) => (&mut r.successor, &mut r.brief_file),
            Request::StartController(r) => (&mut r.controller, &mut r.brief_file),
            _ => unreachable!("briefed names a start or a transfer"),
        };
        pending.handoff = Some("tmp/handoffs/H.md".to_owned());
        *brief_file = Some(PathBuf::from("/r/brief.md"));
        request
    }

    /// The hand-over holds no default brief and no default handoff: a start
    /// or a dead transfer naming no brief file, or whose pending names no
    /// handoff, is refused `brief-missing` naming the field before any
    /// intent; named both, it is admitted.
    #[test]
    fn a_start_or_transfer_naming_no_brief_or_handoff_is_refused_brief_missing() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path(), &[]);
        let Request::RequestTransfer(mut dead) = transfer(expected()) else {
            unreachable!("transfer builds a request-transfer")
        };
        dead.cause = TransferCause::Dead;
        for request in [start(), Request::RequestTransfer(dead)] {
            let named = briefed(request.clone());
            admit(&named, &settings).unwrap();
            let mut no_brief = named.clone();
            match &mut no_brief {
                Request::RequestTransfer(r) => r.brief_file = None,
                Request::StartController(r) => r.brief_file = None,
                _ => unreachable!(),
            }
            let mut no_handoff = named.clone();
            match &mut no_handoff {
                Request::RequestTransfer(r) => r.successor.handoff = None,
                Request::StartController(r) => r.controller.handoff = None,
                _ => unreachable!(),
            }
            for (unnamed, field) in [(no_brief, "brief_file"), (no_handoff, "handoff")] {
                let err = admit(&unnamed, &settings).unwrap_err();
                assert_eq!(err.key(), "brief-missing", "{}: {err:?}", request.name());
                assert!(
                    err.to_string()
                        .contains(&format!("(\"field\", \"{field}\")")),
                    "{}: {err}",
                    request.name()
                );
            }
        }
    }

    fn start() -> Request {
        Request::StartController(Box::new(StartController {
            controller: successor(),
            brief_file: None,
            session: None,
            watch: Some(vec![
                "orch-runtime".to_owned(),
                "watch".to_owned(),
                "run".to_owned(),
            ]),
            pre_launch: PreLaunch::default(),
        }))
    }

    fn stop() -> Request {
        Request::StopController(StopController {})
    }

    fn claim(id: &str) -> Request {
        Request::ClaimIntent(ClaimIntent {
            intent_id: id.to_owned(),
        })
    }

    /// A start on a fleet with no controller creates the object its
    /// confirmation publishes into, at generation 1; one over a recorded
    /// controller holds the controller as pending at the recorded generation
    /// and keeps a standing pending for restore; the three controller
    /// operations exclude one another on the one overseer; a confirmed
    /// start clears `off`.
    #[test]
    fn start_controller_opens_the_lane_and_the_controller_operations_exclude_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        // No controller recorded.
        let bare = FLEET.replacen("\"controller\"", "\"overseer_was\"", 1);
        fs::write(&path, &bare).unwrap();
        let applied = run(&path, &start()).unwrap();
        let Report::StartController(s) = &applied.report else {
            panic!("{applied:?}")
        };
        assert_eq!(s.generation, 0);
        let Effect::Persisted { intent } = &s.effect else {
            panic!()
        };
        assert_eq!(intent.op, EffectOp::StartController);
        assert_eq!(intent.target, "overseer:0");
        assert_eq!(intent.original_pending, None);
        assert_eq!(fleet(&path).overseer.unwrap().pending, Some(successor()));
        // The repeat reconciles; a transfer or a stop meanwhile refuses.
        let again = run(&path, &start()).unwrap();
        let Report::StartController(s) = &again.report else {
            panic!()
        };
        assert!(matches!(&s.effect, Effect::Reconciled { .. }));
        assert_eq!(run(&path, &stop()).unwrap_err().key(), "intent-open");
        run(&path, &outcome(&intent.id, Outcome::Confirmed)).unwrap();
        let published = object(&path)[MEMBER].clone();
        assert_eq!(published["generation"], json!(1));
        assert_eq!(published["harness"], json!("codex"));
        assert_eq!(published["pane"], json!("%12"));
        assert_eq!(published["harness_pid"], json!(6000));
        assert!(published.get("pending").is_none());
        // Over a recorded, off controller with a pending standing: the
        // pending is held for restore, and the confirmation clears `off`.
        let off = FLEET.replacen(
            "\"generation\": 3,",
            "\"generation\": 3, \"off\": {\"at\": \"2026-10-26T10:00:00Z\", \"generation\": 3}, \"pending\": {\"harness\": \"codex\"},",
            1,
        );
        fs::write(&path, &off).unwrap();
        let applied = run(&path, &start()).unwrap();
        let Report::StartController(s) = &applied.report else {
            panic!()
        };
        assert_eq!(s.generation, 3);
        let Effect::Persisted { intent } = &s.effect else {
            panic!()
        };
        assert_eq!(intent.original_pending, Some(json!({"harness": "codex"})));
        assert_eq!(
            run(&path, &transfer(expected())).unwrap_err().key(),
            "intent-open"
        );
        run(&path, &outcome(&intent.id, Outcome::Failed)).unwrap();
        let restored = object(&path)[MEMBER].clone();
        assert_eq!(restored["pending"], json!({"harness": "codex"}));
        assert!(restored.get("off").is_some(), "a failed start leaves off");
        let id = intend(&path, &start());
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let published = object(&path)[MEMBER].clone();
        assert_eq!(published["generation"], json!(4));
        assert!(
            published.get("off").is_none(),
            "a confirmed start clears off"
        );
        // A stop over an open transfer refuses, and a transfer over an open
        // stop refuses.
        fs::write(&path, FLEET).unwrap();
        run(&path, &transfer(expected())).unwrap();
        assert_eq!(run(&path, &stop()).unwrap_err().key(), "intent-open");
        assert_eq!(run(&path, &start()).unwrap_err().key(), "intent-open");
        fs::write(&path, FLEET).unwrap();
        run(&path, &stop()).unwrap();
        assert_eq!(
            run(&path, &transfer(expected())).unwrap_err().key(),
            "intent-open"
        );
    }

    /// A confirmed stop records `off {at, generation}` and
    /// moves nothing else; a failed or unconfirmed one records nothing. A
    /// dead-cause transfer then refuses `controller-off`.
    #[test]
    fn a_confirmed_stop_records_off_and_a_recovery_then_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let before = object(&path)[MEMBER].clone();
        let id = intend(&path, &stop());
        run(&path, &outcome(&id, Outcome::Unconfirmed)).unwrap();
        assert_eq!(object(&path)[MEMBER], before);
        let applied = run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let Report::RecordOutcome(r) = &applied.report else {
            panic!()
        };
        assert_eq!(r.generation, Some(3));
        let after = object(&path)[MEMBER].clone();
        assert_eq!(
            after["off"],
            json!({"at": "2026-01-29T15:20:00Z", "generation": 3})
        );
        let mut expected_keys = keys(before.as_object().unwrap());
        expected_keys.push("off".into());
        assert_eq!(keys(after.as_object().unwrap()), expected_keys);
        let Request::RequestTransfer(mut r) = transfer(expected()) else {
            panic!()
        };
        r.cause = TransferCause::Dead;
        let err = run(&path, &Request::RequestTransfer(r)).unwrap_err();
        assert_eq!(err.key(), "controller-off");
        assert_eq!(object(&path)[MEMBER], after, "nothing written");
        // A failed stop records nothing either.
        fs::write(&path, FLEET).unwrap();
        let id = intend(&path, &stop());
        run(&path, &outcome(&id, Outcome::Failed)).unwrap();
        assert_eq!(object(&path)[MEMBER], before);
    }

    /// The detached job takes the intent's owner lease by
    /// claiming it; a claim of an intent that ended, or whose effect has a
    /// phase, refuses and writes nothing.
    #[test]
    fn claim_intent_moves_the_owner_lease_only_before_the_effect_starts() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        assert_eq!(fleet(&path).intents[0].owner, Some(owner()));
        let job = Env {
            owner: Some(crate::intent::Owner {
                pid: 777,
                start: "ticks:777".into(),
            }),
            ..env()
        };
        let applied = apply_as(&path, &claim(&id), &job, LOCK).unwrap();
        let Report::ClaimIntent(c) = &applied.report else {
            panic!()
        };
        assert_eq!(c.intent.owner.as_ref().unwrap().pid, 777);
        assert_eq!(c.intent.handed_from, Some(owner()));
        assert_eq!(fleet(&path).intents[0].owner.as_ref().unwrap().pid, 777);
        assert_eq!(fleet(&path).intents[0].handed_from, Some(owner()));
        assert_eq!(
            apply_as(&path, &claim("nope"), &job, LOCK)
                .unwrap_err()
                .key(),
            "intent-unknown"
        );
        let unowned = Env {
            owner: None,
            ..env()
        };
        assert_eq!(
            apply_as(&path, &claim(&id), &unowned, LOCK)
                .unwrap_err()
                .key(),
            "owner-unreadable"
        );
        // A phase recorded: the prior owner opened something.
        let opened = crate::intent::OpenedPane {
            host: crate::intent::TerminalHost::Tmux(crate::intent::TmuxOpened {
                pane: "%12".into(),
                server: 41020,
                server_start: 1_769_590_000,
                server_process_start: None,
                socket: "/tmp/tmux-1000/default".into(),
                idle_shell: None,
            }),
            meta: crate::intent::OpeningMeta {
                since_ms: 1,
                session_rows_at_launch: None,
                brief: None,
                session_id: None,
                baseline: Vec::new(),
                home: None,
                home_implicit: false,
                hosted_mail_root: None,
                pi_session_dir: None,
            },
            identity: None,
        };
        run(
            &path,
            &Request::RecordProgress(Box::new(RecordProgress {
                seat_view: None,
                intent_id: id.clone(),
                phase: Some(crate::intent::Phase::WindowOpened { opened }),
                obligations: None,
                while_owner: None,
                notice: None,
            })),
        )
        .unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let err = apply_as(&path, &claim(&id), &job, LOCK).unwrap_err();
        assert!(
            matches!(&err, Error::IntentStarted { id: i } if *i == id),
            "{err:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        run(&path, &outcome(&id, Outcome::Failed)).unwrap();
        assert_eq!(
            apply_as(&path, &claim(&id), &job, LOCK).unwrap_err().key(),
            "intent-complete"
        );
    }

    /// A launcher-side write of a set the record already
    /// holds, under the owner the record names, is accepted as unchanged,
    /// never yielded; the same write naming another owner is yielded to the
    /// recorded owner by name, and nothing lands.
    #[test]
    fn an_unchanged_set_under_the_recorded_owner_is_accepted_not_yielded() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let marker = fleet(&path).intents[0]
            .obligations
            .as_ref()
            .unwrap()
            .standing[0]
            .clone();
        let set = |revision: u64| ObligationRecord {
            standing: vec![
                marker.clone(),
                crate::intent::Held {
                    obligation: crate::intent::Obligation::JobSidecar {
                        record: "/fleet/intents/transfer.job".to_owned(),
                    },
                    role: Some(crate::intent::Role::Job),
                    harness: None,
                },
            ],
            discharged: Vec::new(),
            signalled: true,
            revision,
            ..Default::default()
        };
        let write = |set: ObligationRecord, while_owner: Option<crate::intent::Owner>| {
            Request::RecordProgress(Box::new(RecordProgress {
                seat_view: None,
                intent_id: id.clone(),
                phase: None,
                obligations: Some(set),
                while_owner,
                notice: None,
            }))
        };
        let progress = |applied: Applied| match applied.report {
            Report::RecordProgress(r) => r,
            _ => panic!("a progress report"),
        };
        let first = progress(apply_as(&path, &write(set(0), Some(owner())), &env(), LOCK).unwrap());
        assert_eq!(first.progress, Progress::Recorded);
        let revision = first.intent.obligations.as_ref().unwrap().revision;
        let again =
            progress(apply_as(&path, &write(set(revision), Some(owner())), &env(), LOCK).unwrap());
        assert_eq!(
            again.progress,
            Progress::Unchanged,
            "the same set under the recorded owner is accepted without a write"
        );
        let other = crate::intent::Owner {
            pid: 999,
            start: "ticks:999".into(),
        };
        let yielded =
            progress(apply_as(&path, &write(set(revision), Some(other)), &env(), LOCK).unwrap());
        assert_eq!(
            yielded.progress,
            Progress::Yielded { owner: owner() },
            "a write under another owner is yielded to the recorded owner"
        );
    }

    /// The launcher-side write guard. A record-progress or
    /// a record-outcome that names `while_owner` is a no-op once another
    /// owner holds the intent, so a job that claimed between the launcher's
    /// last read and its write keeps its own set and the launcher's stale
    /// clone never lands.
    #[test]
    fn a_launcher_side_write_yields_to_a_claimant() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let marker = fleet(&path).intents[0]
            .obligations
            .as_ref()
            .unwrap()
            .standing[0]
            .clone();
        // The job claims: the owner moves from the launcher's to the job's.
        let job = Env {
            owner: Some(crate::intent::Owner {
                pid: 777,
                start: "ticks:777".into(),
            }),
            ..env()
        };
        apply_as(&path, &claim(&id), &job, LOCK).unwrap();
        let claimed = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap()
            .obligations
            .clone();
        // The launcher, still naming the intent's original owner, writes a
        // different set and then a failed outcome: both are no-ops.
        let sidecar = || crate::intent::Held {
            obligation: crate::intent::Obligation::JobSidecar {
                record: "/fleet/intents/transfer.job".to_owned(),
            },
            role: Some(crate::intent::Role::Job),
            harness: None,
        };
        let launcher_set = ObligationRecord {
            standing: vec![marker.clone(), sidecar()],
            discharged: Vec::new(),
            signalled: true,
            ..Default::default()
        };
        let progress = Request::RecordProgress(Box::new(RecordProgress {
            seat_view: None,
            intent_id: id.clone(),
            phase: None,
            obligations: Some(launcher_set),
            while_owner: Some(owner()),
            notice: None,
        }));
        apply_as(&path, &progress, &env(), LOCK).unwrap();
        let fail = Request::RecordOutcome(Box::new(RecordOutcome {
            intent_id: id.clone(),
            outcome: Outcome::Failed,
            launch: None,
            session_id: None,
            server_start: None,
            server_socket: None,
            window: None,
            home: None,
            watch: None,
            members: serde_json::Map::new(),
            observation: Some(json!({"note": "job-unclaimed"})),
            while_owner: Some(owner()),
            principal_keys: None,
            notice: None,
            set_revision: None,
        }));
        apply_as(&path, &fail, &env(), LOCK).unwrap();
        let after = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        assert_eq!(
            after.obligations, claimed,
            "the claimant's set stands, the launcher's clone did not land"
        );
        assert!(after.open(), "the launcher's outcome closed nothing");
        assert_eq!(after.owner.as_ref().unwrap().pid, 777);
        // The same writes without the owner guard land when they name the
        // set's current revision, so the guard is what holds the claimant's
        // set; a write naming a revision the record no longer holds is the
        // compare-and-swap's refusal, `set-replaced`.
        let open_progress = |revision: u64| {
            Request::RecordProgress(Box::new(RecordProgress {
                seat_view: None,
                intent_id: id.clone(),
                phase: None,
                obligations: Some(ObligationRecord {
                    standing: vec![marker.clone(), sidecar()],
                    discharged: Vec::new(),
                    signalled: true,
                    revision,
                    ..Default::default()
                }),
                while_owner: None,
                notice: None,
            }))
        };
        let current = claimed.as_ref().map_or(0, |c| c.revision);
        apply_as(&path, &open_progress(current), &env(), LOCK).unwrap();
        let after = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        let landed = after.obligations.unwrap();
        assert_eq!(
            landed.standing,
            vec![marker.clone(), sidecar()],
            "an unguarded write at the current revision lands"
        );
        // A write that replaces the set moves its
        // revision; the same set written again keeps it; one naming the
        // revision before the replacement is refused and lands nothing.
        let replaced_at = landed.revision;
        assert_eq!(
            replaced_at,
            current + 1,
            "the replacement took the next revision"
        );
        let stale = apply_as(&path, &open_progress(current), &env(), LOCK).unwrap_err();
        assert_eq!(stale.key(), "set-replaced", "{stale}");
        assert_eq!(
            fleet(&path).intents[0].obligations.as_ref(),
            Some(&landed),
            "a write at a stale revision lands nothing"
        );
        apply_as(&path, &open_progress(replaced_at), &env(), LOCK).unwrap();
        assert_eq!(
            fleet(&path).intents[0]
                .obligations
                .as_ref()
                .unwrap()
                .revision,
            replaced_at,
            "the same set keeps its revision"
        );
    }

    /// A claim that lands between the launcher-side transition's owner read
    /// and its store is answered with the claimant's state, never
    /// `record-changed`: the production `apply` is run with the claim
    /// committed in that gap; it reads again and yields to the claimant.
    #[test]
    fn a_claim_between_the_owner_read_and_the_store_returns_the_claimant() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let marker = fleet(&path).intents[0]
            .obligations
            .as_ref()
            .unwrap()
            .standing[0]
            .clone();
        let claimant = Env {
            owner: Some(crate::intent::Owner {
                pid: 777,
                start: "ticks:777".into(),
            }),
            ..env()
        };
        let request = Request::RecordProgress(Box::new(RecordProgress {
            seat_view: None,
            intent_id: id.clone(),
            phase: None,
            obligations: Some(ObligationRecord {
                standing: vec![
                    marker,
                    crate::intent::Held {
                        obligation: crate::intent::Obligation::JobSidecar {
                            record: "/fleet/intents/transfer.job".to_owned(),
                        },
                        role: Some(crate::intent::Role::Job),
                        harness: None,
                    },
                ],
                ..Default::default()
            }),
            while_owner: Some(owner()),
            notice: None,
        }));
        let once = std::cell::Cell::new(false);
        let claim_in_the_gap = || {
            if !once.replace(true) {
                apply_as(&path, &claim(&id), &claimant, LOCK).unwrap();
            }
        };
        let applied = interleaved(&path, &request, &env(), LOCK, &claim_in_the_gap)
            .expect("the claimant's state, not record-changed");
        let Report::RecordProgress(r) = &applied.report else {
            panic!("a progress report")
        };
        assert!(
            matches!(r.progress, Progress::Yielded { ref owner } if owner.pid == 777),
            "the launcher's write yielded to the claimant: {:?}",
            r.progress
        );
        assert_eq!(
            r.intent.owner.as_ref().unwrap().pid,
            777,
            "{:?}",
            r.intent.owner
        );
        let stored = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        assert_eq!(stored.owner.as_ref().unwrap().pid, 777);
        assert!(
            stored.obligations.as_ref().is_none_or(|o| !o
                .standing_obligations()
                .any(|o| matches!(o, crate::intent::Obligation::JobSidecar { .. }))),
            "the launcher's set never landed over the claim: {stored:?}"
        );
        assert!(once.get(), "the claim landed in the gap");
    }

    /// The launcher writes the job's sidecar into the intent the instant the
    /// job starts, so the job's first claim store can meet a record that
    /// moved under its read.
    #[test]
    fn a_detached_jobs_claim_survives_a_concurrent_write_to_the_fleet_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let marker = fleet(&path).intents[0]
            .obligations
            .as_ref()
            .unwrap()
            .standing[0]
            .clone();
        let job = Env {
            owner: Some(crate::intent::Owner {
                pid: 777,
                start: "ticks:777".into(),
            }),
            ..env()
        };
        let sidecar = Request::RecordProgress(Box::new(RecordProgress {
            seat_view: None,
            intent_id: id.clone(),
            phase: None,
            obligations: Some(ObligationRecord {
                standing: vec![
                    marker.clone(),
                    crate::intent::Held {
                        obligation: crate::intent::Obligation::JobSidecar {
                            record: "/fleet/intents/transfer.job".to_owned(),
                        },
                        role: Some(crate::intent::Role::Job),
                        harness: None,
                    },
                ],
                ..Default::default()
            }),
            while_owner: Some(owner()),
            notice: None,
        }));
        let once = std::cell::Cell::new(false);
        let sidecar_in_the_gap = || {
            if !once.replace(true) {
                apply_as(&path, &sidecar, &env(), LOCK).unwrap();
            }
        };
        let applied = interleaved(&path, &claim(&id), &job, LOCK, &sidecar_in_the_gap)
            .expect("the claim lands, not record-changed");
        let Report::ClaimIntent(c) = &applied.report else {
            panic!("a claim report")
        };
        assert_eq!(c.intent.owner.as_ref().unwrap().pid, 777, "{:?}", c.intent);
        let stored = fleet(&path)
            .intents
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        assert_eq!(stored.owner.as_ref().unwrap().pid, 777);
        assert_eq!(stored.handed_from, Some(owner()));
        let obligations = stored
            .obligations
            .expect("the claim transitioned the launcher's record");
        assert!(
            obligations.discharged.iter().any(|d| {
                d.by == "claimed"
                    && matches!(d.obligation, crate::intent::Obligation::JobSidecar { .. })
            }),
            "the launcher's sidecar handle is discharged by the claim: {obligations:?}"
        );
        assert!(
            !obligations
                .standing_obligations()
                .any(ObligationRecord::is_job),
            "{obligations:?}"
        );
        assert!(once.get(), "the launcher's write landed in the gap");
    }

    /// The fixture fleet with a predecessor that died once and was
    /// model-checked: both records the successor's record must not carry.
    fn fleet_with_exit_and_model_check() -> String {
        FLEET.replacen(
            "    \"harness_start\": \"ticks:9912345\",\n",
            "    \"harness_start\": \"ticks:9912345\",\n    \"exit\": {\"at\": \"2026-10-24T21:00:00Z\", \"code\": 0},\n    \"model_check\": {\"at\": \"2026-10-24T20:30:00Z\", \"model\": \"claude-opus-5-5\"},\n",
            1,
        )
    }

    /// its identity (nulls where the pending names none), `class` only where
    /// the pending carries one, the next generation, the successor's own
    /// `pane` and `server` from the confirmation (the server as a string),
    /// `server_start` where the confirmation
    /// carries it and null otherwise, `window` and `session_rows` null for
    /// the successor's watch start to fill, and none of the ended session's
    /// `session_id`, `harness_pid`, `harness_start`, `launch_line`,
    /// `model_check`, `exit` or `pending`. Keys keep their place; the expected sequence below is the
    /// fixture's with the dropped keys gone.
    #[test]
    fn a_confirmed_transfer_publishes_the_successor_identity_bound_to_its_own_pane() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let text = fleet_with_exit_and_model_check();
        fs::write(&path, &text).unwrap();
        let before = object(&path)[MEMBER].as_object().unwrap().clone();
        assert!(before.contains_key("exit") && before.contains_key("model_check"));
        let id = intend(&path, &handed(transfer(expected())));
        let applied = run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let Report::RecordOutcome(r) = &applied.report else {
            panic!()
        };
        assert_eq!(r.generation, Some(4));
        let after = object(&path)[MEMBER].as_object().unwrap().clone();
        let published = json!({
            "runtime": "tmux",
            "generation": 4,
            "server": "41020",
            "server_start": null,
            "server_socket": "/tmp/tmux-1000/default",
            "pane": "%12",
            "window": null,
            "session_rows": null,
            "harness": "codex",
            "account": "/a/c2",
            "home": "/a/c2",
            "model": "gpt-5.5-codex",
            "effort": "high",
            "cwd": "/r",
            // The handoff the successor's pending named.
            "handoff": "tmp/handoffs/OVERSEER-HANDOFF.md",
            // The bound session the confirmation carries, as the heal appends
            // it: the predecessor's was dropped above, so the successor's own
            // takes the next place.
            "session_id": "native-1",
            // The runtime launched the successor and read its process
            // identity, so it writes these now, appended after the keys the
            // record holds. `outcome` carries pid 6000.
            "harness_pid": 6000,
            "harness_start": "ticks:6000",
        });
        let published = published.as_object().unwrap();
        assert_eq!(keys(&after), keys(published), "key sequence");
        for (key, value) in published {
            assert_eq!(after.get(key), Some(value), "{key}");
        }
        assert_eq!(&after, published);
        // A known server start is recorded as a number; an unknown start
        // leaves the identity unbound to a server start.
        fs::write(&path, &text).unwrap();
        let id = intend(&path, &handed(transfer(expected())));
        run(
            &path,
            &confirmed_with(&id, Some(identity("%20", 7000)), Some(1_769_600_000)),
        )
        .unwrap();
        let after = object(&path)[MEMBER].as_object().unwrap().clone();
        assert_eq!(after["pane"], Value::from("%20"));
        assert_eq!(after["server"], Value::from("41020"));
        assert_eq!(after["server_start"], Value::from(1_769_600_000_u64));
        let unbound: Vec<String> = keys(published)
            .into_iter()
            .filter(|k| k != "session_id")
            .collect();
        assert_eq!(keys(&after), unbound, "key sequence");
        // A successor whose pending carries a class and a cwd the pending
        // leaves out: `class` is written in place, `cwd` nulled.
        fs::write(&path, &text).unwrap();
        let mut classed = successor();
        classed.class = Some("gpt".into());
        classed.cwd = None;
        classed.handoff = Some("tmp/handoffs/OVERSEER-HANDOFF.md".to_owned());
        let id = intend(
            &path,
            &Request::RequestTransfer(Box::new(RequestTransfer {
                expected: expected(),
                successor: classed,
                brief_file: None,
                session: None,
                cause: TransferCause::Live,
                exclude_account: None,
                handoff_session_id: None,
                recovery: None,
                death: None,
            })),
        );
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let after = object(&path)[MEMBER].as_object().unwrap().clone();
        assert_eq!(after["class"], Value::from("gpt"));
        assert_eq!(after["cwd"], Value::Null);
        let mut with_class = keys(published);
        with_class.insert(
            with_class.iter().position(|k| k == "effort").unwrap(),
            "class".into(),
        );
        assert_eq!(
            keys(&after),
            with_class,
            "class keeps the predecessor's place"
        );
    }

    /// A transfer's confirmation is the successor's identity. One that names
    /// no launch, or a launch without a pane or a server, refuses
    /// `launch-missing` naming the absent member, writes nothing and leaves
    /// the intent open for a confirmation that does.
    #[test]
    fn a_transfer_confirmation_without_the_successor_pane_on_a_server_refuses_launch_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let before = fs::read_to_string(&path).unwrap();
        let rows: [(Option<LaunchIdentity>, &str); 3] = [
            (None, "launch"),
            (
                Some(LaunchIdentity {
                    pane: None,
                    ..identity("%20", 7000)
                }),
                "pane",
            ),
            (
                Some(LaunchIdentity {
                    server: None,
                    ..identity("%20", 7000)
                }),
                "server",
            ),
        ];
        for (launch, field) in rows {
            let err = run(&path, &confirmed_with(&id, launch, None)).unwrap_err();
            assert_eq!(err.key(), "launch-missing", "{field}");
            let Error::LaunchMissing {
                intent,
                field: named,
            } = &err
            else {
                panic!("{err:?}")
            };
            assert_eq!(intent, &id);
            assert_eq!(*named, field);
            assert_eq!(fs::read_to_string(&path).unwrap(), before, "{field}");
        }
        assert!(fleet(&path).intents[0].open(), "the intent waits");
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        assert_eq!(fleet(&path).overseer.unwrap().generation, Some(4));
    }

    /// A confirmed transfer binds the successor's pane and server. When it
    /// records a server start, only that server lifetime owns the binding.
    #[test]
    fn the_confirmed_transfer_record_is_owned_by_the_successor_pane_on_its_server_unstarted_or_at_its_start()
     {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let text = fleet_with_exit_and_model_check();
        // The fixture's predecessor owns its own record, and
        // another pane's or another start's watch start does not: the
        // encoding tells the two apart.
        let predecessor = object(&path)[MEMBER].as_object().unwrap().clone();
        assert!(ol_owns(&predecessor, "41020", "1769590000", "%7"));
        assert!(!ol_owns(&predecessor, "41020", "1769590000", "%20"));
        assert!(!ol_owns(&predecessor, "41020", "1769590001", "%7"));
        // The record with its binding nulled: no pane names the successor,
        // so its watch start discards it.
        let mut nulled = predecessor.clone();
        for key in ["pane", "server", "server_start"] {
            nulled.insert(key.to_owned(), Value::Null);
        }
        assert!(!ol_owns(&nulled, "41020", "1769590000", "%20"));
        // Confirmed without the server start: the record is owned from
        // the successor's pane, at any start the watch reads.
        fs::write(&path, &text).unwrap();
        let id = intend(&path, &transfer(expected()));
        run(
            &path,
            &confirmed_with(&id, Some(identity("%20", 7000)), None),
        )
        .unwrap();
        let after = object(&path)[MEMBER].as_object().unwrap().clone();
        assert!(ol_owns(&after, "41020", "1769590000", "%20"), "{after:?}");
        assert!(ol_owns(&after, "41020", "1769600000", "%20"));
        assert!(
            !ol_owns(&after, "41020", "1769590000", "%7"),
            "not the predecessor's"
        );
        assert!(
            !ol_owns(&after, "41021", "1769590000", "%20"),
            "not another server's"
        );
        // Confirmed with the server start: the record is owned at that start
        // alone, as the register path judges a same-generation record.
        fs::write(&path, &text).unwrap();
        let id = intend(&path, &transfer(expected()));
        run(
            &path,
            &confirmed_with(&id, Some(identity("%20", 7000)), Some(1_769_600_000)),
        )
        .unwrap();
        let after = object(&path)[MEMBER].as_object().unwrap().clone();
        assert!(ol_owns(&after, "41020", "1769600000", "%20"), "{after:?}");
        assert!(
            !ol_owns(&after, "41020", "1769590000", "%20"),
            "another start"
        );
    }

    /// The fixture record's launch fields that a recovery must match.
    fn bound_recovery() -> Recovery {
        Recovery {
            prepared: None,
            herdr: Value::Null,
            runtime: Value::Null,
            server: json!("41020"),
            server_start: json!(1769590000),
            pane: json!("%7"),
            generation: json!(3),
            launch_line: json!(
                "cd /home/u/dev/kendex && CLAUDE_CONFIG_DIR=/home/u/.claude-lanes/a1 claude --model claude-opus-5-5 --effort high"
            ),
            cwd: json!("/home/u/dev/kendex"),
            session_id: json!("0f3d2c1b-9a8e-4d7c-b6a5-443322110000"),
        }
    }

    /// The fixture with a `model_check` that binds a recovery to the
    /// recorded launch and session.
    fn fleet_with_model_check(outcome: &str, session: &str) -> String {
        let identity = json!({
            "server": "41020", "server_start": 1769590000, "pane": "%7", "generation": 3,
            "launch_line": "cd /home/u/dev/kendex && CLAUDE_CONFIG_DIR=/home/u/.claude-lanes/a1 claude --model claude-opus-5-5 --effort high",
            "cwd": "/home/u/dev/kendex", "session_id": "0f3d2c1b-9a8e-4d7c-b6a5-443322110000",
        });
        FLEET.replacen(
            "    \"harness_start\": \"ticks:9912345\",\n",
            &format!(
                "    \"harness_start\": \"ticks:9912345\",\n    \"model_check\": {},\n",
                json!({"outcome": outcome, "session_id": session, "launch_identity": identity})
            ),
            1,
        )
    }

    /// A transfer carrying a recovery binding is admitted only where the
    /// record as it stands still binds it (`recovery_bound`); each
    /// clause that fails refuses `recovery-unbound` with its cause and writes
    /// nothing, the pending untouched and no intent made.
    #[test]
    fn a_recovery_transfer_is_refused_unbound_unless_the_record_still_binds_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let with_recovery = |recovery: Recovery| {
            let Request::RequestTransfer(mut r) = transfer(expected()) else {
                panic!()
            };
            r.recovery = Some(recovery);
            Request::RequestTransfer(r)
        };
        let rows: [(&str, String, Recovery, &str); 5] = [
            (
                "no model check on the record",
                FLEET.to_owned(),
                bound_recovery(),
                "model-check-missing",
            ),
            (
                "the record's launch moved",
                fleet_with_model_check("switched", "0f3d2c1b-9a8e-4d7c-b6a5-443322110000")
                    .replacen("\"pane\": \"%7\"", "\"pane\": \"%9\"", 1),
                bound_recovery(),
                "launch-changed",
            ),
            (
                "the check did not switch",
                fleet_with_model_check("matching", "0f3d2c1b-9a8e-4d7c-b6a5-443322110000"),
                bound_recovery(),
                "model-check-not-switched",
            ),
            (
                "the check is another session's",
                fleet_with_model_check("switched", "another-session"),
                bound_recovery(),
                "model-check-session",
            ),
            (
                "the request names another launch",
                fleet_with_model_check("switched", "0f3d2c1b-9a8e-4d7c-b6a5-443322110000"),
                Recovery {
                    generation: json!(2),
                    ..bound_recovery()
                },
                "launch-changed",
            ),
        ];
        for (name, text, recovery, cause) in rows {
            fs::write(&path, &text).unwrap();
            let err = run(&path, &with_recovery(recovery)).unwrap_err();
            assert!(
                matches!(&err, Error::RecoveryUnbound { cause: c, .. } if *c == cause),
                "{name}: {err:?}"
            );
            assert_eq!(err.key(), "recovery-unbound", "{name}");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                text,
                "{name}: nothing written"
            );
        }
        // Bound: admitted as any transfer, the pending installed.
        let text = fleet_with_model_check("switched", "0f3d2c1b-9a8e-4d7c-b6a5-443322110000");
        fs::write(&path, &text).unwrap();
        let applied = run(&path, &with_recovery(bound_recovery())).unwrap();
        let Report::RequestTransfer(t) = &applied.report else {
            panic!()
        };
        assert!(matches!(&t.effect, Effect::Persisted { .. }));
        assert_eq!(fleet(&path).overseer.unwrap().pending, Some(successor()));
        // A check whose identity is another launch's.
        let other = text.replacen(
            "\"launch_identity\":{\"server\":\"41020\"",
            "\"launch_identity\":{\"server\":\"41021\"",
            1,
        );
        fs::write(&path, &other).unwrap();
        let err = run(&path, &with_recovery(bound_recovery())).unwrap_err();
        assert!(
            matches!(
                &err,
                Error::RecoveryUnbound {
                    cause: "model-check-identity",
                    ..
                }
            ),
            "{err:?}"
        );
    }

    /// A failed or unconfirmed outcome of a transfer or a stop records the
    /// notice it owes with its own write, `owed`, and appends one fleet-log
    /// row under the recorded kind and item in that write; the follow-up
    /// progress write marks the notice with how the send went and appends
    /// nothing; the same mark written again, or a mark on a notice already
    /// sent, changes nothing. A start's outcome carrying a notice records it
    /// the same way; which of its outcomes carries one is the effect's to
    /// say.
    #[test]
    fn a_job_failure_is_announced_in_the_fleet_log_once_per_intent() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let rows_before = fleet(&path).fleet_log.len();
        let id = intend(&path, &transfer(expected()));
        let text = format!(
            "orch-runtime: successor-not-ready op=request-transfer intent={id} outcome=failed"
        );
        let owed = Notice {
            key: "successor-not-ready".to_owned(),
            text: text.clone(),
            to: None,
            owner: crate::intent::NOTICE_OWED.to_owned(),
        };
        let sent = Notice {
            owner: "sent".to_owned(),
            ..owed.clone()
        };
        let marked = |id: &str, notice: &Notice| {
            Request::RecordProgress(Box::new(RecordProgress {
                seat_view: None,
                intent_id: id.to_owned(),
                phase: None,
                obligations: None,
                while_owner: None,
                notice: Some(notice.clone()),
            }))
        };
        // The outcome's own write records the notice owed and the row.
        let Request::RecordOutcome(mut failed) = self::outcome(&id, Outcome::Failed) else {
            panic!()
        };
        failed.observation = Some(json!({"retired": false, "note": "successor-not-ready"}));
        failed.notice = Some(owed.clone());
        let applied = run(&path, &Request::RecordOutcome(failed)).unwrap();
        let Report::RecordOutcome(r) = &applied.report else {
            panic!()
        };
        assert!(r.recorded_now);
        assert_eq!(r.intent.notice, Some(owed.clone()));
        let log = fleet(&path).fleet_log;
        assert_eq!(log.len(), rows_before + 1);
        let row = log.last().unwrap();
        assert_eq!(row["kind"], "close");
        assert_eq!(row["item"], "overseer");
        assert_eq!(row["text"], text);
        assert!(row["at"].is_string());
        assert_eq!(fleet(&path).intents[0].notice, Some(owed.clone()));
        // The send's mark: recorded once, no second row.
        let applied = run(&path, &marked(&id, &sent)).unwrap();
        let Report::RecordProgress(r) = &applied.report else {
            panic!()
        };
        assert_eq!(r.progress, Progress::Recorded);
        assert_eq!(r.intent.notice, Some(sent.clone()));
        assert_eq!(fleet(&path).fleet_log.len(), rows_before + 1);
        assert_eq!(fleet(&path).intents[0].notice, Some(sent.clone()));
        // The same mark again, and a later sender's different mark: nothing
        // recorded anew, the first mark stands.
        let again = run(&path, &marked(&id, &sent)).unwrap();
        let Report::RecordProgress(r) = &again.report else {
            panic!()
        };
        assert_eq!(r.progress, Progress::Unchanged);
        let unsent = Notice {
            owner: "unsent:status=2:refused".to_owned(),
            ..owed.clone()
        };
        let later = run(&path, &marked(&id, &unsent)).unwrap();
        let Report::RecordProgress(r) = &later.report else {
            panic!()
        };
        assert_eq!(r.progress, Progress::Unchanged);
        assert_eq!(fleet(&path).intents[0].notice, Some(sent.clone()));
        assert_eq!(fleet(&path).fleet_log.len(), rows_before + 1);
        // A start's outcome carrying a notice records the row and the notice.
        fs::write(&path, FLEET).unwrap();
        let rows_before = fleet(&path).fleet_log.len();
        let id = intend(&path, &start());
        let Request::RecordOutcome(mut failed) = self::outcome(&id, Outcome::Failed) else {
            panic!()
        };
        failed.notice = Some(owed.clone());
        run(&path, &Request::RecordOutcome(failed)).unwrap();
        assert_eq!(fleet(&path).fleet_log.len(), rows_before + 1);
        assert_eq!(fleet(&path).fleet_log.last().unwrap()["text"], text);
        assert_eq!(fleet(&path).intents[0].notice, Some(owed));
    }

    /// A failed attempt's mark on its account: a sign-in refused before any
    /// window stamps none, a failure of the launched runner stamps one, a
    /// later failure on the account replaces it rather than adding a
    /// second, and a confirmed hand-over drops the member.
    #[test]
    fn a_failed_attempt_stamps_its_account_once_and_a_confirmed_hand_over_drops_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let attempt = |result: Outcome, observation: Value| {
            let id = intend(&path, &transfer(expected()));
            let Request::RecordOutcome(mut r) = outcome(&id, result) else {
                panic!()
            };
            r.observation = Some(observation);
            run(&path, &Request::RecordOutcome(r)).unwrap();
            object(&path)[MEMBER].get("unproved").cloned()
        };
        let account = successor().account.unwrap();
        let marks = |observation: Value| {
            let marked = attempt(Outcome::Failed, observation).unwrap();
            let entries = marked.as_array().unwrap();
            assert_eq!(entries.len(), 1, "{marked}");
            assert!(
                entries[0]["at"]
                    .as_str()
                    .and_then(crate::clock::epoch_secs)
                    .is_some(),
                "{marked}"
            );
            (entries[0]["account"].clone(), entries[0]["note"].clone())
        };
        assert_eq!(
            attempt(
                Outcome::Failed,
                json!({"retired": false, "note": "successor-not-signed-in",
                    "fields": {"account": account, "cause": "no-credential"}})
            ),
            None,
            "a refusal before any window holds nothing"
        );
        assert_eq!(
            attempt(
                Outcome::Failed,
                json!({"retired": false, "note": "brief-unconfirmed", "cause": "answer-unrecorded"})
            ),
            None,
            "a slow model answer proves nothing about the account"
        );
        assert_eq!(
            marks(
                json!({"retired": false, "note": "successor-not-signed-in", "cause": "auth-wall"})
            ),
            (json!(account), json!("successor-not-signed-in"))
        );
        assert_eq!(
            marks(json!({"retired": false, "note": "brief-unconfirmed"})),
            (json!(account), json!("brief-unconfirmed")),
            "replaced"
        );
        assert_eq!(attempt(Outcome::Confirmed, json!({"retired": true})), None);
        fs::write(&path, FLEET).unwrap();
        assert_eq!(
            marks(
                json!({"retired": true, "note": "successor-not-signed-in", "cause": "auth-wall"})
            ),
            (json!(account), json!("successor-not-signed-in")),
            "a terminal auth refusal after retirement holds the account"
        );
    }

    /// An outcome that changes nothing of the record
    /// leaves the file's bytes as they were; a reconcile reading what the
    /// last one read writes nothing.
    #[test]
    fn an_identical_outcome_recorded_again_moves_no_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let id = intend(&path, &transfer(expected()));
        let unconfirmed = || {
            let Request::RecordOutcome(mut r) = outcome(&id, Outcome::Unconfirmed) else {
                panic!()
            };
            r.launch = None;
            r.session_id = None;
            r.observation = Some(json!({"retired": false, "note": "successor-not-ready"}));
            Request::RecordOutcome(r)
        };
        let first = run(&path, &unconfirmed()).unwrap();
        let bytes = fs::read(&path).unwrap();
        let Report::RecordOutcome(r) = &first.report else {
            panic!()
        };
        assert!(r.recorded_now, "the first outcome is recorded");
        let second = run(&path, &unconfirmed()).unwrap();
        let Report::RecordOutcome(r) = &second.report else {
            panic!()
        };
        assert!(!r.recorded_now, "nothing to record");
        assert_eq!(fs::read(&path).unwrap(), bytes, "the bytes stand");
    }

    /// A Pi successor's publication copies the typed Pi fields as the pending
    /// carries them: the harness word, the provider-bearing model, the seat
    /// it spends, Pi's own home and the posture it launched under, so the
    /// next generation's judgement reads the account the succession was
    /// chosen from and its succession carries the posture. The Claude
    /// predecessor's unread permission goes with it.
    #[test]
    fn a_confirmed_pi_transfer_publishes_the_pending_s_provider_bearing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut doc = object(&path);
        doc[MEMBER][super::super::views::PERMISSION_UNREAD] = json!("rows-unrecorded");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut pi = successor();
        pi.harness = Some("pi".into());
        pi.model = Some("pi-claude/claude-fable-5-1".into());
        pi.effort = Some("high".into());
        pi.account = Some("/a/c2".into());
        pi.home = Some("/a/pi-home".into());
        pi.permission = Some(crate::launch::Permission::Native);
        pi.extra_args = vec!["--thinking".into(), "high".into()];
        let id = intend(
            &path,
            &Request::RequestTransfer(Box::new(RequestTransfer {
                expected: expected(),
                successor: pi,
                brief_file: None,
                session: None,
                cause: TransferCause::Live,
                exclude_account: None,
                handoff_session_id: None,
                recovery: None,
                death: None,
            })),
        );
        let pending = fleet(&path).overseer.unwrap().pending.unwrap();
        assert_eq!(pending.permission, Some(crate::launch::Permission::Native));
        assert_eq!(pending.extra_args, vec!["--thinking", "high"]);
        run(&path, &outcome(&id, Outcome::Confirmed)).unwrap();
        let after = object(&path)[MEMBER].clone();
        assert_eq!(after["harness"], json!("pi"));
        assert_eq!(after["model"], json!("pi-claude/claude-fable-5-1"));
        assert_eq!(after["account"], json!("/a/c2"));
        assert_eq!(after["home"], json!("/a/pi-home"));
        assert_eq!(after["effort"], json!("high"));
        assert!(after.get("pending").is_none());
        assert_eq!(after["permission"], json!("native"));
        assert_eq!(after["extra_args"], json!(["--thinking", "high"]));
        assert!(after.get("permission_unread").is_none(), "{after}");
    }
}
