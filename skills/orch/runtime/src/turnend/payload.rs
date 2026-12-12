//! The harness payload a turn end reads, and who made the call it
//! describes: the lead, a subagent, or a caller the payload cannot name.
//! Copilot's payloads name no agent, so its lead sessions are recorded,
//! one file per session id: a custom subagent's tool-call payloads carry
//! its own session id and nothing else that names it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::answer::{LEAD_DAYS, Said};
use crate::watch::context::ContextRecord;

/// Who made the call the payload describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Lead,
    Subagent,
    /// A Copilot call from no recorded lead session: handed no mail and
    /// acknowledging none, so a subagent cannot take the lead's directive.
    Unknown,
}

/// The fields a turn end reads from its payload. A field present with a
/// type the reader does not take refuses the whole payload, never reads as
/// absent.
pub struct Payload {
    /// The harness set `stop_hook_active`: this turn was continued because a
    /// stop hook blocked the one before it.
    pub active: bool,
    pub caller: Caller,
    pub transcript: String,
    /// The session id, empty where the payload spells it outside the
    /// alphabet a harness spells one in: a record keyed by it then falls
    /// back as for a payload carrying none.
    pub session: String,
    pub tool: String,
    /// The payload has Copilot's shape (`timestamp` or `sessionId`).
    pub copilot_call: bool,
    pub trigger: String,
    /// `kendex_ack` leaves the acknowledgement to the caller that sends the
    /// context on, the Pi wake.
    pub ack_by_caller: bool,
    /// The session directory a Copilot context reading names; read on the
    /// usage arm alone.
    pub cwd: String,
    /// Claude's `PostModelSwitch` reaches the turn-end arm.
    pub model_switch: bool,
    /// The model id a `PostModelSwitch` names its session switched to
    /// (`to_model`).
    pub observed: String,
    value: Value,
}

/// The cause a payload is refused with, and whether that payload still set
/// `stop_hook_active`: a payload that parses as an object says its turn end
/// was continued even where another field it carries is refused.
pub struct Invalid(pub String, bool);

impl Invalid {
    fn of(cause: String) -> Invalid {
        Invalid(cause, false)
    }

    pub fn continued(&self) -> bool {
        self.1
    }
}

impl Payload {
    /// The payload `bytes` hold, decoded for `usage` where that arm reads
    /// the session directory. An empty payload carries no field. Bytes past
    /// UTF-8 are read as the replacement character, as a JSON reader reads
    /// them.
    pub fn decode(bytes: &[u8], usage: bool) -> Result<Payload, Invalid> {
        let text = String::from_utf8_lossy(bytes);
        let mut values = serde_json::Deserializer::from_str(&text).into_iter::<Value>();
        let value = match values.next() {
            None => Value::Null,
            Some(Ok(value)) => value,
            Some(Err(e)) => return Err(Invalid::of(e.to_string())),
        };
        if let Some(next) = values.next() {
            return Err(Invalid::of(match next {
                Ok(_) => "the payload holds more than one JSON document".to_owned(),
                Err(e) => e.to_string(),
            }));
        }
        if !matches!(value, Value::Object(_) | Value::Null) {
            return Err(Invalid::of(format!(
                "the payload is a {}, not an object",
                kind(&value)
            )));
        }
        let active = value.get("stop_hook_active") == Some(&Value::Bool(true));
        Payload::fields(value, active, usage).map_err(|Invalid(cause, _)| Invalid(cause, active))
    }

    /// The fields of the object `value`, whose `stop_hook_active` read
    /// `active`.
    fn fields(value: Value, active: bool, usage: bool) -> Result<Payload, Invalid> {
        let field = |name: &str| value.get(name).filter(|v| !v.is_null());
        let text_of = |name: &str| -> Result<String, Invalid> {
            match field(name) {
                None => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.clone()),
                Some(other) => Err(Invalid::of(format!(
                    "{name} is a {}, not a string",
                    kind(other)
                ))),
            }
        };
        let either = |first: &str, second: &str| {
            if field(first).is_some() {
                text_of(first)
            } else {
                text_of(second)
            }
        };
        let subagent = value.get("hook_event_name").and_then(Value::as_str) == Some("SubagentStop")
            || !(text_of("agent_id")? + &text_of("agent_type")?).is_empty();
        let transcript = either("transcript_path", "transcriptPath")?;
        let session = either("session_id", "sessionId")?;
        let tool = either("tool_name", "toolName")?;
        let copilot_call = value.get("timestamp").is_some() || value.get("sessionId").is_some();
        let trigger = text_of("trigger")?;
        let ack_by_caller = value.get("kendex_ack").and_then(Value::as_str) == Some("caller");
        let cwd = if usage {
            text_of("cwd")?
        } else {
            String::new()
        };
        let model_switch =
            value.get("hook_event_name").and_then(Value::as_str) == Some("PostModelSwitch");
        let observed = text_of("to_model")?;
        Ok(Payload {
            active,
            caller: if subagent {
                Caller::Subagent
            } else {
                Caller::Lead
            },
            transcript,
            session: session_alphabet(session),
            tool,
            copilot_call,
            trigger,
            ack_by_caller,
            cwd,
            model_switch,
            observed,
            value,
        })
    }

    /// The field `name` as the payload holds it, `None` where it holds none:
    /// the agent scan reads Claude's task registry and Codex's call id,
    /// whose own forms it judges.
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.value.get(name)
    }

    /// The context window the payload names, `Ok(None)` where it names
    /// none. Read by the judgments that take a window, never at decode: a
    /// shape this install does not take leaves those judgments unavailable,
    /// not the halt and the mail of the same call unjudged.
    pub fn context_window(&self) -> Result<Option<u64>, Invalid> {
        let Some(window) = self.value.get("context_window").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let size = window.get("context_window_size").unwrap_or(window);
        whole(size).map(Some).ok_or_else(|| {
            Invalid::of(format!(
                "context_window {window} must be a positive whole number or an object with a positive whole-number context_window_size"
            ))
        })
    }

    /// The CLI sends epoch milliseconds for `agentStop` and an ISO timestamp
    /// in the VS Code-compatible `Stop` payload. Older payloads omit it.
    pub(super) fn copilot_stop_time(&self) -> Option<u64> {
        let timestamp = self.field("timestamp")?;
        timestamp.as_u64().or_else(|| {
            let stamp = timestamp.as_str()?.parse::<jiff::Timestamp>().ok()?;
            u64::try_from(stamp.as_millisecond()).ok()
        })
    }

    /// The command the call about to run carries, where each harness
    /// carries it: `tool_input.command`, or Copilot's `toolArgs.command`,
    /// whose `toolArgs` arrives as an object or as one JSON-encoded string.
    /// Empty where neither names a string; a `toolArgs` string that is no
    /// JSON refuses the payload.
    pub fn command(&self) -> Result<String, Invalid> {
        if let Some(command) = self
            .value
            .get("tool_input")
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str)
        {
            return Ok(command.to_owned());
        }
        let args = match self.value.get("toolArgs") {
            None | Some(Value::Null) => return Ok(String::new()),
            Some(Value::String(encoded)) => serde_json::from_str::<Value>(encoded)
                .map_err(|e| Invalid::of(format!("toolArgs: {e}")))?,
            Some(args) => args.clone(),
        };
        Ok(args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A positive whole number, spelled as an integer or as a float with no
/// fraction.
fn whole(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(n) = number.as_u64() {
        return (n > 0).then_some(n);
    }
    let f = number.as_f64()?;
    // A positive float with no fraction below `u64::MAX` converts exactly.
    (f > 0.0 && f.fract() == 0.0 && f < u64::MAX as f64).then_some(f as u64)
}

/// The id held to the alphabet a harness spells one in, so it can be
/// composed into a record and a path; any other spelling reads as none.
fn session_alphabet(session: String) -> String {
    let plain = session
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if plain { session } else { String::new() }
}

/// Copilot's lead records and the pending reading markers its context
/// extension leaves, keyed by the payload's session in the hook cache.
pub struct Leads {
    dir: PathBuf,
    usage: PathBuf,
}

/// A keyed line a lead record write leaves for stderr, with its cause.
pub struct Note {
    pub said: Said,
    pub cause: String,
}

impl Leads {
    /// The context reader and turn end use the same cache: in a confined
    /// Copilot lane its status directory belongs to its bound session.
    /// Other callers keep their records in the user's cache.
    pub(super) fn for_copilot(home: &str) -> Leads {
        let account = std::env::var_os("COPILOT_HOME").filter(|value| !value.is_empty());
        let cache = match (agent_runtime::confine::confined(), account) {
            (true, Some(account)) => PathBuf::from(account)
                .join(agent_runtime::context::COPILOT_STATUS_DIR)
                .join(".lane-mail"),
            _ => PathBuf::from(format!("{home}/.cache/lane-mail")),
        };
        Leads {
            dir: cache.join("copilot-leads"),
            usage: cache.join("copilot-usage"),
        }
    }

    /// The lead record of `session`; none for a payload naming no session.
    pub fn file(&self, session: &str) -> Option<PathBuf> {
        agent_runtime::context::session_bound(session).then(|| self.dir.join(session))
    }

    /// The context reading `session`'s lead record keeps, the box of a
    /// managed Copilot Jarvis session the fleet record does not bind:
    /// `Ok(None)` where it keeps none (no session, no record, or the empty
    /// record a lead's start leaves); `Err` with the cause where the record
    /// cannot be read.
    pub fn reading(&self, session: &str) -> Result<Option<String>, String> {
        let Some(file) = self.file(session) else {
            return Ok(None);
        };
        match std::fs::read_to_string(file) {
            Ok(text) => Ok((!text.is_empty()).then_some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Keep `record` as `session`'s context reading in its lead record,
    /// which stays the lead's identity. A reading the record cannot take
    /// leaves it emptied where it can be, so no older figure is judged as
    /// room. `Err` with the record and the causes.
    pub fn keep_reading(
        &self,
        session: &str,
        record: &ContextRecord,
    ) -> Result<(), (PathBuf, String)> {
        let Some(file) = self.file(session) else {
            return Err((self.dir.clone(), "the payload names no session".to_owned()));
        };
        let Err(cause) = record.write_at(&file) else {
            return Ok(());
        };
        let cause = match empty(&file) {
            Ok(()) => cause,
            Err(stands) => format!("{cause}\n{stands}"),
        };
        Err((file, cause))
    }

    /// The marker the context extension leaves while a reading of
    /// `session` is on its way to the record; none for a payload naming no
    /// session.
    pub fn pending(&self, session: &str) -> Option<PathBuf> {
        agent_runtime::context::session_bound(session).then(|| self.usage.join(session))
    }

    /// Whether `session` is a lead this install recorded.
    pub fn recorded(&self, session: &str) -> bool {
        self.file(session)
            .is_some_and(|file| std::fs::metadata(file).is_ok_and(|meta| meta.is_file()))
    }

    /// Record `session` as a lead at `now`, and with `prune` remove every
    /// record and pending marker untouched for [`LEAD_DAYS`]. A record that
    /// cannot be written is reported, never refused: the session goes on as
    /// a caller its tool calls leave unknown. A pruned lead that still runs
    /// records itself again at its next turn end.
    pub fn record(&self, session: &str, prune: bool, now: SystemTime) -> Vec<Note> {
        let Some(file) = self.file(session) else {
            return vec![Note {
                said: Said::LeadUnnamed,
                cause: String::new(),
            }];
        };
        if let Err(cause) = touch(&self.dir, &file, now) {
            return vec![Note {
                said: Said::LeadUnrecorded(file),
                cause,
            }];
        }
        let mut notes = Vec::new();
        for dir in [&self.dir, &self.usage] {
            if !prune || !std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            let mut causes = Vec::new();
            prune_older(dir, now, &mut causes);
            if !causes.is_empty() {
                notes.push(Note {
                    said: Said::LeadsUnpruned(dir.clone()),
                    cause: causes.join("\n"),
                });
            }
        }
        notes
    }
}

/// Make `file` under `dir`, or move its modification time to `now` where it
/// stands, which is what the prune reads.
#[allow(
    clippy::disallowed_methods,
    reason = "the Copilot lead record's identity writer, outside every workflow record"
)]
fn touch(dir: &Path, file: &Path, now: SystemTime) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    handle
        .set_modified(now)
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Empty the lead record `file`, keeping it as the lead's identity. `Err`
/// names the file and the cause where it could not be emptied.
#[allow(
    clippy::disallowed_methods,
    reason = "the emptying of a Copilot lead record whose reading could not be replaced, outside every workflow record"
)]
fn empty(file: &Path) -> Result<(), String> {
    std::fs::File::create(file)
        .map(drop)
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Remove every plain file under `dir`, at any depth, whose modification
/// time is more than [`LEAD_DAYS`] whole days before `now`; a link is never
/// followed or removed. What could not be read or removed is left with its
/// cause in `causes`, and the walk goes on.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune of the Copilot lead records and pending markers, which no workflow record holds"
)]
fn prune_older(dir: &Path, now: SystemTime, causes: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            causes.push(format!("{}: {e}", dir.display()));
            return;
        }
    };
    let age = Duration::from_secs((LEAD_DAYS + 1) * 86_400);
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                causes.push(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                causes.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        if meta.is_dir() {
            prune_older(&path, now, causes);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let stale = meta
            .modified()
            .ok()
            .and_then(|modified| modified.checked_add(age))
            .is_some_and(|due| due <= now);
        if stale && let Err(e) = std::fs::remove_file(&path) {
            causes.push(format!("{}: {e}", path.display()));
        }
    }
}

#[cfg(test)]
#[path = "payload_tests/tests.rs"]
mod tests;
