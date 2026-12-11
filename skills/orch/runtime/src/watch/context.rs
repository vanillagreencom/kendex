//! The context record a session's turn-end hook writes, `context.json` in
//! the session's mailbox: the overseer's, read three-valued as its own,
//! another session's, absent, or unreadable with its cause (a record
//! another session wrote, a predecessor's until this one's first reading,
//! says nothing of this one: one naming another pane, a harness other than
//! the fleet record's for the pane, or a session other than the pane's
//! latest `SessionStart` row names); and a lane's, read from its own
//! mailbox by the same rule for the report duty, through its host where
//! its record names one.
//!
//! The judgements, each over a record the session owns: `--context
//! TOKENS:WINDOW` (with a third field for a Codex compaction limit) handed
//! to the account judge, so the watch judges the
//! context mark between turn ends as the hook judges it at one; `stale`,
//! a record more than [`STALE_SECS`] old with a later Stop. For Copilot,
//! the watch also requires a lead prompt between the reading and that
//! Stop; `unmeasured`, a record carrying
//! a gap instead of a reading, said to the overseer once and to the owner
//! on the next pass; and `wedged`, a reading that fills a verified limit with no
//! Stop row after it, which the observation duty reads as the session gone
//! (`source=context`). A reading the judge cannot take is noted on stderr
//! and settles nothing.

use std::io::Write;
use std::path::{Path, PathBuf};

use agent_runtime::clock;
use agent_runtime::context::CLAUDE_DECLARED_WINDOW_SOURCE;
use agent_runtime::controller::views::{Caller, Posture, Record};
use agent_runtime::harness::Harness;
use agent_runtime::reading::Reading;
use serde_json::{Map, Value};

use super::hosted::{self, Answer, Files};
use super::lanes::Readers;
use super::overseer::{ContextRule, ContextSample, session_home};
use crate::marker::CONTEXT_RECORD;
use crate::state::Lane;

/// Minimum age for the stale judgement (`OVERSEER_CONTEXT_STALE_SECS`).
pub const STALE_SECS: u64 = 3600;

/// The baseline row kind one standing gap's turn is kept under, keyed by
/// the pane key: `<gap>|told` then `<gap>|alerted`.
pub const GAP_ROW: &str = "overseer-context-gap";

const PANE_KEY_FIELD: &str = "pane_key";

/// The record's fields as the turn end writes them (`turnend/marks.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextRecord {
    pub harness: Option<String>,
    /// The tokens the last response left in the context; `None` with a gap.
    pub tokens: Option<u64>,
    /// The window the adapter named, where it named one.
    pub window: Option<u64>,
    pub model: Option<String>,
    /// Where the window came from, where the adapter names the source.
    pub capacity_source: Option<String>,
    pub codex: Option<Box<CodexContextMark>>,
    pub session_id: Option<String>,
    pub pane_key: Option<String>,
    /// The session's transcript as its own payload named it: the review
    /// admission reads it by the record, the lane naming no input.
    pub transcript: Option<String>,
    /// Why a turn end took no reading, where it took none.
    pub gap: Option<String>,
    pub at: Option<String>,
}

/// The limits and mark recorded with a Codex rollout reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexContextMark {
    pub compaction_limit: Option<u64>,
    pub tokens: Option<u64>,
    pub source: Option<String>,
}

impl ContextRecord {
    /// The record as this reader admits it: an object
    /// whose `tokens` is a number with no gap, or whose `tokens` is null
    /// with a non-empty `gap`. Anything else is a record this reader
    /// cannot judge.
    pub fn parse(text: &str) -> Result<ContextRecord, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Self::from_value(&value)
    }

    fn from_value(value: &Value) -> Result<ContextRecord, String> {
        let Value::Object(fields) = &value else {
            return Err("not an object".to_owned());
        };
        let tokens = match fields.get("tokens") {
            Some(Value::Number(n)) => n.as_u64().map(Some).ok_or("tokens not a whole number")?,
            None | Some(Value::Null) => None,
            Some(_) => return Err("tokens not a number".to_owned()),
        };
        let gap = match fields.get("gap") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            None | Some(Value::Null) => None,
            Some(_) => return Err("gap not a word".to_owned()),
        };
        if tokens.is_some() == gap.is_some() {
            return Err("a reading carries tokens or a gap, never both or neither".to_owned());
        }
        let text = |key: &str| fields.get(key).and_then(Value::as_str).map(str::to_owned);
        let count = |key: &str| fields.get(key).and_then(Value::as_u64);
        let harness = text("harness");
        let capacity_source = text("capacity_source");
        let codex = (harness.as_deref() == Some("codex")
            && tokens.is_some()
            && (capacity_source.is_some()
                || [
                    "compaction_limit",
                    "context_mark_tokens",
                    "context_mark_source",
                ]
                .iter()
                .any(|&key| fields.contains_key(key))))
        .then(|| {
            Box::new(CodexContextMark {
                compaction_limit: count("compaction_limit"),
                tokens: count("context_mark_tokens"),
                source: text("context_mark_source"),
            })
        });
        Ok(ContextRecord {
            harness,
            tokens,
            window: count("window"),
            model: text("model"),
            capacity_source,
            codex,
            session_id: text("session_id"),
            pane_key: text(PANE_KEY_FIELD),
            transcript: text("transcript"),
            gap,
            at: text("at"),
        })
    }

    /// A session's record in its mailbox: `context.json` in `mailbox`.
    pub fn write_to(&self, mailbox: &Path) -> Result<(), String> {
        self.write_at(&mailbox.join(CONTEXT_RECORD))
    }

    /// Write a session's record to `path`, a
    /// mailbox's `context.json` or the lead record an unbound Copilot
    /// Jarvis session keeps its reading in, through a file renamed over it
    /// so no reader meets half a record, with the whole percent of the
    /// window used beside the reading.
    pub fn write_at(&self, path: &Path) -> Result<(), String> {
        self.write_record(path, None)
    }

    /// Preserve the precise wall time sampled by the Copilot usage hook
    /// alongside its ISO seconds stamp.
    pub(crate) fn write_to_with_time(
        &self,
        mailbox: &Path,
        at_ms: Option<u64>,
    ) -> Result<(), String> {
        self.write_record(&mailbox.join(CONTEXT_RECORD), at_ms)
    }

    fn write_record(&self, path: &Path, at_ms: Option<u64>) -> Result<(), String> {
        let used_pct = match (self.tokens, self.window) {
            (Some(tokens), Some(window)) if window > 0 => Some(tokens.saturating_mul(100) / window),
            _ => None,
        };
        let mut value = serde_json::json!({
            "harness": self.harness,
            "model": self.model,
            "tokens": self.tokens,
            "window": self.window,
            "used_pct": used_pct,
            "capacity_source": self.capacity_source,
            "session_id": self.session_id,
            (PANE_KEY_FIELD): self.pane_key,
            "transcript": self.transcript,
            "gap": self.gap,
            "at": self.at,
        });
        if let Some(codex) = &self.codex {
            value["compaction_limit"] = codex.compaction_limit.into();
            value["context_mark_tokens"] = codex.tokens.into();
            value["context_mark_source"] = serde_json::json!(codex.source);
        }
        if let Some(at_ms) = at_ms {
            value["at_ms"] = Value::from(at_ms);
        }
        Self::replace(path, &value).map_err(|e| e.to_string())
    }

    /// Rebind the launch's retained record to the new pane without
    /// reserializing it through this version's set of known fields.
    pub(crate) fn rebind_pane(
        path: &Path,
        mut fields: Map<String, Value>,
        pane_key: String,
    ) -> agent_runtime::Result<()> {
        fields.insert(PANE_KEY_FIELD.to_owned(), Value::String(pane_key));
        Self::replace(path, &Value::Object(fields))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the session's context record is a mailbox or lead-record file no state store holds; this is its one writer, through the record module's atomic replace"
    )]
    fn replace(path: &Path, value: &Value) -> agent_runtime::Result<()> {
        agent_runtime::record::replace_atomically(path, value)
    }

    /// The reading the marks judge takes, including any Codex compaction
    /// limit. The judge uses its current mark settings on the stored counts.
    pub fn context_arg(&self) -> Option<String> {
        Some(
            ContextSample {
                tokens: self.tokens?,
                window: self.window,
                rule: if self.harness.as_deref() == Some("codex") {
                    ContextRule::Codex {
                        compaction_limit: self
                            .codex
                            .as_ref()
                            .and_then(|codex| codex.compaction_limit),
                    }
                } else {
                    ContextRule::Standard
                },
            }
            .argument(),
        )
    }

    /// Whether the session has filled a known hard limit. A Claude window
    /// sourced from the session's declaration is its hard limit. An older
    /// or unsourced Claude record can carry the auto-compact point, so use
    /// the model fallback where possible. Copilot can compact at its window.
    /// Codex records without compaction fields predate rollout windows
    /// being recorded independently of verified compaction settings.
    /// `None` if a reading is absent.
    pub fn window_full(&self, harness: Harness) -> Option<bool> {
        let window = self.window.filter(|w| *w > 0);
        let limit = match harness {
            Harness::Copilot => return Some(false),
            Harness::Claude
                if self.capacity_source.as_deref() == Some(CLAUDE_DECLARED_WINDOW_SOURCE) =>
            {
                window
            }
            Harness::Claude => self
                .model
                .as_deref()
                .and_then(|model| harness.context_capacity(model))
                .or(window),
            Harness::Codex => window.filter(|&window| {
                self.codex
                    .as_ref()
                    .is_none_or(|codex| codex.compaction_limit.is_some_and(|limit| limit >= window))
            }),
            Harness::Pi => window,
        };
        let tokens = self.tokens?;
        Some(limit.is_some_and(|limit| tokens >= limit))
    }
}

/// What a read of the overseer's record settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owned {
    /// This session's own record.
    Own(ContextRecord),
    /// A record another session wrote: another pane, harness or session.
    Other,
    /// No record.
    Absent,
    /// The record, or the rows it is judged beside, could not be read.
    Unreadable { path: PathBuf, cause: String },
}

/// The last row of `file` whose `event` is `event`, over the whole file
/// as `session_rows_last FILE EVENT` finds it: `Gone` where the file is
/// absent or holds none, `Unreadable` where it could not be read. A line
/// that is no object is a fragment a killed writer left and is passed
/// over, as the library passes it.
pub fn last_event(file: &Path, event: &str) -> Reading<Value> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Reading::Gone,
        Err(_) => {
            return Reading::Unreadable {
                cause: "rows-file-unreadable",
            };
        }
    };
    last_event_in(&text, event).map_or(Reading::Gone, Reading::Live)
}

fn last_event_in(text: &str, event: &str) -> Option<Value> {
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| row.is_object() && row.get("event").and_then(Value::as_str) == Some(event))
}

/// The record at `record` where it is the session
/// in `pane_key`'s own, judged beside its rows file `rows` (the pane's
/// session rows, where the fleet record names one). `harness` is the
/// fleet record's for the pane, where recorded.
pub fn own(record: &Path, rows: Option<&Path>, pane_key: &str, harness: Option<Harness>) -> Owned {
    own_with_time(record, rows, pane_key, harness).0
}

/// Read the optional precise stamp from the same file snapshot that
/// supplied the owned reading.
pub(super) fn own_with_time(
    record: &Path,
    rows: Option<&Path>,
    pane_key: &str,
    harness: Option<Harness>,
) -> (Owned, Option<u64>) {
    let unread = |path: &Path, cause| {
        (
            Owned::Unreadable {
                path: path.to_path_buf(),
                cause,
            },
            None,
        )
    };
    let text = match std::fs::read_to_string(record) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Owned::Absent, None),
        Err(e) => return unread(record, e.to_string()),
    };
    let (parsed, at_ms) = match serde_json::from_str::<Value>(&text)
        .map_err(|e| e.to_string())
        .and_then(|value| {
            let parsed = ContextRecord::from_value(&value)?;
            Ok((parsed, value.get("at_ms").and_then(Value::as_u64)))
        }) {
        Ok(parsed) => parsed,
        Err(cause) => return unread(record, cause),
    };
    if parsed.pane_key.as_deref() != Some(pane_key) {
        return (Owned::Other, None);
    }
    if let Some(h) = harness
        && parsed.harness.as_deref() != Some(h.name())
    {
        return (Owned::Other, None);
    }
    let started = match rows.map(|r| last_event(r, "SessionStart")) {
        None | Some(Reading::Gone) => String::new(),
        Some(Reading::Live(row)) => row
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        Some(Reading::Unreadable { cause }) => {
            return unread(rows.unwrap_or(record), cause.to_owned());
        }
    };
    match &parsed.session_id {
        Some(session) if !started.is_empty() && !session.is_empty() && *session != started => {
            (Owned::Other, None)
        }
        Some(_) | None => (Owned::Own(parsed), at_ms),
    }
}

/// The two instants the stale and the wedged judgements compare: the
/// record's own `at` and the epoch of the last Stop row, 0 for none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Times {
    Read {
        at: u64,
        stop: u64,
        stop_ms: Option<u64>,
    },
    Unread {
        path: PathBuf,
        cause: String,
    },
}

pub fn times(record: &ContextRecord, record_path: &Path, rows: Option<&Path>) -> Times {
    let Some(at) = record.at.as_deref().and_then(clock::epoch_secs) else {
        return Times::Unread {
            path: record_path.to_path_buf(),
            cause: format!("at={}", record.at.as_deref().unwrap_or("none")),
        };
    };
    let (stop, stop_ms) = match rows.map(|r| last_event(r, "Stop")) {
        None | Some(Reading::Gone) => (0, None),
        Some(Reading::Live(row)) => (stop_epoch(&row), row.get("at_ms").and_then(Value::as_u64)),
        Some(Reading::Unreadable { cause }) => {
            return Times::Unread {
                path: rows.map(Path::to_path_buf).unwrap_or_default(),
                cause: cause.to_owned(),
            };
        }
    };
    Times::Read { at, stop, stop_ms }
}

pub(super) enum Freshness {
    Current { at: u64 },
    Stale { age: u64 },
    Unread { path: PathBuf, cause: String },
}

/// The watch and the reset check use one judgement over an owned reading.
pub(super) fn freshness(
    reading: &ContextRecord,
    path: &Path,
    overseer: &Record,
    now: u64,
    at_ms: Option<u64>,
    readers: &Readers<'_>,
) -> Freshness {
    let (at, stop, stop_ms) = match times(reading, path, overseer.session_rows.as_deref()) {
        Times::Read { at, stop, stop_ms } => (at, stop, stop_ms),
        Times::Unread { path, cause } => return Freshness::Unread { path, cause },
    };
    let age = now.saturating_sub(at);
    if age <= STALE_SECS {
        return Freshness::Current { at };
    }
    if reading.harness.as_deref() != Some(Harness::Copilot.name()) {
        return if stop > at {
            Freshness::Stale { age }
        } else {
            Freshness::Current { at }
        };
    }
    // For legacy stamps use the latest possible reading and earliest
    // possible Stop, so a shared second cannot establish their order.
    let reading_limit = at_ms
        .filter(|ms| ms / 1000 == at)
        .unwrap_or_else(|| at.saturating_mul(1000).saturating_add(999));
    let stop_limit = stop_ms.unwrap_or_else(|| stop.saturating_mul(1000));
    if stop_limit <= reading_limit {
        return Freshness::Current { at };
    }
    let cause = match copilot_turn_start(reading, overseer, stop_limit, readers) {
        Reading::Live(start) if start > reading_limit => return Freshness::Stale { age },
        Reading::Live(_) => return Freshness::Current { at },
        Reading::Gone => "copilot-turn-unrecorded",
        Reading::Unreadable { cause } => cause,
    };
    Freshness::Unread {
        path: path.to_path_buf(),
        cause: cause.to_owned(),
    }
}

fn copilot_turn_start(
    reading: &ContextRecord,
    overseer: &Record,
    stop_ms: u64,
    readers: &Readers<'_>,
) -> Reading<u64> {
    let caller = Caller::of(overseer, Posture::Stored);
    let (Some(home), Some(id)) = (
        session_home(&caller, Harness::Copilot),
        reading.session_id.as_deref(),
    ) else {
        return Reading::Gone;
    };
    (readers.copilot_turn_start)(Path::new(home), id, stop_ms)
}

fn stop_epoch(row: &Value) -> u64 {
    match row.get("at") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s
            .parse()
            .or_else(|_| clock::epoch_secs(s).ok_or(()))
            .unwrap_or(0),
        None | Some(_) => 0,
    }
}

/// A reading the judge cannot take, noted on stderr for the launcher's
/// record of this run; it settles nothing.
pub fn note(key: &str, fields: &str) {
    let _ = writeln!(std::io::stderr(), "{key} {fields}");
}

/// The owner's alert for a gap that stood two long passes.
pub fn alert_text(pane: &str, gap: &str) -> String {
    format!(
        "overseer-context-unmeasured: the overseer in pane {pane} has recorded no context reading on two consecutive watch passes, gap={gap}, so nothing judges its context mark and it can run into its context window with no handoff. The remedy for this gap is under overseer-context-unmeasured in the orch skill's references/overseer-session-events.md.\n"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Current,
    /// The record is more than [`STALE_SECS`] old and the lane's rows hold
    /// a Stop row after it: the hook ran and the record did not follow.
    Stale,
}

/// What a read of a lane's context record settled, for the report duty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneContext {
    /// No record, or an empty one: no turn end of this lane has recorded
    /// a reading since its launch.
    Unrecorded,
    /// A record another session wrote: another harness, or another session
    /// than the lane record binds.
    Other,
    /// The record, or the rows it is judged beside, could not be read.
    Unreadable { cause: String },
    Own {
        record: Box<ContextRecord>,
        standing: Standing,
    },
}

/// A lane's record, read as the overseer's is (`own`): from the mailbox
/// its fleet record places, `tmp/lane-mail/<item>` under its mail root,
/// by the host's `files` capability (locally, through the provider's
/// `cat`, or not at all), and judged beside its rows file for the Stop
/// row the stale rule compares against.
pub fn lane(lane: &Lane, files: Files, scripts: &Path, now: u64) -> LaneContext {
    let root = match hosted::mail_root(lane) {
        Ok(root) => root,
        Err(cause) => {
            return LaneContext::Unreadable {
                cause: cause.into(),
            };
        }
    };
    let mailbox = Path::new(root)
        .join("tmp")
        .join("lane-mail")
        .join(&lane.item);
    let read = |name: &str| -> Result<Option<String>, String> {
        let path = mailbox.join(name);
        match files {
            Files::Local => match std::fs::read_to_string(&path) {
                Ok(text) => Ok(Some(text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("{}: {e}", path.display())),
            },
            Files::Verb => match hosted::fetch(
                scripts,
                hosted::host_of(lane),
                &lane.item,
                &path.display().to_string(),
            ) {
                Answer::Live(text) => Ok(Some(text)),
                Answer::Gone => Ok(None),
                Answer::Unreadable { cause } => Err(cause),
            },
            Files::None => Err("files-none".to_owned()),
        }
    };
    let text = match read("context.json") {
        Ok(Some(text)) if !text.trim().is_empty() => text,
        Ok(_) => return LaneContext::Unrecorded,
        Err(cause) => return LaneContext::Unreadable { cause },
    };
    let record = match ContextRecord::parse(&text) {
        Ok(record) => record,
        Err(cause) => return LaneContext::Unreadable { cause },
    };
    if let Some(h) = lane.harness.as_deref().and_then(Harness::parse)
        && record.harness.as_deref() != Some(h.name())
    {
        return LaneContext::Other;
    }
    if let (Some(bound), Some(session)) = (lane.session_id.as_deref(), record.session_id.as_deref())
        && !bound.is_empty()
        && !session.is_empty()
        && bound != session
    {
        return LaneContext::Other;
    }
    let Some(at) = record.at.as_deref().and_then(clock::epoch_secs) else {
        return LaneContext::Unreadable {
            cause: format!("at={}", record.at.as_deref().unwrap_or("none")),
        };
    };
    let stop = match read("session-rows.jsonl") {
        Ok(Some(rows)) => last_event_in(&rows, "Stop").map_or(0, |row| stop_epoch(&row)),
        Ok(None) => 0,
        Err(cause) => return LaneContext::Unreadable { cause },
    };
    let standing = if now.saturating_sub(at) > STALE_SECS && stop > at {
        Standing::Stale
    } else {
        Standing::Current
    };
    LaneContext::Own {
        record: Box::new(record),
        standing,
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows plant the record and the rows file they read"
)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_full_at_its_own_figure_or_the_declared_capacity() {
        let record = |tokens: u64, window: Option<u64>, model: Option<&str>| ContextRecord {
            harness: None,
            tokens: Some(tokens),
            window,
            model: model.map(str::to_owned),
            capacity_source: None,
            codex: None,
            session_id: None,
            pane_key: None,
            transcript: None,
            gap: None,
            at: None,
        };
        assert_eq!(
            record(1_000_000, Some(1_000_000), None).window_full(Harness::Claude),
            Some(true)
        );
        for (tokens, full) in [(970_000, false), (1_000_000, true)] {
            let reading = record(tokens, Some(967_000), Some("claude-fable-5-2"));
            assert_eq!(reading.window_full(Harness::Claude), Some(full), "{tokens}");
        }
        for (tokens, full) in [(399_999, false), (400_000, true)] {
            let reading = ContextRecord {
                capacity_source: Some(CLAUDE_DECLARED_WINDOW_SOURCE.to_owned()),
                ..record(tokens, Some(400_000), Some("claude-haiku-4-5"))
            };
            assert_eq!(reading.window_full(Harness::Claude), Some(full), "{tokens}");
        }
        assert_eq!(
            record(999_999, Some(1_000_000), None).window_full(Harness::Codex),
            Some(false)
        );
        assert_eq!(
            record(1_000_000, Some(1_000_000), None).window_full(Harness::Copilot),
            Some(false)
        );
        assert_eq!(
            record(200_000, None, Some("claude-haiku-4-5")).window_full(Harness::Claude),
            Some(true)
        );
        assert_eq!(
            record(200_000, None, Some("claude-fable-5-1")).window_full(Harness::Claude),
            Some(false)
        );
        assert_eq!(
            record(200_000, None, None).window_full(Harness::Pi),
            Some(false)
        );
        assert_eq!(
            record(5, Some(0), None).window_full(Harness::Pi),
            Some(false)
        );
    }

    #[test]
    fn a_lanes_record_with_a_stale_turn_end_reads_stale_not_current() {
        let dir = tempfile::tempdir().unwrap();
        let mailbox = dir.path().join("tmp").join("lane-mail").join("KEN-1");
        std::fs::create_dir_all(&mailbox).unwrap();
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-1", "status": "running", "harness": "pi", "session_id": "s1",
            "mail_root": dir.path().display().to_string(),
            "launch": {"server": 4242, "pane": "%7"}
        }))
        .unwrap();
        let at = 1_799_971_200;
        // The record as the lane's own turn end writes it: no pane key, the
        // session the hook ran in.
        let record = |session: &str| {
            std::fs::write(
                mailbox.join("context.json"),
                format!(
                    r#"{{"harness":"pi","model":"m","tokens":1000,"window":200000,"session_id":"{session}","pane_key":null,"gap":null,"at":"{}"}}"#,
                    clock::iso_utc(at)
                ),
            )
            .unwrap();
        };
        let stop_row = |stop: u64| {
            std::fs::write(
                mailbox.join("session-rows.jsonl"),
                format!("{{\"at\":{stop},\"event\":\"Stop\",\"harness\":\"pi\"}}\n"),
            )
            .unwrap();
        };
        let read = |now: u64| super::lane(&lane, Files::Local, dir.path(), now);
        assert_eq!(read(at + 2 * STALE_SECS), LaneContext::Unrecorded);
        record("s1");
        let own = |standing: Standing| match read(at + 2 * STALE_SECS) {
            LaneContext::Own {
                record,
                standing: read,
            } => {
                assert_eq!(record.tokens, Some(1000));
                assert_eq!(read, standing);
            }
            other => panic!("{other:?}"),
        };
        own(Standing::Current);
        stop_row(at + STALE_SECS);
        own(Standing::Stale);
        stop_row(at - 100);
        own(Standing::Current);
        stop_row(at + STALE_SECS);
        assert!(matches!(
            read(at + STALE_SECS),
            LaneContext::Own {
                standing: Standing::Current,
                ..
            }
        ));
        record("s2");
        assert_eq!(read(at + 2 * STALE_SECS), LaneContext::Other);
        std::fs::write(mailbox.join("context.json"), "not json").unwrap();
        assert!(matches!(
            read(at + 2 * STALE_SECS),
            LaneContext::Unreadable { .. }
        ));
    }
}
