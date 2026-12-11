//! Who a session with no lane item is at its turn end. The role decides the
//! marks a session meets and the hand-over it is told; the fleet record's
//! binding decides the facts the watch reads of it, so a session carries
//! both: a managed Jarvis session the record binds as its home's overseer
//! is judged as Jarvis and still keeps the binding's duties.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use agent_runtime::controller::heal::{self, Heal, HerdrHeal};
use agent_runtime::controller::status::{self, CallerKey};
use agent_runtime::effects::{self, CallerHost};
use agent_runtime::host;
use agent_runtime::journal::Env;
use agent_runtime::record::{self, Locking};
use agent_runtime::rows;
use serde_json::Value;

use super::answer::{self, Harness, Said};
use super::identity::Lane;
use super::marks;
use super::payload::{Caller, Payload};
use super::{Arm, Flow, Turn, Vars};
use crate::ops::store::{self, Write};
use crate::settings::Settings;

/// The caller's session as every record keys it: the tmux server answering
/// the socket `$TMUX` names, its start, and the pane the caller sits on.
#[derive(Debug, Clone)]
pub(super) struct TmuxKey {
    pub socket: PathBuf,
    pub server: u32,
    pub start: u64,
    pub pane: String,
}

#[derive(Debug, Clone)]
pub(super) enum Identity {
    Tmux(TmuxKey),
    Herdr(host::HerdrController),
}

impl Identity {
    pub fn record_key(&self) -> String {
        match self {
            Self::Tmux(key) => key.record_key(),
            Self::Herdr(key) => rows::herdr_controller_key(key),
        }
    }

    pub fn tmux_pane(&self) -> Option<&str> {
        match self {
            Self::Tmux(key) => Some(&key.pane),
            Self::Herdr(_) => None,
        }
    }
}

impl TmuxKey {
    pub fn record_key(&self) -> String {
        crate::marker::pane_key(self.server, &self.pane)
    }
}

/// What a session with no lane item is.
#[allow(
    dead_code,
    reason = "read by the controllers' turn ends and Copilot usage"
)]
#[derive(Debug, Clone, Default)]
pub(super) struct Role {
    pub identity: Option<Identity>,
    /// The managed launch's terminal as `AGENT_RUNTIME_TERMINAL` names it,
    /// its core id with its local address: two cores can hand out the same
    /// address, so its rows and its binding are matched by both.
    pub managed_herdr: Option<host::HerdrTerminal>,
    /// The caller's local address where its terminal's own socket is
    /// reachable for a live proof. A session started by hand has no other
    /// key: its core is the one that socket's `hello` names.
    pub(super) herdr_address: Option<host::HerdrAddress>,
    /// The managed launch's marker reached this hook, whichever selector
    /// keys its rows: a live terminal selector beside it keeps the
    /// launch's standing for the controller roles.
    pub(super) managed_launch: bool,
    /// Why no key was made for the pane `TMUX_PANE` names: the server
    /// `$TMUX` names did not answer.
    pub unkeyed: Option<String>,
    pub kind: Kind,
    pub binding: Binding,
}

/// Who the session is: the marks and the hand-over follow it.
#[allow(
    dead_code,
    reason = "read by the controllers' turn ends and Copilot usage"
)]
#[derive(Debug, Clone, Default)]
pub(super) enum Kind {
    #[default]
    None,
    /// The fleet record binds this session at a repository's root.
    Overseer,
    Jarvis(Jarvis),
}

/// What the fleet record binds: the watch's facts follow it.
#[allow(dead_code, reason = "read by the controllers' turn ends")]
#[derive(Debug, Clone, Default)]
pub(super) enum Binding {
    #[default]
    None,
    Unreadable {
        source: &'static str,
        cause: String,
    },
    /// The record names this session's pane on its server and its native
    /// identity admits this session.
    Bound(Controller),
    /// The record names this session's native identity on another pane:
    /// the controller the record lost.
    Lost(Controller),
}

/// The fleet record's controller as this session read it.
#[allow(dead_code, reason = "read by the controllers' turn ends")]
#[derive(Debug, Clone)]
pub(super) struct Controller {
    pub fleet: PathBuf,
    /// The controller member, as healed where the heal wrote.
    pub recorded: Value,
    /// The launch home: the recorded one, else the caller's own.
    pub home: String,
}

/// A managed Jarvis session: the bound controller whose record names the
/// Jarvis seat, its home the record's working directory.
#[allow(dead_code, reason = "read by the controllers' turn ends")]
#[derive(Debug, Clone)]
pub(super) struct Jarvis {
    pub home: PathBuf,
    pub account_home: String,
}

/// The caller's key, for a session with no lane item: a lane's item
/// already names it, and no record keys a lane by its pane. Where a session
/// in tmux has no pane named, its lead's row, turn end, tool call, context
/// reading or automatic compaction recovers the pane the fleet record binds
/// to its native session. A session it names on no pane is unjudged:
/// a context reading or a compaction is refused, and any other event tells
/// it once, the told file under the home's cache keeping it from being
/// told again; a later recovery judges it again.
pub(super) fn session_pane(turn: &mut Turn, vars: &Vars, lane: &Lane, payload: &Payload) -> Flow {
    if lane.item.is_some() {
        return Ok(());
    }
    let herdr_selected = vars.herdr_terminal || vars.managed_herdr.is_some();
    let caller = if herdr_selected {
        effects::caller_host()
    } else {
        Ok(None)
    };
    let herdr_address = match caller {
        Ok(Some(CallerHost::Tmux { server, pane })) => {
            turn.role = Rc::new(Role {
                identity: Some(Identity::Tmux(TmuxKey {
                    socket: server.socket,
                    server: server.pid,
                    start: server.start,
                    pane,
                })),
                ..Role::default()
            });
            return Ok(());
        }
        Ok(Some(CallerHost::ManagedHerdr {
            row_address,
            terminal,
        })) => {
            let (managed_herdr, unkeyed) = match host::HerdrTerminal::named(&row_address) {
                Ok(key) => (Some(key), None),
                Err(error) => (None, Some(error.key().to_owned())),
            };
            turn.role = Rc::new(Role {
                managed_herdr,
                herdr_address: terminal.filter(|_| !matches!(turn.arm, Some(Arm::Row { .. }))),
                managed_launch: true,
                unkeyed,
                ..Role::default()
            });
            return Ok(());
        }
        Ok(Some(CallerHost::Herdr {
            address,
            tmux_unreadable,
        })) if turn.caller != Caller::Subagent => Some((address, tmux_unreadable)),
        Ok(Some(CallerHost::Herdr { .. }) | None) => None,
        Err(cause) => {
            let cause = cause.to_string();
            turn.role = Rc::new(Role {
                binding: selector_failure(turn, "terminal", |turn| {
                    exclude_controller(turn, vars, lane, payload, "terminal", &cause)
                }),
                unkeyed: Some(cause),
                ..Role::default()
            });
            return Ok(());
        }
    };
    let recovers = match &turn.arm {
        Some(Arm::Row { .. } | Arm::Stop | Arm::Deliver | Arm::Halt | Arm::Usage) => true,
        Some(Arm::Compact) => payload.trigger == "auto",
        _ => false,
    };
    let tmux_pane = if herdr_selected {
        None
    } else {
        vars.tmux_pane.as_deref()
    };
    let mut role = Role::default();
    let key = match tmux_pane {
        Some(pane) => match key_on(vars, pane) {
            Ok(key) => key,
            Err(cause) => {
                role.unkeyed = Some(format!("pane=unkeyed tmux_pane={pane}"));
                role.binding = selector_failure(turn, "tmux", |turn| {
                    exclude_controller(turn, vars, lane, payload, "tmux", &cause)
                });
                None
            }
        },
        None if herdr_address.is_none()
            && vars.tmux_socket.is_some()
            && recovers
            && turn.caller != Caller::Subagent =>
        {
            match recovered(turn, vars, lane, payload) {
                Ok(Some(key)) => Some(key),
                Ok(None) if turn.arm == Some(Arm::Halt) => None,
                Err(cause) => {
                    role.binding = selector_failure(turn, "tmux", |_| Err(cause.clone()));
                    role.unkeyed = Some(cause);
                    None
                }
                Ok(None) => {
                    return unjudged(
                        turn,
                        vars,
                        lane,
                        payload,
                        "no controller record binds this native session to a live pane",
                    );
                }
            }
        }
        None => None,
    };
    role.identity = key.map(Identity::Tmux);
    if let Some((address, tmux_unreadable)) = herdr_address {
        role.unkeyed = tmux_unreadable.map(|error| error.to_string());
        if matches!(turn.arm, Some(Arm::Row { .. })) {
            let answer =
                marks::marks_settings(turn, &lane.root, vars.private_env).and_then(|settings| {
                    prove_herdr(turn, &settings, address, None).map_err(|error| error.to_string())
                });
            match answer {
                Ok(binding) => role.identity = Some(Identity::Herdr(binding)),
                Err(cause) => {
                    role.unkeyed.get_or_insert(cause);
                }
            }
        } else {
            role.herdr_address = Some(address);
        }
    }
    turn.role = Rc::new(role);
    Ok(())
}

/// Only a successful read excluding the caller clears a selector failure.
/// Explicit rows report the failure as an advisory through `unkeyed`.
fn selector_failure(
    turn: &mut Turn,
    source: &'static str,
    exclusion: impl FnOnce(&mut Turn) -> Result<(), String>,
) -> Binding {
    if turn.caller == Caller::Subagent || matches!(turn.arm, Some(Arm::Row { .. })) {
        return Binding::None;
    }
    match exclusion(turn) {
        Ok(()) => Binding::None,
        Err(cause) => unreadable(source, cause),
    }
}

/// A valid fleet read can rule out a controller after a terminal selector
/// fails. The read alone cannot prove a live binding.
fn exclude_controller(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    payload: &Payload,
    source: &'static str,
    cause: &str,
) -> Result<(), String> {
    let settings = marks::marks_settings(turn, &lane.root, vars.private_env)?;
    let fleet = record::fleet_path(&settings.state_dir);
    let Some(doc) = store::read_if_standing(&fleet).map_err(|error| error.to_string())? else {
        return Ok(());
    };
    let controller = record::field::<serde_json::Map<String, Value>>(
        &fleet,
        &doc,
        agent_runtime::controller::MEMBER,
    )
    .map_err(|error| error.to_string())?;
    let Some(controller) = controller else {
        return Ok(());
    };
    let member = Value::Object(controller);
    let candidate = if member["herdr"].is_object() {
        source == "terminal"
    } else {
        (member["server"].is_string() || member["server"].is_number())
            && member["pane"]
                .as_str()
                .is_some_and(|pane| vars.tmux_pane.as_deref().is_none_or(|named| pane == named))
            && member["server_socket"]
                .as_str()
                .is_none_or(|socket| vars.tmux_socket.as_deref() == Some(Path::new(socket)))
    };
    if candidate
        && member["off"].is_null()
        && heal::native_match(
            &member,
            marks::harness_word(turn.harness),
            &caller_home(turn.harness, vars),
            &payload.session,
        )
    {
        return Err(cause.to_owned());
    }
    Ok(())
}

/// The pane a session that lost `TMUX_PANE` sits on, on the server
/// `$TMUX`'s socket answers: the fleet record's controller pane where the
/// record names this native session and, read again with that pane as the
/// caller's, binds it there. `Err` with why none was recovered.
fn recovered(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    payload: &Payload,
) -> Result<Option<TmuxKey>, String> {
    let settings = marks::marks_settings(turn, &lane.root, vars.private_env)?;
    controller_pane(turn, vars, &settings, payload)
}

/// Check the recorded native session and terminal type before probing
/// liveness. Then verify that the recovered pane belongs to the caller's
/// tmux server and the controller binding admits this session.
fn controller_pane(
    turn: &Turn,
    vars: &Vars,
    settings: &Settings,
    payload: &Payload,
) -> Result<Option<TmuxKey>, String> {
    let fleet = record::fleet_path(&settings.state_dir);
    let Some(pane) =
        status::tmux_pane(&fleet, &payload.session).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(key) = key_on(vars, &pane)? else {
        return Ok(None);
    };
    let server = key.server.to_string();
    let home = caller_home(turn.harness, vars);
    let caller = CallerKey {
        server: &server,
        socket: Some(&key.socket),
        pane: &key.pane,
        harness: marks::harness_word(turn.harness),
        home: &home,
        session: &payload.session,
    };
    let Some(answer) = status::tmux_status(&fleet, &settings.engine, &caller)
        .map_err(|e| e.to_string())?
        .and_then(|read| read.caller)
    else {
        return Ok(None);
    };
    let held = matches!(
        answer.binding,
        status::Binding::Bound | status::Binding::Unstarted
    );
    Ok((held && answer.native_match).then_some(key))
}

/// The answer for a session in tmux that names no pane and recovered none:
/// a context reading or a compaction is refused; any other event is told
/// once, through the harness's visible warning on Claude Code and Codex and
/// as context on any other, and the told file under the home's cache is
/// written, so a later event passes on.
fn unjudged(turn: &mut Turn, vars: &Vars, lane: &Lane, payload: &Payload, cause: &str) -> Flow {
    if matches!(turn.arm, Some(Arm::Usage | Arm::Compact)) {
        return Err(turn.refuse(Said::SessionUnjudged, cause));
    }
    let session = if payload.session.is_empty() {
        "unknown"
    } else {
        &payload.session
    };
    let home = if vars.home.is_empty() {
        lane.root.clone()
    } else {
        PathBuf::from(&vars.home)
    };
    let told = home
        .join(".cache/lane-mail/unjudged")
        .join(format!("{}-{session}", marks::harness_word(turn.harness)));
    if std::fs::metadata(&told).is_ok_and(|meta| meta.is_file()) {
        return Ok(());
    }
    let notice = Said::SessionUnjudged.text(cause);
    let stdout = match turn.harness {
        Harness::Claude | Harness::Codex => {
            format!("{}\n", serde_json::json!({ "systemMessage": notice }))
        }
        Harness::Copilot | Harness::Pi | Harness::Unlisted => {
            let event = turn.arm.as_ref().and_then(Arm::context_event);
            answer::context(turn.harness, event.unwrap_or_default(), &notice, None)
        }
    };
    if let Err(e) = told_once(&told) {
        turn.note(&Said::SessionUnjudgedCache(told), &e.to_string());
    }
    Err(turn.said(&stdout))
}

/// The empty file that records a session told it is unjudged.
#[allow(
    clippy::disallowed_methods,
    reason = "the unjudged notice's told file, its one writer: the user's cache, outside every source tree and every workflow record"
)]
fn told_once(told: &Path) -> std::io::Result<()> {
    if let Some(dir) = told.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(told, "")
}

/// The caller's own key, `<server pid> <pane>`, which every record a lane's
/// session writes carries, so the review admission tells this session's
/// record from a predecessor's at another pane; `None` outside tmux or where
/// the server does not answer.
pub(super) fn pane_key(vars: &Vars) -> Option<String> {
    let key = key_on(vars, vars.tmux_pane.as_deref()?).ok()??;
    Some(key.record_key())
}

/// The key of `pane` on the server `$TMUX`'s socket names. With a socket
/// selector present, return the server read's error to the caller.
#[allow(
    clippy::disallowed_methods,
    reason = "the turn end's one read of the caller's own server: the pid and start its pane is keyed on, never an effect on it"
)]
fn key_on(vars: &Vars, pane: &str) -> Result<Option<TmuxKey>, String> {
    let Some(socket) = &vars.tmux_socket else {
        return Ok(None);
    };
    let server = host::server(socket).map_err(|e| e.to_string())?;
    Ok(Some(TmuxKey {
        socket: server.socket,
        server: server.pid,
        start: server.start,
        pane: pane.to_owned(),
    }))
}

/// The role, read once for every place after the row arm, for the lead of
/// a session with no lane item that sits on a keyed pane. The fleet record
/// is read through the controller's own status read; a missing record
/// binds nothing, and an unavailable settings or status read is reported
/// with its cause. Who the session is comes after: at a turn end or a
/// context reading, the bound controller whose record names the Jarvis
/// seat is Jarvis; else the controller the record binds at a repository's
/// root is the overseer; else the session is no controller.
pub(super) fn read(turn: &mut Turn, vars: &Vars, lane: &Lane, payload: &Payload) {
    if lane.item.is_some() || turn.caller == Caller::Subagent {
        return;
    }
    let mut role = Rc::unwrap_or_clone(std::mem::take(&mut turn.role));
    if role.herdr_address.is_some() || role.managed_herdr.is_some() {
        match read_herdr(turn, vars, lane, payload, &mut role) {
            Ok(()) => {}
            Err(binding) => role.binding = binding,
        }
    } else if let Some(Identity::Tmux(key)) = &role.identity {
        role.binding = match marks::marks_settings(turn, &lane.root, vars.private_env) {
            Ok(settings) => controller(turn, vars, &settings, payload, key),
            Err(cause) => unreadable("settings", cause),
        };
    }
    if let Binding::Unreadable { source, cause } = &role.binding
        && !matches!(
            turn.arm,
            Some(Arm::Usage | Arm::Compact | Arm::Halt | Arm::Deliver)
        )
    {
        turn.note(&Said::ControllerUnjudged(source), cause);
    }
    role.kind = match (&role.identity, &role.binding, &lane.common) {
        (Some(Identity::Tmux(_)), Binding::Bound(bound), _)
            if jarvis_seat(turn, payload, bound) =>
        {
            Kind::Jarvis(Jarvis {
                home: PathBuf::from(bound.recorded["cwd"].as_str().unwrap_or_default()),
                account_home: bound.home.clone(),
            })
        }
        (Some(Identity::Tmux(_)), Binding::Bound(_), Some(_)) => Kind::Overseer,
        (Some(Identity::Herdr(_)), Binding::Bound(bound), _)
            if role.managed_launch && jarvis_seat(turn, payload, bound) =>
        {
            Kind::Jarvis(Jarvis {
                home: PathBuf::from(bound.recorded["cwd"].as_str().unwrap_or_default()),
                account_home: bound.home.clone(),
            })
        }
        (Some(Identity::Herdr(_)), Binding::Bound(bound), Some(_))
            if (turn.harness == Harness::Copilot || role.managed_launch)
                && bound.recorded["seat"].as_str() != Some(JARVIS_SEAT) =>
        {
            Kind::Overseer
        }
        _ => Kind::None,
    };
    turn.role = Rc::new(role);
}

fn unreadable(source: &'static str, cause: impl Into<String>) -> Binding {
    Binding::Unreadable {
        source,
        cause: cause.into(),
    }
}

fn prove_herdr(
    turn: &Turn,
    settings: &Settings,
    address: host::HerdrAddress,
    expected: Option<&host::HerdrController>,
) -> agent_runtime::Result<host::HerdrController> {
    let harness = agent_runtime::Harness::parse(marks::harness_word(turn.harness));
    let read = if turn.arm == Some(Arm::Deliver) {
        effects::herdr_tool_caller
    } else {
        effects::herdr_caller
    };
    read(&settings.engine, harness, address, expected).map(|(_, binding)| binding)
}

fn read_herdr(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    payload: &Payload,
    role: &mut Role,
) -> Result<(), Binding> {
    let settings = marks::marks_settings(turn, &lane.root, vars.private_env)
        .map_err(|cause| unreadable("settings", cause))?;
    let fleet = record::fleet_path(&settings.state_dir);
    let recorded =
        status::herdr_record(&fleet).map_err(|error| unreadable("status", error.to_string()))?;
    let harness = marks::harness_word(turn.harness);
    let home = caller_home(turn.harness, vars);
    let address = role.herdr_address.clone();
    let managed = role
        .managed_herdr
        .as_ref()
        .map(host::HerdrTerminal::local_name);
    let bound = recorded.filter(|(member, binding)| {
        let candidate = match (&managed, &address) {
            (Some(key), _) => binding.terminal.local_name() == *key,
            (None, Some(address)) => binding.terminal.address == *address,
            (None, None) => false,
        };
        candidate && heal::native_match(member, harness, &home, &payload.session)
    });
    let Some((mut member, expected)) = bound else {
        unbound_stop(turn, &settings, address, role);
        return Ok(());
    };
    let needs_heal = member["session_id"].as_str().is_none_or(str::is_empty)
        || member["home"].as_str().is_none_or(str::is_empty) && !home.is_empty();
    let binding = if let Some(live) = &address {
        match prove_herdr(turn, &settings, live.clone(), Some(&expected)) {
            Ok(binding) => binding,
            // A session started by hand names its address alone, and the
            // `hello` on its own socket answered another core than the
            // record's: the record binds another core's terminal that
            // holds the same address.
            Err(error) if managed.is_none() && error.key() == "hc-core-mismatch" => {
                unbound_stop(turn, &settings, address, role);
                return Ok(());
            }
            Err(error) => return Err(unreadable("herdr", error.to_string())),
        }
    } else {
        // The guarded launch carries its binding into confined hooks whose
        // process ancestry is readable even when the core socket is outside the sandbox.
        if !matches!(turn.arm, Some(Arm::Stop | Arm::ModelSwitch))
            || turn.harness == Harness::Copilot
            || member["session_id"].as_str() != Some(payload.session.as_str())
        {
            return Ok(());
        }
        if !status::proves_herdr_hook(&expected, &settings.engine)
            .map_err(|error| unreadable("herdr", error.to_string()))?
        {
            return Ok(());
        }
        expected
    };
    if needs_heal && address.is_some() && turn.arm != Some(Arm::Halt) {
        let write = Write::HealHerdr(HerdrHeal {
            terminal: binding.clone(),
            harness: harness.to_owned(),
            home: home.clone(),
            session: payload.session.clone(),
        });
        let env = Env::system().map_err(|error| unreadable("heal", error.to_string()))?;
        let healed = store::run_write(&fleet, Locking::FLOCK, &settings.store, &env, &write)
            .map_err(|error| unreadable("heal", error.to_string()))?;
        member = healed["controller"].clone();
    }
    let home = member["home"]
        .as_str()
        .filter(|word| !word.is_empty())
        .map_or(home, str::to_owned);
    role.binding = Binding::Bound(Controller {
        fleet,
        recorded: member,
        home,
    });
    role.identity = Some(Identity::Herdr(binding));
    Ok(())
}

/// A turn end or prompt the record binds no controller to: a caller whose
/// terminal socket is reachable is proven on it, so its rows are keyed by
/// that proof. A prompt is proven too, since a session started by hand
/// states its mode on its first prompt, before any record binds it, and an
/// adoption reads that mode from the row the proof keys.
fn unbound_stop(
    turn: &Turn,
    settings: &Settings,
    address: Option<host::HerdrAddress>,
    role: &mut Role,
) {
    if let Some(address) = address
        && matches!(turn.arm, Some(Arm::Stop | Arm::Prompt))
    {
        match prove_herdr(turn, settings, address, None) {
            Ok(binding) => role.identity = Some(Identity::Herdr(binding)),
            Err(cause) => role.unkeyed = Some(cause.to_string()),
        }
    }
}

/// Whether the bound controller is the Jarvis seat, read at a turn end or a
/// context reading: its record names the seat its start named, which every
/// hand-over keeps.
fn jarvis_seat(turn: &Turn, payload: &Payload, bound: &Controller) -> bool {
    matches!(turn.arm, Some(Arm::Stop | Arm::Usage))
        && !payload.session.is_empty()
        && bound.recorded["seat"].as_str() == Some(JARVIS_SEAT)
}

/// The seat word a Jarvis start names on its controller record.
const JARVIS_SEAT: &str = "jarvis";

/// What the fleet record at this root binds of the caller: its controller
/// where the record names the caller's pane on its server's start, or on no
/// start, and its native identity admits the caller's session, healed of
/// what it lacks; the controller the record lost where it names the
/// caller's native identity on another pane. A native mismatch on the
/// caller's own pane is told, since the remedy is this session's to run; on
/// another pane it is silent, since the remedy is that pane's.
fn controller(
    turn: &mut Turn,
    vars: &Vars,
    settings: &Settings,
    payload: &Payload,
    key: &TmuxKey,
) -> Binding {
    let fleet = record::fleet_path(&settings.state_dir);
    let harness = marks::harness_word(turn.harness);
    let home = caller_home(turn.harness, vars);
    let server = key.server.to_string();
    let caller = CallerKey {
        server: &server,
        socket: Some(&key.socket),
        pane: &key.pane,
        harness,
        home: &home,
        session: &payload.session,
    };
    let read = match status::tmux_status(&fleet, &settings.engine, &caller) {
        Ok(Some(read)) => read,
        Ok(None) => return Binding::None,
        Err(cause) => {
            return Binding::Unreadable {
                source: "status",
                cause: cause.to_string(),
            };
        }
    };
    let (Some(recorded), Some(answer)) = (read.recorded, read.caller) else {
        return Binding::None;
    };
    let word = |field: &str| match &recorded[field] {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    };
    let held = matches!(
        answer.binding,
        status::Binding::Bound | status::Binding::Unstarted
    );
    if !answer.native_match {
        if held {
            let none = |text: String| {
                if text.is_empty() {
                    "none".to_owned()
                } else {
                    text
                }
            };
            let unbound = Said::SessionUnbound {
                session: none(payload.session.clone()),
                harness: none(word("harness")),
                home: none(word("home")),
            };
            turn.note(&unbound, "");
        }
        return Binding::None;
    }
    let recorded_home = word("home");
    let controller = |recorded: Value| Controller {
        fleet: fleet.clone(),
        recorded,
        home: if recorded_home.is_empty() {
            home.clone()
        } else {
            recorded_home.clone()
        },
    };
    if !held {
        if answer.binding == status::Binding::Other && !word("session_id").is_empty() {
            return Binding::Lost(controller(recorded));
        }
        return Binding::None;
    }
    let lacks = answer.binding != status::Binding::Bound
        || (word("harness").is_empty() && !harness.is_empty())
        || word("session_id").is_empty()
        || (recorded_home.is_empty() && transcript_home(turn.harness));
    if !lacks || turn.arm == Some(Arm::Halt) {
        return Binding::Bound(controller(recorded));
    }
    let heal = Heal {
        server,
        pane: key.pane.clone(),
        start: key.start.to_string(),
        harness: harness.to_owned(),
        home: home.clone(),
        session: payload.session.clone(),
    };
    let written = Env::system().map_err(crate::Error::from).and_then(|env| {
        store::run_write(
            &fleet,
            Locking::FLOCK,
            &settings.store,
            &env,
            &Write::Heal(heal),
        )
    });
    match written {
        Ok(healed) => Binding::Bound(controller(healed["controller"].clone())),
        Err(e) if matches!(turn.arm, Some(Arm::Usage | Arm::Compact)) => {
            unreadable("heal", e.to_string())
        }
        Err(e) => {
            turn.note(&Said::RecordUnhealed(key.record_key()), &e.to_string());
            Binding::None
        }
    }
}

/// Whether a session of `harness` has a transcript bound to its launch
/// home, so a record naming no home lacks one.
fn transcript_home(harness: Harness) -> bool {
    matches!(harness, Harness::Claude | Harness::Codex | Harness::Copilot)
}

fn caller_home(harness: Harness, vars: &Vars) -> String {
    agent_runtime::harness::Harness::parse(marks::harness_word(harness))
        .map(|native| {
            super::model::harness_home(native, vars)
                .display()
                .to_string()
        })
        .unwrap_or_default()
}
