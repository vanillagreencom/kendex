//! The per-item planning pass, the refusal pass and the withheld pass —
//! the walks over the desired state that turn it into drift rows and ops.

use std::collections::{BTreeMap, BTreeSet};

use crate::apply::PlannedOp;
use crate::env::Env;
use crate::error::Result;
use crate::lock::{Lock, Reason, entry_key};
use crate::manifest::Manifest;
use crate::model::Scope;

use super::item_plan::{KeptAsIs, plan_item};
use super::{
    DriftCause, DriftRow, DriftState, PlanOptions, config_edits, desired, holds, item_plan,
    removal, written,
};

/// What the item pass found beside its drift rows, this pass's alone.
pub(super) struct ItemPass {
    /// The logical installations this pass considered. Inventory reads
    /// desired positions only for these; every other surviving record
    /// retains its installed positions, even if its declaration changed.
    pub(super) planned: BTreeSet<(crate::model::ItemKind, String, crate::model::HarnessId)>,
    /// The fork edits this pass took into their own local sources.
    pub(super) fork_edits: Vec<super::ForkEdit>,
    /// The installations whose Missing row is a deletion of what the
    /// record says stood there.
    pub(super) recorded_gone: Vec<super::report_types::RecordedGone>,
    /// The conflict rows the person's own edit to a shared file accounts
    /// for (`EngineReport::own_edit_rows`).
    pub(super) own_edit_rows: BTreeSet<(crate::model::ItemKind, String, crate::model::HarnessId)>,
    /// The entries whose record alone trails the render
    /// (`EngineReport::record_trails`).
    pub(super) record_trails: BTreeSet<String>,
}

impl ItemPass {
    pub(super) fn rendered(
        &self,
        key: &str,
        entry: &crate::lock::LockEntry,
        kept: &KeptAsIs,
    ) -> bool {
        self.planned
            .contains(&(entry.kind, entry.name.clone(), entry.harness))
            && !kept.contains(key)
    }
}

/// One pass over the desired items, with the two holds that outrank
/// planning: a revision conflict writes nothing, and an edited install
/// writes nothing unless the caller asked for edits to be discarded.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_items(
    env: &Env,
    state: &desired::DesiredState,
    scope: &Scope,
    lock: &Lock,
    manifest: &crate::manifest::Manifest,
    options: &PlanOptions,
    unsettled_pi_callers: &BTreeSet<String>,
    drift: &mut Vec<DriftRow>,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
    new_lock: &mut Lock,
    kept: &mut KeptAsIs,
    written: &mut written::Written,
) -> Result<ItemPass> {
    let ownership = super::ownership_for_plan(env, scope, lock, &state.items)?;
    let mut absorbed = std::collections::BTreeMap::new();
    let mut fork_edits = Vec::new();
    let mut recorded_gone = Vec::new();
    let mut own_edit_rows = BTreeSet::new();
    let mut record_trails = BTreeSet::new();
    let mut planned = BTreeSet::new();
    for item in &state.items {
        if state.addition_kept.contains(&item.key) {
            if let Some(entry) = new_lock.entries.get_mut(&item.key) {
                let added = item
                    .reasons
                    .iter()
                    .filter(|reason| match reason {
                        Reason::RequiredBy { by } => state
                            .additions
                            .as_ref()
                            .is_some_and(|reached| reached.contains(&(by.kind, by.name.clone()))),
                        Reason::Requested | Reason::MemberOf { .. } => false,
                    })
                    .cloned()
                    .collect::<BTreeSet<_>>();
                if !added.is_empty() {
                    // The snapshot of every edge the entry now records, as a
                    // full pass would write it.
                    let edges = entry.reasons.union(&added).cloned().collect();
                    entry.assign_requirer_rows(state.ancestry(&edges, Some(entry)));
                }
                entry.reasons.extend(added);
            }
            continue;
        }
        planned.insert((item.kind, item.name.clone(), item.harness));
        let before = drift.len();
        let mut sink = item_plan::PlanSink {
            drift,
            fork_edits: &mut fork_edits,
            absorbed: &mut absorbed,
            ops,
            config_edits,
            new_lock,
            kept,
            written,
            own_edit_rows: &mut own_edit_rows,
            record_trails: &mut record_trails,
        };
        if holds::hold_rev_conflict(item, scope, lock, &state.rev_conflicts, &mut sink) {
            continue;
        }
        let discard = named(
            item,
            options.overwrite_edited,
            &options.overwrite_edited_names,
        );
        if !discard
            && holds::hold_local_edit(
                env,
                item,
                scope,
                lock,
                manifest,
                unsettled_pi_callers.contains(&item.key),
                &mut sink,
            )
        {
            continue;
        }
        let replace = named(
            item,
            options.replace_unmanaged,
            &options.replace_unmanaged_names,
        );
        plan_item(
            env, item, scope, lock, &ownership, replace, discard, &mut sink,
        )?;
        let missing = drift[before..]
            .iter()
            .any(|row| row.state == DriftState::Missing);
        if missing && gone_from_record(lock.entries.get(&item.key), item) {
            recorded_gone.push((item.kind, item.name.clone()));
        }
    }
    Ok(ItemPass {
        planned,
        fork_edits,
        recorded_gone,
        own_edit_rows,
        record_trails,
    })
}

/// Whether a Missing row of this item is a file kendex wrote that is gone:
/// the record says a rendering stood here (`rendered_hash` is set exactly
/// when kendex wrote one) and this pass wants no position the record does
/// not carry — a new one is a layout move between kendex versions, whose
/// recorded file may still be on disk for `stale` to sweep. A record with
/// no positions from an older apply reads on `rendered_hash` alone.
fn gone_from_record(existing: Option<&crate::lock::LockEntry>, item: &desired::Desired) -> bool {
    existing.is_some_and(|entry| {
        entry.rendered_hash.is_some()
            && match (&entry.emitted, &item.emitted) {
                (Some(recorded), Some(wanted)) => wanted
                    .paths
                    .iter()
                    .all(|path| recorded.paths.contains(path)),
                _ => true,
            }
    })
}

/// Whether an override reaches this item: the scope-wide form, or the
/// per-item list naming exactly it. Kind and name both, so a same-named
/// item of another kind is never taken along.
fn named(
    item: &desired::Desired,
    scope_wide: bool,
    names: &Option<Vec<(crate::model::ItemKind, String)>>,
) -> bool {
    scope_wide
        || names.as_ref().is_some_and(|names| {
            names
                .iter()
                .any(|(kind, name)| *kind == item.kind && name == &item.name)
        })
}

/// What a refused rendering leaves behind when the person's own edits are
/// in the installation it would have replaced.
const EDITS_KEPT: &str =
    "its files were edited on disk and were kept; keep them as a fork or remove the item by name";

/// A refusal is a conflict the user must resolve, and any previous, wider
/// rendering comes off disk on the default path — leaving it live would
/// keep exactly the access the refusal exists to prevent. Only what this
/// installation alone holds comes off: the tree a refused tool shares with
/// a tool that still installs stays exactly where it is.
#[allow(clippy::too_many_arguments)]
fn plan_refusals(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
    state: &desired::DesiredState,
    rebound: &BTreeSet<String>,
    guard: &mut removal::TrashGuard,
    drift: &mut Vec<DriftRow>,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
    new_lock: &mut Lock,
    kept: &mut KeptAsIs,
) -> Result<BTreeSet<String>> {
    let refused_keys: BTreeSet<String> = state
        .refused
        .iter()
        .map(|r| crate::lock::entry_key(r.kind, &r.name, r.harness))
        .collect();
    for refusal in &state.refused {
        let key = crate::lock::entry_key(refusal.kind, &refusal.name, refusal.harness);
        if rebound.contains(&key) || state.addition_kept.contains(&key) {
            continue;
        }
        let mut removals = Vec::new();
        if let Some(entry) = lock.entries.get(&key) {
            // A refused rendering takes its previous installation off disk
            // — unless the user's edits are in it, or the record cannot
            // prove they are not (`edit_holds` draws that line). Edited
            // bytes are not an automatic casualty of an upstream change,
            // so they hold and the conflict says why.
            if removal::edit_holds(env, scope, entry) {
                drift.push(DriftRow {
                    kind: refusal.kind,
                    name: refusal.name.clone(),
                    harness: refusal.harness,
                    scope: scope.clone(),
                    state: DriftState::Conflict,
                    detail: format!("{} — {EDITS_KEPT}", refusal.reason),
                    cause: Some(DriftCause::LocalEdit),
                    compared: None,
                    also_in_the_way: Vec::new(),
                    remedy: None,
                    pi_unsettled: None,
                });
                // The files stay, so the record of them stays. Dropping it
                // would leave kendex's own rendering on disk with nothing
                // saying kendex wrote it, and the next pass would read it as
                // a stranger's directory — refusing, forever, to write the
                // accepted content over it.
                kept.keep(new_lock, &key, entry);
                continue;
            }
            guard.extend(
                &mut removals,
                removal::removal_ops(env, scope, entry, config_edits)?,
            );
        }
        drift.push(DriftRow {
            kind: refusal.kind,
            name: refusal.name.clone(),
            harness: refusal.harness,
            scope: scope.clone(),
            state: DriftState::Conflict,
            detail: match removals.is_empty() {
                false => format!(
                    "{} — the previous installation will be moved to the trash",
                    refusal.reason
                ),
                true => refusal.reason.clone(),
            },
            cause: None,
            compared: None,
            also_in_the_way: Vec::new(),
            remedy: None,
            pi_unsettled: None,
        });
        ops.append(&mut removals);
    }
    Ok(refused_keys)
}

/// Every record a declared set this pass could not expand keeps
/// (`DesiredState::kept_members`) where nothing else plans it, written to
/// the new record ahead of the trash guard, which keeps every path that
/// record holds: kept as recorded, whatever the options and whoever is
/// named for removal, since the set is still declared and this pass cannot
/// say what it holds. Of its edges to sets, the record keeps only those to
/// the sets that keep it. A record the item pass writes or refuses is that
/// pass's, and a copy withheld for a companion that will not run goes as
/// `removal::orphans` takes it. Returns the keys of the records this pass
/// kept, which `removal::orphans` gives their verdict: it holds a copy a
/// retired set keeps to its record and takes a hook whose companion goes.
pub(super) fn plan_kept_members(
    lock: &Lock,
    state: &desired::DesiredState,
    new_lock: &mut Lock,
) -> BTreeSet<String> {
    let lacking = state
        .withheld
        .iter()
        .filter(|(_, because)| **because == desired::Withholding::Requires)
        .map(|((kind, name, harness), _)| entry_key(*kind, name, *harness));
    let planned: BTreeSet<String> = state
        .items
        .iter()
        .map(|item| item.key.clone())
        .chain(
            state
                .refused
                .iter()
                .map(|r| entry_key(r.kind, &r.name, r.harness)),
        )
        .chain(lacking)
        .collect();
    let mut decided = BTreeSet::new();
    for (key, edges) in &state.kept_members {
        if state.addition_kept.contains(key) {
            continue;
        }
        let Some(entry) = lock.entries.get(key).filter(|_| !planned.contains(key)) else {
            continue;
        };
        let mut entry = entry.clone();
        entry.reasons.retain(|reason| match reason {
            Reason::MemberOf { .. } => edges.contains(reason),
            Reason::Requested | Reason::RequiredBy { .. } => true,
        });
        new_lock.entries.insert(key.clone(), entry);
        decided.insert(key.clone());
    }
    decided
}

/// The records planned for outside the item pass, because no item is
/// written for them: what invariant 4 keeps, then what a refusal takes or
/// keeps, then what a withholding keeps. Returns their keys, so the orphan
/// pass asks about none of them.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_not_written(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    lock: &Lock,
    state: &desired::DesiredState,
    guard: &mut removal::TrashGuard,
    drift: &mut Vec<DriftRow>,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
    new_lock: &mut Lock,
    kept: &mut KeptAsIs,
) -> Result<BTreeSet<String>> {
    let mut decided = plan_rebound(env, scope, manifest, lock, state, drift, new_lock, kept);
    let refused = plan_refusals(
        env,
        scope,
        lock,
        state,
        &decided,
        guard,
        drift,
        ops,
        config_edits,
        new_lock,
        kept,
    )?;
    let withheld = plan_withheld(lock, state, &decided, new_lock, kept);
    decided.extend(refused);
    decided.extend(withheld);
    Ok(decided)
}

/// Invariant 4 for every record the item pass did not plan whose
/// declaration's item was read (`DesiredState::processed`): a record that
/// is another declaration's — installed from one catalog, now set to come
/// from another that refuses it, withholds it or plans nothing on this
/// tool — is the conflict it would be where the plan writes. The record stays, the row says to remove it first and why
/// nothing replaces it here, and no later pass takes it. Returns the keys
/// of the records this pass kept.
#[allow(clippy::too_many_arguments)]
fn plan_rebound(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    lock: &Lock,
    state: &desired::DesiredState,
    drift: &mut Vec<DriftRow>,
    new_lock: &mut Lock,
    kept: &mut KeptAsIs,
) -> BTreeSet<String> {
    let planned: BTreeSet<&String> = state.items.iter().map(|item| &item.key).collect();
    let refused: BTreeMap<String, &str> = state
        .refused
        .iter()
        .map(|r| (entry_key(r.kind, &r.name, r.harness), r.reason.as_str()))
        .collect();
    let mut decided = BTreeSet::new();
    for (key, entry) in &lock.entries {
        if state.addition_kept.contains(key) {
            continue;
        }
        let declared = state.processed.get(&(entry.kind, entry.name.clone()));
        let Some(provenance) = declared.filter(|_| !planned.contains(key)) else {
            continue;
        };
        let recorded_fork = manifest.recorded_fork(entry.kind, &entry.name);
        let Some(detail) = item_plan::rebound(env, scope, entry, provenance, recorded_fork) else {
            continue;
        };
        let provenance = super::desired_custom_hooks::provenance_label(env, scope, provenance);
        let detail = match refused.get(key) {
            Some(reason) => format!("{reason} — {detail}"),
            None => format!(
                "{detail} — {provenance} does not install it on {}",
                entry.harness.display_name()
            ),
        };
        drift.push(DriftRow {
            kind: entry.kind,
            name: entry.name.clone(),
            harness: entry.harness,
            scope: scope.clone(),
            state: DriftState::Conflict,
            detail,
            cause: None,
            compared: None,
            also_in_the_way: Vec::new(),
            remedy: None,
            pi_unsettled: None,
        });
        kept.keep(new_lock, key, entry);
        decided.insert(key.clone());
    }
    decided
}

/// A hook withheld from a tool is written there by nothing; the finding
/// the dependency walk pushed says why. A record `plan_rebound` kept as
/// another declaration's is not asked about again. Otherwise the reason
/// for withholding ([`desired::Withholding`]) says whether the copy
/// stays: one whose
/// companion's catalog does not answer keeps its record with no row and
/// no op, since nothing says the copy is wrong. Every copy the withholding
/// lets go is left to `removal::orphans`, the owner of every take a
/// withholding leads to, where `removal::keep_what_kept_records_require`
/// says which kept record keeps it. Returns the keys of the records this
/// pass kept.
fn plan_withheld(
    lock: &Lock,
    state: &desired::DesiredState,
    rebound: &BTreeSet<String>,
    new_lock: &mut Lock,
    kept: &mut KeptAsIs,
) -> BTreeSet<String> {
    let mut decided = BTreeSet::new();
    for ((kind, name, harness), because) in &state.withheld {
        let key = entry_key(*kind, name, *harness);
        let Some(entry) = lock.entries.get(&key) else {
            continue;
        };
        if rebound.contains(&key) || state.addition_kept.contains(&key) || because.takes() {
            continue;
        }
        kept.keep(new_lock, &key, entry);
        decided.insert(key);
    }
    decided
}
