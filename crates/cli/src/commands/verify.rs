use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kendex_core::attest::{
    self, Document, Floor, Foreign, Placed, Problem, Reading, Row, Stale, Standing, State,
};
use kendex_core::drift::report::Remedy;
use kendex_core::engine::{
    DeclarationStatus, DriftState, EngineReport, Installation, KeptBundle, Owns, Pin, PlanOptions,
    Position, RowRemedy, ShimStanding, planned_closure_held,
};
use kendex_core::env::Env;
use kendex_core::lock::lock_path;
use kendex_core::manifest::Manifest;
use kendex_core::model::{HarnessId, ItemKind, Scope};
use kendex_core::tracked_output::Held;

use super::engine_common::print_unmanaged;
use super::offers::{Reached, named_project};
use super::{resolve_scopes_at, scope_label};
use crate::scope::ScopeFilter;
use crate::ui::{self, Span, Status, Style};

/// What a warning row does to the run: `--strict` fails it like any other
/// failed row. The one warning today is a declared tracked output the
/// project's repository ignores, a choice the project may make on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warnings {
    /// Said and counted apart; the run stays clean.
    Warn,
    /// Failed and counted with the other failed rows.
    Fail,
}

impl Warnings {
    pub fn strict(strict: bool) -> Warnings {
        match strict {
            true => Warnings::Fail,
            false => Warnings::Warn,
        }
    }
}

/// What the run renders against and what the machine-readable mode asks
/// for: the document, and the revision each shared file's foreign part is
/// compared against.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct Output {
    /// Render each package that follows its source at the commit the install record names, not at the source's revision now; that commit must be on the source's history and, with --base, no older than the base revision's record names. A package with a revision of its own, or whose installations disagree on a commit, resolves as usual. An adopted workflow copy is compared with its template at that recorded commit; without this flag, with its template at the revision the manifest declares now, so a revision bump fails a stale copy before any refresh records it
    #[arg(long)]
    pub at_record: bool,
    /// Also print one JSON document on stdout: every row with its state and the positions it occupies
    #[arg(long)]
    pub json: bool,
    /// A git revision of the project; with --json, each shared file kendex writes keys in under the project scope says whether the rest of it is as that revision held it, and base_owned lists the whole files and trees that revision's install record names
    #[arg(long, requires = "json", value_name = "REV")]
    pub base: Option<String>,
    /// Let a record that only trails renders already in sync pass verification. Requires --json, --base REV, and --at-record. The record-trails row remains in the JSON document for change-scope
    #[arg(long, requires_all = ["base", "at_record"])]
    pub allow_record_trails: bool,
    /// Run this trusted bot-instructions package's checker once to compare whole bot files. DIR must be outside the checked project. The installed package supplies doctrine data only; no installed checker runs under this licence
    #[arg(long, value_name = "DIR")]
    pub bot_instructions_from: Option<PathBuf>,
    /// Run this trusted github-repository-settings checker against the installed doctrine and committed review mode. DIR must be outside the checked project. Also supply --bot-instructions-from when the successor uses its installed standalone sibling
    #[arg(long, value_name = "DIR")]
    pub github_repository_settings_from: Option<PathBuf>,
}

impl Output {
    /// What each recorded package is rendered at: under `--at-record`, a
    /// package that follows its source and that the record can place at
    /// the commit the record names, held to the source's history and, with
    /// `--base`, to no older than the base revision's record.
    fn reading(&self) -> Reading {
        match self.at_record {
            true => Reading::Recorded,
            false => Reading::Current,
        }
    }

    /// How far back a held commit may reach in `scope`: the record
    /// `--base` held, for a project run at the record's commits. The
    /// global scope has no project revision to read one from.
    fn floor(&self, scope: &Scope) -> Floor {
        match (self.reading(), scope, self.base.as_deref()) {
            (Reading::Recorded, Scope::Project { root }, Some(rev)) => attest::floor_at(root, rev),
            (Reading::Recorded, Scope::Global, _)
            | (Reading::Recorded, Scope::Project { .. }, None)
            | (Reading::Current, _, _) => Floor::Open,
        }
    }
}

fn report_record_problem(style: &Style, scope: &Scope, path: &Path, problem: Option<&str>) {
    let detail = problem.map_or_else(
        || format!("no install record at {}", path.display()),
        |problem| format!("install record unreadable: {problem}"),
    );
    ui::stderr(&style.report_row(
        Status::Failed,
        &[Span::Prose(&format!(
            "{}: {detail} — checking what this place lists against its installed files",
            scope_label(scope)
        ))],
        "! ",
    ));
}

/// A scope the run could not check, said and passed over: the refusal's
/// own lines under the scope's headline.
fn scope_refusal(style: &Style, scope: &Scope, error: &(dyn std::error::Error + 'static)) {
    ui::stderr(&style.refusal(&format!("{} not checked: ", scope_label(scope)), error));
}

/// What the record read could not settle, one failed row per warning,
/// each opening on the scope it is about.
fn record_warnings(style: &Style, scope: &Scope, warnings: &[String]) {
    for warning in warnings {
        ui::stderr(&style.report_row(
            Status::Failed,
            &[Span::Prose(&format!("{}: {warning}", scope_label(scope)))],
            "! ",
        ));
    }
}

/// Everything a run gathers across its scopes, and what closes it.
#[derive(Default)]
struct Tally {
    /// The count the closing line opens with: lock entries, nothing else.
    checked: usize,
    failed: usize,
    /// What this run did not check, said once at the end: a count of
    /// installations is only honest beside the content that was never one.
    unmanaged: Vec<kendex_core::engine::DriftRow>,
    /// The sources each scope's record trails, for the document.
    stale: Vec<Stale>,
    /// What each scope declares that its record does not hold. None of it
    /// reaches the count, and a count printed without them covers less
    /// than the scope does.
    gaps: Vec<(Scope, Vec<Gap>)>,
    /// What each scope declares that installs on none of its tools, by the
    /// package's own harnesses line: said once at the end, never a gap.
    left_out: Vec<(Scope, Vec<(ItemKind, String)>)>,
    /// Whether any scope's record was unavailable; the run already said
    /// which scope it was, where it found it.
    recordless: bool,
    /// Instruction shims not in sync, recorded armings the package no
    /// longer stands behind, the two bookkeeping files and adopted
    /// workflow copies: each printed its own row where it was found, and
    /// these are for the exit code and the closing line's other-rows count.
    shims_failed: usize,
    setup_failed: usize,
    bots_failed: usize,
    bookkeeping_failed: usize,
    /// Declared tracked outputs the project ignores under `--strict`, and
    /// projects whose ignore rules git could not be asked about.
    outputs_failed: usize,
    /// Unsupported hook deliveries with no recorded installation.
    deliveries_failed: usize,
    /// Declared sets their catalog no longer offers.
    bundles_failed: usize,
    /// Declared tracked outputs the project ignores, without `--strict`:
    /// counted on the closing line apart from every failure.
    warned: usize,
    rows: Vec<Row>,
}

impl Tally {
    /// Failed rows outside the lock-entry count, including unsupported
    /// hook deliveries with no recorded entry.
    fn beside_failed(&self) -> usize {
        self.shims_failed
            + self.setup_failed
            + self.bots_failed
            + self.bookkeeping_failed
            + self.outputs_failed
            + self.deliveries_failed
            + self.bundles_failed
    }

    fn clean(&self) -> bool {
        !(self.failed > 0
            || self.shims_failed > 0
            || self.setup_failed > 0
            || self.bots_failed > 0
            || self.bookkeeping_failed > 0
            || self.outputs_failed > 0
            || self.deliveries_failed > 0
            || self.bundles_failed > 0
            || self.recordless
            || !self.gaps.is_empty())
    }
}

/// Drift check over lock entries; non-zero exit on any failing row.
/// Consuming repos use this exit status in shell pipelines.
///
/// The checked count covers lock entries only. Failures outside those
/// entries have their own rows and closing count. An unsupported hook
/// delivery fails even without a recorded entry, under the contract in
/// docs/architecture/engine.md. Intentional harness exclusions and advisory
/// copies are not failed deliveries. A declared hook's `harnesses` pin
/// deciding a tool against the hook's own reading is a notice row, which
/// fails no run, `--strict` included.
///
/// A project may keep an agent's tracked output local on purpose, so an
/// ignored output is a warning unless `warnings` is [`Warnings::Fail`].
/// Warnings have a separate closing count. The arming and ignore checks
/// fail closed: an unmeasured recorded arming or a git query that cannot
/// settle whether a declared path is ignored fails the run.
///
/// A recorded entry nothing in the scope declares fails its row, and a
/// declared installation the record does not hold is a gap, for every
/// kind: the row set is closed against the declarations in both
/// directions, so a record edit that moves an entry's kind, harness or
/// name is a failed row and a gap rather than a passing row. The one
/// exception is a declaration its own harnesses line leaves off every tool
/// the scope installs on: apply records nothing for it, so it is named on
/// the pass-over line and is never a gap.
///
/// A missing or unreadable install record closes the run non-zero, except
/// a missing one where the expansion reached every declaration and each
/// one it reached is a hook its own harnesses line leaves off every tool
/// the scope installs on: apply writes no record there. A declaration no
/// configured tool can hold by kind still owes a record. The verb still weighs
/// current manifest and render bytes, so a recovery decision has the
/// measured rows and the original record failure together.
///
/// `--json` prints one document on stdout after the human rows: every row
/// above with its state and the positions the engine resolved for it,
/// which is what a reader owning changed paths reads instead of the rows'
/// wording. The human rows, the closing counts line and the exit status
/// are the same with or without it. With `--base` under the project scope,
/// where the base revision's record was read, the document also carries
/// `base_owned`, the whole files and trees that record names, which a
/// reader granting a deletion reads because no row prints a position the
/// head no longer renders.
///
/// `--at-record` renders each package that follows its source and that
/// the record can place at the commit the record names rather than at the
/// source's revision now, which weighs a record on its own terms after the
/// source has moved on. That commit is held to the source's history and,
/// with `--base`, to no older than the commit the base revision's record
/// names. A package with a revision of its own resolves as usual.
///
/// An installation whose source moved under a render already its output
/// passes its row, since its content is in sync. With `--base` and
/// `--at-record`, a record that is wrong only in such entries' hashes,
/// each held as the base revision's record holds it, is a
/// [`State::RecordTrails`] row. `--allow-record-trails` lets that state
/// pass while retaining the record evidence and every other check.
pub fn run(
    env: &Env,
    names: Vec<String>,
    filter: ScopeFilter,
    target: Option<&Path>,
    output: Output,
    warnings: Warnings,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let style = ui::style();
    let scopes = resolve_scopes_at(env, filter, target)?;
    let reached = Reached::of(target);
    let options = output.reading().plan_options();
    for scope in &scopes {
        if let Err(error) = kendex_core::engine::check_catalog_compatibility(env, scope, &options)
            && error.is_catalog_compatibility()
        {
            return Err(error.into());
        }
    }
    super::header("verify", &scopes);
    let base_owned = base_owned(&scopes, output.base.as_deref());
    let mut tally = Tally::default();
    for scope in scopes {
        check_scope(
            env, scope, reached, &names, &output, warnings, &mut tally, &style,
        )?;
    }
    print_unmanaged(&tally.unmanaged);
    print_left_out(&style, &tally.left_out);
    print_gaps(&style, &tally.gaps, reached);
    let clean = tally.clean();
    ui::stderr(&style.summary(
        if clean { Status::Done } else { Status::Failed },
        &head(
            tally.checked,
            tally.failed,
            !tally.gaps.is_empty(),
            tally.beside_failed(),
            tally.warned,
        ),
    ));
    if output.json {
        super::answer(&serde_json::to_string_pretty(&Document::new(
            clean,
            tally.checked,
            tally.failed,
            tally.rows,
            tally.stale,
            base_owned,
        ))?);
    }
    Ok(match clean {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

/// [`attest::owned_at`] the base revision for the one project scope a run
/// checks, spelled as a row's positions are; `None` without `--base` or a
/// project scope. The global scope has no project revision to read.
fn base_owned(scopes: &[Scope], base: Option<&str>) -> Option<Vec<Placed>> {
    let (root, rev) = scopes.iter().find_map(|scope| match (scope, base) {
        (Scope::Project { root }, Some(rev)) => Some((root, rev)),
        (Scope::Project { .. }, None) | (Scope::Global, _) => None,
    })?;
    let owned = attest::owned_at(root, rev)?;
    Some(
        owned
            .into_iter()
            .map(|position| Placed {
                path: spelled(root, &position.path),
                owns: position.owns,
                foreign: None,
            })
            .collect(),
    )
}

/// One scope's rows, into the tally. A scope whose record or manifest
/// cannot be read is said and skipped; the exit code remembers it.
#[allow(clippy::too_many_arguments)]
fn check_scope(
    env: &Env,
    scope: Scope,
    reached: Reached,
    names: &[String],
    output: &Output,
    warnings: Warnings,
    tally: &mut Tally,
    style: &Style,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = lock_path(env, &scope);
    let records = kendex_core::ownership::read(env, &scope);
    let fallback = records.fallback;
    let manifest = records.manifest.as_deref();
    // A missing record owes an answer only once the plan says what the
    // scope installs; an unreadable one is a failure whatever it declares.
    let absent =
        fallback && records.record_problem.is_none() && manifest.is_some_and(declares_items);
    if records.record_problem.is_some() {
        report_record_problem(style, &scope, &path, records.record_problem.as_deref());
        tally.recordless = true;
    }
    if let Some(error) = &records.manifest_problem {
        scope_refusal(style, &scope, error);
        tally.recordless |= records.record_problem.is_some() || !records.lock.entries.is_empty();
        return Ok(());
    }
    record_warnings(style, &scope, &records.warnings);
    if manifest.is_none() && !records.warnings.is_empty() {
        tally.recordless = true;
        return Ok(());
    }
    let options = output.reading().plan_options();
    let audited = kendex_core::ownership::audit(env, &scope, &records, &options);
    let declared = declared_packages(env, &scope, &records, &options, &audited);
    if absent && !declared.owes_record_nothing() {
        report_record_problem(style, &scope, &path, None);
        tally.recordless = true;
    }
    let (lock, report) = match audited {
        Ok(audited) => (audited.matching, audited.report),
        Err(error) => {
            scope_refusal(style, &scope, &error);
            tally.recordless = true;
            return Ok(());
        }
    };
    let stale = trailed(style, &scope, &lock, &report, output.reading());
    tally.stale.extend(stale);
    let placer = Placer::new(env, &scope, reached, output.base.as_deref(), &report);
    let named = |name: &str| names.is_empty() || names.iter().any(|wanted| wanted == name);
    tally.unmanaged.extend(
        report
            .drift
            .iter()
            .filter(|row| row.state == DriftState::Unmanaged)
            .filter(|row| named(&row.name))
            .cloned(),
    );
    declaration_rows(&scope, declared, &lock, &report, &placer, &named, tally);
    kept_bundle_rows(&report, &placer, &named, tally, style);
    failed_hook_delivery_rows(&lock, &report, &placer, &named, tally, style);
    pinned_hook_rows(
        &report,
        &placer,
        &named,
        tally,
        style,
        &kendex_core::manifest::manifest_file_name(env, &scope),
    );
    installation_rows(
        env, &lock, !fallback, &report, &placer, &named, tally, style,
    );
    for shim in &report.instruction_shims {
        if !named(&shim.name) {
            continue;
        }
        let problem = say_shim(style, shim);
        tally.shims_failed += usize::from(problem.is_some());
        tally.rows.push(placer.row(
            "shim",
            &shim.name,
            Some(shim.harness),
            State::of(problem.is_none()),
            problem,
            &[shim.position()],
        ));
    }
    tally.setup_failed += super::repo_effects::say_lapsed(env, &scope, names);
    bot_instruction_rows(env, &scope, output, &placer, &named, tally, style);
    if let Scope::Project { root } = &scope {
        tracked_output_rows(root, &report, &placer, &named, warnings, tally, style);
    }
    let record = match fallback {
        true => None,
        false => attest::record(env, &scope, &lock, &report, &output.floor(&scope))?,
    };
    bookkeeping_rows(
        &scope,
        record,
        &report,
        &placer,
        output.allow_record_trails,
        tally,
        style,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn installation_rows(
    env: &Env,
    lock: &kendex_core::lock::Lock,
    recorded: bool,
    report: &EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
    style: &Style,
) {
    for (key, entry) in &lock.entries {
        if !named(&entry.name) {
            continue;
        }
        tally.checked += 1;
        let (detail, remedy) = say_row(env, style, key, entry, report, &placer.named)
            .map(|Problem { detail, remedy }| (detail, remedy))
            .unzip();
        tally.failed += usize::from(detail.is_some());
        let mut row = placer.row(
            entry.kind.name(),
            &entry.name,
            Some(entry.harness),
            State::of(detail.is_none()),
            detail,
            report
                .installations
                .get(key)
                .map(|installation| installation.positions.as_slice())
                .unwrap_or_default(),
        );
        row.source = recorded.then(|| attest::Source::recorded(entry));
        row.remedy = remedy.flatten();
        tally.rows.push(row);
    }
}

fn bot_instruction_rows(
    env: &Env,
    scope: &Scope,
    output: &Output,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
    style: &Style,
) {
    let standalone = output.bot_instructions_from.as_deref();
    let successor = output
        .github_repository_settings_from
        .as_deref()
        .filter(|_| named("github-repository-settings"));
    use kendex_core::bot_instructions::{Verified, verify, verify_selected};
    let verified = match (standalone, successor) {
        (_, Some(successor)) => verify_selected(env, scope, standalone, successor),
        (Some(standalone), None) if named("bot-instructions") => verify(env, scope, standalone)
            .map(|result| {
                result.map(|positions| Verified {
                    package: "bot-instructions".to_owned(),
                    positions,
                })
            }),
        (Some(_) | None, None) => return,
    };
    let (package, positions, problem) = match verified {
        Ok(Some(Verified { package, positions })) => (package, positions, None),
        Ok(None) => return,
        Err(error) => {
            let package = match &error {
                kendex_core::error::CoreError::Guard { check, .. }
                    if check == "bot-instructions" =>
                {
                    check
                }
                _ if successor.is_some() => "github-repository-settings",
                _ => "bot-instructions",
            };
            (package.to_owned(), Vec::new(), Some(error.to_string()))
        }
    };
    ui::stderr(&style.report_verdict(&package, problem.as_deref()));
    tally.bots_failed += usize::from(problem.is_some());
    tally.rows.push(placer.row(
        &package,
        &package,
        None,
        State::of(problem.is_none()),
        problem,
        &positions,
    ));
}

/// The declared sets whose members a refresh keeps as recorded. Those
/// members pass as recorded, so without these rows a verify-only run never
/// learns what became of the set. One its catalog no longer offers fails,
/// as a declared item gone from its catalog does, naming the sets the
/// catalog offers. One its catalog retired is a notice and fails nothing,
/// `--strict` included.
fn kept_bundle_rows(
    report: &EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
    style: &Style,
) {
    for (name, kept) in &report.kept_bundles {
        if !named(name) {
            continue;
        }
        match kept {
            KeptBundle::NotOffered { detail } => {
                ui::stderr(&style.report_verdict(&format!("bundle {name}"), Some(detail)));
                tally.bundles_failed += 1;
                tally.rows.push(placer.row(
                    "bundle",
                    name,
                    None,
                    State::Failed,
                    Some(detail.clone()),
                    &[],
                ));
            }
            KeptBundle::Retired { notice } => ui::stderr(&style.report_row(
                Status::Notice,
                &[Span::Prose(&format!(
                    "{}: {notice}",
                    scope_label(placer.scope)
                ))],
                "",
            )),
        }
    }
}

/// Unsupported hook deliveries without a record entry fail verification.
/// Recorded failures belong to `say_row`, so each is counted once.
fn failed_hook_delivery_rows(
    lock: &kendex_core::lock::Lock,
    report: &EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
    style: &Style,
) {
    for row in report.failed_hook_deliveries() {
        if named(&row.name)
            && !lock.entries.contains_key(&kendex_core::lock::entry_key(
                row.kind,
                &row.name,
                row.harness,
            ))
        {
            ui::stderr(&style.report_verdict(
                &format!("{} {}", row.kind.name(), row.name),
                Some(&row.reason),
            ));
            tally.deliveries_failed += 1;
            tally.rows.push(placer.row(
                row.kind.name(),
                &row.name,
                Some(row.harness),
                State::Failed,
                Some(row.reason.clone()),
                &[],
            ));
        }
    }
}

/// Each tool a hook's `harnesses` pin, on a declaration or a
/// `[[custom-hooks]]` entry, decides against the hook's own reading, as a notice and a `notice` row naming the hook, the tool
/// and the remedy. The engine's report is the one judge of which those
/// are. Nothing on disk disagrees with the record, so no run fails on
/// one, `--strict` included.
fn pinned_hook_rows(
    report: &EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
    style: &Style,
    file: &str,
) {
    for pinned in report
        .pinned_hooks
        .iter()
        .filter(|pinned| named(&pinned.name))
    {
        let harness = pinned.harness.name();
        let detail = match pinned.pin {
            Pin::LeavesOut => format!(
                "its harnesses pin in {file} leaves out {harness}, where kendex would write the hook with no pin; drop the pin, or add {harness} to it"
            ),
            Pin::NamesExcluded => format!(
                "its harnesses pin in {file} names {harness}, which the hook's own harnesses line leaves out; drop the pin, or take {harness} off it"
            ),
        };
        ui::stderr(&style.report_row(
            Status::Notice,
            &[Span::Prose(&format!(
                "{}: hook {}: {detail}",
                scope_label(placer.scope),
                pinned.name
            ))],
            "",
        ));
        tally.rows.push(placer.row(
            "hook",
            &pinned.name,
            Some(pinned.harness),
            State::Notice,
            Some(detail),
            &[],
        ));
    }
}

/// The source commits this scope's record trails, each said beside the
/// rows where the run rendered at the record's commits: the rows then
/// pass on a render the source has moved past, and this is its age.
fn trailed(
    style: &Style,
    scope: &Scope,
    lock: &kendex_core::lock::Lock,
    report: &kendex_core::engine::EngineReport,
    reading: Reading,
) -> Vec<Stale> {
    let stale = attest::stale(scope, lock, report);
    if reading == Reading::Recorded {
        for behind in &stale {
            ui::stderr(&style.report_row(
                Status::Notice,
                &[Span::Prose(&format!(
                    "{}: source {} checked at recorded commit {}; it resolves to {} now",
                    scope_label(scope),
                    behind.source,
                    behind.recorded,
                    behind.resolved
                ))],
                "",
            ));
        }
    }
    stale
}

/// The two files a project commits about itself, as rows. The record is a
/// row only where there is one: its absence is the refusal already
/// printed, not a second failed row.
fn bookkeeping_rows(
    scope: &Scope,
    record: Option<Standing>,
    report: &kendex_core::engine::EngineReport,
    placer: &Placer,
    allow_record_trails: bool,
    tally: &mut Tally,
    style: &Style,
) -> Result<(), Box<dyn std::error::Error>> {
    for (kind, standing) in [
        ("record", record),
        ("inventory", attest::inventory(scope, report)?),
    ]
    .into_iter()
    .chain(
        attest::adopted_workflows(report)
            .into_iter()
            .map(|standing| ("adopted-workflow", Some(standing))),
    ) {
        let Some(standing) = standing else {
            continue;
        };
        let name = spelled(&placer.root, &standing.path);
        let (state, verdict) = match (
            standing.problems.is_empty(),
            standing.trails.is_empty(),
            allow_record_trails,
        ) {
            (false, _, _) => (State::Failed, Some(Status::Failed)),
            (true, false, false) => (State::RecordTrails, Some(Status::Failed)),
            (true, false, true) => (State::RecordTrails, Some(Status::Notice)),
            (true, true, _) => (State::Ok, None),
        };
        tally.bookkeeping_failed += usize::from(verdict == Some(Status::Failed));
        let detail = verdict.map(|status| say_bookkeeping(style, kind, &name, &standing, status));
        let position = Position {
            path: standing.path.clone(),
            owns: Owns::File,
        };
        let mut positions = vec![position];
        if kind == "record" {
            positions.extend_from_slice(&report.scope_positions);
        }
        let mut row = placer.row(kind, &name, None, state, detail, &positions);
        row.remedy = standing.remedy;
        tally.rows.push(row);
    }
    Ok(())
}

/// Each path an agent the project declares names as tracked output that
/// the project's repository ignores, as a warning row, or a failed one
/// under [`Warnings::Fail`]: a plan or report the agent writes there
/// reaches no other checkout and no review, which the project may intend.
/// A path left tracked is the ordinary state and makes no row. The global
/// scope has no repository to ask, so only a project comes here.
fn tracked_output_rows(
    root: &Path,
    report: &kendex_core::engine::EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    warnings: Warnings,
    tally: &mut Tally,
    style: &Style,
) {
    let declared = report
        .tracked_outputs
        .iter()
        .filter(|(agent, _)| named(agent))
        .map(|(agent, paths)| (agent.as_str(), paths.as_slice()));
    let standings = match kendex_core::tracked_output::standings(root, declared) {
        Ok(standings) => standings,
        Err(error) => {
            ui::stderr(&style.refusal(
                &format!(
                    "{}: tracked outputs not checked: ",
                    scope_label(placer.scope)
                ),
                &error,
            ));
            tally.outputs_failed += 1;
            return;
        }
    };
    for standing in standings {
        let rule = match standing.held {
            Held::Ignored { rule } => rule,
            Held::Tracked => continue,
        };
        let problem = format!(
            "tracked output {} is ignored ({rule}); a file the agent writes there reaches no other checkout",
            standing.path
        );
        let label = format!("agent {}", standing.agent);
        let state = match warnings {
            Warnings::Warn => {
                ui::stderr(&style.report_warning(&format!("{label}: {problem}")));
                tally.warned += 1;
                State::Warning
            }
            Warnings::Fail => {
                ui::stderr(&style.report_verdict(&label, Some(&problem)));
                tally.outputs_failed += 1;
                State::Failed
            }
        };
        tally.rows.push(placer.row(
            "tracked-output",
            &standing.agent,
            None,
            state,
            Some(problem),
            &[],
        ));
    }
}

/// One scope's declarations held to its record, into the tally: what it
/// declares and the record does not hold, and what installs on none of
/// its tools and so owes the record nothing.
fn declaration_rows(
    scope: &Scope,
    declared: Declared,
    lock: &kendex_core::lock::Lock,
    report: &EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    tally: &mut Tally,
) {
    let left_out: Vec<(ItemKind, String)> = declared
        .left_out
        .into_iter()
        .filter(|(_, name)| named(name))
        .collect();
    if !left_out.is_empty() {
        tally.left_out.push((scope.clone(), left_out));
    }
    let gap = gap_rows(
        &declared.wanted,
        lock,
        report,
        placer,
        named,
        &mut tally.rows,
    );
    if !gap.is_empty() {
        tally.gaps.push((scope.clone(), gap));
    }
}

/// One package a scope declares that its record does not hold.
struct Gap {
    kind: ItemKind,
    name: String,
    /// Why the plan writes it nowhere, where a withholding that takes its
    /// copy says so ([`EngineReport::withheld_said`]), with the package's
    /// own warnings, which name what it runs with and the fix: apply
    /// records nothing for it, so the record's remedy would do nothing.
    withheld: Option<(&'static str, Vec<kendex_core::engine::ItemWarning>)>,
    /// Why `update-pi` leaves a declared Pi package, where the plan's row
    /// for it says so (`DriftRow::pi_unsettled`): the record's remedy
    /// would name a verb that records nothing.
    pi_left: Option<String>,
}

/// Both directions the record can fall short of the scope, as rows and as
/// the names the gap line prints: an installation the pass derived that
/// the record holds no entry for, and a declaration the record holds no
/// entry for at all — one the pass could place nowhere, which no
/// installation carries. Whatever else the record holds, either is a gap.
/// Named once each, in the order the scope declares them, with the
/// installations the declarations did not account for after.
fn gap_rows(
    declared: &[(ItemKind, String)],
    lock: &kendex_core::lock::Lock,
    report: &kendex_core::engine::EngineReport,
    placer: &Placer,
    named: &dyn Fn(&str) -> bool,
    rows: &mut Vec<Row>,
) -> Vec<Gap> {
    let unrecorded: Vec<&Installation> = report
        .installations
        .iter()
        .filter(|(key, installation)| named(&installation.name) && !lock.entries.contains_key(*key))
        .map(|(_, installation)| installation)
        .collect();
    for installation in &unrecorded {
        rows.push(placer.row(
            installation.kind.name(),
            &installation.name,
            Some(installation.harness),
            State::Unrecorded,
            None,
            &installation.positions,
        ));
    }
    let mut gap: Vec<Gap> = Vec::new();
    let listed = |gap: &[Gap], kind: ItemKind, name: &str| {
        gap.iter().any(|g| g.kind == kind && g.name == name)
    };
    for (kind, name) in declared {
        let placed =
            |entry: &kendex_core::lock::LockEntry| entry.kind == *kind && entry.name == *name;
        if !named(name) || lock.entries.values().any(placed) || listed(&gap, *kind, name) {
            continue;
        }
        let withheld = report.withheld_said(*kind, name).map(|said| {
            let warnings = report
                .warnings
                .iter()
                .filter(|warning| warning.kind == *kind && warning.name == *name)
                .cloned()
                .collect();
            (said, warnings)
        });
        if !report
            .installations
            .values()
            .any(|installation| installation.kind == *kind && installation.name == *name)
        {
            let problem = withheld.as_ref().map(|(said, _)| (*said).to_owned());
            rows.push(placer.row(kind.name(), name, None, State::Unrecorded, problem, &[]));
        }
        let pi_left = report
            .drift
            .iter()
            .find(|row| {
                row.kind == *kind
                    && row.kind == ItemKind::PiExtension
                    && row.name == *name
                    && row.pi_unsettled.is_some()
            })
            .map(|row| row.detail.clone());
        gap.push(Gap {
            kind: *kind,
            name: name.clone(),
            withheld,
            pi_left,
        });
    }
    for installation in &unrecorded {
        if !listed(&gap, installation.kind, &installation.name) {
            gap.push(Gap {
                kind: installation.kind,
                name: installation.name.clone(),
                withheld: None,
                pi_left: None,
            });
        }
    }
    gap
}

/// Spells positions for one scope: relative to its root where they sit
/// under it, and for a `keys` position what the foreign comparison said.
struct Placer<'a> {
    scope: &'a Scope,
    /// What a position is spelled under: the project root, or the home
    /// directory for the global scope. A spelling root only; the foreign
    /// comparison never reads it as a repository.
    root: PathBuf,
    /// `None` without `--base`: a `keys` position then carries no
    /// judgement, and the field is left out rather than answered.
    foreign: Option<BTreeMap<PathBuf, Foreign>>,
    /// The project a next step names where `--project-path` named it
    /// ([`named_project`]): a step typed bare runs where the command was.
    named: String,
}

impl<'a> Placer<'a> {
    fn new(
        env: &Env,
        scope: &'a Scope,
        reached: Reached,
        base: Option<&str>,
        report: &kendex_core::engine::EngineReport,
    ) -> Placer<'a> {
        let root = match scope {
            Scope::Project { root } => root.clone(),
            Scope::Global => env.home.clone(),
        };
        // `--base` names a revision of the project. The global scope has
        // no project: its files sit under the home directory, which may be
        // a repository of its own, and a revision resolved there would
        // judge a global file against a history that is not this project's.
        // Every global `keys` position is `unknown` instead.
        let foreign = match (scope, base) {
            (Scope::Project { root }, Some(rev)) => {
                Some(attest::foreign_since(env, root, rev, report))
            }
            (Scope::Global, Some(_)) => Some(BTreeMap::new()),
            (_, None) => None,
        };
        Placer {
            scope,
            root,
            foreign,
            named: named_project(scope, reached),
        }
    }

    fn row(
        &self,
        kind: &str,
        name: &str,
        harness: Option<HarnessId>,
        state: State,
        detail: Option<String>,
        positions: &[Position],
    ) -> Row {
        Row {
            scope: self.scope.clone(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            harness,
            source: None,
            state,
            detail,
            remedy: None,
            positions: positions
                .iter()
                .map(|position| Placed {
                    path: spelled(&self.root, &position.path),
                    owns: position.owns,
                    foreign: match position.owns {
                        Owns::Keys => self.foreign.as_ref().map(|foreign| {
                            foreign
                                .get(&position.path)
                                .copied()
                                .unwrap_or(Foreign::Unknown)
                        }),
                        Owns::File | Owns::Tree => None,
                    },
                })
                .collect(),
        }
    }
}

/// The path as the document spells it: the remainder under the scope's
/// root, slashed, or the whole path slashed where it sits elsewhere.
fn spelled(root: &Path, path: &Path) -> String {
    kendex_core::paths::slashed(path.strip_prefix(root).unwrap_or(path))
}

/// The line that closes the run: the count, or why there was none, and
/// the failed rows beside the count.
///
/// A scope whose declarations were named above is not a machine with
/// nothing installed on it, and saying so would close the run on the one
/// reading the reader came for. A count that closes on `0 failed` while a
/// row beside it failed reads as a pass to the one reading only the last
/// line, so those rows are counted here too. Warnings close the line,
/// counted apart from every failure.
fn head(checked: usize, failed: usize, named: bool, beside: usize, warned: usize) -> String {
    let count = match (checked, named) {
        (0, true) => "nothing checked".to_owned(),
        (0, false) => "nothing installed".to_owned(),
        _ => format!(
            "{checked} checked, {} OK, {failed} failed",
            checked - failed
        ),
    };
    let count = match beside {
        0 => count,
        1 => format!("{count}; 1 other row failed"),
        _ => format!("{count}; {beside} other rows failed"),
    };
    match warned {
        0 => count,
        1 => format!("{count}; 1 warning"),
        _ => format!("{count}; {warned} warnings"),
    }
}

/// What a scope asks to have installed, by kind and name.
///
/// [`planned_closure_held`] is the engine's own answer to that question, with
/// whether its expansion reached every declaration, so a bundle counts as the members it brings in rather than as a name
/// the manifest happens to hold, and a scope whose only declaration is a
/// bundle is not read as asking for nothing. It costs one expansion pass,
/// which is less than the `audit` this verb already runs on every scope.
///
/// It does not answer for plugins, and the plugin table is chained on here
/// rather than there. A `PlannedDeclaration` carries an `ItemDecl`, which
/// names the source a package is read from; a plugin declares through
/// `[plugins.<key>]` with an enabled flag and a harness, and has no source
/// at all. Emitting one would mean inventing that field, and
/// `package::updates` feeds every planned declaration through an
/// evaluation built on it — the source's pin, the declaration's rev, the
/// package reference — so an invented source would put a row on the
/// Updates surface for a package that is not updated one at a time. The
/// engine's set stays what it is; this one is what `verify` asks about.
///
/// A declaration switched off is still a declaration. `enabled` rides on
/// the lock entry rather than deciding whether one exists — a disabled
/// agent installs and stays tracked — so the flag is not this function's
/// to read, and the engine's own predicate for keeping a record does not
/// read it either.
///
/// A package the plan writes on none of its tools because its own
/// harnesses line leaves each one out is not asked for here: apply records
/// nothing for it, so it goes to `left_out` and never to the gap. The
/// engine's report answers which those are
/// ([`EngineReport::left_out_by_own_line`]). Nor is a declaration naming
/// an item its catalog retired ([`EngineReport::retired`]), which the plan
/// never renders: a kept one is held to its record like any other, and one
/// never installed is owed none.
///
/// The closure is read with the `options` and the record the audit
/// rendered through, so under `--at-record` a package held at its recorded
/// commit asks for what that commit required, not for a dependency its
/// catalog added since. A failed audit, a scope with no manifest, or a
/// closure whose holds could not be read has read no declarations:
/// [`Declared::unread`].
fn declared_packages(
    env: &Env,
    scope: &Scope,
    records: &kendex_core::ownership::Records,
    options: &PlanOptions,
    audited: &kendex_core::error::Result<kendex_core::engine::RecordlessAudit>,
) -> Declared {
    let (report, manifest) = match (audited, records.manifest.as_deref()) {
        (Ok(audited), Some(manifest)) => (&audited.report, manifest),
        (Err(_), _) | (Ok(_), None) => return Declared::unread(),
    };
    let Ok((planned, status)) = planned_closure_held(env, scope, manifest, &records.lock, options)
    else {
        return Declared::unread();
    };
    let (left_out, wanted): (Vec<_>, Vec<_>) = planned
        .into_iter()
        .filter(|declared| {
            !report
                .retired
                .contains_key(&(declared.kind, declared.name.clone()))
        })
        .partition(|declared| {
            report.left_out_by_own_line(declared.kind, &declared.name, &declared.harnesses)
        });
    let pair = |declared: kendex_core::engine::PlannedDeclaration| (declared.kind, declared.name);
    Declared {
        wanted: wanted
            .into_iter()
            .map(pair)
            .chain(
                manifest
                    .plugins
                    .keys()
                    .map(|name| (ItemKind::Plugin, name.clone())),
            )
            .collect(),
        left_out: left_out.into_iter().map(pair).collect(),
        status,
    }
}

/// A scope's declarations, split by whether the record owes them an entry.
struct Declared {
    /// What the record must hold.
    wanted: Vec<(ItemKind, String)>,
    /// What installs on none of the scope's tools, by its own harnesses line.
    left_out: Vec<(ItemKind, String)>,
    /// Whether the expansion reached every declaration. An incomplete one
    /// may have missed a package the record must hold.
    status: DeclarationStatus,
}

impl Declared {
    /// Declarations this run could not read: the audit failed, or the
    /// scope has no manifest to read them from. Nothing proves apply
    /// writes no record for them, so they owe one.
    fn unread() -> Self {
        Declared {
            wanted: Vec::new(),
            left_out: Vec::new(),
            status: DeclarationStatus::Incomplete,
        }
    }

    /// Whether a missing record is excused: the expansion reached every
    /// declaration, and each one it reached is a hook its own harnesses
    /// line leaves off every configured tool, so apply records nothing.
    /// Everything else sits in `wanted` and owes a record, a declaration
    /// no configured tool can hold by kind included, although apply writes
    /// no entry for it either.
    fn owes_record_nothing(&self) -> bool {
        match self.status {
            DeclarationStatus::Complete => self.wanted.is_empty(),
            DeclarationStatus::Incomplete => false,
        }
    }
}

/// Whether the scope's manifest asks for anything at all — every
/// declaration table, read as it sits.
///
/// The refusal binds to this rather than to the expanded plan. An
/// expansion asks a catalog what a bundle holds and what a skill requires,
/// and every way that read can come back short is a way the refusal would
/// stop firing on a scope that is still missing its record. The expansion
/// only excuses a missing record, and only when it reports itself complete
/// ([`Declared::owes_record_nothing`]).
///
/// `Manifest::declared` covers six kinds; bundles and plugins each declare
/// through a table of their own and are asked for here.
fn declares_items(manifest: &Manifest) -> bool {
    ItemKind::ALL
        .iter()
        .any(|kind| !manifest.declared(*kind).is_empty())
        || !manifest.bundles.is_empty()
        || !manifest.plugins.is_empty()
}

/// What each scope declares that installs on none of its tools, one line
/// per scope: a notice, not a failure, since apply records nothing for it.
fn print_left_out(style: &Style, scopes: &[(Scope, Vec<(ItemKind, String)>)]) {
    for (scope, items) in scopes {
        let named: Vec<String> = items
            .iter()
            .map(|(kind, name)| format!("{} {name}", kind.name()))
            .collect();
        ui::stderr(&style.report_row(
            Status::Notice,
            &[Span::Prose(&format!(
                "{}: {} package{} on no tool here, {} own harnesses line names none of them: {}",
                scope_label(scope),
                items.len(),
                match items.len() {
                    1 => " installs",
                    _ => "s install",
                },
                match items.len() {
                    1 => "its",
                    _ => "their",
                },
                named.join(", ")
            ))],
            "",
        ));
    }
}

/// What each scope declares that its record does not hold, said once at
/// the end beside the unmanaged rows. Not a verdict: the count above is of
/// lock entries and none of this is one.
///
/// One headline, because both kinds of gap are the same fact — a
/// declaration with no entry behind it — and what to do about each is not.
///
/// Every name, uncapped, and the cap rule stays stated in the one place
/// `print_unmanaged` states it. The list is the expanded closure, so one
/// `[bundles.x]` prints every member and everything those members require,
/// and a large set makes a long list; the names are what a reader looking
/// at an empty record came for.
///
/// A package withheld for a reason that takes its copy says so in place
/// of the record's remedy, with its warnings and their fixes under it.
fn print_gaps(style: &Style, scopes: &[(Scope, Vec<Gap>)], reached: Reached) {
    for (scope, items) in scopes {
        let named = named_project(scope, reached);
        let update_pi = format!("kendex update-pi{named} records it");
        let apply = format!("kendex apply{named} records it");
        ui::stderr(&style.report_row(
            Status::Notice,
            &[Span::Prose(&format!(
                "{}: {} package{} listed and not in the install record",
                scope_label(scope),
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            ))],
            "",
        ));
        for Gap {
            kind,
            name,
            withheld,
            pi_left,
        } in items
        {
            let why = match (withheld, kind) {
                (Some((said, _)), _) => said,
                (None, ItemKind::PiExtension) => match pi_left {
                    Some(reason) => reason.as_str(),
                    None => update_pi.as_str(),
                },
                (
                    None,
                    ItemKind::Agent
                    | ItemKind::Skill
                    | ItemKind::Hook
                    | ItemKind::OutputStyle
                    | ItemKind::Command
                    | ItemKind::McpServer
                    | ItemKind::Plugin,
                ) => apply.as_str(),
            };
            let text = format!("{} {name} — {why}", kind.name());
            ui::stderr(&style.report_row(Status::Decision, &[Span::Prose(&text)], "  - "));
            if let Some((_, warnings)) = withheld {
                for warning in warnings {
                    ui::report::run_model_warning(warning);
                }
                ui::stderr(&super::engine_common::warning_lines(style, warnings));
            }
        }
    }
}

/// One instruction shim's row, and the problem that failed it. A shim is
/// content, not a lock entry: the row reads its state off the engine's
/// standing for it, which compared the bytes (invariant 12).
fn say_shim(style: &Style, shim: &ShimStanding) -> Option<String> {
    let harness = shim.harness.name();
    let name = &shim.name;
    let problem = shim.problem();
    ui::stderr(&style.report_verdict(&format!("shim {name} [{harness}]"), problem.as_deref()));
    problem
}

/// Print the findings for a bookkeeping file and return its JSON detail.
/// Trailing entries follow the problems and stay visible when accepted.
fn say_bookkeeping(
    style: &Style,
    kind: &str,
    name: &str,
    standing: &Standing,
    status: Status,
) -> String {
    let trails = standing
        .trails
        .iter()
        .map(|key| format!("{key}: sourceHash trails its source, whose render is already on disk"));
    let detail = standing
        .problems
        .iter()
        .cloned()
        .chain(trails)
        .collect::<Vec<_>>()
        .join("; ");
    let label = format!("{kind} {name}");
    if status == Status::Failed {
        ui::stderr(&style.report_verdict(&label, Some(&detail)));
    } else {
        ui::stderr(&style.report_row(
            status,
            &[Span::Prose(&label), Span::Prose(": "), Span::Prose(&detail)],
            "",
        ));
    }
    say_remedy(style, standing.remedy.as_ref());
    detail
}

/// One locked installation's row, and the problem that failed it. The
/// headline is the verdict; anything the installation cannot do despite
/// matching its declaration is detail under it.
///
/// A row fails on the engine's drift for exactly this installation —
/// missing, stale, in conflict, or recorded here while nothing declares
/// it — and on a source it cannot reach.
fn say_row(
    env: &Env,
    style: &Style,
    key: &str,
    entry: &kendex_core::lock::LockEntry,
    report: &kendex_core::engine::EngineReport,
    named: &str,
) -> Option<Problem> {
    let failing: Vec<&kendex_core::engine::DriftRow> = report
        .drift
        .iter()
        .filter(|row| {
            row.name == entry.name
                && row.kind == entry.kind
                && row.harness == entry.harness
                && matches!(
                    row.state,
                    DriftState::Missing
                        | DriftState::Stale
                        | DriftState::Conflict
                        | DriftState::Orphaned
                )
        })
        .collect();
    // A source that moved under a render already its output leaves the
    // installation in sync: its one Stale row says the record trails,
    // which the record row answers for (rule 12: content, not
    // provenance). Any other row beside it still fails the installation.
    let problem = match failing.as_slice() {
        [row] if row.state == DriftState::Stale && report.record_trails.contains(key) => None,
        rows => rows.first().copied(),
    };
    // Only genuine can't-build-it notes fail the row; advisory
    // render/parse warnings share the "{name}:" prefix and must not
    // read as an unavailable source.
    let unreachable_source = report.notes.iter().any(|n| {
        n.starts_with(&format!("{}:", entry.name))
            && (n.contains("— skipped")
                || n.contains("not found in source")
                || n.contains("unreadable"))
    });
    let kind = entry.kind.name();
    let name = &entry.name;
    let harness = entry.harness.name();
    let bad = match problem {
        Some(row) => Some(drift_problem(env, entry, row, named)),
        None if unreachable_source => {
            let detail = "where this package comes from is unavailable".to_owned();
            Some(detail.into())
        }
        None => None,
    };
    ui::stderr(&style.report_verdict(
        &format!("{kind} {name} [{harness}]"),
        bad.as_ref().map(|problem| problem.detail.as_str()),
    ));
    say_remedy(
        style,
        bad.as_ref().and_then(|problem| problem.remedy.as_ref()),
    );
    // An installation can match its declaration exactly and still do
    // nothing — switched off machine-wide, outranked by a system file, or
    // advisory on this tool. That is not drift, so it does not fail the
    // run, but a pipeline must not read a clean tick where the thing
    // installed cannot act.
    let warnings: Vec<kendex_core::engine::ItemWarning> = report
        .warnings
        .iter()
        .filter(|warning| {
            warning.kind == entry.kind
                && warning.name == entry.name
                && warning
                    .harness
                    .is_none_or(|harness| harness == entry.harness)
        })
        .cloned()
        .collect();
    for warning in &warnings {
        ui::report::run_model_warning(warning);
    }
    ui::stderr(&super::engine_common::warning_lines(style, &warnings));
    bad
}

/// `named` is the project `--project-path` named ([`named_project`]).
/// `remove` takes no `--project-path`, so a removal there runs in that
/// project. The structured remedy is the document's own vocabulary, which
/// names a scope and no project; the row's scope names it.
fn drift_problem(
    env: &Env,
    entry: &kendex_core::lock::LockEntry,
    row: &kendex_core::engine::DriftRow,
    named: &str,
) -> Problem {
    match row.state {
        DriftState::Stale => {
            let remedy = Some(Remedy::Refresh {
                global: matches!(row.scope, Scope::Global),
            });
            entry
                .source_commit
                .as_deref()
                .and_then(|commit| {
                    attest::missing_commit_problem(
                        env,
                        &entry.source_repo,
                        commit,
                        &format!("sourceCommit {commit}"),
                        remedy.clone(),
                    )
                })
                .unwrap_or_else(|| Problem {
                    detail: row.detail.clone(),
                    remedy,
                })
        }
        DriftState::Missing
        | DriftState::Conflict
        | DriftState::Orphaned
        | DriftState::Unmanaged => Problem {
            detail: match row.remedy {
                Some(remedy) => {
                    // The kind rides along: a bare name also removes a live
                    // item of another kind that shares it. A personal-setup
                    // row is out of reach of a removal at the project.
                    let global = match row.scope {
                        Scope::Global => " and --global",
                        _ => "",
                    };
                    let there = match named.is_empty() {
                        true => "",
                        false => " in that project",
                    };
                    let removal = format!(
                        "remove {} with --kind {}{global}{there}",
                        entry.name,
                        entry.kind.name()
                    );
                    match remedy {
                        RowRemedy::Remove => {
                            format!("{}; or {removal}", row.detail)
                        }
                        RowRemedy::PruneOrRemove => format!(
                            "{} — refresh{named} with --prune takes the record, or {removal}",
                            row.detail
                        ),
                        RowRemedy::RemoveEdited => format!(
                            "{}; its files were edited, which refresh holds — {removal}",
                            row.detail
                        ),
                        // Only a Stale row carries it, which the arm above
                        // reads; its detail names update-pi.
                        RowRemedy::UpdatePi => row.detail.clone(),
                    }
                }
                None => row.detail.clone(),
            },
            remedy: (row.remedy == Some(RowRemedy::Remove)).then_some(Remedy::Refresh {
                global: matches!(row.scope, Scope::Global),
            }),
        },
    }
}

fn say_remedy(style: &Style, remedy: Option<&Remedy>) {
    if let Some(remedy) = remedy {
        let data = serde_json::json!(remedy).to_string();
        ui::stderr(&style.report_detail(&[Span::Prose("remedy: "), Span::Prose(&data)], "  "));
    }
}
