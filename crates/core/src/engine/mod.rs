use crate::apply::{Plan, PlannedOp};
use crate::env::Env;
use crate::error::Result;
use crate::lock::{Lock, LockFile, lock_path};
use crate::manifest::{self, Manifest};
use crate::model::{HarnessId, ItemKind, Scope};
use std::collections::{BTreeMap, BTreeSet};

pub mod adopt;
mod agent_carry;
mod agent_skills;
mod antigravity;
pub(crate) mod bundles;
mod catalog;
pub(crate) mod config_edits;
mod copilot;
pub mod deps;
pub mod desired;
pub(crate) mod desired_agent;
mod desired_command;
mod desired_custom_hooks;
mod desired_item;
pub(crate) mod desired_kinds;
mod desired_mcp;
mod desired_skill;
mod desired_source;
pub mod detach;
pub mod exits;
mod expansion;
mod file_plan;
pub mod fork;
mod gemini;
pub mod generated_paths;
pub(crate) mod output_style;
pub use generated_paths::{GeneratedPaths, Recorded};
mod holds;
mod installed;
mod recovery;
pub use recovery::{
    Completion, Measured, RecordlessAudit, UnmanagedCopies, audit_without_record, claim_plan,
    compare_unmanaged_copies, completion, plan_record_existing,
};
mod instruction_shims;
pub use instruction_shims::{
    CLAUDE_SHIM, ShimStanding, ShimState, observe as observe_instruction_shims,
};
mod item_plan;
mod item_record;
pub(crate) use item_record::edit_sequence;
mod item_source;
mod observed;
mod opencode;
pub mod ops;
mod origin;
pub(crate) mod owned;
mod plan_pass;
mod planned;
pub mod posture;
mod removal;
mod scope_skills;
pub use scope_skills::ScopeSkills;
mod scope_writes;
mod secrets_write;
mod settings_scan;
mod settings_write;
pub use settings_scan::settings_templates;
mod scoring;
mod set_change;
mod stale;
pub mod takeover;
pub(crate) mod targets;
pub(crate) use targets::disabled_name;
mod tree_plan;
mod unmanaged;
pub(crate) use unmanaged::{InPlaceSkillFinding, in_place_skill_findings};
pub use unmanaged::{Version10PiCopy, unmanaged_here, version_10_pi_copy};
mod written;

pub(crate) use desired::IN_PLACE_DISABLED;
pub use desired::{CatalogSource, KeptBundle, Owns, Position};
pub(crate) use desired_agent::contributes_to_agent;
pub use desired_agent::{AgentModelRequest, agent_model_request};
pub use expansion::{NO_PER_PACKAGE_UPDATE, plans_per_package};
pub use item_source::ItemSource;
pub use observed::observed_rows;
pub use planned::{
    HeldDeclarations, PlannedDeclaration, held_declarations, planned_closure, planned_closure_held,
    planned_declarations,
};
pub use scoring::{ItemSafety, SafetyTarget};

/// The conservative "cannot prove these bytes are our render" hold.
pub use removal::edit_holds;
pub(crate) use targets::{hook_target, mcp_registry};

/// Every settings or registry file one lock entry registered itself in,
/// deduplicated: where an installation that wrote no file of its own (a
/// plugin, an MCP server, a hook whose body is a command) lives.
pub fn registered_in(
    env: &crate::env::Env,
    scope: &crate::model::Scope,
    entry: &crate::lock::LockEntry,
) -> Result<Vec<std::path::PathBuf>> {
    let mut files: Vec<std::path::PathBuf> = owned::installed(env, scope, entry)
        .edits?
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// Every file path one lock entry put on this machine — what a cheap
/// existence check can stat without reading any source.
pub fn installed_paths(
    env: &crate::env::Env,
    scope: &crate::model::Scope,
    entry: &crate::lock::LockEntry,
) -> Vec<std::path::PathBuf> {
    owned::installed(env, scope, entry).files
}

use desired::desired_state;
pub use scope_writes::persists_manifest;
use scope_writes::{
    plan_config_edits, plan_lock_write, plan_manifest_write, record_readings, resolved_revisions,
};
pub use set_change::{KeptInstall, SetChange, SetDirection};
use set_change::{kept_members, set_changes};
use settings_write::plan_project_files;
pub use unmanaged::Occupied;
pub use unmanaged::declared_over_existing_files;
use unmanaged::unmanaged_rows;

mod compared;
pub use compared::Comparison;
pub(crate) use compared::digest as position_digest;
mod repo_effects;
pub(crate) use repo_effects::installed_entry;
pub use repo_effects::{InstalledDeclaration, installed_declaration, installed_declarations};
mod report_types;
pub use report_types::{
    Asked, DeclarationStatus, Disowned, DriftCause, DriftRow, DriftState, DroppedDeclaration,
    EngineReport, ExcludedHook, ForkEdit, Held, HeldPin, Installation, ItemWarning, PiUnsettled,
    Pin, PinnedHook, PlanOptions, Reach, Registrations, RetiredStanding, RowRemedy, StoodIn,
    StoodInRecord, Targets, WritePlan,
};

pub(super) struct PlanOwnership {
    paths: BTreeSet<std::path::PathBuf>,
    recovered_registrations: BTreeMap<String, crate::lock::HookRegistration>,
}

fn ownership_for_plan(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
    desired: &[desired::Desired],
) -> Result<PlanOwnership> {
    let mut paths = owned::paths(env, scope, lock);
    let proof = unmanaged::version_10_proof(scope, lock, desired)?;
    paths.extend(proof.render_paths);
    Ok(PlanOwnership {
        paths,
        recovered_registrations: proof.registrations,
    })
}

/// Compute drift and the plan that would fix it — the Audit page and
/// `apply` both consume this.
pub fn plan_scope(
    env: &Env,
    scope: &Scope,
    declared: &Manifest,
    lock: &Lock,
    options: &PlanOptions,
) -> Result<EngineReport> {
    plan_scope_with_lock_base(
        env,
        scope,
        declared,
        lock,
        lock,
        options,
        CommandAssessment::Report,
    )
}

#[derive(Clone, Copy)]
enum CommandAssessment {
    Report,
    /// Copy comparison consumes rendered bytes, never host-tool findings.
    Omit,
}

impl CommandAssessment {
    fn apply(self, state: &mut desired::DesiredState) {
        match self {
            Self::Report => deps::commands::report(
                &state.command_dependencies,
                &mut state.notes,
                &mut state.warnings,
            ),
            Self::Omit => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn assessed_desired_pass<'a>(
    env: &Env,
    scope: &Scope,
    declared: &'a Manifest,
    lock: &Lock,
    lock_base: &Lock,
    options: &PlanOptions,
    commands: CommandAssessment,
    retained_pi_aliases: &BTreeSet<String>,
    pi_targets: Option<&BTreeSet<String>>,
) -> Result<(
    std::borrow::Cow<'a, Manifest>,
    desired::DesiredState,
    Vec<HeldPin>,
)> {
    // `declared` is what the person declared, as this build reads it: the
    // manifest any write this plan carries is built from. A single-package
    // update reads from a copy with every other follower pinned at its
    // installed commit — the pins steer this pass and never reach the file.
    let (manifest, mut state, held) = desired_pass_with_pi_aliases(
        env,
        scope,
        declared,
        lock,
        options,
        retained_pi_aliases,
        pi_targets,
    )?;
    commands.apply(&mut state);
    if lock_base.version == 11 {
        state.notes.push(
            "This scope has an expanded version 11 install record. An authorized apply or refresh rewrites it in compact version 12.".into(),
        );
    }
    if let Some(targets) = &options.update_only
        && targets.reach == Reach::Declared
    {
        ops::protect_installed(
            env,
            scope,
            &manifest,
            lock,
            &mut state,
            &targets.declarations,
        )?;
    }
    Ok((manifest, state, held))
}

/// A sanctioned unsubscribe transfer changes the planning record before the
/// item pass. The save still compares with the record read from disk.
fn plan_scope_with_lock_base(
    env: &Env,
    scope: &Scope,
    declared: &Manifest,
    lock: &Lock,
    lock_base: &Lock,
    options: &PlanOptions,
    commands: CommandAssessment,
) -> Result<EngineReport> {
    // Identity first: derived paths and the scope lock key off canonical.
    let scope = &scope.canonical();
    manifest::refuse_output_styles(env, scope, declared.output_styles.len())?;
    let assess = |retained_pi_aliases: &BTreeSet<String>, pi_targets: Option<&BTreeSet<String>>| {
        assessed_desired_pass(
            env,
            scope,
            declared,
            lock,
            lock_base,
            options,
            commands,
            retained_pi_aliases,
            pi_targets,
        )
    };
    let mut assessed = assess(&BTreeSet::new(), None)?;
    let assumed_pi_targets = std::mem::take(&mut assessed.1.pi_delegate_targets);
    let aliases = PiAliasCandidates::new(env, scope, declared, lock, &assessed.1);
    let plan = |assessed| {
        plan_assessed_scope(
            env,
            scope,
            declared,
            lock,
            lock_base,
            options,
            assessed,
            &aliases.callers,
        )
    };
    let (draft, orphans) = plan(assessed)?;
    let retained = aliases.retained_targets(&orphans);
    let spellings: BTreeSet<_> = retained.union(&aliases.live_literals).cloned().collect();
    if spellings.is_empty() && assumed_pi_targets.is_empty() {
        return Ok(draft);
    }
    let pi_targets = planned_pi_targets(env, scope, &draft, &assumed_pi_targets, &spellings);
    if spellings.is_empty()
        && assumed_pi_targets
            .iter()
            .all(|(name, assumed)| pi_targets.contains(name) == *assumed)
    {
        return Ok(draft);
    }
    // The same callers anchor the same recorded dependencies in both
    // passes. Alias-only byte differences cannot release their edit holds.
    let (settled, _) = plan(assess(&spellings, Some(&pi_targets))?)?;
    Ok(settled)
}

struct PiAliasCandidates<'a> {
    live_literals: BTreeSet<String>,
    targets: BTreeMap<&'a str, String>,
    callers: BTreeSet<String>,
}

impl<'a> PiAliasCandidates<'a> {
    fn new(
        env: &Env,
        scope: &Scope,
        declared: &'a Manifest,
        lock: &Lock,
        state: &desired::DesiredState,
    ) -> Self {
        use crate::lock::{Reason, entry_key};

        let agent_names = crate::source::agent_names::Uses::new(declared);
        let refs = || agent_names.pi_allowlist_aliases(declared);
        let names: BTreeSet<_> = refs().map(|(_, target)| target).collect();
        let live_literals = Self::live_literals(declared, state, &names);
        let targets: BTreeMap<_, _> = names
            .into_iter()
            .filter(|&name| !live_literals.contains(name))
            .filter_map(|name| {
                let key = entry_key(ItemKind::Agent, name, HarnessId::Pi);
                let entry = lock.entries.get(&key)?;
                let from_skill = entry.reasons.iter().any(|reason| {
                    matches!(reason, Reason::RequiredBy { by } if by.kind == ItemKind::Skill)
                });
                (from_skill
                    && !state.items.iter().any(|item| item.key == key)
                    && discoverable_pi_delegate(env, scope, entry))
                .then_some((name, key))
            })
            .collect();
        let requirers = removal::recorded_requirers(lock, targets.values());
        let callers = refs()
            .filter(|(_, target)| targets.contains_key(target))
            .map(|(caller, _)| entry_key(ItemKind::Agent, caller, HarnessId::Pi))
            .filter(|key| requirers.contains(key))
            .collect();
        Self {
            live_literals,
            targets,
            callers,
        }
    }

    fn live_literals(
        declared: &Manifest,
        state: &desired::DesiredState,
        candidates: &BTreeSet<&str>,
    ) -> BTreeSet<String> {
        use crate::quality::Publisher;

        candidates
            .iter()
            .filter_map(|&name| {
                if declared.agents.contains_key(name) {
                    return None;
                }
                // The desired read identifies the current supplier even if
                // it has no Pi copy. A retired item uses orphan retention.
                let package = (ItemKind::Agent, name.to_owned());
                let provenance = state.processed.get(&package)?;
                (Publisher::of(provenance) == Publisher::Other
                    && !state.retired.contains_key(&package))
                .then_some(package.1)
            })
            .collect()
    }

    fn retained_targets(&self, orphans: &BTreeSet<String>) -> BTreeSet<String> {
        self.targets
            .iter()
            .filter(|(_, key)| orphans.contains(*key))
            .map(|(&name, _)| name.to_owned())
            .collect()
    }
}

/// The target set follows the plan's actual output. A refused render has
/// no enabled record, and an edited target that remains uses its disk bytes.
fn planned_pi_targets(
    env: &Env,
    scope: &Scope,
    report: &EngineReport,
    assumed: &BTreeMap<String, bool>,
    spellings: &BTreeSet<String>,
) -> BTreeSet<String> {
    use crate::apply::Op;
    use std::path::Path;

    enum Written<'a> {
        Bytes(&'a [u8]),
        Rename(&'a Path),
        Trash,
    }

    let planned: BTreeMap<&Path, _> = report
        .plan
        .ops
        .iter()
        .filter_map(|planned| match &planned.op {
            Op::WriteFile { path, bytes, .. } => Some((path.as_path(), Written::Bytes(bytes))),
            Op::Rename { from, to, .. } => Some((to.as_path(), Written::Rename(from))),
            Op::Trash { path, .. } => Some((path.as_path(), Written::Trash)),
            _ => None,
        })
        .collect();
    report
        .record
        .entries
        .values()
        .filter_map(|entry| {
            if entry.harness != HarnessId::Pi || entry.kind != ItemKind::Agent || !entry.enabled {
                return None;
            }
            let name = crate::harness::rendered_name(HarnessId::Pi, &entry.name);
            if !assumed.contains_key(&name) && !spellings.contains(&name) {
                return None;
            }
            pi_delegate_files(env, scope, entry)
                .any(|path| match planned.get(path.as_path()) {
                    Some(Written::Bytes(bytes)) => {
                        std::str::from_utf8(bytes).is_ok_and(|text| pi_delegate_text(text, &name))
                    }
                    Some(Written::Rename(from)) => pi_delegate_on_disk(from, &name),
                    Some(Written::Trash) => false,
                    None => pi_delegate_on_disk(&path, &name),
                })
                .then_some(name)
        })
        .collect()
}

fn pi_delegate_files(
    env: &Env,
    scope: &Scope,
    entry: &crate::lock::LockEntry,
) -> impl Iterator<Item = std::path::PathBuf> {
    owned::installed(env, scope, entry)
        .files
        .into_iter()
        .filter(|path| path.extension().and_then(std::ffi::OsStr::to_str) == Some("md"))
}

fn discoverable_pi_delegate(env: &Env, scope: &Scope, entry: &crate::lock::LockEntry) -> bool {
    entry.enabled
        && entry.kind == ItemKind::Agent
        && entry.harness == HarnessId::Pi
        && pi_delegate_files(env, scope, entry).any(|path| {
            let name = crate::harness::rendered_name(HarnessId::Pi, &entry.name);
            pi_delegate_on_disk(&path, &name)
        })
}

fn pi_delegate_on_disk(path: &std::path::Path, name: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| pi_delegate_text(&text, name))
}

/// Pi's delegate tool uses the declared name and can launch background
/// agents only. The loader also requires a description.
fn pi_delegate_text(text: &str, name: &str) -> bool {
    crate::frontmatter::split(text)
        .and_then(|(yaml, _)| crate::frontmatter::parse(yaml))
        .is_ok_and(|map| {
            let scalar = |key| map.get(key).and_then(crate::frontmatter::Value::as_str);
            let pane = scalar("pane").or_else(|| scalar("persistentPane"));
            scalar("name").is_some_and(|declared| declared.trim() == name)
                && scalar("description").is_some_and(|description| !description.trim().is_empty())
                && !pane.is_some_and(|value| {
                    ["true", "yes", "1", "pane"]
                        .iter()
                        .any(|enabled| value.trim().eq_ignore_ascii_case(enabled))
                })
        })
}

#[allow(clippy::too_many_arguments)]
fn plan_assessed_scope(
    env: &Env,
    scope: &Scope,
    declared: &Manifest,
    lock: &Lock,
    lock_base: &Lock,
    options: &PlanOptions,
    (manifest, mut state, held): (
        std::borrow::Cow<'_, Manifest>,
        desired::DesiredState,
        Vec<HeldPin>,
    ),
    unsettled_pi_callers: &BTreeSet<String>,
) -> Result<(EngineReport, BTreeSet<String>)> {
    // Advisory scoring over what this plan would write, before the ops are
    // planned: the rows ride out on the report beside the plan.
    let safety = scoring::run(scope, &state);
    let (mut drift, mut ops) = (Vec::new(), Vec::<PlannedOp>::new());
    let (mut new_lock, readings) = fresh_lock(env, &manifest, lock, &state, options, &held);
    let (mut written, mut kept) = (written::Written::default(), item_plan::KeptAsIs::default());
    for key in &state.addition_kept {
        kept.keep(&mut new_lock, key, &lock.entries[key]);
    }
    let mut config_edits = config_edits::ConfigEditPlan::default();

    plan_manifest_write(env, scope, options.manifest_base.as_ref(), &state, &mut ops)?;

    let item_pass = plan_pass::plan_items(
        env,
        &state,
        scope,
        lock,
        &manifest,
        options,
        unsettled_pi_callers,
        &mut drift,
        &mut ops,
        &mut config_edits,
        &mut new_lock,
        &mut kept,
        &mut written,
    )?;

    let mut saved_settings = None;
    let (mut scope_notes, planned_shims, removed_settings_comments) = plan_scope_files(
        env,
        scope,
        lock,
        &manifest,
        &mut state,
        options,
        &mut new_lock.shims,
        &mut drift,
        &mut ops,
        &mut config_edits,
        &mut saved_settings,
    )?;

    let removed = plan_removals(
        env,
        scope,
        &manifest,
        lock,
        &state,
        options,
        &mut drift,
        &mut ops,
        &mut config_edits,
        &mut new_lock,
        &mut kept,
        &mut scope_notes,
    )?;
    scope_writes::record_entry_readings(&state, lock, &mut new_lock, &item_pass, &kept);
    stale::stale_instruction_rows(env, scope, lock, &new_lock, &state.items, &mut config_edits)?;
    let config = plan_config_edits(env, scope, config_edits, &mut new_lock, &mut ops)?;
    let set_changes = set_changes(lock, &new_lock, &removed.said, &state.retired);
    let notices = desired::retired_notices(scope, &state, &removed.retired);
    state.warnings.extend(notices);
    let repo_effects_leaving = repo_effects::leaving(env, scope, lock, &new_lock)?;
    let trees = generated_paths::Unrendered::of(env, scope, &state, &item_pass, lock, &new_lock)?;
    let installations = installations(env, scope, &manifest, &state)?;
    plan_lock_write(env, scope, declared, lock_base, &new_lock, &mut ops)?;
    let generated = generated_paths::plan(scope, &state, &planned_shims, &drift, &trees, &mut ops)?;
    let planned = Planned {
        drift,
        ops,
        scope_notes,
        settings_advisories: saved_settings.as_deref().map_or_else(Vec::new, |text| {
            settings_write::saved_settings_notes(
                env,
                scope,
                &manifest,
                &state,
                &new_lock,
                (&item_pass, &kept),
                text,
            )
        }),
        set_changes,
        removed_settings_comments,
        repo_effects_leaving,
        sweepable: removed.sweepable,
        retired: removed.retired,
        kept: kept_members(lock, &new_lock, &options.uninstalled_bundles),
        safety,
        instruction_shims: planned_shims,
        item_pass,
        resolved_sources: resolved_revisions(&new_lock, &state),
        generated,
        config,
        installations,
        wanted: wanted(&manifest, &state),
        readings,
        new_lock,
        held,
    };
    Ok((
        report(env, scope, &manifest, lock, options, state, planned)?,
        removed.retained,
    ))
}

fn plan_claude_project_defaults(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
    config_edits: &mut config_edits::ConfigEditPlan,
) -> Vec<crate::error::CoreError> {
    if let Some((path, edit)) =
        claude_project_default_edit(env, scope, lock.claude_project_default, lock)
    {
        // A default must not turn a refused registration into a scope error.
        // Keep its ownership record until the document can be compared.
        let probe = crate::fs::read_if_exists(&path).and_then(|current| {
            edit.apply(current.as_deref().unwrap_or_default())
                .map_err(|message| crate::error::CoreError::ConfigEdit {
                    path: path.clone(),
                    message,
                })
        });
        if let Err(error) = probe {
            return vec![error];
        }
        config_edits.push(path, "Claude project defaults".into(), edit);
    }
    Vec::new()
}

/// The scope default transition, with ownership from the document's record
/// and surviving installations, shared by planning and replay.
pub(crate) fn claude_project_default_edit(
    env: &Env,
    scope: &Scope,
    ownership: Option<crate::lock::ClaudeProjectDefault>,
    lock: &Lock,
) -> Option<(std::path::PathBuf, crate::configedit::ConfigEdit)> {
    if !matches!(scope, Scope::Project { .. }) {
        return None;
    }
    let settings = targets::claude_settings(env, scope);
    let edit = match ownership {
        None => lock
            .entries
            .values()
            .any(|entry| entry.harness == HarnessId::Claude && entry.enabled)
            .then_some(crate::configedit::ConfigEdit::ClaudeProjectDefaults)?,
        Some(crate::lock::ClaudeProjectDefault::Owned) => {
            if lock
                .entries
                .values()
                .any(|entry| entry.harness == HarnessId::Claude && entry.enabled)
            {
                crate::configedit::ConfigEdit::ClaudeProjectDefaults
            } else {
                crate::configedit::ConfigEdit::RemoveClaudeProjectDefaults
            }
        }
        Some(crate::lock::ClaudeProjectDefault::Released) => return None,
    };
    Some((settings, edit))
}

/// What the passes of [`plan_scope`] planned, beside the desired state,
/// that [`report`] reads off.
struct Planned {
    drift: Vec<DriftRow>,
    ops: Vec<PlannedOp>,
    scope_notes: Vec<String>,
    settings_advisories: Vec<String>,
    set_changes: Vec<SetChange>,
    removed_settings_comments: Vec<String>,
    repo_effects_leaving: Vec<crate::repo_effects::DeclaredEffects>,
    sweepable: Vec<SetChange>,
    retired: removal::Retired,
    kept: Vec<KeptInstall>,
    safety: Vec<ItemSafety>,
    instruction_shims: Vec<ShimStanding>,
    item_pass: plan_pass::ItemPass,
    resolved_sources: BTreeMap<(String, Option<String>), crate::lock::SourceRev>,
    generated: GeneratedPaths,
    config: scope_writes::ConfigWrites,
    installations: BTreeMap<String, Installation>,
    wanted: BTreeMap<(ItemKind, String), BTreeSet<crate::lock::Reason>>,
    readings: scope_writes::RecordReadings,
    new_lock: Lock,
    held: Vec<HeldPin>,
}

/// The report of one [`plan_scope`] pass: what it planned, with the
/// desired state moved in after every read of it.
fn report(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    lock: &Lock,
    options: &PlanOptions,
    mut state: desired::DesiredState,
    planned: Planned,
) -> Result<EngineReport> {
    let Planned {
        drift,
        ops,
        scope_notes,
        settings_advisories,
        set_changes,
        removed_settings_comments,
        repo_effects_leaving,
        sweepable,
        retired,
        kept,
        safety,
        instruction_shims,
        item_pass,
        resolved_sources,
        generated,
        config,
        installations,
        wanted,
        readings,
        new_lock,
        held,
    } = planned;
    let scope_writes::ConfigWrites {
        edited,
        scope_errors,
    } = config;
    state
        .notes
        .extend(scope_errors.iter().map(ToString::to_string));
    state.warnings.extend(state.agent_names.warnings());
    let kept_bundles = state.kept_bundles_by_name();
    let report = EngineReport {
        declaration_status: DeclarationStatus::of(&state),
        // Ahead of the moves out of `state` below, and read before `drift`
        // moves in: an effect belongs to a package this pass adds to what
        // the scope carries, and to no other.
        repo_effects: repo_effects::run(&state, &drift, &set_changes, lock),
        repo_effects_held: repo_effects::held(&state, &drift, lock),
        recovers: None,
        registrations: registrations(&state),
        repo_effects_leaving,
        refused: state.refused,
        drift,
        plan: Plan::landed(scope.clone(), ops)?,
        notes: [state.notes, scope_notes, manifest.migration_notes.clone()].concat(),
        settings_advisories,
        warnings: state.warnings,
        excluded_hooks: state.excluded_hooks,
        pinned_hooks: state.pinned_hooks,
        tracked_outputs: state.tracked_outputs,
        kept_bundles,
        retired,
        withheld: state.withheld,
        set_changes,
        removed_settings_comments,
        sweepable,
        kept,
        safety,
        instruction_shims,
        fork_edits: item_pass.fork_edits,
        resolved_sources,
        recorded_gone: item_pass.recorded_gone,
        own_edit_rows: item_pass.own_edit_rows,
        record_trails: item_pass.record_trails,
        generated: generated.editing(edited, generated_paths::recorded(env, scope, lock)?),
        scope_positions: generated_paths::scope_positions(env, scope, lock),
        scope_errors,
        installations,
        wanted,
        unoffered: state.unoffered,
        stood_in: readings.stood_in(lock),
        record: new_lock,
        held,
        asked: Asked::Declared,
        disowned: None,
    };
    settled(env, scope, manifest, lock, options, &state.items, report)
}

/// Finalize the kept Pi records and plan the native switches a declaration
/// changed. Each append-file edit joins that file's other config edits.
fn plan_pi_switches(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    state: &desired::DesiredState,
    new_lock: &mut Lock,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
) -> Result<Vec<DriftRow>> {
    let mut edits = Vec::new();
    let selectors = state
        .selector_bases
        .iter()
        .filter(|((kind, _), _)| *kind == crate::model::ItemKind::PiExtension)
        .map(|((_, name), basis)| (name.clone(), basis.recorded()))
        .collect();
    let drift = crate::pi_ext::record_matching_manifest(
        env,
        scope,
        manifest,
        new_lock,
        Some(&selectors),
        crate::pi_ext::RecordBasis::Recorded,
        Some(crate::pi_ext::SwitchPlan {
            ops,
            edits: &mut edits,
        }),
    )?;
    for (path, label, edit) in edits {
        config_edits.push(path, label, edit);
    }
    Ok(drift)
}

/// Pi prefers a project's append file over the global file. A first project
/// style must therefore carry global instructions alongside its own edits.
fn plan_pi_inheritance(
    env: &Env,
    scope: &Scope,
    reconcile: bool,
    config_edits: &mut config_edits::ConfigEditPlan,
) -> Result<()> {
    if let Scope::Project { root } = scope {
        let pi_root = root.join(".pi");
        let path = crate::pi_ext::append_system_path(&pi_root);
        let updating = config_edits.by_file.contains_key(&path);
        if (reconcile || updating)
            && let Some(edit) = crate::pi_ext::inherited_edit(env, &pi_root, updating)?
        {
            config_edits.push(path, "global Pi instructions".into(), edit);
        }
    }
    Ok(())
}

/// Everything a plan takes away, after every write is planned: what a
/// declared set this pass could not expand keeps, stale emitted files,
/// what a refusal or a withholding takes or keeps, then the orphans, and
/// the Pi records they keep finalized. Returns what a sweep could still
/// take, and where the plan leaves each retired item.
#[allow(clippy::too_many_arguments)]
fn plan_removals(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    lock: &Lock,
    state: &desired::DesiredState,
    options: &PlanOptions,
    drift: &mut Vec<DriftRow>,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
    new_lock: &mut Lock,
    kept: &mut item_plan::KeptAsIs,
    scope_notes: &mut Vec<String>,
) -> Result<removal::OrphanRemovals> {
    // Ahead of the guard, which keeps every path the new record holds.
    let kept_by_sets = plan_pass::plan_kept_members(lock, state, new_lock);
    // Trash ops all pass one guard: writes for this pass are already
    // planned, so anything still wanted is known, and no path goes to the
    // trash twice.
    let mut guard = removal::TrashGuard::new(&state.items, owned::paths(env, scope, new_lock));
    stale::stale_emitted(lock, new_lock, &mut guard, ops)?;
    let mut decided_keys = plan_pass::plan_not_written(
        env,
        scope,
        manifest,
        lock,
        state,
        &mut guard,
        drift,
        ops,
        config_edits,
        new_lock,
        kept,
    )?;
    decided_keys.extend(state.addition_kept.iter().cloned());
    let removed = removal::orphans(
        env,
        scope,
        manifest,
        lock,
        state,
        options,
        &decided_keys,
        &kept_by_sets,
        kept,
        &mut guard,
        drift,
        ops,
        config_edits,
        new_lock,
        scope_notes,
    )?;
    // Orphan retention copies old entries; carrier comparison must finalize
    // the retained Pi records after that pass, including native enablement.
    if state.additions.is_none() {
        drift.extend(plan_pi_switches(
            env,
            scope,
            manifest,
            state,
            new_lock,
            ops,
            config_edits,
        )?);
    }
    plan_pi_inheritance(env, scope, state.additions.is_none(), config_edits)?;
    Ok(removed)
}

/// The files a scope owes beside its items: the project files, and the
/// shims its instruction files carry. Returns the notes about the scope
/// rather than about any one item — what the settings seed found, what the
/// reserved-name move did, what the git posture changed — and the shims'
/// standings.
#[allow(clippy::too_many_arguments)]
fn plan_scope_files(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
    manifest: &Manifest,
    state: &mut desired::DesiredState,
    options: &PlanOptions,
    shims: &mut BTreeSet<crate::lock::KeyedShim>,
    drift: &mut Vec<DriftRow>,
    ops: &mut Vec<PlannedOp>,
    config_edits: &mut config_edits::ConfigEditPlan,
    saved_settings: &mut Option<String>,
) -> Result<(Vec<String>, Vec<ShimStanding>, Vec<String>)> {
    // The order between the project files is not this caller's to choose,
    // so one entry point plans all three: `settings_write.rs` says why.
    let (scope_notes, settings_drift, removed) =
        plan_project_files(env, scope, lock, state, options, ops, saved_settings)?;
    drift.extend(settings_drift);
    let (instruction_shims, shim_drift) = instruction_shims::plan_instruction_shims(
        env,
        scope,
        &manifest.install,
        lock,
        shims,
        ops,
        config_edits,
    )?;
    drift.extend(shim_drift);
    Ok((scope_notes, instruction_shims, removed))
}

/// The report with the rows about content nothing manages added, refused
/// where the options ask for a take-over or a sweep the rows cannot
/// settle whole.
fn settled(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    lock: &Lock,
    options: &PlanOptions,
    items: &[desired::Desired],
    mut report: EngineReport,
) -> Result<EngineReport> {
    unmanaged_rows(env, scope, manifest, lock, items, &mut report.drift)?;
    takeover::refuse_unsettled_takeover(options, &report.drift)?;
    takeover::refuse_unsettleable_sweep(options, &report.drift)?;
    Ok(report)
}

/// The settings edits each registration this pass plans is, by entry key,
/// read off the artifacts the pass planned from, in the order the pass
/// walks them: each item's own edits, without the retirement
/// [`edit_sequence`] puts in front of them. That retirement is derived
/// against a record and a document, and each reader supplies its own:
/// the writer this pass's, the replay a revision's. What
/// `plan_registration` holds in place for an entry the record does not
/// hold is exactly this list.
fn registrations(state: &desired::DesiredState) -> Registrations {
    state
        .items
        .iter()
        .filter_map(|item| match &item.artifact {
            desired::Artifact::Registration { edits, .. } => {
                Some((item.key.clone(), edits.clone()))
            }
            desired::Artifact::File { .. } | desired::Artifact::Tree { .. } => None,
        })
        .collect()
}

/// Every installation this pass derived, with its positions, by entry
/// key: the items the plan built, read off their artifacts, and each Pi
/// extension the manifest declares, at the package directory the carrier
/// installs it under. The carrier plans no item, so its position is asked
/// of the one function that places a package rather than derived here.
///
/// A name the placer refuses — the manifest accepts any usable path
/// segment, `package_path` also wants npm's shape — is a declaration with
/// no installation: it reaches the reader as a gap, the way a declaration
/// the record does not hold does, and the rest of the scope keeps its
/// rows. The refusal is the carrier's to say when it is asked to install
/// that name; this derivation does not say it a second time.
fn installations(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    state: &desired::DesiredState,
) -> Result<BTreeMap<String, Installation>> {
    let mut installations: BTreeMap<String, Installation> = state
        .items
        .iter()
        .map(|item| {
            (
                item.key.clone(),
                Installation {
                    kind: item.kind,
                    name: item.name.clone(),
                    harness: item.harness,
                    positions: item.artifact.positions(),
                },
            )
        })
        .collect();
    if manifest.pi_extensions.is_empty() {
        return Ok(installations);
    }
    let root = crate::pi_ext::scope_root(env, scope)?;
    let kind = crate::model::ItemKind::PiExtension;
    for name in manifest.pi_extensions.keys() {
        if state.retired_unkept(kind, name) {
            continue;
        }
        let Ok(path) = crate::pi_ext::package_path(&root, name) else {
            continue;
        };
        let harness = crate::model::HarnessId::Pi;
        installations.insert(
            crate::lock::entry_key(kind, name, harness),
            Installation {
                kind,
                name: name.clone(),
                harness,
                positions: vec![desired::Position {
                    path,
                    owns: desired::Owns::Tree,
                }],
            },
        );
    }
    Ok(installations)
}

/// Why each package this pass was asked to install is wanted, by kind and
/// name: what the closure derived for every package it rendered or
/// refused to render, what each item planned outside that walk carries (a
/// plugin, a custom hook, a built-in server), and for each Pi extension
/// the manifest declares, its declaration. A package its catalog retired
/// is not in it, whatever the record keeps: nothing renders it again.
fn wanted(
    manifest: &Manifest,
    state: &desired::DesiredState,
) -> BTreeMap<(ItemKind, String), BTreeSet<crate::lock::Reason>> {
    let mut wanted = state.derived.clone();
    for item in &state.items {
        wanted
            .entry((item.kind, item.name.clone()))
            .or_default()
            .extend(item.reasons.iter().cloned());
    }
    for name in manifest.pi_extensions.keys() {
        wanted
            .entry((ItemKind::PiExtension, name.clone()))
            .or_default()
            .insert(crate::lock::Reason::Requested);
    }
    wanted.retain(|item, _| !state.retired.contains_key(item));
    wanted
}

/// The manifest this pass reads from and the state it derives: `declared`
/// itself, or — under `update_only` — a copy with every other follower
/// pinned at the commit its lock entries agree on.
///
/// The synthetic holds come back out of the manifest this pass computed
/// before anything can write it: that manifest is a copy of the pinned
/// one, and no written manifest may carry a pin as if the person had
/// chosen it. They come back as the third value for a proof that has to
/// say where each one came from: every pin, and each own-record
/// reservation an item of the rendered expansion read through. The
/// record this pass writes and the proof read that one list.
fn desired_pass<'a>(
    env: &Env,
    scope: &Scope,
    declared: &'a Manifest,
    lock: &Lock,
    options: &PlanOptions,
) -> Result<(
    std::borrow::Cow<'a, Manifest>,
    desired::DesiredState,
    Vec<HeldPin>,
)> {
    desired_pass_with_pi_aliases(env, scope, declared, lock, options, &BTreeSet::new(), None)
}

fn desired_pass_with_pi_aliases<'a>(
    env: &Env,
    scope: &Scope,
    declared: &'a Manifest,
    lock: &Lock,
    options: &PlanOptions,
    retained_pi_aliases: &BTreeSet<String>,
    pi_targets: Option<&BTreeSet<String>>,
) -> Result<(
    std::borrow::Cow<'a, Manifest>,
    desired::DesiredState,
    Vec<HeldPin>,
)> {
    let mut normalized = declared.clone();
    let mut agent_names = crate::source::agent_names::Uses::new(declared);
    agent_names.manifest(&mut normalized, retained_pi_aliases)?;
    let renamed = normalized != *declared;
    let (planning, held_pins) =
        desired::hold::held_planning(env, scope, &normalized, lock, options)?;
    let mut state = desired_state(
        env,
        scope,
        planning.as_ref(),
        lock,
        options.hold_upstream_skills,
        held_pins.as_ref(),
        options.judge_pins,
        options.prune_retired,
        options.removal_filter.as_deref(),
        pi_targets,
    )?;
    // Keep the original declarations' label ownership for the settings
    // write. The render contributes notices for its own catalog rewrites.
    agent_names.extend(state.agent_names);
    state.agent_names = agent_names;
    if renamed && state.manifest_update.is_none() {
        state.manifest_update = Some(normalized.clone());
    }
    if let (Some(pins), Some(update)) = (&held_pins, state.manifest_update.as_mut()) {
        pins.unpin(update);
    }
    let held = held_pins
        .map(|pins| pins.read_by(&state.held_readings))
        .unwrap_or_default();
    Ok((std::borrow::Cow::Owned(planning.into_owned()), state, held))
}

/// The record this pass will write, before any of it is filled in: the
/// per-source and per-set resolutions it just made, beside the readings
/// they were taken from. Nothing about seeding is recorded here — a
/// template applies once, on the arrival, and what says an arrival
/// happened is the manifest gaining the declaration.
fn fresh_lock(
    env: &Env,
    manifest: &Manifest,
    lock: &Lock,
    state: &desired::DesiredState,
    options: &PlanOptions,
    held: &[HeldPin],
) -> (Lock, scope_writes::RecordReadings) {
    let readings = record_readings(env, manifest, state, lock, options, held);
    let fresh = Lock {
        version: crate::lock::LOCK_VERSION,
        entries: lock
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.kind == crate::model::ItemKind::PiExtension
                    && manifest.pi_extensions.contains_key(&entry.name)
                    && !state.retired_unkept(entry.kind, &entry.name)
            })
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect(),
        sources: readings.source_revisions(lock),
        bundles: readings.bundle_revisions(lock),
        // Carried until the shim pass settles them: the record of a write
        // stands until a pass takes the write back.
        shims: lock.shims.clone(),
        claude_project_default: lock.claude_project_default,
    };
    (fresh, readings)
}

/// Read-only audit for a scope. A scope with no manifest still reports
/// unmanaged items; one whose manifest or lock this build cannot read is
/// refused at the door, so this answers for it with the refusal rather
/// than with an empty report.
pub fn audit(env: &Env, scope: &Scope) -> Result<EngineReport> {
    plan_apply(env, scope, &PlanOptions::current())
}

/// Plan what disk needs to match declaration, from the manifest as it sits
/// on disk. This is the loader the audit view AND the confirmed apply both
/// use. Supported migrations remain in memory until this plan executes.
pub fn plan_apply(env: &Env, scope: &Scope, options: &PlanOptions) -> Result<EngineReport> {
    let scope = &scope.canonical();
    let (manifest_file, base) = manifest::read_for_mutation(&manifest::manifest_path(env, scope))?;
    let mut options = options.clone();
    let (manifest, mut report) = match planning_lock(env, scope, manifest_file.as_ref(), &options)?
    {
        PlanningLock::Version10(recoverable) => {
            options.manifest_base.get_or_insert(base.clone());
            let manifest = recoverable.manifest;
            let report = recovery::plan_version_10(env, scope, recoverable, &options)?;
            (manifest, report)
        }
        PlanningLock::Read(lock) => match &manifest_file {
            Some(manifest) => {
                options.manifest_base.get_or_insert(base.clone());
                (manifest, plan_scope(env, scope, manifest, &lock, &options)?)
            }
            // Nothing is declared here: the scope reads as observation-only
            // rather than failing the whole audit, so a stranger's files
            // still get a row. A setting asked for here is refused rather
            // than dropped with the plan. No settings draft reaches this
            // arm: the app's save plans through `plan_scope`.
            None => {
                settings_write::refuse_undeclared_edits(&[], &options)?;
                let mut report = EngineReport::observed(Plan::landed(scope.clone(), Vec::new())?);
                let empty = Manifest::default();
                unmanaged_rows(env, scope, &empty, &lock, &[], &mut report.drift)?;
                return Ok(report);
            }
        },
    };
    if !manifest.migration_notes.is_empty() && !persists_manifest(&report.plan.ops) {
        ops::insert_manifest_save(env, scope, &mut report.plan, manifest.clone(), Some(&base))?;
    }
    Ok(report)
}

/// The record a scope plans against.
enum PlanningLock<'m> {
    /// The current record, or an empty one where no file sits at the
    /// path: a fresh scope plans through the normal path.
    Read(Lock),
    /// A version 10 project record this plan recovers: the scope plans
    /// fresh over no record.
    Version10(Version10Recoverable<'m>),
}

/// A version 10 project record a recovery may take, as it was read.
pub(crate) struct Version10Recoverable<'m> {
    /// The hash of the record's bytes, which the recovery's first write is
    /// bound to.
    pub(crate) hash: String,
    /// An earlier recovery already left these same bytes aside, so the
    /// move onto the aside is bound to them rather than to its absence.
    pub(crate) moved: bool,
    /// The declarations the new record is rebuilt from. No verdict is
    /// recoverable without them ([`Version10Stop::NoDeclarations`]).
    ///
    /// [`Version10Stop::NoDeclarations`]: crate::error::Version10Stop::NoDeclarations
    pub(crate) manifest: &'m Manifest,
}

/// Which record a scope plans against, decided once for the plan and for
/// the compatibility check that precedes it, so the two cannot disagree
/// about whether a version 10 record stops the run. Without
/// [`PlanOptions::recover_version_10`] such a record refuses as every
/// other reader refuses it. With it, the record is recovered or refused
/// as [`version_10_recovery`] reads it, over `manifest`, the declarations
/// the scope's manifest read as, if it read as any.
fn planning_lock<'m>(
    env: &Env,
    scope: &Scope,
    manifest: Option<&'m Manifest>,
    options: &PlanOptions,
) -> Result<PlanningLock<'m>> {
    let path = lock_path(env, scope);
    let refused = match crate::lock::load_file(&path) {
        Ok(LockFile::Current(lock)) => return Ok(PlanningLock::Read(lock)),
        Ok(LockFile::Absent) => {
            return Ok(PlanningLock::Read(Lock {
                version: crate::lock::LOCK_VERSION,
                ..Lock::default()
            }));
        }
        Err(refused) => refused,
    };
    let crate::error::CoreError::LegacyProjectLock { aside, .. } = &refused else {
        return Err(refused);
    };
    if !options.recover_version_10 {
        return Err(refused);
    }
    match recoverable(&path, aside, manifest)? {
        Ok(recoverable) => Ok(PlanningLock::Version10(recoverable)),
        Err(why) => Err(crate::error::CoreError::Version10RecoveryRefused { path, why }),
    }
}

/// Whether the version 10 project record at `path` can be recovered, the
/// one answer the recovery and `kendex check` read: `None` where a refresh
/// or an apply recovers it, else why it would refuse. `aside` is where the
/// recovery moves it ([`crate::error::CoreError::LegacyProjectLock`]), and
/// `manifest` the scope's declarations, `None` where its manifest is
/// absent or would not read.
pub(crate) fn version_10_recovery(
    path: &std::path::Path,
    aside: &std::path::Path,
    manifest: Option<&Manifest>,
) -> Result<Option<crate::error::Version10Stop>> {
    Ok(recoverable(path, aside, manifest)?.err())
}

/// The record is recoverable only where the scope declares what to rebuild
/// it from, as kendex's own file, at the lock path itself rather than
/// through a link, and only where the file aside is not a different
/// record: that file is the proof partial recoveries keep reading, and
/// moving a second record onto it would replace the first. An aside
/// holding these exact bytes is this record already moved, the state a
/// checkout back to a commit from before an earlier recovery leaves,
/// since the record is committed and the file aside is ignored; it reads
/// as the same proof, so the recovery goes on and moves the record over
/// it.
fn recoverable<'m>(
    path: &std::path::Path,
    aside: &std::path::Path,
    manifest: Option<&'m Manifest>,
) -> Result<std::result::Result<Version10Recoverable<'m>, crate::error::Version10Stop>> {
    use crate::error::{CoreError, Version10Stop};
    let Some(manifest) = manifest else {
        return Ok(Err(Version10Stop::NoDeclarations));
    };
    if path.is_symlink() {
        return Ok(Err(Version10Stop::LinkedRecord));
    }
    let moved = match std::fs::symlink_metadata(aside) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(CoreError::io(aside, error)),
        Ok(meta) if !meta.file_type().is_file() => {
            return Ok(Err(Version10Stop::AsideTaken {
                aside: aside.to_path_buf(),
            }));
        }
        Ok(_) => {
            let held = std::fs::read(aside).map_err(|error| CoreError::io(aside, error))?;
            let record = std::fs::read(path).map_err(|error| CoreError::io(path, error))?;
            if held != record {
                return Ok(Err(Version10Stop::AsideTaken {
                    aside: aside.to_path_buf(),
                }));
            }
            true
        }
    };
    Ok(Ok(Version10Recoverable {
        hash: crate::hash::hash_tree(path)?,
        moved,
        manifest,
    }))
}

/// Check this scope's selected readings before planning. The held-manifest
/// rule supplies the revisions to check.
pub fn check_catalog_compatibility(env: &Env, scope: &Scope, options: &PlanOptions) -> Result<()> {
    let Some(manifest) = manifest::load_current(&manifest::manifest_path(env, scope))? else {
        return Ok(());
    };
    check_catalog_compatibility_for(env, scope, &manifest, options)
}

/// Check a prepared manifest before rendering. Source edits select a
/// manifest that is not yet on disk.
pub fn check_catalog_compatibility_for(
    env: &Env,
    scope: &Scope,
    manifest: &Manifest,
    options: &PlanOptions,
) -> Result<()> {
    crate::source::check_catalog_compatibility(env, scope, manifest)?;
    let lock = match planning_lock(env, scope, Some(manifest), options)? {
        PlanningLock::Read(lock) => lock,
        // A recovery holds nothing at a recorded commit: it plans over no
        // record, as `plan_apply` does.
        PlanningLock::Version10(_) => Lock {
            version: crate::lock::LOCK_VERSION,
            ..Lock::default()
        },
    };
    desired::hold::held_planning(env, scope, manifest, &lock, options)?;
    Ok(())
}
