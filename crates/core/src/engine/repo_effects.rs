//! Collecting the repository effects a plan would set in motion.
//!
//! Read off the same rendered bytes the plan is about to write, beside the
//! safety scoring and for the same reason: an item that is not installed
//! yet has nothing on disk to read, and the declaration has to reach the
//! preview before anything is written.
//!
//! Only for packages this plan actually settles. The declaration is read
//! from the bytes kendex would write; the script an effect runs is read
//! from the tree on disk afterwards. Where the plan refuses to write —
//! content kendex did not put there is at the canonical target — those are
//! two different files, and the one that would run belongs to whoever left
//! it there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::env::Env;
use crate::error::{CoreError, Result};
use crate::lock::{InstallRef, Lock, LockEntry, Reason};
use crate::model::{ItemKind, Scope};
use crate::repo_effects::{Declaration, DeclaredEffects, declaration, declared};
use crate::source_read::HeldDirectory;

use super::desired::{Artifact, DesiredState, in_place_source, read_dirs, skill_canonical};
use super::report_types::{DriftCause, DriftRow};
use super::set_change::{SetChange, SetDirection};

/// Every declared effect this plan would bring, once per package.
///
/// A skill fans out to several tools and produces one desired row each,
/// while the effect belongs to the package rather than to any tool's copy
/// of it — so rows collapse by name, and the canonical tree every copy
/// links back to is the root its scripts resolve against.
///
/// The set is what this plan ADDS to the installed set, minus anything it
/// holds back. That is the engine's own answer to "what did this invocation
/// install", and it is the fifth thing tried, so it is worth saying what the
/// other four got wrong and why this one cannot.
///
/// The desired state is the whole scope, so reading it offered every
/// declaring package installed here on every add — `add deploy` armed a
/// commit-guards whose effect was declined a week earlier. Which trees the
/// plan WROTE missed a package whose bytes were already correct, which is
/// routine for a committed render or a cache already at the commit asked
/// for. The caller's requested-member list disclosed a member the plan held
/// back and skipped every dependency the engine pulled in behind it.
///
/// The lock diff has none of those seams. A package appears there when this
/// pass adds it to what the scope carries, whether its bytes changed or not
/// and whether it was named on the command line or required by something
/// that was; a package already installed does not appear, because the scope
/// already carried it; and a package the plan refuses to write never
/// reaches the written lock at all. `blocked` stays as a second gate, because a
/// disclosure for a tree kendex did not write is the one that runs somebody
/// else's script.
pub(super) fn run(
    state: &DesiredState,
    drift: &[DriftRow],
    added: &[SetChange],
    before: &crate::lock::Lock,
) -> Vec<DeclaredEffects> {
    // A lock row is per harness, so a package the scope already carried
    // can produce an Add when another tool is detected and its copy fans
    // out. An unrelated `add` must not arm a package whose effect was
    // been declined. The effect belongs to the package, so the question is
    // about the package: was this name anywhere in the scope before.
    let already_here = crate::lock::skill_names(before);
    let installed: BTreeSet<&str> = added
        .iter()
        .filter(|change| {
            change.direction == SetDirection::Add
                && change.kind == ItemKind::Skill
                && !already_here.contains(change.name.as_str())
        })
        .map(|change| change.name.as_str())
        .collect();
    let mut found: BTreeMap<String, DeclaredEffects> = BTreeMap::new();
    for item in &state.items {
        if item.kind != ItemKind::Skill || !item.enabled {
            continue;
        }
        if !installed.contains(item.name.as_str()) {
            continue;
        }
        if blocked(drift, &item.name) {
            continue;
        }
        let Artifact::Tree {
            canonical, files, ..
        } = &item.artifact
        else {
            continue;
        };
        if found.contains_key(&item.name) {
            continue;
        }
        let Some(effects) = rendered_effects(files) else {
            continue;
        };
        found.insert(
            item.name.clone(),
            DeclaredEffects {
                name: item.name.clone(),
                root: canonical.clone(),
                effects,
            },
        );
    }
    found.into_values().collect()
}

/// The effects a package's rendered root `SKILL.md` declares.
///
/// The declaration at the package root, by its whole relative path.
/// Matching the basename took whichever `SKILL.md` sorted first, so a
/// nested one — a package that carries an example, a bundled skill —
/// decided what this install disclosed: the root's effect dropped
/// silently, or somebody authorized a different package's summary while
/// the root's own installer is what would run.
fn rendered_effects(
    files: &[(std::path::PathBuf, Vec<u8>)],
) -> Option<crate::repo_effects::RepoEffects> {
    let text = files.iter().find_map(|(path, bytes)| {
        (path == std::path::Path::new("SKILL.md")).then(|| String::from_utf8_lossy(bytes))
    })?;
    declared(&text)
}

/// The effect-declaring packages this plan holds back on conflicts the
/// take-over replaces, and on nothing else: the packages `run` would
/// offer once a take-over installs them, since the scope did not carry
/// them before. A package held by any other cause, an edit or a link,
/// is not installed by the take-over and has no effect to offer.
pub(super) fn held(
    state: &DesiredState,
    drift: &[DriftRow],
    before: &crate::lock::Lock,
) -> Vec<String> {
    let already_here = crate::lock::skill_names(before);
    let mut held: BTreeSet<String> = BTreeSet::new();
    for item in &state.items {
        if item.kind != ItemKind::Skill
            || !item.enabled
            || already_here.contains(item.name.as_str())
            || held.contains(&item.name)
        {
            continue;
        }
        let mut rows = drift
            .iter()
            .filter(|row| row.kind == ItemKind::Skill && row.name == item.name)
            .filter(|row| row.dead_stop() || row.cause.is_some_and(DriftCause::holds_the_write))
            .peekable();
        let replaceable = rows.peek().is_some()
            && rows.all(|row| {
                row.state == super::DriftState::Conflict
                    && row.cause.is_some_and(DriftCause::can_replace)
            });
        if !replaceable {
            continue;
        }
        if let Artifact::Tree { files, .. } = &item.artifact
            && rendered_effects(files).is_some()
        {
            held.insert(item.name.clone());
        }
    }
    held.into_iter().collect()
}

/// Whether this plan leaves the package's tree as it found it.
///
/// Every cause that holds the write counts, not only the ones about files
/// kendex did not put there. A tree somebody edited is held back the same
/// way, and it matters for the same reason and more: the effect would
/// disclose the catalog's bytes and then run the edited script sitting on
/// disk. Asking the cause whether it holds the write, rather than listing
/// the causes that do, is what keeps this from having to be revisited for
/// each further cause.
///
/// Whatever the reason, the directory an effect would run its script out of
/// is whatever was already there — so the effect is not disclosed and not
/// offered. A package that did not install has nothing to authorize.
fn blocked(drift: &[DriftRow], name: &str) -> bool {
    drift
        .iter()
        .filter(|row| row.kind == ItemKind::Skill && row.name == name)
        .any(|row| row.dead_stop() || row.cause.is_some_and(DriftCause::holds_the_write))
}

/// Every declared effect this plan takes out of the scope, once per
/// package — the other direction of [`run`].
///
/// A package leaves when no harness's copy of it survives in the lock this
/// pass writes. That is the package-level question, the same one the add
/// side asks: a copy dropped for one tool while another keeps it is a
/// package still installed, and its effect still wanted.
///
/// Read off the tree on disk, not off the desired state, because the
/// desired state does not have the item — that is what leaving means. The
/// tree is still there while this plan is only planned, which is the whole
/// window the CLI has to run the uninstaller in: once the plan executes the
/// scripts are gone, and shims that exec a script that is not there fail
/// every commit closed. A tree already missing declares nothing here, and
/// nothing reports what it left armed: the shims are the package's to
/// describe, and the package is gone. A tree that is there and
/// cannot be read is neither, and neither is one whose declaration will not
/// parse: either error stops the plan with the package still installed,
/// rather than reporting a declaration of nothing and letting the removal
/// take the scripts out from under armed shims.
///
/// Empty outside a project. An effect is a change to a repository, and the
/// global scope is not one; `run_script` refuses it.
pub(super) fn leaving(
    env: &Env,
    scope: &Scope,
    before: &crate::lock::Lock,
    after: &crate::lock::Lock,
) -> Result<Vec<DeclaredEffects>> {
    if !matches!(scope, Scope::Project { .. }) {
        return Ok(Vec::new());
    }
    let staying = skill_names(after);
    let mut found: BTreeMap<String, DeclaredEffects> = BTreeMap::new();
    for name in skill_names(before).difference(&staying) {
        let Some(installed) = installed_tree(env, scope, before, name)? else {
            continue;
        };
        let effects = match declaration(&installed.text) {
            Declaration::Effects(effects) => *effects,
            // A package that declares nothing has nothing to undo.
            Declaration::Absent => continue,
            Declaration::Unreadable => return Err(unreadable(&installed.declaration)),
        };
        found.insert(
            (*name).to_owned(),
            DeclaredEffects {
                name: (*name).to_owned(),
                root: installed.root,
                effects,
            },
        );
    }
    Ok(found.into_values().collect())
}

/// One installed package's declaration, read out of the tree this scope
/// actually rendered.
///
/// The same locator a removal uses, so what a page says a package declares
/// and what the removal runs come from one file. A caller reading a
/// package's standing in a project has no plan in hand and no lock diff to
/// take the tree from — the package is already installed — and deriving
/// `.agents/skills/<name>` would miss every copy delivery.
///
/// `Ok(None)` where nothing is rendered under any of this scope's
/// directories, which is a package whose files are gone rather than one
/// that declares nothing. A declaration that will not read is an error for
/// the reason [`leaving`] gives: calling it "declares nothing" is the one
/// answer that is never safe.
pub fn installed_declaration(
    env: &Env,
    scope: &Scope,
    name: &str,
) -> Result<Option<DeclaredEffects>> {
    let lock = crate::lock::load(&crate::lock::lock_path(env, scope))?;
    declaration_of(env, scope, &lock, name)
}

/// One installed package's declaration as a whole-scope read hands it on.
#[derive(Debug, Clone, PartialEq)]
pub enum InstalledDeclaration {
    Declared(Box<DeclaredEffects>),
    /// The package's `SKILL.md` at `at` opens a `repo-effects` block that
    /// will not read. Not an error here, because the reader has no record
    /// in hand yet: a scope that never armed the package has nothing to
    /// report about it, and a scope that did has to hear that its check
    /// could not be run. Which of those it is, is the caller's to decide
    /// once it has read kendex's own record.
    Unreadable {
        name: String,
        at: std::path::PathBuf,
    },
}

impl InstalledDeclaration {
    /// The installed package's name, whether or not its declaration reads.
    pub fn name(&self) -> &str {
        match self {
            Self::Declared(declared) => &declared.name,
            Self::Unreadable { name, .. } => name,
        }
    }

    /// The declaration a caller about to run the package needs, refusing
    /// one that will not read for the reason [`installed_declaration`]
    /// gives.
    pub(crate) fn into_declared(self) -> Result<DeclaredEffects> {
        match self {
            Self::Declared(declared) => Ok(*declared),
            Self::Unreadable { at, .. } => Err(unreadable(&at)),
        }
    }
}

/// Every installed package's declaration in one scope — for a verb that
/// asks after the standing of everything the scope carries rather than one
/// name it was handed. A package that declares nothing, or whose files are
/// gone, is not in the list.
///
/// A declaration that will not read is a member, not a stop, which is the
/// opposite of what [`installed_declaration`] and [`leaving`] do with one.
/// Those are about to run or remove the package, and a declaration they
/// cannot read may name a script they must not miss. A whole-scope read
/// runs nothing on its own: refusing the scope over one package's
/// frontmatter would fail every project that merely carries the package,
/// and a catalog edit that breaks a field's shape reaches every one of
/// them on its next refresh.
pub fn installed_declarations(env: &Env, scope: &Scope) -> Result<Vec<InstalledDeclaration>> {
    let lock = crate::lock::load(&crate::lock::lock_path(env, scope))?;
    declarations_from_lock(env, scope, &lock)
}

fn declarations_from_lock(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
) -> Result<Vec<InstalledDeclaration>> {
    let mut found = Vec::new();
    if let Scope::Project { .. } = scope {
        let Some(project) = ProjectInstallations::open(env, scope, lock)? else {
            return Ok(found);
        };
        for name in crate::lock::skill_names(lock) {
            found.extend(
                project
                    .read(&name, false)?
                    .and_then(|installed| installed.declared(&name)),
            );
        }
    } else {
        for name in crate::lock::skill_names(lock) {
            found.extend(installed_entry(env, scope, lock, &name)?);
        }
    }
    Ok(found)
}

pub(crate) fn lapse_declarations(
    env: &Env,
    scope: &Scope,
    lock: &Lock,
) -> Result<Vec<InstalledDeclaration>> {
    let Some(project) = ProjectInstallations::open(env, scope, lock)? else {
        return Ok(Vec::new());
    };
    let names = crate::lock::skill_names(lock);
    let read = |name: &str| {
        Ok(project
            .read(name, false)?
            .and_then(|installed| installed.declared(name)))
    };
    let selected = crate::bot_instructions::select_installed(scope, lock, |name| {
        if names.contains(name) {
            read(name)
        } else {
            Ok(None)
        }
    })?;
    let mut owner = selected.map(|selection| selection.owner);
    let mut declarations = Vec::new();
    for name in names {
        if crate::bot_instructions::is_configuration_package(&name) {
            declarations.extend(owner.take_if(|candidate| candidate.name() == name));
        } else {
            declarations.extend(read(&name)?);
        }
    }
    Ok(declarations)
}

/// One name's member of [`installed_declarations`], read against a lock the
/// caller already loaded. `None` where the package declares nothing or its
/// files are gone.
pub(crate) fn installed_entry(
    env: &Env,
    scope: &Scope,
    lock: &crate::lock::Lock,
    name: &str,
) -> Result<Option<InstalledDeclaration>> {
    let Some(installed) = installed_tree(env, scope, lock, name)? else {
        return Ok(None);
    };
    Ok(installed.declared(name))
}

fn declaration_of(
    env: &Env,
    scope: &Scope,
    lock: &crate::lock::Lock,
    name: &str,
) -> Result<Option<DeclaredEffects>> {
    let Some(installed) = installed_tree(env, scope, lock, name)? else {
        return Ok(None);
    };
    match declaration(&installed.text) {
        Declaration::Effects(effects) => Ok(Some(DeclaredEffects {
            name: name.to_owned(),
            root: installed.root,
            effects: *effects,
        })),
        Declaration::Absent => Ok(None),
        Declaration::Unreadable => Err(unreadable(&installed.declaration)),
    }
}

/// The packages a lock carries, by name: the package, not any tool's copy
/// of it. A lock row is per harness, and an effect belongs to the package —
/// so both directions ask whether the NAME is in the scope, never whether
/// one tool's row is.
fn skill_names(lock: &crate::lock::Lock) -> BTreeSet<&str> {
    lock.entries
        .values()
        .filter(|entry| entry.kind == ItemKind::Skill)
        .map(|entry| entry.name.as_str())
        .collect()
}

/// A departing package's installed tree, and the declaration file read out
/// of it — a path rather than the two names, because it is what an error
/// about the declaration has to name for anyone to go and fix it.
#[derive(Debug)]
struct Installed {
    root: std::path::PathBuf,
    declaration: std::path::PathBuf,
    text: String,
}

impl Installed {
    fn declared(&self, name: &str) -> Option<InstalledDeclaration> {
        match declaration(&self.text) {
            Declaration::Effects(effects) => {
                Some(InstalledDeclaration::Declared(Box::new(DeclaredEffects {
                    name: name.to_owned(),
                    root: self.root.clone(),
                    effects: *effects,
                })))
            }
            Declaration::Absent => None,
            Declaration::Unreadable => Some(InstalledDeclaration::Unreadable {
                name: name.to_owned(),
                at: self.declaration.clone(),
            }),
        }
    }
}

/// Keep the physical package open after reading its declaration so that
/// subsequent doctrine reads use that very installation.
pub(crate) struct ProjectInstallation<'a> {
    pub(crate) launch: PathBuf,
    pub(crate) directory: HeldDirectory,
    declaration: Option<(PathBuf, Vec<u8>)>,
    rows: Vec<&'a LockEntry>,
}

impl ProjectInstallation<'_> {
    pub(crate) fn declared(&self, name: &str) -> Option<InstalledDeclaration> {
        match self.effect_input() {
            Some(installed) => installed.declared(name),
            None => Some(InstalledDeclaration::Unreadable {
                name: name.to_owned(),
                at: self.launch.join("SKILL.md"),
            }),
        }
    }

    pub(crate) fn require_recorded(&self) -> Result<()> {
        if self.rows.is_empty() {
            return Err(installation_refused(
                &self.launch,
                "no record for the named installation",
            ));
        }
        Ok(())
    }

    pub(crate) fn doctrine(&self) -> Result<&(PathBuf, Vec<u8>)> {
        self.declaration.as_ref().ok_or_else(|| {
            installation_refused(&self.launch, "installed package is missing its declaration")
        })
    }

    fn effect_input(&self) -> Option<Installed> {
        let (declaration, bytes) = self.declaration.as_ref()?;
        Some(Installed {
            root: self.launch.clone(),
            declaration: self.launch.join(declaration),
            text: String::from_utf8_lossy(bytes).into_owned(),
        })
    }
}

/// Resolve the adapter's logical installations beneath the held physical
/// project. Lock positions can confirm one of these names for verification.
pub(crate) struct ProjectInstallations<'a> {
    env: &'a Env,
    scope: &'a Scope,
    lock: &'a Lock,
    root: PathBuf,
    directory: HeldDirectory,
}

impl<'a> ProjectInstallations<'a> {
    pub(crate) fn open(env: &'a Env, scope: &'a Scope, lock: &'a Lock) -> Result<Option<Self>> {
        let Scope::Project { root } = scope else {
            return Ok(None);
        };
        let root = match crate::paths::canonical(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CoreError::io(root, error)),
        };
        let directory = match HeldDirectory::open(&root) {
            Ok(directory) => directory,
            Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(Some(Self {
            env,
            scope,
            lock,
            root,
            directory,
        }))
    }

    pub(crate) fn read_for_verification(
        &self,
        name: &str,
    ) -> Result<Option<ProjectInstallation<'a>>> {
        self.read(name, true)
    }

    fn read(&self, name: &str, keep_incomplete: bool) -> Result<Option<ProjectInstallation<'a>>> {
        let mut seen = BTreeSet::new();
        for launch in candidate_roots(self.env, self.scope, self.lock, name) {
            if !seen.insert(launch.clone()) {
                continue;
            }
            let rows = self
                .rows(name)
                .filter(|row| self.records(row, &launch))
                .collect();
            if let Some(installed) = self.read_at(name, launch, rows)?
                && (installed.declaration.is_some()
                    || (keep_incomplete && !installed.rows.is_empty()))
            {
                return Ok(Some(installed));
            }
        }
        Ok(None)
    }

    /// A split launcher dispatches to its sibling by spelling. Its dependency
    /// must have a row for that adapter location and name the selected owner.
    pub(crate) fn required_sibling(
        &self,
        owner: &ProjectInstallation<'a>,
        name: &str,
    ) -> Result<Option<ProjectInstallation<'a>>> {
        let sibling = owner.launch.with_file_name(name);
        let mut required = self
            .rows(name)
            .filter(|row| {
                row.reasons.iter().any(|reason| match reason {
                    Reason::RequiredBy { by } => {
                        owner.rows.iter().any(|row| names_installation(by, row))
                    }
                    Reason::Requested | Reason::MemberOf { .. } => false,
                })
            })
            .peekable();
        if required.peek().is_none() {
            return Ok(None);
        }
        let rows: Vec<_> = required.filter(|row| self.records(row, &sibling)).collect();
        if rows.is_empty() {
            return Err(installation_refused(
                &sibling,
                "required sibling does not match its recorded delivery",
            ));
        }
        let installed = self.read_at(name, sibling.clone(), rows)?.ok_or_else(|| {
            installation_refused(&sibling, "required sibling has no installed declaration")
        })?;
        installed.doctrine()?;
        Ok(Some(installed))
    }

    fn rows<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'a LockEntry> + 's {
        self.lock
            .entries
            .values()
            .filter(move |row| row.kind == ItemKind::Skill && row.name == name)
    }

    fn records(&self, row: &LockEntry, launch: &Path) -> bool {
        if !named_installation(self.env, self.scope, row, launch) {
            return false;
        }
        if in_place_source(self.env, self.scope, (row.kind, &row.source, &row.name)).as_deref()
            == Some(launch)
        {
            return true;
        }
        row.emitted.as_ref().is_none_or(|emitted| {
            emitted.kind == ItemKind::Skill && emitted.paths.iter().any(|path| path == launch)
        })
    }

    fn read_at(
        &self,
        name: &str,
        launch: PathBuf,
        rows: Vec<&'a LockEntry>,
    ) -> Result<Option<ProjectInstallation<'a>>> {
        let physical = self.physical(name, &launch)?;
        let Some(directory) = self.directory.directory(self.relative(&physical)?)? else {
            return Ok(None);
        };
        let mut declaration = None;
        for name in crate::render::skill::NAME_FILES {
            let path = Path::new(name);
            if let Some(bytes) = directory.read(path)? {
                declaration = Some((path.to_owned(), bytes));
                break;
            }
        }
        Ok(Some(ProjectInstallation {
            launch,
            directory,
            declaration,
            rows,
        }))
    }

    fn physical(&self, name: &str, launch: &Path) -> Result<PathBuf> {
        use crate::apply::landing::{Outside, landed_within};

        // The planner allows harness-directory links within the project. Its
        // landing rule resolves those directories but leaves a package link
        // visible so it can be checked against the adapter's shared tree.
        let landed = landed_within(Some(&self.root), Outside::Refused, launch)?;
        let Some(target) = self.directory.link(self.relative(&landed)?)? else {
            return Ok(landed);
        };
        let shared = skill_canonical(self.env, self.scope, name);
        let shared_physical = landed_within(Some(&self.root), Outside::Refused, &shared)?;
        let target = crate::paths::reduced(&target);
        if landed != shared_physical
            && [&shared, &shared_physical].into_iter().any(|expected| {
                target == *expected
                    || target == crate::fs::spelling(Some(&self.root), expected, &landed)
            })
        {
            return Ok(shared_physical);
        }
        Err(installation_refused(
            launch,
            "delivery link does not point to the named shared installation",
        ))
    }

    fn relative<'p>(&self, path: &'p Path) -> Result<&'p Path> {
        path.strip_prefix(&self.root)
            .map_err(|_| installation_refused(path, "installation is outside the project"))
    }
}

fn candidate_roots(env: &Env, scope: &Scope, lock: &Lock, name: &str) -> Vec<PathBuf> {
    let mut candidates = vec![skill_canonical(env, scope, name)];
    for row in lock
        .entries
        .values()
        .filter(|row| row.kind == ItemKind::Skill && row.name == name)
    {
        candidates.extend(harness_roots(env, scope, row));
    }
    candidates
}

fn harness_roots(env: &Env, scope: &Scope, row: &LockEntry) -> impl Iterator<Item = PathBuf> {
    let name = crate::harness::rendered_name(row.harness, &row.name);
    read_dirs(env, scope, row.harness, row.kind)
        .into_iter()
        .map(move |dir| dir.join(&name))
}

fn named_installation(env: &Env, scope: &Scope, row: &LockEntry, path: &Path) -> bool {
    path == skill_canonical(env, scope, &row.name)
        || harness_roots(env, scope, row).any(|candidate| candidate == path)
}

fn names_installation(by: &InstallRef, row: &LockEntry) -> bool {
    by.kind == row.kind
        && by.name == row.name
        && by.source == row.source
        && by.harness == row.harness
}

fn installation_refused(path: &Path, reason: &str) -> CoreError {
    CoreError::SourceEscape {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

/// A declaration that will not read stops the plan with the package still
/// installed, the same as a file that will not read at all. Calling it a
/// package that declares nothing is what leaves hook shims delegating to
/// scripts the removal has taken away, and the plan that does it previews
/// as an ordinary removal.
fn unreadable(at: &std::path::Path) -> crate::error::CoreError {
    crate::repo_effects::err(format!(
        "{}: this package's repo-effects declaration will not read, so kendex cannot tell whether it has an uninstaller to run — repair the frontmatter, then remove the package",
        at.display()
    ))
}

/// Where a departing package's tree sits on disk, and its declaration.
///
/// The shared tree first, then every directory the departing rows' own
/// tools read skills from: a copy delivery writes the package into the
/// tool's own directory and the shared tree may not exist at all, so
/// reading only `.agents/skills` found no declaration for exactly the
/// install whose scripts were about to be trashed. The first copy that
/// carries a declaration is the one whose scripts run.
///
/// Both spellings, because switching an installation off renames its
/// `SKILL.md` to `SKILL.md.disabled` and nothing disarms on that switch:
/// probing the enabled name alone read a package that was installed,
/// armed, then disabled as a package that declares nothing, and the
/// removal took its scripts out from under shims still delegating to
/// them. A tree carrying both names never installs — `desired_skill`
/// refuses it — so which one is read is not a question here.
///
/// A candidate with neither name is skipped; a candidate whose
/// declaration will not read is an error, because the alternative is to
/// call a package that declares an uninstaller a package that declares
/// nothing. Its bytes are decoded as the add side and the render decode
/// them, with U+FFFD where they are not UTF-8: the declaration is the
/// frontmatter, and a byte the render repaired is the same declaration
/// the install read.
fn installed_tree(
    env: &Env,
    scope: &Scope,
    before: &crate::lock::Lock,
    name: &str,
) -> Result<Option<Installed>> {
    if matches!(scope, Scope::Project { .. }) {
        let Some(project) = ProjectInstallations::open(env, scope, before)? else {
            return Ok(None);
        };
        return Ok(project
            .read(name, false)?
            .and_then(|installed| installed.effect_input()));
    }
    let candidates = candidate_roots(env, scope, before, name);
    for root in candidates {
        for file in crate::render::skill::NAME_FILES {
            let declaration = root.join(file);
            match std::fs::read(&declaration) {
                Ok(bytes) => {
                    return Ok(Some(Installed {
                        root,
                        declaration,
                        text: String::from_utf8_lossy(&bytes).into_owned(),
                    }));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(crate::error::CoreError::io(&declaration, error)),
            }
        }
    }
    Ok(None)
}

#[cfg(all(test, unix))]
mod tests;
