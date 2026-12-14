//! The archive before a removal. The retention duty's prune, an item's
//! close-out and the callers of the `archive` verbs each put every path
//! they are about to remove, and the records the prune drops, into one
//! private tarball under the archive root first, so nothing leaves as its
//! only copy. The root is `ORCH_ARCHIVE_ROOT`; with none set the removal
//! goes ahead and keeps no copy. A configured root is refused where a removal would take
//! the archive with it: inside the state directory, a removal root, an
//! archived path or a linked worktree, which a merge removes. A configured
//! value that is not absolute refuses here, at the write, so a verb that
//! archives nothing still runs.

use agent_runtime::record::{self, Locking};
use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use agent_runtime::settings::value_refusal;

use crate::ops::push::{self, CheckpointRelease, CheckpointSend};
use crate::settings::ARCHIVE_ROOT_KEY;
use crate::state;
use crate::state::Record;
use crate::watch::Paths;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveRoot {
    /// No `ORCH_ARCHIVE_ROOT`: the place is the operator's, so a removal
    /// keeps no copy rather than file one where nobody asked.
    Unplaced,
    /// `ORCH_ARCHIVE_ROOT`: judged against every path a removal takes
    /// before the archive is written under it.
    Configured(PathBuf),
    /// A configured value that is not an absolute path, as given: `~` and
    /// a relative path would archive under whatever directory the writer
    /// runs in.
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The branch checked out there, `None` for a detached head.
    pub branch: Option<String>,
}

const TAR_BOUND: Duration = Duration::from_secs(600);
const GIT_BOUND: Duration = Duration::from_secs(60);

fn io(operation: &'static str, path: &Path, e: std::io::Error) -> crate::Error {
    agent_runtime::Error::io(operation, path, e).into()
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> crate::Error {
    agent_runtime::Error::refused(key, fields).into()
}

pub(crate) fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The entries of `dir`, none where it does not stand.
pub(crate) fn read_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| io("read-dir", dir, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(io("read-dir", dir, e)),
    }
}

/// `path` with its longest standing prefix resolved through its links and
/// the rest joined as given, so a path not yet created compares with one
/// that stands.
pub fn resolve(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        if let Ok(resolved) = std::fs::canonicalize(&current) {
            return rest.iter().rev().fold(resolved, |out, name| out.join(name));
        }
        match (current.file_name(), current.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_owned());
                current = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The linked worktrees of `project`, the main checkout left out, in the
/// listing's order. A listing git cannot give is the failure named.
#[allow(
    clippy::disallowed_methods,
    reason = "the one read of the checkout's worktree list, which the archive root check and the item-state judgement both take, through the one runner"
)]
pub fn linked_worktrees(project: &Path) -> Result<Vec<Worktree>> {
    let cwd = project.display().to_string();
    let out = host::run_tagged(
        "archive",
        "git",
        Path::new("git"),
        "worktree-list",
        &["-C", &cwd, "worktree", "list", "--porcelain", "-z"],
        GIT_BOUND,
    )?;
    if !out.status.success() {
        return Err(agent_runtime::Error::External {
            program: "git",
            operation: "worktree-list",
            cause: host::stderr_text(&out),
        }
        .into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut trees = Vec::new();
    for record in text.split("\0\0").filter(|r| !r.is_empty()) {
        let mut path = None;
        let mut branch = None;
        for field in record.split('\0') {
            if let Some(p) = field.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = field.strip_prefix("branch refs/heads/") {
                branch = Some(b.to_owned());
            }
        }
        if let Some(path) = path {
            trees.push(Worktree { path, branch });
        }
    }
    Ok(trees.into_iter().skip(1).collect())
}

/// Where under the root `project`'s archives are filed.
fn oversee(project: &Path) -> PathBuf {
    PathBuf::from(name_of(project)).join("oversee")
}

/// The archive root for a destination `suffix` under it, `None` where none
/// is placed. A configured root is judged against `removed` first, the
/// paths the caller's removal takes, and `project`'s linked worktrees.
fn judged(
    root: &ArchiveRoot,
    suffix: &Path,
    project: &Path,
    removed: &[&Path],
) -> Result<Option<PathBuf>> {
    match root {
        ArchiveRoot::Unplaced => Ok(None),
        ArchiveRoot::Configured(configured) => {
            check_root(configured, &configured.join(suffix), project, removed)?;
            Ok(Some(configured.clone()))
        }
        ArchiveRoot::Invalid(value) => {
            Err(crate::Error::from(value_refusal(ARCHIVE_ROOT_KEY, value)))
        }
    }
}

/// A configured root a removal would take along is refused before anything
/// is written under it.
fn check_root(root: &Path, dir: &Path, project: &Path, removed: &[&Path]) -> Result<()> {
    let root_resolved = resolve(root);
    let dir_resolved = resolve(dir);
    let mut excluded: Vec<PathBuf> = removed.iter().map(|p| resolve(p)).collect();
    excluded.extend(
        linked_worktrees(project)?
            .into_iter()
            .map(|tree| resolve(&tree.path)),
    );
    for taken in excluded {
        if [&root_resolved, &dir_resolved]
            .iter()
            .any(|kept| kept.starts_with(&taken))
        {
            return Err(refused(
                "archive-root-overlap",
                &[
                    ("path", &root.display().to_string()),
                    ("removed", &taken.display().to_string()),
                ],
            ));
        }
    }
    Ok(())
}

fn suffix() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut n = RandomState::new().build_hasher().finish();
    (0..6)
        .map(|_| {
            let c = ALPHABET[(n % ALPHABET.len() as u64) as usize] as char;
            n /= ALPHABET.len() as u64;
            c
        })
        .collect()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the archive stage's exclusive creation under the archive directory, its mode set as the private scratch it is"
)]
fn stage_dir(dir: &Path, stem: &str) -> Result<PathBuf> {
    loop {
        let stage = dir.join(format!("{stem}-{}", suffix()));
        match std::fs::create_dir(&stage) {
            Ok(()) => {
                std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| io("chmod", &stage, e))?;
                return Ok(stage);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io("mkdir", &stage, e)),
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix("/").unwrap_or(path).display().to_string()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the archive's one build: the listing and the records written into the stage, the tarball through the one runner, its mode set as the private file it is"
)]
fn build(stage: &Path, tarball: &Path, records: Option<&Value>, paths: &[PathBuf]) -> Result<()> {
    let mut listing = String::new();
    if let Some(records) = records {
        let file = stage.join("records.json");
        let mut text = serde_json::to_string(records)?;
        text.push('\n');
        std::fs::write(&file, text).map_err(|e| io("write", &file, e))?;
        listing.push_str(&relative(&file));
        listing.push('\n');
    }
    for path in paths {
        listing.push_str(&relative(path));
        listing.push('\n');
    }
    let list = stage.join("paths");
    std::fs::write(&list, listing).map_err(|e| io("write", &list, e))?;
    let tarball_text = tarball.display().to_string();
    let list_text = list.display().to_string();
    let out = host::run_tagged(
        "archive",
        "tar",
        Path::new("tar"),
        "archive",
        &["-czf", &tarball_text, "-C", "/", "-T", &list_text],
        TAR_BOUND,
    )?;
    if !out.status.success() {
        return Err(agent_runtime::Error::External {
            program: "tar",
            operation: "archive",
            cause: host::stderr_text(&out),
        }
        .into());
    }
    std::fs::set_permissions(tarball, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| io("chmod", tarball, e))
}

/// Write one archive under `root` for `project`: `<root>/<project
/// name>/oversee/<stem>-<suffix>.tgz`, holding `records` as `records.json`
/// where given and every path in `paths`, each as it stands on disk. A
/// build that fails leaves no partial tarball. `removal_root` is the
/// directory the removal acts in, which a configured root may not share.
/// `None` where no root is placed: nothing is written.
pub fn write(
    root: &ArchiveRoot,
    project: &Path,
    removal_root: &Path,
    stem: &str,
    records: Option<&Value>,
    paths: &[PathBuf],
) -> Result<Option<PathBuf>> {
    archived(root, project, &[removal_root], stem, records, paths)
        .map(|written| written.map(|(_, tarball)| tarball))
}

/// [`write`] for a removal out of each of `removal_roots`: the archive's
/// directory and the tarball.
#[allow(
    clippy::disallowed_methods,
    reason = "the archive directory made under the root and the stage removed once the tarball stands or the build failed"
)]
fn archived(
    root: &ArchiveRoot,
    project: &Path,
    removal_roots: &[&Path],
    stem: &str,
    records: Option<&Value>,
    paths: &[PathBuf],
) -> Result<Option<(PathBuf, PathBuf)>> {
    let suffix = oversee(project);
    let mut removed = removal_roots.to_vec();
    removed.extend(paths.iter().map(PathBuf::as_path));
    let Some(root) = judged(root, &suffix, project, &removed)? else {
        return Ok(None);
    };
    let dir = root.join(suffix);
    std::fs::create_dir_all(&dir).map_err(|e| io("mkdir", &dir, e))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| io("chmod", &dir, e))?;
    let stage = stage_dir(&dir, stem)?;
    let tarball = PathBuf::from(format!("{}.tgz", stage.display()));
    let built = build(&stage, &tarball, records, paths);
    let _ = std::fs::remove_dir_all(&stage);
    if let Err(e) = built {
        let _ = std::fs::remove_file(&tarball);
        return Err(e);
    }
    Ok(Some((dir, tarball)))
}

/// The archive verbs, for the callers that remove files outside any state
/// verb: the mailbox's compaction archives the rows it drops through
/// `write`, and the SSH provider's close-out files a hosted clone's records
/// under `root`. Each judges a configured root against the state directory
/// too, which the retention pass removes from.
#[derive(Debug, clap::Subcommand)]
pub enum Verb {
    /// Archive PATHS before the caller removes them from its removal root,
    /// filed under the project's name; the reply is `{archive, dir}`, both
    /// null where no root is placed.
    Write {
        /// The checkout the archive is filed for, by its directory's name;
        /// a configured root may not sit in one of its linked worktrees.
        #[arg(long)]
        project: PathBuf,
        /// The directory the caller's removal acts in.
        #[arg(long)]
        removal_root: PathBuf,
        /// The tarball's name before its unique suffix.
        #[arg(long)]
        stem: String,
        /// The paths archived, each as it stands; a relative path is the
        /// caller's working directory's.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// The archive root a caller files under SUFFIX; the reply is `{root}`,
    /// null where none is placed.
    Root {
        #[arg(long)]
        suffix: PathBuf,
    },
}

/// Run one archive verb under `settings`: its archive root, its state
/// directory and the project the caller runs in.
pub fn verb(verb: Verb, settings: &crate::settings::Settings) -> Result<Value> {
    let state_dir = settings.state_dir.as_path();
    match verb {
        Verb::Write {
            project,
            removal_root,
            stem,
            paths,
        } => {
            let cwd = std::env::current_dir().map_err(|e| io("cwd", Path::new("."), e))?;
            let paths: Vec<PathBuf> = paths.iter().map(|path| cwd.join(path)).collect();
            let written = archived(
                &settings.archive_root,
                &project,
                &[&removal_root, state_dir],
                &stem,
                None,
                &paths,
            )?;
            let (dir, archive) = written.unzip();
            Ok(serde_json::json!({"archive": archive, "dir": dir}))
        }
        Verb::Root { suffix } => {
            let root = judged(
                &settings.archive_root,
                &suffix,
                &settings.roots.project,
                &[state_dir],
            )?;
            Ok(serde_json::json!({ "root": root }))
        }
    }
}

/// Remove each path, a file or a tree, then read each back: a path still
/// standing or one that cannot be read is the failure named, so a removal
/// never reports more than the disk shows.
#[allow(
    clippy::disallowed_methods,
    reason = "the one removal of what an archive already holds, each path read back three-valued after"
)]
pub fn remove(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        let outcome = match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
            Ok(_) => std::fs::remove_file(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => Err(e),
        };
        outcome.map_err(|e| io("remove", path, e))?;
    }
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(refused(
                    "remove-incomplete",
                    &[("path", &path.display().to_string())],
                ));
            }
            Err(e) => {
                return Err(refused(
                    "remove-unreadable",
                    &[
                        ("path", &path.display().to_string()),
                        ("cause", &e.to_string()),
                    ],
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CloseOut {
    /// The archive holding every path below, the lane mailbox and each
    /// standing `--archive` path; `None` where there was nothing to remove
    /// and no such path.
    pub archive: Option<PathBuf>,
    pub removed: Vec<PathBuf>,
}

/// The close-out time and the optional pull request that the verified workflow
/// completed. Plain state cleanup supplies only its time.
pub struct CloseOutDelivery {
    now: u64,
    stamp: state::CloseOutStamp,
    worktree_cli: PathBuf,
}

struct ReleaseSite<'a> {
    project: &'a Path,
    path: &'a Path,
    item: &'a str,
    locking: Locking,
}

const CHECKPOINT_RELEASE: &str = "review_checkpoint_release";

fn record_close_stamp(doc: &mut record::Document, stamp: &Value) {
    for key in [
        state::CLOSED_OUT_AT,
        state::CLOSE_OUT_DELIVERY,
        state::CLOSE_OUT_ATTEMPT,
    ] {
        record::set(doc, key, stamp[key].clone());
    }
}

#[derive(Serialize, Deserialize)]
struct CheckpointJournal {
    delivery: state::BoxDelivery,
    entries: Vec<CheckpointEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CheckpointEntry {
    reference: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    send: Option<CheckpointSend>,
    #[serde(flatten)]
    outcome: CheckpointRelease,
}

impl CheckpointJournal {
    fn remember(&mut self, entry: CheckpointEntry) {
        if let Some(prior) = self
            .entries
            .iter_mut()
            .find(|row| row.reference == entry.reference && row.send == entry.send)
        {
            if prior.outcome != CheckpointRelease::Deleted
                && (prior.outcome != CheckpointRelease::Absent
                    || entry.outcome == CheckpointRelease::Deleted)
            {
                *prior = entry;
            }
        } else {
            self.entries.push(entry);
        }
    }

    /// Settles each send of a save ref other than the one the record now
    /// selects there, before any release reads the journal. A save can
    /// repeat its ref's head under a lease on it, so an older send's
    /// release would delete the later save.
    fn supersede_saves(&mut self, sends: impl Iterator<Item = push::RoundRef>) {
        let selected: BTreeMap<_, _> = sends
            .filter(|round| round.moves)
            .map(|round| (round.reference, round.send.ok()))
            .collect();
        for entry in &mut self.entries {
            let Some(newest) = selected.get(&entry.reference) else {
                continue;
            };
            if entry.send.is_none() || entry.send == *newest {
                continue;
            }
            match entry.outcome {
                CheckpointRelease::Deleted
                | CheckpointRelease::Absent
                | CheckpointRelease::Superseded => {}
                CheckpointRelease::Pending
                | CheckpointRelease::Unconfirmed { .. }
                | CheckpointRelease::Kept { .. } => {
                    entry.outcome = CheckpointRelease::Superseded;
                }
            }
        }
    }
}

/// The item's journal, its live record's copy over the retained receipt's.
/// Only a live record still names the item's round sends.
fn checkpoint_journal(
    path: &Path,
    item: &str,
    live: Option<&record::Document>,
    retained: Option<&record::Document>,
    expected: Option<&state::BoxDelivery>,
) -> Result<Option<CheckpointJournal>> {
    let mut journal: Option<CheckpointJournal> = None;
    for doc in [retained, live].into_iter().flatten() {
        let Some(previous) = record::field::<CheckpointJournal>(path, doc, CHECKPOINT_RELEASE)?
            .filter(|prior| expected.is_none_or(|delivery| prior.delivery.same_pull(delivery)))
        else {
            continue;
        };
        if let Some(current) = journal
            .as_mut()
            .filter(|current| previous.delivery.same_pull(&current.delivery))
        {
            for entry in previous.entries {
                current.remember(entry);
            }
            current.run = previous.run;
        } else {
            journal = Some(previous);
        }
    }
    if let (Some(journal), Some(doc)) = (journal.as_mut(), live) {
        journal.supersede_saves(push::round_sends(path, doc, item));
    }
    Ok(journal)
}

#[allow(
    clippy::disallowed_methods,
    reason = "checkpoint intent and results replace the record under its item lock"
)]
fn save_close_doc(path: &Path, doc: record::Document) -> Result<()> {
    record::replace_atomically(path, &Value::Object(doc))?;
    Ok(())
}

fn save_confined_stamp(path: &Path, mut doc: record::Document, stamp: &Value) -> Result<()> {
    record_close_stamp(&mut doc, stamp);
    if let Some(release) = stamp.get(CHECKPOINT_RELEASE) {
        record::set(&mut doc, CHECKPOINT_RELEASE, release.clone());
    } else {
        record::delete(&mut doc, CHECKPOINT_RELEASE);
    }
    save_close_doc(path, doc)
}

fn store_checkpoint_journal(doc: &mut record::Document, journal: &CheckpointJournal) -> Result<()> {
    record::set(doc, CHECKPOINT_RELEASE, serde_json::to_value(journal)?);
    Ok(())
}

/// A checkout can close by hand without a fleet record. Its PR must still
/// pass the GitHub reader's own-lane check for the item named by the close.
#[allow(
    clippy::disallowed_methods,
    reason = "the checkpoint effect reads the fleet's bound PR before asking GitHub about the merge"
)]
fn checkpoint_merge(
    project: &Path,
    record: &Path,
    item: &str,
    delivery: &state::BoxDelivery,
) -> Result<Option<u64>> {
    let fleet = state::dir_of(record)
        .map(record::fleet_path)
        .map(|path| -> Result<_> {
            state::load(&path)?
                .map(|snapshot| state::FleetState::view(&path, &snapshot.doc))
                .transpose()
        })
        .transpose()?
        .flatten();
    let lane = fleet
        .as_ref()
        .and_then(|fleet| fleet.lanes.iter().find(|lane| lane.item == item));
    let standalone;
    let lane = match lane {
        Some(lane) => lane,
        None => {
            standalone = serde_json::from_value::<state::Lane>(serde_json::json!({
                "item": item, "repo": delivery.repo, "status": "running"
            }))?;
            &standalone
        }
    };
    let phase = fleet
        .as_ref()
        .and_then(|fleet| crate::ops::cycle::phase_window(lane, &fleet.fleet_log));
    // The release transport binds only public GitHub origins.
    crate::watch::github::recovered_origin_merge_at(project, lane, phase, delivery)
}

impl CloseOutDelivery {
    pub fn new(
        now: u64,
        delivery: Option<state::BoxDelivery>,
        attempt: Option<String>,
        worktree_cli: PathBuf,
    ) -> Self {
        let mut stamp = state::CloseOutStamp::from(now);
        stamp.close_out_delivery = delivery;
        stamp.close_out_attempt = attempt;
        Self {
            now,
            stamp,
            worktree_cli,
        }
    }

    fn missing_receipt(&self, item: &str) -> crate::Error {
        refused("close-out-receipt-missing", &[("item", item)])
    }

    /// The named release owns the receipt flock across preparation and Git.
    /// It takes the item lock only to prepare, settle and finish the close.
    #[allow(
        clippy::disallowed_methods,
        reason = "the receipt flock excludes named replays without holding the item lock during Git"
    )]
    fn complete_release<T, R>(
        &self,
        site: ReleaseSite<'_>,
        delivery: &state::BoxDelivery,
        prepare: impl FnOnce(&record::Document) -> Result<(T, Option<PathBuf>)>,
        finish: impl FnOnce(T, &Path, record::Document, Value) -> Result<R>,
    ) -> Result<R> {
        record::locked(
            &close_out_receipt(site.path),
            Locking {
                wait: site.locking.wait,
                ..Locking::FLOCK
            },
            || self.release_held(site, delivery, prepare, finish),
        )
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the release reads the live state or its retained receipt under the item lock"
    )]
    fn release_held<T, R>(
        &self,
        site: ReleaseSite<'_>,
        delivery: &state::BoxDelivery,
        prepare: impl FnOnce(&record::Document) -> Result<(T, Option<PathBuf>)>,
        finish: impl FnOnce(T, &Path, record::Document, Value) -> Result<R>,
    ) -> Result<R> {
        let ReleaseSite {
            project,
            path,
            item,
            locking,
        } = site;
        let receipt = close_out_receipt(path);
        let run = agent_runtime::journal::Env::system()?.round_id();
        let plan = record::locked(path, locking, || -> Result<_> {
            let live = state::load(path)?.map(|snapshot| snapshot.doc);
            let retained = state::load(&receipt)?.map(|snapshot| snapshot.doc);
            let journal =
                checkpoint_journal(path, item, live.as_ref(), retained.as_ref(), Some(delivery))?;
            let target = if live.is_some() { path } else { &receipt };
            let mut doc = live.or(retained).unwrap_or_default();
            let previous = read_close_stamp(target, &doc)?;
            let previous_named = previous
                .as_ref()
                .filter(|stamp| stamp.close_out_delivery.is_some());
            let attempt = &self.stamp.close_out_attempt;
            let same_stamp = previous_named.filter(|prior| {
                prior
                    .close_out_delivery
                    .as_ref()
                    .is_some_and(|found| found.same_pull(delivery))
                    && (&prior.close_out_attempt == attempt
                        || (target == receipt && attempt.is_none()))
            });
            if target == receipt
                && same_stamp.is_none()
                && (previous_named.is_some_and(|prior| &prior.close_out_attempt == attempt)
                    || (attempt.is_none() && (previous_named.is_some() || journal.is_none())))
            {
                return Err(self.missing_receipt(item));
            }
            let prepared = prepare(&doc)?;
            let stamp = serde_json::to_value(same_stamp.unwrap_or(&self.stamp))?;
            let mut journal = journal.unwrap_or_else(|| CheckpointJournal {
                delivery: delivery.clone(),
                entries: Vec::new(),
                run: None,
            });
            if target == path {
                for push::RoundRef {
                    reference, send, ..
                } in push::round_sends(path, &doc, item)
                {
                    let (send, outcome) = match send {
                        Ok(send) => (Some(send), CheckpointRelease::Pending),
                        Err(cause) => (None, CheckpointRelease::kept(cause)),
                    };
                    if !journal
                        .entries
                        .iter()
                        .any(|entry| entry.reference == reference && entry.send == send)
                    {
                        journal.entries.push(CheckpointEntry {
                            reference,
                            send,
                            outcome,
                        });
                    }
                }
            }
            let candidates: Vec<_> = journal
                .entries
                .iter_mut()
                .filter_map(|entry| {
                    let send = entry.send.as_ref()?;
                    if same_stamp.is_some() && !entry.outcome.unsettled() {
                        return None;
                    }
                    match entry.outcome {
                        CheckpointRelease::Deleted
                        | CheckpointRelease::Absent
                        | CheckpointRelease::Superseded => None,
                        CheckpointRelease::Pending
                        | CheckpointRelease::Unconfirmed { .. }
                        | CheckpointRelease::Kept { .. } => {
                            entry.outcome = CheckpointRelease::Pending;
                            Some(send.clone())
                        }
                    }
                })
                .collect();
            // Pending work must not publish a new completion or erase an existing one.
            journal.run = Some(run.clone());
            store_checkpoint_journal(&mut doc, &journal)?;
            save_close_doc(target, doc)?;
            Ok((prepared, target, stamp, candidates))
        })?;
        let ((prepared, archive), target, mut stamp, candidates) = plan;
        let merge = if candidates.is_empty() {
            Ok(None)
        } else {
            checkpoint_merge(project, path, item, delivery)
        };
        let superseded = || {
            let archive = archive.as_deref().map(Path::to_string_lossy);
            let mut fields = vec![("item", item)];
            fields.extend(archive.as_deref().map(|path| ("archive", path)));
            refused("checkpoint-release-superseded", &fields)
        };
        let current = || -> Result<_> {
            if target != path && state::load(path)?.is_some() {
                return Err(superseded());
            }
            let doc = state::load(target)?.ok_or_else(superseded)?.doc;
            let journal = record::field::<CheckpointJournal>(target, &doc, CHECKPOINT_RELEASE)?
                .filter(|journal| {
                    journal.run.as_ref() == Some(&run) && journal.delivery.same_pull(delivery)
                })
                .ok_or_else(superseded)?;
            Ok((doc, journal))
        };
        for send in candidates {
            // Plain close or a newer replay can supersede the intent while the merge read runs.
            record::locked(path, locking, || current().map(|_| ()))?;
            let outcome = match &merge {
                Ok(Some(at)) if send.sent_at < *at => {
                    send.release(project, &self.worktree_cli, item, delivery)
                }
                Ok(Some(_)) => CheckpointRelease::kept("send-after-merge"),
                Ok(None) => CheckpointRelease::kept("merge-unproven"),
                Err(error) => {
                    CheckpointRelease::unconfirmed(format!("merge-unread: {}", error.key()))
                }
            };
            record::locked(path, locking, || -> Result<()> {
                let (mut doc, mut journal) = match current() {
                    Ok(current) => current,
                    Err(error) => {
                        if outcome == CheckpointRelease::Deleted {
                            preserve_confirmed_delete(path, &receipt, delivery, &send)?;
                        }
                        return Err(error);
                    }
                };
                let entry = journal
                    .entries
                    .iter_mut()
                    .find(|entry| {
                        entry.reference == send.reference
                            && entry.send.as_ref() == Some(&send)
                            && entry.outcome == CheckpointRelease::Pending
                    })
                    .ok_or_else(superseded)?;
                entry.outcome = outcome;
                store_checkpoint_journal(&mut doc, &journal)?;
                save_close_doc(target, doc)
            })?;
        }
        record::locked(path, locking, || {
            let (doc, mut journal) = current()?;
            journal.run = None;
            if !journal.entries.is_empty() {
                stamp[CHECKPOINT_RELEASE] = serde_json::to_value(journal)?;
            }
            finish(prepared, target, doc, stamp)
        })
    }

    /// A confined lane can publish completion in its live record or receipt.
    #[allow(
        clippy::disallowed_methods,
        reason = "the confined close writes the standing item record under its lock"
    )]
    pub fn stamp_confined(
        &self,
        project: &Path,
        path: &Path,
        item: &str,
        locking: Locking,
    ) -> Result<()> {
        if let Some(delivery) = &self.stamp.close_out_delivery {
            return self.complete_release(
                ReleaseSite {
                    project,
                    path,
                    item,
                    locking,
                },
                delivery,
                |_| Ok(((), None)),
                |(), target, doc, stamp| save_confined_stamp(target, doc, &stamp),
            );
        }
        record::locked(path, locking, || -> Result<()> {
            let doc = state::load(path)?
                .ok_or_else(|| self.missing_receipt(item))?
                .doc;
            if let Some(receipt) = self.archive_receipt(path, item, Some(&doc), None)? {
                save_confined_stamp(path, doc, &receipt)?;
            }
            Ok(())
        })
    }

    fn archive_receipt(
        &self,
        path: &Path,
        item: &str,
        live: Option<&record::Document>,
        retained: Option<&record::Document>,
    ) -> Result<Option<Value>> {
        let existing = live
            .or(retained)
            .map(|doc| read_close_stamp(path, doc))
            .transpose()?
            .flatten();
        let mut journal = checkpoint_journal(path, item, live, retained, None)?;
        if live.is_none()
            && journal.as_ref().is_none_or(|journal| {
                journal.run.is_none()
                    && !journal
                        .entries
                        .iter()
                        .any(|entry| entry.outcome == CheckpointRelease::Pending)
            })
        {
            return Ok(None);
        }
        let mut stamp = serde_json::to_value(existing.as_ref().unwrap_or(&self.stamp))?;
        if let Some(journal) = &mut journal {
            journal.run = None;
            for entry in &mut journal.entries {
                if entry.outcome == CheckpointRelease::Pending {
                    entry.outcome = CheckpointRelease::unconfirmed("release-interrupted");
                }
            }
            stamp[CHECKPOINT_RELEASE] = serde_json::to_value(journal)?;
        }
        Ok(Some(stamp))
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "archive can move an in-flight release's matching send to the retained receipt"
)]
fn preserve_confirmed_delete(
    path: &Path,
    receipt: &Path,
    delivery: &state::BoxDelivery,
    send: &CheckpointSend,
) -> Result<()> {
    for target in [path, receipt] {
        let Some(snapshot) = state::load(target)? else {
            continue;
        };
        let mut doc = snapshot.doc;
        if let Some(mut journal) =
            record::field::<CheckpointJournal>(target, &doc, CHECKPOINT_RELEASE)?
                .filter(|journal| journal.delivery.same_pull(delivery))
            && let Some(entry) = journal.entries.iter_mut().find(|entry| {
                entry.reference == send.reference && entry.send.as_ref() == Some(send)
            })
        {
            entry.outcome = CheckpointRelease::Deleted;
            store_checkpoint_journal(&mut doc, &journal)?;
            return save_close_doc(target, doc);
        }
    }
    Ok(())
}

fn read_close_stamp(path: &Path, doc: &record::Document) -> Result<Option<state::CloseOutStamp>> {
    let Some(closed_out_at) = record::field(path, doc, state::CLOSED_OUT_AT)? else {
        return Ok(None);
    };
    Ok(Some(state::CloseOutStamp {
        closed_out_at,
        close_out_delivery: record::field(path, doc, state::CLOSE_OUT_DELIVERY)?,
        close_out_attempt: record::field(path, doc, state::CLOSE_OUT_ATTEMPT)?,
    }))
}

impl From<u64> for CloseOutDelivery {
    fn from(now: u64) -> Self {
        Self::new(now, None, None, PathBuf::new())
    }
}

/// One receipt per item, kept beside its retained lock across no-op retries.
pub(crate) fn close_out_receipt(record: &Path) -> PathBuf {
    record.with_file_name("close-out.json")
}

/// An item's close-out, its explicit end: every entry [`lane_paths`] names
/// leaves, whatever its age, except the receipt and the record's locks
/// ([`without_record_locks`]). The archive holds the removed entries, the lane mailbox,
/// which no close-out removes, and each `extra` path that stands, which the
/// caller removes after. The archive's `records.json` declares each path
/// it packs as `members`, role `state` for the item's record and `along`
/// for the rest, so its reader never chooses among nested copies of the
/// record. Nothing is removed until the archive stands. The lane status
/// file stays with the worktree.
///
/// The snapshot and the removal run under the item record's lock
/// ([`records_locked`]). A close of an existing state directory takes the
/// item lock before enumerating files, including when the live state is absent.
pub fn close_out(
    root: &ArchiveRoot,
    project: &Path,
    state_dir: &Path,
    item: &str,
    extra: &[PathBuf],
    locking: Locking,
    close: impl Into<CloseOutDelivery>,
) -> Result<CloseOut> {
    let close = close.into();
    let paths = if stands(state_dir)? {
        let paths = Paths::of(&record::fleet_path(state_dir))?;
        // A caller may name another checkout's linked tmp directly.
        let keep_status = state_dir.ends_with("tmp")
            || paths.dir.ends_with("tmp")
            || paths.dir == resolve(&project.join("tmp"));
        Some(CloseOutPaths { paths, keep_status })
    } else {
        None
    };
    let state_dir = paths
        .as_ref()
        .map_or(state_dir, |site| site.paths.dir.as_path());
    let record = state::item_path(state_dir, item);
    if let Some(delivery) = &close.stamp.close_out_delivery {
        if paths.is_none() {
            return Err(close.missing_receipt(item));
        }
        return close.complete_release(
            ReleaseSite {
                project,
                path: &record,
                item,
                locking,
            },
            delivery,
            |doc| {
                let prepared = prepare_close_out(
                    root,
                    project,
                    state_dir,
                    paths.as_ref(),
                    item,
                    extra,
                    close.now,
                )?;
                let archive = prepared.archive.clone();
                let archived_state = archive.is_some().then(|| state_before_release(doc.clone()));
                Ok(((prepared, archived_state), archive))
            },
            |(prepared, archived_state), _, doc, stamp| {
                if archived_state.is_some_and(|archived| archived != state_before_release(doc)) {
                    return Err(refused("close-out-record-changed", &[("item", item)]));
                }
                prepared.finish(Some(stamp))
            },
        );
    }
    let held = paths
        .as_ref()
        .map(|_| record)
        .into_iter()
        .collect::<Vec<_>>();
    records_locked(&held, locking, |unlocked| {
        match unlocked.into_iter().next() {
            Some((_, cause)) => Err(cause),
            None => close_out_held(
                root,
                project,
                state_dir,
                paths.as_ref(),
                item,
                extra,
                &close,
            ),
        }
    })
}

/// The records [`records_locked`] could not lock, each with the failure
/// its acquisition named.
pub type Unlocked = Vec<(PathBuf, crate::Error)>;

/// Run `f` holding the lock of each item record in `records`, the lock
/// every writer of the record takes, so a write in flight lands before `f`
/// reads the record, or finds no record after. The locks are taken in path
/// order, so two holders of overlapping sets never wait on each other. A
/// record whose lock cannot be taken within the wait, a writer's or a
/// stale mutex's, is handed to `f` as unlocked with its cause rather than
/// failing the rest: `f` leaves it alone or refuses.
#[allow(
    clippy::disallowed_methods,
    reason = "a removal of item records takes the locks every writer of those records takes, around its snapshot and its removal"
)]
pub fn records_locked<'a, R>(
    records: &[PathBuf],
    locking: Locking,
    f: impl FnOnce(Unlocked) -> Result<R> + 'a,
) -> Result<R> {
    type Body<'a, R> = Box<dyn FnOnce(Unlocked) -> Result<R> + 'a>;
    fn hold<'a, R>(
        records: &[PathBuf],
        locking: Locking,
        unlocked: Unlocked,
        f: Body<'a, R>,
    ) -> Result<R> {
        let Some((first, rest)) = records.split_first() else {
            return f(unlocked);
        };
        let body = std::cell::Cell::new(Some(f));
        let carried = std::cell::Cell::new(Some(unlocked));
        let held = record::locked(first, locking, || match (body.take(), carried.take()) {
            (Some(f), Some(unlocked)) => hold(rest, locking, unlocked, f),
            _ => unreachable!("the lock runs its body once"),
        });
        match (held, body.take(), carried.take()) {
            (Err(cause), Some(f), Some(mut unlocked)) => {
                unlocked.push((first.clone(), cause));
                hold(rest, locking, unlocked, f)
            }
            (held, _, _) => held,
        }
    }
    let mut sorted = records.to_vec();
    sorted.sort();
    sorted.dedup();
    hold(&sorted, locking, Vec::new(), Box::new(f))
}

/// `paths` without the lock file and the mutex directory of each of
/// `records`: the lock pathname stays, since a writer locks it with no
/// check that the inode it holds is still the one the pathname names; a
/// waiter on an unlinked inode and a writer on a new one would both hold
/// "the" lock once the key is created again.
pub fn without_record_locks(paths: Vec<PathBuf>, records: &[PathBuf]) -> Vec<PathBuf> {
    let locks: Vec<PathBuf> = records
        .iter()
        .flat_map(|r| {
            [
                agent_runtime::record::lock_path(r),
                agent_runtime::record::mutex_path(r),
            ]
        })
        .collect();
    paths.into_iter().filter(|p| !locks.contains(p)).collect()
}

fn stands(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io("read", path, e)),
    }
}

/// Whether `name` carries `item` as a whole token, `(^|[-_.])ITEM([-_.]|$)`,
/// so no file of an item whose key extends it.
pub(crate) fn names_item(name: &str, item: &str) -> bool {
    let boundary = |c: Option<char>| c.is_none_or(|c| matches!(c, '-' | '_' | '.'));
    name.match_indices(item).any(|(at, _)| {
        boundary(name[..at].chars().next_back()) && boundary(name[at + item.len()..].chars().next())
    })
}

/// Whether a direct entry of the state directory named `name` that names
/// `item` is one of the item's records rather than a caller's own: a file
/// that does not begin with the key and a `-` or `_`, or a directory that
/// begins with the key and a `.`. The item's records there are files named
/// `ITEM.<kind>` or after their kind (`lane-status-ITEM.md`), and a run
/// directory `ITEM.<kind>`; a folder a person saved a lane's last mail in,
/// `ITEM-final/` or `final-ITEM/`, is theirs.
fn items_record(name: &str, item: &str, directory: bool) -> bool {
    let rest = name.strip_prefix(item);
    if directory {
        rest.is_some_and(|rest| rest.starts_with('.'))
    } else {
        !rest.is_some_and(|rest| rest.starts_with('-') || rest.starts_with('_'))
    }
}

/// The entries of the state directory that are `item`'s: each entry of its
/// own folder, each direct entry named for it and each file under
/// `handoffs/` named for it, but the mailbox, the fleet's and the runner's
/// own records (the runner's share the log's stem), the status file in
/// checkout scratch and a caller's own entries ([`items_record`]).
fn lane_paths(site: &CloseOutPaths, item: &str) -> Result<Vec<PathBuf>> {
    let paths = &site.paths;
    let fleet_name = name_of(&paths.state);
    let fleet_lock = format!("{fleet_name}.lock");
    let runner = paths.runner_prefix();
    let lane_status = state::status_file_name(item);
    let mut out = read_dir(&state::item_dir(&paths.dir, item))?;
    for entry in read_dir(&paths.dir)? {
        let name = name_of(&entry);
        if name == fleet_name
            || name == fleet_lock
            || name.starts_with(&runner)
            || name == "lane-mail"
            || (site.keep_status && name == lane_status)
            || entry == state::items_dir(&paths.dir)
        {
            continue;
        }
        if name == "handoffs" {
            for file in read_dir(&entry)? {
                if names_item(&name_of(&file), item) {
                    out.push(file);
                }
            }
            continue;
        }
        if names_item(&name, item) {
            let directory = std::fs::symlink_metadata(&entry)
                .map_err(|e| io("read", &entry, e))?
                .is_dir();
            if items_record(&name, item, directory) {
                out.push(entry);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn state_before_release(mut doc: record::Document) -> record::Document {
    record::delete(&mut doc, CHECKPOINT_RELEASE);
    doc
}

struct PreparedCloseOut {
    record: PathBuf,
    targets: Vec<PathBuf>,
    archive: Option<PathBuf>,
}

struct CloseOutPaths {
    paths: Paths,
    keep_status: bool,
}

fn prepare_close_out(
    root: &ArchiveRoot,
    project: &Path,
    state_dir: &Path,
    paths: Option<&CloseOutPaths>,
    item: &str,
    extra: &[PathBuf],
    now: u64,
) -> Result<PreparedCloseOut> {
    let mut evidence = Vec::new();
    let mut targets = Vec::new();
    let record = state::item_path(state_dir, item);
    let receipt = close_out_receipt(&record);
    if let Some(paths) = paths {
        for path in
            without_record_locks(lane_paths(paths, item)?, &[record.clone(), receipt.clone()])
        {
            if path == receipt {
                continue;
            }
            targets.push(path.clone());
            evidence.push(path);
        }
        let mailbox = paths.paths.dir.join("lane-mail").join(item);
        if std::fs::symlink_metadata(&mailbox).is_ok() {
            evidence.push(mailbox);
        }
    }
    let mut standing = 0;
    for path in extra {
        if stands(path)? {
            evidence.push(path.clone());
            standing += 1;
        }
    }
    let archive = if targets.is_empty() && standing == 0 {
        None
    } else {
        let members: Vec<Value> = evidence
            .iter()
            .map(|path| {
                let role = if *path == record { "state" } else { "along" };
                serde_json::json!({"path": relative(path), "role": role})
            })
            .collect();
        write(
            root,
            project,
            state_dir,
            &format!("close-{item}-{now}"),
            Some(&serde_json::json!({ "members": members })),
            &evidence,
        )?
    };
    Ok(PreparedCloseOut {
        record,
        targets,
        archive,
    })
}

impl PreparedCloseOut {
    #[allow(
        clippy::disallowed_methods,
        reason = "the receipt is published under the item lock after local close effects"
    )]
    fn finish(self, stamp: Option<Value>) -> Result<CloseOut> {
        let Self {
            record,
            mut targets,
            archive,
        } = self;
        let state = targets.iter().position(|path| *path == record);
        if let Some(index) = state {
            targets.remove(index);
        }
        let removed = remove(&targets).and_then(|()| {
            if let Some(stamp) = stamp {
                record::replace_atomically(&close_out_receipt(&record), &stamp)?;
            }
            if state.is_some() {
                // Keep the unlink last so a crash leaves either the state or its receipt.
                remove(std::slice::from_ref(&record))?;
                targets.push(record);
            }
            Ok(())
        });
        if let Err(e) = removed {
            let kept = archive
                .as_ref()
                .map_or_else(|| "none".to_owned(), |a| a.display().to_string());
            return Err(refused(
                "remove-failed",
                &[("kept", &kept), ("cause", &e.to_string())],
            ));
        }
        targets.sort();
        Ok(CloseOut {
            archive,
            removed: targets,
        })
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "plain close reads the item and retained receipt under the lock for archive"
)]
fn close_out_held(
    root: &ArchiveRoot,
    project: &Path,
    state_dir: &Path,
    paths: Option<&CloseOutPaths>,
    item: &str,
    extra: &[PathBuf],
    close: &CloseOutDelivery,
) -> Result<CloseOut> {
    let record = state::item_path(state_dir, item);
    let stamp = if paths.is_some() {
        // A plain archive can keep the bytes of an unreadable record.
        let live = state::load(&record).ok().flatten();
        let prior = state::load(&close_out_receipt(&record))?;
        let live = live.as_ref().map(|snapshot| &snapshot.doc);
        let prior = prior.as_ref().map(|snapshot| &snapshot.doc);
        let stamp = close.archive_receipt(&record, item, live, prior)?;
        if live.is_none() && stamp.is_none() && stands(&record)? {
            Some(serde_json::to_value(&close.stamp)?)
        } else {
            stamp
        }
    } else {
        None
    };
    prepare_close_out(root, project, state_dir, paths, item, extra, close.now)?.finish(stamp)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes disposable state and drives native Git transport"
)]
mod checkpoint_tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use agent_runtime::record::{Locking, Wait};
    use serde_json::{Value, json};

    use super::{ArchiveRoot, CHECKPOINT_RELEASE, CloseOutDelivery, close_out, close_out_receipt};
    use crate::state;

    #[test]
    fn checkpoint_close_and_recovery() {
        const ROW: &str = "archive::checkpoint_tests::checkpoint_close_and_recovery";
        const ITEM: &str = "KEN-1";
        const ORIGIN: &str = "https://github.com/example/project.git";
        const FIRST: &str = "refs/heads/recovery/ken-1-review-1-2";
        const SECOND: &str = "refs/heads/recovery/ken-1-review-3-4";
        const MOVED: &str = "refs/heads/recovery/ken-1-review-5-6";
        const UNREAD: &str = "refs/heads/recovery/ken-1-review-7-8";
        const LOST: &str = "refs/heads/recovery/ken-1-review-9-10";
        const INTERRUPTED: &str = "refs/heads/recovery/ken-1-review-11-12";
        const SAVED: &str = "refs/heads/recovery/ken-1-save-13-14";
        const RESAVED: &str = "refs/heads/recovery/ken-1-save-15-16";
        const PARKED: &str = "refs/heads/recovery/ken-1-save-17-18";
        const SAME_SECOND: &str = "refs/heads/recovery/ken-1-save-19-20";
        const SSH_ORIGIN: &str = "git@github.com:Example/Project.git";
        if std::env::var_os("CHECKPOINT_ARCHIVE_DURING_PUSH").is_some() {
            let root = PathBuf::from(std::env::var_os("CHECKPOINT_FIXTURE").unwrap());
            close_out(
                &ArchiveRoot::Unplaced,
                &root.join("project"),
                &root.join("state"),
                ITEM,
                &[],
                Locking {
                    wait: Wait {
                        limit: std::time::Duration::ZERO,
                        ..Wait::DEFAULT
                    },
                    mkdir_mutex: true,
                },
                1_790_000_001,
            )
            .unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        if std::env::var_os("CHECKPOINT_CLOSE_FIXTURE").is_none() {
            let tools = root.join("tools");
            std::fs::create_dir(&tools).unwrap();
            let native_path = std::env::var_os("PATH").unwrap();
            let path = std::env::join_paths(
                std::iter::once(tools.clone()).chain(std::env::split_paths(&native_path)),
            )
            .unwrap();
            executable(
                &tools.join("git"),
                r#"#!/bin/bash
    case "$*" in *fixture-password*) touch "$CHECKPOINT_FIXTURE/leaked"; exit 91 ;; esac
    args=("$@")
    native_git() { PATH="$CHECKPOINT_NATIVE_PATH" git "$@"; }
    case "$*" in
      *"push --porcelain"*)
        if [[ "$*" == *https://github.com/example/project.git* ]]; then
          [[ "$*" == *'!ORCH_GH_READ_TOKEN_FILE="$ORCH_GH_PUSH_TOKEN_FILE" gh auth git-credential'* ]] &&
            [[ "$ORCH_GH_PUSH_TOKEN_FILE" == "$CHECKPOINT_FIXTURE/push-credential" ]] || exit 92
        fi
        ref=${args[${#args[@]}-1]#:}
        record="$CHECKPOINT_FIXTURE/state/items/KEN-1/workflow-state-KEN-1.json"
        [[ -f "$record" ]] || record="$CHECKPOINT_FIXTURE/state/items/KEN-1/close-out.json"
        replay="$(cat "$CHECKPOINT_FIXTURE/confined-replay" 2>/dev/null)"
        jq -e --arg ref "$ref" --arg replay "$replay" '
          ((.close_out_delivery | not) or (.close_out_attempt == $replay)) and
          (.review_checkpoint_release.delivery.pr == 7) and
          (.review_checkpoint_release.entries | any(.reference == $ref and .status == "pending"))
        ' "$record" >/dev/null || exit 93
        if [[ -f "$CHECKPOINT_FIXTURE/archive-before-push" ]]; then
          archives=("$CHECKPOINT_FIXTURE/archives/project/oversee/"*.tgz)
          [[ ${#archives[@]} -eq 1 ]] && tar -tzf "${archives[0]}" >/dev/null || exit 93
        fi
        if [[ "$ref" == refs/heads/recovery/ken-1-review-5-6 && -f "$CHECKPOINT_FIXTURE/advance" ]]; then
          tip="$(cat "$CHECKPOINT_FIXTURE/advance")" || exit 94
          native_git -C "$CHECKPOINT_FIXTURE/origin.git" update-ref "$ref" "$tip" || exit 94
          rm -- "${CHECKPOINT_FIXTURE:?}/advance" || exit 94
        fi
        if [[ "$ref" == refs/heads/recovery/ken-1-review-11-12 && -f "$CHECKPOINT_FIXTURE/abandon" ]]; then
          CHECKPOINT_ARCHIVE_DURING_PUSH=1 "$CHECKPOINT_TEST_BINARY" --exact "$CHECKPOINT_TEST_ROW" >"$CHECKPOINT_FIXTURE/archiver.log" 2>&1 || exit 95
          touch "$CHECKPOINT_FIXTURE/archived-during-push"
          [[ -f "$CHECKPOINT_FIXTURE/return-reply" ]] || kill -TERM "$$"
        fi
        ;;
    esac
    case "$*" in
      *"ls-remote --refs"*|*"push --porcelain"*)
        if [[ "$*" == *"ls-remote --refs"* && "$*" == *refs/heads/recovery/ken-1-review-9-10 ]]; then
          if [[ -f "$CHECKPOINT_FIXTURE/retained-stamp" ]]; then
            stamp="$(cat "$CHECKPOINT_FIXTURE/retained-stamp")" || exit 98
            jq -e --arg stamp "$stamp" '.close_out_delivery.pr == 7 and .closed_out_at == $stamp' \
              "$CHECKPOINT_FIXTURE/state/items/KEN-1/close-out.json" >/dev/null || exit 98
          fi
          [[ ! -f "$CHECKPOINT_FIXTURE/ref-unread" ]] || exit 98
        fi
        for ((i = 0; i < ${#args[@]}; i++)); do
          case "${args[i]}" in
            url.https://github.com/example/project.git.*InsteadOf=*|url.https://github.com/example/project.git.insteadOf=*)
              args[i]="url.$CHECKPOINT_FIXTURE/origin.git.${args[i]#url.https://github.com/example/project.git.}" ;;
            url.git@github.com:Example/Project.git.*InsteadOf=*|url.git@github.com:Example/Project.git.insteadOf=*)
              args[i]="url.$CHECKPOINT_FIXTURE/origin.git.${args[i]#url.git@github.com:Example/Project.git.}" ;;
          esac
        done
        ;;
    esac
    if [[ "${ref:-}" == refs/heads/recovery/ken-1-review-9-10 && -f "$CHECKPOINT_FIXTURE/lose-reply" ]]; then
      native_git "${args[@]}" >/dev/null 2>&1 || exit 96
      kill -TERM "$$"
    fi
    PATH="$CHECKPOINT_NATIVE_PATH" exec git "${args[@]}"
    "#,
            );
            executable(
                &tools.join("gh"),
                "#!/bin/sh\n[ \"$1\" = api ] && [ \"$GH_HOST\" = github.com ] || exit 91\ntouch \"$CHECKPOINT_FIXTURE/pull-read\"\ncat \"$CHECKPOINT_FIXTURE/pull.json\"\n",
            );
            let binary = std::env::current_exe().unwrap();
            let output = std::process::Command::new(&binary)
                .args(["--exact", ROW, "--nocapture"])
                .env("CHECKPOINT_TEST_BINARY", &binary)
                .env("CHECKPOINT_TEST_ROW", ROW)
                .env("CHECKPOINT_CLOSE_FIXTURE", &root)
                .env("PATH", path)
                .env("CHECKPOINT_FIXTURE", &root)
                .env("CHECKPOINT_NATIVE_PATH", native_path)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GH_HOST", "fixture.ghe.com")
                .env("ORCH_GH_READ_TOKEN_FILE", root.join("read-credential"))
                .env("ORCH_GH_PUSH_TOKEN_FILE", root.join("push-credential"))
                .env("KENDEX_GITHUB_GIT_HTTPS_FALLBACK", "never")
                .env_remove("GIT_DIR")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let root = PathBuf::from(std::env::var_os("CHECKPOINT_CLOSE_FIXTURE").unwrap());
        let project = root.join("project");
        let bare = root.join("origin.git");
        let state_dir = root.join("state");
        let path = state::item_path(&state_dir, ITEM);
        let receipt = close_out_receipt(&path);
        let git = |repo: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&root, &["init", "-q", project.to_str().unwrap()]);
        git(&root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        executable(
            &bare.join("hooks/update"),
            r#"#!/bin/sh
    [ "$1" != refs/heads/recovery/ken-1-review-3-4 ] || [ ! -f "$CHECKPOINT_FIXTURE/refuse" ]
    "#,
        );
        for repo in [&project, &bare] {
            git(repo, &["config", "gc.auto", "0"]);
            git(repo, &["config", "maintenance.auto", "false"]);
        }
        git(&project, &["config", "user.name", "Checkpoint fixture"]);
        git(
            &project,
            &["config", "user.email", "checkpoint@example.test"],
        );
        git(&project, &["commit", "-qm", "first", "--allow-empty"]);
        let first = git(&project, &["rev-parse", "HEAD"]);
        git(&project, &["commit", "-qm", "second", "--allow-empty"]);
        let second = git(&project, &["rev-parse", "HEAD"]);
        assert_ne!(first, second);
        git(&project, &["remote", "add", "origin", ORIGIN]);
        git(
            &project,
            &[
                "push",
                "-q",
                bare.to_str().unwrap(),
                &format!("{first}:{FIRST}"),
                &format!("{second}:{SECOND}"),
                &format!("{first}:{MOVED}"),
                &format!("{second}:{LOST}"),
                &format!("{second}:{INTERRUPTED}"),
                &format!("{second}:{UNREAD}"),
                &format!("{second}:{SAVED}"),
                &format!("{first}:{RESAVED}"),
                &format!("{first}:{PARKED}"),
                &format!("{second}:{SAME_SECOND}"),
            ],
        );
        let install = project.join(".agents/skills");
        std::fs::create_dir_all(install.join("github/scripts")).unwrap();
        let source = std::env::var_os("CHECKPOINT_WORKTREE_SOURCE").map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../worktree"),
            PathBuf::from,
        );
        std::os::unix::fs::symlink(source.canonicalize().unwrap(), install.join("worktree"))
            .unwrap();
        executable(
            &install.join("github/scripts/gh-auth-ladder"),
            "#!/bin/sh\n[ \"$GH_HOST\" = github.com ]\n",
        );
        let worktree_cli = root.join("selected-worktree");
        executable(
            &worktree_cli,
            "#!/bin/sh\n[ \"$PWD\" = \"$CHECKPOINT_FIXTURE/project\" ] || exit 97\ntouch \"$CHECKPOINT_FIXTURE/used-configured-command\"\nexec \"$CHECKPOINT_FIXTURE/project/.agents/skills/worktree/scripts/worktree\" \"$@\"\n",
        );
        let pull = |merged: bool| {
            json!({
                "number": 7, "state": "closed", "merged_at": merged.then_some("2026-12-08T17:40:00Z"),
                "merge_commit_sha": null, "title": "Deliver checkpoints", "body": null,
                "author_association": "MEMBER", "user": null,
                "head": {"sha": second, "ref": "ken-1", "repo": {"full_name": "example/project", "owner": {"login": "example", "type": "Organization"}}},
                "base": {"sha": second, "ref": "main"}
            })
        };
        let attempt = |round, reference, head: &str, repository, status| {
            json!({
                "mode": "checkpoint", "state": status, "at": 1_790_000_000_u64, "round": {"id": round, "head": head},
                "send": {"version": 1, "publisher": 1, "head": head, "ref": reference,
                         "repositories": [repository], "observations": [], "lease": "", "before": ""}
            })
        };
        let save = |id: &str, round, reference, head: &str, lease: &str, at: u64| {
            let mut save = attempt(round, reference, head, ORIGIN, "confirmed");
            save["id"] = json!(id);
            save["mode"] = json!("save");
            save["at"] = json!(at);
            save["round"]["lease"] = json!(lease);
            save["send"]["lease"] = json!(lease);
            save
        };
        // A build round that saved twice: only the newest save names the
        // ref's tip, so the older one gets no outcome of its own.
        let saved_first = save("saved-first", "13-14", SAVED, &first, "", 1_789_999_000);
        let saved = save("saved", "13-14", SAVED, &second, &first, 1_790_000_000);
        // A round that saved its first commit, then its second, then its
        // first again after the merge: the ref holds a save the merge
        // never covered.
        let merged_at = 1_796_751_600; // `pull(true)`'s `merged_at`
        let resaved = [
            save("resave-a", "15-16", RESAVED, &first, "", merged_at - 20),
            save(
                "resave-b",
                "15-16",
                RESAVED,
                &second,
                &first,
                merged_at - 10,
            ),
            save(
                "resave-a-again",
                "15-16",
                RESAVED,
                &first,
                &second,
                merged_at + 10,
            ),
        ];
        let record = json!({
            "push_attempt": attempt("3-4", SECOND, &second, ORIGIN, "attempted"),
            "push_attempt_history": {
                "first": attempt("1-2", FIRST, &first, ORIGIN, "confirmed"),
                "moved": attempt("5-6", MOVED, &first, ORIGIN, "confirmed"),
                "credential": attempt("7-8", UNREAD, &second, "https://fixture-user:fixture-password@github.com/example/project.git", "confirmed"),
                "saved-first": saved_first,
                "saved": saved,
                "resave-a": resaved[0],
                "resave-b": resaved[1],
                "resave-a-again": resaved[2],
                "same-second": save("same-second", "19-20", SAME_SECOND, &second, "", merged_at)
            }
        });
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let named = |repo: &str, pr, nonce: Option<&str>| {
            CloseOutDelivery::new(
                1_790_000_000,
                Some(state::BoxDelivery {
                    repo: repo.into(),
                    pr,
                }),
                nonce.map(str::to_owned),
                worktree_cli.clone(),
            )
        };
        let delivery = |repo: &str, nonce: &str| named(repo, 7, Some(nonce));
        let plain_archive = || {
            close_out(
                &ArchiveRoot::Unplaced,
                &project,
                &state_dir,
                ITEM,
                &[],
                Locking::FLOCK,
                1_790_000_001,
            )
            .unwrap();
        };
        let read =
            |file: &Path| serde_json::from_slice::<Value>(&std::fs::read(file).unwrap()).unwrap();
        let close = |repo: &str, nonce: &str| {
            close_out(
                &ArchiveRoot::Unplaced,
                &project,
                &state_dir,
                ITEM,
                &[],
                Locking::FLOCK,
                delivery(repo, nonce),
            )
            .unwrap();
            assert!(!path.exists());
            read(&receipt)
        };
        let ref_tip = |reference: &str| {
            git(
                &bare,
                &["for-each-ref", "--format=%(objectname)", reference],
            )
        };
        for (repo, merged, nonce) in [
            ("example/project", false, "unmerged"),
            ("example/other", true, "wrong"),
        ] {
            std::fs::write(root.join("pull.json"), pull(merged).to_string()).unwrap();
            std::fs::write(&path, record.to_string()).unwrap();
            close(repo, nonce);
            assert_eq!(ref_tip(FIRST), first);
            assert_eq!(ref_tip(SECOND), second);
            assert_eq!(ref_tip(SAVED), second);
        }
        let old_command = std::process::Command::new(&worktree_cli)
            .current_dir(&project)
            .args([
                "release-checkpoint",
                ITEM,
                "example/project",
                FIRST,
                &first,
                ORIGIN,
            ])
            .output()
            .unwrap();
        assert!(!old_command.status.success());
        assert_eq!(ref_tip(FIRST), first);
        std::fs::remove_file(root.join("used-configured-command")).unwrap();

        let mut fork = pull(true);
        fork["head"]["repo"]["full_name"] = json!("example/fork");
        std::fs::write(root.join("pull.json"), fork.to_string()).unwrap();
        std::fs::write(&path, record.to_string()).unwrap();
        close("example/project", "fork");
        assert_eq!(ref_tip(FIRST), first);
        assert_eq!(ref_tip(SECOND), second);
        let mut stale = pull(true);
        stale["merged_at"] = json!("2026-09-01T00:00:00Z");
        std::fs::write(root.join("pull.json"), stale.to_string()).unwrap();
        std::fs::write(&path, record.to_string()).unwrap();
        let stale_close = close("example/project", "stale");
        assert!(
            stale_close[CHECKPOINT_RELEASE]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["reference"] == FIRST && row["cause"] == "send-after-merge")
        );
        assert_eq!(ref_tip(FIRST), first);
        std::fs::write(root.join("pull.json"), pull(true).to_string()).unwrap();
        std::fs::remove_file(root.join("pull-read")).unwrap();
        std::fs::write(&path, record.to_string()).unwrap();
        let previous_receipt = read(&receipt);
        let extra = root.join("worktree-tmp");
        std::fs::create_dir(&extra).unwrap();
        let refused = close_out(
            &ArchiveRoot::Configured(extra.join("archives")),
            &project,
            &state_dir,
            ITEM,
            std::slice::from_ref(&extra),
            Locking::FLOCK,
            delivery("example/project", "archive-refusal"),
        )
        .err()
        .unwrap();
        assert_eq!(refused.key(), "archive-root-overlap");
        assert!(!root.join("pull-read").exists());
        assert_eq!(ref_tip(FIRST), first);
        assert_eq!(ref_tip(SECOND), second);
        assert_eq!(read(&path), record);
        assert_eq!(read(&receipt), previous_receipt);

        std::fs::write(root.join("refuse"), "").unwrap();
        std::fs::write(&path, record.to_string()).unwrap();
        std::fs::write(root.join("advance"), &second).unwrap();
        delivery("example/project", "first")
            .stamp_confined(&project, &path, ITEM, Locking::FLOCK)
            .unwrap();
        let first_close = read(&path);
        assert_eq!(first_close["close_out_attempt"], "first");
        assert!(root.join("used-configured-command").exists());
        let outcome = |receipt: &Value, reference| {
            receipt[CHECKPOINT_RELEASE]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["reference"] == reference)
                .unwrap()
                .clone()
        };
        assert_eq!(outcome(&first_close, FIRST)["status"], "deleted");
        assert_eq!(outcome(&first_close, FIRST)["send"]["head"], first);
        let rows = |reference| {
            first_close[CHECKPOINT_RELEASE]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["reference"] == reference)
                .count()
        };
        assert_eq!(rows(SAVED), 1);
        assert_eq!(outcome(&first_close, SAVED)["status"], "deleted");
        assert_eq!(outcome(&first_close, SAVED)["send"]["head"], second);
        assert_eq!(rows(RESAVED), 1);
        assert_eq!(outcome(&first_close, RESAVED)["cause"], "send-after-merge");
        assert_eq!(outcome(&first_close, SECOND)["cause"], "ref-rejected");
        assert_eq!(outcome(&first_close, MOVED)["cause"], "ref-rejected");
        assert_eq!(
            outcome(&first_close, UNREAD)["cause"],
            "destination-url-refused"
        );
        assert_eq!(ref_tip(FIRST), "");
        assert_eq!(ref_tip(SAVED), "");
        assert_eq!(ref_tip(RESAVED), first);
        assert_eq!(ref_tip(SAME_SECOND), second, "save in the merge second");
        assert_eq!(ref_tip(SECOND), second);
        assert_eq!(ref_tip(MOVED), second);
        assert!(!root.join("leaked").exists());
        plain_archive();
        assert!(!path.exists());
        assert_eq!(
            read(&receipt)[CHECKPOINT_RELEASE],
            first_close[CHECKPOINT_RELEASE]
        );
        assert_eq!(read(&receipt)["close_out_attempt"], "first");
        let first_receipt = std::fs::read(&receipt).unwrap();
        let different = named("example/project", 8, Some("first"));
        for outcome in [
            different.stamp_confined(&project, &path, ITEM, Locking::FLOCK),
            close_out(
                &ArchiveRoot::Unplaced,
                &project,
                &state_dir,
                ITEM,
                &[],
                Locking::FLOCK,
                different,
            )
            .map(|_| ()),
        ] {
            assert_eq!(outcome.unwrap_err().key(), "close-out-receipt-missing");
            assert_eq!(std::fs::read(&receipt).unwrap(), first_receipt);
        }
        std::fs::remove_file(root.join("refuse")).unwrap();
        // A replacement can have a new item record with no old push history.
        std::fs::write(&path, "{}").unwrap();
        let replacement = close("example/project", "replacement");
        assert_eq!(outcome(&replacement, FIRST)["status"], "deleted");
        assert_eq!(outcome(&replacement, SECOND)["status"], "deleted");
        assert_eq!(outcome(&replacement, SECOND)["send"]["head"], second);
        assert_eq!(ref_tip(SECOND), "");

        // Native Git deletes through the separate push URL, then its caller loses the reply.
        git(
            &project,
            &["remote", "set-url", "--push", "origin", SSH_ORIGIN],
        );
        std::fs::write(
            &path,
            json!({
                "push_attempt": attempt("9-10", LOST, &second, SSH_ORIGIN, "confirmed")
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(root.join("lose-reply"), "").unwrap();
        std::fs::write(root.join("archive-before-push"), "").unwrap();
        let archive = close_out(
            &ArchiveRoot::Configured(root.join("archives")),
            &project,
            &state_dir,
            ITEM,
            &[],
            Locking::FLOCK,
            named("example/project", 7, None),
        )
        .unwrap()
        .archive
        .unwrap();
        assert!(archive.is_file());
        std::fs::remove_file(root.join("archive-before-push")).unwrap();
        assert!(!path.exists());
        let lost = read(&receipt);
        assert_eq!(ref_tip(LOST), "");
        assert_eq!(outcome(&lost, LOST)["status"], "unconfirmed");
        assert!(lost.get("close_out_attempt").is_none());
        std::fs::write(
            root.join("retained-stamp"),
            lost["closed_out_at"].as_str().unwrap(),
        )
        .unwrap();
        let replay = || {
            close_out(
                &ArchiveRoot::Unplaced,
                &project,
                &state_dir,
                ITEM,
                &[],
                Locking::FLOCK,
                named("example/project", 7, None),
            )
            .unwrap();
            read(&receipt)
        };
        std::fs::write(root.join("ref-unread"), "").unwrap();
        let unread = replay();
        assert_eq!(outcome(&unread, LOST)["status"], "unconfirmed");
        assert_eq!(outcome(&unread, LOST)["cause"], "ref-unread");
        std::fs::remove_file(root.join("ref-unread")).unwrap();
        let reconciled = replay();
        assert_eq!(outcome(&reconciled, LOST)["status"], "absent");
        assert_eq!(outcome(&reconciled, FIRST)["status"], "deleted");
        assert_eq!(reconciled["closed_out_at"], lost["closed_out_at"]);

        // The overseer can archive while Git waits against either journal location.
        std::fs::write(root.join("abandon"), "").unwrap();
        std::fs::write(
            &path,
            json!({
                "push_attempt": attempt("11-12", INTERRUPTED, &second, SSH_ORIGIN, "confirmed")
            })
            .to_string(),
        )
        .unwrap();
        let interrupted = delivery("example/project", "interrupted");
        let locking = Locking {
            mkdir_mutex: true,
            ..Locking::FLOCK
        };
        for was_live in [true, false] {
            assert_eq!(path.exists(), was_live);
            let ended = interrupted.stamp_confined(&project, &path, ITEM, locking);
            assert_eq!(ended.unwrap_err().key(), "checkpoint-release-superseded");
            assert!(!path.exists());
            assert!(
                root.join("archived-during-push").exists(),
                "{}",
                std::fs::read_to_string(root.join("archiver.log")).unwrap()
            );
            std::fs::remove_file(root.join("archived-during-push")).unwrap();
            let archived = read(&receipt);
            assert_eq!(outcome(&archived, FIRST)["status"], "deleted");
            assert_eq!(outcome(&archived, INTERRUPTED)["status"], "unconfirmed");
            assert_eq!(
                outcome(&archived, INTERRUPTED)["cause"],
                "release-interrupted"
            );
            assert_eq!(ref_tip(INTERRUPTED), second);
        }
        // A confirmed delete after plain archive can strengthen its matching receipt.
        std::fs::write(root.join("return-reply"), "").unwrap();
        std::fs::write(state_dir.join("KEN-1.proof"), "proof").unwrap();
        let archive_root = root.join("superseded-archives");
        let error = close_out(
            &ArchiveRoot::Configured(archive_root.clone()),
            &project,
            &state_dir,
            ITEM,
            &[],
            locking,
            interrupted,
        )
        .unwrap_err();
        assert_eq!(error.key(), "checkpoint-release-superseded");
        assert!(root.join("archived-during-push").exists());
        let archives = super::read_dir(&archive_root.join("project/oversee")).unwrap();
        let [archive] = archives.as_slice() else {
            panic!("expected one prepared archive, got {archives:?}");
        };
        assert!(archive.is_file());
        let fields = error.fields();
        assert!(
            fields.contains(&("archive".into(), archive.to_str().unwrap().into())),
            "{fields:?}"
        );
        assert_eq!(outcome(&read(&receipt), INTERRUPTED)["status"], "deleted");
        std::fs::remove_file(root.join("abandon")).unwrap();
        let retried = close("example/project", "interrupted");
        assert_eq!(outcome(&retried, INTERRUPTED)["status"], "deleted");
        assert_eq!(ref_tip(INTERRUPTED), "");

        // A close that cannot read the merge leaves the round open, so the
        // worker can save the same head again after the merge. Neither a
        // replay nor a close under a relaunched attempt after a plain archive
        // releases on the older save.
        std::fs::remove_file(&receipt).unwrap();
        // Origin's push URL is the SSH form since the lost-reply stage.
        let park = |id: &str, lease: &str, at| {
            let mut save = save(id, "17-18", PARKED, &first, lease, at);
            save["send"]["repositories"] = json!([SSH_ORIGIN]);
            save
        };
        let parked =
            json!({"push_attempt_history": {"parked": park("parked", "", merged_at - 10)}});
        let older = |journal: &Value| {
            journal[CHECKPOINT_RELEASE]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["reference"] == PARKED && row["send"]["sent_at"] == merged_at - 10)
                .unwrap()
                .clone()
        };
        for (archived, attempt) in [(false, "merge-unread"), (true, "relaunched")] {
            std::fs::remove_file(root.join("confined-replay")).ok();
            assert_eq!(ref_tip(PARKED), first, "archived: {archived}");
            std::fs::write(&path, parked.to_string()).unwrap();
            std::fs::remove_file(root.join("pull.json")).unwrap();
            let unread = delivery("example/project", "merge-unread");
            unread
                .stamp_confined(&project, &path, ITEM, Locking::FLOCK)
                .unwrap();
            let mut held = read(&path);
            assert_eq!(older(&held)["status"], "unconfirmed");
            held["push_attempt_history"]["parked-again"] =
                park("parked-again", &first, merged_at + 10);
            std::fs::write(&path, held.to_string()).unwrap();
            std::fs::write(root.join("pull.json"), pull(true).to_string()).unwrap();
            if archived {
                plain_archive();
            }
            std::fs::write(root.join("confined-replay"), "merge-unread").unwrap();
            delivery("example/project", attempt)
                .stamp_confined(&project, &path, ITEM, Locking::FLOCK)
                .unwrap();
            assert_eq!(ref_tip(PARKED), first, "archived: {archived}");
            let replayed = read(if archived { &receipt } else { &path });
            assert_eq!(
                older(&replayed)["status"],
                "superseded",
                "archived: {archived}"
            );
        }
    }

    fn executable(path: &Path, script: &str) {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the row plants the directory and the link it resolves"
)]
mod tests {
    use super::*;

    #[test]
    fn close_out_uses_the_resolved_item_record_and_keeps_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let real = root.join("real");
        let alias = root.join("alias");
        let item = "KEN-1";
        let record = state::item_path(&real, item);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let removed = close_out(
            &ArchiveRoot::Unplaced,
            dir.path(),
            &alias,
            item,
            &[],
            Locking::FLOCK,
            1_790_000_000,
        )
        .unwrap();
        assert_eq!(removed.removed.as_slice(), std::slice::from_ref(&record));
        assert!(!record.exists());
        assert!(agent_runtime::record::lock_path(&record).exists());
        assert!(close_out_receipt(&record).exists());
    }

    /// A path that does not stand yet resolves through the links of the
    /// prefix that does, so a configured root under a linked state
    /// directory is caught before it is created.
    #[test]
    fn resolve_follows_the_standing_prefix_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let want = std::fs::canonicalize(&real).unwrap().join("a").join("b");
        assert_eq!(resolve(&link.join("a").join("b")), want);
        assert_eq!(
            resolve(Path::new("/no/such/root/x")),
            PathBuf::from("/no/such/root/x")
        );
    }

    /// The token rule: the item whole, never a key that extends it.
    #[test]
    fn a_name_carries_an_item_as_a_whole_token_only() {
        let rows = [
            ("workflow-state-KEN-1.json", "KEN-1", true),
            ("workflow-state-KEN-1.json.lock", "KEN-1", true),
            ("lane-status-KEN-1.md", "KEN-1", true),
            ("KEN-1", "KEN-1", true),
            ("workflow-state-KEN-10.json", "KEN-1", false),
            ("workflow-state-KEN-1a.json", "KEN-1", false),
            ("xKEN-1.json", "KEN-1", false),
            ("KEN-1-handoff.md", "KEN-1", true),
            ("issue-7.run", "issue-7", true),
            ("issue-77.run", "issue-7", false),
        ];
        for (name, item, want) in rows {
            assert_eq!(names_item(name, item), want, "{name} {item}");
        }
    }

    /// A direct entry named for the item is its record by its kind: a file
    /// named after its kind or `ITEM.<kind>`, a run directory
    /// `ITEM.<kind>`; a caller's file or folder beginning with the key and
    /// a `-`, or a folder with the key elsewhere, is not.
    #[test]
    fn an_entry_named_for_the_item_is_its_record_by_its_kind() {
        let rows = [
            ("lane-status-KEN-1.md", false, true),
            ("wall-relaunch-KEN-1.close.json", false, true),
            ("KEN-1.notice", false, true),
            ("KEN-1", false, true),
            ("KEN-1.run", true, true),
            ("KEN-1-final", true, false),
            ("final-KEN-1", true, false),
            ("KEN-1", true, false),
            ("KEN-1-final.md", false, false),
            ("KEN-1_saved.json", false, false),
        ];
        for (name, directory, want) in rows {
            assert_eq!(items_record(name, "KEN-1", directory), want, "{name}");
        }
    }
}
