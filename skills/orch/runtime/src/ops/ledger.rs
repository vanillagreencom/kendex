//! The overseer's ledger on the fleet record: the last backlog audit, the
//! launch queue, the triage holds, the security alerts' verdicts and the
//! overseer's own handoff. `record-overseer-ledger` is the one writer of
//! each; the pointer verbs reach them only through the checks below.

use agent_runtime::record::{self, Document};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use agent_runtime::clock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::findings::added_entries;
use super::store::{array_at, one_value, stamp};
use crate::error::{Error, Result};
use crate::state::HELD_TRIAGE_VERDICT;
use crate::watch::security::validate_verdict;
use agent_runtime::journal::Env;

pub(super) const QUEUE_AGE: &str = "launch_queue_age";

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// One ledger entry, tagged by `entry`. A triage hold or an alert verdict carries
/// the overseer's own reason, so its entry is the one value `file` holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "entry", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecordOverseerLedger {
    /// The team backlog's count at a full audit, stamped with the runtime's
    /// clock: the next heartbeat compares its count and age.
    BacklogAudit {
        backlog: u64,
    },
    /// The items not yet launched, in launch order, replacing the queue.
    LaunchQueue {
        items: Vec<String>,
    },
    Triage {
        file: PathBuf,
    },
    AlertVerdict {
        file: PathBuf,
    },
    /// The record a fresh overseer resumes from, `written_at` stamped under
    /// the store's time rule.
    Handoff {
        handoff_file: String,
        pane_key: String,
        session_id: String,
        #[serde(default)]
        context: Value,
        #[serde(default)]
        written_at: Option<Value>,
    },
}

impl RecordOverseerLedger {
    fn word(&self) -> &'static str {
        match self {
            RecordOverseerLedger::BacklogAudit { .. } => "backlog-audit",
            RecordOverseerLedger::LaunchQueue { .. } => "launch-queue",
            RecordOverseerLedger::Triage { .. } => "triage",
            RecordOverseerLedger::AlertVerdict { .. } => "alert-verdict",
            RecordOverseerLedger::Handoff { .. } => "handoff",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacklogAudit {
    at: String,
    #[serde(rename = "backlog")]
    _backlog: u64,
}

fn backlog_audit(value: &Value) -> std::result::Result<(), String> {
    let audit: BacklogAudit = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    clock::epoch_secs(&audit.at)
        .filter(|epoch| clock::iso_utc(*epoch) == audit.at)
        .map(drop)
        .ok_or_else(|| format!("at not an ISO 8601 UTC time: {}", audit.at))
}

/// The queue's first entry that is empty or repeats an earlier one.
fn queue_fault(items: &[String]) -> Option<&str> {
    items
        .iter()
        .enumerate()
        .find(|(index, item)| item.is_empty() || items[..*index].contains(item))
        .map(|(_, item)| item.as_str())
}

/// A hold names the issue, the owner's pending ask and its reason.
pub(crate) fn triage_row(row: &Value) -> Result<()> {
    let valid = row.as_object().is_some_and(|fields| {
        fields.len() == 4
            && row["verdict"] == HELD_TRIAGE_VERDICT
            && ["issue", "reason", "ask"]
                .iter()
                .all(|key| row[key].as_str().is_some_and(|s| !s.trim().is_empty()))
    });
    if valid {
        Ok(())
    } else {
        Err(refused("triaged-record-invalid", &[("field", "triaged")]))
    }
}

/// The overseer's handoff record: an object, its `written_at` stamped.
pub(crate) fn handoff(doc: &mut Document, env: &Env, mut value: Value) -> Result<Value> {
    let Value::Object(record) = &mut value else {
        return Err(refused("handoff-record", &[("pointer", "/handoff")]));
    };
    stamp(
        record,
        env,
        "written_at",
        "handoff-written-at-invalid",
        "handoff-written-at-future",
    )?;
    record::set(doc, "handoff", value.clone());
    Ok(json!({"entry": "handoff", "pointer": "/handoff", "value": value}))
}

pub(super) fn record_queue_age(
    path: &Path,
    doc: &mut Document,
    previous: &[String],
    items: &[String],
) -> Result<()> {
    let age: Vec<String> = record::field(path, doc, QUEUE_AGE)?.unwrap_or_default();
    // Keep surviving enqueue positions. A legacy queue supplies its
    // dispatch order for entries that have no recorded position yet.
    let mut pending: BTreeSet<_> = items.iter().collect();
    let age: Vec<_> = age
        .iter()
        .filter(|item| previous.contains(item))
        .chain(previous)
        .chain(items)
        .filter(|item| pending.remove(item))
        .collect();
    record::set(doc, QUEUE_AGE, json!(age));
    Ok(())
}

pub(crate) fn record_overseer_ledger(
    path: &Path,
    doc: &mut Document,
    env: &Env,
    r: &RecordOverseerLedger,
) -> Result<Value> {
    let entry = r.word();
    let (pointer, value) = match r {
        RecordOverseerLedger::BacklogAudit { backlog } => {
            let audit = json!({"at": env.iso(), "backlog": backlog});
            record::set(doc, "last_backlog_audit", audit.clone());
            ("/last_backlog_audit", audit)
        }
        RecordOverseerLedger::LaunchQueue { items } => {
            if let Some(item) = queue_fault(items) {
                return Err(refused("launch-queue-entry", &[("item", item)]));
            }
            let previous: Vec<String> =
                record::field(path, doc, "launch_queue")?.unwrap_or_default();
            record_queue_age(path, doc, &previous, items)?;
            let queue = json!(items);
            record::set(doc, "launch_queue", queue.clone());
            ("/launch_queue", queue)
        }
        RecordOverseerLedger::Triage { file } => {
            let row = one_value(file)?;
            triage_row(&row)?;
            array_at(path, doc, "/triaged")?.push(row.clone());
            ("/triaged", row)
        }
        RecordOverseerLedger::AlertVerdict { file } => {
            let row = one_value(file)?;
            validate_verdict(&row).map_err(|cause| {
                refused(
                    "alert-verdict",
                    &[("file", &file.display().to_string()), ("cause", &cause)],
                )
            })?;
            array_at(path, doc, "/alerts_triaged")?.push(row.clone());
            ("/alerts_triaged", row)
        }
        RecordOverseerLedger::Handoff {
            handoff_file,
            pane_key,
            session_id,
            context,
            written_at,
        } => {
            let mut record = json!({"handoff_file": handoff_file, "pane_key": pane_key,
                                    "session_id": session_id, "context": context});
            if let Some(at) = written_at {
                record["written_at"] = at.clone();
            }
            return handoff(doc, env, record);
        }
    };
    Ok(json!({"entry": entry, "pointer": pointer, "value": value}))
}

// ---------------------------------------------------------------------------
// The checks a pointer write into these fields is held to
// ---------------------------------------------------------------------------

pub(crate) fn check_backlog_audit(now: &Value) -> std::result::Result<(), String> {
    if now.is_null() {
        return Ok(());
    }
    backlog_audit(now)
}

pub(crate) fn check_queue(now: &Value) -> std::result::Result<(), String> {
    let items: Option<Vec<String>> =
        serde_json::from_value(now.clone()).map_err(|e| e.to_string())?;
    match items.as_deref().and_then(queue_fault) {
        Some(item) => Err(format!("an empty or repeated item: {item:?}")),
        None => Ok(()),
    }
}

pub(crate) fn check_triaged(was: Option<&Value>, now: &Value) -> std::result::Result<(), String> {
    added_entries(was, now)?
        .into_iter()
        .try_for_each(|row| triage_row(row).map_err(|e| e.to_string()))
}

pub(crate) fn check_alerts(was: Option<&Value>, now: &Value) -> std::result::Result<(), String> {
    added_entries(was, now)?
        .into_iter()
        .try_for_each(validate_verdict)
}
