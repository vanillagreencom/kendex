//! Taking Gemini's shim from a project that no longer declares it.
//! What proves a shim is kendex's is a record that an earlier pass kept it,
//! and the exact value the shim's edit wrote. Either alone is something a
//! person writes by hand, and stays. Its record is the install record
//! ([`crate::lock::Lock::shims`]), which a project with no `.git` of its
//! own has too. A legacy inventory may identify a shim when Gemini leaves
//! the project and no registration used the same settings file.

use std::collections::BTreeSet;
use std::path::Path;

use super::observe::{gemini_retirement, relative_name, uncomparable};
use super::{AGENTS_FILE, GEMINI_KEY, keyed_position, recorded_shims};
use crate::engine::config_edits::ConfigEditPlan;
use crate::engine::generated_paths::{INVENTORY, inventory_paths};
use crate::engine::{DriftRow, DriftState};
use crate::env::Env;
use crate::error::Result;
use crate::lock::{KeyedShim, Lock};
use crate::model::{HarnessId, ItemKind, Scope};

/// An installation still using Gemini may own another key in the same
/// settings file, so removing the opt-in needs a keyed shim record.
pub(super) fn retire(
    env: &Env,
    scope: &Scope,
    recover_legacy: bool,
    lock: &Lock,
    shims: &mut BTreeSet<KeyedShim>,
    config_edits: &mut ConfigEditPlan,
) -> Result<Vec<DriftRow>> {
    let Scope::Project { root } = scope else {
        return Ok(Vec::new());
    };
    let mut drift = Vec::new();
    let shim = KeyedShim::GeminiContextFile;
    let path = keyed_position(env, scope, shim);
    let recorded =
        shims.contains(&shim) || (recover_legacy && legacy_shim(env, scope, root, lock, &path)?);
    if recorded {
        match gemini(&path, scope, root, config_edits) {
            Retirement::Settled => {
                shims.remove(&shim);
            }
            Retirement::Planned(row) => {
                drift.push(row);
                shims.remove(&shim);
            }
            Retirement::Refused(row) => {
                drift.push(row);
                shims.insert(shim);
            }
        }
    }
    Ok(drift)
}

fn legacy_shim(env: &Env, scope: &Scope, root: &Path, lock: &Lock, path: &Path) -> Result<bool> {
    // A file position cannot identify the context key when a recorded
    // Gemini registration can account for the same inventory entry.
    for entry in lock
        .entries
        .values()
        .filter(|entry| entry.harness == HarnessId::Gemini)
    {
        let edits = crate::engine::owned::installed(env, scope, entry).edits?;
        if edits.iter().any(|(position, _)| position == path) {
            return Ok(false);
        }
    }
    // An unreadable inventory cannot prove ownership. Attestation reports it.
    let shims = recorded_shims(env, scope, root, &lock.shims, || {
        Ok(crate::fs::read_if_exists(&root.join(INVENTORY))?
            .and_then(|text| inventory_paths(text.as_bytes()).ok())
            .unwrap_or_default())
    })?;
    Ok(shims.contains(&KeyedShim::GeminiContextFile))
}

/// What one keyed shim's retirement comes to.
enum Retirement {
    /// Nothing of the shim's is left to take: the file is gone, or no
    /// longer holds exactly what the edit wrote.
    Settled,
    /// The edit that takes it back is planned, with the orphaned row.
    Planned(DriftRow),
    /// The file would not read or parse, so it is left as it is, with the
    /// conflict row.
    Refused(DriftRow),
}

/// The Gemini settings file at `path`, where the record says an earlier
/// pass kept the shim, and where it still holds exactly what the shim's
/// edit wrote. The value alone is not proof: Gemini's default file and
/// `AGENTS.md` is also what a person sets by hand to have Gemini read it.
/// A file that will not read or parse proves nothing either way, so it is
/// left as it is and named as a conflict in the words the shim's own
/// standing uses.
fn gemini(
    path: &Path,
    scope: &Scope,
    root: &Path,
    config_edits: &mut ConfigEditPlan,
) -> Retirement {
    let name = relative_name(root, path);
    let refused = |detail: String| {
        Retirement::Refused(row(
            scope,
            name.clone(),
            HarnessId::Gemini,
            DriftState::Conflict,
            detail,
        ))
    };
    let current = match crate::fs::read_if_exists(path) {
        Ok(Some(current)) => current,
        Ok(None) => return Retirement::Settled,
        Err(error) => return refused(uncomparable(&name, &error)),
    };
    let retirement = gemini_retirement();
    let updated = match retirement.apply(&current) {
        Ok(updated) => updated,
        Err(message) => {
            return refused(format!(
                "{} could not be edited: {message}",
                crate::names::shown(&name)
            ));
        }
    };
    let parsed = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
    if parsed(&updated) == parsed(&current) {
        return Retirement::Settled;
    }
    config_edits.push(
        path.to_path_buf(),
        format!("stop naming {AGENTS_FILE} as a context file"),
        retirement,
    );
    Retirement::Planned(row(
        scope,
        name,
        HarnessId::Gemini,
        DriftState::Orphaned,
        format!(
            "{GEMINI_KEY} names {AGENTS_FILE} for Gemini, which this project no longer declares as a Gemini context file"
        ),
    ))
}

fn row(
    scope: &Scope,
    name: String,
    harness: HarnessId,
    state: DriftState,
    detail: String,
) -> DriftRow {
    DriftRow {
        kind: ItemKind::Skill,
        name,
        harness,
        scope: scope.clone(),
        state,
        detail,
        cause: None,
        compared: None,
        also_in_the_way: Vec::new(),
        remedy: None,
        pi_unsettled: None,
    }
}
