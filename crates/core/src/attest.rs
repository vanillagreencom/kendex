//! What `verify` attests about a scope beyond its drift rows: the two
//! bookkeeping files a project commits about itself, and the shared files
//! kendex writes keys in.
//!
//! Every judgement here is the engine's own answer held up against the
//! file on disk. The inventory is held to the write the plan carries for
//! it and named against [`crate::engine::GeneratedPaths::relative`]; the
//! record is held to the serialization [`crate::lock::save`] lays down and
//! to the lock the pass would write; a shared file is held to kendex's own
//! edits applied over the file as a revision held it. Nothing here decides
//! what a render is, where it sits, or which keys are kendex's a second
//! time — a rule of that kind written beside the engine is a copy the next
//! release invalidates.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::apply::Op;
use crate::drift::report::Remedy;
use crate::engine::{EngineReport, Owns, Position, StoodIn};
use crate::env::Env;
use crate::error::Result;
use crate::lock::{BundleRev, LOCK_FILE, Lock, LockEntry, SourceRev};
use crate::model::Scope;

/// Whether the part of a shared file kendex does not own moved between a
/// revision and the working tree.
///
/// `Unchanged` is the one answer that proves a change to that file is
/// confined to kendex's keys: the file as the revision held it, with
/// kendex's edits applied over it, is byte for byte the file on disk. A
/// reader granting anything on a `Keys` position needs this beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Foreign {
    Unchanged,
    Changed,
    /// The comparison could not be made: the revision does not resolve, a
    /// copy could not be read, or an edit could not be applied to it.
    Unknown,
}

/// The shape of the document `kendex verify --json` prints. A reader pins
/// this number: removing or changing an existing field, or changing what
/// a state means, bumps it. Additive optional metadata and new [`State`]
/// values keep it; readers ignore unknown metadata and treat an unknown
/// state as not ok. `clean` describes the run under its options. A clean
/// run can carry `warning`, `notice` or accepted `record-trails` rows.
pub const DOCUMENT_VERSION: u32 = 1;

/// What one verify row concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// As kendex would write it.
    Ok,
    /// Not as kendex would write it; the row's detail says how.
    Failed,
    /// A finding that leaves the run clean unless it was asked to fail on
    /// warnings; the row's detail says what was found.
    Warning,
    /// Declared by the scope and held by no record entry, so nothing was
    /// checked: the positions are where a render would land.
    Unrecorded,
    /// A finding that never fails the run, `--strict` included; the row's
    /// detail names the remedy.
    Notice,
    /// The install record, holding nothing else wrong, trails its sources:
    /// each entry the detail names is the base revision's record entry
    /// unchanged, and its render on disk is already what its source
    /// renders now, so its source and rendered hashes alone are behind.
    /// Only a run with a base record reaches it. The row fails verification
    /// by default and passes with `--allow-record-trails`.
    RecordTrails,
}

impl State {
    /// `Ok` for a row that found no problem, `Failed` for one that did.
    pub fn of(ok: bool) -> State {
        match ok {
            true => State::Ok,
            false => State::Failed,
        }
    }
}

/// One position a verify row occupies, spelled relative to the scope's
/// root where it sits under it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub path: String,
    pub owns: crate::engine::Owns,
    /// For a `keys` position and only with a base revision: whether the
    /// rest of the file is as that revision held it. A reader granting
    /// anything on a `keys` position needs `unchanged` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign: Option<Foreign>,
}

/// A recorded installation's source identity, independent of whether its
/// source bytes can currently be read or its rendered content compares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// The recorded source alias, or a reserved source such as `in-place`,
    /// `local` or `builtin`.
    pub name: String,
    /// The recorded durable repository identity: a repository reference,
    /// portable path identity or reserved source identity, not a resolved
    /// machine checkout path.
    pub repo: String,
}

impl Source {
    /// Project the exact readable recorded entry; synthesized fallback
    /// entries are not recorded provenance and must not be passed here.
    pub fn recorded(entry: &LockEntry) -> Source {
        Source {
            name: entry.source.clone(),
            repo: entry.source_repo.clone(),
        }
    }
}

/// One record of `kendex verify --json`: what the verb's human row
/// decided, with the positions the engine resolved. `kind` is the item
/// kind's name, or `shim`, `record`, `inventory`, `adopted-workflow`,
/// `tracked-output`, `bot-instructions` or `bundle`, none of which names an item kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    #[serde(flatten)]
    pub scope: Scope,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<crate::model::HarnessId>,
    /// Present only for an installation from a readable record, including
    /// when its source bytes are unavailable. Absent for synthesized
    /// fallback entries, unrecorded declarations and non-item rows:
    /// unavailable or inapplicable, never proof of local origin. This
    /// metadata grants no ownership or authority over an in-place tree.
    /// Older version-1 documents may omit it; readers ignore unknown metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// An action for this row's scope. A base-record failure has none:
    /// refreshing the checked scope cannot change a committed revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<Remedy>,
    pub positions: Vec<Placed>,
}

/// A commit of a repository source the record trails: one the record
/// names for the source, or one a held pass read a package at, beside
/// the commit the source resolves to now. Every render read at the
/// recorded commit is behind the source by the commits between the two.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stale {
    #[serde(flatten)]
    pub scope: Scope,
    pub source: String,
    pub recorded: String,
    pub resolved: String,
}

/// The whole document: the rows, the closing counts, whether the run
/// closed clean, which is its exit status as a field, the source commits
/// the record trails, and what the base revision's record owned whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub version: u32,
    pub clean: bool,
    pub checked: usize,
    pub failed: usize,
    pub rows: Vec<Row>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<Stale>,
    /// With a base revision and the project scope only: [`owned_at`] that
    /// revision, each position spelled as a row's are and carrying no
    /// `foreign`. Absent is unknown, never none: no base was named, the
    /// scope is global, the revision does not resolve or holds no record
    /// this build reads, git cannot be run, or a recorded path is not
    /// under the project root. A reader granting a deletion on it needs the
    /// path here, as a `file` or under a `tree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_owned: Option<Vec<Placed>>,
}

impl Document {
    pub fn new(
        clean: bool,
        checked: usize,
        failed: usize,
        rows: Vec<Row>,
        stale: Vec<Stale>,
        base_owned: Option<Vec<Placed>>,
    ) -> Document {
        Document {
            version: DOCUMENT_VERSION,
            clean,
            checked,
            failed,
            rows,
            stale,
            base_owned,
        }
    }
}

/// What a verify pass renders each recorded package at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// The revision each declaration resolves to now.
    Current,
    /// The commit the record names, for each declaration with no revision
    /// of its own that the record can place, Pi extensions included; the
    /// rest resolve as [`Reading::Current`] reads them. [`record`] holds
    /// each such commit to the history of the one its source resolves to
    /// now and, given a base record, to not being older than the commit
    /// that record names.
    Recorded,
}

impl Reading {
    /// The plan this reading renders through: under `Recorded`, the
    /// single-package hold naming no package, which holds every follower.
    /// Either judges the hook pins, which verify names, and is never
    /// applied: verify only reads the plan.
    pub fn plan_options(self) -> crate::engine::PlanOptions {
        let options = match self {
            Reading::Current => crate::engine::PlanOptions::current(),
            Reading::Recorded => crate::engine::PlanOptions::at_record(),
        };
        crate::engine::PlanOptions {
            judge_pins: true,
            never_applied: true,
            ..options
        }
    }
}

/// Each source commit the record trails, once per source and commit: a
/// source's recorded commit and every commit a held pass read a
/// package at, where the source resolves elsewhere now. A source
/// recorded for another repository or revision is not stale but a
/// different declaration, which [`record`] names.
pub fn stale(scope: &Scope, lock: &Lock, report: &EngineReport) -> Vec<Stale> {
    let planned = &report.record.sources;
    let recorded = lock.sources.iter().filter_map(|(name, recorded)| {
        let now = planned.get(name)?;
        recorded
            .written_for(&now.repo, now.rev.as_deref())
            .then(|| (name.clone(), recorded.commit.clone()))
    });
    let held = report
        .held
        .iter()
        .map(|pin| (pin.source.clone(), pin.commit.clone()));
    recorded
        .chain(held)
        .collect::<BTreeSet<(String, String)>>()
        .into_iter()
        .filter_map(|(source, commit)| {
            let now = planned.get(&source)?;
            (now.commit != commit).then(|| Stale {
                scope: scope.clone(),
                source,
                recorded: commit,
                resolved: now.commit.clone(),
            })
        })
        .collect()
}

/// The oldest commit a held pass may read a package at: the one the
/// record at the base revision names for it.
#[derive(Debug, Clone)]
pub enum Floor {
    /// No base revision was named, or it held no record: nothing bounds
    /// how far back a held commit reaches but the source's history.
    Open,
    /// The record the base revision held.
    Record(Lock),
    /// The base revision does not resolve, or its record is one this
    /// build cannot read: every held commit is refused rather than
    /// passed unbounded.
    Unreadable,
}

/// The floor the record at `rev` of the project at `root` sets.
pub fn floor_at(root: &Path, rev: &str) -> Floor {
    let base = Base { root, rev };
    match base.resolves().then(|| base.record()).flatten() {
        Some(BaseRecord::Held(lock)) => Floor::Record(lock),
        Some(BaseRecord::Absent) => Floor::Open,
        None => Floor::Unreadable,
    }
}

/// One bookkeeping file's standing: where it sits, and everything found
/// wrong with it. A file exactly as kendex writes it has empty `problems`
/// and `trails`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub path: PathBuf,
    pub problems: Vec<String>,
    /// The record's entries, by key, whose hashes alone trail their
    /// sources. With no other problems the record row is [`State::RecordTrails`].
    /// Empty for every other file.
    pub trails: Vec<String>,
    pub remedy: Option<Remedy>,
}

/// A failed comparison and its recovery action, where one applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub detail: String,
    pub remedy: Option<Remedy>,
}

impl From<String> for Problem {
    fn from(detail: String) -> Self {
        Self {
            detail,
            remedy: None,
        }
    }
}

/// The committed inventory held to what this pass renders, or `None`
/// where the scope keeps none: a global scope, or a project the engine
/// has planned no inventory for and that has none.
///
/// The judge is the write the plan carries: the engine plans one exactly
/// where the file is not the document it would lay down, and that
/// decision is not made a second time here. The names are for the reader:
/// each path the file de-lists while the engine still renders it, and each
/// it lists that the engine does not, said as such.
pub fn inventory(scope: &Scope, report: &EngineReport) -> Result<Option<Standing>> {
    let Scope::Project { root } = scope else {
        return Ok(None);
    };
    let path = root.join(crate::engine::generated_paths::INVENTORY);
    let planned = report.plan.ops.iter().any(
        |planned| matches!(&planned.op, Op::WriteFile { path: written, .. } if *written == path),
    );
    let Some(text) = crate::fs::read_if_exists(&path)? else {
        return Ok(planned.then(|| Standing {
            path,
            problems: vec!["not written yet".to_owned()],
            trails: Vec::new(),
            remedy: None,
        }));
    };
    let mut problems = Vec::new();
    match crate::engine::generated_paths::inventory_paths(text.as_bytes()) {
        Ok(committed) => {
            let expected = report.generated.relative(root);
            problems.extend(
                expected
                    .difference(&committed)
                    .map(|path| format!("de-lists {path}, which this pass renders")),
            );
            problems.extend(
                committed
                    .difference(&expected)
                    .map(|path| format!("lists {path}, which this pass does not render")),
            );
        }
        Err(error) => problems.push(format!("not a JSON list of paths: {error}")),
    }
    if planned && problems.is_empty() {
        problems.push("not laid out as kendex writes it".to_owned());
    }
    Ok(Some(Standing {
        path,
        problems,
        trails: Vec::new(),
        remedy: None,
    }))
}

/// Adoption copies held byte for byte to the declared package's templates.
/// These positions are verified but never rewritten by the apply plan.
pub fn adopted_workflows(report: &EngineReport) -> Vec<Standing> {
    report
        .generated
        .adopted
        .iter()
        .map(|(path, workflow)| Standing {
            path: path.clone(),
            problems: workflow.problems.clone(),
            trails: Vec::new(),
            remedy: None,
        })
        .collect()
}

/// The committed record held to what this pass would record, or `None`
/// where the scope has no record file at all — that absence is the
/// caller's own refusal, said where the record was looked for.
///
/// Each reading is the engine's. Failed scope settings comparisons refuse
/// the record's proof even when its ownership stays unchanged.
/// The bytes are the serialization the
/// record writer lays down for the parsed record, so a hand-written key,
/// a hand-laid layout or a field this build does not carry is a
/// difference. A source or set served from the record's own commit is
/// named, because everything rendered from it was measured against a
/// commit the record chose; so is one the pass resolved nothing for,
/// because its entry was carried forward unread and a comparison with the
/// record would be the record against itself. Each entry the pass also
/// records is compared with the entry it would write, this machine's half
/// aside, in the record the pass computed whether or not its plan writes
/// one; an entry that is the base record's own and differs only in the
/// hashes of a render already in sync is listed in `trails` instead
/// ([`State::RecordTrails`]). The sources and sets are compared both
/// ways: one recorded that the pass records nothing for (undeclared,
/// disabled, or read from a path), and one the pass would record that the
/// record does not carry, are each named, so a provenance entry deleted
/// by hand fails the row as a planted one does. A keyed shim on one side only is named the same
/// way: one the pass keeps that the record lacks, as a build predating the
/// field leaves the record, and one the record carries that the pass no
/// longer keeps, whether its retirement still plans an edit or has
/// nothing left to take. Each recorded commit
/// — an entry's source commit, a source's, a set's — must be the one the
/// declaration resolves to or on that commit's history in the mirror: an
/// honest record is behind a moving branch and stays honest, and a commit
/// the mirror never held is one no resolution produced. A mirror that
/// cannot answer for a commit is named as such, so the reader fetches it
/// rather than searching the record for an edit nobody made. Each commit
/// a held pass read a package at renders by construction as the
/// record says, so it is held instead to the history of the commit its
/// source resolves to now, and to `floor`.
pub fn record(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
    report: &EngineReport,
    floor: &Floor,
) -> Result<Option<Standing>> {
    let path = crate::lock::lock_path(env, scope);
    let Some(text) = crate::fs::read_if_exists(&path)? else {
        return Ok(None);
    };
    let mut problems = Vec::new();
    let refresh = Some(Remedy::Refresh {
        global: matches!(scope, Scope::Global),
    });
    problems.extend(
        report
            .scope_errors
            .iter()
            .map(|error| Problem::from(error.to_string())),
    );
    if text != crate::lock::committed_text(&path, lock)? {
        problems.push("not laid out as kendex writes it".to_owned().into());
    }
    let stood_in = (report
        .stood_in
        .sources
        .iter()
        .map(|(name, why)| ("source", name, why)))
    .chain(
        report
            .stood_in
            .sets
            .iter()
            .map(|(name, why)| ("set", name, why)),
    );
    for (subject, name, why) in stood_in {
        problems.push((match why {
            StoodIn::RecordedCommit => format!(
                "{subject} {name}: the mirror cannot serve the declared revision, and the recorded commit stood in"
            ),
            StoodIn::Unserved => format!(
                "{subject} {name}: the mirror cannot serve the declared revision, so nothing holds the record to it — fetch it with kendex source refresh"
            ),
        }).into());
    }
    let planned = &report.record;
    let trails = entry_problems(env, lock, report, floor, refresh.clone(), &mut problems);
    for (name, recorded) in &lock.sources {
        problems.extend(source_problem(
            env,
            name,
            recorded,
            planned.sources.get(name),
            refresh.clone(),
        ));
    }
    for name in planned.sources.keys() {
        if !lock.sources.contains_key(name) {
            problems
                .push(format!("source {name}: declared, and the record does not carry it").into());
        }
    }
    for (name, recorded) in &lock.bundles {
        problems.extend(bundle_problem(
            env,
            name,
            recorded,
            planned.bundles.get(name),
            refresh.clone(),
        ));
    }
    for pin in &report.held {
        problems.extend(held_problem(
            env,
            pin,
            planned.sources.get(&pin.source),
            floor,
            refresh.clone(),
        ));
    }
    for name in planned.bundles.keys() {
        if !lock.bundles.contains_key(name) {
            problems.push(format!("set {name}: declared, and the record does not carry it").into());
        }
    }
    for shim in planned.shims.symmetric_difference(&lock.shims) {
        let held = if lock.shims.contains(shim) {
            "recorded, and this pass does not keep it"
        } else {
            "kept, and the record does not carry it"
        };
        problems.push(format!("shim {}: {held}", shim.spelled()).into());
    }
    if planned.claude_project_default != lock.claude_project_default {
        problems.push(
            "claudeProjectDefault: ownership is not what this pass records"
                .to_owned()
                .into(),
        );
    }
    Ok(Some(Standing {
        path,
        remedy: record_remedy(&problems, &trails, refresh),
        problems: problems.into_iter().map(|problem| problem.detail).collect(),
        trails,
    }))
}

/// The record row's action: the first problem's that has one, else a
/// refresh where entries trail, since the record is still not current.
fn record_remedy(
    problems: &[Problem],
    trails: &[String],
    refresh: Option<Remedy>,
) -> Option<Remedy> {
    match problems.iter().find_map(|problem| problem.remedy.clone()) {
        Some(remedy) => Some(remedy),
        None => trails.first().and(refresh),
    }
}

/// Each recorded entry's problems, into `problems`, and the keys of the
/// entries whose hashes alone trail their sources ([`trails`]), which
/// fail on nothing else. A source commit is held to history either way.
fn entry_problems(
    env: &Env,
    lock: &Lock,
    report: &EngineReport,
    floor: &Floor,
    refresh: Option<Remedy>,
    problems: &mut Vec<Problem>,
) -> Vec<String> {
    let mut trailing = Vec::new();
    for (key, entry) in &lock.entries {
        // The key is what every reader looks an entry up by, and the
        // fields are what the entry says of itself; an entry the plan
        // copies from the record by kind and name carries an edited
        // harness through under its unchanged key, so the two are held
        // to each other before the plan is asked.
        if *key != crate::lock::entry_key(entry.kind, &entry.name, entry.harness) {
            problems.push(format!("{key}: not the entry it names").into());
            continue;
        }
        let Some(would_record) = report.record.entries.get(key) else {
            continue;
        };
        if trails(report, floor, key, entry, would_record) {
            trailing.push(key.clone());
        } else if let Some(field) = differs(entry, would_record) {
            problems.push(Problem {
                detail: format!("{key}: {field} is not what this pass records"),
                remedy: if matches!(field, "sourceHash" | "renderedHash") {
                    refresh.clone()
                } else {
                    None
                },
            });
        }
        problems.extend(entry_commit_problem(
            env,
            key,
            entry,
            would_record,
            refresh.clone(),
        ));
    }
    trailing
}

/// Whether `recorded` trails its source and nothing else: the plan found
/// its render in sync ([`EngineReport::record_trails`]), the base
/// revision's record holds this same entry, so the branch did not write
/// it, and with the source and rendered hashes taken from the entry the
/// pass would record, [`differs`] finds nothing. A hash the branch planted
/// is not the base's, and any other field keeps its own failure.
fn trails(
    report: &EngineReport,
    floor: &Floor,
    key: &str,
    recorded: &LockEntry,
    would_record: &LockEntry,
) -> bool {
    let Floor::Record(base) = floor else {
        return false;
    };
    let hashes_aside = LockEntry {
        source_hash: would_record.source_hash.clone(),
        rendered_hash: would_record.rendered_hash.clone(),
        ..recorded.clone()
    };
    report.record_trails.contains(key)
        && base.entries.get(key) == Some(recorded)
        && differs(&hashes_aside, would_record).is_none()
}

/// The first field on which a recorded entry is not the one the pass
/// would record, named as the record spells it. Every field is
/// destructured so one added to the entry has to be placed here: in the
/// comparison, or beside those left out. The kind, name and harness are
/// the key, which [`record`] holds the entry to before it comes here, and
/// the planned entry under the same key spells them the same way. The
/// source commit is judged by history rather than equality, in
/// [`entry_commit_problem`], because a source's branch moves under an
/// honest record. This machine's half is never in the committed record.
fn differs(recorded: &LockEntry, would_record: &LockEntry) -> Option<&'static str> {
    let LockEntry {
        name: _,
        kind: _,
        harness: _,
        source,
        source_repo,
        source_hash,
        source_commit: _,
        selector: _,
        rendered_hash,
        enabled,
        upstream_skills,
        emitted,
        registration,
        output_style,
        reasons,
        requirer_provenance,
        machine: _,
    } = recorded;
    [
        ("source", *source != would_record.source),
        (
            "requirerProvenance",
            requirer_provenance.is_some()
                && *requirer_provenance != would_record.requirer_provenance,
        ),
        ("sourceRepo", *source_repo != would_record.source_repo),
        ("sourceHash", *source_hash != would_record.source_hash),
        ("renderedHash", *rendered_hash != would_record.rendered_hash),
        ("enabled", *enabled != would_record.enabled),
        (
            "upstreamSkills",
            *upstream_skills != would_record.upstream_skills,
        ),
        // Older agent, command and hook records lack this optional
        // inventory. Apply records it without changing the rendered bytes.
        // Present inventories must still match, including skill layouts.
        (
            "emitted",
            *emitted != would_record.emitted
                && (emitted.is_some()
                    || !matches!(
                        recorded.kind,
                        crate::model::ItemKind::Agent
                            | crate::model::ItemKind::Command
                            | crate::model::ItemKind::Hook
                    )),
        ),
        ("registration", *registration != would_record.registration),
        ("outputStyle", *output_style != would_record.output_style),
        ("reasons", *reasons != would_record.reasons),
    ]
    .into_iter()
    .find_map(|(field, moved)| moved.then_some(field))
}

/// The recorded entry's source commit held to the one the pass resolved:
/// equal, or on its history in the mirror of the repository the pass
/// rendered the entry from, which the entry it would write names as its
/// `sourceRepo` — the same provenance the source's own revision carries,
/// so no lookup by source name stands between the entry and its mirror.
/// A commit on one side only is a field this pass does not record, or
/// one it records that the entry lacks, and is named as the record spells
/// it.
fn entry_commit_problem(
    env: &Env,
    key: &str,
    recorded: &LockEntry,
    would_record: &LockEntry,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    let (recorded_commit, resolved) = match (&recorded.source_commit, &would_record.source_commit) {
        (None, None) => return None,
        (Some(recorded), Some(resolved)) if recorded == resolved => return None,
        (Some(recorded), Some(resolved)) => (recorded, resolved),
        (None, Some(_)) | (Some(_), None) => {
            return Some(format!("{key}: sourceCommit is not what this pass records").into());
        }
    };
    history_problem(
        env,
        &would_record.source_repo,
        recorded_commit,
        resolved,
        &format!("{key}: sourceCommit {recorded_commit}"),
        OFF_HISTORY,
        refresh,
    )
}

fn source_problem(
    env: &Env,
    name: &str,
    recorded: &SourceRev,
    declared: Option<&SourceRev>,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    let Some(declared) = declared else {
        return Some(format!(
            "source {name}: recorded, and the manifest declares no enabled repository source by that name"
        ).into());
    };
    if !recorded.written_for(&declared.repo, declared.rev.as_deref()) {
        return Some(
            format!(
                "source {name}: recorded for {} at {}, declared as {} at {}",
                recorded.repo,
                selector(recorded.rev.as_deref()),
                declared.repo,
                selector(declared.rev.as_deref()),
            )
            .into(),
        );
    }
    history_problem(
        env,
        &declared.repo,
        &recorded.commit,
        &declared.commit,
        &format!("source {name}: commit {}", recorded.commit),
        OFF_HISTORY,
        refresh,
    )
}

fn bundle_problem(
    env: &Env,
    name: &str,
    recorded: &BundleRev,
    declared: Option<&BundleRev>,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    let Some(declared) = declared else {
        return Some(format!(
            "set {name}: recorded, and the manifest declares no such set from an enabled repository source"
        ).into());
    };
    if recorded.source != declared.source || recorded.source_repo != declared.source_repo {
        return Some(
            format!(
                "set {name}: recorded from {} ({}), declared from {} ({})",
                recorded.source, recorded.source_repo, declared.source, declared.source_repo
            )
            .into(),
        );
    }
    history_problem(
        env,
        &declared.source_repo,
        &recorded.commit,
        &declared.commit,
        &format!("set {name}: commit {}", recorded.commit),
        OFF_HISTORY,
        refresh,
    )
}

/// A commit a held pass read a package at, held from above to the
/// history of the commit its source resolves to now, since the mirror
/// fetches every ref the remote serves, and from below to the commit the
/// base record names for the same package, since the head's record
/// is the change's own to write. A source this pass resolved nothing for
/// leaves nothing to hold the commit to, which is named rather than
/// passed.
fn held_problem(
    env: &Env,
    pin: &crate::engine::HeldPin,
    source: Option<&SourceRev>,
    floor: &Floor,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    let subject = format!("{}: held at {}", pin.held, pin.commit);
    let Some(source) = source else {
        return Some(
            format!("{subject}: its source resolved to nothing this pass could hold the commit to")
                .into(),
        );
    };
    if let Some(problem) = history_problem(
        env,
        &source.repo,
        &pin.commit,
        &source.commit,
        &subject,
        OFF_HISTORY,
        refresh,
    ) {
        return Some(problem);
    }
    let base = match floor {
        Floor::Open => return None,
        Floor::Unreadable => {
            return Some(format!(
                "{subject}: the base revision's record cannot be read, so nothing bounds how far back it reaches"
            ).into());
        }
        Floor::Record(base) => pin.recorded_in(base)?,
    };
    history_problem(
        env,
        &pin.repo,
        &base,
        &pin.commit,
        &format!("{subject}: the base revision's record names {base}, which"),
        "is not on its history",
        None,
    )
}

/// What [`history_problem`] says of a recorded commit off the history of
/// the revision a declaration resolves to.
const OFF_HISTORY: &str = "is not on the declared revision's history";

/// The recovery line for a recorded remote commit absent from its mirror.
/// Offline verification cannot distinguish an old mirror from a false record.
pub fn missing_commit_problem(
    env: &Env,
    repo: &str,
    commit: &str,
    subject: &str,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    let key = crate::remote::cache_key(env, repo);
    let mirror = crate::remote::store::mirror_dir(env, &key);
    (!crate::remote::store::has_commit(&mirror, commit))
        .then(|| unplaced_commit(repo, subject, refresh))
}

fn unplaced_commit(repo: &str, subject: &str, refresh: Option<Remedy>) -> Problem {
    Problem {
        detail: format!(
            "{subject} cannot be placed: the mirror of {repo} does not hold it; verb=source operation=refresh; if still missing after refresh, the record names a commit the source never held"
        ),
        remedy: refresh,
    }
}

fn selector(rev: Option<&str>) -> &str {
    rev.unwrap_or("the source's own revision")
}

/// The sentence that fails a recorded commit, after `subject` names it:
/// one that is no commit pin, one off the newer commit's history, said
/// as `off_history`, or one the mirror cannot place. Equal commits are answered without a
/// git call, which is also the only answer a path source ever needs; the
/// rest is the mirror this declaration fetches into, asked through
/// [`crate::remote::store::is_ancestor`]. Only a pin is asked about: git
/// reads any revision expression the record could be edited to hold,
/// and `HEAD` names the declared tip itself, so the ancestry answer for
/// a value that is not a pin would vouch for the edit.
fn history_problem(
    env: &Env,
    repo: &str,
    recorded: &str,
    resolved: &str,
    subject: &str,
    off_history: &str,
    refresh: Option<Remedy>,
) -> Option<Problem> {
    if recorded == resolved {
        return None;
    }
    if !crate::remote::store::is_pin(recorded) {
        return Some(format!("{subject} is not a commit pin").into());
    }
    let key = crate::remote::cache_key(env, repo);
    let mirror = crate::remote::store::mirror_dir(env, &key);
    match crate::remote::store::is_ancestor(&mirror, recorded, resolved) {
        Some(true) => None,
        Some(false) => Some(format!("{subject} {off_history}").into()),
        None => Some(
            missing_commit_problem(env, repo, recorded, subject, refresh.clone())
                .unwrap_or_else(|| unplaced_commit(repo, subject, refresh)),
        ),
    }
}

/// For each shared file this pass writes keys in, whether the rest of that
/// file is as revision `rev` of the project held it.
///
/// The file as the revision held it — nothing, where it had none — with
/// every edit this pass plans for it applied in turn, is compared byte for
/// byte with the file on disk. Equal, every difference between the two
/// copies is one of kendex's edits. The edits are the writer's own
/// sequence, [`crate::engine::edit_sequence`] read against the record and
/// the files as the revision held them, registration by registration in
/// the order the pass walks them and the shims after, so a file two
/// registrations write is judged once, with both, its keys come out the
/// way round the writer put them, and an entry the writer moved since is
/// retired first as the writer retired it. After them come the removals
/// the writer plans after every write: for each entry the revision's
/// record holds and this pass's record does not, the edits
/// [`crate::engine::owned::installed`] names for taking it back out, in
/// record key order, so a hook, server or plugin dropped since leaves the
/// file the way the writer left it. A removal lands only where this pass has
/// a registration or keyed shim position, or [`crate::engine::generated_paths::scope_positions`]
/// names a scope-owned settings path at either endpoint. The scope default
/// transition follows those removals, using the base record's ownership and
/// the proposed lock through the planner's shared decision. The writer's
/// [`crate::engine::config_edits::ConfigEditPlan::compose`] then orders and
/// transforms those edits against the base text, including ownership release
/// for a value the person changed or deleted before that revision. Replay
/// discards its record changes and consumes
/// [`crate::configedit::ConfigEdit::removes_empty_document`] after composition,
/// so a document the writer retires compares as absent. An unchanged empty
/// document keeps its original presence. The comparison includes each
/// registration's edit targets, each keyed
/// instruction shim and the scope positions from
/// [`crate::engine::generated_paths::scope_positions`]. Scope ownership at
/// either endpoint includes its file, so an unchanged default's removal
/// can still be compared after ownership leaves. A revision that does not
/// resolve, whose record this build
/// cannot read, or holding an entry whose removal cannot be named,
/// answers `Unknown` for every file rather than reading an absent copy as
/// an empty one, a moved entry as never moved, or a dropped one as kept.
pub fn foreign_since(
    env: &Env,
    root: &Path,
    rev: &str,
    report: &EngineReport,
) -> BTreeMap<PathBuf, Foreign> {
    let base = Base { root, rev };
    let record = base.resolves().then(|| base.record()).flatten();
    let previous = |key: &str| match &record {
        Some(BaseRecord::Held(lock)) => lock
            .entries
            .get(key)
            .and_then(|entry| entry.registration.as_ref()),
        Some(BaseRecord::Absent) | None => None,
    };
    let document = |path: &Path| match record.is_some().then(|| base.copy(path)) {
        Some(BaseCopy::Held(text)) => Some(text),
        Some(BaseCopy::Absent | BaseCopy::Unreadable) | None => None,
    };
    let mut by_file: BTreeMap<PathBuf, Vec<crate::configedit::ConfigEdit>> = BTreeMap::new();
    for (key, edits) in &report.registrations {
        for (path, edit) in crate::engine::edit_sequence(edits, previous(key), &document) {
            by_file.entry(path).or_default().push(edit);
        }
    }
    for shim in &report.instruction_shims {
        if let Some(edit) = shim.edit() {
            by_file.entry(shim.path.clone()).or_default().push(edit);
        }
    }
    for position in report.scope_positions.iter().cloned().chain(match &record {
        Some(BaseRecord::Held(lock)) => {
            crate::engine::generated_paths::scope_positions(env, &report.plan.scope, lock)
        }
        Some(BaseRecord::Absent) | None => Vec::new(),
    }) {
        by_file.entry(position.path).or_default();
    }
    // `None` where `record` is, and where a dropped entry's removal cannot
    // be named: either way no file here is judged.
    let removals = record
        .as_ref()
        .and_then(|record| dropped_removals(env, record, report));
    for (path, edit) in removals.iter().flatten() {
        if let Some(edits) = by_file.get_mut(path) {
            edits.push(edit.clone());
        }
    }
    let ownership = match &record {
        Some(BaseRecord::Held(lock)) => lock.claude_project_default,
        Some(BaseRecord::Absent) | None => None,
    };
    let mut replay_record = report.record.clone();
    replay_record.claude_project_default = ownership;
    if let Some((path, edit)) = crate::engine::claude_project_default_edit(
        env,
        &report.plan.scope,
        ownership,
        &report.record,
    ) && let Some(edits) = by_file.get_mut(&path)
    {
        edits.push(edit);
    }
    by_file
        .into_iter()
        .map(|(path, mut edits)| {
            let standing = removals
                .is_some()
                .then(|| foreign_of(&base, &path, &mut edits, &mut replay_record))
                .flatten()
                .unwrap_or(Foreign::Unknown);
            (path, standing)
        })
        .collect()
}

/// Every whole file and tree the record at revision `rev` of the project
/// at `root` names in its entries' `emitted` paths, once each, with what
/// the revision holds there: a blob, which is a file or a link, as `File`
/// and a tree as `Tree`. A recorded path the revision holds nothing at,
/// or holds a submodule at, is left out. Shared files kendex writes keys
/// in are never on the record's `emitted` paths, so none is here, and an
/// entry recorded before those paths were kept contributes nothing.
///
/// `None` where the revision does not resolve, holds no record, or holds
/// one this build cannot read, where git cannot be run, or where a
/// recorded path is not under `root`. Git's `cat-file` exits non-zero
/// alike for a path the revision does not hold and for an object it
/// cannot read, so either leaves that path out of the list: a caller
/// granting on it only ever under-grants.
pub fn owned_at(root: &Path, rev: &str) -> Option<Vec<Position>> {
    let base = Base { root, rev };
    let lock = match base.resolves().then(|| base.record()).flatten()? {
        BaseRecord::Held(lock) => lock,
        BaseRecord::Absent => return None,
    };
    let recorded: BTreeSet<&PathBuf> = lock
        .entries
        .values()
        .filter_map(|entry| entry.emitted.as_ref())
        .flat_map(|emitted| &emitted.paths)
        .collect();
    let mut owned = Vec::new();
    for path in recorded {
        match base.object(path) {
            BaseObject::Whole(owns) => owned.push(Position {
                path: path.clone(),
                owns,
            }),
            BaseObject::Other => {}
            BaseObject::Unreadable => return None,
        }
    }
    Some(owned)
}

/// The edits that take out every entry `record` holds and the pass's own
/// record does not, the writer's removal of each read off the one place
/// that names it. `None` where one of them cannot be named: the file it
/// edits is then unknown, and so is every file it might be.
fn dropped_removals(
    env: &Env,
    record: &BaseRecord,
    report: &EngineReport,
) -> Option<Vec<(PathBuf, crate::configedit::ConfigEdit)>> {
    let lock = match record {
        BaseRecord::Held(lock) => lock,
        BaseRecord::Absent => return Some(Vec::new()),
    };
    let mut removals = Vec::new();
    for (key, entry) in &lock.entries {
        if report.record.entries.contains_key(key) {
            continue;
        }
        removals.extend(
            crate::engine::owned::installed(env, &report.plan.scope, entry)
                .edits
                .ok()?,
        );
    }
    Some(removals)
}

/// The project as one revision held it, read through git for the replay.
struct Base<'a> {
    root: &'a Path,
    rev: &'a str,
}

/// One file as the revision held it.
enum BaseCopy {
    Held(String),
    /// The revision had no such file.
    Absent,
    /// Git could not answer, or the bytes are not text.
    Unreadable,
}

/// What one path names in the revision's tree.
enum BaseObject {
    /// A file or a link, as `File`, or a directory, as `Tree`.
    Whole(Owns),
    /// Nothing, or a submodule's commit, which no record entry wrote.
    Other,
    /// The path is not under the root, or git could not be run.
    Unreadable,
}

/// The record as the revision held it, which names what each registration
/// was written under then. Read as the head's record is read, so a record
/// another lock version wrote is one this build cannot read here too: a
/// field the other shape lacks is a wrong answer rather than a missing
/// one, and a replay over it would vouch for files it never judged.
enum BaseRecord {
    Held(Lock),
    /// The revision had no record: nothing of kendex's was there to move.
    Absent,
}

impl Base<'_> {
    fn resolves(&self) -> bool {
        matches!(
            crate::commit_offer::git::read(
                self.root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{}^{{commit}}", self.rev)
                ]
            ),
            Ok(Some(_))
        )
    }

    fn copy(&self, path: &Path) -> BaseCopy {
        let Ok(relative) = path.strip_prefix(self.root) else {
            return BaseCopy::Unreadable;
        };
        let spec = format!("{}:./{}", self.rev, crate::paths::slashed(relative));
        match crate::commit_offer::git::read(self.root, &["show", &spec]) {
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => BaseCopy::Held(text),
                Err(_) => BaseCopy::Unreadable,
            },
            Ok(None) => BaseCopy::Absent,
            Err(_) => BaseCopy::Unreadable,
        }
    }

    /// The object type the revision spec [`Base::copy`] reads names, which
    /// is exact where a pathspec would match patterns. A non-zero exit is
    /// read as nothing there, as `copy` reads one: a caller granting on a
    /// whole position only ever under-grants from it.
    fn object(&self, path: &Path) -> BaseObject {
        let Ok(relative) = path.strip_prefix(self.root) else {
            return BaseObject::Unreadable;
        };
        let spec = format!("{}:./{}", self.rev, crate::paths::slashed(relative));
        match crate::commit_offer::git::read(self.root, &["cat-file", "-t", &spec]) {
            Ok(Some(kind)) => match String::from_utf8_lossy(&kind).trim_end() {
                "blob" => BaseObject::Whole(Owns::File),
                "tree" => BaseObject::Whole(Owns::Tree),
                _ => BaseObject::Other,
            },
            Ok(None) => BaseObject::Other,
            Err(_) => BaseObject::Unreadable,
        }
    }

    /// `None` where the record is there and this build cannot read it.
    fn record(&self) -> Option<BaseRecord> {
        let path = self.root.join(LOCK_FILE);
        match self.copy(&path) {
            BaseCopy::Held(text) => crate::lock::parse_text(&path, &text)
                .ok()
                .map(BaseRecord::Held),
            BaseCopy::Absent => Some(BaseRecord::Absent),
            BaseCopy::Unreadable => None,
        }
    }
}

fn foreign_of(
    base: &Base,
    path: &Path,
    edits: &mut [crate::configedit::ConfigEdit],
    record: &mut Lock,
) -> Option<Foreign> {
    let found = match base.copy(path) {
        BaseCopy::Held(text) => Some(text),
        BaseCopy::Absent => None,
        BaseCopy::Unreadable => return None,
    };
    let text = found.as_deref().unwrap_or_default();
    let head = crate::fs::read_if_exists(path).ok()?;
    let applied =
        crate::engine::config_edits::ConfigEditPlan::compose(path, text, edits, record).ok()?;
    let applied =
        if crate::configedit::ConfigEdit::removes_empty_document(edits, found.as_deref(), true)
            .ok()?
        {
            None
        } else if applied == text {
            found
        } else {
            Some(applied)
        };
    Some(match applied == head {
        true => Foreign::Unchanged,
        false => Foreign::Changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Held, HeldPin};
    use crate::test_util::rooted;

    const KEY: &str = "skill:dev:claude";

    /// The entry the record holds for [`KEY`], as a clone carries it.
    fn recorded() -> LockEntry {
        LockEntry {
            requirer_provenance: None,
            registration: None,
            output_style: None,
            name: "dev".into(),
            kind: crate::model::ItemKind::Skill,
            harness: crate::model::HarnessId::Claude,
            source: ".".into(),
            source_repo: ".".into(),
            machine: None,
            source_hash: "source-before".into(),
            source_commit: None,
            selector: None,
            rendered_hash: Some("render-before".into()),
            enabled: true,
            upstream_skills: None,
            emitted: None,
            reasons: BTreeSet::from([crate::lock::Reason::Requested]),
        }
    }

    /// An entry the plan found in sync trails only against a base record
    /// that holds it, and only where its hashes are all that differ from
    /// what the pass records. Each other row keeps a failure on the
    /// record. A render out of sync and a hash the branch planted are the
    /// command's rows, in `crates/cli/tests/verify_at_record.rs`.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn an_entry_trails_only_as_the_base_records_it_with_a_render_in_sync() {
        let tmp = tempfile::tempdir().unwrap();
        let root = rooted(&tmp);
        let env = Env::fake(&root, crate::env::FakeOs::Linux);
        let moved = LockEntry {
            source_hash: "source-after".into(),
            rendered_hash: Some("render-after".into()),
            ..recorded()
        };
        let based = || {
            let mut base = Lock::default();
            base.entries.insert(KEY.into(), recorded());
            Floor::Record(base)
        };
        for (case, would_record, floor, trails) in [
            ("as the base records it", moved.clone(), based(), true),
            ("with no base record", moved.clone(), Floor::Open, false),
            (
                "with an unreadable base record",
                moved.clone(),
                Floor::Unreadable,
                false,
            ),
            (
                "with another field the pass records otherwise",
                LockEntry {
                    enabled: false,
                    ..moved.clone()
                },
                based(),
                false,
            ),
        ] {
            let mut lock = Lock::default();
            lock.entries.insert(KEY.into(), recorded());
            let mut report = EngineReport::observed(
                crate::apply::Plan::landed(Scope::Global, Vec::new()).unwrap(),
            );
            report.record.entries.insert(KEY.into(), would_record);
            report.record_trails.insert(KEY.into());
            let mut problems = Vec::new();
            let found = entry_problems(&env, &lock, &report, &floor, None, &mut problems);
            assert_eq!(found == vec![KEY.to_owned()], trails, "{case}: {found:?}");
            assert_eq!(problems.is_empty(), trails, "{case}: {problems:?}");
        }
    }

    /// The held planner produces head pins and reads their lower bound
    /// from the base record. Only the checked head can be refreshed.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn held_head_and_base_commits_keep_separate_remedies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = rooted(&tmp);
        let env = Env::fake(&root, crate::env::FakeOs::Linux);
        let pin = HeldPin {
            held: Held::Set {
                name: "starter".into(),
            },
            source: "cat".into(),
            repo: "owner/catalog".into(),
            commit: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".into(),
        };
        let mut base = Lock::default();
        base.bundles.insert(
            "starter".into(),
            BundleRev {
                source: pin.source.clone(),
                source_repo: pin.repo.clone(),
                commit: "abcdefabcdefabcdefabcdefabcdefabcdefabcd".into(),
                selector: None,
            },
        );
        for (resolved, floor, refresh, expected) in [
            (
                "abcdefabcdefabcdefabcdefabcdefabcdefabcd",
                Floor::Open,
                Some(Remedy::Refresh { global: false }),
                Some(Remedy::Refresh { global: false }),
            ),
            (
                "abcdefabcdefabcdefabcdefabcdefabcdefabcd",
                Floor::Open,
                Some(Remedy::Refresh { global: true }),
                Some(Remedy::Refresh { global: true }),
            ),
            (
                pin.commit.as_str(),
                Floor::Record(base),
                Some(Remedy::Refresh { global: false }),
                None,
            ),
        ] {
            let source = SourceRev {
                repo: pin.repo.clone(),
                rev: None,
                commit: resolved.into(),
            };
            let problem = held_problem(&env, &pin, Some(&source), &floor, refresh).unwrap();
            assert_eq!(problem.remedy, expected);
        }
    }
}
