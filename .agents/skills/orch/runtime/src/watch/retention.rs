//! The retention duty: each lane record judged by its own recorded end, and
//! the state directory pruned of a closed list of kinds ([`Unit`]), each
//! serialized by a lock the commit holds through its removal or written by
//! nothing once selected. The watch's duty alone judges the main checkout's
//! scratch too, the overseer's own, which goes once nothing uses it
//! ([`super::scratch`]); the pass a fleetless close-out runs judges none.
//! Every other entry stays, whatever its age or name:
//! a lane's files, handoffs, mailboxes, receipts and notices leave only
//! through an item's close-out (`archive::close_out`).
//!
//! The lane records and fleet-log rows past the retention leave the fleet
//! state through [`crate::ops::prune::prune_records`], applied under its
//! `Request` variant; the store writes nothing when nothing leaves.
//!
//! Every unit is archived before it goes. Under the lock of each record
//! that leaves, a record that moved since the judgement abandons its item;
//! `prune-records` then drops an item's rows only while they equal the
//! judgement's and confirms it, and only a confirmed item's record goes.
//! An abandoned item is judged again next pass, and so is one whose record
//! lock cannot be taken within the wait, its cause the pass's failure. No
//! lock file ever leaves: a record's lock pathname stays while the shell
//! store, which locks it with no check of the inode, can take it.
//!
//! The overseer mailbox is compacted on the same pass by the mailbox
//! skill's own `lane-mail compact`; its refusal is the pass's failure, and
//! the prune still runs. The watch's stderr is cut to its newest lines
//! there too ([`bound_stderr`]); its log stays whole, since every follow
//! numbers its lines from the log's first and `tail -F` reads a cut or
//! replaced file again from its start.

use agent_runtime::record::{self, Document, Locking};
use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use agent_runtime::clock;
use agent_runtime::host;
use agent_runtime::reading::Reading;
use serde_json::Value;

use crate::archive::{name_of, read_dir};
use crate::error::Result;
use crate::mailbox::Mailbox;
use crate::ops::WORKTREE_KEPT;
use crate::ops::prune::{Dropped, PlannedRows, PruneRecords};
use crate::ops::{Report, Request};
use crate::settings::Settings;
use crate::state;
use crate::watch::{Body, Paths, Produced, Runner, Tick};
use agent_runtime::journal::Env;

/// Every status word a lane record reads as ended under: `done`, which a
/// close writes, and `closed`, which records of an earlier vintage carry.
/// `stopped` and `parked` are not ended: a relaunch resumes into their
/// files, and the terminal-lanes step closes them when the tracker shows
/// the item ended.
pub const TERMINAL_WORDS: [&str; 2] = ["done", "closed"];

const SECS_PER_DAY: u64 = 86_400;

/// The size past which the watch's stderr is cut, and the newest bytes the
/// cut keeps: its readers read the latest duty failure's cause, and a cause
/// is one line of a few hundred bytes.
const ERR_BYTES: u64 = 1024 * 1024;
const ERR_KEPT: u64 = ERR_BYTES / 2;

/// What the duty runs with, fixed at registration.
pub struct Context {
    pub fleet: PathBuf,
    /// The runner's records beside it: the state directory the pass prunes.
    pub paths: Paths,
    pub settings: Settings,
    pub locking: Locking,
}

pub fn body<'a>(ctx: Context) -> Body<'a> {
    Box::new(move |tick: &Tick| run(&ctx, tick))
}

pub fn register(
    runner: &mut Runner<'_>,
    path: &Path,
    settings: &Settings,
    locking: Locking,
) -> Result<()> {
    runner.register(
        crate::schedule::Duty::Retention,
        body(Context {
            fleet: path.to_path_buf(),
            paths: Paths::of(path)?,
            settings: settings.clone(),
            locking,
        }),
    );
    Ok(())
}

/// The moment before which a recorded end is past the retention.
pub fn cutoff(now: u64, days: u32) -> u64 {
    now.saturating_sub(u64::from(days) * SECS_PER_DAY)
}

// --- the judgement ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judgement {
    /// Live, not past the retention, no recorded end, or a standing
    /// worktree with no reason recorded: nothing goes.
    Keep,
    /// Ended and past the retention, its worktree released or kept on
    /// purpose: its rows and its item record go, the `kept` word with the
    /// record (`kept` names the reason), and a kept worktree is never
    /// touched.
    Prune { kept: Option<String> },
}

fn field<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// The confirmed closes bound to `lane`'s session: a `close-owned-
/// resources` of `item` whose `lane_since` is the record's `session_since`,
/// the binding `ops::lane::close_owned_resources` writes on the intent and
/// `ops::lane::lane_moved` judges a moved lane by. A relaunch writes a new
/// `session_since` and keeps the earlier close among the intents, so that
/// close counts for nothing the new session runs.
fn confirmed_closes<'a>(
    lane: &Value,
    item: &str,
    intents: &'a [Value],
) -> impl Iterator<Item = &'a Value> {
    let since = field(lane, "session_since");
    intents.iter().filter(move |i| {
        field(i, "op") == Some(agent_runtime::intent::EffectOp::CloseResources.word())
            && field(i, "target") == Some(item)
            && field(i, "outcome") == Some("confirmed")
            && field(i, "lane_since") == since
    })
}

/// The lane's recorded end: the latest `completed_at` among the confirmed
/// closes bound to its session, else the latest `close` fleet-log row's
/// `at` for the item, else its `launched_at`, the one stamp every vintage
/// carries. `None` where no stamp parses: a record with no recorded end is
/// never pruned.
fn recorded_end(lane: &Value, item: &str, intents: &[Value], fleet_log: &[Value]) -> Option<u64> {
    let closes = confirmed_closes(lane, item, intents)
        .filter_map(|i| field(i, "completed_at"))
        .filter_map(clock::epoch_secs)
        .max();
    if closes.is_some() {
        return closes;
    }
    let rows = fleet_log
        .iter()
        .filter(|r| field(r, "kind") == Some("close") && field(r, "item") == Some(item))
        .filter_map(|r| field(r, "at"))
        .filter_map(clock::epoch_secs)
        .max();
    if rows.is_some() {
        return rows;
    }
    field(lane, "launched_at").and_then(clock::epoch_secs)
}

enum Worktree {
    Released,
    Kept(String),
    Standing,
}

/// How the lane's worktree stands: `kept` on the record is a worktree kept
/// on purpose; else its session's confirmed close's set where it discharged a
/// `worktree` obligation (`released`, `released:mail-kept:`, `worktree-
/// gone`, `lane-moved` are released, `kept:<reason>` kept); else the disk:
/// a `mail_root` that is absent, or is the main checkout, owes no worktree;
/// one that stands keeps the lane; one that cannot be read keeps it too.
fn worktree(lane: &Value, item: &str, intents: &[Value], project: &Path) -> Worktree {
    if let Some(reason) = field(lane, "kept") {
        return Worktree::Kept(reason.to_owned());
    }
    for close in confirmed_closes(lane, item, intents) {
        let Some(discharged) = close
            .pointer("/obligations/discharged")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for d in discharged {
            if d.pointer("/obligation/kind").and_then(Value::as_str) != Some("worktree") {
                continue;
            }
            let by = field(d, "by").unwrap_or("");
            return match by.strip_prefix(WORKTREE_KEPT) {
                Some(reason) => Worktree::Kept(reason.to_owned()),
                None => Worktree::Released,
            };
        }
    }
    match field(lane, "mail_root") {
        None | Some("") => Worktree::Released,
        Some(root) if Path::new(root) == project => Worktree::Released,
        Some(root) => match std::fs::metadata(root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Worktree::Released,
            Ok(_) | Err(_) => Worktree::Standing,
        },
    }
}

pub fn judge(
    lane: &Value,
    intents: &[Value],
    fleet_log: &[Value],
    project: &Path,
    cutoff: u64,
) -> Judgement {
    let Some(item) = field(lane, "item") else {
        return Judgement::Keep;
    };
    // A stopped or parked lane is never ended, whatever its session's close
    // reads: a keep or a park confirms a no-landing close, and its sandbox
    // and record are what a relaunch resumes.
    let status = field(lane, "status");
    if [state::LaneStatus::Stopped, state::LaneStatus::Parked]
        .iter()
        .any(|s| status == Some(s.word()))
    {
        return Judgement::Keep;
    }
    // Ended by its own status, or by a confirmed close of this session: a
    // record relaunched since its last close reads `running` with that
    // close still among the intents, and is live.
    let ended = status.is_some_and(|s| TERMINAL_WORDS.contains(&s))
        || confirmed_closes(lane, item, intents).next().is_some();
    if !ended {
        return Judgement::Keep;
    }
    match recorded_end(lane, item, intents, fleet_log) {
        Some(end) if end < cutoff => {}
        Some(_) | None => return Judgement::Keep,
    }
    match worktree(lane, item, intents, project) {
        Worktree::Released => Judgement::Prune { kept: None },
        Worktree::Kept(reason) => Judgement::Prune { kept: Some(reason) },
        Worktree::Standing => Judgement::Keep,
    }
}

// --- the kinds -------------------------------------------------------------------------------

#[allow(
    clippy::disallowed_methods,
    reason = "a file's modification time read as an epoch second, its own recorded end, beside the injected clock's cutoff"
)]
pub(super) fn epoch_of(modified: SystemTime) -> u64 {
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A file as the judgement read it: a writer's replace moves its write or
/// its inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    written: SystemTime,
    inode: u64,
}

fn stamp(path: &Path) -> Result<Option<Seen>> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(Seen {
            written: meta
                .modified()
                .map_err(|e| agent_runtime::Error::io("modified", path, e))?,
            inode: meta.ino(),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(agent_runtime::Error::io("modified", path, e).into()),
    }
}

/// A file's last write as an epoch second, `None` where it does not stand.
fn written(path: &Path) -> Result<Option<u64>> {
    Ok(stamp(path)?.map(|seen| epoch_of(seen.written)))
}

/// A record as the file holds it: one of an old vintage is judged by its
/// words, not refused by a type.
#[allow(
    clippy::disallowed_methods,
    reason = "the retention duty's reads of the fleet record and of an item state past the retention, each judged and never written"
)]
fn load(path: &Path) -> Result<Option<Document>> {
    Ok(state::load(path)?.map(|snapshot| snapshot.doc))
}

fn array<'a>(doc: &'a Document, key: &str) -> &'a [Value] {
    doc.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Whether `name` is an owner progress report: `MM-DD-HH-MM.md`, with
/// `-succession` before the extension for the one a succession writes; the
/// report's window reads the same files this duty prunes.
pub(super) fn is_progress_report(name: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(".md")
        .map(|s| s.strip_suffix("-succession").unwrap_or(s))
    else {
        return false;
    };
    let fields: Vec<&str> = stem.split('-').collect();
    fields.len() == 4
        && fields
            .iter()
            .all(|f| f.len() == 2 && f.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `name` is a progress report's delivery attempt, its stamped name
/// with `.notice.json` for `.md`: `report write` keeps it until the owner's
/// notice is sent, or none is owed.
pub(super) fn is_report_attempt(name: &str) -> bool {
    name.strip_suffix(".notice.json")
        .is_some_and(|stem| is_progress_report(&format!("{stem}.md")))
}

/// The records of items no lane record judges whose state was last written
/// before `cutoff` and names no linked worktree that stands, by its
/// `worktree` path or by the branch a linked worktree has checked out: a
/// state naming one belongs to a lane still working there.
fn laneless_records(
    paths: &Paths,
    project: &Path,
    judged: &BTreeSet<&str>,
    cutoff: u64,
) -> Result<Vec<Unit>> {
    let mut out = Vec::new();
    let mut linked: Option<Vec<crate::archive::Worktree>> = None;
    for folder in read_dir(&state::items_dir(&paths.dir))? {
        if !std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let item = name_of(&folder);
        let path = state::item_path(&paths.dir, &item);
        if judged.contains(item.as_str()) {
            continue;
        }
        let Some(seen) = stamp(&path)? else {
            continue;
        };
        if epoch_of(seen.written) >= cutoff {
            continue;
        }
        let Some(doc) = load(&path)? else {
            continue;
        };
        let worktree = doc
            .get("worktree")
            .and_then(Value::as_str)
            .filter(|w| !w.is_empty());
        let branch = doc
            .get("branch")
            .and_then(Value::as_str)
            .filter(|b| !b.is_empty());
        if worktree.is_some() || branch.is_some() {
            let trees = match &linked {
                Some(trees) => trees,
                None => linked.insert(crate::archive::linked_worktrees(project)?),
            };
            let standing = |tree: &crate::archive::Worktree| std::fs::metadata(&tree.path).is_ok();
            let named = worktree
                .filter(|w| std::fs::metadata(w).is_ok())
                .map(|w| crate::archive::resolve(Path::new(w)));
            let by_path = named.is_some_and(|want| {
                trees
                    .iter()
                    .any(|tree| standing(tree) && crate::archive::resolve(&tree.path) == want)
            });
            let by_branch = branch.is_some_and(|want| {
                trees
                    .iter()
                    .any(|tree| standing(tree) && tree.branch.as_deref() == Some(want))
            });
            if by_path || by_branch {
                continue;
            }
        }
        out.push(Unit::Record { path, item, seen });
    }
    Ok(out)
}

/// The files of an intent's effect that leave with it: the pane's receipt,
/// a job's request and its job-unit record. The owner notice is not among
/// them: a reconcile writes it again for a closed intent that still owes
/// it.
const INTENT_FILES: &[fn(&Path, &str) -> PathBuf] = &[
    record::receipt_path,
    record::job_request_path,
    record::job_record_path,
];

/// The [`INTENT_FILES`] of every closed intent whose recorded end and the
/// file's own last write are both before `cutoff`: a receipt a pane writes
/// after a close by hand is as young as its write. An intent in a shape
/// this runtime cannot read keeps its files, and a file no intent in the
/// record names is no unit.
fn intent_files(dir: &Path, intents: &[Value], cutoff: u64) -> Result<Vec<Unit>> {
    let mut out = Vec::new();
    for row in intents {
        let Ok(intent) = serde_json::from_value::<agent_runtime::intent::Intent>(row.clone())
        else {
            continue;
        };
        if intent.open() {
            continue;
        }
        let end = intent.completed_at.as_deref().and_then(clock::epoch_secs);
        for file in INTENT_FILES.iter().map(|path| path(dir, &intent.id)) {
            if written(&file)?.is_some_and(|at| end.map_or(at, |end| end.max(at)) < cutoff) {
                if intent.op == agent_runtime::intent::EffectOp::LaunchSession
                    && file.extension().is_some_and(|ext| ext == "job")
                    && !matches!(
                        agent_runtime::effects::job::caller_bound_live(&file),
                        agent_runtime::reading::Reading::Gone
                    )
                {
                    continue;
                }
                out.push(Unit::IntentFile(file));
            }
        }
    }
    Ok(out)
}

/// The owner progress reports under `dir` last written before `cutoff`
/// and sent: no delivery attempt stands beside one.
fn progress_reports(dir: &Path, cutoff: u64) -> Result<Vec<Unit>> {
    let mut out = Vec::new();
    for file in read_dir(dir)? {
        if is_progress_report(&name_of(&file))
            && written(&file)?.is_some_and(|at| at < cutoff)
            && stamp(&file.with_extension("notice.json"))?.is_none()
        {
            out.push(Unit::ProgressReport(file));
        }
    }
    Ok(out)
}

/// The overseer mailbox's session rows files, `session-<server pid>-<pane
/// number>.jsonl` under `overseer`, whose pane is gone: the server answering
/// at `server` is that pid and holds no such pane. A file the
/// fleet record names (`controller.session_rows`, `controller.pending.
/// session_rows`, `pending.session_rows`), a link, a server that does not
/// answer there and a pane that cannot be read each keep the file.
#[allow(
    clippy::disallowed_methods,
    reason = "the retention duty's pane read, the answering server's exact pane by id, judged beside the record and never acted on"
)]
fn dead_session_rows(
    overseer: &Path,
    server: Option<&Path>,
    record: &Document,
) -> Result<Vec<PathBuf>> {
    let named: Vec<PathBuf> = [
        "/controller/session_rows",
        "/controller/pending/session_rows",
        "/pending/session_rows",
    ]
    .iter()
    .filter_map(|pointer| {
        Value::Object(record.clone())
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(|p| crate::archive::resolve(Path::new(p)))
    })
    .collect();
    let mut dead = Vec::new();
    let mut answered: Option<Option<host::Server>> = None;
    for file in read_dir(overseer)? {
        let Some((pid, pane)) = name_of(&file)
            .strip_prefix("session-")
            .and_then(|n| n.strip_suffix(".jsonl"))
            .and_then(|n| n.split_once('-'))
            .filter(|(s, p)| {
                [s, p]
                    .iter()
                    .all(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
            })
            .and_then(|(s, p)| Some((s.parse::<u32>().ok()?, p.to_owned())))
        else {
            continue;
        };
        if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file())
            || named.contains(&crate::archive::resolve(&file))
        {
            continue;
        }
        let answering =
            answered.get_or_insert_with(|| server.and_then(|socket| host::server(socket).ok()));
        let Some(live) = answering.as_ref().filter(|live| live.pid == pid) else {
            continue;
        };
        if matches!(host::pane_fields(live, &format!("%{pane}")), Reading::Gone) {
            dead.push(file);
        }
    }
    Ok(dead)
}

/// What a pass removes, the closed list of kinds: nothing else leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Unit {
    /// `workflow-state-<ITEM>.json` of an item every lane record of which
    /// ended past the retention, or of an item no lane record judges (see
    /// [`laneless_records`]). Every writer takes `<record>.lock`, which the
    /// commit holds from the re-read against `seen` through the removal.
    Record {
        path: PathBuf,
        item: String,
        seen: Seen,
    },
    /// One of a closed intent's [`INTENT_FILES`], its own last write past
    /// the retention too. The pane's launch line creates the receipt once, by
    /// a rename, as its last write, even after a close by hand; the request
    /// is an exclusive create, rewritten only by a repeat of an intent still
    /// `unconfirmed`; the job unit writes its record within its launch
    /// bound. A closed intent never reopens.
    IntentFile(PathBuf),
    /// An owner progress report: written once, at the minute its name
    /// carries.
    ProgressReport(PathBuf),
    /// A scratch entry nothing uses ([`super::scratch`]): past the
    /// retention, so no writer is expected; one that writes it between the
    /// judgement and the removal finds its write in the archive.
    Scratch(PathBuf),
    /// A session rows file of the overseer mailbox (see
    /// [`dead_session_rows`]): only its pane's own session writes it, and
    /// that pane is gone.
    SessionRows(PathBuf),
}

impl Unit {
    fn path(&self) -> &Path {
        match self {
            Unit::Record { path, .. }
            | Unit::IntentFile(path)
            | Unit::ProgressReport(path)
            | Unit::Scratch(path)
            | Unit::SessionRows(path) => path,
        }
    }

    fn item(&self) -> Option<&str> {
        match self {
            Unit::Record { item, .. } => Some(item),
            Unit::IntentFile(_)
            | Unit::ProgressReport(_)
            | Unit::Scratch(_)
            | Unit::SessionRows(_) => None,
        }
    }
}

/// What one pass judged, before anything has gone.
#[derive(Debug)]
struct Plan {
    units: Vec<Unit>,
    /// Every item whose record is a unit or whose lane ended, with its lane
    /// rows as the judgement read them, and whether its rows past the first
    /// leave.
    rows: Vec<PlannedRows>,
    /// The records of those items whose file or lock stands: the locks the
    /// commit takes.
    records: Vec<PathBuf>,
    fleet: Option<Document>,
    cutoff: u64,
    /// Why the scratch went unjudged this pass.
    unjudged: Option<String>,
}

/// The places a pass reads beside the state directory, and the tmux server
/// a session rows file's pane is judged on.
struct Places {
    progress: PathBuf,
    overseer: PathBuf,
    server: Option<PathBuf>,
    /// The main checkout whose scratch the pass judges, `None` for a pass
    /// that judges none.
    scratch: Option<Checkout>,
}

/// The main checkout, whose `tmp/` holds the scratch, and the private env
/// file the settings read, which cites.
struct Checkout {
    root: PathBuf,
    private_env: Option<PathBuf>,
}

/// The judgement: the records at `fleet`, the directory beside it and the
/// [`Places`], at `now`. The fleet is read once, before every selection
/// read, and a record's stamp is taken before the read that selects it.
fn plan(
    fleet: &Path,
    paths: &Paths,
    project: &Path,
    places: &Places,
    days: u32,
    now: u64,
) -> Result<Plan> {
    let cutoff = cutoff(now, days);
    let doc = load(fleet)?;
    let empty = Document::new();
    let record = doc.as_ref().unwrap_or(&empty);
    let intents = array(record, "intents");
    let fleet_log = array(record, "fleet_log");
    let lanes = array(record, "lanes");
    let mut kept: BTreeSet<&str> = BTreeSet::new();
    let mut ended: BTreeSet<&str> = BTreeSet::new();
    for lane in lanes {
        let Some(item) = field(lane, "item") else {
            continue;
        };
        match judge(lane, intents, fleet_log, project, cutoff) {
            Judgement::Prune { .. } => ended.insert(item),
            Judgement::Keep => kept.insert(item),
        };
    }
    let judged: BTreeSet<&str> = kept.union(&ended).copied().collect();
    // Every record of the item must be past its end: a relaunch's live
    // record keeps the item record an earlier one shares.
    let ended: BTreeSet<&str> = ended.difference(&kept).copied().collect();
    let mut units = Vec::new();
    for item in &ended {
        let path = state::item_path(&paths.dir, item);
        if let Some(seen) = stamp(&path)? {
            units.push(Unit::Record {
                path,
                item: (*item).to_owned(),
                seen,
            });
        }
    }
    units.extend(laneless_records(paths, project, &judged, cutoff)?);
    units.extend(intent_files(&paths.dir, intents, cutoff)?);
    units.extend(progress_reports(&places.progress, cutoff)?);
    let scratch = match &places.scratch {
        Some(checkout) => {
            // An item's folder outlives its record, since every locked
            // write leaves the lock there: only a standing record keeps the
            // item's entries.
            let mut items: BTreeSet<String> = judged.iter().map(|i| (*i).to_owned()).collect();
            for folder in read_dir(&state::items_dir(&paths.dir))? {
                let item = name_of(&folder);
                if stamp(&state::item_path(&paths.dir, &item))?.is_some() {
                    items.insert(item);
                }
            }
            super::scratch::unused(&super::scratch::Inputs {
                paths,
                checkout: &checkout.root,
                private_env: checkout.private_env.as_deref(),
                record,
                items: &items,
                cutoff,
            })?
        }
        None => super::scratch::Judged::default(),
    };
    units.extend(scratch.paths.into_iter().map(Unit::Scratch));
    units.extend(
        dead_session_rows(&places.overseer, places.server.as_deref(), record)?
            .into_iter()
            .map(Unit::SessionRows),
    );
    let named: BTreeSet<String> = units
        .iter()
        .filter_map(Unit::item)
        .chain(ended.iter().copied())
        .map(str::to_owned)
        .collect();
    let rows: Vec<PlannedRows> = named
        .iter()
        .map(|item| {
            let rows: Vec<Value> = lanes
                .iter()
                .filter(|lane| field(lane, "item") == Some(item.as_str()))
                .cloned()
                .collect();
            let first = lanes.first().and_then(|lane| field(lane, "item")) == Some(item.as_str());
            let drop = ended.contains(item.as_str()) && rows.len() > usize::from(first);
            PlannedRows {
                item: item.clone(),
                rows,
                drop,
            }
        })
        .collect();
    let mut records = Vec::new();
    for item in &named {
        let record = state::item_path(&paths.dir, item);
        let lock = agent_runtime::record::lock_path(&record);
        if stamp(&record)?.is_some() || stamp(&lock)?.is_some() {
            records.push(record);
        }
    }
    Ok(Plan {
        units,
        rows,
        records,
        fleet: doc,
        cutoff,
        unjudged: scratch.unread,
    })
}

/// The archive of `paths` and of the rows `rows` drops from the fleet
/// version `plan` read, written under `root` before anything goes; `None`
/// where nothing leaves.
fn archive(
    plan: &Plan,
    fleet: &Path,
    rows: &[PlannedRows],
    paths: &[PathBuf],
    settings: &Settings,
    dir: &Path,
    now: u64,
) -> Result<Option<PathBuf>> {
    let dropped = match &plan.fleet {
        Some(doc) => crate::ops::prune::dropped(
            fleet,
            doc,
            &PruneRecords {
                lanes: rows.to_vec(),
                cutoff: plan.cutoff,
            },
        )?,
        None => Dropped::default(),
    };
    if paths.is_empty() && dropped.is_empty() {
        return Ok(None);
    }
    crate::archive::write(
        &settings.archive_root,
        &settings.roots.project,
        dir,
        &format!("prune-{now}"),
        Some(&dropped.records()),
        paths,
    )
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pruned {
    pub paths: Vec<PathBuf>,
    /// The items whose lane rows left (the duty), or would leave (a pass
    /// with no transition).
    pub records: Vec<String>,
    /// The rows the commit judged against, for the items it went on with.
    pub rows: Vec<PlannedRows>,
    pub archive: Option<PathBuf>,
    /// Each item record whose lock could not be taken, as
    /// `record=<path> <cause>`: its item stays for the next pass.
    pub unlocked: Vec<String>,
    /// Why the scratch went unjudged: every scratch entry stays.
    pub unjudged: Option<String>,
}

/// What the fleet transition confirmed: the items whose rows still equal
/// the plan's, and the items whose rows left.
struct Confirmed {
    items: BTreeSet<String>,
    dropped: Vec<String>,
}

/// Abandon every item whose record moved since the judgement read it.
fn revalidate(plan: &Plan, abandoned: &mut BTreeSet<String>) -> Result<()> {
    for unit in &plan.units {
        if let Unit::Record { path, item, seen } = unit
            && stamp(path)? != Some(*seen)
        {
            abandoned.insert(item.clone());
        }
    }
    Ok(())
}

/// The units that still go: none of their items abandoned.
fn going(plan: &Plan, abandoned: &BTreeSet<String>) -> Vec<PathBuf> {
    plan.units
        .iter()
        .filter(|unit| unit.item().is_none_or(|item| !abandoned.contains(item)))
        .map(|unit| unit.path().to_path_buf())
        .collect()
}

/// The judgement under `settings` at `now`, then its commit under the lock
/// of each item record it removes: a record that moved since the judgement
/// abandons its item, the archive is written, `commit` drops the rows of
/// the items left while they equal the plan's and names those confirmed,
/// and only their records and the units naming no item go. `scratch` is
/// the main checkout whose scratch the pass judges, or `None`.
fn judged_pass(
    fleet: &Path,
    paths: &Paths,
    settings: &Settings,
    locking: Locking,
    now: u64,
    scratch: Option<&Path>,
    commit: impl FnOnce(&[PlannedRows], u64) -> Result<Confirmed>,
) -> Result<Pruned> {
    let reach = crate::effects::fleet_reach(settings)?;
    let plan = plan(
        fleet,
        paths,
        &settings.roots.project,
        &Places {
            progress: settings.store.progress_report_dir.clone(),
            overseer: crate::watch::mail::overseer_dir(&reach.mail_root),
            server: reach.socket,
            scratch: scratch.map(|root| Checkout {
                root: root.to_path_buf(),
                private_env: settings.private_env_file.clone(),
            }),
        },
        settings.retention_days.get()?,
        now,
    )?;
    crate::archive::records_locked(&plan.records, locking, |unlocked| {
        let mut abandoned: BTreeSet<String> = unlocked
            .iter()
            .filter_map(|(record, _)| state::item_of(record).map(str::to_owned))
            .collect();
        let causes: Vec<String> = unlocked
            .iter()
            .map(|(record, cause)| format!("record={} {cause}", record.display()))
            .collect();
        revalidate(&plan, &mut abandoned)?;
        let live_rows = |abandoned: &BTreeSet<String>| -> Vec<PlannedRows> {
            plan.rows
                .iter()
                .filter(|r| !abandoned.contains(&r.item))
                .cloned()
                .collect()
        };
        let rows = live_rows(&abandoned);
        let archive = archive(
            &plan,
            fleet,
            &rows,
            &going(&plan, &abandoned),
            settings,
            &paths.dir,
            now,
        )?;
        let confirmed = commit(&rows, plan.cutoff)?;
        abandoned.extend(
            rows.iter()
                .filter(|r| !confirmed.items.contains(&r.item))
                .map(|r| r.item.clone()),
        );
        let removal = going(&plan, &abandoned);
        crate::archive::remove(&removal)?;
        Ok(Pruned {
            paths: removal,
            records: confirmed.dropped,
            rows: live_rows(&abandoned),
            archive,
            unlocked: causes,
            unjudged: plan.unjudged.clone(),
        })
    })
}

/// One pass with no record transition: the judgement, the archive, then the
/// units go. The duty applies the transition between the archive and the
/// removal; a checkout with no fleet state has no transition to apply, and
/// every planned item stands confirmed. It judges no scratch: a checkout
/// with no fleet has no overseer whose files the scratch would be.
pub fn pass(
    fleet: &Path,
    paths: &Paths,
    settings: &Settings,
    locking: Locking,
    now: u64,
) -> Result<Pruned> {
    judged_pass(fleet, paths, settings, locking, now, None, |rows, _| {
        Ok(Confirmed {
            items: rows.iter().map(|r| r.item.clone()).collect(),
            dropped: rows
                .iter()
                .filter(|r| r.drop)
                .map(|r| r.item.clone())
                .collect(),
        })
    })
}

/// The judgement, the archive, then the judged records and the fleet-log
/// rows past the cutoff leave the fleet state through the one dispatcher,
/// each item's rows only while they equal the judgement's, then the units
/// of the confirmed items and those naming no item go: a removal that
/// fails leaves the archive holding everything the pass selected and the
/// record already moved. The store writes nothing when nothing leaves.
#[allow(
    clippy::disallowed_methods,
    reason = "the retention duty's one fleet write per pass, `prune-records` through `ops::apply`, from the judgement its pass made on the disk"
)]
fn prune(ctx: &Context, tick: &Tick) -> Result<Pruned> {
    judged_pass(
        &ctx.fleet,
        &ctx.paths,
        &ctx.settings,
        ctx.locking,
        tick.wall,
        Some(&ctx.settings.roots.common),
        |rows, cutoff| {
            let request = Request::PruneRecords(PruneRecords {
                lanes: rows.to_vec(),
                cutoff,
            });
            let env = Env {
                now_secs: tick.wall,
                now_nanos: u128::from(tick.wall) * 1_000_000_000,
                nonce: 0,
                owner: None,
            };
            let applied = crate::ops::apply(&ctx.fleet, &request, &env, ctx.locking)?;
            match applied.report {
                Report::PruneRecords(pruned) => Ok(Confirmed {
                    items: pruned.confirmed.into_iter().collect(),
                    dropped: pruned.lanes,
                }),
                other => Err(agent_runtime::Error::refused(
                    "report-unexpected",
                    &[("op", "prune-records"), ("report", &format!("{other:?}"))],
                )
                .into()),
            }
        },
    )
}

/// The overseer mailbox's compaction, rooted at the main checkout where
/// the mailbox lives whatever the state directory: the refusal where the
/// mailbox refused.
fn compact(settings: &Settings) -> Option<String> {
    let reach = match crate::effects::fleet_reach(settings) {
        Ok(reach) => reach,
        Err(e) => return Some(format!("lane-mail compact item=overseer {e}")),
    };
    Mailbox::new(reach.mail_program)
        .compact(&reach.mail_root)
        .err()
        .map(|refusal| format!("lane-mail compact item=overseer {refusal}"))
}

/// The watch's stderr kept to [`ERR_BYTES`]: past it, cut to its newest
/// [`ERR_KEPT`] bytes from the first whole line. Every writer appends (the
/// job launcher opens it `O_APPEND`, by `append:` or by its own open), so a
/// line written after the cut lands after the kept tail; one written
/// between the read and the cut is lost.
#[allow(
    clippy::disallowed_methods,
    reason = "the watch's own stderr file, cut in place under its appending writers"
)]
fn bound_stderr(path: &Path) -> Result<()> {
    let io = |op, e| agent_runtime::Error::io(op, path, e);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() > ERR_BYTES => {}
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io("read", e).into()),
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .map_err(|e| io("open", e))?;
    let len = file.metadata().map_err(|e| io("read", e))?.len();
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(len.saturating_sub(ERR_KEPT)))
        .and_then(|_| file.read_to_end(&mut tail))
        .map_err(|e| io("read", e))?;
    let start = tail
        .iter()
        .position(|b| *b == b'\n')
        .map_or(tail.len(), |at| at + 1);
    file.set_len(0)
        .and_then(|()| file.write_all(&tail[start..]))
        .map_err(|e| io("write", e))?;
    Ok(())
}

/// One pass of the duty: the overseer mailbox's compaction, the prune, then
/// the stderr's bound, which runs whatever the prune's outcome, since a
/// prune that fails on every pass writes its cause to that file each time.
/// A prune that fails fails the pass, its cause first; a refused
/// compaction, each record left for want of its lock, unjudged scratch and
/// a stderr that could not be cut are the causes of a pass that otherwise
/// ran, and follow a failed prune's cause.
fn run(ctx: &Context, tick: &Tick) -> Result<Produced> {
    let refused = compact(&ctx.settings);
    let pruned = prune(ctx, tick);
    let bounded = bound_stderr(&ctx.paths.dir.join(crate::effects::WATCH_ERR_FILE))
        .err()
        .map(|e| format!("stderr=uncut {e}"));
    let (pruned, failed) = match pruned {
        Ok(pruned) => (pruned, None),
        Err(e) => (Pruned::default(), Some(e)),
    };
    let causes: Vec<String> = refused
        .into_iter()
        .chain(pruned.unlocked)
        .chain(pruned.unjudged)
        .chain(bounded)
        .collect();
    match failed {
        None => Ok(Produced {
            failed: (!causes.is_empty()).then(|| causes.join("\n")),
            ..Produced::default()
        }),
        Some(e) if causes.is_empty() => Err(e),
        Some(e) => Err(crate::error::Error::Artifact {
            key: e.key(),
            cause: std::iter::once(e.to_string())
                .chain(causes)
                .collect::<Vec<_>>()
                .join("\n"),
        }),
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows plant the fleet and the files, and commit the fleet transition through the one dispatcher"
)]
mod tests {
    use std::time::{Duration, Instant, UNIX_EPOCH};

    use serde_json::json;

    use super::*;

    const NOW: u64 = 1_769_700_000;

    fn aged(path: &Path) {
        aged_by(path, 10);
    }

    fn aged_by(path: &Path, days: u64) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(NOW - days * SECS_PER_DAY))
            .unwrap();
    }

    fn plant(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        aged(path);
    }

    fn settings(root: &Path) -> Settings {
        settings_with(root, &[])
    }

    fn settings_with(root: &Path, extra: &[(&str, &str)]) -> Settings {
        settings_at(root, root, extra)
    }

    fn settings_at(root: &Path, state_dir: &Path, extra: &[(&str, &str)]) -> Settings {
        let environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = extra
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        crate::settings::load(
            &agent_runtime::settings::Roots {
                project: root.to_path_buf(),
                common: root.to_path_buf(),
            },
            &environment,
            &crate::settings::Flags {
                state_dir: Some(state_dir.to_path_buf()),
                private_env: true,
            },
        )
        .unwrap()
    }

    fn env() -> Env {
        Env {
            now_secs: NOW,
            now_nanos: u128::from(NOW) * 1_000_000_000,
            nonce: 0,
            owner: None,
        }
    }

    /// The duty's own commit: `prune-records` through the one dispatcher.
    fn prune_records(fleet: &Path, rows: &[PlannedRows], cutoff: u64) -> Result<Confirmed> {
        let applied = crate::ops::apply(
            fleet,
            &Request::PruneRecords(PruneRecords {
                lanes: rows.to_vec(),
                cutoff,
            }),
            &env(),
            Locking::FLOCK,
        )?;
        let Report::PruneRecords(report) = applied.report else {
            unreachable!("prune-records reports itself")
        };
        Ok(Confirmed {
            items: report.confirmed.into_iter().collect(),
            dropped: report.lanes,
        })
    }

    #[test]
    fn a_directive_receipt_and_a_wall_relaunch_log_written_after_the_fleet_commit_stand() {
        let world = tempfile::tempdir().unwrap();
        let root = world.path().canonicalize().unwrap();
        let fleet = root.join(record::FLEET_FILE_NAME);
        let old = clock::iso_utc(NOW - 10 * SECS_PER_DAY);
        std::fs::write(
            &fleet,
            serde_json::to_vec(&json!({
                "issue_id": "oversee", "launch_queue": [], "fleet_log": [], "intents": [],
                "lanes": [{"item": "KEN-0", "status": "running", "launched_at": old},
                          {"item": "KEN-9", "status": "done", "launched_at": old}]
            }))
            .unwrap(),
        )
        .unwrap();
        let record = state::item_path(&root, "KEN-9");
        plant(&record, "{}\n");
        let kept = crate::send::receipt_path(&root, "KEN-2", "r0");
        plant(&kept, "{}\n");
        aged(kept.parent().unwrap());
        let log = root.join("wall-relaunch-KEN-9.log");
        plant(&log, "relaunched\n");
        let late = crate::send::receipt_path(&root, "KEN-2", "r1");
        let pruned = judged_pass(
            &fleet,
            &Paths::of(&fleet).unwrap(),
            &settings(&root),
            Locking::FLOCK,
            NOW,
            None,
            |rows, cutoff| {
                let confirmed = prune_records(&fleet, rows, cutoff)?;
                std::fs::write(&late, "{}\n").unwrap();
                std::fs::write(&log, "relaunched\nagain\n").unwrap();
                Ok(confirmed)
            },
        )
        .unwrap();
        assert_eq!(pruned.paths, vec![record.clone()]);
        assert!(!record.exists());
        for path in [&kept, &late, &log] {
            assert!(path.exists(), "{} stands", path.display());
        }
        // A retention of none fails the pass by key and value before it
        // plans or removes anything.
        plant(&record, "{}\n");
        let failed = pass(
            &fleet,
            &Paths::of(&fleet).unwrap(),
            &settings_with(&root, &[("ORCH_RECORD_RETENTION_DAYS", "0")]),
            Locking::FLOCK,
            NOW,
        )
        .map(|p| p.paths)
        .unwrap_err();
        assert_eq!(failed.key(), "setting-invalid", "{failed}");
        assert!(record.exists(), "nothing removed");
    }

    #[test]
    fn a_closed_intents_notice_written_after_the_fleet_commit_reaches_its_owner() {
        let world = tempfile::tempdir().unwrap();
        let root = world.path().canonicalize().unwrap();
        let fleet = root.join(record::FLEET_FILE_NAME);
        let old = clock::iso_utc(NOW - 10 * SECS_PER_DAY);
        let id = "request-transfer:overseer:3:1-1";
        std::fs::write(
            &fleet,
            serde_json::to_vec(&json!({
                "issue_id": "oversee", "lanes": [], "launch_queue": [], "fleet_log": [],
                "intents": [{
                    "id": id, "op": "request-transfer", "target": "overseer:3",
                    "created_at": old, "completed_at": old, "outcome": "failed",
                    "notice": {"key": "job-launch-failed", "text": "the owner reads this", "owner": "owed"}
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        plant(
            &root.join("intents").join(format!("{id}.notice")),
            "an earlier, interrupted delivery\n",
        );
        let ready = root.join("mail-ready");
        let release = root.join("mail-release");
        let received = root.join("mail-received");
        let mail = root.join("lane-mail");
        crate::write_executable(
            &mail,
            format!(
                "#!/bin/sh\nwhile [ \"$1\" != --file ]; do shift; done\n: > '{}'\nn=0\nwhile [ ! -e '{}' ]; do n=$((n + 1)); [ \"$n\" -lt 3000 ] || exit 98; sleep 0.01; done\ncat -- \"$2\" > '{}'\n",
                ready.display(),
                release.display(),
                received.display()
            ),
        );
        let mut settings = settings(&root);
        settings.lane_mail_cli = mail;
        std::thread::scope(|scope| {
            let mut sender = None;
            judged_pass(
                &fleet,
                &Paths::of(&fleet).unwrap(),
                &settings,
                Locking::FLOCK,
                NOW,
                None,
                |rows, cutoff| {
                    let confirmed = prune_records(&fleet, rows, cutoff)?;
                    sender = Some(scope.spawn(|| {
                        crate::effects::reconcile(
                            &fleet,
                            &settings,
                            &env(),
                            Locking::FLOCK,
                            &agent_runtime::clock::SystemClock,
                        )
                    }));
                    let deadline = Instant::now() + Duration::from_secs(30);
                    while !ready.exists() {
                        assert!(Instant::now() < deadline, "the mailbox was asked");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(confirmed)
                },
            )
            .unwrap();
            std::fs::write(&release, "").unwrap();
            sender.expect("the reconcile ran").join().unwrap().unwrap();
        });
        let doc = state::load(&fleet).unwrap().unwrap().doc;
        assert_eq!(doc["intents"][0]["notice"]["owner"], json!("sent"));
        assert_eq!(
            std::fs::read_to_string(&received).unwrap(),
            "the owner reads this\n"
        );
    }

    /// The checkout's scratch, in the default layout where `tmp/` is the
    /// state directory, past the retention: the watch's duty removes an
    /// entry only once no citing text names it, no running process names
    /// it, its name carries no item with a standing record and it is not the
    /// live follow's reader folder. The pass a fleetless close-out runs
    /// judges no scratch, and the progress folder, here outside the
    /// checkout, loses only its sent stamped reports.
    #[test]
    fn scratch_goes_once_nothing_cites_holds_or_names_it() {
        let world = tempfile::tempdir().unwrap();
        let top = world.path().canonicalize().unwrap();
        let root = top.join("checkout");
        let tmp = root.join("tmp");
        let fleet = tmp.join(record::FLEET_FILE_NAME);
        let progress = top.join("reports");
        // A name a running process names is held, so each entry that goes,
        // and the one the test's own follow holds, carries this run's own
        // tag, which no other process spells.
        let tag = name_of(&top).replace('.', "");
        plant(
            &fleet,
            &json!({
                "issue_id": "oversee", "lanes": [], "launch_queue": [], "fleet_log": [],
                "intents": [], "standing": [{"text": "keep tmp/cited.md for the owner"}],
                "controller": {"handoff": "ops/overseer.md"}
            })
            .to_string(),
        );
        let item = state::item_path(&tmp, "KEN-7");
        std::fs::create_dir_all(item.parent().unwrap()).unwrap();
        // A JSON string escapes the line break before a name it opens.
        std::fs::write(&item, "{\"notes\": \"Keep:\\nitem-cited.json\"}\n").unwrap();
        // A closed item: its folder keeps only its record's lock.
        plant(
            &agent_runtime::record::lock_path(&state::item_path(&tmp, "KEN-8")),
            "",
        );
        plant(
            &tmp.join("handoffs").join("OVERSEER-HANDOFF.md"),
            "Read tmp/handed.md.\n",
        );
        plant(
            &root.join("ops").join("overseer.md"),
            "Read tmp/recovery.md\n",
        );
        plant(
            &root.join("kendex.settings.toml"),
            "[env]\nDEV_VALIDATE_CMD = \"bash tmp/nested-slot.sh\"\nKENDEX_ENV_FILE = \"config/private.env\"\n",
        );
        plant(
            &root.join("config").join("private.env"),
            "DEV_VALIDATE_RANGE_CMD=\"bash tmp/private-slot.sh\"\n",
        );
        plant(&tmp.join("oversee-watch.log"), "1\n");
        let young = tmp.join("young-brief.md");
        std::fs::write(&young, "Research: tmp/chain.md\n").unwrap();
        let reader = |name: &str, days: u64| {
            let dir = tmp.join(name);
            plant(&dir.join("follow.sh"), "tail\n");
            std::os::unix::fs::symlink(tmp.join("oversee-watch.log"), dir.join("watch.log"))
                .unwrap();
            aged_by(&dir, days);
            dir
        };
        let live = reader("waiter.live01", 8);
        let ended = reader(&format!("waiter.{tag}r"), 10);
        let waited = tmp.join(format!("waiter.{tag}w"));
        plant(&waited.join("wait.exit"), "0\n");
        aged(&waited);
        let lane_mail = tmp.join("lane-mail").join("KEN-1");
        plant(&lane_mail.join("to-lane.jsonl"), "");
        aged(&tmp.join("lane-mail"));
        let held = tmp.join(format!("follow-{tag}.log"));
        plant(&held, "a follow reads this\n");
        // An entry nothing keeps cites nothing: the brief goes, and the note
        // only it names goes with it.
        let brief = tmp.join(format!("brief-{tag}.md"));
        plant(&brief, &format!("Read tmp/note-{tag}.md\n"));
        let unsent = progress.join("01-01-00-01.md");
        let sent = progress.join("01-01-00-00.md");
        let rows: Vec<(PathBuf, bool)> = vec![
            (fleet.clone(), true),
            (tmp.join("cited.md"), true),
            (tmp.join("item-cited.json"), true),
            (tmp.join("handed.md"), true),
            (tmp.join("recovery.md"), true),
            (tmp.join("nested-slot.sh"), true),
            (tmp.join("private-slot.sh"), true),
            (tmp.join("chain.md"), true),
            (held.clone(), true),
            (tmp.join("lane-status-KEN-7.md"), true),
            (tmp.join("oversee-watch.err"), true),
            (tmp.join(".gitkeep"), true),
            (tmp.join("other.lock"), true),
            (unsent.clone(), true),
            (unsent.with_extension("notice.json"), true),
            (progress.join(format!("summary-{tag}.md")), true),
            (tmp.join(format!("KEN-8-{tag}.md")), false),
            (tmp.join(format!("inventory-{tag}.json")), false),
            (brief.clone(), false),
            (tmp.join(format!("note-{tag}.md")), false),
            (sent.clone(), false),
        ];
        for (path, _) in &rows {
            if ![&fleet, &held, &brief].contains(&path) {
                plant(path, "scratch\n");
            }
        }
        aged(&progress);
        let settings = settings_at(
            &root,
            &tmp,
            &[("ORCH_PROGRESS_REPORT_DIR", progress.to_str().unwrap())],
        );
        let paths = Paths::of(&fleet).unwrap();
        let closed_out = pass(&fleet, &paths, &settings, Locking::FLOCK, NOW).unwrap();
        assert_eq!(closed_out.paths, vec![sent.clone()]);
        let mut follow = std::process::Command::new("tail")
            .arg("-f")
            .arg(&held)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ctx = Context {
            fleet: fleet.clone(),
            paths,
            settings,
            locking: Locking::FLOCK,
        };
        let baseline = crate::watch::baseline::Baseline::default();
        let pruned = prune(
            &ctx,
            &Tick {
                duty: crate::schedule::Duty::Retention,
                now: Instant::now(),
                wall: NOW,
                baseline: &baseline,
                clock: &agent_runtime::clock::SystemClock,
            },
        );
        follow.kill().unwrap();
        follow.wait().unwrap();
        let pruned = pruned.unwrap();
        assert_eq!(pruned.unjudged, None);
        let folders = [
            (young, true),
            (live, true),
            (lane_mail, true),
            (ended, false),
            (waited, false),
        ];
        for (path, stays) in rows.into_iter().chain(folders) {
            assert_eq!(
                std::fs::symlink_metadata(&path).is_ok(),
                stays,
                "{}",
                path.display()
            );
        }
    }

    /// A prune that fails, here on a retention of none, still bounds the
    /// watch's stderr it writes its cause to, and the pass fails with that
    /// cause first and the compaction's after it.
    #[test]
    fn a_failed_prune_still_bounds_the_watch_stderr() {
        let world = tempfile::tempdir().unwrap();
        let root = world.path().canonicalize().unwrap();
        let fleet = root.join(record::FLEET_FILE_NAME);
        let err = root.join(crate::effects::WATCH_ERR_FILE);
        std::fs::write(&err, vec![b'x'; ERR_BYTES as usize + 1]).unwrap();
        let mut settings = settings_with(&root, &[("ORCH_RECORD_RETENTION_DAYS", "0")]);
        settings.lane_mail_cli = root.join("lane-mail-absent");
        let ctx = Context {
            paths: Paths::of(&fleet).unwrap(),
            fleet,
            settings,
            locking: Locking::FLOCK,
        };
        let baseline = crate::watch::baseline::Baseline::default();
        let failed = run(
            &ctx,
            &Tick {
                duty: crate::schedule::Duty::Retention,
                now: Instant::now(),
                wall: NOW,
                baseline: &baseline,
                clock: &agent_runtime::clock::SystemClock,
            },
        )
        .unwrap_err();
        assert_eq!(failed.key(), "setting-invalid", "{failed}");
        let causes: Vec<String> = failed.to_string().lines().map(str::to_owned).collect();
        assert!(
            causes[1..]
                .iter()
                .any(|line| line.starts_with("lane-mail compact item=overseer")),
            "{causes:?}"
        );
        assert!(std::fs::metadata(&err).unwrap().len() <= ERR_KEPT);
    }

    /// Past its bound the watch's stderr keeps its newest whole lines, and
    /// a line its appending writer writes after the cut lands after them;
    /// under its bound it is left as written.
    #[test]
    fn the_watch_stderr_past_its_bound_keeps_its_newest_whole_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversee-watch.err");
        std::fs::write(&path, "one cause\n").unwrap();
        bound_stderr(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one cause\n");
        let text: String = (0..100_000).map(|n| format!("cause {n:07}\n")).collect();
        assert!(text.len() as u64 > ERR_BYTES);
        std::fs::write(&path, &text).unwrap();
        let mut writer = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        bound_stderr(&path).unwrap();
        writer.write_all(b"after\n").unwrap();
        let kept = std::fs::read_to_string(&path).unwrap();
        let lines = kept.strip_suffix("after\n").unwrap();
        assert!(lines.len() as u64 <= ERR_KEPT, "{}", lines.len());
        assert!(lines.starts_with("cause "), "a whole first line");
        assert!(text.ends_with(lines), "the newest lines, in order");
    }

    #[test]
    fn a_progress_report_is_known_by_its_stamped_name() {
        for (name, want) in [
            ("01-01-00-00.md", true),
            ("12-31-23-59-succession.md", true),
            ("notes.md", false),
            ("1-01-00-00.md", false),
            ("01-01-00-00.txt", false),
            ("01-01-00-00-x.md", false),
        ] {
            assert_eq!(is_progress_report(name), want, "{name}");
        }
    }
}
