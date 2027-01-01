//! The handle's host methods: every read, signal and close of a process, a
//! pane, a window or a session store, and the controller's terminal proof.
//! A read that settles a recorded handle discharges it by that read; an
//! acting method takes a [`Standing`] token, writes `signalled` before it
//! acts and discharges the token's key by its own answer.

use crate::accounts::wall::canon;
use crate::controller::{Overseer, views};
use crate::record::Locking;
use crate::settings::EngineSettings;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::harness::Harness;
use crate::host;
use crate::launch::Permission;
use crate::observe::{self, ProcessReading, State};
use crate::process::{self, Identity, Stop};
use crate::reading::Reading;
use crate::session;
use serde_json::{Value, json};

use super::obligations::{
    Discharge, JobHandle, Obligations, PaneEnd, PaneRef, ProcessEnd, SidecarRead, Standing,
};
use super::prepare::Kept;
use super::{
    Close, Operation, POLL, Pane, Run, Server, Target, fleet_view, overseer_target_of, pid_value,
    predecessor_identity,
};
use crate::controller::{AdoptController, AdoptionHostRead, AdoptionRead, ControllerAdopted};
use crate::error::{Error, Result};
use crate::intent::Intent;
use crate::intent::{
    BoundSession, HerdrOpened, MixedReach, Obligation, OpenedPane, Phase, Role, TerminalHost,
    TmuxEndpoint, TmuxTransfer, TransferAbort, TransferExecution, TransferStop,
};

#[derive(Clone)]
pub(crate) enum Runner {
    Tmux(Pane),
    Herdr(HerdrOpened),
}

impl Runner {
    pub(crate) fn tmux(&self) -> Option<&Pane> {
        match self {
            Self::Tmux(pane) => Some(pane),
            Self::Herdr(_) => None,
        }
    }

    pub(super) fn capture(&self) -> Result<String> {
        match self {
            Self::Tmux(pane) => host::capture(pane),
            Self::Herdr(herdr) => herdr.terminal.capture(),
        }
    }

    pub(super) fn press_key(
        &self,
        identity: Option<&Identity>,
        key: host::ControllerKey,
    ) -> Result<()> {
        match self {
            Self::Tmux(pane) => host::send_key(
                pane,
                match key {
                    host::ControllerKey::Enter => "Enter",
                    host::ControllerKey::Escape => "Escape",
                },
            ),
            Self::Herdr(herdr) => herdr.terminal.press_attempt(
                &herdr.original,
                identity.ok_or_else(|| Error::refused("hc-foreground-not-standing", &[]))?,
                &herdr.attempt,
                key,
            ),
        }
    }
}

/// The job record of the tmux server a fleet start made, beside the fleet
/// state: the server's lifetime owner.
pub const SERVER_RECORD: &str = "tmux-server.runner";

/// The stderr of the tmux server a fleet start made, beside its record: the
/// one place a server that exits at once says why, which the unit's journal
/// or a detached group would otherwise keep from the start's refusal.
pub const SERVER_ERR: &str = "tmux-server.err";

/// What a recorded pane reads as on its own server: present as `P` (the
/// pane, or the standing token for it), gone with the cause (the pane by
/// exact id, or its server gone or replaced with every pane it held), or
/// unobservable with the cause (an unanswering socket whose server process
/// still runs, or a failed read).
pub enum Observed<P> {
    Unobservable { cause: &'static str },
    Gone { cause: &'static str },
    Present(P),
}

/// What closing a recorded window established; the close discharged the
/// recorded pane where it answered.
pub enum WindowClose {
    /// The set holds no addressable pane.
    Unrecorded,
    /// The pane read gone by exact id, or its server gone or replaced.
    Gone {
        cause: &'static str,
    },
    /// The host did not answer for the pane: the window may still stand.
    Unobservable {
        cause: &'static str,
    },
    Window(Close),
    Preserved,
    /// The recorded Herdr predecessor ended. Its retained terminal may still stand.
    Herdr {
        disposition: &'static str,
    },
}

/// How a retired tmux pane is closed. A mixed transfer's tmux pane, the
/// tmux predecessor's or the tmux successor's, closes only once dead, by
/// one conditional command on its server, so a running pane is preserved;
/// a tmux transfer closes the pane alone; any other operation its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneRetirement {
    DeadOnly,
    Pane,
    Window,
}

impl WindowClose {
    pub(crate) fn unreadable_cause(&self) -> Option<&str> {
        match self {
            WindowClose::Unobservable { cause } => Some(cause),
            WindowClose::Window(Close::Unreadable { cause }) => Some(cause),
            _ => None,
        }
    }

    pub fn word(&self) -> String {
        match self {
            WindowClose::Unrecorded => "unrecorded".to_owned(),
            WindowClose::Gone { cause } => (*cause).to_owned(),
            WindowClose::Unobservable { cause } => format!("unreadable:{cause}"),
            WindowClose::Herdr { disposition } => (*disposition).to_owned(),
            WindowClose::Window(Close::Closed) => "closed".to_owned(),
            WindowClose::Window(Close::AlreadyGone) => "gone".to_owned(),
            WindowClose::Window(Close::Unreadable { cause }) => format!("unreadable:{cause}"),
            WindowClose::Preserved => "preserved".to_owned(),
        }
    }
}

/// A stop's answer, carrying the identity [`Operation::stop_process`] acted
/// on: the one evidence [`Operation::release_retirement`] takes, so a caller
/// supplies no stop answer of its own.
#[must_use]
#[derive(Debug)]
pub struct Stopped {
    identity: Identity,
    answer: Stop,
}

impl Stopped {
    pub fn answer(&self) -> &Stop {
        &self.answer
    }
}

/// Evidence this module's own reader produced, handed on as a token: an
/// identity this handle read and wrote into the set before returning it,
/// what [`Operation::record_identity`] and [`Operation::publish`] take; or
/// the adoption's pane read, what the adoption's one store write takes.
/// Constructible here alone, so a transition that takes one takes no
/// caller-supplied evidence.
pub struct Recorded<T> {
    value: T,
}

impl Recorded<Identity> {
    pub fn identity(&self) -> &Identity {
        &self.value
    }
}

impl Recorded<AdoptionRead> {
    /// What the pane read found, for the adoption's one transition.
    pub fn evidence(&self) -> &AdoptionRead {
        &self.value
    }

    /// A token a store test plants: the production build has no constructor
    /// outside this module.
    #[cfg(test)]
    pub fn planted(value: AdoptionRead) -> Recorded<AdoptionRead> {
        Recorded { value }
    }
}

/// Who holds a pane's terminal, through the one judge; `harness` is the
/// recorded token where the reading is a harness identity.
pub struct Foreground {
    pub reading: ProcessReading,
    pub harness: Option<Recorded<Identity>>,
}

/// What a read of a recorded process identity found: live under its
/// recorded start; gone, nothing holding its pid; another process under the
/// pid, one reading towards the stale count; or unreadable. The live reading
/// mints no acting token: a stop acquires its own from the standing set, and
/// a publication reads its identity through the acquiring poll.
pub enum ProcessRead {
    Live,
    Gone,
    Stale { other: Identity },
    Unreadable { cause: &'static str },
}

/// What proves a predecessor with no recorded identity terminal, or does
/// not.
pub enum Proof {
    /// Proven terminal `by` the generation-bound exit record, the pane gone
    /// on the proven recorded server, or the pane there holding no harness.
    Proven { by: &'static str },
    /// The recorded pane stands on the proven server, holding `pid`.
    Standing { pid: u32 },
    /// The record names no session at all.
    Empty,
    /// The record names a session that cannot be resolved: absence here
    /// proves nothing, and nothing replaces what it names.
    Unproven { cause: &'static str },
    /// A read the proof depends on failed.
    Unreadable { cause: &'static str },
}

/// What a launch fixed about the runner's native session before its window
/// opened: the id it passed on the command line, or the lead sessions that
/// already stood for the cwd.
pub enum SessionFloor {
    Fixed(String),
    Baseline(Vec<String>),
}

impl SessionFloor {
    pub fn session_id(&self) -> Option<&str> {
        match self {
            SessionFloor::Fixed(id) => Some(id),
            SessionFloor::Baseline(_) => None,
        }
    }
}

/// The runner's own native session file as the binding read it: bound, not
/// yet appeared, two or more appeared and nothing tells the runner's from
/// the others, or a store that could not be read whole.
pub enum Binding {
    Bound(BoundSession),
    Absent,
    Ambiguous(Vec<String>),
    Unreadable { cause: &'static str },
}

fn session_baseline(read: Reading<Vec<String>>) -> Result<SessionFloor> {
    match read {
        Reading::Live(ids) => Ok(SessionFloor::Baseline(ids)),
        Reading::Gone => Ok(SessionFloor::Baseline(Vec::new())),
        Reading::Unreadable { cause } => {
            Err(Error::refused("baseline-unreadable", &[("cause", cause)]))
        }
    }
}

fn appeared_binding(read: Reading<Vec<session::SessionRef>>) -> Binding {
    let mut found = match read {
        Reading::Live(found) => found,
        Reading::Gone => return Binding::Absent,
        Reading::Unreadable { cause } => return Binding::Unreadable { cause },
    };
    match found.len() {
        0 => Binding::Absent,
        1 => {
            let lead = found.remove(0);
            Binding::Bound(BoundSession {
                session_id: lead.id,
                file: lead.file.display().to_string(),
            })
        }
        _ => Binding::Ambiguous(found.into_iter().map(|s| s.id).collect()),
    }
}

/// Whether the process that persisted the intent still runs under its
/// recorded start. An intent that records no owner reads `Gone`; so
/// does an owner pid outside the kernel's range.
pub fn owner(intent: &Intent) -> Reading<Identity> {
    let Some(owner) = &intent.owner else {
        return Reading::Gone;
    };
    let Ok(pid) = u32::try_from(owner.pid) else {
        return Reading::Gone;
    };
    process::still_runs(&Identity {
        pid,
        start: owner.start.clone(),
    })
}

/// The reading of a socket that does not answer, from the recorded server
/// process through the one identity reader: gone with its process, else
/// unobservable, as a client of another tmux build where `refused` says so.
/// A record carrying the pid alone is read by that pid.
pub fn unanswering(
    server: u64,
    process_start: Option<&str>,
    refused: Option<&Error>,
) -> Observed<Pane> {
    let Ok(pid) = u32::try_from(server) else {
        return Observed::Unobservable {
            cause: "server-pid-invalid",
        };
    };
    let reading = match process_start {
        Some(start) => process::still_runs(&Identity {
            pid,
            start: start.to_owned(),
        }),
        None => process::identity(pid),
    };
    match reading {
        Reading::Live(_) if refused.is_some_and(|e| e.key() == host::VERSION_MISMATCH) => {
            Observed::Unobservable {
                cause: host::VERSION_MISMATCH,
            }
        }
        Reading::Live(_) => Observed::Unobservable {
            cause: "server-unreachable",
        },
        Reading::Gone => Observed::Gone {
            cause: "server-gone",
        },
        Reading::Unreadable { cause } => Observed::Unobservable { cause },
    }
}

/// The pane `id` on a server that answered, by its exact id. A pane the
/// server keeps after its process exited still stands, with a window to
/// close; a reader of its process reads it `pane-dead`.
pub(super) fn observe_fields(server: &Server, id: &str) -> Observed<Pane> {
    match observe_pane_state(server, id) {
        Observed::Present(
            host::PaneState::Running(host::PaneFields { pane, .. }) | host::PaneState::Dead(pane),
        ) => Observed::Present(pane),
        Observed::Gone { cause } => Observed::Gone { cause },
        Observed::Unobservable { cause } => Observed::Unobservable { cause },
    }
}

fn observe_pane_state(server: &Server, id: &str) -> Observed<host::PaneState> {
    match host::pane_state(server, id) {
        Reading::Live(state) => Observed::Present(state),
        Reading::Gone => Observed::Gone { cause: "pane-gone" },
        Reading::Unreadable { cause } => Observed::Unobservable { cause },
    }
}

fn observe_tmux_pane(opened: &crate::intent::TmuxOpened) -> Observed<Pane> {
    let server = match host::recorded_server(Path::new(&opened.socket), opened.server) {
        Ok(server) => server,
        Err(e) => {
            return unanswering(
                opened.server,
                opened.server_process_start.as_deref(),
                Some(&e),
            );
        }
    };
    if server.pid as u64 != opened.server || server.start != opened.server_start {
        return Observed::Gone {
            cause: "server-replaced",
        };
    }
    observe_fields(&server, &opened.pane)
}

/// The pane `key` names, on the server among `sockets` its key names.
fn observe_key(sockets: &FleetSockets<'_>, key: &PaneRef) -> Result<Observed<Pane>> {
    Ok(match sockets.server(key.server, key.server_start)? {
        Observed::Present(server) => observe_fields(&server, &key.pane),
        Observed::Gone { cause } => Observed::Gone { cause },
        Observed::Unobservable { cause } => Observed::Unobservable { cause },
    })
}

/// The server a recorded pane is on, found among `sockets` by the pid the
/// record names and, where it records one, its start. A record names its
/// server by pid and start alone, never by socket, so every candidate is
/// asked: one answering with that pid under its recorded start is present;
/// one answering with that pid under another start is a reused pid, the
/// recorded server gone with every pane it held (`server-unmatched`); none
/// answering with that pid is read by the pid alone through the one
/// identity reader: dead, the server and its panes are gone; live or
/// unreadable, it is unobservable.
pub fn server_at(
    sockets: &[PathBuf],
    server_pid: u64,
    server_start: Option<u64>,
) -> Observed<Server> {
    server_among(sockets, server_pid, server_start, None)
}

/// The exact server a recorded endpoint names, asked at its own socket. A
/// socket no server answers is read through the endpoint's recorded process
/// start where it carries one: a pid another process now holds is the
/// server ended, and the same process still running is unobservable. No
/// clock is read, so a clock step cannot make a live server read replaced.
pub fn endpoint_server(endpoint: &TmuxEndpoint) -> Observed<Server> {
    server_among(
        std::slice::from_ref(&endpoint.socket),
        endpoint.pid,
        Some(endpoint.start),
        endpoint.process_start.as_deref(),
    )
}

fn server_among(
    sockets: &[PathBuf],
    server_pid: u64,
    server_start: Option<u64>,
    process_start: Option<&str>,
) -> Observed<Server> {
    let mut refused = None;
    let answering =
        sockets
            .iter()
            .find_map(|socket| match host::recorded_server(socket, server_pid) {
                Ok(s) if s.pid as u64 == server_pid => Some(s),
                Ok(_) => None,
                Err(e) => {
                    if e.key() == host::VERSION_MISMATCH {
                        refused = Some(e);
                    }
                    None
                }
            });
    match answering {
        Some(server) if server_start.is_none_or(|st| st == server.start) => {
            Observed::Present(server)
        }
        Some(_) => Observed::Gone {
            cause: "server-unmatched",
        },
        None => match unanswering(server_pid, process_start, refused.as_ref()) {
            Observed::Gone { cause } => Observed::Gone { cause },
            Observed::Unobservable { cause } => Observed::Unobservable { cause },
            Observed::Present(_) => unreachable!("unanswering never returns a pane"),
        },
    }
}

/// Exact retained reach restricts a matching lane to its saved endpoint.
/// An older lane can still be found on the controller's or watch's socket.
pub fn fleet_sockets(
    retained: &[TmuxEndpoint],
    recorded: Option<PathBuf>,
    ambient: Option<PathBuf>,
) -> FleetSockets<'_> {
    let mut sockets: Vec<PathBuf> = recorded.into_iter().collect();
    if let Some(ambient) = ambient
        && !sockets.contains(&ambient)
    {
        sockets.push(ambient);
    }
    FleetSockets {
        retained: std::borrow::Cow::Borrowed(retained),
        fallback: sockets,
        opening: None,
    }
}

pub struct FleetSockets<'a> {
    retained: std::borrow::Cow<'a, [TmuxEndpoint]>,
    fallback: Vec<PathBuf>,
    opening: Option<TmuxEndpoint>,
}

impl FleetSockets<'_> {
    /// Add the exact endpoints lanes saved at their confirmation, so a lane
    /// is found on its own server whatever socket the reader stands on.
    pub fn with_saved(mut self, saved: impl IntoIterator<Item = TmuxEndpoint>) -> Self {
        for endpoint in saved {
            if !self.retained.contains(&endpoint) {
                self.retained.to_mut().push(endpoint);
            }
        }
        self
    }

    pub fn candidates(&self, pid: u64, start: Option<u64>) -> Result<(&[PathBuf], Option<u64>)> {
        if let Some(opening) = self
            .opening
            .as_ref()
            .filter(|opening| opening.names(pid, start))
        {
            return Ok((std::slice::from_ref(&opening.socket), Some(opening.start)));
        }
        let mut matches = self
            .retained
            .iter()
            .filter(|server| server.names(pid, start));
        let Some(server) = matches.next() else {
            return Ok((&self.fallback, start));
        };
        if matches.any(|other| other != server) {
            return Err(Error::refused(
                "lane-tmux-endpoint-ambiguous",
                &[("server", &pid.to_string())],
            ));
        }
        Ok((std::slice::from_ref(&server.socket), Some(server.start)))
    }

    pub fn server(&self, pid: u64, start: Option<u64>) -> Result<Observed<Server>> {
        let (sockets, start) = self.candidates(pid, start)?;
        Ok(server_at(sockets, pid, start))
    }

    pub fn fallback(&self) -> &[PathBuf] {
        &self.fallback
    }
}

/// Whether the record names a session: any of the keys a launch, a
/// registration or a watch start writes for one. `{}` and a record holding
/// only a generation or an `off` mark name none.
fn names_session(overseer: &Overseer) -> bool {
    [
        "server",
        "pane",
        "harness_pid",
        "launch_line",
        "harness",
        "window",
    ]
    .iter()
    .any(|key| overseer.extra.get(*key).is_some_and(|v| !v.is_null()))
}

fn overseer_pane(overseer: &Overseer) -> Option<(u64, String)> {
    Some((
        overseer.extra.get("server").and_then(pid_value)?,
        overseer
            .extra
            .get("pane")
            .and_then(Value::as_str)?
            .to_owned(),
    ))
}

/// The socket the controller record names, where it names one.
pub fn overseer_socket(overseer: &Overseer) -> Option<PathBuf> {
    overseer
        .extra
        .get("server_socket")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// The socket the controller record names, else the one the run's opener
/// names, else `tmux-server-unnamed` before any server is asked.
fn controller_socket(overseer: &Overseer, named: Option<&Path>) -> crate::Result<PathBuf> {
    overseer_socket(overseer)
        .or_else(|| named.map(Path::to_path_buf))
        .ok_or_else(|| Error::refused("tmux-server-unnamed", &[]))
}

/// A Herdr successor can answer while its tmux predecessor's server is
/// unreadable. Prove that the predecessor still holds the pane it owns
/// before authorizing retirement.
pub(crate) fn dedicated_tmux_predecessor(
    overseer: &Overseer,
    dead_recovery: bool,
) -> Result<(TmuxEndpoint, String, Identity)> {
    let refuse = |key| Error::refused(key, &[]);
    let (pid, pane) = overseer_pane(overseer).ok_or_else(|| refuse("pane-unrecorded"))?;
    let start = overseer
        .extra
        .get("server_start")
        .and_then(pid_value)
        .ok_or_else(|| refuse("server-start-unrecorded"))?;
    let socket = controller_socket(overseer, None)?;
    let mut key = TmuxEndpoint {
        socket,
        pid,
        start,
        process_start: None,
    };
    let worker = predecessor_identity(overseer).ok_or_else(|| refuse("predecessor-unrecorded"))?;
    // Read before the server answers: a server that then answers under its
    // recorded pid and start held that pid since before this read, so the
    // start read here is its own.
    let holder = u32::try_from(pid).ok().map(process::identity);
    let server = endpoint_server(&key);
    if let (Observed::Present(_), Some(Reading::Live(holder))) = (&server, holder) {
        key.process_start = Some(holder.start);
    }
    read_dedicated_tmux(server, &pane, &worker).require(dead_recovery)?;
    Ok((key, pane, worker))
}

pub(crate) fn mixed_predecessor_matches(
    reach: &crate::intent::MixedReach,
    overseer: &Overseer,
) -> Result<bool> {
    use crate::intent::MixedReach;
    Ok(match reach {
        MixedReach::HerdrToTmux { predecessor, .. }
        | MixedReach::HerdrToHerdr { predecessor, .. } => {
            overseer.extra.get("runtime").and_then(Value::as_str) == Some("herdr")
                && overseer.herdr()?.as_ref() == Some(predecessor)
        }
        MixedReach::TmuxToHerdr {
            predecessor,
            pane,
            worker,
            ..
        } => {
            overseer.herdr()?.is_none()
                && overseer_pane(overseer).as_ref() == Some(&(predecessor.pid, pane.clone()))
                && overseer.extra.get("server_start").and_then(pid_value) == Some(predecessor.start)
                && overseer_socket(overseer).as_ref() == Some(&predecessor.socket)
                && predecessor_identity(overseer).as_ref() == Some(worker)
        }
    })
}

/// A tmux predecessor's retirement, read from its exact server, its
/// dedicated pane and its worker's identity.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TmuxRetirement {
    Standing,
    /// The worker is proved gone, and `by` names what became of its pane: kept
    /// dead, gone from its server, or gone with its exact server.
    Ended {
        by: &'static str,
    },
    /// Neither standing nor ended is proved: the read failed, or the pane
    /// holds something other than the recorded worker.
    Unproven {
        cause: &'static str,
    },
}

impl TmuxRetirement {
    /// The read as a step that needs the worker standing takes it: an ended
    /// worker passes only where `ended_admits`, as the dead recovery's
    /// admission does, and otherwise refuses with what became of its pane.
    pub(crate) fn require(self, ended_admits: bool) -> Result<()> {
        match self {
            Self::Standing => Ok(()),
            Self::Ended { .. } if ended_admits => Ok(()),
            Self::Ended { by: cause } | Self::Unproven { cause } => Err(Error::refused(cause, &[])),
        }
    }
}

fn read_dedicated_tmux(server: Observed<Server>, pane: &str, worker: &Identity) -> TmuxRetirement {
    let unproven = |cause| TmuxRetirement::Unproven { cause };
    let ended = |by| match process::still_runs(worker) {
        Reading::Gone => TmuxRetirement::Ended { by },
        Reading::Live(_) => unproven("predecessor-foreground-mismatch"),
        Reading::Unreadable { cause } => unproven(cause),
    };
    let server = match server {
        Observed::Present(server) => server,
        Observed::Gone { cause } => return ended(cause),
        Observed::Unobservable { cause } => return unproven(cause),
    };
    match host::pane_state(&server, pane) {
        Reading::Live(host::PaneState::Running(fields)) if fields.pid == worker.pid => {}
        Reading::Live(host::PaneState::Running(_)) => {
            return unproven("predecessor-pane-not-dedicated");
        }
        Reading::Live(host::PaneState::Dead(_)) => return ended(host::PANE_DEAD),
        Reading::Gone => return ended("pane-gone"),
        Reading::Unreadable { cause } => return unproven(cause),
    }
    match observe::foreground(worker.pid, &|_| false, Some(worker)) {
        ProcessReading::Harness { identity } if identity == *worker => TmuxRetirement::Standing,
        ProcessReading::Unread { cause } => unproven(cause),
        _ => unproven("predecessor-foreground-mismatch"),
    }
}

pub(crate) fn herdr_transfer_retirement(
    binding: &host::HerdrController,
    settings: &crate::settings::EngineSettings,
) -> Result<host::HerdrRetirement> {
    let binaries = settings.harness_binaries.get()?;
    binding.transfer_retirement(&|name| owns_controller_process(&binaries, name))
}

fn owns_controller_process(
    binaries: &std::collections::BTreeMap<Harness, PathBuf>,
    name: &str,
) -> bool {
    Harness::ALL
        .iter()
        .any(|harness| harness.owns_process_of(binaries.get(harness).map(PathBuf::as_path), name))
}

fn checked_transfer_server(key: &TmuxEndpoint) -> Result<Server> {
    let server = host::recorded_server(&key.socket, key.pid)?;
    if u64::from(server.pid) != key.pid || server.start != key.start {
        return Err(Error::refused("server-replaced", &[]));
    }
    Ok(server)
}

/// The proof for a predecessor whose record carries no identity:
/// `exit.run.generation` equal to the record's generation, else the recorded
/// pane read gone by exact id on the server the record names at its recorded
/// pid and start, kept there dead after its process exited, or read there
/// holding no harness by the names of `target`,
/// the recorded harness. Another server on that socket, no server, or a
/// record naming no server, start or pane proves nothing; with no recorded
/// harness a listed pane stands, since nothing names what would run in it.
/// `named` is the server the opener names, asked where the record names
/// none.
pub fn proof_of(overseer: &Overseer, target: Option<&Target>, named: Option<&Path>) -> Proof {
    let generation = overseer.generation.unwrap_or(0);
    let exited = overseer
        .extra
        .get("exit")
        .and_then(|e| e.get("run"))
        .and_then(|r| r.get("generation"))
        .and_then(pid_value);
    if exited == Some(generation) {
        return Proof::Proven { by: "exit-record" };
    }
    if !names_session(overseer) {
        return Proof::Empty;
    }
    let Some((server, pane)) = overseer_pane(overseer) else {
        return Proof::Unproven {
            cause: "record-unbound",
        };
    };
    let Some(start) = overseer.extra.get("server_start").and_then(pid_value) else {
        return Proof::Unproven {
            cause: "server-start-unrecorded",
        };
    };
    match controller_socket(overseer, named)
        .and_then(|socket| host::recorded_server(&socket, server))
    {
        Ok(answering) if answering.pid as u64 == server && answering.start == start => {
            match host::pane_state(&answering, &pane) {
                Reading::Live(host::PaneState::Running(fields)) => match target {
                    Some(target) => standing_or_gone(fields.pid, target),
                    None => Proof::Standing { pid: fields.pid },
                },
                // The server keeps the pane after its process exited: no
                // session runs in it.
                Reading::Live(host::PaneState::Dead(_)) => Proof::Proven { by: "pane-dead" },
                Reading::Gone => Proof::Proven { by: "pane-gone" },
                Reading::Unreadable { cause } => Proof::Unreadable { cause },
            }
        }
        Ok(_) => Proof::Unproven {
            cause: "server-replaced",
        },
        Err(e) => match unanswering(server, None, Some(&e)) {
            Observed::Gone { cause } => Proof::Unproven { cause },
            Observed::Unobservable { cause } => Proof::Unreadable { cause },
            Observed::Present(_) => unreachable!("unanswering never returns a pane"),
        },
    }
}

/// A listed pane by who holds its terminal: nothing but shells with no
/// harness process under it is the harness gone from it. A process that is
/// no shell may be the harness under a name the target does not know, so it
/// stands, as the harness does.
fn standing_or_gone(pane_pid: u32, target: &Target) -> Proof {
    match observe::foreground(pane_pid, &|name| target.owns(name), None) {
        ProcessReading::ShellsOnly => Proof::Proven { by: "harness-gone" },
        ProcessReading::Unread { cause } => Proof::Unreadable { cause },
        ProcessReading::Harness { .. }
        | ProcessReading::HarnessUp
        | ProcessReading::ForegroundShell { .. }
        | ProcessReading::ForegroundOther { .. } => Proof::Standing { pid: pane_pid },
    }
}

/// The directory the session `id` under `home` for `cwd` was recorded in,
/// read three-valued through the session owner's fixed-id lookup: absent,
/// unreadable, or the directory its own file names.
pub fn session_owner(
    harness: Harness,
    home: &Path,
    cwd: &Path,
    id: &str,
) -> Reading<Option<PathBuf>> {
    session::resume_owner(harness, home, cwd, id)
}

/// The harness's default home, where its sessions are read with no account
/// named.
pub fn default_home(harness: Harness) -> Option<PathBuf> {
    session::default_home(harness)
}

/// The home variable of `harness` a pane opened in `session` on `server`
/// inherits from the server, where it holds one: a window's process takes
/// the server's environment, never that of the process that asked for the
/// window.
pub fn server_home(server: &Server, session: &str, harness: Harness) -> Result<Option<PathBuf>> {
    Ok(host::inherited(server, session, harness.home_var())?
        .filter(|home| !home.is_empty())
        .map(PathBuf::from))
}

/// The file the harness records the session `id` for `cwd` in under `home`,
/// for a harness whose launch fixes the id.
pub fn fixed_file(harness: Harness, home: &Path, cwd: &Path, id: &str) -> Option<PathBuf> {
    session::fixed_file(harness, home, cwd, id)
}

/// `check` read on the one clock until it answers or `bound` passes,
/// `poll` between reads: `None` at the bound.
pub fn poll_until<T>(
    clock: &dyn crate::clock::Clock,
    bound: Duration,
    poll: Duration,
    mut check: impl FnMut() -> Option<T>,
) -> Option<T> {
    let deadline = clock.now() + bound;
    loop {
        if let Some(answer) = check() {
            return Some(answer);
        }
        if clock.now() >= deadline {
            return None;
        }
        clock.sleep(poll);
    }
}

/// The last line `path` holds with any text on it; none where it holds
/// none or cannot be read.
fn last_line(path: &Path) -> Option<String> {
    let text = std::fs::read(path).ok()?;
    String::from_utf8_lossy(&text)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// The session a window opens in, first of the request's, the setting's
/// and the opener's fallback, else `tmux-session-unresolved`.
fn session_of(
    named: Option<&str>,
    setting: Option<&str>,
    fallback: Option<&str>,
) -> Result<String> {
    named
        .or(setting)
        .or(fallback)
        .map(str::to_owned)
        .ok_or_else(|| Error::refused("tmux-session-unresolved", &[]))
}

fn session_server_refusal(error: Error) -> Error {
    if error.key() == "server-gone" {
        Error::refused("tmux-server-absent", &[("cause", &error.to_string())])
    } else {
        error
    }
}

fn missing_session(socket: &Path, session: &str) -> Error {
    Error::refused(
        "tmux-session-missing",
        &[
            ("session", session),
            ("socket", &socket.display().to_string()),
        ],
    )
}

/// Whether `pane_id` on `server` is one tmux may name: `%` then digits.
fn is_pane_id(id: &str) -> bool {
    id.strip_prefix('%')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Run<'_> {
    /// The tmux server a window opens on and the session it opens in: the
    /// socket the opener names, and the session [`Operation::fleet_session`]
    /// resolves. Both are read from the run alone, so a caller that must
    /// refuse before an earlier act, as a relaunch must before its close,
    /// asks the very resolve its launch asks. The controller record's own
    /// `server_socket` is the fleet's: where no server listens there, as
    /// after a restart, one is started with the session
    /// ([`Run::started_server`]), and where a server stands there without
    /// the session, as a user's tmux service starts one at boot, the session
    /// is made in it ([`Run::made_session`]), which changes no session the
    /// server holds. A socket the record does not name is a caller's own: no
    /// server is started there, since one would split the fleet across two
    /// servers, and a server standing there without the session refuses
    /// `tmux-session-missing`, since it may hold another fleet's sessions
    /// under names this one cannot judge.
    pub fn fleet_server(
        &self,
        named: Option<&str>,
        fallback: Option<&str>,
    ) -> Result<(Server, String)> {
        self.fleet_server_at(self.reach.socket()?, named, fallback)
    }

    fn fleet_server_at(
        &self,
        socket: &Path,
        named: Option<&str>,
        fallback: Option<&str>,
    ) -> Result<(Server, String)> {
        let session = session_of(named, self.settings.tmux_session.as_deref(), fallback)?;
        let server = match host::server(socket) {
            Ok(server) => server,
            Err(e) => {
                if !host::server_absent(&e) || !self.recorded_socket(socket)? {
                    return Err(e);
                }
                self.started_server(socket, &session, false)?
            }
        };
        if !host::session_present(&server, &session)? {
            if !self.recorded_socket(socket)? {
                return Err(missing_session(socket, &session));
            }
            self.made_session(&server, &session, host::Started::Elsewhere)?;
        }
        Ok((server, session))
    }

    /// Resolve a fleet session on an exact live server. Redirection
    /// authorizes making the session there without starting a server.
    pub fn live_fleet_server(
        &self,
        server: Server,
        fallback: Option<&str>,
        create_session: bool,
    ) -> Result<(Server, String)> {
        let session = session_of(None, self.settings.tmux_session.as_deref(), fallback)?;
        if !host::session_present(&server, &session).map_err(session_server_refusal)? {
            if !create_session {
                return Err(missing_session(&server.socket, &session));
            }
            self.made_session(&server, &session, host::Started::ExistingExact)
                .map_err(session_server_refusal)?;
        }
        Ok((server, session))
    }

    /// An explicit same-socket restart, following the predecessor while it
    /// answers and requiring its end before accepting a replacement.
    #[allow(
        clippy::disallowed_methods,
        reason = "the manual restart first proves and selects the exact server for the launch operation"
    )]
    pub fn restart_fleet_server(
        &self,
        previous: &Server,
        controller: Option<&Server>,
        fallback: Option<&str>,
    ) -> Result<(Server, String)> {
        let live = match host::recorded_server(&previous.socket, u64::from(previous.pid)) {
            Ok(server) if server == *previous => {
                return self.live_fleet_server(server, fallback, true);
            }
            Ok(server) => Some(server),
            Err(error) if host::server_absent(&error) => None,
            Err(error) => return Err(error),
        };
        let reused = live
            .as_ref()
            .is_some_and(|server| server.pid == previous.pid);
        if !reused && !matches!(process::identity(previous.pid), Reading::Gone) {
            return Err(Error::refused(
                "restart-predecessor-unproven",
                &[
                    ("socket", &previous.socket.display().to_string()),
                    ("pid", &previous.pid.to_string()),
                ],
            ));
        }
        if !self.recorded_socket(&previous.socket)? {
            return Err(Error::refused(
                "server-socket-unrecorded",
                &[("field", "server_socket")],
            ));
        }
        let record = self.state_dir.join(SERVER_RECORD);
        let server = match live {
            Some(server) if controller == Some(&server) || server_job_owns(&record, &server) => {
                server
            }
            Some(server) => return Err(replaced_server(&server)),
            None => {
                let session = session_of(None, self.settings.tmux_session.as_deref(), fallback)?;
                self.started_server(&previous.socket, &session, true)?
            }
        };
        self.live_fleet_server(server, fallback, true)
    }

    /// Whether `socket` is the one the fleet's controller record names, the
    /// server its panes stood on; a fleet with no such record names none.
    fn recorded_socket(&self, socket: &Path) -> Result<bool> {
        Ok(super::fleet_view(self.path)?
            .overseer
            .as_ref()
            .and_then(overseer_socket)
            .is_some_and(|recorded| recorded == socket))
    }

    /// `session` made on `server`, which stands on the recorded socket and
    /// which this process did not start, so its `exit-empty` stays as its
    /// starter set it. The making runs under the server record's lock with
    /// the session read again once the lock is held, so two launches of one
    /// fleet, such as a watch's recovery beside a person's resume, make it
    /// once. Its first window opens in the fleet state's directory, as a
    /// started server's does.
    #[allow(
        clippy::disallowed_methods,
        reason = "the engine alone makes a fleet session under its server lock"
    )]
    fn made_session(&self, server: &Server, session: &str, started: host::Started) -> Result<()> {
        crate::record::lock(&self.state_dir.join(SERVER_RECORD))?.with(|| {
            if host::session_present(server, session)? {
                return Ok(());
            }
            let created = host::new_session(server, session, &self.state_dir, started);
            if started != host::Started::ExistingExact
                || created.as_ref().is_err_and(|e| {
                    matches!(
                        e.key(),
                        "server-replaced" | "tmux-client-no-start-unsupported"
                    )
                })
            {
                return created;
            }
            if host::session_present(server, session)? {
                return Ok(());
            }
            created.and(Err(missing_session(&server.socket, session)))
        })
    }

    /// A tmux server started on `socket` holding `session`: `tmux -D`, the
    /// server in the foreground as the job's main process, run by the job
    /// launcher as a user unit or a `setsid` group and recorded in
    /// [`SERVER_RECORD`] beside the fleet state, its stderr in
    /// [`SERVER_ERR`]. The job stands outside the caller's process group,
    /// and a unit outside its cgroup too, so stopping the caller leaves the
    /// server standing; the unit outlives an OOM kill in any pane, since
    /// every pane runs in its cgroup. The socket's directory is made first
    /// where it is gone ([`host::socket_dir`]). The start runs under the
    /// record's lock with the socket read again once the lock is held, so
    /// two starts of one fleet start one server; tmux's own lock beside the
    /// socket holds a racing start from another fleet, whose second `-D`
    /// exits on the first server. No intent records the server, so no close
    /// ends it: it ends with its last session. A stderr file it cannot
    /// empty, a launch refused, a server that exits, or one that never
    /// answers within the verify bound refuses `tmux-server-unstarted`.
    /// `launch` is the launcher's answer (`refused`, `started`,
    /// `unanswered`), `exited` where the server ended before it answered,
    /// or `unrun` where the stderr file could not be written. `runner` is
    /// the launcher's line, or its cause where it refused or did not answer.
    /// `cause` is the server's own last stderr line, else the last tmux
    /// error the wait read, else `unanswered`.
    fn started_server(&self, socket: &Path, session: &str, exact_job: bool) -> Result<Server> {
        let record = self.state_dir.join(SERVER_RECORD);
        let err = self.state_dir.join(SERVER_ERR);
        crate::record::lock(&record)?.with(|| {
            match host::server(socket) {
                Ok(server) if !exact_job || server_job_owns(&record, &server) => return Ok(server),
                Ok(server) => return Err(replaced_server(&server)),
                Err(e) if !host::server_absent(&e) => return Err(e),
                Err(_) => {}
            }
            host::socket_dir(socket)?;
            let word = socket.display().to_string();
            let unstarted = |launched: &str, runner: &str, cause: String| {
                Error::refused(
                    "tmux-server-unstarted",
                    &[
                        ("socket", &word),
                        ("session", session),
                        ("launch", launched),
                        ("runner", runner),
                        ("cause", &cause),
                    ],
                )
            };
            // The file holds this start's stderr alone, so a refusal never
            // names an earlier server's line.
            if let Err(e) = std::fs::write(&err, b"") {
                let cause = format!("stderr-unwritable path={} {e}", err.display());
                return Err(unstarted("unrun", "-", cause));
            }
            let launch = super::job::launch_recorded(
                "tmux-server",
                &format!("{}-{}", wall_secs(self.clock), std::process::id()),
                &record,
                &["tmux", "-S", &word, "-D"],
                Some(&err),
                super::job::Bounds {
                    memory: None,
                    outlives_oom: true,
                },
                self.clock,
            )
            .answer();
            let said = |tmux_error: Option<String>| {
                last_line(&err)
                    .or(tmux_error)
                    .unwrap_or_else(|| "unanswered".to_owned())
            };
            let (launched, runner) = match &launch {
                super::job::Launch::Refused { cause } => {
                    return Err(unstarted("refused", cause, said(None)));
                }
                super::job::Launch::Started { line, .. } => ("started", line.as_str()),
                super::job::Launch::Unanswered { cause } => ("unanswered", cause.as_str()),
            };
            let bound = self.settings.verify.get()?;
            let mut tmux_error = None;
            let answered = poll_until(self.clock, bound, POLL, || {
                match host::server(socket) {
                    Ok(server) => return Some(Some(server)),
                    Err(e) if !host::server_absent(&e) => tmux_error = Some(e.to_string()),
                    Err(_) => {}
                }
                // A server that exited answers no later read: its end is
                // the answer, with no wait for the bound.
                matches!(super::job::recorded_live(&record), Reading::Gone).then_some(None)
            });
            let server = match answered {
                Some(Some(server)) => server,
                Some(None) => return Err(unstarted("exited", runner, said(tmux_error))),
                None => return Err(unstarted(launched, runner, said(tmux_error))),
            };
            if exact_job && !server_job_owns(&record, &server) {
                return Err(replaced_server(&server));
            }
            // The session's first window opens in the fleet state's
            // directory, which stands for every opener; a detached job's
            // own directory is whatever started it.
            let started = if exact_job {
                host::Started::HereExact
            } else {
                host::Started::Here
            };
            host::new_session(&server, session, &self.state_dir, started)?;
            Ok(server)
        })
    }
}

fn replaced_server(server: &Server) -> Error {
    Error::refused(
        "server-replaced",
        &[
            ("socket", &server.socket.display().to_string()),
            ("pid", &server.pid.to_string()),
        ],
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "same-socket restart proves the live server is the held launcher job before opening"
)]
fn server_job_owns(record: &Path, server: &Server) -> bool {
    match super::job::read_handle(record) {
        SidecarRead::Present(JobHandle::Group(identity)) => {
            identity.pid == server.pid && matches!(process::still_runs(&identity), Reading::Live(_))
        }
        SidecarRead::Present(JobHandle::Unit { unit }) => {
            let output = host::run_with(
                "systemctl",
                "tmux-server-owner",
                &[
                    "--user",
                    "show",
                    "--property=MainPID",
                    "--value",
                    "--",
                    &unit,
                ],
                &[],
                None,
                Duration::from_secs(15),
            );
            output.is_ok_and(|output| {
                output.status.success() && host::stdout_text(&output).parse() == Ok(server.pid)
            })
        }
        SidecarRead::Present(JobHandle::Pgid(_))
        | SidecarRead::Failed { .. }
        | SidecarRead::Absent
        | SidecarRead::Unreadable { .. } => false,
    }
}

/// The wall clock in seconds since the epoch.
fn wall_secs(clock: &dyn crate::clock::Clock) -> u64 {
    clock
        .wall()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Operation<'_> {
    /// The session a window opens in: the one the opener's request names,
    /// else the one the settings name, else `fallback` (the opener's own:
    /// a lane's fleet record's `tmux.session`, a controller's predecessor's
    /// session), else `tmux-session-unresolved`.
    pub fn fleet_session(&self, named: Option<&str>, fallback: Option<&str>) -> Result<String> {
        session_of(named, self.run.settings.tmux_session.as_deref(), fallback)
    }

    /// The session the pane `id` stands in on the server the opener names;
    /// none where none is named or that pane or server cannot be read.
    pub fn pane_session(&self, id: &str) -> Option<String> {
        let transfer = self.obligations.record().tmux_transfer();
        let socket = transfer
            .and_then(|transfer| transfer.socket.as_deref())
            .or(self.run.reach.socket.as_deref())?;
        let server = host::server(socket).ok()?;
        match host::pane_state(&server, id) {
            crate::reading::Reading::Live(host::PaneState::Running(fields)) => {
                Some(fields.pane.session)
            }
            crate::reading::Reading::Live(host::PaneState::Dead(pane)) => Some(pane.session),
            crate::reading::Reading::Gone | crate::reading::Reading::Unreadable { .. } => None,
        }
    }

    /// The tmux server a window opens on and the session it opens in, as
    /// [`Run::fleet_server`] resolves them for this handle's run.
    pub fn fleet_server(
        &self,
        named: Option<&str>,
        fallback: Option<&str>,
    ) -> Result<(Server, String)> {
        if let Some(MixedReach::HerdrToTmux {
            destination,
            session,
            ..
        }) = self.obligations.record().mixed_reach()
        {
            let server = checked_transfer_server(destination)?;
            if !host::session_present(&server, session).map_err(session_server_refusal)? {
                return Err(missing_session(&server.socket, session));
            }
            return Ok((server, session.clone()));
        }
        match self
            .obligations
            .record()
            .tmux_transfer()
            .and_then(|transfer| transfer.socket.as_deref())
        {
            Some(socket) => self.run.fleet_server_at(socket, named, fallback),
            None => self.run.fleet_server(named, fallback),
        }
    }

    /// Use the exact live server selected for this launch's fleet session.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch operation is the owner of session creation on the selected live server"
    )]
    pub fn live_fleet_server(
        &self,
        server: Server,
        fallback: Option<&str>,
        create_session: bool,
    ) -> Result<(Server, String)> {
        self.run.live_fleet_server(server, fallback, create_session)
    }

    /// Resolve the explicit restart when an earlier close already confirmed.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch operation owns recovery when an earlier manual close already confirmed"
    )]
    pub fn restart_fleet_server(
        &self,
        previous: &Server,
        controller: Option<&Server>,
        fallback: Option<&str>,
    ) -> Result<(Server, String)> {
        self.run
            .restart_fleet_server(previous, controller, fallback)
    }

    /// The server's own process identity, read live before a window opens on
    /// it, so a socket that stops answering can later be told from a server
    /// that is gone.
    pub fn server_process_start(
        &self,
        server: &Server,
    ) -> std::result::Result<String, crate::Error> {
        match process::identity(server.pid) {
            Reading::Live(identity) => Ok(identity.start),
            Reading::Gone => Err(crate::Error::refused(
                "server-gone",
                &[("pid", &server.pid.to_string())],
            )),
            Reading::Unreadable { cause } => Err(crate::Error::refused(
                "server-process-unreadable",
                &[("pid", &server.pid.to_string()), ("cause", cause)],
            )),
        }
    }

    /// Read the recorded identity `id` through the one identity reader and
    /// discharge it by that read where it stands: gone, nothing holds the
    /// pid; live, it stands with the token; another process under the pid is
    /// one stale reading, left standing for the count.
    pub fn read_process(&mut self, id: &Identity) -> Result<ProcessRead> {
        let read = match process::still_runs(id) {
            Reading::Live(_) => ProcessRead::Live,
            Reading::Unreadable { cause } => ProcessRead::Unreadable { cause },
            Reading::Gone => match process::identity(id.pid) {
                Reading::Gone => ProcessRead::Gone,
                Reading::Live(other) => ProcessRead::Stale { other },
                Reading::Unreadable { cause } => ProcessRead::Unreadable { cause },
            },
        };
        let end = match &read {
            ProcessRead::Live => None,
            ProcessRead::Gone => Some(ProcessEnd::Read(Reading::Gone)),
            ProcessRead::Unreadable { cause } => {
                Some(ProcessEnd::Read(Reading::Unreadable { cause }))
            }
            ProcessRead::Stale { .. } => {
                self.note_stale(id)?;
                None
            }
        };
        if let Some(end) = end {
            self.discharge(Discharge::Process {
                identity: id.clone(),
                end,
            })?;
        }
        Ok(read)
    }

    /// A transfer can settle an ended runner after the same two independent
    /// stale reads that settle its recorded process obligation.
    pub(crate) fn read_transfer_runner(&mut self, id: &Identity) -> Result<ProcessRead> {
        Ok(match self.read_process(id)? {
            ProcessRead::Stale { .. } if self.obligations.stale_readings(id) >= 2 => {
                ProcessRead::Gone
            }
            read => read,
        })
    }

    /// This run read `id` stale: counted once per run as one independent
    /// reading, written; the second reading settles the identity, never a
    /// signal to the reused pid.
    fn note_stale(&mut self, id: &Identity) -> Result<u64> {
        if self.stale.contains(id) {
            return Ok(self.obligations.stale_readings(id));
        }
        self.stale.push(id.clone());
        let readings = self.obligations.note_stale(id);
        if readings >= 2 {
            self.discharge(Discharge::Process {
                identity: id.clone(),
                end: ProcessEnd::Stale { readings },
            })?;
        } else {
            self.write()?;
        }
        Ok(readings)
    }

    /// The clock the handle's waits read.
    pub fn now(&self) -> std::time::Instant {
        self.clock.now()
    }

    /// The instant the launch bound passes, counted from now: the bound one
    /// wait on a pane takes.
    pub fn verify_deadline(&self) -> Result<std::time::Instant> {
        Ok(self.now() + self.run.settings.verify.get()?)
    }

    /// The wall-clock time `after` from now, as the record's stamps spell
    /// one.
    pub fn stamp_after(&self, after: Duration) -> String {
        crate::clock::iso_utc(self.wall_secs() + after.as_secs())
    }

    /// The wall clock in seconds since the epoch.
    pub fn wall_secs(&self) -> u64 {
        wall_secs(self.clock)
    }

    pub fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    /// The pause between two reads of one wait on a pane.
    pub fn pause(&self) {
        self.sleep(POLL);
    }

    /// The token for `id` where `Process(id)` stands in the set.
    pub fn standing_process(&self, id: &Identity) -> Option<Standing<Identity>> {
        self.obligations.standing_process(id)
    }

    /// The token for `pane` where its key stands in the set; the pane comes
    /// back where the set does not hold it, and nothing acts on it.
    pub fn standing_pane(&self, pane: Pane) -> std::result::Result<Standing<Pane>, Pane> {
        self.obligations.standing_pane(pane)
    }

    /// The harness identity the set recorded under the harness role, standing
    /// or discharged: what a lane close reads and stops.
    pub fn harness_identity(&self) -> Option<Identity> {
        self.obligations.harness_identity()
    }

    /// The standing pid-only harness a lane record named with no start.
    pub fn harness_pid(&self) -> Option<u32> {
        self.obligations.harness_pid()
    }

    /// The pane id the set records under the harness role, standing, for the
    /// observation a close writes.
    pub fn harness_pane_id(&self) -> Option<String> {
        self.obligations.pane(Role::Harness).map(|key| key.pane)
    }

    /// Refuse `token-stale` where the process token's key no longer stands
    /// in this handle's set.
    fn check_process_token(
        &self,
        token: &Standing<Identity>,
    ) -> std::result::Result<(), crate::Error> {
        if self
            .obligations
            .stands(&Obligation::Process(token.key().clone()))
        {
            return Ok(());
        }
        Err(crate::Error::refused(
            "token-stale",
            &[
                ("intent", &self.intent_id),
                ("cause", "not-standing"),
                ("pid", &token.key().pid.to_string()),
            ],
        ))
    }

    /// Refuse `token-stale` where the pane token's key no longer stands in
    /// this handle's set.
    pub(super) fn check_pane_token(
        &self,
        token: &Standing<Pane>,
    ) -> std::result::Result<(), crate::Error> {
        if self.key_of(token.key()).is_some() {
            return Ok(());
        }
        Err(crate::Error::refused(
            "token-stale",
            &[
                ("intent", &self.intent_id),
                ("cause", "not-standing"),
                ("pane", &token.key().id),
            ],
        ))
    }

    fn sockets<'b>(
        &self,
        overseer: Option<&Overseer>,
        retained: &'b [TmuxEndpoint],
    ) -> FleetSockets<'b> {
        let mut sockets = fleet_sockets(
            retained,
            overseer.and_then(overseer_socket),
            self.run.reach.socket.clone(),
        );
        sockets.opening = match self.controller_phase() {
            Some(Phase::Opening { opening }) => opening.tmux().map(|tmux| TmuxEndpoint {
                socket: PathBuf::from(&tmux.socket),
                pid: tmux.server,
                start: tmux.server_start,
                process_start: None,
            }),
            Some(
                Phase::WindowOpened { opened }
                | Phase::Delivering { opened, .. }
                | Phase::Delivered { opened, .. }
                | Phase::IdentityRead { opened, .. },
            ) => opened.tmux().map(|tmux| TmuxEndpoint {
                socket: PathBuf::from(&tmux.socket),
                pid: tmux.server,
                start: tmux.server_start,
                process_start: None,
            }),
            Some(Phase::CloudCreate { .. } | Phase::Preparing { .. }) | None => None,
        }
        .or_else(|| {
            self.obligations
                .record()
                .mixed_reach()
                .and_then(MixedReach::tmux_endpoint)
                .cloned()
        });
        sockets
    }

    /// Read every standing obligation by its own recorded key, discharging
    /// what reads gone and leaving what reads live or unreadable standing:
    /// each `Process` and `Pid` through the one identity reader, each `Pane`
    /// and `Window` on the server its key names, each job through its unit
    /// or group. Run first by every reconcile.
    pub fn read_standing(&mut self, overseer: Option<&Overseer>) -> Result<()> {
        self.read_standing_processes()?;
        for opened in self.obligations.herdr_programs() {
            let _ = self.read_managed_retirement(&opened)?;
        }
        for binding in self.obligations.herdr_terminals() {
            let _ = self.read_predecessor_herdr(&binding)?;
        }
        let fleet = super::fleet_view_matching(self.run.path, |_| false)?;
        let sockets = self.sockets(overseer, &fleet.lane_tmux_servers);
        let panes: Vec<(Option<String>, u64, Option<u64>)> = self
            .obligations
            .record()
            .standing_obligations()
            .filter_map(|o| match o {
                Obligation::Pane {
                    pane,
                    server,
                    server_start,
                } => Some((Some(pane.clone()), *server, *server_start)),
                Obligation::Window {
                    server,
                    server_start,
                } => Some((None, *server, Some(*server_start))),
                Obligation::Process(_)
                | Obligation::Pid { .. }
                | Obligation::PaneUnaddressed { .. }
                | Obligation::TmuxTransfer { .. }
                | Obligation::MixedTransfer { .. }
                | Obligation::HerdrOpen { .. }
                | Obligation::HerdrProgram { .. }
                | Obligation::HerdrTerminal { .. }
                | Obligation::Receipt
                | Obligation::JobSidecar { .. }
                | Obligation::JobUnit { .. }
                | Obligation::JobGroup(_)
                | Obligation::JobPgid { .. } => None,
            })
            .collect();
        for (pane, server_pid, server_start) in panes {
            let end = match (sockets.server(server_pid, server_start)?, &pane) {
                (Observed::Present(server), Some(id)) => match host::pane_fields(&server, id) {
                    Reading::Gone => Some(PaneEnd::Gone),
                    Reading::Live(_) | Reading::Unreadable { .. } => None,
                },
                // A window with no pane recorded may stand unregistered on a
                // server that answers; nothing enumerates panes to find it,
                // so it stands until the server's end.
                (Observed::Present(_), None) => None,
                (Observed::Gone { .. }, _) => Some(PaneEnd::Gone),
                (Observed::Unobservable { .. }, _) => None,
            };
            if let Some(end) = end {
                match pane {
                    Some(id) => {
                        let key = PaneRef {
                            pane: id,
                            server: server_pid,
                            server_start,
                        };
                        self.discharge(Discharge::Pane { pane: key, end })?;
                    }
                    None => {
                        if let Some(server_start) = server_start {
                            self.discharge(Discharge::Window {
                                server: server_pid,
                                server_start,
                            })?;
                        }
                    }
                }
            }
        }
        self.read_standing_jobs()
    }

    pub(crate) fn read_herdr_retirement(
        &mut self,
        binding: &host::HerdrController,
    ) -> Result<std::result::Result<host::HerdrRetirement, &'static str>> {
        let disposition = match binding.retirement() {
            Ok(disposition) => disposition,
            Err(error) => return Ok(Err(error.key())),
        };
        if !matches!(disposition, host::HerdrRetirement::Standing) {
            self.discharge(Discharge::HerdrTerminal {
                binding: binding.clone(),
                disposition: disposition.word(),
            })?;
        }
        Ok(Ok(disposition))
    }

    /// The Herdr predecessor's retirement as this operation's recorded reach
    /// reads it: under a mixed transfer by the transfer's exact foreground
    /// proof, else by the binding's own retirement read.
    pub(crate) fn read_predecessor_herdr(
        &mut self,
        binding: &host::HerdrController,
    ) -> Result<std::result::Result<host::HerdrRetirement, &'static str>> {
        if self.mixed() {
            self.read_transfer_herdr(binding)
        } else {
            self.read_herdr_retirement(binding)
        }
    }

    fn read_transfer_herdr(
        &mut self,
        binding: &host::HerdrController,
    ) -> Result<std::result::Result<host::HerdrRetirement, &'static str>> {
        match herdr_transfer_retirement(binding, self.run.settings) {
            Ok(disposition) => {
                if !matches!(disposition, host::HerdrRetirement::Standing) {
                    self.discharge(Discharge::HerdrTerminal {
                        binding: binding.clone(),
                        disposition: disposition.word(),
                    })?;
                }
                Ok(Ok(disposition))
            }
            Err(error) => Ok(Err(error.key())),
        }
    }

    /// Recheck the exact adopted target immediately before the existing
    /// identity stop. Address-level kill has no compare-pid precondition
    /// and can hit the recovery program if the original ends in between.
    pub(crate) fn stop_adopted_foreground(
        &mut self,
        binding: &host::HerdrController,
        owns: &dyn Fn(&str) -> bool,
    ) -> Result<std::result::Result<Stopped, &'static str>> {
        let terminal = Obligation::HerdrTerminal {
            binding: binding.clone(),
        };
        let Some(token) = self.standing_process(&binding.foreground) else {
            return Ok(Err("hc-foreground-not-standing"));
        };
        if !self.obligations.stands(&terminal) {
            return Ok(Err("hc-terminal-not-standing"));
        }
        if let Err(error) = binding.require_retirement_target() {
            return Ok(Err(error.key()));
        }
        self.stop_process(token, owns).map(Ok)
    }

    /// Read every standing `Process` and `Pid` obligation by its own key
    /// through the one identity reader, discharging each read gone.
    pub fn read_standing_processes(&mut self) -> Result<()> {
        for id in self.obligations.standing_processes() {
            self.read_process(&id)?;
        }
        let pids: Vec<u32> = self
            .obligations
            .record()
            .standing_obligations()
            .filter_map(|o| match o {
                Obligation::Pid { pid } => Some(*pid),
                Obligation::Process(_)
                | Obligation::Pane { .. }
                | Obligation::PaneUnaddressed { .. }
                | Obligation::TmuxTransfer { .. }
                | Obligation::MixedTransfer { .. }
                | Obligation::Window { .. }
                | Obligation::HerdrOpen { .. }
                | Obligation::HerdrProgram { .. }
                | Obligation::HerdrTerminal { .. }
                | Obligation::Receipt
                | Obligation::JobSidecar { .. }
                | Obligation::JobUnit { .. }
                | Obligation::JobGroup(_)
                | Obligation::JobPgid { .. } => None,
            })
            .collect();
        for pid in pids {
            let _ = self.read_pid(pid)?;
        }
        Ok(())
    }

    /// A recorded pid live under another start is a reused pid. This run read
    /// `id` stale, counted in the record once per request; the second
    /// independent reading, a later request's, settles the identity. The
    /// count is written on `observation` and returned.
    pub fn count_stale(&mut self, id: &Identity, observation: &mut Value) -> Result<u64> {
        assert!(
            self.stale.contains(id),
            "a stale count follows this run's own stale reading of {}",
            id.pid
        );
        let readings = self.obligations.stale_readings(id);
        observation["readings"] = json!(readings);
        self.discharge(Discharge::Process {
            identity: id.clone(),
            end: ProcessEnd::Stale { readings },
        })?;
        Ok(readings)
    }

    /// Read a pid-only obligation by that pid through the one identity reader
    /// and discharge it where nothing holds it.
    pub fn read_pid(&mut self, pid: u32) -> Result<Reading<Identity>> {
        let read = process::identity(pid);
        self.discharge(Discharge::Pid {
            pid,
            read: read.clone(),
        })?;
        Ok(read)
    }

    pub(crate) fn observe_runner(&mut self, opened: &OpenedPane) -> Result<Observed<Runner>> {
        Ok(match &opened.host {
            TerminalHost::Tmux(tmux) => match self.observe_exact_pane(tmux)? {
                Observed::Present(pane) => Observed::Present(Runner::Tmux(pane)),
                Observed::Gone { cause } => Observed::Gone { cause },
                Observed::Unobservable { cause } => Observed::Unobservable { cause },
            },
            TerminalHost::Herdr { herdr } => {
                let runner = Runner::Herdr(herdr.clone());
                match self.runner_pid(&runner)? {
                    Reading::Live(_) => Observed::Present(runner),
                    Reading::Gone => Observed::Gone {
                        cause: "hc-program-ended",
                    },
                    Reading::Unreadable { cause } => Observed::Unobservable { cause },
                }
            }
        })
    }

    pub(crate) fn runner_pid(&mut self, runner: &Runner) -> Result<Reading<u32>> {
        let herdr = match runner {
            Runner::Tmux(pane) => return self.pane_pid(pane),
            Runner::Herdr(herdr) => herdr,
        };
        match herdr.terminal.managed_live(&herdr.original, &herdr.attempt) {
            Ok(true) => Ok(Reading::Live(herdr.original.pid)),
            Ok(false) => self.read_managed_loss(herdr),
            Err(error) => Ok(Reading::Unreadable { cause: error.key() }),
        }
    }

    fn read_managed_loss<T>(&mut self, herdr: &HerdrOpened) -> Result<Reading<T>> {
        Ok(match self.read_managed_retirement(herdr)? {
            Ok(host::HerdrRetirement::Standing) => Reading::Unreadable {
                cause: "hc-program-mismatch",
            },
            Ok(_) => Reading::Gone,
            Err(cause) => Reading::Unreadable { cause },
        })
    }

    fn read_managed_retirement(
        &mut self,
        herdr: &HerdrOpened,
    ) -> Result<std::result::Result<host::HerdrRetirement, &'static str>> {
        let disposition = match herdr
            .terminal
            .managed_retirement(&herdr.original, &herdr.attempt)
        {
            Ok(disposition) => disposition,
            Err(error) => return Ok(Err(error.key())),
        };
        if !matches!(disposition, host::HerdrRetirement::Standing) {
            self.discharge(Discharge::HerdrProgram {
                opened: herdr.clone(),
                disposition: disposition.word(),
            })?;
        }
        Ok(Ok(disposition))
    }

    /// Stop only kernel identities this managed opening owns. The Herdr
    /// address itself has no compare-and-stop command.
    pub(crate) fn stop_managed_runner(
        &mut self,
        herdr: &HerdrOpened,
        identity: Option<&Identity>,
        owns: &dyn Fn(&str) -> bool,
    ) -> Result<&'static str> {
        let pending = match self.read_managed_retirement(herdr)? {
            Ok(host::HerdrRetirement::Standing) => true,
            Ok(_) => false,
            Err(cause) => return Ok(cause),
        };
        if !pending {
            if let Some(identity) = identity {
                self.read_process(identity)?;
            }
            return Ok("gone");
        }
        if !self.obligations.stands(&Obligation::HerdrProgram {
            opened: herdr.clone(),
        }) {
            return Ok("hc-terminal-not-standing");
        }
        if let Some(foreground) = identity
            && let Some(token) = self.standing_process(foreground)
        {
            match process::still_runs(foreground) {
                Reading::Live(_) => {
                    let binding = host::HerdrController {
                        terminal: herdr.terminal.clone(),
                        original: herdr.original.clone(),
                        foreground: foreground.clone(),
                    };
                    if let Err(error) = binding.require_attempt_foreground(&herdr.attempt) {
                        return Ok(error.key());
                    }
                    match self.stop_process(token, owns)?.answer() {
                        Stop::Stopped { .. } | Stop::AlreadyGone => {}
                        Stop::IdentityStale => return Ok("identity-stale"),
                        Stop::Timeout { .. } => return Ok("identity-timeout"),
                        Stop::Unreadable { .. } => return Ok("identity-unreadable"),
                    }
                }
                Reading::Gone => {
                    self.read_process(foreground)?;
                }
                Reading::Unreadable { cause } => return Ok(cause),
            }
        }
        match herdr.terminal.managed_live(&herdr.original, &herdr.attempt) {
            Ok(false) => {}
            Ok(true) => {
                if self.mixed() && identity.is_some() {
                    match observe::foreground(herdr.original.pid, owns, None) {
                        ProcessReading::Harness { identity: current }
                            if Some(&current) != identity =>
                        {
                            self.discharge(Discharge::HerdrProgram {
                                opened: herdr.clone(),
                                disposition: "replacement-preserved",
                            })?;
                            return Ok("gone");
                        }
                        ProcessReading::Unread { cause } => return Ok(cause),
                        _ => {}
                    }
                }
                if let Err(error) = herdr
                    .terminal
                    .require_managed_guard(&herdr.original, &herdr.attempt)
                {
                    return Ok(error.key());
                }
                self.add(Obligation::Process(herdr.original.clone()))?;
                let Some(token) = self.standing_process(&herdr.original) else {
                    return Ok("hc-original-not-standing");
                };
                match self.stop_process(token, &|_| false)?.answer() {
                    Stop::Stopped { .. } | Stop::AlreadyGone => {}
                    Stop::IdentityStale => return Ok("identity-stale"),
                    Stop::Timeout { .. } => return Ok("identity-timeout"),
                    Stop::Unreadable { .. } => return Ok("identity-unreadable"),
                }
            }
            Err(error) => return Ok(error.key()),
        }
        Ok(match self.read_managed_retirement(herdr)? {
            Ok(host::HerdrRetirement::Standing) => "hc-program-standing",
            Ok(_) => "gone",
            Err(cause) => cause,
        })
    }

    /// The recorded phase pane as it reads on its own server; one gone, or
    /// its server with it, discharges the recorded pane by that read.
    pub fn observe_pane(&mut self, opened: &OpenedPane) -> Result<Observed<Pane>> {
        self.observe_exact_pane(opened.tmux().expect("an item pane names tmux"))
    }

    fn observe_exact_pane(&mut self, opened: &crate::intent::TmuxOpened) -> Result<Observed<Pane>> {
        let observed = observe_tmux_pane(opened);
        if let Observed::Gone { .. } = &observed {
            self.discharge(Discharge::Pane {
                pane: PaneRef::of_opened(opened),
                end: PaneEnd::Gone,
            })?;
        }
        Ok(observed)
    }

    /// The standing pane of the set under the harness role as it reads on the
    /// server its key names among [`Self::sockets`], the socket `overseer`
    /// records before the ambient one: `None` where the set holds none;
    /// present as its token; gone, discharged by that read; or unobservable,
    /// standing.
    pub fn observe_target_pane(
        &mut self,
        overseer: Option<&Overseer>,
    ) -> Result<Option<Observed<Standing<Pane>>>> {
        let Some(key) = self.obligations.pane(Role::Harness) else {
            return Ok(None);
        };
        let fleet = super::fleet_view_matching(self.run.path, |_| false)?;
        let sockets = self.sockets(overseer, &fleet.lane_tmux_servers);
        Ok(Some(match observe_key(&sockets, &key)? {
            Observed::Present(pane) => match self.standing_pane(pane) {
                Ok(token) => Observed::Present(token),
                Err(_) => unreachable!("the pane read by its standing key stands"),
            },
            Observed::Gone { cause } => {
                self.discharge(Discharge::Pane {
                    pane: key,
                    end: PaneEnd::Gone,
                })?;
                Observed::Gone { cause }
            }
            Observed::Unobservable { cause } => Observed::Unobservable { cause },
        }))
    }

    /// The standing pane key `pane` is recorded under: its id and server, at
    /// the server's start or a start the record never knew.
    fn key_of(&self, pane: &Pane) -> Option<PaneRef> {
        self.obligations
            .pane_key(&pane.id, pane.server.pid as u64, Some(pane.server.start))
    }

    /// Discharge the recorded pane `pane` is, where one stands, by `end`.
    fn pane_end(&mut self, pane: &Pane, end: PaneEnd) -> Result<()> {
        if let Some(key) = self.key_of(pane) {
            self.discharge(Discharge::Pane { pane: key, end })?;
        }
        Ok(())
    }

    /// The pane's own process pid by exact id; the pane gone discharges it.
    pub fn pane_pid(&mut self, pane: &Pane) -> Result<Reading<u32>> {
        let read = host::pane_fields(&pane.server, &pane.id).map(|fields| fields.pid);
        if read == Reading::Gone {
            self.pane_end(pane, PaneEnd::Gone)?;
        }
        Ok(read)
    }

    /// Who holds the pane's terminal under `pane_pid`, through the one judge:
    /// a harness identity read here is added to the set, written, and
    /// returned as the recorded token.
    pub fn foreground_of(
        &mut self,
        pane_pid: u32,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
    ) -> Result<Foreground> {
        self.record_foreground(observe::foreground(pane_pid, owns, recorded))
    }

    fn record_foreground(&mut self, reading: ProcessReading) -> Result<Foreground> {
        let harness = match &reading {
            ProcessReading::Harness { identity } => {
                self.add(Obligation::Process(identity.clone()))?;
                Some(Recorded {
                    value: identity.clone(),
                })
            }
            ProcessReading::ShellsOnly
            | ProcessReading::HarnessUp
            | ProcessReading::ForegroundShell { .. }
            | ProcessReading::ForegroundOther { .. }
            | ProcessReading::Unread { .. } => None,
        };
        Ok(Foreground { reading, harness })
    }

    /// The process a runner's pane runs now, read by exact pane id through
    /// the one identity reader: added to the set, written, before the stop
    /// that follows; the pane gone discharges the pane.
    pub fn pane_process(&mut self, pane: &Pane) -> Result<Reading<Identity>> {
        let read = match host::pane_fields(&pane.server, &pane.id) {
            Reading::Live(fields) => process::identity(fields.pid),
            Reading::Gone => {
                self.pane_end(pane, PaneEnd::Gone)?;
                Reading::Gone
            }
            Reading::Unreadable { cause } => Reading::Unreadable { cause },
        };
        if let Reading::Live(id) = &read {
            self.add(Obligation::Process(id.clone()))?;
        }
        Ok(read)
    }

    /// One reading of a pane: who holds its terminal and what the screen says.
    /// A harness identity is written before capture and checked again after it.
    /// With `recorded`, only that identity is the harness. The pane gone
    /// discharges the pane; a host that does not answer is `Unreadable`.
    pub fn read_pane(
        &mut self,
        pane: &Pane,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
    ) -> Result<Reading<(Foreground, State)>> {
        Ok(self
            .read_pane_screen(pane, harness, owns, recorded)?
            .map(|(foreground, state, _)| (foreground, state)))
    }

    /// [`Operation::read_pane`] with the screen it judged, for a caller that
    /// records the screen beside a verdict it cannot act on.
    pub fn read_pane_screen(
        &mut self,
        pane: &Pane,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
    ) -> Result<Reading<(Foreground, State, String)>> {
        self.read_runner_screen(&Runner::Tmux(pane.clone()), harness, owns, recorded)
    }

    pub(crate) fn read_runner_screen(
        &mut self,
        runner: &Runner,
        harness: Harness,
        owns: &dyn Fn(&str) -> bool,
        recorded: Option<&Identity>,
    ) -> Result<Reading<(Foreground, State, String)>> {
        if let Runner::Herdr(herdr) = runner {
            let inspect = || observe::foreground(herdr.original.pid, owns, recorded);
            let (before, screen, after) =
                match herdr
                    .terminal
                    .managed_screen(&herdr.original, &herdr.attempt, inspect)
                {
                    Ok(Some(read)) => read,
                    Ok(None) => return self.read_managed_loss(herdr),
                    Err(error) => return Ok(Reading::Unreadable { cause: error.key() }),
                };
            if matches!(after, ProcessReading::Harness { .. }) && before != after {
                return Ok(Reading::Unreadable {
                    cause: "foreground-changed",
                });
            }
            let foreground = self.record_foreground(after)?;
            let state = observe::judge(&screen, harness, &foreground.reading, None);
            return Ok(Reading::Live((foreground, state, screen)));
        }
        let pid = match self.runner_pid(runner)? {
            Reading::Live(pid) => pid,
            Reading::Gone => return Ok(Reading::Gone),
            Reading::Unreadable { cause } => return Ok(Reading::Unreadable { cause }),
        };
        let foreground = self.foreground_of(pid, owns, recorded)?;
        let (screen, foreground) = match runner.capture() {
            Ok(screen) if foreground.harness.is_none() => (screen, foreground),
            capture => {
                // The pane can vanish during capture, or a shell can take
                // over and draw a prompt that looks like the composer.
                let after_pid = match self.runner_pid(runner)? {
                    Reading::Live(pid) => pid,
                    Reading::Gone => return Ok(Reading::Gone),
                    Reading::Unreadable { cause } => return Ok(Reading::Unreadable { cause }),
                };
                let Ok(screen) = capture else {
                    return Ok(Reading::Unreadable {
                        cause: "capture-failed",
                    });
                };
                if after_pid != pid {
                    return Ok(Reading::Unreadable {
                        cause: "pane-process-changed",
                    });
                }
                let reading = observe::foreground(after_pid, owns, recorded);
                let foreground = match reading {
                    ProcessReading::Harness { .. } if reading == foreground.reading => foreground,
                    ProcessReading::Harness { .. } => {
                        return Ok(Reading::Unreadable {
                            cause: "foreground-changed",
                        });
                    }
                    reading => Foreground {
                        reading,
                        harness: None,
                    },
                };
                (screen, foreground)
            }
        };
        let state = observe::judge(&screen, harness, &foreground.reading, None);
        Ok(Reading::Live((foreground, state, screen)))
    }

    /// Close the window the standing pane is in, `signalled` written before
    /// the kill, and discharge the pane by the close's own answer.
    pub fn close_window(&mut self, pane: Standing<Pane>) -> Result<Close> {
        self.check_pane_token(&pane)?;
        self.write_signal()?;
        let close = host::kill_window(pane.key());
        self.pane_end(pane.key(), PaneEnd::Close(close.clone()))?;
        Ok(close)
    }

    /// Close the standing pane alone by exact id, as `close_window` closes
    /// its window.
    pub fn close_pane(&mut self, pane: Standing<Pane>) -> Result<Close> {
        self.check_pane_token(&pane)?;
        self.write_signal()?;
        let close = host::kill_pane(pane.key());
        self.pane_end(pane.key(), PaneEnd::Close(close.clone()))?;
        Ok(close)
    }

    /// Keep the standing pane on its server once its harness exits. A
    /// controller's pane is kept so the session it holds outlives the
    /// harness: the dead-overseer recovery opens the successor in that
    /// session, and the retirement closes the dead pane's window. Worker
    /// starts poll with retention and then call [`Self::end_pane_retention`].
    pub fn keep_pane(&self, pane: &Standing<Pane>) -> std::result::Result<(), crate::Error> {
        self.check_pane_token(pane)?;
        host::keep_on_exit(pane.key())
    }

    /// End a startup's override and read an exited pane before its caller closes it.
    pub fn end_pane_retention(
        &self,
        pane: &Standing<Pane>,
        capture: bool,
    ) -> Result<Option<Result<Vec<String>>>> {
        self.check_pane_token(pane)?;
        let pane = pane.key();
        let dead = || {
            capture
                && matches!(
                    host::pane_state(&pane.server, &pane.id),
                    Reading::Live(host::PaneState::Dead(_))
                )
        };
        if !dead() {
            host::set_exit_retention(pane, false)?;
            if !dead() {
                return Ok(None);
            }
        }
        Ok(Some(host::capture(pane).map(|screen| {
            let mut lines = observe::screen_tail(&screen);
            lines.reverse();
            lines.truncate(6);
            let mut remaining = 512;
            for line in &mut lines {
                *line = line
                    .trim_end()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(remaining)
                    .collect();
                remaining -= line.chars().count();
            }
            lines.retain(|line| !line.is_empty());
            lines.reverse();
            lines
        })))
    }

    /// Close the window of the set's standing pane on the server
    /// [`Self::observe_target_pane`] reads it on: one
    /// present is killed by its token; one gone stands no more; none standing
    /// is no window to close; one the host did not answer for stands with
    /// that cause.
    pub fn close_target_window(&mut self, overseer: Option<&Overseer>) -> Result<WindowClose> {
        Ok(match self.observe_target_pane(overseer)? {
            None => WindowClose::Unrecorded,
            Some(Observed::Gone { cause }) => WindowClose::Gone { cause },
            Some(Observed::Present(pane)) => WindowClose::Window(self.close_window(pane)?),
            Some(Observed::Unobservable { cause }) => {
                if let Some(key) = self.obligations.pane(Role::Harness) {
                    self.discharge(Discharge::Pane {
                        pane: key,
                        end: PaneEnd::Close(Close::Unreadable {
                            cause: cause.to_owned(),
                        }),
                    })?;
                }
                WindowClose::Unobservable { cause }
            }
        })
    }

    /// The standing pane key the overseer record names, at any start.
    fn overseer_pane_key(&self, overseer: &Overseer) -> Option<PaneRef> {
        let (server, pane) = overseer_pane(overseer)?;
        self.obligations.pane_key(&pane, server, None)
    }

    pub(crate) fn mixed(&self) -> bool {
        self.obligations.record().mixed_reach().is_some()
    }

    /// How this operation closes a tmux pane it retires, chosen once from
    /// its recorded reach and op.
    pub(crate) fn pane_retirement(&self) -> PaneRetirement {
        if self.mixed() {
            PaneRetirement::DeadOnly
        } else if self.transfer().is_some() {
            PaneRetirement::Pane
        } else {
            PaneRetirement::Window
        }
    }

    /// Retire the standing pane as [`Self::pane_retirement`] chooses.
    pub(crate) fn retire_pane(&mut self, pane: Standing<Pane>) -> Result<WindowClose> {
        match self.pane_retirement() {
            PaneRetirement::DeadOnly => self.close_retired_pane(pane),
            PaneRetirement::Pane => Ok(WindowClose::Window(self.close_pane(pane)?)),
            PaneRetirement::Window => Ok(WindowClose::Window(self.close_window(pane)?)),
        }
    }

    pub(crate) fn preserves_destination_shell(&self) -> bool {
        matches!(
            self.obligations.record().mixed_reach(),
            Some(crate::intent::MixedReach::HerdrToTmux { .. })
        )
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "retirement closes the exact dead predecessor through its recorded pane token"
    )]
    fn close_retired_pane(&mut self, pane: Standing<Pane>) -> Result<WindowClose> {
        self.check_pane_token(&pane)?;
        self.write_signal()?;
        let (end, disposition) = match host::close_dead_pane(pane.key()) {
            host::RetiredPane::Closed => (
                PaneEnd::Close(Close::Closed),
                WindowClose::Window(Close::Closed),
            ),
            host::RetiredPane::Gone { cause } => (PaneEnd::Gone, WindowClose::Gone { cause }),
            host::RetiredPane::Preserved => (PaneEnd::Preserved, WindowClose::Preserved),
            host::RetiredPane::Unreadable { cause } => {
                let close = Close::Unreadable { cause };
                (PaneEnd::Close(close.clone()), WindowClose::Window(close))
            }
        };
        self.pane_end(pane.key(), end)?;
        Ok(disposition)
    }

    /// The failed runner publishes nothing. Return the predecessor pane to
    /// the controller record that still names it as the next recovery's
    /// session anchor.
    pub(crate) fn return_recovery_pane(&mut self, overseer: &Overseer) -> Result<()> {
        if let Some(binding) = overseer.herdr()? {
            let _ = self.read_herdr_retirement(&binding)?;
        }
        if let Some(key) = self.overseer_pane_key(overseer) {
            self.discharge(Discharge::Pane {
                pane: key,
                end: PaneEnd::ReturnedForRecovery,
            })?;
        }
        Ok(())
    }

    /// Close the predecessor's window on the server the record names, by its
    /// recorded socket, through the standing token for its pane; a record
    /// with no server start names a pane this runtime cannot prove is the one
    /// it means, so nothing is closed. Another server answering on that
    /// socket, or none with the recorded server's process gone, proves the
    /// window gone with its server, discharged by that read.
    pub fn close_overseer_window(&mut self, overseer: &Overseer) -> Result<WindowClose> {
        if let Some(binding) = overseer.herdr()? {
            return Ok(match self.read_predecessor_herdr(&binding)? {
                Ok(host::HerdrRetirement::Standing) => WindowClose::Unobservable {
                    cause: "hc-foreground-live",
                },
                Ok(disposition) => WindowClose::Herdr {
                    disposition: disposition.word(),
                },
                Err(cause) => WindowClose::Unobservable { cause },
            });
        }
        let Some(key) = self.overseer_pane_key(overseer) else {
            return Ok(WindowClose::Unrecorded);
        };
        let Some(server_start) = overseer.extra.get("server_start").and_then(pid_value) else {
            return Ok(WindowClose::Unobservable {
                cause: "server-start-unrecorded",
            });
        };
        let source = match self.obligations.record().mixed_reach() {
            Some(crate::intent::MixedReach::TmuxToHerdr { predecessor, .. }) => Some(predecessor),
            _ => None,
        };
        let observed = if let Some(source) = source {
            match server_at(
                std::slice::from_ref(&source.socket),
                key.server,
                Some(server_start),
            ) {
                Observed::Present(server) => observe_pane_state(&server, &key.pane),
                Observed::Gone { cause } => Observed::Gone { cause },
                Observed::Unobservable { cause } => Observed::Unobservable { cause },
            }
        } else {
            let named = self.run.reach.socket.as_deref();
            match controller_socket(overseer, named)
                .and_then(|s| host::recorded_server(&s, key.server))
            {
                Ok(server) if server.pid as u64 == key.server && server.start == server_start => {
                    observe_pane_state(&server, &key.pane)
                }
                Ok(_) => Observed::Gone {
                    cause: "server-replaced",
                },
                Err(e) => match unanswering(key.server, None, Some(&e)) {
                    Observed::Gone { cause } => Observed::Gone { cause },
                    Observed::Unobservable { cause } => Observed::Unobservable { cause },
                    Observed::Present(_) => unreachable!("unanswering never returns a pane"),
                },
            }
        };
        Ok(match observed {
            Observed::Present(
                host::PaneState::Running(host::PaneFields { pane, .. })
                | host::PaneState::Dead(pane),
            ) => {
                let token = self
                    .standing_pane(pane)
                    .unwrap_or_else(|_| unreachable!("the pane read by its standing key stands"));
                self.retire_pane(token)?
            }
            Observed::Gone { cause } => {
                self.discharge(Discharge::Pane {
                    pane: key,
                    end: PaneEnd::Gone,
                })?;
                WindowClose::Gone { cause }
            }
            Observed::Unobservable { cause } => {
                self.discharge(Discharge::Pane {
                    pane: key,
                    end: PaneEnd::Close(Close::Unreadable {
                        cause: cause.to_owned(),
                    }),
                })?;
                WindowClose::Unobservable { cause }
            }
        })
    }

    /// A predecessor stop that read unreadable before it sent any signal
    /// leaves the predecessor as it was: its identity and its window return
    /// to the record they came from, each discharged `not-signalled` by that
    /// answer. `true` where `stopped` was such a stop.
    pub fn release_retirement(&mut self, overseer: &Overseer, stopped: &Stopped) -> Result<bool> {
        let Stop::Unreadable {
            signalled: false, ..
        } = &stopped.answer
        else {
            return Ok(false);
        };
        self.discharge(Discharge::Process {
            identity: stopped.identity.clone(),
            end: ProcessEnd::NotSignalled,
        })?;
        if let Some(key) = self.overseer_pane_key(overseer) {
            self.discharge(Discharge::Pane {
                pane: key,
                end: PaneEnd::NotSignalled,
            })?;
        }
        Ok(true)
    }

    /// The proof for a predecessor whose record carries no identity; its pane
    /// read gone on the proven server discharges the predecessor's pane
    /// where the set holds it.
    pub fn terminal_proof(&mut self, overseer: &Overseer) -> Result<Proof> {
        let target = overseer_target_of(&self.run.settings.harness_binaries, overseer)?;
        let proof = proof_of(overseer, target.as_ref(), self.run.reach.socket.as_deref());
        if let Proof::Proven { by: "pane-gone" } = &proof
            && let Some(key) = self.overseer_pane_key(overseer)
        {
            self.discharge(Discharge::Pane {
                pane: key,
                end: PaneEnd::Gone,
            })?;
        }
        Ok(proof)
    }

    pub(crate) fn return_transfer_predecessor(
        &mut self,
        progress: TmuxTransfer,
        by: &str,
    ) -> Result<()> {
        self.obligations.return_predecessor(by);
        self.record_transfer(progress)
    }

    pub(crate) fn transfer_stop_binding_matches(&self, overseer: &Overseer) -> Result<bool> {
        let progress = self.obligations.transfer();
        if let Some(reach) = self.obligations.record().mixed_reach()
            && !mixed_predecessor_matches(reach, overseer)?
        {
            return Ok(false);
        }
        if progress
            .predecessor
            .as_ref()
            .is_some_and(|recorded| predecessor_identity(overseer).as_ref() != Some(recorded))
        {
            return Ok(false);
        }
        if matches!(progress.stop, TransferStop::Sent | TransferStop::Uncertain) {
            let recorded = self.obligations.record();
            let handles = Obligations::of_overseer(overseer)?;
            return Ok(handles
                .record()
                .standing_obligations()
                .all(|handle| recorded.role_of(handle) == Some(Role::Predecessor)));
        }
        Ok(true)
    }

    /// The tmux predecessor's retirement where this operation's recorded
    /// reach has one: the one read every step of a tmux-to-Herdr transfer
    /// takes of its predecessor.
    pub(crate) fn read_predecessor_tmux(&self) -> Option<TmuxRetirement> {
        use crate::intent::MixedReach;
        match self.obligations.record().mixed_reach()? {
            MixedReach::TmuxToHerdr {
                predecessor,
                pane,
                worker,
                ..
            } => Some(read_dedicated_tmux(
                endpoint_server(predecessor),
                pane,
                worker,
            )),
            MixedReach::HerdrToTmux { .. } | MixedReach::HerdrToHerdr { .. } => None,
        }
    }

    /// Record the stop attempt before spawning the signal command. A
    /// first provably unsent result returns the exact handles in the same
    /// write as the abort. A later unsent result leaves earlier evidence.
    pub(crate) fn stop_transfer_predecessor(
        &mut self,
        overseer: &Overseer,
        identity: &Identity,
        owns: &dyn Fn(&str) -> bool,
    ) -> Result<Stop> {
        if !self.transfer_stop_binding_matches(overseer)? {
            return Err(Error::refused("predecessor-binding-changed", &[]));
        }
        let grace = self.run.close_grace.get()?;
        let mut progress = self.obligations.transfer();
        let guard = host::GroupGuard::start()
            .map_err(|error| error.to_string())
            .and_then(|guard| match process::identity(guard.process_id()) {
                Reading::Live(group) => Ok((guard, group)),
                Reading::Gone => Err("stop-guard-ended".to_owned()),
                Reading::Unreadable { cause } => Err(cause.to_owned()),
            });
        let (guard, group) = match guard {
            Ok(guard) => guard,
            Err(cause) => {
                if progress.stop == TransferStop::Unsent {
                    progress.stop = TransferStop::ProvedUnsent;
                    progress.abort = Some(TransferAbort::new("predecessor-unreadable", &cause));
                    self.return_transfer_predecessor(progress, "not-signalled")?;
                }
                return Ok(Stop::Unreadable {
                    pid: identity.pid,
                    cause,
                    signalled: false,
                });
            }
        };
        progress.predecessor = Some(identity.clone());
        let previous = progress.clone();
        debug_assert!(progress.abort.is_none());
        progress.stop_in_progress = true;
        progress.execution = Some(TransferExecution::Guarded {
            group: group.clone(),
        });
        progress.job_ended_ms = None;
        if progress.stop == TransferStop::Unsent {
            progress.stop = TransferStop::Uncertain;
        }
        self.obligations.extend(Obligations::of_overseer(overseer)?);
        let token = self
            .standing_process(identity)
            .ok_or_else(|| Error::refused("predecessor-not-standing", &[]))?;
        self.check_process_token(&token)?;
        self.obligations.update_transfer(progress.clone());
        self.write_signal()?;

        let guard_proof = match self.obligations.record().mixed_reach() {
            Some(
                crate::intent::MixedReach::HerdrToTmux { predecessor, .. }
                | crate::intent::MixedReach::HerdrToHerdr { predecessor, .. },
            ) => predecessor.require_retirement_target(),
            Some(crate::intent::MixedReach::TmuxToHerdr { .. }) | None => self
                .read_predecessor_tmux()
                .map_or(Ok(()), |reading| reading.require(false)),
        };
        let answer = match guard_proof {
            Ok(_) => process::stop_tree_in(token.key(), owns, grace, Some(&guard))?,
            Err(error) => Stop::Unreadable {
                pid: identity.pid,
                cause: error.key().to_owned(),
                signalled: false,
            },
        };
        // Keep the pipe armed on the normal path too. An unanswered helper
        // can leave another process in the group even after its call ends.
        drop(guard);
        let deadline = self.verify_deadline()?;
        loop {
            match super::job::group_reading(&group) {
                Reading::Gone => {
                    progress.execution = Some(TransferExecution::Ended);
                    progress.stop_in_progress = false;
                    break;
                }
                Reading::Live(()) if self.now() < deadline => self.pause(),
                Reading::Live(()) | Reading::Unreadable { .. } => break,
            }
        }
        match &answer {
            Stop::Unreadable {
                cause,
                signalled: false,
                ..
            } if previous.stop == TransferStop::Unsent => {
                progress.stop = TransferStop::ProvedUnsent;
                progress.abort = Some(TransferAbort::new("predecessor-unreadable", cause));
                self.return_transfer_predecessor(progress, "not-signalled")?;
                return Ok(answer);
            }
            Stop::Stopped { .. } | Stop::Timeout { .. } => progress.stop = TransferStop::Sent,
            Stop::AlreadyGone
            | Stop::IdentityStale
            | Stop::Unreadable {
                signalled: false, ..
            } => {
                progress = previous;
            }
            Stop::Unreadable {
                signalled: true, ..
            } => {}
        }
        if matches!(answer, Stop::Stopped { .. } | Stop::AlreadyGone) {
            self.obligations.discharge(Discharge::Process {
                identity: identity.clone(),
                end: ProcessEnd::Stop(answer.clone()),
            });
        }
        self.record_transfer(progress)?;
        if matches!(answer, Stop::IdentityStale) {
            self.note_stale(identity)?;
        }
        Ok(answer)
    }

    /// Stop the standing identity and the processes `owns` names below it
    /// exactly, `signalled` written before the first signal, and discharge
    /// the identity by the stop's own answer: stopped or already gone settles
    /// it, a timeout or an unreadable read leaves it standing with the cause,
    /// a pid now holding another process is one stale reading.
    pub fn stop_process(
        &mut self,
        target: Standing<Identity>,
        owns: &dyn Fn(&str) -> bool,
    ) -> Result<Stopped> {
        self.check_process_token(&target)?;
        let id = target.key().clone();
        self.write_signal()?;
        let answer = process::stop_tree(&id, owns, self.run.close_grace.get()?)?;
        match &answer {
            Stop::IdentityStale => {
                self.note_stale(&id)?;
            }
            Stop::Stopped { .. }
            | Stop::AlreadyGone
            | Stop::Timeout { .. }
            | Stop::Unreadable { .. } => {
                self.discharge(Discharge::Process {
                    identity: id.clone(),
                    end: ProcessEnd::Stop(answer.clone()),
                })?;
            }
        }
        Ok(Stopped {
            identity: id,
            answer,
        })
    }

    /// already over. `Some(cause)` where one outlived its grace or could not
    /// be read. A moved intent retries this sweep on its own set alone:
    /// nothing the lane names now is read here.
    pub fn stop_standing_processes(
        &mut self,
        owns: &dyn Fn(&str) -> bool,
        wake: Option<&Identity>,
    ) -> Result<Option<String>> {
        let mut held: Option<String> = None;
        for id in self.obligations.standing_processes() {
            if self.stale.contains(&id) {
                continue;
            }
            let Some(token) = self.standing_process(&id) else {
                continue;
            };
            let stopped = self.stop_process(token, owns)?;
            match stopped.answer() {
                Stop::Stopped { .. } | Stop::AlreadyGone => {}
                Stop::IdentityStale if wake == Some(&id) => {
                    self.discharge(Discharge::Process {
                        identity: id.clone(),
                        end: ProcessEnd::Read(process::still_runs(&id)),
                    })?;
                }
                Stop::IdentityStale => {}
                Stop::Timeout { .. } => {
                    held.get_or_insert_with(|| "wake-timeout".to_owned());
                }
                Stop::Unreadable { cause, .. } => {
                    held.get_or_insert_with(|| cause.clone());
                }
            }
        }
        Ok(held)
    }

    /// Close every standing addressable pane of the set by its full key, on
    /// the server the key names at the caller's sockets:
    /// a pane present is killed by exact id through its token; one gone, or
    /// on a server gone or replaced at the key's pid,
    /// is discharged by that read; one the host does not answer for stands.
    /// A pane id is never reused within a server's lifetime, so the key
    /// names the pane the set recorded and no other. The one close a moved
    /// intent retries on its own set with: nothing the target names now is
    /// read.
    pub fn close_standing_panes(&mut self, overseer: Option<&Overseer>) -> Result<()> {
        let fleet = super::fleet_view_matching(self.run.path, |_| false)?;
        let sockets = self.sockets(overseer, &fleet.lane_tmux_servers);
        for key in self.obligations.standing_panes() {
            match observe_key(&sockets, &key)? {
                Observed::Present(pane) => {
                    if let Ok(token) = self.standing_pane(pane) {
                        let _ = self.close_pane(token)?;
                    }
                }
                Observed::Gone { .. } => {
                    self.discharge(Discharge::Pane {
                        pane: key,
                        end: PaneEnd::Gone,
                    })?;
                }
                Observed::Unobservable { .. } => {}
            }
        }
        Ok(())
    }

    /// Read the standing process `id` through the one identity reader,
    /// signalling nothing, and discharge it by that read: a reconcile's read
    /// of a process the set holds.
    pub fn read_process_end(&mut self, id: &Identity) -> Result<Reading<Identity>> {
        let read = process::still_runs(id);
        self.discharge(Discharge::Process {
            identity: id.clone(),
            end: ProcessEnd::Read(read.clone()),
        })?;
        Ok(read)
    }

    /// Send Copilot `C-c` then `/exit` on the standing pane and wait up to the
    /// close grace, on the injected clock, for it to exit, so it writes its
    /// session totals. The keystrokes are a signal, written before they are
    /// sent. Best effort: the stop that follows ends a pane that stands.
    pub fn copilot_exit(&mut self, pane: &Standing<Pane>) -> Result<()> {
        self.check_pane_token(pane)?;
        self.write_signal()?;
        let pane = pane.key();
        let _ = host::send_key(pane, "C-c");
        let _ = host::send_line(pane, "/exit");
        let deadline = self.now() + self.run.close_grace.get()?;
        while self.now() < deadline {
            if host::pane_fields(&pane.server, &pane.id) == Reading::Gone {
                break;
            }
            self.sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Wait for the process that handed this intent to the job to exit,
    /// within the launch bound: the pane about to be retired is its own as
    /// often as not. A caller still live past the bound, or one that cannot
    /// be read, holds the succession no longer.
    pub fn await_caller_gone(&self) -> Result<()> {
        let Some(caller) = super::read_intent(self.run.path, &self.intent_id)?.handed_from else {
            return Ok(());
        };
        let Ok(pid) = u32::try_from(caller.pid) else {
            return Ok(());
        };
        let identity = Identity {
            pid,
            start: caller.start,
        };
        let deadline = self.now() + self.run.settings.verify.get()?;
        while self.now() < deadline {
            match process::still_runs(&identity) {
                Reading::Live(_) => self.sleep(POLL),
                Reading::Gone | Reading::Unreadable { .. } => break,
            }
        }
        Ok(())
    }

    /// The absolute local CLI and the help facts that permit a worker's
    /// confined route. Read before orch takes its admission lock.
    pub fn copilot_launch(configured: Option<&Path>) -> Result<crate::confine::CopilotLaunch> {
        crate::confine::CopilotLaunch::read(configured, true)
    }

    pub fn export_pi_sign_in(
        &self,
        home: &Path,
        binary: &Path,
        model: Option<&str>,
        scratch: &Path,
    ) -> Result<crate::accounts::renewal::PiSignIn> {
        crate::accounts::renewal::export_pi_sign_in(home, binary, model, scratch)
    }

    pub fn pi_sign_in_root(&self) -> Result<PathBuf> {
        crate::confine::pi_sign_in_root()?
            .ok_or_else(|| Error::refused("pi-sign-in-store-missing", &[]))
    }

    pub fn pi_resume_file(dir: &Path, cwd: &Path, id: &str) -> Reading<session::ResumeFile> {
        session::pi_resume_file(dir, cwd, id)
    }

    /// Pi can draw its composer before persisting a transcript.
    pub fn pi_session_floor(&self) -> Result<SessionFloor> {
        Ok(SessionFloor::Fixed(session::fresh_session_id()?))
    }

    pub fn pi_session_dir(&self, home: &Path, cwd: &Path) -> Result<PathBuf> {
        crate::effects::prepare::gate::pi_session_dir(home, cwd)
    }

    pub fn appeared_pi_session(
        &self,
        dir: &Path,
        cwd: &Path,
        opened: &OpenedPane,
    ) -> Result<Binding> {
        let since = UNIX_EPOCH + Duration::from_millis(opened.since_ms);
        self.wait_for_session(|| {
            appeared_binding(session::pi_new_leads(dir, cwd, since, &opened.baseline))
        })
    }

    /// Mint the session id where the harness and its executable take one, else read the
    /// baseline of lead sessions for `cwd` under `home`. A store with no root
    /// is an empty baseline; one that could not be read refuses before any
    /// window opens.
    pub fn session_floor(
        &self,
        harness: Harness,
        home: &Path,
        cwd: &Path,
        copilot: Option<&crate::confine::CopilotLaunch>,
    ) -> Result<SessionFloor> {
        let fixed = match harness {
            Harness::Copilot => {
                copilot.is_some_and(crate::confine::CopilotLaunch::fixes_session_id)
            }
            Harness::Claude | Harness::Codex | Harness::Pi => harness.fixes_session_id(),
        };
        if fixed {
            return Ok(SessionFloor::Fixed(session::fresh_session_id()?));
        }
        session_baseline(session::lead_ids(harness, home, cwd))
    }

    /// The one lead session for `cwd` under `home` that appeared since the
    /// window opened and stood in no baseline before it: a neighbour in the
    /// same home and directory is never a candidate. A set read whole or not
    /// at all; an unread candidate binds nothing and names its cause. A
    /// harness ready at its composer may write its session moments later
    /// (Codex its rollout), so none found is read again within the launch
    /// bound before it binds nothing.
    pub fn appeared_session(
        &self,
        harness: Harness,
        home: &Path,
        cwd: &Path,
        opened: &OpenedPane,
    ) -> Result<Binding> {
        self.wait_for_session(|| self.appeared_now(harness, home, cwd, opened))
    }

    fn wait_for_session(&self, read: impl Fn() -> Binding) -> Result<Binding> {
        let deadline = self.now() + self.run.settings.verify.get()?;
        loop {
            match read() {
                Binding::Absent if self.now() < deadline => self.sleep(POLL),
                binding => return Ok(binding),
            }
        }
    }

    /// The session file the id `id` names for `cwd` under `home`, bound once
    /// the harness writes it: a harness that writes its file at its first
    /// turn writes it moments after the brief is typed, so none found is
    /// read again within the launch bound before it binds nothing.
    pub fn id_session(
        &self,
        harness: Harness,
        home: &Path,
        cwd: &Path,
        id: &str,
    ) -> Result<Binding> {
        let deadline = self.now() + self.run.settings.verify.get()?;
        loop {
            match session::fixed_id_file(harness, home, cwd, id) {
                Reading::Live(file) => {
                    return Ok(Binding::Bound(BoundSession {
                        session_id: id.to_owned(),
                        file: file.display().to_string(),
                    }));
                }
                Reading::Gone if self.now() < deadline => self.sleep(POLL),
                Reading::Gone => return Ok(Binding::Absent),
                Reading::Unreadable { cause } => return Ok(Binding::Unreadable { cause }),
            }
        }
    }

    /// One read of [`Operation::appeared_session`]'s leads, with no wait: the
    /// one bound, none yet, two or more that nothing tells apart, or a set
    /// not read whole.
    pub(crate) fn appeared_now(
        &self,
        harness: Harness,
        home: &Path,
        cwd: &Path,
        opened: &OpenedPane,
    ) -> Binding {
        let since = UNIX_EPOCH + Duration::from_millis(opened.since_ms);
        appeared_binding(session::new_leads(
            harness,
            home,
            cwd,
            since,
            &opened.baseline,
        ))
    }

    /// Type `text` and Enter into the standing pane: the held brief delivered
    /// to the runner at its composer. The `delivering` phase is written
    /// once the line is loaded and before the paste, so a repeat after a
    /// crash or an unanswered paste reads the brief as possibly delivered
    /// and never pastes twice, while a line refused before the paste leaves
    /// the phase where it stood for a repeat to deliver. No obligation
    /// changes: the pane and its process stand as before.
    pub fn deliver(
        &mut self,
        pane: &Standing<Pane>,
        text: &str,
        delivering: Phase,
    ) -> Result<Delivery> {
        Ok(self
            .deliver_checked(pane, text, delivering, |_| Ok(Ok::<(), Infallible>(())))?
            .unwrap_or_else(|never| match never {}))
    }

    fn deliver_checked<E>(
        &mut self,
        pane: &Standing<Pane>,
        text: &str,
        delivering: Phase,
        before_paste: impl FnOnce(&mut Self) -> Result<std::result::Result<(), E>>,
    ) -> Result<std::result::Result<Delivery, E>> {
        self.check_pane_token(pane)?;
        let loaded = match host::load_line(pane.key(), text) {
            Ok(loaded) => loaded,
            Err(e) => return Ok(Ok(Delivery::Unsent(e))),
        };
        if let Err(refusal) = before_paste(self)? {
            return Ok(Err(refusal));
        }
        self.record_phase(delivering)?;
        Ok(Ok(match loaded.paste() {
            Ok(()) => Delivery::Pasted,
            Err(e) => Delivery::Unanswered(e),
        }))
    }

    pub(crate) fn deliver_runner<E>(
        &mut self,
        runner: &Runner,
        identity: Option<&Identity>,
        text: &str,
        delivering: Phase,
        before_paste: impl FnOnce(&mut Self) -> Result<std::result::Result<(), E>>,
    ) -> Result<std::result::Result<Delivery, E>> {
        let herdr = match runner {
            Runner::Tmux(pane) => {
                return match self.standing_pane(pane.clone()) {
                    Ok(token) => self.deliver_checked(&token, text, delivering, before_paste),
                    Err(_) => Ok(Ok(Delivery::Unsent(Error::refused(
                        "pane-not-standing",
                        &[],
                    )))),
                };
            }
            Runner::Herdr(herdr) => herdr,
        };
        let Some(identity) = identity.filter(|id| self.standing_process(id).is_some()) else {
            return Ok(Ok(Delivery::Unsent(Error::refused(
                "hc-foreground-not-standing",
                &[],
            ))));
        };
        let binding = host::HerdrController {
            terminal: herdr.terminal.clone(),
            original: herdr.original.clone(),
            foreground: identity.clone(),
        };
        if !self.obligations.stands(&Obligation::HerdrProgram {
            opened: herdr.clone(),
        }) {
            return Ok(Ok(Delivery::Unsent(Error::refused(
                "hc-terminal-not-standing",
                &[],
            ))));
        }
        if let Err(error) = binding.require_attempt_foreground(&herdr.attempt) {
            return Ok(Ok(Delivery::Unsent(error)));
        }
        if let Err(refusal) = before_paste(self)? {
            return Ok(Err(refusal));
        }
        let saved = self
            .phase
            .clone()
            .ok_or_else(|| Error::refused("hc-delivery-phase-unrecorded", &[]))?;
        self.record_phase(delivering)?;
        Ok(Ok(
            match herdr
                .terminal
                .send_attempt(&herdr.original, identity, &herdr.attempt, text)
            {
                Ok(()) => Delivery::Pasted,
                Err(error) if host::paste_was_unsent(&error) => {
                    self.record_phase(saved)?;
                    Delivery::Unsent(error)
                }
                Err(error) => Delivery::Unanswered(error),
            },
        ))
    }

    /// The user turns the session file `file` records.
    pub fn user_turns(&self, harness: Harness, file: &Path) -> Result<u64> {
        Ok(session::user_turns(harness, file)? as u64)
    }
}

/// How a brief's paste went: pasted, refused before anything reached the
/// pane, or asked with no answer, the text possibly in the pane.
pub enum Delivery {
    Pasted,
    Unsent(crate::Error),
    Unanswered(crate::Error),
}

/// Read the pane an adoption names and record the controller in it: the
/// harness identity in the pane's foreground, through the one judge,
/// never the caller's word for it. A record naming
/// another session refuses `overseer-live` while that session's identity
/// reads live, or its pane stands on the proven server holding anything
/// but shells with no identity recorded; one it cannot read refuses
/// `overseer-unreadable`; one nothing
/// resolves refuses `predecessor-unproven`. A request naming neither the
/// permission nor its words records the posture that harness was launched
/// under ([`launched_posture`]), keeping the recorded one where those words
/// cannot be read on the process the record names ([`adopted_posture`]);
/// one naming either records the pair it states ([`stated_posture`]). A
/// Claude adoption records the config dir that process runs on and whether
/// it names it ([`adopted_home`]), with a `home-unread` notice where nothing
/// read for that process gives its mode. The one
/// read-then-record operation of the fleet: no intent, so no
/// handle, and nothing it reads is an obligation.
pub fn adopt_controller(
    path: &Path,
    r: &AdoptController,
    settings: &EngineSettings,
    locking: Locking,
) -> Result<ControllerAdopted> {
    adopt_on(
        path,
        r,
        adopt_target(r)?,
        Unnamed::Launched,
        None,
        settings,
        locking,
    )
}

/// The harness identity [`adopt_controller`] would bind for `r`, with no
/// label and no record written. Jarvis Start uses it to judge the requested
/// PID before a Herdr adoption needs the terminal's working folder.
pub fn check_adoption(
    path: &Path,
    r: &AdoptController,
    settings: &EngineSettings,
) -> Result<Identity> {
    let plan = adoption_plan(
        path,
        r,
        adopt_target(r)?,
        Unnamed::Launched,
        None,
        settings,
        AdoptionMode::Check,
    )?;
    Ok(plan.read.identity)
}

/// The pane or the Herdr terminal on the selected core a request names.
fn adopt_target(r: &AdoptController) -> Result<AdoptHost> {
    Ok(match &r.terminal {
        Some(address) if r.pane.is_empty() && r.socket.is_none() => {
            AdoptHost::Herdr(host::HerdrTerminal::local(address.clone())?)
        }
        Some(_) => return Err(Error::refused("adoption-target-ambiguous", &[])),
        None => AdoptHost::Tmux(None, None),
    })
}

/// The posture an adoption records where its request names neither the
/// permission nor its words.
#[derive(Clone, Copy)]
enum Unnamed {
    /// The one the harness in the pane runs under: the mode a Claude
    /// harness last stated in its rows, the words any other harness was
    /// launched with.
    Launched,
    /// The one the record keeps: a heal of the pane it already names.
    Kept,
}

enum AdoptHost {
    Tmux(Option<host::Server>, Option<Identity>),
    Herdr(host::HerdrTerminal),
    Caller(host::HerdrController),
}

enum AdoptionMode {
    Check,
    Apply,
}

/// Both direct and caller-derived adoption run the same guarded store path.
fn adopt_on(
    path: &Path,
    r: &AdoptController,
    host: AdoptHost,
    unnamed: Unnamed,
    registered: Option<Kept>,
    settings: &EngineSettings,
    locking: Locking,
) -> Result<ControllerAdopted> {
    let plan = adoption_plan(
        path,
        r,
        host,
        unnamed,
        registered,
        settings,
        AdoptionMode::Apply,
    )?;
    if let AdoptionHostRead::Herdr(binding) = &plan.read.host {
        binding.label_for_adoption()?;
    }
    // The hook writes a session's rows only where their directory stands,
    // which nothing else makes in a checkout with no fleet yet, so a
    // controller adopted unread would never read its mode.
    if Harness::parse(&plan.request.harness) == Some(Harness::Claude)
        && let Some(dir) = plan.request.session_rows.as_deref().and_then(Path::parent)
    {
        std::fs::create_dir_all(dir)
            .map_err(|e| Error::io("create session rows directory", dir, e))?;
    }
    let read = Recorded { value: plan.read };
    let mut adopted = super::adoption::apply_adoption(
        path,
        &plan.request,
        &read,
        plan.permission_unread,
        plan.overseer.as_ref(),
        &settings.account_state,
        locking,
    )?;
    if let Some(cause) = plan.permission_unread {
        adopted.notices.push(format!(
            "permission-unread pane={} cause={cause}",
            plan.pane
        ));
    }
    if let Some(cause) = plan.home_unread {
        adopted
            .notices
            .push(format!("home-unread pane={} cause={cause}", plan.pane));
    }
    Ok(adopted)
}

/// What an adoption read and judged, before its label and its one write.
struct AdoptionPlan {
    /// The request the record takes, its read cwd and posture filled in.
    request: AdoptController,
    read: AdoptionRead,
    /// Why the controller's permission could not be read, which the
    /// record carries in place of a posture.
    permission_unread: Option<&'static str>,
    /// The controller the record held when it was read.
    overseer: Option<Overseer>,
    home_unread: Option<&'static str>,
    pane: String,
}

/// Every read and refusal of an adoption, writing nothing.
fn adoption_plan(
    path: &Path,
    r: &AdoptController,
    host: AdoptHost,
    unnamed: Unnamed,
    registered: Option<Kept>,
    settings: &EngineSettings,
    mode: AdoptionMode,
) -> Result<AdoptionPlan> {
    crate::journal::journal_kind(path, "adopt-controller")?;
    let fleet = fleet_view(path)?;
    let overseer = fleet.overseer;
    let harness = Harness::named(&r.harness)?;
    let request;
    let mut r = r;
    let (identity, host, pane, same) = match host {
        AdoptHost::Tmux(confirmed, expected) => {
            if !is_pane_id(&r.pane) {
                return Err(Error::refused("pane-invalid", &[("pane", &r.pane)]));
            }
            let socket = match &r.socket {
                Some(socket) => socket.clone(),
                None => caller_socket()?,
            };
            let server = match confirmed {
                Some(server) => server,
                None => host::server(&socket)?,
            };
            let fields = pane_read(&server, &r.pane)?;
            let identity = selected_foreground(settings, harness, &r.pane, fields.pid)?;
            if expected.is_some_and(|expected| expected != identity) {
                return Err(Error::refused(
                    "registration-process-moved",
                    &[("pane", &r.pane)],
                ));
            }
            let same = overseer
                .as_ref()
                .is_some_and(|o| names_pane(o, server.pid, server.start, &r.pane));
            let read = AdoptionHostRead::Tmux {
                server: server.pid as u64,
                server_start: server.start,
                socket: socket.display().to_string(),
                window: fields.pane.window,
            };
            (identity, read, r.pane.clone(), same)
        }
        AdoptHost::Herdr(terminal) => {
            let (binding, reported_cwd) = terminal.controller_candidate(|pid| {
                selected_foreground(settings, harness, terminal.address.as_str(), pid)
            })?;
            if r.cwd.is_none() && matches!(mode, AdoptionMode::Apply) {
                let cwd = std::fs::read_link(format!("/proc/{}/cwd", binding.foreground.pid))
                    .ok()
                    .or(reported_cwd)
                    .filter(|cwd| cwd.is_absolute() && cwd.is_dir())
                    .filter(|_| {
                        matches!(process::still_runs(&binding.foreground), Reading::Live(_))
                    })
                    .ok_or_else(|| {
                        Error::refused(
                            "hc-cwd-unreadable",
                            &[("terminal", terminal.address.as_str())],
                        )
                    })?;
                request = AdoptController {
                    cwd: Some(cwd.display().to_string()),
                    ..r.clone()
                };
                r = &request;
            }
            herdr_adoption(overseer.as_ref(), binding)?
        }
        AdoptHost::Caller(binding) => herdr_adoption(overseer.as_ref(), binding)?,
    };
    if !same && let Some(recorded) = &overseer {
        let live = |pid: u64| Error::OverseerLive {
            path: path.to_path_buf(),
            pid,
        };
        let unreadable = |cause: &str| Error::OverseerUnreadable {
            path: path.to_path_buf(),
            cause: cause.to_owned(),
        };
        match predecessor_identity(recorded) {
            Some(prior) => match process::still_runs(&prior) {
                Reading::Live(_) => return Err(live(prior.pid as u64)),
                Reading::Gone => {}
                Reading::Unreadable { cause } => return Err(unreadable(cause)),
            },
            None => match proof_of(
                recorded,
                overseer_target_of(&settings.harness_binaries, recorded)?.as_ref(),
                match &host {
                    AdoptionHostRead::Tmux { socket, .. } => Some(Path::new(socket)),
                    AdoptionHostRead::Herdr(_) => None,
                },
            ) {
                Proof::Standing { pid } => return Err(live(pid as u64)),
                Proof::Unreadable { cause } => return Err(unreadable(cause)),
                // Nothing resolves the recorded session: it is not replaced;
                // adoption from its own pane heals it.
                Proof::Unproven { cause } => {
                    return Err(Error::PredecessorUnproven {
                        path: path.to_path_buf(),
                        cause: cause.to_owned(),
                    });
                }
                Proof::Proven { .. } | Proof::Empty => {}
            },
        }
    }
    // A Claude controller's posture is read from its rows on every later
    // succession, so the record names the file this read resolved, the
    // decision of which file is its own made once here.
    let rows = match harness {
        Harness::Claude => adoption_rows(r, &host, &pane, identity.pid),
        Harness::Codex | Harness::Copilot | Harness::Pi => Err("rows-unrecorded"),
    };
    let located;
    if let (Ok(file), None) = (&rows, &r.session_rows) {
        located = AdoptController {
            session_rows: Some(file.clone()),
            ..r.clone()
        };
        r = &located;
    }
    let posture = adopted_posture(
        harness,
        stated_posture(harness, r),
        unnamed,
        rows.as_deref().map_err(|cause| *cause),
        || launched_posture(harness, identity.pid),
        same,
        overseer.as_ref(),
        &identity,
        match &host {
            AdoptionHostRead::Tmux { .. } => crate::rows::RowWriter::Tmux(Some(&identity)),
            AdoptionHostRead::Herdr(_) => crate::rows::RowWriter::Herdr,
        },
        r.session_id.as_deref(),
    );
    let (posture, permission_unread) = recorded_or_refused(
        posture,
        rows.as_deref().map_err(|cause| *cause),
        matches!(mode, AdoptionMode::Apply),
    )
    .map_err(|cause| Error::refused(cause, &[("pane", &pane)]))?;
    let adopted;
    let r = match posture {
        Some((permission, words)) => {
            adopted = AdoptController {
                permission: Some(permission),
                extra_args: Some(words),
                ..r.clone()
            };
            &adopted
        }
        None => r,
    };
    let (home, home_unread) = match harness {
        Harness::Claude => adopted_home(
            r.home.as_deref().or(r.account.as_deref()),
            claude_home_of(&identity),
            vouched_home(registered, overseer.as_ref(), same, unnamed, &identity),
        ),
        Harness::Codex | Harness::Copilot | Harness::Pi => (None, None),
    };
    if let AdoptionHostRead::Herdr(_) = &host {
        super::adoption::refuse_open(&fleet.intents)?;
    }
    Ok(AdoptionPlan {
        request: r.clone(),
        read: AdoptionRead {
            identity,
            home,
            host,
            same,
        },
        permission_unread,
        overseer,
        home_unread,
        pane,
    })
}

fn herdr_adoption(
    overseer: Option<&Overseer>,
    binding: host::HerdrController,
) -> Result<(Identity, AdoptionHostRead, String, bool)> {
    let prior = overseer.map(Overseer::herdr).transpose()?.flatten();
    let same = prior.as_ref().is_some_and(|prior| {
        binding.terminal.matches_named(&prior.terminal)
            && binding.original == prior.original
            && binding.foreground == prior.foreground
    });
    let pane = binding.terminal.address.as_str().to_owned();
    Ok((
        binding.foreground.clone(),
        AdoptionHostRead::Herdr(binding),
        pane,
        same,
    ))
}

fn selected_foreground(
    settings: &EngineSettings,
    harness: Harness,
    pane: &str,
    root: u32,
) -> Result<Identity> {
    harness_in_pane(settings, harness, pane, root)?.map_err(|reading| Error::PaneNotHarness {
        pane: pane.to_owned(),
        reading: reading_word(&reading),
    })
}

pub enum CallerHost {
    Tmux {
        server: host::Server,
        pane: String,
    },
    Herdr {
        address: host::HerdrAddress,
        tmux_unreadable: Option<Error>,
    },
    ManagedHerdr {
        row_address: String,
        terminal: Option<host::HerdrAddress>,
    },
}

/// When selectors compete, the named tmux pane must serve the caller.
/// With no tmux pane selector, managed first-start rows can use their
/// launch address without a socket.
pub fn caller_host() -> Result<Option<CallerHost>> {
    let managed = caller_var(host::HERDR_TERMINAL_VAR);
    let herdr_present = managed.is_some()
        || std::env::var_os("HC_TERMINAL_ID").is_some()
        || std::env::var_os("HC_TERMINAL_SOCKET").is_some();
    let tmux_pane = caller_var("TMUX_PANE");
    let tmux_selected = tmux_pane.is_some();
    let tmux_unreadable = if let Some(pane) = tmux_pane {
        match tmux_caller(pane, herdr_present) {
            Ok(Some(caller)) => return Ok(Some(caller)),
            Err(error) if !herdr_present => return Err(error),
            Ok(None) => None,
            Err(error) => Some(error),
        }
    } else {
        None
    };
    let terminal = host::HerdrTerminal::caller_address();
    if let Some(error) = tmux_unreadable {
        // A failed observation leaves the inner pane a candidate. A live
        // Herdr proof can still resolve the caller, but the inherited
        // marker alone cannot claim the row while tmux is unreadable.
        return match terminal {
            Ok(Some(address)) => Ok(Some(CallerHost::Herdr {
                address,
                tmux_unreadable: Some(error),
            })),
            Ok(None) | Err(_) => Err(error),
        };
    }
    if !tmux_selected && let Some(row_address) = managed {
        // Confinement intentionally removes the socket selector. This
        // address is for rows only; registration still needs a live proof.
        return Ok(Some(CallerHost::ManagedHerdr {
            row_address,
            terminal: terminal.ok().flatten(),
        }));
    }
    terminal.map(|address| {
        address.map(|address| CallerHost::Herdr {
            address,
            tmux_unreadable: None,
        })
    })
}

fn tmux_caller(pane: String, competing: bool) -> Result<Option<CallerHost>> {
    if !is_pane_id(&pane) {
        return Err(Error::refused("pane-invalid", &[("pane", &pane)]));
    }
    let server = match host::server(&caller_socket()?) {
        Ok(server) => server,
        Err(error) if competing && host::server_absent(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !competing {
        return Ok(Some(CallerHost::Tmux { server, pane }));
    }
    let fields = match pane_read(&server, &pane) {
        Ok(fields) => fields,
        Err(error) if error.key() == "pane-gone" => return Ok(None),
        Err(error) => return Err(error),
    };
    let serves = crate::rows::served_by_here(fields.pid, &|_| false)
        .map_err(|unread| Error::refused("pane-unreadable", &[("cause", unread.cause)]))?;
    Ok(serves.then_some(CallerHost::Tmux { server, pane }))
}

/// Prove which Herdr foreground serves the caller. The terminal variables
/// select a local terminal but do not prove the caller's process ancestry.
pub fn herdr_caller(
    settings: &EngineSettings,
    known: Option<Harness>,
    address: host::HerdrAddress,
    expected: Option<&host::HerdrController>,
) -> Result<(Harness, host::HerdrController)> {
    prove_herdr_caller(settings, known, address, expected, host::HERDR_READ_TIMEOUT)
}

/// A PostToolUse hook has a short response window even when the core is stalled.
pub fn herdr_tool_caller(
    settings: &EngineSettings,
    known: Option<Harness>,
    address: host::HerdrAddress,
    expected: Option<&host::HerdrController>,
) -> Result<(Harness, host::HerdrController)> {
    prove_herdr_caller(settings, known, address, expected, Duration::from_secs(1))
}

fn prove_herdr_caller(
    settings: &EngineSettings,
    known: Option<Harness>,
    address: host::HerdrAddress,
    expected: Option<&host::HerdrController>,
    timeout: Duration,
) -> Result<(Harness, host::HerdrController)> {
    let pane = address.clone();
    let mut harness = known;
    let binding = host::HerdrTerminal::caller_candidate(address, expected, timeout, |root| {
        let (selected, identity) = match known {
            Some(harness) => (
                harness,
                selected_foreground(settings, harness, pane.as_str(), root)?,
            ),
            None => foreground_harness(settings, pane.as_str(), root)?,
        };
        harness = Some(selected);
        Ok(identity)
    })?;
    let binaries = settings.harness_binaries.get()?;
    let served = crate::rows::served_by_here(binding.foreground.pid, &|name| {
        Harness::ALL
            .into_iter()
            .any(|h| h.owns_process_of(binaries.get(&h).map(PathBuf::as_path), name))
    })
    .map_err(|unread| Error::refused("hc-caller-unreadable", &[("cause", unread.cause)]))?;
    if !served {
        return Err(Error::refused("hc-caller-unproved", &[]));
    }
    let harness = harness.ok_or_else(|| Error::refused("hc-caller-harness-missing", &[]))?;
    Ok((harness, binding))
}

/// The Claude home a record keeps with its mode; `None` where it keeps no
/// mode.
fn recorded_home(overseer: &Overseer) -> Option<Kept> {
    let home = views::text(overseer.extra.get("home"))?;
    let implicit = overseer.extra.get("home_implicit")?.as_bool()?;
    Some(Kept {
        home: PathBuf::from(home),
        named: !implicit,
    })
}

/// The config dir a Claude process runs on from the environment it was
/// started with: `config_dir`, its `CLAUDE_CONFIG_DIR`, named, else the
/// implicit default under its `HOME`; `None` with neither.
fn claude_home(config_dir: Option<String>, home: Option<&Path>) -> Option<Kept> {
    match config_dir {
        Some(dir) => Some(Kept {
            home: PathBuf::from(dir),
            named: true,
        }),
        None => home.map(|home| Kept {
            home: session::default_home_at(Harness::Claude, home),
            named: false,
        }),
    }
}

/// The config dir the Claude process `identity` names runs on, read from
/// its own environment ([`claude_home`]). `Err` names why it was not read,
/// as on a host with no `/proc`. The identity is read live after, so a
/// reused pid never answers for another process's environment.
pub(crate) fn claude_home_of(identity: &Identity) -> std::result::Result<Kept, &'static str> {
    let kept = claude_home(
        process_var(identity.pid, Harness::Claude.home_var())?,
        process_var(identity.pid, "HOME")?.as_deref().map(Path::new),
    )
    .ok_or("home-unset")?;
    match process::still_runs(identity) {
        Reading::Live(_) => Ok(kept),
        Reading::Gone => Err("process-gone"),
        Reading::Unreadable { cause } => Err(cause),
    }
}

/// The Claude home vouched for the process `identity` in the pane, which
/// stands where that process's own environment is unread: the one a
/// registration read for it (`registered`), else the record's, only where
/// that record is this process's: a heal of the pane it names, or the
/// identity it records. A replacement in the same pane gets none.
fn vouched_home(
    registered: Option<Kept>,
    overseer: Option<&Overseer>,
    same: bool,
    unnamed: Unnamed,
    identity: &Identity,
) -> Option<Kept> {
    registered.or_else(|| {
        overseer
            .filter(|o| {
                same && match unnamed {
                    Unnamed::Kept => true,
                    Unnamed::Launched => predecessor_identity(o).as_ref() == Some(identity),
                }
            })
            .and_then(recorded_home)
    })
}

/// The Claude home an adoption records for the process it read, and why
/// that process was not read where nothing gives its mode. The process's
/// own reading stands where the request supplies no path or the same one,
/// so equal paths keep the mode the process runs in; a supplied path it does
/// not run on is named. Unread, the home vouched for this process stands on
/// the same terms; with none that agrees, the request's home is recorded
/// with no mode, since the path alone cannot tell the implicit default from
/// `$HOME/.claude` named, and the cause is said. Paths agree by where they
/// resolve, since a caller may supply a link's target; the recorded home
/// keeps the process's spelling, whose parent a resumed implicit home pins
/// as `HOME`.
fn adopted_home(
    supplied: Option<&str>,
    observed: std::result::Result<Kept, &'static str>,
    vouched: Option<Kept>,
) -> (Option<Kept>, Option<&'static str>) {
    let agrees = |kept: &Kept| {
        supplied.is_none_or(|path| {
            kept.home
                .to_str()
                .is_some_and(|home| canon(path) == canon(home))
        })
    };
    match observed {
        Ok(seen) if agrees(&seen) => (Some(seen), None),
        Ok(_) => (
            supplied.map(|path| Kept {
                home: PathBuf::from(path),
                named: true,
            }),
            None,
        ),
        Err(cause) => match vouched.filter(|kept| agrees(kept)) {
            Some(kept) => (Some(kept), None),
            None => (None, Some(cause)),
        },
    }
}

/// Whether the record names `pane` on `server`, with a matching start
/// where recorded. A record with no server start accepts that pane
/// on the named server.
fn names_pane(overseer: &Overseer, server: u32, start: u64, pane: &str) -> bool {
    overseer.extra.get("server").and_then(pid_value) == Some(server as u64)
        && overseer.extra.get("pane").and_then(Value::as_str) == Some(pane)
        && overseer
            .extra
            .get("server_start")
            .and_then(pid_value)
            .is_none_or(|recorded| recorded == start)
}

/// The controller record's process identity and server start, filled from
/// the pane it names where a write left them out. Only a record that names
/// that pane on the answering server is healed, in place, and only when it
/// is not off and no controller intent is open. The native session id is
/// never bound here: a session file found beside the process does not say
/// which session the process runs, since an older session in the same
/// directory reads the same. The adoption that names the id, or the
/// turn-end hook reading its own session's id, binds it. The pane is read
/// on the server the record names, else on `named`, the opener's.
pub fn heal_controller(
    path: &Path,
    settings: &EngineSettings,
    named: Option<&Path>,
    locking: Locking,
) -> Result<Option<ControllerAdopted>> {
    let body = fleet_view(path)?;
    let Some(overseer) = body.overseer else {
        return Ok(None);
    };
    let word = |key: &str| {
        overseer
            .extra
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let (Some(pane), Some(harness_word)) = (word("pane"), word("harness")) else {
        return Ok(None);
    };
    let bound = predecessor_identity(&overseer).is_some()
        && overseer
            .extra
            .get("server_start")
            .is_some_and(|v| !v.is_null());
    let off = overseer.extra.get("off").is_some_and(|v| !v.is_null());
    let open = body
        .intents
        .iter()
        .any(|i| i.open() && i.op.on_controller());
    if bound || off || open {
        return Ok(None);
    }
    if Harness::parse(&harness_word).is_none() {
        return Ok(None);
    }
    let socket = controller_socket(&overseer, named)?;
    let server = match overseer.extra.get("server").and_then(pid_value) {
        Some(pid) => host::recorded_server(&socket, pid)?,
        None => host::server(&socket)?,
    };
    if !names_pane(&overseer, server.pid, server.start, &pane) {
        return Ok(None);
    }
    let request = AdoptController {
        pane,
        terminal: None,
        socket: Some(socket),
        harness: harness_word,
        // The heal binds no session: the recorded binding, an empty one
        // included, is written back as it stands.
        session_id: overseer.session_id.clone(),
        account: word("account"),
        home: word("home").or_else(|| word("account")),
        model: word("model"),
        effort: word("effort"),
        cwd: word("cwd"),
        session_rows: word("session_rows").map(PathBuf::from),
        // The heal names no posture: the same pane keeps the recorded one.
        permission: None,
        extra_args: None,
    };
    adopt_on(
        path,
        &request,
        AdoptHost::Tmux(Some(server), None),
        Unnamed::Kept,
        None,
        settings,
        locking,
    )
    .map(Some)
}

/// The fields of `pane` on `server`: gone refuses `pane-gone`, a failed
/// read `pane-unreadable` with its cause.
fn pane_read(server: &host::Server, pane: &str) -> Result<host::PaneFields> {
    match host::pane_fields(server, pane) {
        Reading::Live(fields) => Ok(fields),
        Reading::Gone => Err(Error::refused("pane-gone", &[("pane", pane)])),
        Reading::Unreadable { cause } => Err(Error::refused(
            "pane-unreadable",
            &[("pane", pane), ("cause", cause)],
        )),
    }
}

/// The word a foreground reading carries as its `reading` field.
fn reading_word(reading: &ProcessReading) -> String {
    serde_json::to_value(reading)
        .ok()
        .and_then(|v| v.get("reading").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

/// The harness whose own process holds the pane's terminal, judged against
/// every harness in turn, Copilot first since a Copilot CLI runs under a
/// `node` launcher; none refuses `pane-not-harness`.
fn foreground_harness(
    settings: &EngineSettings,
    pane: &str,
    pane_pid: u32,
) -> Result<(Harness, Identity)> {
    let mut last = String::new();
    for harness in [
        Harness::Copilot,
        Harness::Claude,
        Harness::Codex,
        Harness::Pi,
    ] {
        match harness_in_pane(settings, harness, pane, pane_pid)? {
            Ok(identity) => return Ok((harness, identity)),
            Err(reading) => last = reading_word(&reading),
        }
    }
    Err(Error::PaneNotHarness {
        pane: pane.to_owned(),
        reading: last,
    })
}

/// The process of `harness` that holds the pane's terminal, or the reading
/// that says another holds it; a process table that cannot be read refuses
/// `pane-unreadable`.
fn harness_in_pane(
    settings: &EngineSettings,
    harness: Harness,
    pane: &str,
    pane_pid: u32,
) -> Result<std::result::Result<Identity, ProcessReading>> {
    let target = Target::new(&settings.harness_binaries, harness)?;
    match observe::foreground(pane_pid, &|name| target.owns(name), None) {
        ProcessReading::Harness { identity } => Ok(Ok(identity)),
        ProcessReading::Unread { cause } => Err(Error::refused(
            "pane-unreadable",
            &[("pane", pane), ("cause", cause)],
        )),
        reading @ (ProcessReading::ShellsOnly
        | ProcessReading::HarnessUp
        | ProcessReading::ForegroundShell { .. }
        | ProcessReading::ForegroundOther { .. }) => Ok(Err(reading)),
    }
}

/// A variable of this process's environment, where it is set and not empty.
fn caller_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The server of the caller's own pane, the first field of `$TMUX`. An
/// adoption or a registration is made from the session's own pane, which
/// always has it: with none it refuses `tmux-missing` before it asks any
/// server, never falling back to the user's default socket.
fn caller_socket() -> Result<PathBuf> {
    caller_var("TMUX")
        .and_then(|value| value.split(',').next().map(PathBuf::from))
        .filter(|socket| !socket.as_os_str().is_empty())
        .ok_or_else(|| Error::refused("tmux-missing", &[("var", "TMUX")]))
}

/// The account a session of `harness` runs on whose home variable reads
/// `home`: that home, else the harness's default home; a Codex home a
/// folder-trust launch built under an account names that account.
fn account_of_home(harness: Harness, home: Option<String>) -> Option<String> {
    let home = home
        .map(PathBuf::from)
        .or_else(|| session::default_home(harness))?;
    let account = match harness {
        Harness::Codex => crate::trust::account_of(&home).to_path_buf(),
        Harness::Claude | Harness::Copilot | Harness::Pi => home,
    };
    Some(account.display().to_string())
}

/// Read a process file, distinguishing an absent `/proc` from a gone process.
fn proc_bytes(path: &Path) -> std::result::Result<Vec<u8>, &'static str> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        // A host with no `/proc` has no entry for a live process either.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(if Path::new("/proc/self").exists() {
                "process-gone"
            } else {
                "proc-absent"
            })
        }
        Err(_) => Err("proc-unreadable"),
    }
}

fn proc_words(pid: u32, file: &str) -> std::result::Result<Vec<String>, &'static str> {
    Ok(proc_bytes(Path::new(&format!("/proc/{pid}/{file}")))?
        .split(|byte| *byte == 0)
        .filter(|word| !word.is_empty())
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect())
}

/// The value `name` holds in the environment process `pid` was started
/// with, `None` where a complete environment holds none or an empty one.
pub fn process_var(pid: u32, name: &str) -> std::result::Result<Option<String>, &'static str> {
    process_var_at(&Path::new("/proc").join(pid.to_string()), name)
}

fn process_var_at(dir: &Path, name: &str) -> std::result::Result<Option<String>, &'static str> {
    let bytes = proc_bytes(&dir.join("environ"))?;
    let value = bytes
        .split_inclusive(|byte| *byte == 0)
        .filter_map(|entry| entry.strip_suffix(b"\0"))
        .find_map(|entry| {
            entry
                .strip_prefix(name.as_bytes())
                .and_then(|rest| rest.strip_prefix(b"="))
                .filter(|value| !value.is_empty())
        });
    if let Some(value) = value {
        return Ok(Some(String::from_utf8_lossy(value).into_owned()));
    }

    // Linux can return EOF in the middle of reading environ when the
    // process releases its address space. Prove absence against stat's
    // env_start and env_end, both zero when withheld (fs/proc/array.c).
    let stat = proc_bytes(&dir.join("stat"))?;
    if (bytes.is_empty() || bytes.ends_with(b"\0"))
        && stat_environment_len(&stat) == Some(bytes.len())
    {
        Ok(None)
    } else {
        Err("proc-unreadable")
    }
}

fn stat_environment_len(stat: &[u8]) -> Option<usize> {
    let close = stat.iter().rposition(|byte| *byte == b')')?;
    let fields = std::str::from_utf8(&stat[close + 1..]).ok()?;
    let mut fields = fields.split_whitespace();
    // Fields begin with state (3) after comm. The addresses are fields 50 and 51.
    let start = fields
        .nth(47)?
        .parse::<usize>()
        .ok()
        .filter(|start| *start != 0)?;
    let end = fields.next()?.parse::<usize>().ok()?;
    end.checked_sub(start)
}

/// The launch choices a running session's argument words spell for its
/// harness, read with the harness's own word table: the model after its
/// model flag, the effort its effort words carry, the full bypass where a
/// full-bypass spelling stands (else the native posture), and the
/// permission spelling's words, the one part of the line orch carries as
/// the session's own; every other word is the builder's or of an arity no
/// table states.
#[derive(Debug, PartialEq, Eq)]
struct Spelled {
    model: Option<String>,
    effort: Option<String>,
    permission: Permission,
    words: Vec<String>,
}

fn spelled(harness: Harness, argv: &[String]) -> Spelled {
    // Every value `flag` takes in `argv`, as the next word or after `=`.
    let values = |flag: &str| -> Vec<String> {
        argv.iter()
            .enumerate()
            .filter_map(|(i, word)| {
                if word == flag {
                    return argv.get(i + 1).cloned();
                }
                word.strip_prefix(flag)
                    .and_then(|rest| rest.strip_prefix('='))
                    .map(str::to_owned)
            })
            .collect()
    };
    let effort = match harness.effort_words("\0").as_slice() {
        [flag, value] => value.split_once('\0').and_then(|(before, after)| {
            values(flag).into_iter().find_map(|v| {
                v.strip_prefix(before)
                    .and_then(|v| v.strip_suffix(after))
                    .map(|v| v.trim_matches('"').to_owned())
            })
        }),
        _ => None,
    };
    Spelled {
        model: values(harness.model_flag()).into_iter().next(),
        effort,
        permission: posture_of(harness, argv),
        words: harness
            .permission_word_in(argv)
            .map(|(spelling, _)| spelling.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
    }
}

/// The posture `words` spell for `harness`: the full bypass where a
/// full-bypass spelling stands, else the native posture.
fn posture_of(harness: Harness, words: &[String]) -> Permission {
    match harness.bypass_word_in(words) {
        Some(_) => Permission::Bypass,
        None => Permission::Native,
    }
}

/// The posture and permission words a request states, from its one half
/// where it names only one, so the record never pairs a posture with words
/// the builder refuses beside it (`permission-mismatch`): named words
/// spell the posture ([`posture_of`]), a named posture carries no words
/// but those named. `None` where it names neither.
fn stated_posture(harness: Harness, r: &AdoptController) -> Option<(Permission, Vec<String>)> {
    match (r.permission, &r.extra_args) {
        (Some(permission), words) => Some((permission, words.clone().unwrap_or_default())),
        (None, Some(words)) => Some((posture_of(harness, words), words.clone())),
        (None, None) => None,
    }
}

/// The posture the harness process `pid` was launched under and its own
/// permission words, as its argument words spell them; `None` where they
/// cannot be read, as on a host with no `/proc`. Only a Copilot or Pi
/// adoption reads it: their hooks state no mode.
fn launched_posture(harness: Harness, pid: u32) -> Option<(Permission, Vec<String>)> {
    let argv = proc_words(pid, "cmdline").ok()?;
    let spelled = spelled(harness, &argv);
    Some((spelled.permission, spelled.words))
}

/// The rows file the adopted harness writes: the one the request names,
/// else the one the hook keeps for its terminal in the overseer mailbox of
/// the checkout of the request's directory, or, where the request names
/// none, as a Jarvis pane adoption does, of the directory the harness
/// process `pid` runs in, `cwd-unreadable` where the host keeps no
/// `/proc` to read it from.
fn adoption_rows(
    r: &AdoptController,
    host: &AdoptionHostRead,
    pane: &str,
    pid: u32,
) -> std::result::Result<PathBuf, &'static str> {
    if let Some(file) = &r.session_rows {
        return Ok(file.clone());
    }
    let cwd = match r.cwd.as_deref() {
        Some(cwd) => PathBuf::from(cwd),
        None => std::fs::read_link(format!("/proc/{pid}/cwd")).map_err(|_| "cwd-unreadable")?,
    };
    let dir = crate::rows::overseer_dir(&cwd)?;
    Ok(match host {
        AdoptionHostRead::Tmux { server, .. } => crate::rows::session_file(
            &dir,
            u32::try_from(*server).map_err(|_| "rows-unrecorded")?,
            pane,
        ),
        AdoptionHostRead::Herdr(binding) => crate::rows::herdr_session_file(&dir, binding),
    })
}

/// The posture an adoption's write records, or the cause it records in its
/// place, from what [`adopted_posture`] read; refused with the cause the
/// rows file could not be located by (`checkout-unresolved`) where the
/// permission is unread, since the record would then name no file a later
/// row could state the mode in. A check writes nothing and is never refused
/// here.
#[allow(clippy::type_complexity)]
fn recorded_or_refused(
    posture: std::result::Result<Option<(Permission, Vec<String>)>, &'static str>,
    rows: std::result::Result<&Path, &'static str>,
    apply: bool,
) -> std::result::Result<(Option<(Permission, Vec<String>)>, Option<&'static str>), &'static str> {
    match (posture, rows) {
        (Ok(posture), _) => Ok((posture, None)),
        (Err(_), Err(unlocated)) if apply => Err(unlocated),
        (Err(cause), _) => Ok((None, Some(cause))),
    }
}

/// The posture and words an adoption records, `Ok(None)` keeping the
/// record's: the pair its request states, else under [`Unnamed::Launched`]
/// what the harness itself says.
///
/// - A Claude harness: the mode it last stated in the window of the rows
///   file `rows` resolved to for the conversation `session_id` names
///   ([`crate::rows::mode_window`]), mapped onto the words of the record
///   already naming the pane (`same`). With no mode stated, a `recorded`
///   record naming the pane, whose harness pid and start are `identity`,
///   the process read in it, and whose posture is no unread one keeps its
///   posture, as a heal does; any other is `Err("mode-unreported")`, as is
///   every reading's own cause, which the record carries in place of a
///   posture, since no launch words say what a session runs under after a
///   mode change.
/// - A Codex, Copilot or Pi harness, and a Claude harness whose rows the
///   host gives no directory to find (`cwd-unreadable`: no `/proc` and no
///   directory named), as every adoption read before the mode was: the
///   pair `launched` reads off its launch.
///   Where those words cannot be read, the recorded process keeps its
///   posture as above; any other takes the harness's native defaults with
///   no words, since nobody chose the launch setting's posture, a full
///   bypass by default, for a session they started by hand, and a record
///   with no permission would hand its successor exactly that setting.
#[allow(clippy::too_many_arguments)]
fn adopted_posture(
    harness: Harness,
    stated: Option<(Permission, Vec<String>)>,
    unnamed: Unnamed,
    rows: std::result::Result<&Path, &'static str>,
    launched: impl FnOnce() -> Option<(Permission, Vec<String>)>,
    same: bool,
    recorded: Option<&Overseer>,
    identity: &Identity,
    writer: crate::rows::RowWriter<'_>,
    session_id: Option<&str>,
) -> std::result::Result<Option<(Permission, Vec<String>)>, &'static str> {
    let recorded_process = || {
        same && recorded.is_some_and(|recorded| {
            views::permission(recorded.extra.get("permission")).is_some()
                && recorded.extra.get(views::PERMISSION_UNREAD).is_none()
                && predecessor_identity(recorded).is_some_and(|prior| prior == *identity)
        })
    };
    match (stated, unnamed) {
        (Some(pair), _) => Ok(Some(pair)),
        (None, Unnamed::Kept) => Ok(None),
        (None, Unnamed::Launched) => match (harness, rows) {
            (Harness::Claude, Err("cwd-unreadable"))
            | (Harness::Codex | Harness::Copilot | Harness::Pi, _) => Ok(match launched() {
                Some(pair) => Some(pair),
                None if recorded_process() => None,
                None => Some((Permission::Native, Vec::new())),
            }),
            (Harness::Claude, rows) => {
                let window = crate::rows::mode_window(rows?, harness.name(), session_id, writer)?;
                match window.mode {
                    crate::rows::WindowMode::Reported(mode) => {
                        let words: Vec<String> = recorded
                            .filter(|_| same)
                            .and_then(|recorded| recorded.extra.get("extra_args"))
                            .and_then(|words| serde_json::from_value(words.clone()).ok())
                            .unwrap_or_default();
                        harness.reported_posture(&mode, &words).map(Some)
                    }
                    crate::rows::WindowMode::Launched if recorded_process() => Ok(None),
                    crate::rows::WindowMode::Launched => Err("mode-unreported"),
                }
            }
        },
    }
}

/// Register the controller a person opened by hand in the caller's own
/// pane, `$TMUX_PANE` on the server `$TMUX` names: its launch identity from
/// the last `SessionStart` row its harness wrote to the rows file the hook
/// keeps for that pane, else read off the pane, the named fallback said as
/// `identity-fallback` (the harness its foreground process is, the
/// directory it runs in); then what the running harness process itself was
/// started with, so the next hand-over launches the session that runs: the
/// account its environment names, ahead of the row's, and the model and
/// effort its argument words spell, the row's model first
/// (`launch-unread` where that process cannot be read, the row and the
/// caller's own environment standing in); `account` ahead of every reading.
/// Then the one adoption, which reads the permission posture and writes the
/// rows file as the record's `session_rows`. Answers the reply with the harness it registered.
pub fn register_controller(
    path: &Path,
    account: Option<&str>,
    settings: &EngineSettings,
    root: &Path,
    locking: Locking,
) -> Result<(Value, Harness)> {
    let caller = caller_host()?;
    // A managed launch's turn ends write the rows file its launch key names,
    // as its controller start records it; a session started by hand writes
    // the one its proven binding names.
    let managed = matches!(caller, Some(CallerHost::ManagedHerdr { .. }));
    let (pane, tmux, resolved) = match caller {
        Some(
            CallerHost::Herdr { address, .. }
            | CallerHost::ManagedHerdr {
                terminal: Some(address),
                ..
            },
        ) => {
            let (harness, binding) = herdr_caller(settings, None, address, None)?;
            (
                binding.terminal.address.as_str().to_owned(),
                None,
                Some((harness, binding)),
            )
        }
        Some(CallerHost::Tmux { server, pane }) => {
            let fields = pane_read(&server, &pane)?;
            (pane, Some((server, fields)), None)
        }
        Some(CallerHost::ManagedHerdr { terminal: None, .. }) => {
            return Err(Error::refused("hc-caller-unproved", &[]));
        }
        None => return Err(Error::refused("tmux-missing", &[("var", "TMUX_PANE")])),
    };
    let dir = root.join(crate::rows::OVERSEER_DIR);
    let rows = match (&tmux, &resolved) {
        (Some((server, _)), _) => crate::rows::session_file(&dir, server.pid, &pane),
        (_, Some((_, binding))) if managed => {
            crate::rows::managed_herdr_session_file(&dir, &binding.terminal.local_name())?
        }
        (_, Some((_, binding))) => crate::rows::herdr_session_file(&dir, binding),
        (None, None) => unreachable!("registration reads one terminal host"),
    };
    let given = account.map(str::to_owned);
    let mut notices = Vec::new();
    // A tmux pane's file survives its harness. Only a start stamped by the
    // foreground process can name this registration's launch fields.
    let stated = match crate::rows::start_row(&rows) {
        Reading::Live(crate::rows::StartRow {
            harness: Some(row_harness),
            process,
            session_id,
            account,
            model,
            cwd: Some(cwd),
            ..
        }) => {
            let owner = match &resolved {
                Some((harness, binding)) => {
                    if Harness::named(&row_harness)? != *harness {
                        return Err(Error::refused("hc-caller-harness-mismatch", &[]));
                    }
                    Some((*harness, binding.foreground.clone()))
                }
                None => match (Harness::parse(&row_harness), process) {
                    (Some(harness), Some(writer)) => {
                        let root = tmux.as_ref().expect("tmux registration").1.pid;
                        match harness_in_pane(settings, harness, &pane, root)? {
                            Ok(identity) if identity == writer => Some((harness, identity)),
                            Ok(_) | Err(_) => None,
                        }
                    }
                    _ => None,
                },
            };
            owner
                .map(|(harness, identity)| (harness, identity, session_id, account, model, cwd))
                .ok_or("start-row-unowned")
        }
        Reading::Live(_) | Reading::Gone => Err("no-start-row"),
        Reading::Unreadable { .. } => Err("unreadable"),
    };
    let (harness, identity, native_id, row_account, row_model, cwd) = match stated {
        Ok(stated) => stated,
        Err(cause) => {
            notices.push(format!("identity-fallback session={pane} cause={cause}"));
            let (harness, identity) = match &resolved {
                Some((harness, binding)) => (*harness, binding.foreground.clone()),
                None => foreground_harness(
                    settings,
                    &pane,
                    tmux.as_ref().expect("tmux registration").1.pid,
                )?,
            };
            let cwd = std::fs::read_link(format!("/proc/{}/cwd", identity.pid))
                .or_else(|_| std::env::current_dir())
                .map_err(|e| Error::io("cwd", Path::new("."), e))?;
            (
                harness,
                identity,
                None,
                None,
                None,
                cwd.display().to_string(),
            )
        }
    };
    // The process's own environment and words where the host keeps them;
    // where it does not, the row and the caller's own environment, which the
    // harness's shell tool handed down, stand in.
    // The model is read first: the account a session spends is the variable
    // its model routes it through, which for a Pi session on a Claude seat
    // is not the variable its own home is under.
    let words = proc_words(identity.pid, "cmdline").map(|argv| spelled(harness, &argv));
    let model = row_model.or_else(|| words.as_ref().ok().and_then(|s| s.model.clone()));
    let seat = harness.account_var(model.as_deref());
    let started = words.and_then(|spelled| {
        Ok((
            process_var(identity.pid, harness.home_var())?,
            process_var(identity.pid, seat)?,
            spelled,
        ))
    });
    let (home_var, seat_var, spelled, stated_account) = match started {
        Ok((home, seat, spelled)) => (home, seat, Some(spelled), None),
        Err(cause) => {
            notices.push(format!("launch-unread session={pane} cause={cause}"));
            // The process's `/proc` files did not read, as on a host with no
            // `/proc`. A start row's account is its harness's own root, which
            // is the seat only where the model bills through the harness's
            // home variable.
            (
                caller_var(harness.home_var()),
                caller_var(seat),
                None,
                row_account.filter(|_| seat == harness.home_var()),
            )
        }
    };
    let seat_harness = Harness::ALL
        .into_iter()
        .find(|h| h.home_var() == seat)
        .unwrap_or(harness);
    let account = given
        .or(stated_account)
        .or_else(|| account_of_home(seat_harness, seat_var));
    // The Claude home this registration read, the caller's environment
    // standing in where the process's did not read.
    let registered = match harness {
        Harness::Claude => claude_home(
            home_var.clone(),
            caller_var("HOME").as_deref().map(Path::new),
        ),
        Harness::Codex | Harness::Copilot | Harness::Pi => None,
    };
    let home = match harness {
        Harness::Codex => home_var.or_else(|| account.clone()),
        Harness::Claude | Harness::Copilot | Harness::Pi if seat == harness.home_var() => {
            account.clone()
        }
        Harness::Claude | Harness::Copilot | Harness::Pi => home_var
            .or_else(|| session::default_home(harness).map(|home| home.display().to_string())),
    };
    let effort = spelled.and_then(|s| s.effort);
    let request = AdoptController {
        pane: if tmux.is_some() {
            pane.clone()
        } else {
            String::new()
        },
        terminal: resolved
            .as_ref()
            .map(|(_, binding)| binding.terminal.address.clone()),
        socket: tmux.as_ref().map(|(server, _)| server.socket.clone()),
        harness: harness.name().to_owned(),
        session_id: native_id,
        account: account.clone(),
        home,
        model,
        effort,
        cwd: Some(cwd),
        session_rows: Some(rows),
        permission: None,
        extra_args: None,
    };
    let adopted = adopt_on(
        path,
        &request,
        match resolved {
            Some((_, binding)) => AdoptHost::Caller(binding),
            None => AdoptHost::Tmux(
                tmux.as_ref().map(|(server, _)| server.clone()),
                Some(identity),
            ),
        },
        Unnamed::Launched,
        registered,
        settings,
        locking,
    )?;
    let mut reply = json!({ "adopted": adopted, "account": account, "notices": notices });
    if let Some((server, fields)) = tmux {
        reply["pane"] = json!(pane);
        reply["window"] = json!(fields.pane.window);
        reply["server"] = json!(server.pid);
    } else {
        reply["terminal"] = json!(pane);
    }
    Ok((reply, harness))
}

/// The file the harness holds the session `id` for `cwd` in under `home`,
/// found by that id and read three-valued: absent is a session the home
/// never held, unreadable is a store that could not be listed.
pub fn fixed_id_file(harness: Harness, home: &Path, cwd: &Path, id: &str) -> Reading<PathBuf> {
    session::fixed_id_file(harness, home, cwd, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A retired tmux pane closes by one choice from the operation's
    /// recorded reach and op: every mixed direction only once dead, a tmux
    /// transfer the pane alone, any other operation its window.
    #[test]
    fn a_retired_pane_closes_as_the_recorded_reach_and_op_choose() {
        let dir = tempfile::tempdir().unwrap();
        let settings = super::super::testing::settings(dir.path());
        let env = crate::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = dir.path().join(crate::record::FLEET_FILE_NAME);
        let endpoint = json!({"socket": dir.path().join("t.sock"), "pid": 101, "start": 10});
        let core = json!({"id": "fixture-core", "socket": dir.path().join("core.sock")});
        let herdr = json!({
            "terminal": {"core": core, "address": "t1"},
            "original": {"pid": 302, "start": "ticks:4"},
            "foreground": {"pid": 303, "start": "ticks:5"},
        });
        let mixed = |reach: Value| {
            json!([{"kind": "mixed-transfer", "role": "runner", "reach": reach,
                "progress": {"stop": {"state": "unsent"}}, "lane_tmux_servers": []}])
        };
        let rows = [
            ("stop-controller", json!([]), PaneRetirement::Window),
            (
                "request-transfer",
                json!([{"kind": "tmux-transfer", "role": "runner",
                    "progress": {"stop": {"state": "unsent"}}}]),
                PaneRetirement::Pane,
            ),
            (
                "request-transfer",
                mixed(
                    json!({"direction": "tmux-to-herdr", "predecessor": endpoint,
                    "pane": "%1", "worker": {"pid": 301, "start": "ticks:3"},
                    "destination": core}),
                ),
                PaneRetirement::DeadOnly,
            ),
            (
                "request-transfer",
                mixed(json!({"direction": "herdr-to-tmux", "predecessor": herdr,
                    "destination": endpoint, "session": "fleet"})),
                PaneRetirement::DeadOnly,
            ),
            (
                "request-transfer",
                mixed(json!({"direction": "herdr-to-herdr", "predecessor": herdr,
                    "destination": core})),
                PaneRetirement::DeadOnly,
            ),
        ];
        for (op, standing, expected) in rows {
            let id = format!("{op}:overseer:3:1-1");
            let intent: Intent = serde_json::from_value(json!({
                "id": id, "op": op, "target": "overseer:3",
                "created_at": "2026-01-29T15:20:00Z", "outcome": "unconfirmed",
                "obligations": {"standing": standing, "discharged": [], "signalled": false},
            }))
            .unwrap();
            let mut fleet: Value = serde_json::from_str(super::super::testing::FLEET).unwrap();
            fleet["intents"] = json!([intent]);
            std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
            let run = super::super::testing::run(
                &path,
                &settings,
                &env,
                dir.path(),
                dir.path().join("lane-mail"),
                &crate::clock::SystemClock,
            );
            let operation = Operation::open(
                &run,
                &intent,
                super::super::Bootstrap::controller(intent.op).unwrap(),
            )
            .unwrap();
            assert_eq!(operation.pane_retirement(), expected, "{op} {standing}");
        }
    }

    /// A dead recovery from a tmux controller to Herdr retires a worker
    /// proved gone whatever became of its pane: removed from its server, or
    /// gone with the exact server. A live transfer still refuses it. The
    /// departing endpoint carries its server's process start where the
    /// server answered, and none where it ended.
    #[test]
    fn dead_recovery_admits_a_tmux_predecessor_whose_pane_or_server_ended() {
        for (server_ends, by) in [(false, "pane-gone"), (true, "server-gone")] {
            let dir = tempfile::tempdir().unwrap();
            let private = host::Private::start(dir.path());
            let Reading::Live(server_process) = process::identity(private.0.pid) else {
                panic!("the server's process reads live");
            };
            let opened = private.ask(&["new-window", "-d", "-P", "-F", "#{pane_id} #{pane_pid}"]);
            let (pane, pid) = opened.trim().split_once(' ').unwrap();
            let Reading::Live(worker) = process::identity(pid.parse().unwrap()) else {
                panic!("the pane's process reads live");
            };
            let overseer: Overseer = serde_json::from_value(json!({
                "generation": 1,
                "server": private.0.pid,
                "server_start": private.0.start,
                "server_socket": private.0.socket,
                "pane": pane,
                "harness_pid": worker.pid,
                "harness_start": worker.start,
            }))
            .unwrap();
            let pane = pane.to_owned();
            // The server that survives is reaped when the row ends.
            let _standing = if server_ends {
                drop(private);
                None
            } else {
                private.ask(&["kill-pane", "-t", &pane]);
                Some(private)
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !matches!(process::still_runs(&worker), Reading::Gone) {
                assert!(std::time::Instant::now() < deadline, "the worker ended");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let live = dedicated_tmux_predecessor(&overseer, false).unwrap_err();
            assert_eq!(live.key(), by, "{live}");
            let (endpoint, recorded, recovered) =
                dedicated_tmux_predecessor(&overseer, true).unwrap();
            assert_eq!((recorded, recovered), (pane, worker));
            let expected = (!server_ends).then_some(server_process.start);
            assert_eq!(endpoint.process_start, expected, "{by}");
        }
    }

    #[test]
    fn process_account_distinguishes_a_missing_variable_from_an_unread_environment() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = (3..=49)
            .map(|field| field.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let rows = [
            ("CLAUDE_CONFIG_DIR=/account\0", "", Ok(Some("/account"))),
            ("HOME=/home\0", "4096 4107", Ok(None)),
            ("CLAUDE_CONFIG_DIR=\0", "4096 4115", Ok(None)),
            ("", "4096 4096", Ok(None)),
            ("", "0 0", Err("proc-unreadable")),
            ("", "4096 4100", Err("proc-unreadable")),
            ("", "4096", Err("proc-unreadable")),
            ("HOME=/home\0", "4096 4120", Err("proc-unreadable")),
            (
                "CLAUDE_CONFIG_DIR=/other",
                "4096 4120",
                Err("proc-unreadable"),
            ),
        ];
        for (environ, addresses, expected) in rows {
            std::fs::write(dir.path().join("environ"), environ).unwrap();
            std::fs::write(
                dir.path().join("stat"),
                format!("1 (runner) name) {prefix} {addresses}"),
            )
            .unwrap();
            assert_eq!(
                process_var_at(dir.path(), "CLAUDE_CONFIG_DIR")
                    .as_ref()
                    .map(Option::as_deref),
                expected.as_ref().copied(),
                "environment {environ:?}, stat addresses {addresses:?}",
            );
        }
    }

    /// A window opens in the session the opener's request names, over the
    /// setting's, over the opener's fallback (a lane's fleet record's, a
    /// controller's predecessor's); with none named,
    /// `tmux-session-unresolved`.
    #[test]
    fn the_requests_session_comes_before_the_settings_before_the_openers_fallback() {
        let named = Some("asked");
        let setting = Some("set");
        let fallback = Some("predecessor");
        assert_eq!(session_of(named, setting, fallback).unwrap(), "asked");
        assert_eq!(session_of(None, setting, fallback).unwrap(), "set");
        assert_eq!(session_of(None, None, fallback).unwrap(), "predecessor");
        let err = session_of(None, None, None).unwrap_err();
        assert_eq!(err.key(), "tmux-session-unresolved");
    }

    /// A Claude adoption records the process's own home and mode where the
    /// request names no path or the same one, so a named `$HOME/.claude` and
    /// the implicit default stay apart; a path the process does not run on
    /// is named. Where the process's environment is unread, as on a host
    /// with no `/proc`, a home vouched for that process stands on the same
    /// terms; with none that agrees, no mode, and the cause.
    #[test]
    fn a_claude_adoption_records_the_home_and_mode_its_process_runs_on() {
        let kept = |home: &str, named: bool| Kept {
            home: PathBuf::from(home),
            named,
        };
        let implicit = kept("/h/.claude", false);
        let explicit = kept("/h/.claude", true);
        // `$HOME/.claude` a link to a config dir elsewhere, the caller
        // supplying the link's target.
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("data").join("claude");
        std::fs::create_dir_all(&target).unwrap();
        let linked_home = root.path().join("home");
        std::fs::create_dir_all(&linked_home).unwrap();
        std::os::unix::fs::symlink(&target, linked_home.join(".claude")).unwrap();
        let linked = Kept {
            home: linked_home.join(".claude"),
            named: false,
        };
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            std::result::Result<Kept, &'static str>,
            Option<Kept>,
            Option<Kept>,
            Option<&'static str>,
        );
        let rows: [Row; 10] = [
            (
                "read through a link, its target named",
                target.to_str(),
                Ok(linked.clone()),
                None,
                Some(linked.clone()),
                None,
            ),
            (
                "read, none named",
                None,
                Ok(implicit.clone()),
                None,
                Some(implicit.clone()),
                None,
            ),
            (
                "read, its default path named",
                Some("/h/.claude"),
                Ok(implicit.clone()),
                None,
                Some(implicit.clone()),
                None,
            ),
            (
                "read named, the same path named",
                Some("/h/.claude/"),
                Ok(explicit.clone()),
                None,
                Some(explicit.clone()),
                None,
            ),
            (
                "read, another path named",
                Some("/x"),
                Ok(implicit.clone()),
                Some(implicit.clone()),
                Some(kept("/x", true)),
                None,
            ),
            (
                "unread, vouched, none named",
                None,
                Err("proc-absent"),
                Some(implicit.clone()),
                Some(implicit.clone()),
                None,
            ),
            (
                "unread, vouched, its path named",
                Some("/h/.claude"),
                Err("proc-absent"),
                Some(implicit.clone()),
                Some(implicit.clone()),
                None,
            ),
            (
                "unread, vouched, another path named",
                Some("/x"),
                Err("proc-absent"),
                Some(implicit.clone()),
                None,
                Some("proc-absent"),
            ),
            (
                "unread, a path named",
                Some("/h/.claude"),
                Err("proc-absent"),
                None,
                None,
                Some("proc-absent"),
            ),
            (
                "unread, nothing named",
                None,
                Err("proc-absent"),
                None,
                None,
                Some("proc-absent"),
            ),
        ];
        for (case, supplied, observed, vouched, home, cause) in rows {
            assert_eq!(
                adopted_home(supplied, observed, vouched),
                (home, cause),
                "{case}"
            );
        }
    }

    /// Where a process's environment is unread, the home vouched for it is
    /// the one its registration read from the caller's environment, else
    /// the record's where that record is this process's: a heal of the pane
    /// it names, or the identity it records. A replacement in the same
    /// pane, another pane's record and a record with no mode vouch nothing,
    /// so a replaced process's mode never carries over.
    #[test]
    fn a_home_is_vouched_only_for_the_process_its_reading_was_of() {
        let id = |start: &str| Identity {
            pid: 4242,
            start: start.to_owned(),
        };
        let implicit = Kept {
            home: PathBuf::from("/h/.claude"),
            named: false,
        };
        let record = |mode: Value| -> Overseer {
            serde_json::from_value(json!({
                "home": "/h/.claude",
                "home_implicit": mode,
                "harness_pid": 4242,
                "harness_start": "ticks:100",
            }))
            .unwrap()
        };
        let moded = record(json!(true));
        let unmoded = record(Value::Null);
        type Row<'a> = (
            &'a str,
            Option<Kept>,
            Option<&'a Overseer>,
            bool,
            Unnamed,
            Identity,
            Option<Kept>,
        );
        let rows: [Row; 8] = [
            (
                "a heal of the pane the record names",
                None,
                Some(&moded),
                true,
                Unnamed::Kept,
                id("ticks:200"),
                Some(implicit.clone()),
            ),
            (
                "the process the record names",
                None,
                Some(&moded),
                true,
                Unnamed::Launched,
                id("ticks:100"),
                Some(implicit.clone()),
            ),
            (
                "a replacement in the same pane",
                None,
                Some(&moded),
                true,
                Unnamed::Launched,
                id("ticks:200"),
                None,
            ),
            (
                "another pane's record",
                None,
                Some(&moded),
                false,
                Unnamed::Launched,
                id("ticks:100"),
                None,
            ),
            (
                "another pane's record, healed",
                None,
                Some(&moded),
                false,
                Unnamed::Kept,
                id("ticks:100"),
                None,
            ),
            (
                "a record with no mode",
                None,
                Some(&unmoded),
                true,
                Unnamed::Launched,
                id("ticks:100"),
                None,
            ),
            (
                "no record",
                None,
                None,
                false,
                Unnamed::Launched,
                id("ticks:100"),
                None,
            ),
            (
                "a registration's reading, over a replaced process's record",
                claude_home(Some("/c".to_owned()), Some(Path::new("/h"))),
                Some(&moded),
                true,
                Unnamed::Launched,
                id("ticks:200"),
                Some(Kept {
                    home: PathBuf::from("/c"),
                    named: true,
                }),
            ),
        ];
        for (case, registered, overseer, same, unnamed, identity, expected) in rows {
            assert_eq!(
                vouched_home(registered, overseer, same, unnamed, &identity),
                expected,
                "{case}"
            );
        }
        // A registration on a host with no `/proc` reads the caller's
        // `HOME` with no config dir named: that implicit default is what
        // the adoption records for a request naming its path.
        let registered = claude_home(None, Some(Path::new("/h")));
        assert_eq!(
            adopted_home(
                Some("/h/.claude"),
                Err("proc-absent"),
                vouched_home(registered, None, false, Unnamed::Launched, &id("ticks:100")),
            ),
            (Some(implicit), None)
        );
    }

    /// An adoption request states its posture and words as one pair: named
    /// words spell the posture, a named posture carries only the words
    /// named, and a request naming neither states none.
    #[test]
    fn an_adoption_request_states_its_posture_and_words_as_one_pair() {
        type Row<'a> = (
            Option<Permission>,
            Option<&'a [&'a str]>,
            Option<(Permission, &'a [&'a str])>,
        );
        let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let bypass: &[&str] = &["--dangerously-skip-permissions"];
        let narrow: &[&str] = &["--permission-mode", "dontAsk"];
        let rows: [Row; 7] = [
            (None, None, None),
            (None, Some(bypass), Some((Permission::Bypass, bypass))),
            (None, Some(narrow), Some((Permission::Native, narrow))),
            (None, Some(&[]), Some((Permission::Native, &[]))),
            (
                Some(Permission::Native),
                None,
                Some((Permission::Native, &[])),
            ),
            (
                Some(Permission::Bypass),
                None,
                Some((Permission::Bypass, &[])),
            ),
            (
                Some(Permission::Native),
                Some(narrow),
                Some((Permission::Native, narrow)),
            ),
        ];
        for (permission, extra_args, stated) in rows {
            let request = AdoptController {
                pane: "%1".to_owned(),
                terminal: None,
                socket: None,
                harness: "claude".to_owned(),
                session_id: None,
                account: None,
                home: None,
                model: None,
                effort: None,
                cwd: None,
                session_rows: None,
                permission,
                extra_args: extra_args.map(words),
            };
            assert_eq!(
                stated_posture(Harness::Claude, &request),
                stated.map(|(p, w)| (p, words(w))),
                "{permission:?} {extra_args:?}"
            );
        }
    }

    /// An adoption naming no posture whose harness says nothing of it keeps
    /// the posture recorded for that same pane and process, a full bypass
    /// included: a Codex, Copilot or Pi harness whose launch words cannot
    /// be read, which gives any other process its native defaults with no
    /// words, and a Claude harness whose rows hold only its launch's first
    /// start, which gives any other process, or a record whose permission
    /// is already unread, `mode-unreported`. A Claude harness whose host
    /// gives no directory to find its rows takes the launch-words route. The other processes: a respawn
    /// in the pane, another pane, a record with no harness identity, a
    /// record with no permission.
    #[test]
    fn an_unstated_posture_keeps_the_recorded_process_posture_and_no_other() {
        let read = Identity {
            pid: 4242,
            start: "ticks:100".to_owned(),
        };
        let record = |extra: Value| -> Overseer {
            let mut fields = json!({
                "generation": 1,
                "permission": "bypass",
                "extra_args": ["--dangerously-skip-permissions"],
            });
            let fields_map = fields.as_object_mut().unwrap();
            for (key, value) in extra.as_object().unwrap() {
                // A null member leaves the field out, as a record written
                // before the field existed does.
                match value {
                    Value::Null => fields_map.remove(key),
                    _ => fields_map.insert(key.clone(), value.clone()),
                };
            }
            serde_json::from_value(fields).unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let launched_only = dir.path().join("session-rows.jsonl");
        std::fs::write(
            &launched_only,
            "{\"at\":1,\"event\":\"SessionStart\",\"harness\":\"claude\",\"session_id\":\"s1\",\"source\":\"startup\",\"harness_pid\":4242,\"harness_start\":\"ticks:100\"}\n",
        )
        .unwrap();
        let same_process = json!({"harness_pid": 4242, "harness_start": "ticks:100"});
        let respawned = json!({"harness_pid": 4242, "harness_start": "ticks:200"});
        let native = Ok(Some((Permission::Native, Vec::new())));
        let unreported = Err("mode-unreported");
        let mut rows = vec![
            (
                "claude, same pane, pid and start",
                Harness::Claude,
                true,
                same_process.clone(),
                Ok(None),
            ),
            (
                "claude, same pane, pid and start, its permission unread",
                Harness::Claude,
                true,
                json!({"harness_pid": 4242, "harness_start": "ticks:100",
                       "permission_unread": "rows-unrecorded"}),
                unreported.clone(),
            ),
            (
                "claude, same pane and pid, respawned start",
                Harness::Claude,
                true,
                respawned.clone(),
                unreported,
            ),
            (
                "codex, same pane and pid, respawned start",
                Harness::Codex,
                true,
                respawned.clone(),
                native.clone(),
            ),
        ];
        for harness in [Harness::Copilot, Harness::Pi] {
            rows.extend([
                (
                    "same pane, pid and start",
                    harness,
                    true,
                    same_process.clone(),
                    Ok(None),
                ),
                (
                    "same pane and pid, respawned start",
                    harness,
                    true,
                    respawned.clone(),
                    native.clone(),
                ),
                (
                    "another pane, same pid and start",
                    harness,
                    false,
                    same_process.clone(),
                    native.clone(),
                ),
                (
                    "same pane, no harness pid",
                    harness,
                    true,
                    json!({"harness_start": "ticks:100"}),
                    native.clone(),
                ),
                (
                    "same pane, pid and start, record with no permission",
                    harness,
                    true,
                    json!({
                        "harness_pid": 4242,
                        "harness_start": "ticks:100",
                        "permission": null,
                        "extra_args": null,
                    }),
                    native.clone(),
                ),
            ]);
        }
        for (case, harness, same, extra, expected) in rows {
            let recorded = record(extra);
            assert_eq!(
                adopted_posture(
                    harness,
                    None,
                    Unnamed::Launched,
                    Ok(launched_only.as_path()),
                    || None,
                    same,
                    Some(&recorded),
                    &read,
                    crate::rows::RowWriter::Tmux(Some(&read)),
                    Some("s1"),
                ),
                expected,
                "{harness:?} {case}"
            );
        }
        // A Claude harness whose host gives no directory to find its rows
        // in takes its launch words, as before its mode was read.
        for (case, extra, expected) in [
            ("same process", same_process, Ok(None)),
            ("respawned start", respawned, native),
        ] {
            assert_eq!(
                adopted_posture(
                    Harness::Claude,
                    None,
                    Unnamed::Launched,
                    Err("cwd-unreadable"),
                    || None,
                    true,
                    Some(&record(extra)),
                    &read,
                    crate::rows::RowWriter::Tmux(Some(&read)),
                    Some("s1"),
                ),
                expected,
                "claude with no directory, {case}"
            );
        }
    }

    /// An adoption's write records the posture it read, or the unread cause
    /// where its rows file is located; an unread permission whose rows file
    /// could not be located, its checkout's git roots unread, refuses by that
    /// cause, since nothing could clear it. A check records nothing and
    /// refuses nothing here.
    #[test]
    fn an_unread_adoption_with_no_rows_file_to_read_is_refused() {
        let file = Path::new("/r/tmp/lane-mail/overseer/session-1-2.jsonl");
        let plan = Some((
            Permission::Native,
            vec!["--permission-mode".to_owned(), "plan".to_owned()],
        ));
        type Row = (
            &'static str,
            std::result::Result<Option<(Permission, Vec<String>)>, &'static str>,
            std::result::Result<&'static Path, &'static str>,
            bool,
            std::result::Result<
                (Option<(Permission, Vec<String>)>, Option<&'static str>),
                &'static str,
            >,
        );
        let rows: [Row; 5] = [
            (
                "read, located",
                Ok(plan.clone()),
                Ok(file),
                true,
                Ok((plan.clone(), None)),
            ),
            (
                "read, checkout unread",
                Ok(plan.clone()),
                Err("checkout-unresolved"),
                true,
                Ok((plan.clone(), None)),
            ),
            (
                "unread, located",
                Err("mode-unreported"),
                Ok(file),
                true,
                Ok((None, Some("mode-unreported"))),
            ),
            (
                "unread, checkout unread",
                Err("checkout-unresolved"),
                Err("checkout-unresolved"),
                true,
                Err("checkout-unresolved"),
            ),
            (
                "unread, checkout unread, a check",
                Err("checkout-unresolved"),
                Err("checkout-unresolved"),
                false,
                Ok((None, Some("checkout-unresolved"))),
            ),
        ];
        for (case, posture, located, apply, expected) in rows {
            assert_eq!(
                recorded_or_refused(posture, located, apply),
                expected,
                "{case}"
            );
        }
    }

    /// The words each harness spells its launch choices with, as its own
    /// launch writes them and as a person types them by hand.
    #[test]
    fn a_running_sessions_words_spell_its_model_effort_and_posture() {
        type Row<'a> = (
            Harness,
            &'a [&'a str],
            Option<&'a str>,
            Option<&'a str>,
            Permission,
            &'a [&'a str],
        );
        let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let rows: [Row; 6] = [
            (
                Harness::Claude,
                &[
                    "claude",
                    "--model",
                    "opus",
                    "--effort",
                    "high",
                    "--permission-mode",
                    "dontAsk",
                    "Read the handoff",
                ],
                Some("opus"),
                Some("high"),
                Permission::Native,
                &["--permission-mode", "dontAsk"],
            ),
            (
                Harness::Claude,
                &[
                    "node",
                    "/opt/claude/cli.js",
                    "--dangerously-skip-permissions",
                    "--model=fable",
                ],
                Some("fable"),
                None,
                Permission::Bypass,
                &["--dangerously-skip-permissions"],
            ),
            (
                Harness::Codex,
                &[
                    "codex",
                    "-m",
                    "gpt-5",
                    "-c",
                    "check_for_update_on_startup=false",
                    "-c",
                    "model_reasoning_effort=xhigh",
                    "--dangerously-bypass-approvals-and-sandbox",
                ],
                Some("gpt-5"),
                Some("xhigh"),
                Permission::Bypass,
                &["--dangerously-bypass-approvals-and-sandbox"],
            ),
            (
                Harness::Copilot,
                &[
                    "node",
                    "/opt/copilot/index.js",
                    "--model",
                    "gpt-5",
                    "--reasoning-effort",
                    "low",
                    "--allow-all-tools",
                ],
                Some("gpt-5"),
                Some("low"),
                Permission::Native,
                &["--allow-all-tools"],
            ),
            (
                Harness::Pi,
                &["pi", "--model", "anthropic/claude-opus-5-5:high"],
                Some("anthropic/claude-opus-5-5:high"),
                None,
                Permission::Native,
                &[],
            ),
            (Harness::Claude, &[], None, None, Permission::Native, &[]),
        ];
        for (harness, argv, model, effort, permission, kept) in rows {
            assert_eq!(
                spelled(harness, &words(argv)),
                Spelled {
                    model: model.map(str::to_owned),
                    effort: effort.map(str::to_owned),
                    permission,
                    words: words(kept),
                },
                "{harness:?} {argv:?}"
            );
        }
    }
}
