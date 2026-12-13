//! The retention duty's fleet transition drops expired lanes and log rows
//! and closed intents without readers. The duty (`watch::retention`) plans
//! against the disk it reads. The transition is a pure function of the record and the
//! request. The transition is the judgement's commit: an item's rows leave,
//! and the item is confirmed for the removal of its record, only while every
//! row of the item still equals the row the judgement read; a row a writer
//! moved since leaves the item whole for the next pass. The selection is
//! one function, which the duty also reads before the transition to archive
//! what it will drop.

use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::record::{self, Document, Locking};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use agent_runtime::clock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use agent_runtime::journal::{self, Env};

fn field<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// One item the pass removes anything of: every lane row of the item as the
/// judgement read it, in record order, and whether its rows past the first
/// leave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRows {
    pub item: String,
    pub rows: Vec<Value>,
    pub drop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneRecords {
    pub lanes: Vec<PlannedRows>,
    /// The epoch second before which a fleet log row's `at` is past the
    /// retention.
    pub cutoff: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordsPruned {
    /// The items whose rows left, in record order.
    pub lanes: Vec<String>,
    /// The items whose rows all still equal the judgement's, in request
    /// order: those whose record the removal may take.
    pub confirmed: Vec<String>,
    pub fleet_log: usize,
}

pub(crate) struct RetentionRequest {
    pub records: PruneRecords,
    pub now: u64,
    /// Closed intent rows exactly as the duty archived them.
    pub intents: Vec<Value>,
}

type ExpectedIntents = BTreeMap<String, Box<[u8]>>;

pub(crate) struct RetentionPruned {
    pub records: RecordsPruned,
    pub intents: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dropped {
    pub lanes: Vec<Value>,
    pub fleet_log: Vec<Value>,
    pub intents: Vec<Value>,
}

impl Dropped {
    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty() && self.fleet_log.is_empty() && self.intents.is_empty()
    }

    /// The archive's `records.json`.
    pub fn records(self) -> Value {
        let mut records = Document::from_iter([
            ("fleet_log".to_owned(), Value::Array(self.fleet_log)),
            ("lanes".to_owned(), Value::Array(self.lanes)),
        ]);
        if !self.intents.is_empty() {
            records.insert("intents".to_owned(), Value::Array(self.intents));
        }
        Value::Object(records)
    }
}

pub fn lane_intent(row: &Value) -> bool {
    field(row, "op").is_some_and(|op| {
        op == EffectOp::LaunchSession.word() || op == EffectOp::CloseResources.word()
    })
}

pub fn open_intent(row: &Value) -> bool {
    match row.get("reconciled") {
        Some(Value::String(word)) if word == "intent-stale" => false,
        None | Some(Value::Null) => !matches!(field(row, "outcome"), Some("confirmed" | "failed")),
        Some(_) => true,
    }
}

pub fn expired(path: &Path, row: &Value, cutoff: u64) -> Option<Intent> {
    let end = field(row, "completed_at").and_then(clock::epoch_secs)?;
    if end >= cutoff || open_intent(row) {
        return None;
    }
    let intent = Intent::deserialize(row).ok()?;
    let lane_set = super::LaneObligationRecord::of(path, &intent).ok()?;
    (!intent.open()
        && !intent
            .notice
            .as_ref()
            .is_some_and(|notice| notice.owner != "sent" && !notice.owner.starts_with("unsent:"))
        && intent
            .obligations
            .as_ref()
            .is_none_or(|set| set.standing.is_empty())
        && lane_set.is_none_or(|set| set.standing.is_empty()))
    .then_some(intent)
}

pub fn controller_pending(doc: &Document) -> bool {
    doc.get("controller")
        .and_then(|row| row.get("pending"))
        .is_some_and(|pending| !pending.is_null())
        || doc.get("pending").is_some_and(|pending| !pending.is_null())
}

pub(crate) fn takeover_read_proof(doc: &Document, intent: &Intent) -> bool {
    let generation = doc
        .get("controller")
        .and_then(|row| row.get("generation"))
        .and_then(Value::as_u64);
    crate::state::published_start(intent, generation)
}

pub fn queue(doc: &Document) -> impl Iterator<Item = &str> {
    doc.get("launch_queue")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn array<'a>(path: &Path, doc: &'a Document, key: &str) -> Result<&'a [Value]> {
    match doc.get(key) {
        Some(Value::Array(rows)) => Ok(rows),
        Some(Value::Null) | None => Ok(&[]),
        Some(_) => Err(agent_runtime::Error::RecordShape {
            path: path.to_path_buf(),
            field: key.to_owned(),
            reason: agent_runtime::error::ShapeReason::TypeMismatch,
            cause: "expected an array".to_owned(),
        }
        .into()),
    }
}

#[derive(Default)]
struct Selection {
    confirmed: Vec<String>,
    lanes: Vec<usize>,
    log: Vec<usize>,
    intents: Vec<usize>,
}

struct PhaseHistory {
    deliveries: BTreeSet<usize>,
    boundaries: BTreeMap<String, BTreeSet<u64>>,
}

fn phase_history(
    log: &[Value],
    lanes: &[Value],
    intents: &[Value],
    now: u64,
) -> Result<PhaseHistory> {
    use super::cycle::{PhaseWindow, close_boundary};

    let mut boundaries = BTreeMap::<String, BTreeSet<u64>>::new();
    let mut deliveries = BTreeSet::new();
    let report_floor = now.saturating_sub(crate::watch::report::LOOKBACK);
    for (index, row) in log.iter().enumerate() {
        let Some(saved) = row.get("delivery").filter(|_| row["kind"] == "cycle") else {
            continue;
        };
        let saved: crate::state::LoggedDelivery = serde_json::from_value(saved.clone())?;
        if saved.merged_at >= report_floor {
            deliveries.insert(index);
            if let Some(item) = field(row, "item")
                && let PhaseWindow::AfterClose(at) = saved.phase
            {
                boundaries.entry(item.to_owned()).or_default().insert(at);
            }
        }
    }
    let legacy = lanes
        .iter()
        .filter(|row| {
            matches!(
                row["status"].as_str(),
                Some("preparing" | "running" | "stopped" | "parked")
            ) && !row
                .as_object()
                .is_some_and(|row| row.contains_key(crate::state::PHASE_SINCE))
        })
        .filter_map(|row| field(row, "item"))
        .chain(
            intents
                .iter()
                .filter(|intent| {
                    open_intent(intent)
                        && field(intent, "op") == Some(EffectOp::CloseResources.word())
                })
                .filter(|intent| intent.get("held_delivery").is_none())
                .filter_map(|intent| field(intent, "target")),
        )
        .collect::<BTreeSet<_>>();
    let mut latest = BTreeMap::<&str, u64>::new();
    for (item, at) in log.iter().filter_map(close_boundary) {
        if legacy.contains(item) {
            latest
                .entry(item)
                .and_modify(|last| *last = (*last).max(at))
                .or_insert(at);
        }
    }
    for (item, at) in latest {
        boundaries.entry(item.to_owned()).or_default().insert(at);
    }
    for intent in intents.iter().filter(|row| open_intent(row)) {
        let Some(held) = intent.get("held_delivery") else {
            continue;
        };
        let held: crate::state::HeldDelivery = serde_json::from_value(held.clone())?;
        if let Some(item) = field(intent, "target")
            && let PhaseWindow::AfterClose(at) = held.proof.phase
        {
            boundaries.entry(item.to_owned()).or_default().insert(at);
        }
    }
    Ok(PhaseHistory {
        deliveries,
        boundaries,
    })
}

fn selection(
    path: &Path,
    doc: &Document,
    r: &PruneRecords,
    now: u64,
    expected_intents: &ExpectedIntents,
) -> Result<Selection> {
    let lanes = array(path, doc, "lanes")?;
    let intents = array(path, doc, "intents")?;
    let mut held: BTreeSet<&str> = queue(doc).collect();
    let mut open_controller = false;
    for intent in intents {
        if !open_intent(intent) {
            continue;
        }
        if lane_intent(intent) {
            held.extend(field(intent, "target"));
        } else {
            open_controller = true;
        }
    }
    let mut lane_actions = BTreeMap::new();
    let mut out = Selection::default();
    for planned in &r.lanes {
        let current = lanes
            .iter()
            .filter(|lane| field(lane, "item") == Some(planned.item.as_str()));
        if !held.contains(planned.item.as_str()) && current.eq(&planned.rows) {
            lane_actions.insert(planned.item.as_str(), planned.drop);
            out.confirmed.push(planned.item.clone());
        }
    }
    out.lanes = lanes
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, lane)| {
            field(lane, "item").and_then(|item| lane_actions.get(item)) == Some(&true)
        })
        .map(|(index, _)| index)
        .collect();
    let log = array(path, doc, "fleet_log")?;
    let history = phase_history(log, lanes, intents, now)?;
    out.log = log
        .iter()
        .enumerate()
        .filter(|(index, row)| {
            !history.deliveries.contains(index)
                && !super::cycle::close_boundary(row).is_some_and(|(item, at)| {
                    history
                        .boundaries
                        .get(item)
                        .is_some_and(|stamps| stamps.contains(&at))
                })
                && field(row, "at")
                    .and_then(clock::epoch_secs)
                    .is_some_and(|at| at < r.cutoff)
        })
        .map(|(index, _)| index)
        .collect();
    let mut current_row = Vec::new();
    for (index, row) in intents.iter().enumerate() {
        let Some(expected) = field(row, "id").and_then(|id| expected_intents.get(id)) else {
            continue;
        };
        current_row.clear();
        serde_json::to_writer(&mut current_row, row)?;
        if current_row.as_slice() != expected.as_ref() {
            continue;
        }
        let Some(intent) = expired(path, row, r.cutoff) else {
            continue;
        };
        if takeover_read_proof(doc, &intent) {
            continue;
        }
        let eligible = if lane_intent(row) {
            field(row, "target").is_some_and(|item| lane_actions.contains_key(item))
        } else {
            !open_controller && !controller_pending(doc)
        };
        if eligible {
            out.intents.push(index);
        }
    }
    Ok(out)
}

/// The selection, each array read as the record holds it.
pub fn dropped(path: &Path, doc: &Document, r: &PruneRecords, now: u64) -> Result<Dropped> {
    let selected = selection(path, doc, r, now, &ExpectedIntents::new())?;
    let rows = |key, indices: Vec<usize>| -> Result<Vec<Value>> {
        let source = array(path, doc, key)?;
        Ok(indices
            .into_iter()
            .map(|index| source[index].clone())
            .collect())
    };
    Ok(Dropped {
        lanes: rows("lanes", selected.lanes)?,
        fleet_log: rows("fleet_log", selected.log)?,
        intents: Vec::new(),
    })
}

fn retain(doc: &mut Document, key: &str, indices: &[usize]) {
    if let Some(Value::Array(rows)) = doc.get_mut(key) {
        let mut removed = indices.iter().peekable();
        let mut index = 0;
        rows.retain(|_| {
            let keep = removed.next_if_eq(&&index).is_none();
            index += 1;
            keep
        });
    }
}

/// The transition: what [`dropped`] selects leaves the corresponding array, so a
/// fresh fleet record with no arrays and a
/// pass that drops nothing leave the document as found and the store
/// writes nothing. The request's epoch second is the clock.
pub fn prune_records(
    path: &Path,
    doc: &mut Document,
    r: &PruneRecords,
    env: &Env,
) -> Result<RecordsPruned> {
    prune(path, doc, r, env.now_secs, &ExpectedIntents::new()).map(|pruned| pruned.records)
}

#[allow(
    clippy::disallowed_methods,
    reason = "retention records proved launch cleanup through the fleet journal before archiving its evidence"
)]
pub(crate) fn record_cleaned_seat_views(
    path: &Path,
    locking: Locking,
    read: &mut Document,
    cleaned: &[usize],
) -> Result<()> {
    journal::commit(path, locking, &|| {}, |doc| {
        // Row indices only identify the launches in the proved snapshot.
        if !record::same_document(path, read, doc)? {
            return Err(agent_runtime::Error::refused(
                "record-changed",
                &[("path", &path.display().to_string())],
            )
            .into());
        }
        let intents = record::array_mut(path, doc, "intents")?;
        for &index in cleaned {
            let row = record::element_mut(path, intents, index, "intents")?;
            record::set(row, crate::state::SEAT_VIEW_CLEANED, true);
        }
        Ok::<_, crate::error::Error>(doc.clone())
    })
    .map(|written| *read = written)
}

/// Retention's archive is tied to one plan. A stale journal commit leaves
/// it for the next pass to read and archive again.
#[allow(
    clippy::disallowed_methods,
    reason = "the retention-only archive plan commits once through the journal"
)]
pub(crate) fn apply_retention(
    path: &Path,
    request: RetentionRequest,
    locking: Locking,
) -> Result<RetentionPruned> {
    let checked = super::Request::PruneRecords(request.records);
    super::target_kind(path, &checked)?;
    let super::Request::PruneRecords(records) = checked else {
        unreachable!("the retention request checks the prune-records target");
    };
    // Keep the archived values as compact JSON while the journal reads
    // the current fleet. Compare every field without relying on a hash.
    let expected_intents: ExpectedIntents = request
        .intents
        .into_iter()
        .filter_map(|row| {
            let id = field(&row, "id")?.to_owned();
            Some(serde_json::to_vec(&row).map(|bytes| (id, bytes.into_boxed_slice())))
        })
        .collect::<serde_json::Result<_>>()?;
    journal::commit(path, locking, &|| {}, |doc| {
        crate::state::queue_read(path, doc)?;
        prune(path, doc, &records, request.now, &expected_intents)
    })
}

fn prune(
    path: &Path,
    doc: &mut Document,
    r: &PruneRecords,
    now: u64,
    expected_intents: &ExpectedIntents,
) -> Result<RetentionPruned> {
    let selected = selection(path, doc, r, now, expected_intents)?;
    let labels = |key, member, indices: &[usize]| -> Result<Vec<String>> {
        let source = array(path, doc, key)?;
        Ok(indices
            .iter()
            .filter_map(|&index| field(&source[index], member).map(str::to_owned))
            .collect())
    };
    let pruned = RetentionPruned {
        records: RecordsPruned {
            lanes: labels("lanes", "item", &selected.lanes)?,
            confirmed: selected.confirmed,
            fleet_log: selected.log.len(),
        },
        intents: labels("intents", "id", &selected.intents)?,
    };
    retain(doc, "lanes", &selected.lanes);
    retain(doc, "fleet_log", &selected.log);
    retain(doc, "intents", &selected.intents);
    Ok(pruned)
}
