//! The controller's identity read: what the record holds for its controller,
//! whether that controller still runs, the open controller intents, and,
//! for a caller that names its own pane, whether the record is that pane's
//! session. The turn-end check, the mailbox's peer reader and Jarvis's
//! status read it.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::{MEMBER, Overseer};
use crate::effects::{Proof, overseer_socket, overseer_target_of, predecessor_identity, proof_of};
use crate::error::{Error, Result};
use crate::host;
use crate::process;
use crate::reading::Reading;
use crate::record;
use crate::settings::EngineSettings;

/// The caller's own session: its tmux server and pane, the socket its
/// server answers on, and its harness, launch home and native session id.
pub struct CallerKey<'a> {
    pub server: &'a str,
    pub socket: Option<&'a Path>,
    pub pane: &'a str,
    pub harness: &'a str,
    pub home: &'a str,
    pub session: &'a str,
}

/// How the record's controller stands to the caller's pane: `bound` names
/// that pane on the caller's server started at the recorded start;
/// `unstarted` names it on a record that carries no start; `other` names
/// anything else; `none` is a record with no controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Binding {
    Bound,
    Unstarted,
    Other,
    None,
}

/// What the caller group adds: the binding, whether the record's native
/// identity admits the caller's session, and the launch a model check is
/// bound to.
#[derive(Debug, Serialize)]
pub struct CallerAnswer {
    pub binding: Binding,
    pub native_match: bool,
    pub model_launch: Value,
}

/// An open controller intent.
#[derive(Debug, Serialize)]
pub struct OpenIntent {
    pub id: String,
    pub op: &'static str,
    pub target: String,
}

/// The status reply. `recorded` is the controller member as the record
/// holds it, null where the document holds none; `server_start` is the
/// recorded start.
#[derive(Debug, Serialize)]
pub struct Status {
    pub recorded: Option<Value>,
    pub live: bool,
    pub server_start: Value,
    pub open_intents: Vec<OpenIntent>,
    #[serde(flatten)]
    pub caller: Option<CallerAnswer>,
    #[serde(rename = "binding", skip_serializing_if = "Option::is_none")]
    pub herdr_binding: Option<Binding>,
}

/// The status of the controller the record at `path` holds; `record-missing`
/// where no document stands. A server is asked only on the socket the record
/// names or the caller's own.
pub fn status(
    path: &Path,
    settings: &EngineSettings,
    caller: Option<&CallerKey>,
) -> Result<Status> {
    status_for(path, settings, caller, None)
}

pub fn status_herdr(
    path: &Path,
    settings: &EngineSettings,
    terminal: &host::HerdrTerminal,
) -> Result<Status> {
    status_for(path, settings, None, Some(terminal))
}

/// A confined hook can prove its published foreground through its ancestry
/// without opening a core socket.
pub fn proves_herdr_hook(
    binding: &host::HerdrController,
    settings: &EngineSettings,
) -> Result<bool> {
    let binaries = settings.harness_binaries.get()?;
    binding.serves_hook(&|name| {
        crate::harness::Harness::ALL.iter().any(|harness| {
            harness.owns_process_of(binaries.get(harness).map(std::path::PathBuf::as_path), name)
        })
    })
}

fn status_for(
    path: &Path,
    settings: &EngineSettings,
    caller: Option<&CallerKey>,
    terminal: Option<&host::HerdrTerminal>,
) -> Result<Status> {
    let doc = record::read_document(path)?.ok_or_else(|| Error::RecordMissing {
        path: path.to_path_buf(),
    })?;
    let overseer = record::field(path, &doc, MEMBER)?;
    status_of(path, &doc, overseer, settings, caller, terminal)
}

/// Find the pane a recorded tmux session names before checking its server.
pub fn tmux_pane(path: &Path, session: &str) -> Result<Option<String>> {
    Ok(tmux_record(path, Some(session))?.and_then(|(_, overseer)| {
        overseer
            .extra
            .get("pane")
            .and_then(Value::as_str)
            .filter(|pane| !pane.is_empty())
            .map(str::to_owned)
    }))
}

/// Read a tmux caller's binding. Only a record on tmux needs a live proof
/// for this caller. The host check and proof use the same record snapshot.
pub fn tmux_status(
    path: &Path,
    settings: &EngineSettings,
    caller: &CallerKey,
) -> Result<Option<Status>> {
    let Some((doc, overseer)) = tmux_record(path, None)? else {
        return Ok(None);
    };
    status_of(path, &doc, Some(overseer), settings, Some(caller), None).map(Some)
}

fn tmux_record(path: &Path, session: Option<&str>) -> Result<Option<(record::Document, Overseer)>> {
    let Some(doc) = record::read_document(path)? else {
        return Ok(None);
    };
    let Some(overseer) = record::field::<Overseer>(path, &doc, MEMBER)? else {
        return Ok(None);
    };
    if session.is_some_and(|session| overseer.session_id.as_deref() != Some(session))
        || overseer.herdr()?.is_some()
    {
        return Ok(None);
    }
    Ok(Some((doc, overseer)))
}

fn status_of(
    path: &Path,
    doc: &record::Document,
    overseer: Option<Overseer>,
    settings: &EngineSettings,
    caller: Option<&CallerKey>,
    terminal: Option<&host::HerdrTerminal>,
) -> Result<Status> {
    let member: Option<Value> = record::field(path, doc, MEMBER)?;
    let open_intents = crate::journal::intents(path, doc)?
        .into_iter()
        .filter(|i| i.open() && i.op.on_controller())
        .map(|i| OpenIntent {
            id: i.id,
            op: i.op.word(),
            target: i.target,
        })
        .collect();
    let live = match (&overseer, terminal) {
        (Some(overseer), Some(terminal)) => {
            let binding = overseer
                .herdr()?
                .filter(|binding| binding.terminal.matches_named(terminal))
                .filter(|_| overseer.extra.get("off").is_none_or(Value::is_null))
                .ok_or_else(|| Error::refused("hc-caller-unproved", &[]))?;
            if !proves_herdr_hook(&binding, settings)? {
                return Err(Error::refused("hc-caller-unproved", &[]));
            }
            true
        }
        (None, Some(_)) => return Err(Error::refused("hc-caller-unproved", &[])),
        (Some(overseer), None) => live(overseer, settings, caller.and_then(|c| c.socket))?,
        (None, None) => false,
    };
    let word = |key: &str| member.as_ref().map_or_else(String::new, |m| text(&m[key]));
    let caller = caller.map(|c| {
        let binding = match &overseer {
            None => Binding::None,
            Some(overseer) if word("server") == c.server && pane_of(&member) == c.pane => {
                match member.as_ref().map(|m| &m["server_start"]) {
                    None | Some(Value::Null) => Binding::Unstarted,
                    Some(recorded) => match caller_start(overseer, c) {
                        Some(start) if text(recorded) == start.to_string() => Binding::Bound,
                        Some(_) | None => Binding::Other,
                    },
                }
            }
            Some(_) => Binding::Other,
        };
        let native_match = super::heal::native_match(
            member.as_ref().unwrap_or(&Value::Null),
            c.harness,
            c.home,
            c.session,
        );
        let model_launch = member.as_ref().map_or(Value::Null, |m| {
            super::model::launch_of(&super::model::Place::Controller, m)
        });
        CallerAnswer {
            binding,
            native_match,
            model_launch,
        }
    });
    Ok(Status {
        server_start: member
            .as_ref()
            .map_or(Value::Null, |m| m["server_start"].clone()),
        recorded: member,
        live,
        open_intents,
        caller,
        herdr_binding: terminal.map(|_| Binding::Bound),
    })
}

/// Read the adopted Herdr binding so a hook can compare its native identity
/// before making a live caller check or attempting a repair.
pub fn herdr_record(path: &Path) -> Result<Option<(Value, host::HerdrController)>> {
    let Some(doc) = record::read_document(path)? else {
        return Ok(None);
    };
    let Some(member) = record::field::<Value>(path, &doc, MEMBER)? else {
        return Ok(None);
    };
    if member.get("off").is_some_and(|off| !off.is_null()) {
        return Ok(None);
    }
    let overseer: Overseer =
        serde_json::from_value(member.clone()).map_err(|source| Error::Json {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(overseer.herdr()?.map(|binding| (member, binding)))
}

/// Observe the Herdr controller from the record the caller already read.
pub fn observe_herdr(overseer: &Overseer) -> Result<Option<bool>> {
    let Some(binding) = overseer.herdr()? else {
        return Ok(None);
    };
    if overseer.extra.get("off").is_some_and(|off| !off.is_null()) {
        return Ok(Some(false));
    }
    binding.live().map(Some)
}

/// A record value as the shell writers compare it: a string as it is, a
/// number in decimal, anything else empty.
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// The session the record names: its pane on tmux, its session elsewhere.
fn pane_of(member: &Option<Value>) -> String {
    member.as_ref().map_or_else(String::new, |m| {
        let pane = text(&m["pane"]);
        if pane.is_empty() {
            text(&m["session"])
        } else {
            pane
        }
    })
}

/// The start of the caller's server, read on the caller's socket, else the
/// record's: none where no socket is named, none answers, or another server
/// answers there.
fn caller_start(overseer: &Overseer, caller: &CallerKey) -> Option<u64> {
    let socket = caller
        .socket
        .map(Path::to_path_buf)
        .or_else(|| overseer_socket(overseer))?;
    let pid = caller.server.parse().ok()?;
    let server = host::recorded_server(&socket, pid).ok()?;
    (server.pid.to_string() == caller.server).then_some(server.start)
}

/// Whether the recorded controller still runs: its recorded identity live,
/// else its recorded pane standing on the recorded server with no proof it
/// is gone; a kept-dead pane is no controller. A reading that cannot be
/// made refuses `controller-unreadable` with its cause rather than answer
/// either way.
fn live(overseer: &Overseer, settings: &EngineSettings, named: Option<&Path>) -> Result<bool> {
    let unreadable = |cause: &str| Error::refused("controller-unreadable", &[("cause", cause)]);
    if let Some(live) = observe_herdr(overseer).map_err(|error| unreadable(error.key()))? {
        return Ok(live);
    }
    if let Some(identity) = predecessor_identity(overseer) {
        return match process::still_runs(&identity) {
            Reading::Live(_) => Ok(true),
            Reading::Gone => Ok(false),
            Reading::Unreadable { cause } => Err(unreadable(cause)),
        };
    }
    let target = overseer_target_of(&settings.harness_binaries, overseer)?;
    match proof_of(overseer, target.as_ref(), named) {
        Proof::Standing { .. } => Ok(true),
        Proof::Proven { .. } | Proof::Empty | Proof::Unproven { .. } => Ok(false),
        Proof::Unreadable { cause } => Err(unreadable(cause)),
    }
}
