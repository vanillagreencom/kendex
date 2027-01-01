//! The hosted readings of the lane duty: the preparation, stall, start-stall,
//! long-lane and handoff readings of a hosted lane, a Pi lane's session rows,
//! its status verb, over the fleet record's hosted lanes and inside the lane
//! duty's pass (`watch::lanes`); the finished close of a merged lane, local
//! or hosted; and the provider calls a hosted launch makes, the run of a
//! `pane=verb` provider's prefix among them.
//!
//! Provider reads run on the record's host. A handoff batches its reads
//! through `read-many`, whose row status distinguishes missing files from
//! failures. A `cat` that exits 2 is a missing file only once a `touch`
//! of the host answers, and every other status, and every call the dispatch
//! refused (`host-kind-verb`, `host-local`, `host-busy`), is unreadable with
//! its cause and never "no file". The capability line a host declares is
//! read once per host per pass; a record naming no host is the `local`
//! kind, whose line the dispatch answers in process.
//!
//! The one close: the close verb (`orch-runtime --state-dir DIR op --fleet`
//! over a `close-lane` request, from the scripts directory the pass
//! carries) is the irreversible step's owner and writes the lane record;
//! the watch says it asked by a marker it creates exclusively under its own
//! state directory before the verb starts, beside the wall relaunch
//! markers. An answer that closed nothing removes the marker; a
//! close that answered `closed` keeps it until the next pass reads the lane
//! record out of flight. A marker standing beside a lane still in flight is
//! a close whose end this runtime did not see: nothing is closed again, the
//! pass names it as its failure each pass, and the lane is the operator's.
//! The baseline rows (`lane-stalled`, `start-stalled`, `lane-long`,
//! `lane-prepare`, `close-pending`, `park-owed`) go through the runner's commit as every
//! row does.

// Every reading is matched variant by variant.
#![deny(clippy::wildcard_enum_match_arm)]

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use agent_runtime::clock;
use agent_runtime::host;
use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::protocol::Outcome;
use agent_runtime::reading::Reading;
use agent_runtime::record::Document;
use agent_runtime::rows;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::verify::wire::{Branch, Nullable, Pull};

use super::Produced;
use super::baseline::Change;
use super::events::Event;
use super::github::{FinishedDelivery, FinishedMerge, finished_merge};
use super::lanes::{
    Counters, HandoffReading, Pass, STATE_UNREAD, clear, counters_of, doc_of, fail, handoff_places,
    lane_name, set, standing_record, step_of, validation_runs_of,
};
use super::tracker::{self, Assignment, QUOTA_ROW, Quota};
use crate::marker;
use crate::ops::CLOUD_KIND;
use crate::settings;
use crate::state::{self, Lane, LaneStatus};
use agent_runtime::accounts::Roster;

/// The tag the lane duty's provider calls are counted under.
const TAG: &str = "lanes";
/// The bound on one provider read: an ssh round trip behind the slot wait
/// (`ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS`, 30 s).
/// The close's fetch of the landed base, sandbox stop check and mail power
/// restore take it too.
pub(crate) const READ_BOUND: Duration = Duration::from_secs(120);
/// The bound on a provider close or park's sandbox stop: both archive the
/// lane's records before answering.
pub(crate) const CLOSE_BOUND: Duration = Duration::from_secs(900);
/// The bound on the close verb: its provider reads, each under
/// [`READ_BOUND`], the tracker's verdict and the mailbox, then at most one
/// provider archive under [`CLOSE_BOUND`]. A park keeps the worktree and
/// stops its sandbox instead of calling the provider's close.
const CLOSE_VERB_BOUND: Duration = Duration::from_secs(1800);
/// The runtime's own entry under the scripts directory the pass carries,
/// which the close verb runs through as its own process.
pub const ORCH_RUNTIME: &str = "orch-runtime";
/// The rows this module keeps.
pub const STALLED_ROW: &str = "lane-stalled";
pub const PREPARE_ROW: &str = "lane-prepare";
/// `close-pending<TAB><lane><TAB><row>|[owed|]<key>`: a finished close
/// retried while its notification row still reads `<key>|reported`.
/// `owed|` records that the close-out notice was emitted for that key.
pub const CLOSE_PENDING_ROW: &str = "close-pending";
const OWED_PREFIX: &str = "owed|";
/// `lane-left<TAB><lane><TAB><screen key>|reported`: the screen under which
/// a merged lane read neither idle nor exited was asked whether its work
/// left nothing behind.
pub const LEFT_ROW: &str = "lane-left";
/// `park-owed<TAB><item><TAB><result>`: the last result told of the park a
/// stopped record still owes, cleared once the record owes none.
pub const PARK_OWED_ROW: &str = "park-owed";
/// `clone-root<TAB><item><TAB><clone>`: the clone a hosted lane's worktree
/// `.git` named on the last pass that read it, kept once the worktree is
/// gone, since the merge's saved state stays in that clone.
pub const CLONE_ROW: &str = "clone-root";

/// The reads the hosted arms take beyond the scripts directory, injected
/// so a row plants them: `gh` as the GitHub duty resolves it, the account
/// roster for a draft pull request's credit, and the fleet's checkout and
/// settings, whose repositories a lane naming none is read in.
pub struct Reads<'a> {
    pub gh: &'a Path,
    /// `agent-runtime accounts roster` (`accounts::roster`), read once per pass and
    /// only for a cloud lane whose pull request is a draft.
    pub roster: &'a dyn Fn() -> Result<Roster, String>,
    /// The fleet's checkout, whose own repository comes first.
    pub project: &'a Path,
    /// The connected repositories, after the fleet's own.
    pub reads: &'a crate::settings::ReadSettings,
}

/// A provider's answer about a file or a process on its host:
/// the subject read, a read that found none, or a read that failed, with
/// the cause as one line.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer<T> {
    Live(T),
    Gone,
    Unreadable { cause: String },
}

// --- the capability line ----------------------------------------------------

/// Where a kind's lane files are read (`files=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    Local,
    Verb,
    None,
}

/// How a kind's lane is judged (`status=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pane,
    Verb,
    Task,
    None,
}

/// Where a kind's pane is captured and written (`pane=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneKind {
    Local,
    Verb,
}

/// The keys of a host kind's capability line the lane duty acts on
/// (`schemas/lane-host.md` § Host kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// The host's kind (`kind=`), the word a host run's start records.
    pub kind: &'static str,
    pub files: Files,
    pub status: Status,
    pub pane: PaneKind,
    /// How the kind launches a lane (`launch=`); `None` where the line
    /// names none. The accounts judge admits a `cloud-session` host's
    /// account only with repository access.
    pub launch: Option<Launch>,
    /// How a kind's lane is stopped (`stop=`); `None` where the line names
    /// none, which no close has an arm for.
    pub stop: Option<StopKind>,
    /// Whether the kind's provider holds the `stop-sandbox` and `start`
    /// pair (`park=`).
    pub park: ParkKind,
    /// The credit a kind's lane spends (`pool=`).
    pub pool: CreditPool,
    /// Whether the kind's provider runs a validation unit (`validate=`).
    pub validate: UnitKind,
    /// The provider supports the row window on `cat`.
    pub session_rows: bool,
    /// The provider can prove a running worker's worktree on `status`.
    pub worktree_status: bool,
    pub status_activity: bool,
    /// The provider can preserve the item branch in a full close.
    pub preserve_branch: bool,
    pub preserve_file: bool,
    /// The provider binds a harness start and guarded close to a sandbox generation.
    pub admission: bool,
}

/// Whether a kind's provider runs a validation unit on its host
/// (`validate=`): `Verb` serves the `validate` verb, `None` names no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind {
    Verb,
    None,
}

/// The credit a kind's lane spends (`pool=`): an account's plan, or the
/// cloud's credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditPool {
    Plan,
    CloudCredit,
}

impl CreditPool {
    pub fn word(self) -> &'static str {
        match self {
            CreditPool::Plan => "plan",
            CreditPool::CloudCredit => "cloud-credit",
        }
    }
}

/// The closed value sets for the required keys of a capability line
/// (`schemas/lane-host.md` § Host kinds).
const CAPABILITY_SETS: [(&str, &[&str]); 12] = [
    ("kind", &["local", "ssh", "claude-cloud", "codex-cloud"]),
    ("launch", &["window", "ssh", "cloud-session", "cloud-task"]),
    ("channel", &["mailbox", "session", "task"]),
    ("files", &["local", "verb", "none"]),
    ("status", &["pane", "verb", "task", "none"]),
    ("stop", &["window", "verb", "none"]),
    ("relaunch", &["resume", "fresh"]),
    ("park", &["verb", "none"]),
    ("accounts", &["verb", "none"]),
    ("pool", &["plan", "cloud-credit"]),
    ("land", &["lane", "handoff"]),
    ("pane", &["local", "verb"]),
];

/// How a kind's lane is stopped (`stop=`): its window's harness through this
/// host's process table, the provider's `stop` verb, or nothing this machine
/// can reach (a cloud session, which the operator archives).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    Window,
    Verb,
    None,
}

/// Whether a kind's provider stops a sandbox with its disk kept and starts
/// it again (`park=`): `Verb` holds the `stop-sandbox` and `start` pair,
/// `None` neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkKind {
    Verb,
    None,
}

/// How a kind launches a lane (`launch=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Window,
    Ssh,
    CloudSession,
    CloudTask,
}

impl Capabilities {
    /// The `local` kind's line, the one a record naming no other host runs
    /// under.
    pub fn local() -> Capabilities {
        Capabilities::parse(crate::provider::LOCAL_LINE)
            .expect("the local kind's line is a whole line")
    }

    /// One tab-separated `key=value` line holding every key of
    /// [`CAPABILITY_SETS`] once, with optional extensions. Missing required
    /// keys, repeated or unknown keys, and invalid values are refused
    /// `capability-invalid key=KEY value=VALUE`.
    pub fn parse(line: &str) -> Result<Capabilities, String> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        if line.contains('\n') {
            return Err("capability-invalid key=line value=lines".to_owned());
        }
        let mut given: BTreeMap<&str, &str> = BTreeMap::new();
        for field in line.split('\t') {
            let (key, value) = field.split_once('=').unwrap_or((field, ""));
            let allowed = match key {
                "peer-mail" | "validate" | "session-rows" | "worktree-status"
                | "preserve-branch" | "preserve-file" | "admission" | "status-activity" => {
                    value == "verb"
                }
                _ => CAPABILITY_SETS
                    .iter()
                    .find(|(k, _)| *k == key)
                    .is_some_and(|(_, set)| set.contains(&value)),
            };
            if !allowed || given.insert(key, value).is_some() {
                return Err(format!("capability-invalid key={key} value={value}"));
            }
        }
        if let Some((key, _)) = CAPABILITY_SETS.iter().find(|(k, _)| !given.contains_key(k)) {
            return Err(format!("capability-invalid key={key} value="));
        }
        let of = |key: &str| given.get(key).copied().unwrap_or("");
        Ok(Capabilities {
            kind: CAPABILITY_SETS[0]
                .1
                .iter()
                .find(|kind| **kind == of("kind"))
                .copied()
                .unwrap_or(""),
            files: match of("files") {
                "local" => Files::Local,
                "verb" => Files::Verb,
                _ => Files::None,
            },
            status: match of("status") {
                "pane" => Status::Pane,
                "verb" => Status::Verb,
                "task" => Status::Task,
                _ => Status::None,
            },
            pane: match of("pane") {
                "verb" => PaneKind::Verb,
                _ => PaneKind::Local,
            },
            launch: Some(match of("launch") {
                "window" => Launch::Window,
                "ssh" => Launch::Ssh,
                "cloud-session" => Launch::CloudSession,
                _ => Launch::CloudTask,
            }),
            stop: Some(match of("stop") {
                "window" => StopKind::Window,
                "verb" => StopKind::Verb,
                _ => StopKind::None,
            }),
            park: match of("park") {
                "verb" => ParkKind::Verb,
                _ => ParkKind::None,
            },
            pool: match of("pool") {
                "plan" => CreditPool::Plan,
                _ => CreditPool::CloudCredit,
            },
            validate: match of("validate") {
                "verb" => UnitKind::Verb,
                _ => UnitKind::None,
            },
            session_rows: of("session-rows") == "verb",
            worktree_status: of("worktree-status") == "verb",
            status_activity: of("status-activity") == "verb",
            preserve_branch: of("preserve-branch") == "verb",
            preserve_file: of("preserve-file") == "verb",
            admission: of("admission") == "verb",
        })
    }
}

/// The host a lane's provider reads run under: the record's `host`, the
/// cloud kind for a record whose `kind` is the cloud kind and names no
/// host, else `local`.
pub fn host_of(lane: &Lane) -> &str {
    match lane.host.as_deref() {
        Some(host) if !host.is_empty() => host,
        Some(_) | None => {
            if lane.kind.as_deref() == Some(CLOUD_KIND) {
                CLOUD_KIND
            } else {
                "local"
            }
        }
    }
}

/// The capability line of every host the lanes given name, read once each
/// per pass: the `local` kind answers in-process; any other host through
/// [`capabilities`]. A line that could not be read or parsed
/// keeps its cause, and every read of a lane on that host is then
/// unreadable with it, never judged off the local kind. The lane duty hands
/// the lanes the pass judges, the in-flight ones alone: a `parked`, `done`
/// or `stopped` record keeps its host, and a provider that is gone would
/// otherwise be asked every pass and its failure said ahead of a live
/// lane's. The heartbeat's ended-lane read (`ended::listed`) also hands the
/// `stopped` record of an item no tracker read answered ended, once per
/// heartbeat.
pub struct Hosts {
    lines: BTreeMap<String, Result<Capabilities, String>>,
}

impl Hosts {
    pub fn read<'a>(scripts: &Path, lanes: impl IntoIterator<Item = &'a Lane>) -> Hosts {
        Self::in_pass(&PassReads::default(), scripts, lanes)
    }

    pub(super) fn in_pass<'a>(
        reads: &PassReads,
        scripts: &Path,
        lanes: impl IntoIterator<Item = &'a Lane>,
    ) -> Hosts {
        let mut lines = BTreeMap::new();
        for lane in lanes {
            let host = host_of(lane);
            if host == "local" || lines.contains_key(host) {
                continue;
            }
            lines.insert(host.to_owned(), reads.capabilities(scripts, host));
        }
        Hosts { lines }
    }

    /// The line the lane's host declares, or the cause it could not be read.
    pub fn of(&self, lane: &Lane) -> Result<Capabilities, String> {
        let host = host_of(lane);
        if host == "local" {
            return Ok(Capabilities::local());
        }
        self.lines.get(host).cloned().unwrap_or_else(|| {
            Err(format!(
                "host-capabilities-unread host={host} cause=host-unread"
            ))
        })
    }

    /// The hosts whose line could not be read, with the cause, for the pass
    /// to say once each.
    pub fn unreadable(&self) -> impl Iterator<Item = &str> {
        self.lines
            .values()
            .filter_map(|line| line.as_ref().err().map(String::as_str))
    }
}

/// Observations shared by the due duties of one scheduler pass. Each key
/// records its answer, including a refusal. Only callers of that same key
/// wait for its provider read, and the map lock is released before I/O.
#[derive(Clone, Default)]
pub(crate) struct PassReads(Arc<Readings>);

#[derive(Default)]
struct Readings {
    account_host: Option<PathBuf>,
    capabilities: ReadingsBy<PathBuf, Result<Capabilities, String>>,
    roots: ReadingsBy<Attempt, Result<String, String>>,
    rows: ReadingsBy<(Attempt, String), Answer<SessionRows>>,
}

struct ReadingsBy<K, V>(Mutex<BTreeMap<K, Arc<OnceLock<V>>>>);

impl<K, V> Default for ReadingsBy<K, V> {
    fn default() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
}

impl<K: Ord, V: Clone> ReadingsBy<K, V> {
    fn read(&self, key: K, read: impl FnOnce() -> V) -> V {
        let cell = Arc::clone(super::lock(&self.0).entry(key).or_default());
        cell.get_or_init(read).clone()
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Attempt {
    host: String,
    item: String,
    repo: Option<String>,
    harness: Option<String>,
    session: Option<String>,
    attempt: Option<String>,
    since: Option<String>,
    pane: Option<String>,
    server: Option<u64>,
    server_start: Option<u64>,
    pid: Option<u64>,
    start: Option<String>,
}

impl Attempt {
    fn of(lane: &Lane) -> Self {
        let launch = lane.launch.as_ref();
        Self {
            host: host_of(lane).to_owned(),
            item: lane.item.clone(),
            repo: lane.repo.clone(),
            harness: lane.harness.clone(),
            session: lane.session_id.clone(),
            attempt: lane.launch_attempt().map(str::to_owned),
            since: lane.session_since.clone(),
            pane: launch.and_then(|launch| launch.pane.clone()),
            server: launch.and_then(|launch| launch.server),
            server_start: launch.and_then(|launch| launch.server_start),
            pid: launch.and_then(|launch| launch.pid),
            start: launch.and_then(|launch| launch.start.clone()),
        }
    }
}

impl PassReads {
    pub(super) fn for_watch(account_host: Option<&str>) -> Self {
        Self(Arc::new(Readings {
            account_host: account_host.map(host_key),
            ..Readings::default()
        }))
    }

    pub(super) fn capabilities(&self, _scripts: &Path, host: &str) -> Result<Capabilities, String> {
        self.capability_line(host, host_key(host), TAG)
    }

    /// Share the configured provider, whose read is bounded for accounts
    /// even if a lane duty reaches the host first.
    pub(crate) fn account_capabilities(&self, host: &str) -> Option<Result<Capabilities, String>> {
        let key = host_key(host);
        (self.0.account_host.as_ref() == Some(&key))
            .then(|| self.capability_line(host, key, agent_runtime::accounts::TAG))
    }

    fn capability_line(
        &self,
        host: &str,
        key: PathBuf,
        tag: &'static str,
    ) -> Result<Capabilities, String> {
        // This is an in-line provider read. Either caller can win the
        // initializer, so the pass gives both the configured account host's
        // short bound before any duty runs.
        let bound = if self.0.account_host.as_ref() == Some(&key) {
            crate::ops::accounts::REQUEST_BOUND
        } else {
            READ_BOUND
        };
        self.0
            .capabilities
            .read(key, || read_capabilities(host, bound, tag))
    }

    fn ready_capabilities(&self, host: &str) -> Option<Result<Capabilities, String>> {
        let capabilities = self.0.capabilities.0.try_lock().ok()?;
        capabilities.get(&host_key(host))?.get().cloned()
    }

    /// The launch journal proves its mail root. For a legacy journal with
    /// matching launch identity, share the provider worktree read.
    pub(super) fn with_session_root<'a>(
        &self,
        lane: &'a Lane,
        intents: &[Intent],
        caps: Capabilities,
    ) -> Result<Cow<'a, Lane>, String> {
        session_root(lane, intents, || {
            if caps.worktree_status {
                self.0
                    .roots
                    .read(Attempt::of(lane), || {
                        status_worktree(host_of(lane), &lane.item, READ_BOUND)
                    })
                    .map(Some)
            } else {
                Ok(None)
            }
        })
    }
}

/// The absolute executable path the dispatch uses for an external provider.
fn host_key(host: &str) -> PathBuf {
    if matches!(host, "" | crate::provider::LOCAL | crate::ops::CLOUD_KIND) {
        return PathBuf::from(host);
    }
    std::path::absolute(host).unwrap_or_else(|_| PathBuf::from(host))
}

// --- the provider calls -----------------------------------------------------

fn exit_code(out: &std::process::Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

/// One provider read on `host` under [`READ_BOUND`]; `Err` is a call the
/// dispatch refused (`host-busy` among them), or one that could not run or
/// answer within the bound. The scripts directory the hosted readings carry
/// names the runtime's own entry, never the provider.
fn lane_host(_scripts: &Path, host: &str, args: &[&str]) -> Result<std::process::Output, String> {
    crate::provider::call(host, args, None, READ_BOUND, TAG).map_err(|f| f.to_string())
}

/// The cause word of a call that answered non-zero: the verb, then its
/// [`status_cause`].
fn cause_of(verb: &str, out: &std::process::Output) -> String {
    format!("{verb} {}", status_cause(out))
}

/// The status of a call that answered non-zero and its refusal line
/// ([`crate::provider::cause_line`]).
fn status_cause(out: &std::process::Output) -> String {
    format!(
        "exit={} {}",
        exit_code(out),
        crate::provider::cause_line(&host::stderr_text(out))
    )
}

/// The capability line `host` declares, parsed, or the cause.
pub fn capabilities(_scripts: &Path, host: &str) -> Result<Capabilities, String> {
    read_capabilities(host, READ_BOUND, TAG)
}

fn read_capabilities(
    host: &str,
    bound: Duration,
    tag: &'static str,
) -> Result<Capabilities, String> {
    crate::provider::capabilities(host, bound, tag)
        .map_err(|cause| format!("host-capabilities-unread host={host} cause={cause}"))
}

/// Mail's opt-in is independent of the ordinary capability line and cache.
pub(super) fn watch_changes_supported(host: &str) -> Option<bool> {
    let out = crate::provider::call(
        host,
        &["capabilities", "--watch-changes-v1"],
        None,
        Duration::from_secs(1),
        "mail",
    )
    .ok()?;
    if out.status.code() == Some(2) {
        return Some(false);
    }
    if !out.status.success() {
        return None;
    }
    let line = std::str::from_utf8(&out.stdout).ok()?;
    let line = line.strip_suffix('\n').unwrap_or(line);
    if let Some(base) = line.strip_suffix("\twatch-changes=verb") {
        return Capabilities::parse(base).ok().map(|_| true);
    }
    Capabilities::parse(line).ok().map(|_| false)
}

/// The report's short-call budget and Mail's prefetch lead.
pub(super) const WATCH_CHANGES_BOUND: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
pub(super) struct WatchChanges {
    pub since: Option<String>,
    pub position: String,
    pub mail: MailChanges,
}

#[derive(Deserialize)]
pub(super) struct MailChanges {
    pub complete: bool,
    pub as_of: Option<u64>,
    pub items: BTreeSet<String>,
}

pub(super) fn watch_changes(host: &str, since: Option<&str>) -> Option<WatchChanges> {
    let args: &[&str] = match since {
        Some(position) => &["watch-changes", "--since", position],
        None => &["watch-changes"],
    };
    let out = crate::provider::call(host, args, None, WATCH_CHANGES_BOUND, "mail").ok()?;
    out.status.success().then_some(())?;
    serde_json::from_slice(&out.stdout).ok()
}

/// The provider's sandbox instance and generation, as one wire value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SandboxProof(String);

impl SandboxProof {
    fn parse(value: &str) -> Option<Self> {
        let (sandbox, generation) = value.rsplit_once('.')?;
        (!sandbox.is_empty()
            && !sandbox.starts_with('-')
            && sandbox.bytes().all(|byte| byte.is_ascii_graphic())
            && !generation.is_empty()
            && generation.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| Self(value.to_owned()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// Only the proof from the create handoff can admit its saved launch command.
pub(crate) fn admit(
    scripts: &Path,
    host: &str,
    item: &str,
    proof: &SandboxProof,
) -> Result<(), String> {
    let out = lane_host(
        scripts,
        host,
        &["admit", "--item", item, "--proof", proof.as_str()],
    )?;
    if !out.status.success() {
        return Err(cause_of("admit", &out));
    }
    let stdout = host::stdout_text(&out);
    let mut words = stdout.split_ascii_whitespace();
    let named = format!("item={item}");
    if words.next() == Some("admit")
        && words.next() == Some(named.as_str())
        && words
            .next()
            .and_then(|word| word.strip_prefix("proof="))
            .and_then(SandboxProof::parse)
            .is_some()
        && words.next().is_none()
        && stdout.lines().count() == 1
    {
        Ok(())
    } else {
        Err("host-admit-answer-unparsed".to_owned())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostOwnership {
    Unstarted(SandboxProof),
    Started,
    Legacy,
    Absent,
    Refused,
    Foreign(String),
}

/// Read the provider's managed sandbox identity and start history.
pub(crate) fn ownership(
    scripts: &Path,
    host: &str,
    item: &str,
    repo: &str,
) -> Result<HostOwnership, String> {
    let out = lane_host(scripts, host, &["ownership", "--item", item])?;
    let text = host::stdout_text(&out);
    match exit_code(&out) {
        0 => parse_ownership(&text, item, repo)
            .ok_or_else(|| "host-ownership-answer-unparsed".to_owned()),
        status => {
            let stderr = host::stderr_text(&out);
            let foreign = status == UNOWNED
                && (names(&text, "ownership-foreign", item)
                    || names(&stderr, "ownership-foreign", item));
            let detail = if foreign && stderr.trim().is_empty() {
                &text
            } else {
                &stderr
            };
            let cause = format!(
                "ownership exit={status} {}",
                crate::provider::cause_line(detail)
            );
            if foreign {
                Ok(HostOwnership::Foreign(cause))
            } else {
                Err(cause)
            }
        }
    }
}

fn parse_ownership(text: &str, item: &str, repo: &str) -> Option<HostOwnership> {
    let mut lines = text.lines();
    let mut words = lines.next()?.split_ascii_whitespace();
    if lines.next().is_some() {
        return None;
    }
    let kind = words.next()?;
    let mut fields = BTreeMap::new();
    for word in words {
        let (key, value) = word.split_once('=')?;
        if key.is_empty() || value.is_empty() || fields.insert(key, value).is_some() {
            return None;
        }
    }
    if fields.get("item") != Some(&item) {
        return Some(HostOwnership::Refused);
    }
    match kind {
        "ownership-none" if fields.len() == 1 => Some(HostOwnership::Absent),
        "ownership" => {
            if !fields.get("repo")?.eq_ignore_ascii_case(repo) {
                return Some(HostOwnership::Refused);
            }
            match (*fields.get("handed")?, *fields.get("started")?) {
                ("yes", "no") => {}
                ("no", "no") if fields.contains_key("since") => {}
                ("yes", "yes") => {
                    SandboxProof::parse(fields.get("proof")?)?;
                    return Some(HostOwnership::Started);
                }
                ("yes", "unknown") => {
                    SandboxProof::parse(fields.get("proof")?)?;
                    return Some(HostOwnership::Legacy);
                }
                _ => return None,
            }
            SandboxProof::parse(fields.get("proof")?).map(HostOwnership::Unstarted)
        }
        _ => None,
    }
}

/// `cat --item ITEM PATH`; a `2` is a missing file only once
/// `touch --item ITEM` answers, since a provider's own refusals exit `2`
/// as well; a `touch` that fails, a call the dispatch refused and any other
/// status are unreadable with their cause.
pub fn fetch(scripts: &Path, host: &str, item: &str, path: &str) -> Answer<String> {
    fetch_bounded(scripts, host, item, path, || Some(READ_BOUND))
}

fn fetch_bounded(
    scripts: &Path,
    host: &str,
    item: &str,
    path: &str,
    remaining: impl Fn() -> Option<Duration>,
) -> Answer<String> {
    match fetch_bytes(scripts, host, item, path, false, remaining) {
        Answer::Live(bytes) => Answer::Live(String::from_utf8_lossy(&bytes).into_owned()),
        Answer::Gone => Answer::Gone,
        Answer::Unreadable { cause } => Answer::Unreadable { cause },
    }
}

/// [`fetch`] without its lossy text, for a file whose bytes are checked.
pub(crate) fn fetch_file(host: &str, item: &str, path: &str) -> Answer<Vec<u8>> {
    fetch_bytes(Path::new(""), host, item, path, false, || Some(READ_BOUND))
}

fn fetch_bytes(
    _scripts: &Path,
    host: &str,
    item: &str,
    path: &str,
    window: bool,
    remaining: impl Fn() -> Option<Duration>,
) -> Answer<Vec<u8>> {
    let read = |args: &[&str]| {
        let bound = remaining().ok_or_else(|| "read-deadline-passed".to_owned())?;
        crate::provider::call(host, args, None, bound.min(READ_BOUND), TAG)
            .map_err(|failure| failure.to_string())
    };
    let args: &[&str] = if window {
        &["cat", "--item", item, "--session-rows", path]
    } else {
        &["cat", "--item", item, path]
    };
    let out = match read(args) {
        Ok(out) => out,
        Err(cause) => {
            return Answer::Unreadable {
                cause: format!("cat {cause}"),
            };
        }
    };
    match out.status.code() {
        Some(0) => Answer::Live(out.stdout),
        Some(2) => match read(&["touch", "--item", item]) {
            Ok(touched) if touched.status.success() => Answer::Gone,
            Ok(touched) => Answer::Unreadable {
                cause: cause_of("touch", &touched),
            },
            Err(cause) => Answer::Unreadable {
                cause: format!("touch {cause}"),
            },
        },
        Some(_) | None => Answer::Unreadable {
            cause: cause_of("cat", &out),
        },
    }
}

fn status_worktree(host: &str, item: &str, bound: Duration) -> Result<String, String> {
    let out = crate::provider::call(
        host,
        &[
            "status",
            "--item",
            item,
            "--harness",
            "claude",
            "--worktree",
        ],
        None,
        bound.min(READ_BOUND),
        TAG,
    )
    .map_err(|failure| failure.to_string())?;
    if !out.status.success() {
        return Err(cause_of("status", &out));
    }
    let stdout = str::from_utf8(&out.stdout).map_err(|_| "status-worktree-invalid".to_owned())?;
    if stdout == "exited\n" {
        return Err("status-worktree-exited".to_owned());
    }
    let path = stdout
        .strip_prefix("running\n")
        .and_then(|tail| tail.strip_suffix('\n'))
        .filter(|path| !path.contains(['\n', '\r', '\t', '\0']) && Path::new(path).is_absolute())
        .ok_or_else(|| "status-worktree-invalid".to_owned())?;
    Ok(path.to_owned())
}

/// A hosted lane's worktree as its sandbox's disk reads it: the checked-out
/// head, its branch, and the commit the sandbox's `origin` remote-tracking
/// ref names for that branch, `None` where the sandbox holds no such ref.
pub(crate) struct WorktreeHead {
    pub head: String,
    pub branch: String,
    pub remote: Option<String>,
}

impl WorktreeHead {
    /// Git moves the remote-tracking ref only on a push or fetch that
    /// reached the remote, so its equality with the head proves the head
    /// pushed.
    pub fn pushed(&self) -> bool {
        self.remote.as_deref() == Some(self.head.as_str())
    }
}

/// The head of the linked worktree at `root` on `host`, read through the
/// provider's `cat`: the worktree's `.git` file, its HEAD, then each ref,
/// loose or packed. A read that fails, a detached head or a head ref absent
/// is `Err`.
pub(crate) fn worktree_head(
    scripts: &Path,
    host: &str,
    item: &str,
    root: &str,
) -> Result<WorktreeHead, ()> {
    worktree_head_evidence(scripts, host, item, root, true)
        .map_err(|_| ())?
        .ok_or(())
}

/// Read the worktree's attached HEAD. A detached checkout supplies no
/// branch, while an unread file keeps the path and provider refusal.
/// Only callers that use origin's tracking ref ask to read it.
/// `git symbolic-ref HEAD` and `git rev-parse --verify HEAD` provide these
/// answers in a local checkout. The hosted provider exposes bounded `cat`
/// reads and no general Git command, so resolve the recorded files here.
pub(crate) fn worktree_head_evidence(
    scripts: &Path,
    host: &str,
    item: &str,
    root: &str,
    read_origin: bool,
) -> Result<Option<WorktreeHead>, String> {
    worktree_head_evidence_bounded(scripts, host, item, root, read_origin, || Some(READ_BOUND))
}

pub(crate) fn worktree_head_evidence_bounded(
    scripts: &Path,
    host: &str,
    item: &str,
    root: &str,
    read_origin: bool,
    remaining: impl Fn() -> Option<Duration>,
) -> Result<Option<WorktreeHead>, String> {
    let cat = |path: &str| git_file(scripts, host, item, path, &remaining);
    let (git_dir, common) = worktree_git_dirs(&cat, root)?;
    read_worktree_head(&cat, &git_dir, &common, read_origin)
}

pub(crate) enum ParkWorktree {
    Stash(String),
    Head(Option<WorktreeHead>),
}

/// In a files-format Git repository, `git rev-parse --verify --quiet
/// refs/stash` resolves the stash tip. The hosted provider exposes bounded
/// `cat` reads and no Git command, so read the loose or packed ref here.
pub(crate) fn park_worktree(
    scripts: &Path,
    host: &str,
    item: &str,
    root: &str,
) -> Result<ParkWorktree, String> {
    let cat = |path: &str| git_file(scripts, host, item, path, || Some(READ_BOUND));
    let (git_dir, common) = worktree_git_dirs(&cat, root)?;
    if let Some(stash) = read_ref(&cat, &common, "refs/stash")? {
        return Ok(ParkWorktree::Stash(stash));
    }
    // Only the HEAD read may fall back to the pull request. It cannot
    // establish whether the sandbox holds a stash.
    Ok(ParkWorktree::Head(
        read_worktree_head(&cat, &git_dir, &common, true)
            .ok()
            .flatten(),
    ))
}

fn git_file(
    scripts: &Path,
    host: &str,
    item: &str,
    path: &str,
    remaining: impl Fn() -> Option<Duration>,
) -> Result<Option<String>, String> {
    match fetch_bounded(scripts, host, item, path, remaining) {
        Answer::Live(text) => Ok(Some(text)),
        Answer::Gone => Ok(None),
        Answer::Unreadable { cause } => Err(format!("path={path} {cause}")),
    }
}

fn worktree_git_dirs(
    cat: &impl Fn(&str) -> Result<Option<String>, String>,
    root: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let path = format!("{root}/.git");
    let gitfile = cat(&path)?.ok_or_else(|| format!("path={path} missing"))?;
    gitfile
        .lines()
        .next()
        .and_then(marker::git_dirs_of)
        .ok_or_else(|| format!("path={path} invalid gitdir"))
}

fn read_ref(
    cat: &impl Fn(&str) -> Result<Option<String>, String>,
    common: &Path,
    name: &str,
) -> Result<Option<String>, String> {
    if let Some(text) = cat(&format!("{}/{name}", common.display()))? {
        return Ok(Some(text.trim().to_owned()));
    }
    Ok(
        cat(&format!("{}/packed-refs", common.display()))?.and_then(|packed| {
            packed.lines().find_map(|line| {
                let (sha, ref_name) = line.split_once(' ')?;
                (ref_name == name).then(|| sha.to_owned())
            })
        }),
    )
}

fn read_worktree_head(
    cat: &impl Fn(&str) -> Result<Option<String>, String>,
    git_dir: &Path,
    common: &Path,
    read_origin: bool,
) -> Result<Option<WorktreeHead>, String> {
    let head_path = format!("{}/HEAD", git_dir.display());
    let head = cat(&head_path)?.ok_or_else(|| format!("path={head_path} missing"))?;
    let head = head.trim();
    if matches!(head.len(), 40 | 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let reference = head
        .strip_prefix("ref: ")
        .ok_or_else(|| format!("path={head_path} invalid HEAD"))?;
    let branch = reference
        .strip_prefix("refs/heads/")
        .filter(|branch| !branch.is_empty())
        .ok_or_else(|| format!("path={head_path} invalid branch ref"))?
        .to_owned();
    let commit_of = |name: &str| -> Result<Option<String>, String> {
        Ok(read_ref(cat, common, name)?.filter(|s| !s.is_empty()))
    };
    let head = commit_of(reference)?
        .ok_or_else(|| format!("path={}/{} missing ref", common.display(), reference))?;
    let remote = if read_origin {
        commit_of(&format!("refs/remotes/origin/{branch}"))?
    } else {
        None
    };
    Ok(Some(WorktreeHead {
        head,
        branch,
        remote,
    }))
}

/// Probe a directory so the provider can report its transfer boundary
/// without reading a settings file. Only the keyed refusal establishes
/// confinement. Other provider answers leave preparation to its required
/// reads. A call that could not be made or answered keeps its cause.
pub(crate) fn development_root_refusal(
    scripts: &Path,
    host: &str,
    item: &str,
    directory: &str,
) -> Result<Option<String>, String> {
    let out = lane_host(scripts, host, &["cat", "--item", item, directory]).map_err(|cause| {
        format!("host-path-probe-failed path={directory} host={host} cause={cause}")
    })?;
    let stderr = host::stderr_text(&out);
    let line = crate::provider::cause_line(&stderr);
    let detail = line.split_once(": ").map_or(line, |(_, detail)| detail);
    Ok((exit_code(&out) == 1
        && detail.split_ascii_whitespace().next() == Some("cat-path-outside-root"))
    .then(|| cause_of("cat", &out)))
}

/// What the provider's status verb answered of the lane's harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostStatus {
    Running,
    Exited,
}

/// `status --item ITEM --harness H`: `running` or `exited` on
/// exit 0; any other
/// answer is a failed read, never an exit (`schemas/lane-host.md` § Provider protocol).
pub fn status(scripts: &Path, host: &str, item: &str, harness: &str) -> Result<HostStatus, String> {
    status_read(scripts, host, item, harness, false).map(|(status, _)| status)
}

/// Request the optional activity line only from a provider that declares it.
/// A failed advisory reading does not change the process status.
pub(super) fn status_read(
    scripts: &Path,
    host: &str,
    item: &str,
    harness: &str,
    activity: bool,
) -> Result<(HostStatus, Option<u64>), String> {
    let unread = |cause: String| format!("harness-probe-failed item={item} {cause}");
    let mut args = vec!["status", "--item", item, "--harness", harness];
    if activity {
        args.push("--activity");
    }
    let out = lane_host(scripts, host, &args).map_err(&unread)?;
    if !out.status.success() {
        return Err(unread(cause_of("status", &out)));
    }
    let answer = host::stdout_text(&out);
    decode_status(&answer, activity).ok_or_else(|| unread(format!("status answer={answer}")))
}

fn decode_status(answer: &str, activity: bool) -> Option<(HostStatus, Option<u64>)> {
    let (word, reading) = if activity {
        answer.split_once('\n').unwrap_or((answer, ""))
    } else {
        (answer, "")
    };
    match word {
        "running" => Some((
            HostStatus::Running,
            reading
                .strip_prefix("last_activity=")
                .and_then(|epoch| epoch.parse().ok()),
        )),
        "exited" => Some((HostStatus::Exited, None)),
        _ => None,
    }
}

/// Whether `cause`, a [`status`] read's refusal, is the provider's answer
/// that it holds no lane of `item`: exit 75 beside `status-unowned
/// item=ITEM`, which a provider whose clone is gone answers.
pub fn status_unowned(cause: &str, item: &str) -> bool {
    cause
        .strip_prefix(&format!(
            "harness-probe-failed item={item} status exit={UNOWNED} "
        ))
        .is_some_and(|stderr| names(stderr, "status-unowned", item))
}

/// `capture --item ITEM`: the
/// provider's own pane for a `pane=verb` kind, the screen on exit 0; any
/// other answer is a failed read, never a screen.
pub fn capture(scripts: &Path, host: &str, item: &str) -> Result<String, String> {
    let out = lane_host(scripts, host, &["capture", "--item", item])
        .map_err(|cause| format!("capture-failed item={item} {cause}"))?;
    if !out.status.success() {
        return Err(format!(
            "capture-failed item={item} {}",
            cause_of("capture", &out)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `viewer-prefix --item ITEM`: the command a viewer of the lane's window
/// on this machine runs, the one nonempty line of exit 0, its trailing line
/// breaks dropped; `None` on exit 2, a provider with no such verb. Any
/// other status, or a call that never ran, is `host-viewer-failed`, a status
/// with its refusal line ([`crate::provider::cause_line`]); an empty answer,
/// or one holding a line break, is `host-viewer-invalid`.
pub fn viewer_prefix(scripts: &Path, host: &str, item: &str) -> Result<Option<String>, String> {
    let out = lane_host(scripts, host, &["viewer-prefix", "--item", item])
        .map_err(|cause| format!("host-viewer-failed item={item} {cause}"))?;
    match out.status.code() {
        Some(0) => {}
        Some(2) => return Ok(None),
        Some(_) | None => {
            return Err(format!(
                "host-viewer-failed item={item} {}",
                status_cause(&out)
            ));
        }
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.trim_end_matches('\n');
    if line.is_empty() || line.contains('\n') {
        return Err(format!("host-viewer-invalid item={item}"));
    }
    Ok(Some(line.to_owned()))
}

/// `stop --item ITEM --harness H` before a hosted relaunch and after a
/// `pane=verb` launch that failed past its exec,
/// confirmed by exit 0 and the one line `stopped item=ITEM
/// processes=N`, read by `call`'s three values: `Failed` a refusal
/// (`stop-failed exit=N` and its [`HostStopped`] cause) or an unconfirmed
/// answer (`stop-failed cause=answer-unparsed`), `Unknown` a stop that may
/// have signalled the harness or not (`stop-unanswered`).
pub fn stop(scripts: &Path, host: &str, item: &str, harness: &str) -> Result<(), Asked> {
    let failed = |cause: String| Err(Asked::Failed(format!("stop-failed {cause}")));
    match stop_answer(scripts, host, item, harness)? {
        HostStopped::Stopped { .. } => Ok(()),
        HostStopped::WorktreeRemoved => failed(format!(
            "exit={WORKTREE_REMOVED} stop-worktree-removed item={item}"
        )),
        HostStopped::Unowned => failed(format!("exit={UNOWNED} stop-unowned item={item}")),
        HostStopped::Refused { status, cause } => failed(format!("exit={status} {cause}")),
        HostStopped::Unparsed => failed("cause=answer-unparsed".to_owned()),
    }
}

/// What the provider's stop answered: the harness stopped, the count of
/// processes it signalled; the item's
/// worktree gone (status 4 beside `stop-worktree-removed item=ITEM` on its
/// stderr), which only a provider finding the harness by that directory
/// answers, a status 4 without the line being the provider's own 4; no
/// lane of the item on the host (status 75 beside `stop-unowned item=ITEM`,
/// which a provider whose clone is gone answers), a status 75 without the
/// line being another refusal; any other non-zero status, with its refusal
/// line ([`crate::provider::cause_line`]); or exit 0 without the confirming
/// line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostStopped {
    Stopped { processes: u32 },
    WorktreeRemoved,
    Unowned,
    Refused { status: i32, cause: String },
    Unparsed,
}

/// The status a provider answers on any verb for an item whose worktree
/// its own close-out removed.
const WORKTREE_REMOVED: i32 = 4;

/// The status a provider answers on a verb for an item it holds no lane of.
const UNOWNED: i32 = 75;

/// Whether a provider's stderr names `word` for `item`: the word followed
/// by `item=ITEM`.
fn names(stderr: &str, word: &str, item: &str) -> bool {
    let item = format!("item={item}");
    stderr
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0] == word && w[1] == item)
}

/// The word every cause of a call refused at the provider-call bound
/// leads with: nothing ran.
pub const BUSY: &str = "host-busy";
pub const SEND_INPUT_UNWRITTEN: &str = "send-input-unwritten";

/// `stop --item ITEM --harness H`, its answer read as a [`HostStopped`]; a
/// stop that never started, gave no answer or was refused at the bound is
/// `call`'s `Asked`.
pub fn stop_answer(
    scripts: &Path,
    host: &str,
    item: &str,
    harness: &str,
) -> Result<HostStopped, Asked> {
    let out = call(
        scripts,
        host,
        "stop",
        &["stop", "--item", item, "--harness", harness],
        READ_BOUND,
        "stop",
    )?;
    let code = exit_code(&out);
    let stderr = host::stderr_text(&out);
    let answer = if code == WORKTREE_REMOVED && names(&stderr, "stop-worktree-removed", item) {
        HostStopped::WorktreeRemoved
    } else if code == UNOWNED && names(&stderr, "stop-unowned", item) {
        HostStopped::Unowned
    } else if code != 0 {
        HostStopped::Refused {
            status: code,
            cause: crate::provider::cause_line(&stderr).to_owned(),
        }
    } else {
        let text = host::stdout_text(&out);
        let processes = text
            .strip_prefix(&format!("stopped item={item} processes="))
            .filter(|count| !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|count| count.parse().ok());
        match processes {
            Some(processes) => HostStopped::Stopped { processes },
            None => HostStopped::Unparsed,
        }
    };
    Ok(answer)
}

/// `send --item ITEM --key KEY`: one key, `C-c` among them, as the
/// provider's own input to its pane, confirmed by exit 0; any other answer
/// is its cause.
pub fn send_key(scripts: &Path, host: &str, item: &str, key: &str) -> Result<(), String> {
    let out = lane_host(scripts, host, &["send", "--item", item, "--key", key])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(cause_of("send", &out))
    }
}

pub(crate) fn send_copilot_exit(scripts: &Path, host: &str, item: &str, state_dir: &Path) -> bool {
    send_key(scripts, host, item, "C-c").is_ok()
        && send_text(scripts, host, item, state_dir, "/exit").is_ok()
}

/// `send --item ITEM --file FILE` of `text`, the one way a text reaches a
/// hosted harness, through a file of the state directory's own written for
/// the call and removed after it. A `Failed` cause of [`SEND_INPUT_UNWRITTEN`]
/// or [`BUSY`] means the provider received no request. A provider status
/// (`send-failed exit=N`) may have typed part of the text.
/// `Unknown` is a send with no answer
/// (`send-unanswered`).
#[allow(
    clippy::disallowed_methods,
    reason = "the send's own input file under the state directory, written for the one call and removed after it"
)]
pub fn send_text(
    scripts: &Path,
    host: &str,
    item: &str,
    state_dir: &Path,
    text: &str,
) -> Result<(), Asked> {
    let input = state_dir.join(format!("send.{item}.{}", std::process::id()));
    std::fs::write(&input, text).map_err(|e| {
        Asked::Failed(format!(
            "{SEND_INPUT_UNWRITTEN} path={} cause={e}",
            input.display()
        ))
    })?;
    let path = input.display().to_string();
    let out = call(
        scripts,
        host,
        "send",
        &["send", "--item", item, "--file", &path],
        READ_BOUND,
        "send",
    );
    let _ = std::fs::remove_file(&input);
    let out = out?;
    if out.status.success() {
        return Ok(());
    }
    Err(Asked::Failed(cause_of("send-failed", &out)))
}

/// What the provider's close answered: the archive line its close printed
/// (`kept=PATH`, `kept=none` where it printed none, or `closed=absent
/// item=ITEM` from a host that no longer holds the item), or its refusal
/// (exit 3, `close-refused path=` naming the checkout it kept and a bounded
/// stderr cause).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostClosed {
    Closed { line: String },
    Refused { path: String, cause: String },
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct CloseFiles {
    pub line: String,
    pub head: String,
    pub bundles: Vec<ArchiveBundle>,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ArchiveBundle {
    pub path: String,
    pub sha256: String,
}

fn close_refusal_cause(stderr: &str) -> String {
    const MAX_BYTES: usize = 2048;
    const ELISION: &str = " … ";
    let line = crate::provider::cause_line(stderr);
    if line.len() <= MAX_BYTES {
        return line.to_owned();
    }

    // An item list can fill the record. Keep both the leading cause and
    // the trailing repair instruction when the provider has to list paths.
    let head_bytes = (MAX_BYTES - ELISION.len()) / 2;
    let tail_bytes = MAX_BYTES - ELISION.len() - head_bytes;
    let head = line.floor_char_boundary(head_bytes);
    let tail = line.ceil_char_boundary(line.len() - tail_bytes);
    format!("{}{ELISION}{}", &line[..head], &line[tail..])
}

/// `close --item ITEM [--merged] [--if-unstarted PROOF]` under the close's bound, read by
/// `call`'s three values: a close that never started or answered a status is
/// `Asked::Failed` with the cause (leading with [`BUSY`] at the bound),
/// one with no answer `Asked::Unknown`, which its caller never asks again.
pub(crate) fn close(
    scripts: &Path,
    host: &str,
    item: &str,
    merged: bool,
    preserve: Option<&str>,
    proof: Option<&SandboxProof>,
) -> Result<(HostClosed, Option<CloseFiles>), Asked> {
    let mut args = close_args(item, merged, preserve == Some("--preserve-branch"), proof);
    args.extend(preserve.filter(|flag| *flag == "--preserve-file"));
    let out = call(scripts, host, "close", &args, CLOSE_BOUND, "host-close")?;
    let text = host::stdout_text(&out);
    let mut answer = close_answer(
        item,
        preserve.is_some(),
        proof.is_some(),
        exit_code(&out),
        &text,
        &host::stderr_text(&out),
    )?;
    if preserve == Some("--preserve-file")
        && let HostClosed::Closed { line } = &mut answer
    {
        let files = close_files(item, &text)?;
        line.clone_from(&files.line);
        return Ok((answer, Some(files)));
    }
    Ok((answer, None))
}

fn close_files(item: &str, text: &str) -> Result<CloseFiles, Asked> {
    let absent = format!("closed=absent item={item}");
    let mut heads = text.lines().filter_map(|line| match line {
        _ if line == absent => Some("absent"),
        _ => line.strip_prefix("preserved="),
    });
    let head = heads
        .next()
        .filter(|_| heads.next().is_none())
        .ok_or_else(|| Asked::Unknown("host-close-preservation-unanswered".to_owned()))?;
    let mut bundles = Vec::new();
    for row in text
        .lines()
        .filter_map(|line| line.strip_prefix("kept-sha256="))
    {
        let (sha256, path) = row
            .split_once(" path=")
            .filter(|(hash, path)| {
                hash.len() == 64
                    && hash.bytes().all(|b| b"0123456789abcdef".contains(&b))
                    && Path::new(path).is_absolute()
            })
            .ok_or_else(|| Asked::Unknown("host-close-archive-unanswered".to_owned()))?;
        bundles.push(ArchiveBundle {
            path: path.to_owned(),
            sha256: sha256.to_owned(),
        });
    }
    let archive = text.lines().find(|line| match line.strip_prefix("kept=") {
        Some(path) => !bundles.iter().any(|bundle| bundle.path == path),
        None => *line == absent,
    });
    Ok(CloseFiles {
        line: archive.unwrap_or("kept=none").to_owned(),
        head: head.to_owned(),
        bundles,
    })
}

pub(crate) fn archive_read(host: &str, path: &str) -> Result<Vec<u8>, String> {
    let out = lane_host(Path::new(""), host, &["archive-read", path])?;
    if !out.status.success() {
        return Err(cause_of("archive-read", &out));
    }
    Ok(out.stdout)
}

fn close_args<'a>(
    item: &'a str,
    merged: bool,
    preserve_branch: bool,
    proof: Option<&'a SandboxProof>,
) -> Vec<&'a str> {
    let mut args = vec!["close", "--item", item];
    if merged {
        args.push("--merged");
    }
    if let Some(proof) = proof {
        args.extend(["--if-unstarted", proof.as_str()]);
    }
    if preserve_branch {
        args.push("--preserve-branch");
    }
    args
}

/// Whether the provider's normalized close receipt confirms teardown.
pub(crate) fn close_receipt(item: &str, line: &str) -> bool {
    line.starts_with("kept=") || line.strip_prefix("closed=absent item=") == Some(item)
}

fn close_answer(
    item: &str,
    preserve_branch: bool,
    guarded: bool,
    status: i32,
    text: &str,
    stderr: &str,
) -> Result<HostClosed, Asked> {
    match status {
        0 => {
            let absent = format!("closed=absent item={item}");
            if preserve_branch
                && !text.lines().any(|line| {
                    line == absent
                        || line.strip_prefix("preserved=").is_some_and(|head| {
                            head == "absent"
                                || (matches!(head.len(), 40 | 64)
                                    && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
                        })
                })
            {
                return Err(Asked::Unknown(
                    "host-close-preservation-unanswered".to_owned(),
                ));
            }
            let line = text
                .lines()
                .find(|line| close_receipt(item, line))
                .map_or_else(|| "kept=none".to_owned(), str::to_owned);
            Ok(HostClosed::Closed { line })
        }
        3 => Ok(HostClosed::Refused {
            path: stderr
                .lines()
                .chain(text.lines())
                .find_map(|l| {
                    l.split_once("close-refused path=")
                        .map(|(_, p)| p.to_owned())
                })
                .unwrap_or_else(|| "unknown".to_owned()),
            cause: close_refusal_cause(stderr),
        }),
        75 if (guarded && names(stderr, "close-proof-changed", item))
            || (preserve_branch && names(stderr, "close-preserve-failed", item)) =>
        {
            Ok(HostClosed::Refused {
                path: "unknown".to_owned(),
                cause: close_refusal_cause(stderr),
            })
        }
        _ => Err(Asked::Failed(format!(
            "host-close-failed close exit={status} {}",
            crate::provider::cause_line(stderr)
        ))),
    }
}

pub(crate) const TEARDOWN_BUSY: &str = "teardown-busy";

/// `stop-sandbox [--check] --item ITEM`: the check confirmed by
/// `sandbox-stoppable item=ITEM`, the stop by `sandbox-stopped item=ITEM`.
/// A nonzero stop with `teardown-busy` on stderr did not take the provider's
/// teardown lock. Other refusals keep the ordinary `Asked` cause.
pub fn stop_sandbox(
    scripts: &Path,
    host: &str,
    item: &str,
    check: bool,
    bound: Duration,
) -> Result<(), Asked> {
    let mut args = vec!["stop-sandbox"];
    if check {
        args.push("--check");
    }
    args.extend(["--item", item]);
    let (step, word) = if check {
        ("stop-sandbox-check", "sandbox-stoppable")
    } else {
        ("stop-sandbox", "sandbox-stopped")
    };
    let out = call(scripts, host, "stop-sandbox", &args, bound, step)?;
    if !out.status.success() {
        if !check
            && let Some(line) = host::stderr_text(&out).lines().map(str::trim).find(|line| {
                let mut fields = line.split_ascii_whitespace();
                let first = fields.next();
                first == Some(TEARDOWN_BUSY)
                    || first.is_some_and(|word| word.ends_with(':'))
                        && fields.next() == Some(TEARDOWN_BUSY)
            })
        {
            return Err(Asked::Failed(format!(
                "{TEARDOWN_BUSY} exit={} {line}",
                exit_code(&out)
            )));
        }
        return Err(Asked::Failed(status_cause(&out)));
    }
    if host::stdout_text(&out) == format!("{word} item={item}") {
        Ok(())
    } else {
        Err(Asked::Failed("cause=answer-unparsed".to_owned()))
    }
}

/// What a provider's `start` answered for an item it was asked to bring
/// back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// `sandbox-started item=ITEM`: the sandbox is up on its kept disk.
    Up,
    /// `item-unknown item=ITEM` on stderr: the provider holds no sandbox
    /// for the item, so there is no disk to start.
    Unknown,
}

/// `start --item ITEM`, confirmed by `sandbox-started item=ITEM`,
/// which a provider answers for a sandbox already up as for a stopped one,
/// or answered [`Started::Unknown`]. Any other refusal is `Asked::Failed`
/// with its [`cause_of`], `cause=answer-unparsed` or [`BUSY`].
pub fn start(scripts: &Path, host: &str, item: &str) -> Result<Started, Asked> {
    let out = call(
        scripts,
        host,
        "start",
        &["start", "--item", item],
        PREPARE_BOUND,
        "start",
    )?;
    if !out.status.success() {
        if item_unknown(&host::stderr_text(&out), item) {
            return Ok(Started::Unknown);
        }
        return Err(Asked::Failed(cause_of("start", &out)));
    }
    if host::stdout_text(&out) == format!("sandbox-started item={item}") {
        Ok(Started::Up)
    } else {
        Err(Asked::Failed("cause=answer-unparsed".to_owned()))
    }
}

/// The key a provider answers an item it holds no sandbox for with.
pub const ITEM_UNKNOWN: &str = "item-unknown";

/// Whether a provider's diagnostic names `item` unknown: the
/// `item-unknown item=ITEM` words, behind the provider's own prefix where
/// it prints one.
fn item_unknown(stderr: &str, item: &str) -> bool {
    let named = format!("item={item}");
    stderr.lines().any(|line| {
        let mut words = line
            .split_whitespace()
            .skip_while(|w| !w.ends_with(ITEM_UNKNOWN));
        words.next().is_some() && words.next() == Some(named.as_str())
    })
}

/// The states a provider lists a sandbox in once its close has begun its
/// teardown: `destroying` and `destroyed`, the states Daytona's provider
/// lists after its close answered, and `exited`.
const TORN_DOWN: [&str; 3] = ["destroying", "destroyed", "exited"];

/// The state of the sandbox the provider's `list` names for `item`
/// ([`listed_in`] over one [`listing`]); `None` where no such row stands,
/// the sandbox gone. `list` is the protocol's one presence read. `Err` is a
/// list that failed or was refused at the bound ([`BUSY`]).
pub fn lists_item(
    scripts: &Path,
    host: &str,
    item: &str,
) -> std::result::Result<Option<String>, String> {
    listing(scripts, host).map(|rows| listed_in(&rows, item))
}

#[derive(Debug, Clone)]
pub(crate) struct ListedSandbox {
    pub(crate) state: String,
    pub(crate) name: String,
}

/// A done lane can pay for a disk even after its fleet charge was removed.
/// Match the key and its recorded repository before asking for teardown.
pub(crate) fn lane_sandbox(listing: &str, lane: &Lane) -> Result<Option<ListedSandbox>, String> {
    let mut matches = listed_rows(listing, &lane.item);
    let Some((name, state, sandbox)) = matches.next() else {
        return Ok(None);
    };
    if state.is_empty()
        || matches.next().is_some()
        || lane
            .repo
            .as_deref()
            .filter(|repo| !repo.is_empty())
            .is_some_and(|repo| {
                let expected = format!("{repo}/{}", lane.item);
                !name.eq_ignore_ascii_case(&expected)
            })
    {
        return Err("sandbox-list-ownership-unproved".to_owned());
    }
    Ok(Some(ListedSandbox {
        state: state.to_owned(),
        name: sandbox.to_owned(),
    }))
}

/// The provider's plain `list` reply, read once so a caller judging several
/// items on one host asks the host once. `Err` as [`lists_item`].
pub fn listing(scripts: &Path, host: &str) -> std::result::Result<String, String> {
    let out = lane_host(scripts, host, &["list"])?;
    if exit_code(&out) != 0 {
        return Err(cause_of("list", &out));
    }
    Ok(host::stdout_text(&out))
}

/// The state a [`listing`] names for `item`: the second field of a row
/// whose first ends in `/ITEM`, in any case, outside an `available` row and
/// the [`TORN_DOWN`] states.
pub fn listed_in(listing: &str, item: &str) -> Option<String> {
    listed_rows(listing, item)
        .next()
        .map(|(_, state, _)| state.to_owned())
}

fn listed_rows<'a>(
    listing: &'a str,
    item: &str,
) -> impl Iterator<Item = (&'a str, &'a str, &'a str)> {
    let suffix = format!("/{}", item.to_ascii_lowercase());
    listing.lines().filter_map(move |row| {
        let mut fields = row.split('\t');
        let name = fields.next().unwrap_or("");
        let state = fields.next().unwrap_or("");
        let sandbox = fields.nth(1).unwrap_or("");
        (state != "available"
            && !TORN_DOWN.contains(&state)
            && name.to_ascii_lowercase().ends_with(&suffix))
        .then_some((name, state, sandbox))
    })
}

/// Why a read of a hosted lane's files did not answer, judged by
/// [`Unread::listed`]: the close's ask and box reads, the watch's mail drain
/// and its handoff read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unread {
    /// The provider's call pool refused the call at `step` (`mail-read`, or
    /// `list` for the presence read after it): nothing ran, and the same
    /// read asked again can answer.
    Busy { step: &'static str },
    /// The provider lists no sandbox for the item, or one torn down: the box
    /// went with it, and nothing is left to read.
    Gone { cause: String },
    /// A close mailbox was unreadable and the provider lists its compute stopped.
    Stopped { cause: String, sandbox: String },
    /// Any other failure, its sandbox standing or its list failed.
    Failed { cause: String },
}

impl Unread {
    /// A box read's refusal: one at the provider-call bound is busy,
    /// anything else failed until the provider's list judges it.
    pub(crate) fn of(refusal: &crate::mailbox::Refusal) -> Unread {
        use crate::mailbox::Refusal;
        match refusal {
            Refusal::Exit {
                status: Some(crate::mailbox::HOST_BUSY_EXIT),
                ..
            } => Unread::Busy { step: "mail-read" },
            Refusal::NotStarted { .. }
            | Refusal::Unanswered { .. }
            | Refusal::Exit { .. }
            | Refusal::Reply { .. } => Unread::Failed {
                cause: refusal.to_string(),
            },
        }
    }

    /// A failed read judged by the provider's list ([`lists_item`]):
    /// no row for the item is the sandbox gone; a row standing keeps the
    /// read's failure with its state, a list refused at the bound is busy,
    /// and a list that fails keeps the read's failure with its cause.
    pub(crate) fn listed(
        self,
        list: impl FnOnce() -> std::result::Result<Option<String>, String>,
    ) -> Unread {
        let Unread::Failed { cause } = self else {
            return self;
        };
        match list() {
            Ok(None) => Unread::Gone { cause },
            Ok(Some(state)) => Unread::Failed {
                cause: format!("listed={state} {cause}"),
            },
            Err(list) if list.starts_with(BUSY) => Unread::Busy { step: "list" },
            Err(list) => Unread::Failed {
                cause: format!("{cause} list={list}"),
            },
        }
    }
}

/// Read the mailbox and, on failure, its sandbox's presence. Only the
/// persisted close operation can recover a stopped sandbox.
pub(crate) fn read_close_mail<T>(
    listed: impl FnOnce() -> Result<Option<ListedSandbox>, String>,
    read: impl FnOnce() -> Result<T, Unread>,
) -> Result<T, Unread> {
    let unread = match read() {
        Err(Unread::Failed { cause }) => cause,
        answer => return answer,
    };
    let listed = match listed() {
        Ok(Some(ListedSandbox { state, name })) if state == "stopped" => {
            return Err(Unread::Stopped {
                cause: format!("listed=stopped {unread}"),
                sandbox: name,
            });
        }
        other => other.map(|row| row.map(|sandbox| sandbox.state)),
    };
    Err(Unread::Failed { cause: unread }.listed(|| listed))
}

/// Leads with the stable key a caller reads: `host-busy step=STEP`,
/// `host-absent` or `mail-read-failed`, the cause after it.
impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unread::Busy { step } => write!(f, "{BUSY} step={step}"),
            Unread::Gone { cause } => write!(f, "{} {cause}", state::HOST_ABSENT),
            Unread::Stopped { cause, .. } | Unread::Failed { cause } => {
                write!(f, "mail-read-failed {cause}")
            }
        }
    }
}

/// The rows of the provider's `list --json` (`schemas/lane-host.md`,
/// `list`), each a JSON object; `None` where the provider answers exit `2`,
/// the absent verb. `Err` is a list that failed, was refused at the bound,
/// or printed no JSON array.
pub fn list_rows(scripts: &Path, host: &str) -> std::result::Result<Option<Vec<Value>>, String> {
    let out = lane_host(scripts, host, &["list", "--json"])?;
    match exit_code(&out) {
        0 => {}
        2 => return Ok(None),
        _ => return Err(cause_of("list", &out)),
    }
    match serde_json::from_str::<Value>(&host::stdout_text(&out)) {
        Ok(Value::Array(rows)) if rows.iter().all(Value::is_object) => Ok(Some(rows)),
        Ok(_) | Err(_) => Err("list-json-invalid".to_owned()),
    }
}

// --- the launch's calls --------------------------------------------------------

/// The bound on `create` and `wait`: a provider clones, installs and builds
/// the lane's checkout before it answers.
const PREPARE_BOUND: Duration = Duration::from_secs(1800);

/// Why a provider's `create`, `wait` or `stop` gave no ready answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The provider answered a refusal or an unusable line, never started,
    /// or the dispatch refused the call.
    Failed(String),
    /// The call started and gave no answer within its bound, or ended with
    /// a status of 128 and above (a signal, or the shipped ssh provider's
    /// 255 for a failed ssh): the provider may have acted on the item.
    Unknown(String),
}

/// What `create` answered: the ssh target, the worktree path on the host,
/// the prefix the launch line runs under, and whether the preparation is
/// still going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub target: String,
    pub path: String,
    pub prefix: String,
    pub preparing: bool,
    pub(crate) proof: Option<SandboxProof>,
    /// The root a Pi lane's files are read through on the host, where the
    /// provider named one.
    pub pi_root: Option<String>,
    /// The Pi root a Pi lane runs from on the host, where the provider named
    /// one apart from `pi_root`.
    pub pi_home: Option<String>,
    /// The Copilot home a Copilot lane runs under on the host, where the
    /// provider named one.
    pub copilot_home: Option<String>,
    /// The prefix a Copilot lane's model-list read runs under on the host,
    /// where the provider named one: the lane's account environment with no
    /// process group of the lane's, so the read never stands as the lane's
    /// recorded group.
    pub read_prefix: Option<String>,
    /// `tree=unrebased`: the item's retained tree stands on its own head,
    /// its rebase onto the base aborted on a conflict, the work intact.
    pub unrebased: bool,
    /// The create's stderr, such as a provider's notice of the reviewer or
    /// the login seed it gave the lane.
    pub notices: crate::provider::Notices,
}

pub(crate) struct CreateOptions {
    pub relaunch: bool,
    pub admission: bool,
}

/// Why a `create` gave no usable answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreateFailed {
    /// The create failed and named no other holder of the item: its call
    /// never ran, the ssh provider's lock held the item's clone
    /// (`host-create-busy`), or it exited a status below `128` other than
    /// `0` and `75` (`host-create-failed`).
    Unclaimed(String),
    /// Every other failure: an item another session owns (`item-owned`), a
    /// line the launch cannot use, or a call with no answer, which is one a
    /// signal ended, one past its bound or one that exited `128` or more.
    Other(Asked),
}

impl From<CreateFailed> for Asked {
    fn from(failed: CreateFailed) -> Self {
        match failed {
            CreateFailed::Unclaimed(cause) => Asked::Failed(cause),
            CreateFailed::Other(asked) => asked,
        }
    }
}

/// The provider's `create` line parsed, or the cause. A `75` is an item
/// another session owns, named `item-owned`; a `75` whose line carries
/// `state=preparing` is an accepted preparation; a create that never
/// answered is `Asked::Unknown`.
pub(crate) fn create(
    scripts: &Path,
    host: &str,
    item: &str,
    repo: &str,
    harness: &str,
    account: &str,
    options: CreateOptions,
) -> Result<Created, CreateFailed> {
    let mut args = vec![
        "create",
        "--item",
        item,
        "--repo",
        repo,
        "--harness",
        harness,
        "--account",
        account,
    ];
    if options.relaunch {
        args.push("--relaunch");
    }
    if options.admission {
        args.push("--admission");
    }
    let out =
        call(scripts, host, "create", &args, PREPARE_BOUND, "host-create").map_err(|asked| {
            match asked {
                // `call` fails only a call that never reached the provider: its
                // pool stayed full, or its dispatch refused.
                Asked::Failed(cause) => CreateFailed::Unclaimed(cause),
                Asked::Unknown(_) => CreateFailed::Other(asked),
            }
        })?;
    let line = host::stdout_text(&out);
    let mut created = Created {
        target: String::new(),
        path: String::new(),
        prefix: String::new(),
        preparing: false,
        proof: if options.admission {
            handoff_proof(&line)
        } else {
            None
        },
        pi_root: None,
        pi_home: None,
        copilot_home: None,
        read_prefix: None,
        unrebased: kept_unrebased(&line),
        notices: crate::provider::notices(&host::stderr_text(&out)),
    };
    for field in line.split('\t') {
        match field.split_once('=') {
            Some(("pi-root", v)) if !v.is_empty() => created.pi_root = Some(v.to_owned()),
            Some(("pi-home", v)) if !v.is_empty() => created.pi_home = Some(v.to_owned()),
            Some(("copilot-home", v)) if !v.is_empty() => created.copilot_home = Some(v.to_owned()),
            Some(("read-prefix", v)) if !v.is_empty() => created.read_prefix = Some(v.to_owned()),
            Some(("ssh-target", v)) => created.target = v.to_owned(),
            Some(("path", v)) => created.path = v.to_owned(),
            Some(("remote-prefix", v)) => created.prefix = v.to_owned(),
            Some(("state", "preparing")) => created.preparing = true,
            Some(_) | None => {}
        }
    }
    match exit_code(&out) {
        0 => {}
        75 if created.preparing => {}
        // The ssh provider's lock: another lifecycle call holds the item's
        // clone, the item's own earlier create among them.
        75 if host::stderr_text(&out).contains("lane-host-ssh: ownership-busy") => {
            return Err(CreateFailed::Unclaimed(format!(
                "host-create-busy {}",
                cause_of("create", &out)
            )));
        }
        75 => {
            return Err(CreateFailed::Other(Asked::Failed(
                "item-owned exit=75".to_owned(),
            )));
        }
        _ => {
            return Err(CreateFailed::Unclaimed(format!(
                "host-create-failed {}",
                cause_of("create", &out)
            )));
        }
    }
    if created.target.is_empty()
        || created.path.is_empty()
        || created.prefix.is_empty()
        || line.contains('\n')
    {
        return Err(CreateFailed::Other(Asked::Failed(
            "host-line-invalid".to_owned(),
        )));
    }
    Ok(created)
}

/// Whether a provider's answer line carries `tree=unrebased`.
fn kept_unrebased(line: &str) -> bool {
    line.split('\t').any(|field| field == "tree=unrebased")
}

/// Read only the unique proof printed with this handoff.
fn handoff_proof(line: &str) -> Option<SandboxProof> {
    if line.contains('\n') {
        return None;
    }
    let mut proofs = line
        .split('\t')
        .filter_map(|field| field.strip_prefix("proof="));
    let proof = SandboxProof::parse(proofs.next()?)?;
    proofs.next().is_none().then_some(proof)
}

/// After an accepted preparation: ready, with whether its answer carries
/// `tree=unrebased` (a preparing create learns the kept tree only here),
/// the cause the provider gave, or `Asked::Unknown` for a wait that never
/// answered.
pub(crate) fn wait(
    scripts: &Path,
    host: &str,
    item: &str,
    admission: bool,
) -> Result<(bool, Option<SandboxProof>), Asked> {
    let out = call(
        scripts,
        host,
        "wait",
        &["wait", "--item", item],
        PREPARE_BOUND,
        "host-wait",
    )?;
    if out.status.success() {
        let line = host::stdout_text(&out);
        let proof = if admission {
            handoff_proof(&line)
        } else {
            None
        };
        Ok((kept_unrebased(&line), proof))
    } else {
        Err(Asked::Failed(format!(
            "host-wait-failed {}",
            cause_of("wait", &out)
        )))
    }
}

/// `bytes` written to the host's `path`, or the cause.
pub fn put(
    _scripts: &Path,
    host: &str,
    item: &str,
    path: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let out = crate::provider::call(
        host,
        &["put", "--item", item, path],
        Some(bytes),
        READ_BOUND,
        TAG,
    )
    .map_err(|f| format!("put {f}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(cause_of("put", &out))
    }
}

/// The hosted stage owner's observation or conditional close. The caller
/// supplies only the receipt it inspected. A lost response can be retried.
pub(crate) enum NoChangeRound<'a> {
    ReadOpen,
    Inspect,
    Close(&'a crate::ops::artifact::HostedNoChangeProof),
}

pub(crate) fn no_change_round(
    host: &str,
    repo: &str,
    item: &str,
    worktree: &str,
    round: &str,
    request: NoChangeRound<'_>,
) -> crate::error::Result<crate::ops::accept::HostedNoChangeReport> {
    use crate::ops::accept::HostedApplied;
    use crate::protocol::{PROTOCOL, Reply};
    let (action, bytes) = match request {
        NoChangeRound::ReadOpen => ("read-open", None),
        NoChangeRound::Inspect => ("inspect", None),
        NoChangeRound::Close(proof) => ("close", Some(serde_json::to_vec(proof)?)),
    };
    let args = [
        "no-change-round",
        action,
        "--item",
        item,
        "--repo",
        repo,
        "--worktree",
        worktree,
        "--round-id",
        round,
    ];
    let refusal = |key, cause: &str| agent_runtime::Error::refused(key, &[("cause", cause)]);
    let out = crate::provider::call(host, &args, bytes.as_deref(), READ_BOUND, TAG).map_err(
        |failure| {
            let key = if matches!(failure, crate::provider::Failure::Unanswered(_)) {
                "hosted-no-change-unconfirmed"
            } else {
                "hosted-no-change-provider-refused"
            };
            refusal(key, &failure.to_string())
        },
    )?;
    if out.status.code().is_none_or(|code| code >= 128) {
        return Err(refusal("hosted-no-change-unconfirmed", &status_cause(&out)).into());
    }
    if !out.status.success() {
        let cause = match serde_json::from_slice::<Reply<HostedApplied>>(&out.stdout) {
            Ok(Reply {
                protocol,
                ok: false,
                result: None,
                refusal: Some(remote),
            }) if protocol == PROTOCOL => format!("{} {}", remote.key, remote.text),
            _ => status_cause(&out),
        };
        return Err(refusal("hosted-no-change-provider-refused", &cause).into());
    }
    let reply: Reply<HostedApplied> = serde_json::from_slice(&out.stdout)
        .map_err(|error| refusal("hosted-no-change-unconfirmed", &error.to_string()))?;
    match reply {
        Reply {
            protocol,
            ok: true,
            result:
                Some(HostedApplied {
                    kind: state::Kind::Item,
                    report,
                }),
            refusal: None,
        } if protocol == PROTOCOL => Ok(report),
        _ => Err(refusal(
            "hosted-no-change-unconfirmed",
            "provider reply did not confirm the round",
        )
        .into()),
    }
}

/// The ssh client's run of a `pane=verb` provider's prefix, `program` and
/// `args` as the launch's builder spelled them (`-T`, so no terminal is
/// asked for): the prefix starts the harness in a session the provider
/// owns on its host and returns. Stdin is closed, so nothing waits on this
/// machine's input. Exit 0 is the session started; a status of 1 to 127 a
/// prefix or client that refused (`host-exec-failed`); ssh's 255, a signal
/// or no answer within [`READ_BOUND`] may have started it
/// (`host-exec-unanswered`). Either failure may leave a harness, which the
/// caller asks the provider to stop.
#[allow(
    clippy::disallowed_methods,
    reason = "the hosted launch's one exec of a provider's prefix, through the one runner under this module's tag, its phase recorded by the launch first"
)]
pub fn run_prefix(program: &Path, args: &[String]) -> Result<(), Asked> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match host::run_tagged(TAG, "ssh", program, "host-exec", &args, READ_BOUND) {
        Ok(out) => out,
        Err(e @ agent_runtime::Error::NotStarted { .. }) => {
            return Err(Asked::Failed(format!("host-exec-failed cause={e}")));
        }
        Err(e) => return Err(Asked::Unknown(format!("host-exec-unanswered cause={e}"))),
    };
    match out.status.code() {
        Some(0) => Ok(()),
        Some(1..=127) => Err(Asked::Failed(format!(
            "host-exec-failed {}",
            cause_of("ssh", &out)
        ))),
        Some(_) | None => Err(Asked::Unknown(format!(
            "host-exec-unanswered {}",
            cause_of("ssh", &out)
        ))),
    }
}

/// One provider call under `bound`, for the launch's long verbs, its
/// answer read by the runner's three values: a provider that never
/// started, or a call the dispatch refused, made nothing (`<key>-failed`,
/// or the [`BUSY`] cause at the bound); one whose bound passed, or that a
/// signal ended, may have acted (`<key>-unanswered`). A status of 128 and
/// above is a provider a signal ended, or one that passed such a status
/// up: the shipped ssh provider exits with ssh's 255 for a failed ssh, a
/// connection lost mid-call or one never opened alike. Either may have
/// acted, and none is held on: the launch fails and the next create asks
/// again, the wall route asks its stop again on its next pass.
fn call(
    _scripts: &Path,
    host: &str,
    operation: &'static str,
    args: &[&str],
    bound: Duration,
    key: &str,
) -> Result<std::process::Output, Asked> {
    use crate::provider::Failure;
    let dispatch = crate::provider::call;
    #[cfg(test)]
    let dispatch = NEXT_PROVIDER_CALL.take().unwrap_or(dispatch);
    let out = dispatch(host, args, None, bound, TAG).map_err(|failure| match failure {
        Failure::Busy { .. } => Asked::Failed(failure.to_string()),
        Failure::Unanswered(cause) => Asked::Unknown(format!("{key}-unanswered cause={cause}")),
        Failure::Refused { .. }
        | Failure::Invalid(_)
        | Failure::Exit { .. }
        | Failure::NotStarted(_) => Asked::Failed(format!("{key}-failed cause={failure}")),
    })?;
    if out.status.code().is_none_or(|code| code >= 128) {
        return Err(Asked::Unknown(format!(
            "{key}-unanswered {}",
            cause_of(operation, &out)
        )));
    }
    Ok(out)
}

#[cfg(test)]
type ProviderCall = fn(
    &str,
    &[&str],
    Option<&[u8]>,
    Duration,
    &'static str,
) -> Result<std::process::Output, crate::provider::Failure>;

#[cfg(test)]
thread_local! {
    pub(crate) static NEXT_PROVIDER_CALL: std::cell::Cell<Option<ProviderCall>> =
        const { std::cell::Cell::new(None) };
}

// --- the one close ------------------------------------------------------------

/// How the close verb answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// The lane closed, its harness ended with its sandbox kept, or its
    /// sandbox parked. A stopped lane prints `kept=sandbox`. For a closed
    /// or parked lane, the line carries the provider's receipt, the closed
    /// lane's recorded worktree keep reason, or the item's archive, in that
    /// order. With none of those it prints `kept=none`.
    /// `box_notes` reports missing evidence and the tracker comment's result.
    Closed {
        line: String,
        box_notes: Vec<String>,
    },
    /// The provider refused its close; `path` the checkout its
    /// `close-refused path=` line names, `unknown` without one.
    Refused { path: String },
    /// The tracker's quota hold refused the verdict the close needs:
    /// nothing closed, asked again once the hold ends.
    Deferred,
    /// The verb refused, its effect failed or stood open with a cause, it
    /// never started, or it exited 1 or 2 with no reply: its key or cause.
    Failed { cause: String },
    /// No answer: the verb started and its bound passed, a signal ended
    /// it, it exited another status with no reply, or the provider's close
    /// gave none, so it may have happened. Its marker stands for the next
    /// pass, which leaves the lane to the operator.
    Unanswered { cause: String },
}

/// The close verb's request for `lane` at `reason`: a lane read exited on
/// two passes keeps its sandbox; a stopped record's owed park is that park
/// again, its wait alone, as an operator asks it: the verb takes the judged
/// head from the record. A finished close uses the pull request selected
/// before the watch checked the receipt.
fn close_request(
    lane: &Lane,
    reason: &str,
    delivery: Option<FinishedDelivery<'_>>,
    watch_resume: Option<&str>,
) -> Value {
    let mut request = serde_json::json!({"op": "close-lane", "item": lane.item});
    if let Some(intent) = watch_resume {
        request["watch_resume"] = Value::from(intent);
    }
    if matches!(reason, "finished" | "held" | "held-terminal") {
        request["mode"] = Value::from("if-terminal");
    } else if reason == KEEP_REASON {
        request["mode"] = Value::from("keep-sandbox");
    }
    if reason == PARK_REASON
        && let Some(owed) = lane.extra.get(state::PARK_OWED)
    {
        let mut wait = owed.clone();
        if let Some(mark) = wait.as_object_mut() {
            mark.remove("head");
        }
        request["mode"] = serde_json::json!({ "park": wait });
    }
    if let Some(FinishedDelivery {
        repo,
        pr,
        recover_close_out,
    }) = delivery
    {
        request["delivery"] = serde_json::json!({"pr": {"pr": pr, "repo": repo}});
        request[if recover_close_out {
            "recover_close_out"
        } else {
            "require_merge"
        }] = Value::Bool(true);
    }
    request
}

fn held_full_close(pass: &Pass, lane: &Lane) -> Option<state::LaneMembers> {
    let intent = pass.fleet.intents.iter().find(|intent| {
        intent.op == EffectOp::CloseResources && intent.target == lane.item && intent.open()
    })?;
    let members = state::LaneMembers::of(pass.fleet_path, intent).ok()?;
    (state::CloseKind::of(members.close.as_ref()) == state::CloseKind::Full).then_some(members)
}

fn held_resumes(held: &state::LaneMembers, lane: &Lane, delivery: FinishedDelivery<'_>) -> bool {
    held.close_completion.is_none()
        && held.delivery_key(lane.repo.as_deref())
            == Ok(Some(state::DeliveryKey::pull(delivery.repo, delivery.pr)))
}

fn held_close_reason(members: &state::LaneMembers) -> &'static str {
    if members.close_completion.is_some()
        || matches!(members.close, Some(state::CloseGround::Terminal { .. }))
    {
        "held-terminal"
    } else {
        "held"
    }
}

/// The reason the watch asks a close that keeps the sandbox.
pub const KEEP_REASON: &str = "exited-twice";

/// The reason the watch asks the park a stopped record still owes.
const PARK_REASON: &str = "park-owed";

/// The close verb through the runtime's entry, `--state-dir DIR op --fleet
/// --request FILE`, under its bound: the reply it printed, read by its word.
#[allow(
    clippy::disallowed_methods,
    reason = "the lane duty's one irreversible call, the close verb through the runtime's entry from the scripts directory the pass carries, through the one runner under the duty's tag, its marker written first"
)]
fn run_close(scripts: &Path, state_dir: &Path, request: &Path) -> (Closed, Option<Value>) {
    let dir = state_dir.display().to_string();
    let file = request.display().to_string();
    let out = match host::run_tagged(
        TAG,
        ORCH_RUNTIME,
        &scripts.join(ORCH_RUNTIME),
        "close",
        &["--state-dir", &dir, "op", "--fleet", "--request", &file],
        CLOSE_VERB_BOUND,
    ) {
        Ok(out) => out,
        // A close that never started closed nothing.
        Err(e @ agent_runtime::Error::NotStarted { .. }) => {
            let cause = e.to_string();
            return (Closed::Failed { cause }, None);
        }
        Err(e) => {
            let cause = e.to_string();
            return (Closed::Unanswered { cause }, None);
        }
    };
    let observation = serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|reply| reply.pointer("/result/observation").cloned());
    (ended(&out), observation)
}

/// The close verb's end read whole: its reply by its word, else its status.
/// The verb answers 0 or 1 with its reply, and its argument parser 2 before
/// it acts; any other end without a reply, a panic's 101 or a signal, may
/// follow its act.
fn ended(out: &std::process::Output) -> Closed {
    let Ok(reply) = serde_json::from_slice::<Value>(&out.stdout) else {
        return match out.status.code() {
            Some(1 | 2) => Closed::Failed {
                cause: status_cause(out),
            },
            Some(_) | None => Closed::Unanswered {
                cause: format!(
                    "{} {}",
                    out.status,
                    crate::provider::cause_line(&host::stderr_text(out))
                ),
            },
        };
    };
    closed_of(&reply)
}

/// The close verb's reply by its word: a refusal by its key (the tracker's
/// quota hold the one deferral), an answer by the record it left and the
/// provider's close it observed.
fn closed_of(reply: &Value) -> Closed {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").to_owned();
    if reply.get("ok") != Some(&Value::Bool(true)) {
        let refusal = reply.get("refusal");
        let key = text(refusal.and_then(|r| r.get("key")));
        let fields: Vec<(String, String)> = refusal
            .and_then(|r| r.get("fields"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|pair| {
                Some((
                    pair.get(0)?.as_str()?.to_owned(),
                    pair.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect();
        if key == "item-open"
            || key == "tracker-read-failed"
                && fields.iter().any(|(k, v)| k == "cause" && v == "quota")
        {
            return Closed::Deferred;
        }
        let mut cause = format!(
            "refused key={}",
            if key.is_empty() { "unread" } else { &key }
        );
        for (k, v) in fields {
            cause.push_str(&format!(" {k}={v}"));
        }
        return Closed::Failed { cause };
    }
    let result = reply.get("result");
    let observation = result.and_then(|r| r.get("observation"));
    let seen = |key: &str| text(observation.and_then(|o| o.get(key)));
    let host_close = seen("host_close");
    let word = text(result.and_then(|r| r.get("word")));
    match word.as_str() {
        // The harness ended with its sandbox kept.
        "stopped" => Closed::Closed {
            line: "kept=sandbox".to_owned(),
            box_notes: Vec::new(),
        },
        "closed" | "parked" => {
            let archive = seen("archive");
            let kept = result
                .filter(|_| word == "closed")
                .and_then(|r| r.pointer("/effect/report/lane/kept"))
                .and_then(Value::as_str);
            let line = if host_close.starts_with("kept=") || host_close.starts_with("closed=absent")
            {
                host_close
            } else if let Some(kept) = kept {
                format!("kept={kept}")
            } else if !archive.is_empty() {
                format!("kept={archive}")
            } else {
                "kept=none".to_owned()
            };
            let item = reply["result"]["item"].as_str().unwrap_or_default();
            let line = close_detail(item, &reply["result"]["observation"]["preserve_copy"], line);
            let box_notes = result
                .and_then(|r| r.get("notes"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|note| {
                    note.starts_with("boxes-unticked cause=evidence-")
                        || note.starts_with("boxes-comment=")
                })
                .map(str::to_owned)
                .collect();
            Closed::Closed { line, box_notes }
        }
        "unconfirmed" if host_close == "refused" => Closed::Refused {
            path: Some(seen("path"))
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "unknown".to_owned()),
        },
        "unconfirmed" if host_close == "unanswered" => Closed::Unanswered {
            cause: format!("host-close-unanswered {}", seen("cause"))
                .trim_end()
                .to_owned(),
        },
        word => {
            let cause = seen("cause");
            Closed::Failed {
                cause: format!(
                    "word={} cause={}",
                    if word.is_empty() { "unread" } else { word },
                    if cause.is_empty() {
                        "unreported"
                    } else {
                        &cause
                    }
                ),
            }
        }
    }
}

pub(super) fn close_detail(item: &str, copy: &Value, line: String) -> String {
    if copy["cause"].is_string() {
        let space = if line.is_empty() { "" } else { " " };
        return format!("{line}{space}preserve-copy-failed item={item} {copy}");
    }
    line
}

/// Where the close's request is written for the verb to read: beside the
/// markers, under a name no marker carries.
fn close_request_path(watch_state_dir: &Path, item: &str) -> PathBuf {
    let marker = close_marker_path(watch_state_dir, item);
    let name = marker
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .replacen("lane-close.", "close-request.", 1)
        })
        .unwrap_or_default();
    watch_state_dir.join(format!("{name}.json"))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the close request, the watch's own file under its state directory, written for the verb to read and removed once it answered"
)]
fn write_request(path: &Path, request: &Value) -> Result<(), String> {
    std::fs::write(path, request.to_string()).map_err(|e| format!("write {}: {e}", path.display()))
}

/// The marker a close writes before it runs: `lane-close.<item>` under the
/// watch's state directory, beside the wall relaunch markers.
pub fn close_marker_path(watch_state_dir: &Path, item: &str) -> PathBuf {
    let safe: String = item
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    watch_state_dir.join(format!("lane-close.{safe}"))
}

/// What the marker records: the item, why the watch asked, the pass that
/// asked and the launch the record carried, so a marker left by a close
/// that ended after this runtime died is told from the lane's next launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseMarker {
    pub item: String,
    pub reason: String,
    pub at: u64,
    #[serde(default)]
    pub launch: Option<String>,
}

enum Written {
    Created,
    Standing,
}

/// Create the marker exclusively; one already there is an earlier close
/// whose end was not read.
#[allow(
    clippy::disallowed_methods,
    reason = "the close marker, the watch's own file under its state directory, created exclusively before the close verb starts so a close whose end this runtime does not see is never asked again"
)]
fn write_marker(path: &Path, marker: &CloseMarker) -> Result<Written, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(Written::Standing),
        Err(e) => return Err(format!("create {}: {e}", path.display())),
    };
    let text = serde_json::to_string(marker).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_data())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(Written::Created)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the close marker's removal once the close verb answered, and the close request's, the watch's own files"
)]
fn remove_marker(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

/// The marker at `path`, three-valued.
pub fn close_marker(path: &Path) -> Answer<CloseMarker> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<CloseMarker>(&text) {
            Ok(marker) => Answer::Live(marker),
            Err(e) => Answer::Unreadable {
                cause: e.to_string(),
            },
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Answer::Gone,
        Err(e) => Answer::Unreadable {
            cause: e.to_string(),
        },
    }
}

pub(super) fn legacy_close_hold(dir: &Path, lane: &Lane) -> Option<String> {
    let path = close_marker_path(dir, &lane.item);
    match close_marker(&path) {
        Answer::Gone => None,
        Answer::Live(marker)
            if marker.item != lane.item
                || matches!(
                    (&marker.launch, &lane.launched_at),
                    (Some(previous), Some(current)) if previous != current
                ) =>
        {
            None
        }
        // A matching launch time can keep a close on hold, but cannot
        // identify the writer. Only the operator settles a shared file.
        Answer::Live(_) | Answer::Unreadable { .. } => Some(unconfirmed(&lane.item, &path)),
    }
}

/// The markers under the watch's state directory, sorted; an absent
/// directory holds none.
fn close_markers(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut markers = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("lane-close.")
        {
            continue;
        }
        let path = entry.path();
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            markers.push(path);
        }
    }
    markers.sort();
    Ok(markers)
}

/// The markers read against the fleet record at the start of every pass
/// a marker whose item no in-flight lane carries with the
/// launch it recorded is a close whose record the close verb wrote (or a lane
/// launched afresh), and leaves; a marker beside its in-flight lane is a
/// close this runtime did not see end, named as the operator's lane as the
/// pass's failure and never closed again; a directory or a marker that
/// cannot be read is the pass's failure and never "no marker".
pub(super) fn prune_close_markers(dir: &Path, lanes: &[Lane], out: &mut Produced) {
    if let Some(shared) = dir.parent() {
        for lane in lanes
            .iter()
            .filter(|lane| lane.status.in_flight() || owes_park(lane))
        {
            if let Some(cause) = legacy_close_hold(shared, lane) {
                fail(out, cause);
            }
        }
    }
    let markers = match close_markers(dir) {
        Ok(markers) => markers,
        Err(cause) => {
            fail(
                out,
                format!("state-read-failed path={} cause={cause}", dir.display()),
            );
            return;
        }
    };
    for path in markers {
        let marker = match close_marker(&path) {
            Answer::Live(marker) => marker,
            Answer::Gone => continue,
            Answer::Unreadable { cause } => {
                fail(
                    out,
                    format!("state-read-failed path={} cause={cause}", path.display()),
                );
                continue;
            }
        };
        let stands = lanes.iter().any(|l| {
            l.status.in_flight() && l.item == marker.item && l.launched_at == marker.launch
        });
        if stands {
            fail(out, unconfirmed(&marker.item, &path));
            continue;
        }
        if let Err(cause) = remove_marker(&path) {
            fail(
                out,
                format!("state-write-failed path={} cause={cause}", path.display()),
            );
        }
    }
}

/// Whether the tracker's quota hold stands over this lane's tracker: the
/// receipt the tracker duty recorded still holds at `now`, and the lane's
/// tracker, as the close verb resolves it, is linear.
fn tracker_held(baseline: &super::Baseline, now: u64, lane: &Lane) -> bool {
    tracker::tracker_of(lane.tracker.as_deref(), &lane.item) == "linear"
        && baseline
            .get(QUOTA_ROW, "fleet")
            .and_then(|row| serde_json::from_str::<Quota>(row).ok())
            .is_some_and(|quota| quota.holds(now))
}

/// Whether a standing marker is the earlier close of `lane`'s own launch,
/// which a watch resume may take over. A marker naming no launch could be
/// any attempt's.
fn marker_resumes(marker: &Answer<CloseMarker>, lane: &Lane) -> bool {
    matches!(marker, Answer::Live(marker)
        if marker.item == lane.item
            && marker.launch.is_some()
            && marker.launch == lane.launched_at)
}

/// The failure line of a marker standing beside its open lane.
fn unconfirmed(item: &str, marker: &Path) -> String {
    format!(
        "lane-close-unconfirmed item={item} marker={}: an earlier close's end was not read, the lane is the operator's",
        marker.display()
    )
}

/// What a close reads beyond its lane, from a lanes pass or from the
/// reconcile duty's tick.
struct ClosePass<'a> {
    fleet: super::lanes::EffectFleet<'a>,
    scripts: &'a Path,
    baseline: &'a super::Baseline,
    now: u64,
}

impl<'a> ClosePass<'a> {
    fn of(pass: &'a Pass) -> Self {
        Self {
            fleet: pass.effect_fleet(),
            scripts: pass.scripts,
            baseline: pass.baseline,
            now: pass.now,
        }
    }
}

/// Reconcile observed teardown but cannot publish the foreground close's
/// reply. Resume only the held attempt the reconcile just read.
pub fn close_reconciled(
    run: &crate::effects::ReconcileRun,
    fleet_path: &Path,
    settings: &settings::Settings,
    tick: &super::Tick,
    out: &mut Produced,
) -> crate::error::Result<()> {
    let mut closes = run.watch_closes().peekable();
    if closes.peek().is_none() {
        return Ok(());
    }
    let scripts = super::overseer::scripts_dir(&settings.roots.project);
    let pass = ClosePass {
        fleet: super::lanes::EffectFleet {
            state_dir: &settings.state_dir,
            fleet_path,
            claim_store: &settings.claim_store,
        },
        scripts: &scripts,
        baseline: tick.baseline,
        now: tick.wall,
    };
    // Each close checks its fleet again; a mismatch here is said once for
    // the pass rather than once per held intent.
    if let Err(cause) = pass.fleet.require_effect_fleet() {
        fail(out, cause);
        return Ok(());
    }
    let fleet = super::lanes::read_fleet(fleet_path)?;
    for intent in closes {
        if !fleet.intents.iter().any(|current| current == intent) {
            continue;
        }
        let held = state::LaneMembers::of(fleet_path, intent).and_then(|members| {
            super::lanes::held_lane(&fleet, intent, &members).map(|lane| (lane, members))
        });
        let (lane, members) = match held {
            Ok((super::lanes::HeldLane::Current(lane), members)) => (lane, members),
            // The reconcile line already names the held intent; the lane's
            // later attempt or the done-cleanup route owns what is left.
            Ok((super::lanes::HeldLane::Moved | super::lanes::HeldLane::Done, _)) => continue,
            Err(error) => {
                fail(out, error.to_string());
                continue;
            }
        };
        // A resumed close can read the item's boxes and post its one box-gap
        // comment, which a standing quota hold would spend.
        if tracker_held(pass.baseline, pass.now, lane) {
            continue;
        }
        let reason = held_close_reason(&members);
        if let Some(closed) = close_once(&pass, lane, reason, None, Some(intent.id.as_str()), out) {
            say_closed(&lane.item, &closed, out);
        }
    }
    Ok(())
}

/// The one close: the marker created
/// exclusively before the close verb runs; an answer that closed nothing
/// (refused, deferred, failed) removes it, since nothing irreversible
/// happened and the next pass may ask again; a close that answered `closed`
/// keeps it until the next pass reads the lane record the verb wrote
/// and finds the lane out of flight (`prune_close_markers`), so a record
/// that still reads open is the operator's lane, never a second close; so
/// does a close that gave no answer.
/// `None` is a close not asked: a fleet or legacy hold
/// `require_recovery_fleet` refuses, a marker standing from an earlier
/// close, or one this pass could not write, each the pass's failure.
/// `watch_resume` names the held intent whose sandbox the fleet reconcile
/// proved gone. It takes over a standing marker of the same launch, the
/// close that marker records having lost its answer, and keeps that marker
/// whatever the resume answers, so no fresh close asks the provider again.
fn close_once(
    pass: &ClosePass,
    lane: &Lane,
    reason: &str,
    delivery: Option<FinishedDelivery<'_>>,
    watch_resume: Option<&str>,
    out: &mut Produced,
) -> Option<Closed> {
    let item = &lane.item;
    if let Err(cause) = pass.fleet.require_recovery_fleet(lane) {
        fail(out, cause);
        return None;
    }
    let dir = pass.fleet.lane_files_dir();
    let path = close_marker_path(&dir, item);
    let marker = CloseMarker {
        item: item.clone(),
        reason: reason.to_owned(),
        at: pass.now,
        launch: lane.launched_at.clone(),
    };
    let taken_over = match write_marker(&path, &marker) {
        Ok(Written::Created) => false,
        Ok(Written::Standing)
            if watch_resume.is_some() && marker_resumes(&close_marker(&path), lane) =>
        {
            true
        }
        Ok(Written::Standing) => {
            fail(out, unconfirmed(item, &path));
            return None;
        }
        Err(cause) => {
            fail(
                out,
                format!(
                    "lane-close-unwritten item={item} marker={} cause={cause}",
                    path.display()
                ),
            );
            return None;
        }
    };
    let request = close_request_path(&dir, item);
    let (closed, observation) = match write_request(
        &request,
        &close_request(lane, reason, delivery, watch_resume),
    ) {
        Ok(()) => run_close(pass.scripts, pass.fleet.state_dir, &request),
        Err(cause) => {
            let cause = format!("request-unwritten {cause}");
            (Closed::Failed { cause }, None)
        }
    };
    // The lane's last mail the close read before its sandbox went, said
    // whatever the close's word: no later read reaches that box.
    super::mail::closing_mail(
        item,
        observation.as_ref(),
        pass.baseline,
        &mut out.events,
        &mut out.changes,
    );
    if let Err(cause) = remove_marker(&request) {
        fail(
            out,
            format!(
                "state-write-failed path={} cause={cause}",
                request.display()
            ),
        );
    }
    match closed {
        // The lane record the close verb wrote confirms the close on the next
        // pass's read; the marker stands until then, and stands for a close
        // that may have happened with no answer.
        Closed::Closed { .. } | Closed::Unanswered { .. } => {}
        Closed::Refused { .. } | Closed::Deferred | Closed::Failed { .. } if taken_over => {}
        Closed::Refused { .. } | Closed::Deferred | Closed::Failed { .. } => {
            if let Err(cause) = remove_marker(&path) {
                fail(
                    out,
                    format!("state-write-failed path={} cause={cause}", path.display()),
                );
            }
        }
    }
    Some(closed)
}

/// A confirmed close prints its detail and evidence gaps under
/// `lane-closed`. A provider refusal prints its path.
fn say_closed(item: &str, closed: &Closed, out: &mut Produced) {
    match closed {
        Closed::Closed { line, box_notes } => {
            out.events.push(Event::LaneClosed {
                item: item.to_owned(),
            });
            out.events.push(Event::Tail(line.clone()));
            out.events
                .extend(box_notes.iter().cloned().map(Event::Tail));
        }
        Closed::Refused { path } => {
            out.events.push(Event::LaneCloseRefused {
                item: item.to_owned(),
            });
            out.events.push(Event::Tail(format!("path={path}")));
        }
        Closed::Deferred => {}
        Closed::Failed { cause } => fail(out, format!("lane-close-failed item={item} {cause}")),
        Closed::Unanswered { cause } => {
            fail(out, format!("lane-close-unanswered item={item} {cause}"));
        }
    }
}

// --- the stamps -------------------------------------------------------------

/// The epoch second a record stamp names, a fractional second stripped, as
/// every reader of a fleet stamp strips one.
pub fn epoch_of(stamp: &str) -> Option<u64> {
    if let Some(whole) = stamp.strip_suffix('Z')
        && let Some((seconds, fraction)) = whole.rsplit_once('.')
        && !fraction.is_empty()
        && fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return clock::epoch_secs(&format!("{seconds}Z"));
    }
    clock::epoch_secs(stamp)
}

/// A record field as jq's `join` prints it: a string as is, null or
/// absent as nothing, any other value as its JSON.
fn text_of(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

// --- the prepare records ------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prepare {
    Pending,
    Ready,
    Failed,
}

/// The hosted `prepare` records: a lane record carrying a `prepare`
/// object is `pending` while `preparing`, `ready` once `running`, `failed`
/// once `stopped` with a `prepare.reason`. Past `ORCH_WATCH_PREPARE_SECS` a
/// pending one is `lane-prepare-stuck` with its age and log, a ready one
/// `lane-ready`, a failed one `lane-prepare-failed` with the reason and log,
/// each once per `<since>|<outcome>` key; rows of items with no `prepare`
/// record go. The wall relaunch's own outcomes, read off its marker, keep
/// their `reason=relaunch-pending` lines in `overseer::relaunch_outcomes`:
/// the two records differ and so do their lines.
pub fn prepare(pass: &Pass, out: &mut Produced) {
    let bound = pass.settings.prepare.as_secs();
    let mut items = BTreeSet::new();
    for lane in &pass.fleet.lanes {
        let Some(record) = lane.extra.get("prepare").and_then(Value::as_object) else {
            continue;
        };
        let outcome = match lane.status {
            LaneStatus::Preparing => Prepare::Pending,
            LaneStatus::Running => Prepare::Ready,
            LaneStatus::Stopped if record.get("reason").is_some_and(|r| !r.is_null()) => {
                Prepare::Failed
            }
            LaneStatus::Stopped | LaneStatus::Parked | LaneStatus::Done => continue,
        };
        let item = lane.item.clone();
        items.insert(item.clone());
        let Some(since) = record
            .get("since")
            .and_then(Value::as_str)
            .and_then(epoch_of)
        else {
            fail(
                out,
                format!("state-invalid item={item} field=prepare.since"),
            );
            continue;
        };
        let age = pass.now.saturating_sub(since);
        let log = text_of(record.get("log"));
        let key = match outcome {
            Prepare::Pending => {
                if age <= bound {
                    continue;
                }
                format!("{since}|stuck")
            }
            Prepare::Ready => format!("{since}|ready"),
            Prepare::Failed => format!("{since}|failed"),
        };
        if pass.baseline.get(PREPARE_ROW, &item) == Some(key.as_str()) {
            continue;
        }
        out.changes.push(set(PREPARE_ROW, &item, key));
        out.events.push(match outcome {
            Prepare::Pending => Event::LanePrepareStuck {
                item,
                age,
                log,
                reason: None,
            },
            Prepare::Ready => Event::LaneReady { item },
            Prepare::Failed => Event::LanePrepareFailed {
                item,
                reason: text_of(record.get("reason")),
                exit: None,
                log,
            },
        });
    }
    for identity in pass.baseline.identities(PREPARE_ROW) {
        if !items.contains(&identity) {
            out.changes.push(clear(PREPARE_ROW, &identity));
        }
    }
}

// --- the pull request -------------------------------------------------------

/// The lane's open pull request: its head, a digest of its body and its
/// draft flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPull {
    pub head: String,
    pub digest: String,
    pub draft: Option<bool>,
}

/// With no pull request open: the item branch's heads by repository
/// (`repo:sha`, comma-joined, a repository with no branch left out) and the
/// newest of their committed dates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Branches {
    pub heads: String,
    pub newest: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRead {
    Open(OpenPull),
    None(Branches),
    Failed(String),
}

/// The repositories a lane is read in: the one its record names, else the
/// fleet's own and then the connected ones, in order. A fleet repository
/// that cannot be named is the cause, never a search of the rest alone.
fn repos_of(pass: &Pass, lane: &Lane) -> Result<Vec<String>, String> {
    if let Some(repo) = lane.repo.as_deref().filter(|r| !r.is_empty()) {
        return Ok(vec![repo.to_owned()]);
    }
    let project = pass.hosted.project;
    let own = crate::repo::of(&crate::repo::resolver(project), project)
        .map_err(|unread| format!("repo-unresolved cause={unread}"))?;
    Ok(pass.hosted.reads.watched([own.as_str()]))
}

/// The open pull request on the item's branch in the first repository that
/// holds one, through `gh`: the branch is the item key in
/// lower case, the list filtered to heads the repository's owner holds
/// (`lane_own`: a fork's pull request on a guessable branch name stands for
/// nothing), the body digested by the same POSIX `cksum` the record's
/// account walls are keyed by. With
/// none open, each repository's branch head and committed date. A list or a
/// branch read that fails is the failure, never "none open".
pub fn open_pr(pass: &Pass, lane: &Lane) -> PullRead {
    let gh = super::github::handle(pass.hosted.gh);
    let branch = lane.item.to_ascii_lowercase();
    let mut branches = Branches::default();
    let repos = match repos_of(pass, lane) {
        Ok(repos) => repos,
        Err(cause) => return PullRead::Failed(cause),
    };
    for repo in repos.iter().map(String::as_str) {
        let owner = repo.split('/').next().unwrap_or(repo);
        let path = format!("repos/{repo}/pulls?head={owner}:{branch}&state=open");
        let pulls = match gh.object::<Vec<Pull>>("lane-pr", &path) {
            Ok(Some(pulls)) => pulls,
            Ok(None) => return PullRead::Failed(format!("pr-read-failed repo={repo} cause=404")),
            Err(e) => return PullRead::Failed(format!("pr-read-failed repo={repo} cause={e}")),
        };
        if let Some(pull) = pulls.into_iter().next() {
            let mut body = match pull.body {
                Nullable::Present(body) => body,
                Nullable::Absent | Nullable::Null => String::new(),
            };
            body.push('\n');
            return PullRead::Open(OpenPull {
                head: pull.head.sha,
                digest: agent_runtime::record::cksum(body.as_bytes()).to_string(),
                draft: pull.draft.present().copied(),
            });
        }
        let path = format!("repos/{repo}/branches/{branch}");
        match gh.object::<Branch>("lane-branch", &path) {
            Ok(Some(head)) => {
                // The committer's date is the branch's age; a null
                // committer is no date the stall reads.
                let Nullable::Present(committer) = &head.commit.commit.committer else {
                    return PullRead::Failed(format!(
                        "branch-read-failed repo={repo} cause={}",
                        super::github::refused(
                            "github-response-invalid",
                            &[
                                ("read", "lane-branch"),
                                ("path", &path),
                                ("field", "committer")
                            ],
                        )
                    ));
                };
                if !branches.heads.is_empty() {
                    branches.heads.push(',');
                }
                branches
                    .heads
                    .push_str(&format!("{repo}:{}", head.commit.sha));
                if let Some(date) = committer.date.present().and_then(|date| epoch_of(date))
                    && branches.newest.is_none_or(|newest| date > newest)
                {
                    branches.newest = Some(date);
                }
            }
            Ok(None) => {}
            Err(e) => {
                return PullRead::Failed(format!("branch-read-failed repo={repo} cause={e}"));
            }
        }
    }
    PullRead::None(branches)
}

/// Whether the roster reads the lane's account out of credit: its
/// `credits` object carries a
/// `locked_reason`, or `remaining_dollars` at or below zero.
fn credit_locked(roster: &Roster, lane: &Lane) -> bool {
    let Some(account) = lane.account.as_deref() else {
        return false;
    };
    roster
        .rows
        .iter()
        .filter(|row| row.config_dir == account)
        .filter_map(|row| row.credits.as_ref())
        .any(|credits| {
            credits.get("locked_reason").is_some_and(|r| !r.is_null())
                || credits
                    .get("remaining_dollars")
                    .and_then(Value::as_f64)
                    .is_some_and(|d| d <= 0.0)
        })
}

// --- the cloud stall --------------------------------------------------------

/// The cloud stall over every running
/// lane whose kind declares `status=none`, a cloud session no process read
/// reaches: a ready pull request is `state=finished` at once and never
/// closed, a draft on an account the roster reads out of credit
/// `state=out-of-credit`; otherwise the pull request's head and body digest
/// standing still for `ORCH_WATCH_LANE_STALL_SECS` is `lane-stalled` with the
/// age, once and then every `mark_repeat` passes, the row keeping the head,
/// the digest, the epoch either last moved, the pass count and the reported
/// state. At the bound a directive left unanswered closes the lane
/// (`cloud_stall_close`). A lane with no pull request has no row; one whose
/// read failed keeps its row and is the pass's failure.
pub fn cloud_stalls(pass: &Pass, hosts: &Hosts, out: &mut Produced) {
    let mut items = BTreeSet::new();
    let mut roster: Option<Result<Roster, String>> = None;
    for lane in pass
        .fleet
        .lanes
        .iter()
        .filter(|l| l.status == LaneStatus::Running)
    {
        let Ok(caps) = hosts.of(lane) else {
            continue;
        };
        if caps.status != Status::None {
            continue;
        }
        let item = lane.item.as_str();
        items.insert(item.to_owned());
        let pull = match open_pr(pass, lane) {
            PullRead::Open(pull) => pull,
            PullRead::None(_) => {
                out.changes.push(clear(STALLED_ROW, item));
                continue;
            }
            PullRead::Failed(cause) => {
                fail(out, format!("lane-stall-unread item={item} {cause}"));
                continue;
            }
        };
        let state = match pull.draft {
            Some(false) => "finished",
            Some(true) => {
                let roster = roster.get_or_insert_with(|| (pass.hosted.roster)());
                match roster {
                    Ok(roster) if credit_locked(roster, lane) => "out-of-credit",
                    Ok(_) | Err(_) => "",
                }
            }
            None => "",
        };
        let prior = pass.baseline.get(STALLED_ROW, item).unwrap_or("");
        let mut fields = prior.split('|');
        let (_, _, prior_since, prior_passes, reported) = (
            fields.next().unwrap_or(""),
            fields.next().unwrap_or(""),
            fields.next().unwrap_or(""),
            fields.next().unwrap_or(""),
            fields.next().unwrap_or(""),
        );
        let moved = !prior.starts_with(&format!("{}|{}|", pull.head, pull.digest));
        let since = if moved {
            pass.now
        } else {
            prior_since.parse::<u64>().unwrap_or(pass.now)
        };
        let mut passes = if moved && state.is_empty() {
            ""
        } else {
            prior_passes
        };
        let age = pass.now.saturating_sub(since);
        let bound = pass.settings.lane_stall.as_secs();
        let row = |passes: &str, state: &str| {
            format!("{}|{}|{since}|{passes}|{state}", pull.head, pull.digest)
        };
        if state.is_empty() && age < bound {
            out.changes.push(set(STALLED_ROW, item, row("", "")));
            continue;
        }
        // A ready pull request waits for landing; closing it would relaunch
        // completed work.
        if state != "finished" && age >= bound && cloud_stall_close(pass, lane, since, out) {
            continue;
        }
        if state != reported {
            passes = "";
        }
        let passes = match passes.parse::<u32>() {
            Ok(count) => {
                let next = count + 1;
                if next < pass.settings.mark_repeat {
                    next
                } else {
                    0
                }
            }
            Err(_) => 0,
        };
        if passes == 0 {
            out.events.push(Event::LaneStalled {
                item: item.to_owned(),
                age,
                state: (!state.is_empty()).then(|| state.to_owned()),
            });
        }
        out.changes
            .push(set(STALLED_ROW, item, row(&passes.to_string(), state)));
    }
    for identity in pass.baseline.identities(STALLED_ROW) {
        if !items.contains(&identity) {
            out.changes.push(clear(STALLED_ROW, &identity));
        }
    }
}

/// The lane's
/// `directive_send.at` at or after `since`, the last move the stall saw, and
/// `ORCH_CLOUD_STALL_MINUTES` old, closes the lane through the one close:
/// `lane-closed` with its archive line, then `cloud-stall-closed` with the
/// directive's age. A refusal is `lane-close-refused` and the lane kept; a
/// tracker quota hold, before the call or on its answer, defers it; a
/// failed call is the pass's failure. `true` for a lane closed.
fn cloud_stall_close(pass: &Pass, lane: &Lane, since: u64, out: &mut Produced) -> bool {
    let Some(at) = lane
        .extra
        .get("directive_send")
        .and_then(|d| d.get("at"))
        .and_then(Value::as_u64)
    else {
        return false;
    };
    if at < since || at > pass.now || pass.now - at < pass.settings.cloud_stall.as_secs() {
        return false;
    }
    if tracker_held(pass.baseline, pass.now, lane) {
        return false;
    }
    let Some(closed) = close_once(&ClosePass::of(pass), lane, "cloud-stall", None, None, out)
    else {
        return false;
    };
    say_closed(&lane.item, &closed, out);
    match closed {
        Closed::Closed { .. } => {
            out.events.push(Event::CloudStallClosed {
                item: lane.item.clone(),
                directive_age: pass.now - at,
            });
            true
        }
        Closed::Refused { .. }
        | Closed::Deferred
        | Closed::Failed { .. }
        | Closed::Unanswered { .. } => false,
    }
}

/// The start stall of a cloud lane: a running
/// cloud lane with no pull request yet. A push since the launch starts the
/// session and the row keeps it as `pushed`, so `start-stalled` never goes
/// out for it: a branch head committed at or after the record's
/// `session_since`, or a head that moved between two reads of the running
/// record. A push dates `since`, which bounds a directive the session leaves
/// unanswered before its pull request opens, as `cloud_stalls` bounds one
/// after; a started session with no move for `ORCH_WATCH_LANE_STALL_SECS` is
/// `lane-stalled`. A session that never pushed is `start-stalled` past
/// `ORCH_WATCH_START_STALL_SECS`, counted as the local arm counts it. An open
/// pull request ends the watch as a status file does; a read that failed is
/// `start-stall-unread`, no line.
pub fn cloud_start_stall(lane: &Lane, pass: &Pass, out: &mut Produced) {
    let name = lane_name(lane);
    let item = lane.item.as_str();
    let Some(running) = lane.running_at.as_deref().and_then(epoch_of) else {
        return;
    };
    if lane.mail_root.as_deref().is_none_or(str::is_empty) {
        return;
    }
    let prior = pass
        .baseline
        .get("start-stalled", &name)
        .unwrap_or_default();
    if prior == format!("{running}|seen") {
        return;
    }
    let branches = match open_pr(pass, lane) {
        PullRead::Open(_) => {
            out.changes
                .push(set("start-stalled", &name, format!("{running}|seen")));
            return;
        }
        PullRead::None(branches) => branches,
        PullRead::Failed(cause) => {
            fail(out, format!("start-stall-unread item={item} {cause}"));
            return;
        }
    };
    let mut fields = prior.split('|');
    let (prior_running, second, prior_head, prior_since, prior_stalled) = (
        fields.next().unwrap_or(""),
        fields.next().unwrap_or(""),
        fields.next().unwrap_or(""),
        fields.next().unwrap_or(""),
        fields.next().unwrap_or(""),
    );
    let same_launch = prior_running == running.to_string();
    let session_since = lane.session_since.as_deref().and_then(epoch_of);
    let started = (same_launch && (second == "pushed" || prior_head != branches.heads))
        || matches!((session_since, branches.newest), (Some(since), Some(date)) if date >= since);
    let (since, stalled) = if !same_launch || prior_head != branches.heads || prior_since.is_empty()
    {
        let since = if branches.heads.is_empty() && prior_head.is_empty() {
            running
        } else {
            pass.now
        };
        (since, "")
    } else {
        (
            prior_since.parse::<u64>().unwrap_or(pass.now),
            prior_stalled,
        )
    };
    let started_word = if started { "pushed" } else { "" };
    let row = |second: &str, stalled: &str| {
        format!("{running}|{second}|{}|{since}|{stalled}", branches.heads)
    };
    let age = pass.now.saturating_sub(running);
    if age < pass.settings.start_stall.as_secs() {
        out.changes
            .push(set("start-stalled", &name, row(started_word, "")));
        return;
    }
    if cloud_stall_close(pass, lane, since, out) {
        return;
    }
    if started {
        let mut stalled = stalled.to_owned();
        if pass.now.saturating_sub(since) >= pass.settings.lane_stall.as_secs() {
            let count = match stalled.parse::<u32>() {
                Ok(count) => {
                    let next = count + 1;
                    if next < pass.settings.mark_repeat {
                        next
                    } else {
                        0
                    }
                }
                Err(_) => 0,
            };
            if count == 0 {
                out.events.push(Event::LaneStalled {
                    item: item.to_owned(),
                    age: pass.now.saturating_sub(since),
                    state: None,
                });
            }
            stalled = count.to_string();
        }
        out.changes
            .push(set("start-stalled", &name, row("pushed", &stalled)));
        return;
    }
    let passes = match second.parse::<u32>() {
        Ok(count) if same_launch => {
            let next = count + 1;
            if next < pass.settings.mark_repeat {
                next
            } else {
                0
            }
        }
        Ok(_) | Err(_) => 0,
    };
    if passes == 0 {
        out.events.push(Event::StartStalled {
            item: name.clone(),
            age,
        });
    }
    out.changes
        .push(set("start-stalled", &name, row(&passes.to_string(), "")));
}

// --- the hosted files -------------------------------------------------------

const ROOT_PENDING: &str = "root-pending";

/// Mail and other lane files may exist even when the record supplies no root.
pub(crate) fn mail_root(lane: &Lane) -> Result<&str, &'static str> {
    match lane.mail_root.as_deref().filter(|r| !r.is_empty()) {
        None => Err("mail-root-unrecorded"),
        Some(_) if root_pending(lane) => Err(ROOT_PENDING),
        Some(root) => Ok(root),
    }
}

fn file_root<T>(lane: &Lane) -> Result<&str, Answer<T>> {
    mail_root(lane).map_err(|cause| Answer::Unreadable {
        cause: cause.to_owned(),
    })
}

/// A checkout-shaped root without confirmation can be a launch placeholder,
/// even on a legacy running record. A confirmed root belongs to the provider's
/// filesystem regardless of the checkout's path text.
pub fn root_pending(lane: &Lane) -> bool {
    !lane.mail_root_confirmed
        && lane.mail_root.is_some()
        && lane.mail_root.as_deref() == lane.extra.get("checkout").and_then(Value::as_str)
}

/// The lane's status file through the provider, under its root on its host.
pub fn status_file(scripts: &Path, lane: &Lane) -> Answer<String> {
    let root = match file_root(lane) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    fetch(
        scripts,
        host_of(lane),
        &lane.item,
        &state::status_file(Path::new(root), &lane.item).to_string_lossy(),
    )
}

/// Whether the lane's worktree stands on its host: its `.git` through
/// `cat`; a file the
/// host has not, confirmed by `touch`, is the worktree the lane's own
/// close-out removed.
pub fn worktree(scripts: &Path, lane: &Lane) -> Answer<()> {
    let root = match file_root(lane) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    match fetch(scripts, host_of(lane), &lane.item, &format!("{root}/.git")) {
        Answer::Live(_) => Answer::Live(()),
        Answer::Gone => Answer::Gone,
        Answer::Unreadable { cause } => Answer::Unreadable { cause },
    }
}

/// The `Step` line of a hosted lane's status file: `unread` where the
/// fetch failed, `none`
/// where the host has no file or it names no step.
pub fn step(scripts: &Path, lane: &Lane) -> String {
    match status_file(scripts, lane) {
        Answer::Live(text) => step_of(&text),
        Answer::Gone => "none".to_owned(),
        Answer::Unreadable { .. } => "unread".to_owned(),
    }
}

/// A hosted lane's `lane-long` counters with the item state they were read
/// from: the run index and the item's workflow state under the lane's root
/// on its host, each through `cat`; a state absent there is read where the
/// checkout's own files put it ([`configured_state`]); a state the lane has
/// not written has zero review and fix counts; one that could not be read
/// has unread counts and the read's failure is said.
pub fn counters(scripts: &Path, lane: &Lane, out: &mut Produced) -> (Counters, Reading<Document>) {
    let unread = |out: &mut Produced, cause: String| {
        fail(
            out,
            format!("lane-long-rounds-unread item={} cause={cause}", lane.item),
        );
        (
            Counters::unread(),
            Reading::Unreadable {
                cause: STATE_UNREAD,
            },
        )
    };
    let root = match mail_root(lane) {
        Ok(root) => root,
        Err(cause) => return unread(out, cause.to_owned()),
    };
    let host = host_of(lane);
    let runs = match fetch(
        scripts,
        host,
        &lane.item,
        &format!("{root}/tmp/validation-runs"),
    ) {
        Answer::Live(text) => validation_runs_of(&text),
        Answer::Gone | Answer::Unreadable { .. } => None,
    };
    match item_document(scripts, lane) {
        Answer::Live(doc) => (
            counters_of(&doc, runs).unwrap_or_else(Counters::unread),
            Reading::Live(doc),
        ),
        Answer::Gone => (Counters::absent(), Reading::Gone),
        Answer::Unreadable { cause } => unread(out, cause),
    }
}

/// Read only the workflow record. Queue admission needs its publication and
/// stage evidence without reading the validation run index.
pub(crate) fn item_document(scripts: &Path, lane: &Lane) -> Answer<Document> {
    let root = match mail_root(lane) {
        Ok(root) => root,
        Err(cause) => {
            return Answer::Unreadable {
                cause: cause.to_owned(),
            };
        }
    };
    let state = match fetch(
        scripts,
        host_of(lane),
        &lane.item,
        &state::item_path(&Path::new(root).join("tmp"), &lane.item)
            .display()
            .to_string(),
    ) {
        Answer::Live(text) => text,
        Answer::Unreadable { cause } => return Answer::Unreadable { cause },
        Answer::Gone => match configured_state(scripts, lane, root) {
            Ok(Answer::Live(text)) => text,
            Ok(Answer::Gone) => return Answer::Gone,
            Ok(Answer::Unreadable { cause }) | Err(cause) => return Answer::Unreadable { cause },
        },
    };
    match doc_of(&state) {
        Some(doc) => Answer::Live(doc),
        None => Answer::Unreadable {
            cause: STATE_UNREAD.to_owned(),
        },
    }
}

/// The item's workflow state where a hosted checkout's own files put it,
/// through the provider ([`configured_state_dir`]). `Gone` is a worktree
/// the host no longer has, or a checkout holding no state there; `Err` a
/// file the host could not read, or one this reader cannot parse.
fn configured_state(scripts: &Path, lane: &Lane, root: &str) -> Result<Answer<String>, String> {
    Ok(match configured_state_dir(scripts, lane, root)? {
        Some((dir, _)) => fetch(
            scripts,
            host_of(lane),
            &lane.item,
            &state::item_path(&dir, &lane.item).display().to_string(),
        ),
        None => Answer::Gone,
    })
}

/// The host path of the state directory a hosted checkout's settings files
/// and private env file name (`settings::state_dir_named`), relative to the
/// clone its `.git` names, as the checkout's own runtime resolves it, with
/// that clone. A `.git` the host cannot `cat` is a clone's own
/// directory, confirmed by its `HEAD`, and the clone is the root. `None` is
/// a worktree the host no longer has, whose clone [`retained_clone`] keeps.
pub(crate) fn configured_state_dir(
    scripts: &Path,
    lane: &Lane,
    root: &str,
) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let host = host_of(lane);
    configured_state_dir_with(Path::new(root), |path| {
        fetch(scripts, host, &lane.item, &path.display().to_string())
    })
}

fn configured_state_dir_with(
    root: &Path,
    read: impl Fn(&Path) -> Answer<String>,
) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let git = root.join(".git");
    let clone = match read(&git) {
        Answer::Live(gitfile) => match clone_of(&gitfile) {
            Some(clone) => clone,
            None => return Err(format!("gitfile-unread path={}", git.display())),
        },
        Answer::Gone => return Ok(None),
        Answer::Unreadable { cause } => match read(&git.join("HEAD")) {
            Answer::Live(_) => root.to_path_buf(),
            Answer::Gone | Answer::Unreadable { .. } => return Err(cause),
        },
    };
    let dir = settings::state_dir_named(root, &|path| match read(path) {
        Answer::Live(text) => Ok(Some(text)),
        Answer::Gone => Ok(None),
        Answer::Unreadable { cause } => Err(agent_runtime::Error::refused(
            "host-file-unread",
            &[("path", &path.display().to_string()), ("cause", &cause)],
        )),
    })
    .map_err(|e| e.to_string())?;
    let dir = if dir.is_absolute() {
        dir
    } else {
        clone.join(dir)
    };
    Ok(Some((dir, clone)))
}

/// The clone a linked worktree's `.git` file names: its common directory's
/// parent.
fn clone_of(gitfile: &str) -> Option<PathBuf> {
    marker::git_dirs_of(gitfile).and_then(|(_, common)| common.parent().map(Path::to_path_buf))
}

/// Whether the hosted lane still owns checklist repair through its live record.
pub fn record_left(scripts: &Path, lane: &Lane) -> Answer<()> {
    record_left_with(scripts, lane, |_| ())
}

fn record_left_with<T>(scripts: &Path, lane: &Lane, live: impl FnOnce(PathBuf) -> T) -> Answer<T> {
    let root = match file_root(lane) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    let dir = match configured_state_dir(scripts, lane, root) {
        Ok(Some((dir, _))) => dir,
        Ok(None) => Path::new(root).join("tmp"),
        Err(cause) => return Answer::Unreadable { cause },
    };
    let mut unread = None;
    for place in handoff_places(&dir, &lane.item, Some(Path::new(root))) {
        match fetch(
            scripts,
            host_of(lane),
            &lane.item,
            &place.display().to_string(),
        ) {
            Answer::Live(_) => return Answer::Live(live(place)),
            Answer::Gone => {}
            Answer::Unreadable { cause } => {
                unread.get_or_insert(cause);
            }
        }
    }
    unread.map_or(Answer::Gone, |cause| Answer::Unreadable { cause })
}

/// [`record_left`] for a lane on this machine, read by the close verb and
/// the watch alike: its worktree (the record's `mail_root`) gone, else the
/// item's live state record under `state_dir`, the fleet's, which an
/// unconfined lane's close-out removes, or which a confined lane's stamps
/// [`state::CLOSED_OUT_AT`] at the lane's current attempt. `Unreadable`
/// carries the worktree's or the state record's read error: only an absent
/// worktree is gone. No hosted lane runs confined, so [`record_left`] reads
/// no stamp.
pub fn left_locally(state_dir: &Path, lane: &Lane) -> Answer<()> {
    let root = lane.mail_root.as_deref().unwrap_or("");
    match std::fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Answer::Gone,
        Err(e) => {
            return Answer::Unreadable {
                cause: format!("{root}: {e}"),
            };
        }
    }
    let path = state::item_path(state_dir, &lane.item);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Answer::Gone,
        Err(e) => {
            return Answer::Unreadable {
                cause: e.to_string(),
            };
        }
    };
    let Some(doc) = doc_of(&text) else {
        return Answer::Unreadable {
            cause: format!("{}: no JSON object", path.display()),
        };
    };
    let stamped = doc
        .get(state::CLOSED_OUT_AT)
        .and_then(Value::as_str)
        .and_then(clock::epoch_secs);
    if stamped.is_some_and(|stamp| closed_out_this_attempt(stamp, lane)) {
        Answer::Gone
    } else {
        Answer::Live(())
    }
}

fn closed_out_this_attempt(stamp: u64, lane: &Lane) -> bool {
    lane.session_since
        .as_deref()
        .or(lane.launched_at.as_deref())
        .and_then(clock::epoch_secs)
        .is_some_and(|began| stamp >= began)
}

/// A running lane can leave its worktree or prove its close-out. Recovery
/// needs the replacement's own close-out stamp or receipt.
#[derive(Clone, Copy)]
pub(crate) enum CloseOutProof<'a> {
    Named(&'a state::BoxDelivery),
    Unnamed,
}

pub(crate) fn record_left_for(scripts: &Path, lane: &Lane, proof: CloseOutProof<'_>) -> Answer<()> {
    record_left_for_with(scripts, lane, proof, |_| ())
}

fn record_left_for_with<T>(
    scripts: &Path,
    lane: &Lane,
    proof: CloseOutProof<'_>,
    live: impl FnOnce(PathBuf) -> T,
) -> Answer<T> {
    let root = match file_root(lane) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    let configured = match configured_state_dir(scripts, lane, root) {
        Ok(configured) => configured,
        Err(cause) => return Answer::Unreadable { cause },
    };
    let fallback = Path::new(root).join("tmp");
    let dir = configured.as_ref().map_or(&fallback, |(dir, _)| dir);
    let places = handoff_places(dir, &lane.item, Some(Path::new(root)));
    let fetch = |path: &Path| fetch(scripts, host_of(lane), &lane.item, &path.to_string_lossy());
    let mut stamped_live = false;
    let mut unstamped = None;
    for place in &places {
        match fetch(place) {
            Answer::Live(text) => match close_out_stamp(place, &text, lane, proof) {
                Answer::Gone => stamped_live = true,
                Answer::Live(LiveCloseOut::CheckReceipt) => {
                    unstamped.get_or_insert_with(|| place.clone());
                }
                Answer::Live(LiveCloseOut::Unconfirmed) => {
                    return Answer::Live(live(unstamped.unwrap_or_else(|| place.clone())));
                }
                Answer::Unreadable { cause } => return Answer::Unreadable { cause },
            },
            Answer::Gone => {}
            Answer::Unreadable { cause } => return Answer::Unreadable { cause },
        }
    }
    if stamped_live && unstamped.is_none() {
        return Answer::Gone;
    }
    for place in places {
        let receipt = crate::archive::close_out_receipt(&place);
        match fetch(&receipt) {
            Answer::Live(text) => match close_out_stamp(&receipt, &text, lane, proof) {
                Answer::Gone => return Answer::Gone,
                Answer::Live(_) => {}
                Answer::Unreadable { cause } => return Answer::Unreadable { cause },
            },
            Answer::Gone => {}
            Answer::Unreadable { cause } => return Answer::Unreadable { cause },
        }
    }
    if let Some(place) = unstamped {
        return Answer::Live(live(place));
    }
    if configured.is_none() && matches!(proof, CloseOutProof::Unnamed) {
        // The linked Git file and the live state can both be absent in a
        // standing directory. The provider reports a missing path through
        // cat; reading an existing directory can also refuse.
        return match root_absence(scripts, lane, root) {
            Answer::Gone => Answer::Gone,
            Answer::Live(()) => Answer::Live(live(state::item_path(dir, &lane.item))),
            Answer::Unreadable { cause } => Answer::Unreadable { cause },
        };
    }
    Answer::Live(live(state::item_path(dir, &lane.item)))
}

fn root_absence(scripts: &Path, lane: &Lane, root: &str) -> Answer<()> {
    match fetch(scripts, host_of(lane), &lane.item, root) {
        Answer::Gone => Answer::Gone,
        Answer::Live(_) => Answer::Live(()),
        Answer::Unreadable { cause } => Answer::Unreadable { cause },
    }
}

/// The recorded worktree's absence is an independent exit ground.
pub(crate) fn worktree_absence(scripts: &Path, lane: &Lane) -> Answer<()> {
    let root = match file_root(lane) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    match configured_state_dir(scripts, lane, root) {
        Ok(Some(_)) => Answer::Live(()),
        Err(cause) => Answer::Unreadable { cause },
        Ok(None) => root_absence(scripts, lane, root),
    }
}

/// The local teardown proof. A handoff can re-create the state after
/// close-out, so a named close also checks the receipt for unstamped state.
pub(crate) fn left_locally_for(
    project: &Path,
    fleet_state_dir: &Path,
    lane: &Lane,
    proof: CloseOutProof<'_>,
) -> Answer<()> {
    let root = lane.mail_root.as_deref().unwrap_or("");
    match std::fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return match proof {
                CloseOutProof::Unnamed => Answer::Gone,
                CloseOutProof::Named(_) => Answer::Live(()),
            };
        }
        Err(e) => {
            return Answer::Unreadable {
                cause: format!("{root}: {e}"),
            };
        }
    }
    let worktree = Path::new(root);
    let state_dir = match super::lanes::local_state_dir(worktree, project, fleet_state_dir) {
        Ok(dir) => dir,
        Err(cause) => return Answer::Unreadable { cause },
    };
    let path = state::item_path(&state_dir, &lane.item);
    match local_text(&path) {
        Answer::Live(text) => match close_out_stamp(&path, &text, lane, proof) {
            Answer::Gone => return Answer::Gone,
            Answer::Live(LiveCloseOut::CheckReceipt) => {}
            Answer::Live(LiveCloseOut::Unconfirmed) => return Answer::Live(()),
            Answer::Unreadable { cause } => return Answer::Unreadable { cause },
        },
        Answer::Gone => {}
        Answer::Unreadable { cause } => return Answer::Unreadable { cause },
    }
    let receipt = crate::archive::close_out_receipt(&path);
    match local_text(&receipt) {
        Answer::Live(text) => match close_out_stamp(&receipt, &text, lane, proof) {
            Answer::Gone => Answer::Gone,
            Answer::Live(_) => Answer::Live(()),
            Answer::Unreadable { cause } => Answer::Unreadable { cause },
        },
        Answer::Gone => Answer::Live(()),
        Answer::Unreadable { cause } => Answer::Unreadable { cause },
    }
}

fn local_text(path: &Path) -> Answer<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Answer::Live(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Answer::Gone,
        Err(e) => Answer::Unreadable {
            cause: format!("path={} {e}", path.display()),
        },
    }
}

enum LiveCloseOut {
    CheckReceipt,
    Unconfirmed,
}

fn close_out_stamp(
    path: &Path,
    text: &str,
    lane: &Lane,
    proof: CloseOutProof<'_>,
) -> Answer<LiveCloseOut> {
    let Some(doc) = doc_of(text) else {
        return Answer::Unreadable {
            cause: format!("{}: no JSON object", path.display()),
        };
    };
    if !doc.contains_key(state::CLOSED_OUT_AT) {
        return Answer::Live(match proof {
            CloseOutProof::Named(_) => LiveCloseOut::CheckReceipt,
            CloseOutProof::Unnamed => LiveCloseOut::Unconfirmed,
        });
    }
    let stamp: state::CloseOutStamp = match serde_json::from_value(serde_json::Value::Object(doc)) {
        Ok(stamp) => stamp,
        Err(error) => {
            return Answer::Unreadable {
                cause: format!("{}: {error}", path.display()),
            };
        }
    };
    let Some(stamped) = clock::epoch_secs(&stamp.closed_out_at) else {
        return Answer::Live(LiveCloseOut::Unconfirmed);
    };
    let bound = match (
        lane.launch_attempt(),
        stamp.close_out_attempt.as_deref(),
        proof,
    ) {
        (Some(current), Some(written), _) => current == written,
        (None, None, CloseOutProof::Unnamed) if !lane.extra.contains_key(state::LAUNCH_ATTEMPT) => {
            legacy_close_out_this_attempt(stamped, lane)
        }
        _ => false,
    };
    let delivery_matches = match (proof, stamp.close_out_delivery.as_ref()) {
        (CloseOutProof::Named(expected), Some(found)) => found.same_pull(expected),
        (CloseOutProof::Named(_), None) | (CloseOutProof::Unnamed, Some(_)) => false,
        (CloseOutProof::Unnamed, None) => true,
    };
    if bound && delivery_matches {
        Answer::Gone
    } else {
        Answer::Live(LiveCloseOut::Unconfirmed)
    }
}

/// Whether `doc`'s close-out stamp is at or after the lane's current
/// attempt began: `session_since`, else `launched_at`. A relaunch keeps the
/// record, and with it an earlier attempt's stamp, which says nothing of
/// this one; an attempt with no time read cannot show its stamp is its own.
fn legacy_close_out_this_attempt(stamp: u64, lane: &Lane) -> bool {
    let begun = lane
        .session_since
        .as_deref()
        .or(lane.launched_at.as_deref());
    let phase = lane
        .extra
        .get(state::PHASE_SINCE)
        .and_then(serde_json::Value::as_str)
        .or(lane.launched_at.as_deref());
    // Where the legacy row records a relaunch, a timestamp alone cannot
    // identify its writer across overlapping worker clocks.
    (phase.is_none() || begun == phase) && closed_out_this_attempt(stamp, lane)
}

/// The clone [`CLONE_ROW`] keeps for `item` in the watch's baseline beside
/// the fleet state at `fleet`. `None` is a lane no pass read standing; `Err`
/// a baseline that does not read.
pub fn retained_clone(fleet: &Path, item: &str) -> Result<Option<PathBuf>, String> {
    let paths = super::Paths::of(fleet).map_err(|e| e.to_string())?;
    let baseline = super::Baseline::load(&paths.baseline).map_err(|e| e.to_string())?;
    Ok(baseline
        .get(CLONE_ROW, item)
        .map(PathBuf::from)
        .filter(|clone| clone.is_absolute()))
}

/// A hosted lane's standing handoff through the provider, read in the
/// places the local read names ([`handoff_places`]) on the lane's host: the
/// checkout's configured state directory ([`configured_state_dir`]) and the
/// lane root's `tmp`, the root's alone for a worktree the host no longer
/// has. The first standing record wins, else a place that could not be read
/// or holds no JSON object, else none. If the initial batch fails or
/// state directory resolution reports an error, [`refused_handoff`]
/// checks the provider's list. An absent sandbox has no handoff. `Err`
/// carries the read failure in the fields after `item=`.
/// The clone the worktree's `.git` names is kept in [`CLONE_ROW`] where it
/// moved.
pub fn handoff(pass: &Pass, lane: &Lane, out: &mut Produced) -> Result<HandoffReading, String> {
    use agent_runtime::settings::{DEFAULT_ENV_FILE, SETTINGS_FILES};

    let root = Path::new(mail_root(lane).map_err(|cause| format!("cause={cause}"))?);
    let fallback = state::item_path(&root.join("tmp"), &lane.item);
    let paths = [".git", ".git/HEAD"]
        .into_iter()
        .chain(SETTINGS_FILES)
        .chain([DEFAULT_ENV_FILE])
        .map(|name| root.join(name))
        .chain([fallback.clone()]);
    let first = match handoff_files(lane, paths) {
        Ok(files) => files,
        Err(cause) => return refused_handoff(pass, lane, format!("cause={cause}")),
    };
    // Settings can name a different private env file, which can in turn
    // name a state directory. Neither path is known before its input is read.
    let read = |path: &Path| {
        first.get(path).cloned().unwrap_or_else(|| {
            match handoff_files(lane, [path.to_path_buf()]) {
                Ok(mut files) => files
                    .remove(path)
                    .expect("read-many validated the requested row"),
                Err(cause) => Answer::Unreadable { cause },
            }
        })
    };
    let places = match configured_state_dir_with(root, read) {
        Ok(Some((dir, clone))) => {
            let clone = clone.display().to_string();
            if pass.baseline.get(CLONE_ROW, &lane.item) != Some(clone.as_str()) {
                out.changes.push(set(CLONE_ROW, &lane.item, clone));
            }
            handoff_places(&dir, &lane.item, Some(root))
        }
        Ok(None) => vec![fallback],
        Err(cause) => return refused_handoff(pass, lane, format!("cause={cause}")),
    };
    let mut unread = None;
    for place in places {
        let answer = read(&place);
        let place = place.display().to_string();
        match answer {
            Answer::Live(text) => match doc_of(&text) {
                Some(doc) => {
                    if let Some(record) = standing_record(&doc) {
                        return Ok(HandoffReading::Stands { record });
                    }
                }
                None => {
                    unread.get_or_insert(format!("path={place} cause=state-unreadable"));
                }
            },
            Answer::Gone => {}
            Answer::Unreadable { cause } => {
                unread.get_or_insert(format!("path={place} cause={cause}"));
            }
        }
    }
    unread.map_or(Ok(HandoffReading::None), Err)
}

fn handoff_files(
    lane: &Lane,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeMap<PathBuf, Answer<String>>, String> {
    let paths: Vec<_> = paths.into_iter().collect();
    let requests: Vec<_> = paths
        .iter()
        .map(|path| (lane.item.clone(), path.display().to_string()))
        .collect();
    let rows = crate::provider::read_many(host_of(lane), &requests, READ_BOUND, TAG)
        .map_err(|cause| format!("read-many {}", crate::provider::cause_line(&cause)))?;
    Ok(paths
        .into_iter()
        .zip(rows.into_iter().map(|(status, data, error)| match status {
            0 => Answer::Live(String::from_utf8_lossy(&data).into_owned()),
            2 => Answer::Gone,
            _ => Answer::Unreadable {
                cause: format!(
                    "read-many exit={status} {}",
                    crate::provider::cause_line(&error)
                ),
            },
        }))
        .collect())
}

/// A handoff read the host refused, judged by the provider's list
/// ([`Unread::listed`]): a sandbox it no longer lists, as after the lane's
/// own close-out, took its records with it and holds no handoff; one it
/// lists, or a list that fails, keeps the read's failure.
fn refused_handoff(pass: &Pass, lane: &Lane, fields: String) -> Result<HandoffReading, String> {
    let unread = Unread::Failed { cause: fields }
        .listed(|| lists_item(pass.scripts, host_of(lane), &lane.item));
    match unread {
        Unread::Gone { .. } => Ok(HandoffReading::None),
        Unread::Stopped { cause, .. } | Unread::Failed { cause } => Err(cause),
        Unread::Busy { .. } => Err(format!("cause={unread}")),
    }
}

/// The returned row text with the number of complete lines omitted from
/// its front. The launch floor, row positions and wake cursor share it.
#[derive(Clone)]
pub struct SessionRows {
    skipped: usize,
    text: Arc<str>,
}

impl SessionRows {
    fn from_window(bytes: Vec<u8>) -> Option<Self> {
        let end = bytes.iter().position(|&b| b == b'\n')?;
        let (skipped, size) = str::from_utf8(&bytes[..end]).ok()?.split_once('\t')?;
        if !skipped
            .bytes()
            .chain(size.bytes())
            .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let skipped: usize = skipped.parse().ok()?;
        let payload = &bytes[end + 1..];
        if payload.len() != size.parse::<usize>().ok()? || (skipped != 0 && payload.is_empty()) {
            return None;
        }
        let text = str::from_utf8(payload).ok()?;
        skipped.checked_add(rows::last_position_in(text))?;
        Some(Self {
            skipped,
            text: Arc::from(text),
        })
    }

    pub(crate) fn last_position(&self) -> usize {
        self.skipped + rows::last_position_in(&self.text)
    }

    pub(super) fn complete_position(&self) -> u64 {
        self.skipped as u64 + rows::complete_line_count(&self.text)
    }

    pub(super) fn last_row(&self) -> Reading<rows::Row> {
        match rows::last_row_in(&self.text) {
            Reading::Gone
                if self.skipped != 0 && rows::last_position_in(&self.text) < rows::SPAN =>
            {
                Reading::Unreadable {
                    cause: "rows-window-short",
                }
            }
            row @ (Reading::Live(_) | Reading::Gone | Reading::Unreadable { .. }) => {
                self.absolute(row)
            }
        }
    }

    pub(super) fn after(
        &self,
        cursor: u64,
        through: Option<u64>,
    ) -> Option<impl Iterator<Item = Reading<rows::Row>> + '_> {
        let relative = cursor.checked_sub(self.skipped as u64)?;
        let text = if let Some(through) = through {
            let lines = through.saturating_sub(self.skipped as u64);
            let bytes = self
                .text
                .split_inclusive('\n')
                .take(usize::try_from(lines).unwrap_or(usize::MAX))
                .map(str::len)
                .sum();
            &self.text[..bytes]
        } else {
            &self.text
        };
        Some(rows::rows_after_in(text, relative).map(|row| self.absolute(row)))
    }

    fn absolute(&self, reading: Reading<rows::Row>) -> Reading<rows::Row> {
        match reading {
            Reading::Live(mut row) => {
                row.position += self.skipped;
                Reading::Live(row)
            }
            other @ (Reading::Gone | Reading::Unreadable { .. }) => other,
        }
    }
}

/// The session rows under the lane's recorded mailbox.
pub fn session_rows(scripts: &Path, lane: &Lane, caps: Capabilities) -> Answer<SessionRows> {
    session_rows_with_reads(scripts, lane, caps, false, None)
}

/// Read the lane's rows, requiring current launch proof for a provider stop.
/// Only the provider call can use a pass observation. The launch proof is
/// checked for fresh receipt reads and shared observations alike.
pub(super) fn session_rows_with_reads(
    scripts: &Path,
    lane: &Lane,
    caps: Capabilities,
    confirmed: bool,
    reads: Option<&PassReads>,
) -> Answer<SessionRows> {
    let root = if confirmed && !lane.mail_root_confirmed {
        Err("mail-root-unconfirmed")
    } else {
        mail_root(lane)
    };
    let root = match root {
        Ok(root) => root,
        Err(cause) => return session_rows_unreadable(host_of(lane), &lane.item, cause),
    };
    let read = || session_rows_at(scripts, host_of(lane), &lane.item, root, caps);
    match reads {
        Some(reads) => reads
            .0
            .rows
            .read((Attempt::of(lane), root.to_owned()), read),
        None => read(),
    }
}

pub(super) const SESSION_ROWS_READ_FAILED: &str = "session-rows-read-failed";

pub(super) fn session_rows_unreadable(host: &str, item: &str, cause: &str) -> Answer<SessionRows> {
    Answer::Unreadable {
        cause: format!("{SESSION_ROWS_READ_FAILED} item={item} host={host} cause={cause}"),
    }
}

/// Read rows under the worktree path the provider returned from create.
pub(crate) fn session_rows_at(
    scripts: &Path,
    host: &str,
    item: &str,
    root: &str,
    caps: Capabilities,
) -> Answer<SessionRows> {
    let file = marker::mailbox_path(Path::new(root), item).join(agent_runtime::rows::LANE_FILE);
    match fetch_bytes(
        scripts,
        host,
        item,
        &file.to_string_lossy(),
        caps.session_rows,
        || Some(READ_BOUND),
    ) {
        Answer::Live(bytes) if caps.session_rows => match SessionRows::from_window(bytes) {
            Some(rows) => Answer::Live(rows),
            None => session_rows_unreadable(host, item, "rows-window-invalid"),
        },
        Answer::Live(bytes) => Answer::Live(SessionRows {
            skipped: 0,
            text: Arc::from(String::from_utf8_lossy(&bytes).as_ref()),
        }),
        Answer::Unreadable { cause } => session_rows_unreadable(host, item, &cause),
        Answer::Gone => Answer::Gone,
    }
}

/// A recorded mail route needs launch proof where it lacks a usable root.
pub(super) fn needs_mail_root(lane: &Lane) -> bool {
    lane.status == LaneStatus::Running
        && lane.harness.as_deref() == Some("claude")
        && lane.mail_host().is_some()
        && mail_root(lane).is_err()
}

/// Resolve the current launch proof under a standalone publication's
/// own capabilities and worktree read budget.
pub(crate) fn publication_root<'a>(
    lane: &'a Lane,
    intents: &[Intent],
    remaining: impl Fn() -> Option<Duration>,
) -> Result<Cow<'a, Lane>, String> {
    publication_root_with_reads(lane, intents, remaining, None)
}

pub(super) fn publication_root_with_reads<'a>(
    lane: &'a Lane,
    intents: &[Intent],
    remaining: impl Fn() -> Option<Duration>,
    reads: Option<&PassReads>,
) -> Result<Cow<'a, Lane>, String> {
    if !needs_mail_root(lane) {
        return Ok(Cow::Borrowed(lane));
    }
    let bound = || {
        remaining()
            .map(|left| left.min(READ_BOUND))
            .ok_or_else(|| "read-deadline-passed".to_owned())
    };
    session_root(lane, intents, || {
        let host = host_of(lane);
        // Publication can use a completed observation without waiting on
        // it. Its own bounded capability fallback and fresh worktree proof
        // never write the scheduler's observations.
        let left = bound()?;
        let caps = match reads.and_then(|reads| reads.ready_capabilities(host)) {
            Some(answer) => answer,
            None => read_capabilities(host, left, TAG),
        }?;
        caps.worktree_status
            .then(|| status_worktree(host, &lane.item, bound()?))
            .transpose()
    })
}

fn session_root<'a>(
    lane: &'a Lane,
    intents: &[Intent],
    read_root: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Cow<'a, Lane>, String> {
    if lane.mail_root_confirmed
        || lane.harness.as_deref() != Some("claude")
        || lane.mail_host().is_none()
    {
        return Ok(Cow::Borrowed(lane));
    }
    let Some(opened) = confirmed_session(lane, intents) else {
        return Ok(Cow::Borrowed(lane));
    };
    let root = match opened
        .hosted_mail_root
        .as_deref()
        .filter(|root| !root.is_empty())
    {
        Some(root) => root.to_owned(),
        None if lane.status == LaneStatus::Running => match read_root()? {
            Some(root) => root,
            None => return Ok(Cow::Borrowed(lane)),
        },
        None => return Ok(Cow::Borrowed(lane)),
    };
    let mut lane = lane.clone();
    lane.mail_root = Some(root);
    lane.mail_root_confirmed = true;
    Ok(Cow::Owned(lane))
}

/// The matching launch's recorded root, without the watch's legacy fallback
/// to reading the worktree of a running worker.
pub(crate) fn confirmed_session_root<'a>(lane: &Lane, intents: &'a [Intent]) -> Option<&'a str> {
    confirmed_session(lane, intents)?
        .hosted_mail_root
        .as_deref()
        .filter(|root| !root.is_empty())
}

/// A recovered root can be reused within a pass while its launch still owns it.
pub(super) fn same_mailbox_root(
    observed: &Lane,
    current: &Lane,
    intents: &[Intent],
    root: &Path,
) -> bool {
    if current.launch != observed.launch
        || current.session_since != observed.session_since
        || current.harness != observed.harness
    {
        return false;
    }
    if let Ok(recorded) = mail_root(current) {
        return Path::new(recorded) == root;
    }
    needs_mail_root(observed)
        && confirmed_session(current, intents).is_some_and(|opened| {
            opened
                .hosted_mail_root
                .as_deref()
                .filter(|recorded| !recorded.is_empty())
                .is_none_or(|recorded| Path::new(recorded) == root)
        })
}

fn confirmed_session<'a>(
    lane: &Lane,
    intents: &'a [Intent],
) -> Option<&'a agent_runtime::intent::OpenedPane> {
    let launch = lane.launch.as_ref()?;
    let pane = launch.pane.as_deref()?;
    let intent = intents.iter().rev().find(|intent| {
        intent.target == lane.item
            && lane.session_since.as_deref() == Some(intent.created_at.as_str())
            && intent.op == EffectOp::LaunchSession
            && intent.outcome == Outcome::Confirmed
            && intent.reconciled.is_none()
    })?;
    let opened = intent.phase.as_ref()?.opened()?;
    let tmux = opened.tmux()?;
    let identity = opened.identity.as_ref()?;
    (tmux.pane == pane
        && launch.server == Some(tmux.server)
        && launch
            .server_start
            .is_none_or(|start| start == tmux.server_start)
        && launch.pid == Some(u64::from(identity.pid))
        && launch.start.as_deref() == Some(identity.start.as_str()))
    .then_some(opened)
}

// --- the finished close -------------------------------------------------------

/// Whether a merged lane's work has left its host, the read the finished
/// close and the idle line's continuation guard share. A live hosted
/// reading carries the item record's path.
pub(super) fn work_left(
    lane: &Lane,
    pass: &Pass,
    caps: &Capabilities,
) -> Option<Answer<Option<PathBuf>>> {
    if host_of(lane) == "local" {
        Some(match left_locally(pass.state_dir, lane) {
            Answer::Live(()) => Answer::Live(None),
            Answer::Gone => Answer::Gone,
            Answer::Unreadable { cause } => Answer::Unreadable { cause },
        })
    } else if caps.files == Files::Verb {
        Some(record_left_with(pass.scripts, lane, Some))
    } else {
        None
    }
}

pub(super) fn named_work_left(
    lane: &Lane,
    pass: &Pass,
    caps: &Capabilities,
    delivery: FinishedDelivery<'_>,
) -> Option<Answer<Option<PathBuf>>> {
    let pull = state::BoxDelivery {
        repo: delivery.repo.to_owned(),
        pr: delivery.pr,
    };
    let proof = CloseOutProof::Named(&pull);
    if host_of(lane) == "local" {
        Some(
            match left_locally_for(pass.hosted.project, pass.state_dir, lane, proof) {
                Answer::Live(()) => Answer::Live(None),
                Answer::Gone => Answer::Gone,
                Answer::Unreadable { cause } => Answer::Unreadable { cause },
            },
        )
    } else if caps.files == Files::Verb {
        Some(record_left_for_with(pass.scripts, lane, proof, Some))
    } else {
        None
    }
}

/// After a finished item's merge at a `lane-exited`, `lane-idle` or `lane-left` line,
/// [`named_work_left`] checks the attempt's close-out for the delivery.
/// An unstamped handoff record still permits a matching receipt. The legacy
/// exit route uses [`work_left`] for an exited lane with no launch identity.
/// A completed hosted read that leaves close-out owed at idle or exit is
/// reported once per notification and retried while the notification stands.
/// An unreadable state or receipt reports `worktree-read-failed` if the host
/// still holds the lane and its replacement is not preparing without a root.
/// A lane its provider's status
/// verb read exited on two passes (`lane-exited`) whose item has no merge
/// is closed with its
/// sandbox kept: the attempt ends and its record stops charging a slot,
/// the sandbox standing for a relaunch; a host whose status read fails
/// reads no exit and keeps the slot. Failed and deferred closes and
/// unreadable prerequisites, including an undated merge for a dated
/// attempt, keep `close-pending` while the notification remains reported.
/// A merge from an earlier session of the same phase needs a close-out stamp
/// or receipt naming the original delivery and the replacement attempt.
/// An unanswered close keeps its marker because it
/// may have acted. `row` and `key` identify the notification.
/// The return carries a failed prerequisite read alone. Failures after
/// the close is asked stand in `out`, with their retry or marker.
pub(super) fn close_finished(
    lane: &Lane,
    pass: &Pass,
    hosts: &Hosts,
    row: &str,
    key: &str,
    retry: bool,
    out: &mut Produced,
) -> Option<String> {
    let name = lane_name(lane);
    let told = pass
        .baseline
        .get(CLOSE_PENDING_ROW, &name)
        .and_then(pending_close)
        == Some((row, key, true));
    let defer = |out: &mut Produced, told: bool| {
        let marker = if told { OWED_PREFIX } else { "" };
        out.changes.push(set(
            CLOSE_PENDING_ROW,
            &name,
            format!("{row}|{marker}{key}"),
        ));
    };
    let held = held_full_close(pass, lane);
    let eligible = match finished_merge(pass.baseline, lane) {
        FinishedMerge::Eligible(delivery) => Some(delivery),
        FinishedMerge::Undated if held.is_none() => {
            defer(out, told);
            return None;
        }
        FinishedMerge::Undated | FinishedMerge::None => None,
    };
    // The default close admits its intent before it settles the boxes, so
    // a failed box read leaves its close held while the item stays
    // Verifying: that close resumes as it was asked, for the delivery it
    // recorded, whatever ground it rests on.
    let merge = match &held {
        Some(held) => eligible.filter(|delivery| held_resumes(held, lane, *delivery)),
        None => eligible,
    };
    // The named delivery whose close-out is proved on a hosted lane: only
    // then may a Verifying item's lane close.
    let mut verifying = None;
    let mut reason = if let Some(held) = &held {
        if let Some(delivery) = merge.filter(|_| host_of(lane) != "local")
            && let Ok(caps) = hosts.of(lane)
            && matches!(
                named_work_left(lane, pass, &caps, delivery),
                Some(Answer::Gone)
            )
        {
            verifying = Some(delivery);
        }
        held_close_reason(held)
    } else if let Some(delivery) = merge {
        let caps = hosts.of(lane).ok()?;
        let legacy_exit = !delivery.recover_close_out
            && row == "lane-exited"
            && !lane.extra.contains_key(state::LAUNCH_ATTEMPT);
        let left = if legacy_exit {
            work_left(lane, pass, &caps)
        } else {
            named_work_left(lane, pass, &caps, delivery)
        }?;
        match left {
            Answer::Live(Some(path)) if matches!(row, "lane-idle" | "lane-exited") => {
                if !told {
                    if retry {
                        // Other observations may have printed since the
                        // original notice. Give the payload its own heading.
                        out.events.push(if row == "lane-idle" {
                            Event::IdleAfterReturn {
                                lane: name.clone(),
                                note: None,
                            }
                        } else {
                            Event::LaneExited { lane: name.clone() }
                        });
                    }
                    out.events.push(Event::Tail(format!(
                        "close-out-owed item={} path={}",
                        lane.item,
                        path.display()
                    )));
                }
                defer(out, true);
                return None;
            }
            Answer::Live(_) => {
                defer(out, told);
                return None;
            }
            Answer::Gone => {
                if !legacy_exit && host_of(lane) != "local" {
                    verifying = Some(delivery);
                }
            }
            Answer::Unreadable { mut cause } => {
                defer(out, told);
                let host = host_of(lane);
                if host != "local" {
                    match super::mail::current_hosted_lane(pass.fleet_path, &lane.item, |record| {
                        host_of(record) == host
                    }) {
                        Ok(None) => return None,
                        Ok(Some(record))
                            if record.status == LaneStatus::Preparing && root_pending(&record) =>
                        {
                            return None;
                        }
                        Ok(Some(_)) => {}
                        Err(error) => cause = format!("{cause} fleet-read-failed cause={error}"),
                    }
                }
                let cause = format!("worktree-read-failed item={} cause={cause}", lane.item);
                fail(out, cause.clone());
                return Some(cause);
            }
        }
        "finished"
    } else if row == "lane-exited" && hosts.of(lane).ok()?.status == Status::Verb {
        KEEP_REASON
    } else {
        if pass.baseline.get(CLOSE_PENDING_ROW, &name).is_some() {
            out.changes.push(clear(CLOSE_PENDING_ROW, &name));
        }
        return None;
    };
    if reason != KEEP_REASON && lane.status != LaneStatus::Done {
        if tracker_held(pass.baseline, pass.now, lane) {
            defer(out, told);
            return None;
        }
        let key = verifying.map(|delivery| state::DeliveryKey::pull(delivery.repo, delivery.pr));
        let gate = key.as_ref().map(|delivery| tracker::VerifyingClose {
            reads: pass.hosted.reads,
            state_dir: pass.state_dir,
            delivery,
        });
        match tracker::running_verdict(pass.hosted.reads, pass.hosted.gh, lane, gate.as_ref()) {
            Ok(Assignment::Completed | Assignment::Canceled) => {}
            // Default close rechecks the named merge and close-out without
            // requiring verification to have ended the item.
            Ok(Assignment::Verifying) => reason = "finished-verifying",
            Ok(Assignment::Open) => {
                defer(out, told);
                return None;
            }
            Err(error) => {
                if !error
                    .fields()
                    .iter()
                    .any(|(k, v)| k == "cause" && v == "quota")
                {
                    fail(out, error.to_string());
                }
                defer(out, told);
                return None;
            }
        }
    }
    let delivery = match reason {
        "finished" => merge,
        "finished-verifying" => verifying,
        _ => None,
    };
    let closed = close_once(&ClosePass::of(pass), lane, reason, delivery, None, out)?;
    say_closed(&lane.item, &closed, out);
    match closed {
        Closed::Failed { .. } | Closed::Deferred => {
            defer(out, told);
        }
        Closed::Closed { .. } | Closed::Refused { .. } | Closed::Unanswered { .. } => {
            out.changes.push(clear(CLOSE_PENDING_ROW, &name));
        }
    }
    None
}

/// A lane, local or hosted, read neither idle nor exited: where the GitHub
/// duty read its item merged, it is asked once per screen `key` whether its
/// work left nothing behind, and closed through [`close_finished`] where it
/// did, since the screen of a lane whose work is over proves nothing.
pub(super) fn close_left(lane: &Lane, pass: &Pass, hosts: &Hosts, key: &str, out: &mut Produced) {
    if held_full_close(pass, lane).is_none()
        && !matches!(
            finished_merge(pass.baseline, lane),
            FinishedMerge::Eligible(_)
        )
    {
        return;
    }
    let name = lane_name(lane);
    let reported = format!("{key}|reported");
    if pass.baseline.get(LEFT_ROW, &name) == Some(reported.as_str()) {
        return;
    }
    out.changes.push(set(LEFT_ROW, &name, reported));
    close_finished(lane, pass, hosts, LEFT_ROW, key, false, out);
}

fn pending_close(value: &str) -> Option<(&str, &str, bool)> {
    let (row, key) = value.split_once('|')?;
    Some(match key.strip_prefix(OWED_PREFIX) {
        Some(key) => (row, key, true),
        None => (row, key, false),
    })
}

/// The retry of failed or deferred closes:
/// only one pending at the pass's entry and untouched by it, while its
/// notification row still reads `<key>|reported`; a row that reads
/// otherwise, a new key or none, ends the earlier pending close.
pub(super) fn retry_pending_close(
    lane: &Lane,
    pass: &Pass,
    hosts: &Hosts,
    exit_key: Option<&str>,
    out: &mut Produced,
) -> Option<String> {
    let name = lane_name(lane);
    let pending = pass.baseline.get(CLOSE_PENDING_ROW, &name)?;
    let Some((row, key, _)) = pending_close(pending) else {
        out.changes.push(clear(CLOSE_PENDING_ROW, &name));
        return None;
    };
    let touched = out.changes.iter().any(|change| match change {
        Change::Set { kind, identity, .. } | Change::Clear { kind, identity } => {
            identity == &name && (kind == CLOSE_PENDING_ROW || kind == row)
        }
        Change::Pass { .. } => false,
    });
    if touched {
        return None;
    }
    if pass.baseline.get(row, &name) == Some(format!("{key}|reported").as_str()) {
        if row == "lane-exited" && host_of(lane) != "local" && exit_key != Some(key) {
            return None;
        }
        close_finished(lane, pass, hosts, row, key, true, out)
    } else {
        out.changes.push(clear(CLOSE_PENDING_ROW, &name));
        None
    }
}

/// The parks stopped records still owe: each record `stopped` whose sandbox
/// stands with a `park_owed` is asked that park through the one close, each
/// pass, judged by the verb's answer alone; a result unlike the last one
/// told is told once. A sandbox kept with no park owed is never asked.
pub fn complete_parks(pass: &Pass, out: &mut Produced) {
    let owed: Vec<&Lane> = pass.fleet.lanes.iter().filter(|l| owes_park(l)).collect();
    for item in pass.baseline.identities(PARK_OWED_ROW) {
        if !owed.iter().any(|l| l.item == item) {
            out.changes.push(clear(PARK_OWED_ROW, &item));
        }
    }
    for lane in owed {
        let Some(closed) = close_once(&ClosePass::of(pass), lane, PARK_REASON, None, None, out)
        else {
            continue;
        };
        let result = park_result(&lane.item, &closed);
        if pass.baseline.get(PARK_OWED_ROW, &lane.item) != Some(result.as_str()) {
            out.events.push(Event::ParkOwed {
                item: lane.item.clone(),
                result: result.clone(),
            });
            out.changes.push(set(PARK_OWED_ROW, &lane.item, result));
        }
    }
}

fn owes_park(lane: &Lane) -> bool {
    lane.status == LaneStatus::Stopped
        && lane.extra.get(state::SANDBOX).and_then(Value::as_str) == Some(state::STANDING)
        && lane
            .extra
            .get(state::PARK_OWED)
            .is_some_and(Value::is_object)
}

/// What a park's answer tells: `parked`, the refusal's key and fields
/// without the item, or the cause of an answer that parked nothing.
fn park_result(item: &str, closed: &Closed) -> String {
    match closed {
        Closed::Closed { .. } => "parked".to_owned(),
        Closed::Failed { cause } => match cause.strip_prefix("refused key=") {
            Some(refusal) => refusal.replacen(&format!(" item={item}"), "", 1),
            None => cause.clone(),
        },
        Closed::Unanswered { cause } => format!("unanswered {cause}"),
        Closed::Refused { path } => format!("refused path={path}"),
        Closed::Deferred => "deferred".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_resume_takes_over_only_a_marker_of_the_same_launch() {
        let launch = "2026-12-14T10:00:00Z";
        let lane = serde_json::from_value::<Lane>(serde_json::json!({
            "item": "KEN-1", "window": "gh-1", "status": "running", "launched_at": launch,
        }))
        .unwrap();
        let marker = |item: &str, launch: Option<&str>| {
            Answer::Live(CloseMarker {
                item: item.to_owned(),
                reason: "held".to_owned(),
                at: 1,
                launch: launch.map(str::to_owned),
            })
        };
        for (case, standing, resumes) in [
            ("same launch", marker("KEN-1", Some(launch)), true),
            (
                "other launch",
                marker("KEN-1", Some("2026-12-13T10:00:00Z")),
                false,
            ),
            ("no launch", marker("KEN-1", None), false),
            ("other item", marker("KEN-2", Some(launch)), false),
            (
                "unreadable",
                Answer::Unreadable {
                    cause: "eof".to_owned(),
                },
                false,
            ),
        ] {
            assert_eq!(marker_resumes(&standing, &lane), resumes, "{case}");
        }
        let unlaunched = serde_json::from_value::<Lane>(serde_json::json!({
            "item": "KEN-1", "window": "gh-1", "status": "running",
        }))
        .unwrap();
        assert!(!marker_resumes(&marker("KEN-1", None), &unlaunched));
    }

    #[test]
    fn the_watch_prints_the_worktree_keep_reason_from_the_closed_lane() {
        let reply = serde_json::json!({
            "ok": true,
            "result": {
                "word": "closed",
                "observation": {"worktree": "kept"},
                "effect": {
                    "kind": "fleet",
                    "report": {
                        "op": "record-outcome",
                        "lane": {"item": "KEN-1", "status": "done", "kept": "unmerged"}
                    }
                }
            }
        });
        for (word, host_close, expected) in [
            ("closed", None, "kept=unmerged"),
            (
                "closed",
                Some("kept=/archive/provider"),
                "kept=/archive/provider",
            ),
            ("parked", None, "kept=none"),
        ] {
            let mut reply = reply.clone();
            reply["result"]["word"] = serde_json::json!(word);
            reply["result"]["observation"]["host_close"] = serde_json::json!(host_close);
            let mut out = Produced::default();
            say_closed("KEN-1", &closed_of(&reply), &mut out);
            assert_eq!(
                out.events,
                [
                    Event::LaneClosed {
                        item: "KEN-1".to_owned()
                    },
                    Event::Tail(expected.to_owned()),
                ]
            );
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plants the detached relaunch receipt and interrupted close request in the test's shared watch directory"
    )]
    fn shared_watch_files_are_read_and_removed_only_by_the_writing_fleet() {
        use super::super::lanes::{fleet_watch_state_dir, watch_state_dir};
        use super::super::overseer::{relaunch_exit_path, relaunch_outcomes};
        use crate::ops::wall;
        use crate::state::{FleetState, Record};
        use std::time::Duration;

        for legacy in [false, true] {
            let world = tempfile::tempdir().unwrap();
            let root = world.path().canonicalize().unwrap();
            let claim_store = root.join("shared").join("claims");
            let fleet_path = |name| agent_runtime::record::fleet_path(&root.join(name));
            let owner_path = fleet_path("a");
            let other_path = fleet_path("b");
            let owner = fleet_watch_state_dir(&claim_store, &owner_path);
            let other = fleet_watch_state_dir(&claim_store, &other_path);
            // The same item/window in both records cannot identify the writer.
            let item = "KEN-1";
            let window = "gh-2";
            let launch = "2026-11-29T00:00:00Z";
            let fleet = |path, status, launched_at| {
                let record = serde_json::json!({"lanes": [{
                    "item": item, "window": window, "status": status, "launched_at": launched_at
                }]});
                FleetState::view(path, record.as_object().unwrap()).unwrap()
            };
            let done = fleet(&owner_path, "done", launch);
            let running = fleet(&other_path, "running", "2026-11-29T00:01:00Z");
            let relaunch_dir = if legacy {
                watch_state_dir(&claim_store)
            } else {
                &owner
            };
            let marker = wall::relaunch_marker_path(relaunch_dir, window);
            let log = wall::relaunch_log_path(owner_path.parent().unwrap(), item);
            wall::write_relaunch_marker(&marker, item, 10, &log).unwrap();
            let exit = relaunch_exit_path(&marker);
            std::fs::write(&exit, "3\n").unwrap();

            let close = close_marker_path(&owner, item);
            let request = close_request_path(&owner, item);
            let close_record = CloseMarker {
                item: item.to_owned(),
                reason: KEEP_REASON.to_owned(),
                at: 10,
                launch: Some(launch.to_owned()),
            };
            assert!(matches!(
                write_marker(&close, &close_record),
                Ok(Written::Created)
            ));
            write_request(
                &request,
                &close_request(&done.lanes[0], KEEP_REASON, None, None),
            )
            .unwrap();

            let outcomes = |files, fleet| {
                relaunch_outcomes(
                    files,
                    fleet,
                    Duration::from_secs(60),
                    100,
                    &Default::default(),
                    &|_| unreachable!("numeric failure has no slot to release"),
                    &|_| unreachable!("numeric failure has no continuation"),
                )
            };
            let mut foreign = outcomes(&other, &running);
            prune_close_markers(&other, &running.lanes, &mut foreign);
            assert!(foreign.events.is_empty(), "legacy={legacy}: {foreign:?}");
            let shared_hold = legacy.then(|| {
                format!(
                    "relaunch-legacy-unconfirmed item={item} path={}",
                    marker.display()
                )
            });
            assert_eq!(foreign.failed, shared_hold, "legacy={legacy}: {foreign:?}");
            for path in [&marker, &exit, &close, &request] {
                assert!(path.is_file(), "missing {}", path.display());
            }
            std::fs::write(&exit, "unfinished").unwrap();
            let unreadable_foreign = outcomes(&other, &running);
            assert!(unreadable_foreign.events.is_empty());
            assert_eq!(unreadable_foreign.failed, shared_hold);
            assert_eq!(std::fs::read_to_string(&exit).unwrap(), "unfinished");
            std::fs::write(&exit, "3\n").unwrap();

            let mut own = outcomes(&owner, &done);
            prune_close_markers(&owner, &done.lanes, &mut own);
            assert_eq!(own.failed, shared_hold, "legacy={legacy}: {own:?}");
            assert!(!close.try_exists().unwrap());
            if legacy {
                assert!(own.events.is_empty(), "{own:?}");
                assert!(marker.try_exists().unwrap());
                assert_eq!(std::fs::read_to_string(&exit).unwrap(), "3\n");
                continue;
            }
            let [
                Event::LanePrepareFailed {
                    item: reported,
                    exit: Some(3),
                    log: reported_log,
                    ..
                },
            ] = own.events.as_slice()
            else {
                panic!("legacy={legacy}: {own:?}");
            };
            assert_eq!(reported, item);
            assert_eq!(Path::new(reported_log), log);
            for path in [&marker, &exit] {
                assert!(
                    !path.try_exists().unwrap(),
                    "still present {}",
                    path.display()
                );
            }
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture creates a live state in its own temporary checkout"
    )]
    fn a_local_close_out_receipt_proves_only_the_attempt_that_removed_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-1", "status": "running", "mail_root": root,
            "session_since": "2026-01-29T15:00:00Z"
        }))
        .unwrap();
        let record = state::item_path(&root, &lane.item);
        let proof = CloseOutProof::Unnamed;
        assert_eq!(
            left_locally_for(&root, &root, &lane, proof),
            Answer::Live(())
        );

        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "{}\n").unwrap();
        let teardown = |stamp| {
            crate::archive::close_out(
                &crate::archive::ArchiveRoot::Unplaced,
                &root,
                &root,
                "KEN-1",
                &[],
                agent_runtime::record::Locking::FLOCK,
                clock::epoch_secs(stamp).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(teardown("2026-01-29T15:10:00Z").removed, [record]);
        assert_eq!(left_locally_for(&root, &root, &lane, proof), Answer::Gone);

        lane.session_since = Some("2026-01-29T15:20:00Z".into());
        assert!(teardown("2026-01-29T15:30:00Z").removed.is_empty());
        assert_eq!(
            left_locally_for(&root, &root, &lane, proof),
            Answer::Live(())
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plants the linked checkout and close-out receipt in the connected repository"
    )]
    fn a_local_connected_lane_reads_its_own_state_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = root.join("fleet");
        let clone = root.join("connected");
        let worktree = root.join("lane");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}/.git/worktrees/lane\n", clone.display()),
        )
        .unwrap();
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-1", "status": "running", "mail_root": worktree,
            "session_since": "2026-01-29T15:00:00Z"
        }))
        .unwrap();
        let connected = state::item_path(&clone.join("tmp"), &lane.item);
        let fleet = state::item_path(&project.join("overridden"), &lane.item);
        std::fs::create_dir_all(connected.parent().unwrap()).unwrap();
        std::fs::create_dir_all(fleet.parent().unwrap()).unwrap();
        std::fs::write(&fleet, "{}").unwrap();
        std::fs::write(
            crate::archive::close_out_receipt(&connected),
            r#"{"closed_out_at":"2026-01-29T15:10:00Z"}"#,
        )
        .unwrap();
        let proof = CloseOutProof::Unnamed;
        assert_eq!(
            left_locally_for(&project, &project.join("overridden"), &lane, proof),
            Answer::Gone
        );
    }

    #[test]
    fn ownership_proof_binds_the_item_repo_and_unstarted_generation() {
        let proof = || Some(HostOwnership::Unstarted(SandboxProof("sandbox-a.4".into())));
        for (line, expected) in [
            (
                "ownership item=KEN-H repo=o/r proof=sandbox-a.4 handed=no started=no since=2026-12-01T11:00:00Z",
                proof(),
            ),
            (
                "ownership item=KEN-H repo=O/R proof=sandbox-a.4 handed=yes started=no",
                proof(),
            ),
            (
                "ownership item=KEN-H repo=other/r proof=sandbox-a.4 handed=yes started=no",
                Some(HostOwnership::Refused),
            ),
            (
                "ownership item=KEN-G repo=o/r proof=sandbox-a.4 handed=yes started=no",
                Some(HostOwnership::Refused),
            ),
            (
                "ownership item=KEN-H repo=o/r proof=sandbox-a.4 handed=yes started=yes since=2026-12-01T11:00:00Z",
                Some(HostOwnership::Started),
            ),
            (
                "ownership item=KEN-H repo=o/r proof=sandbox-a.4 handed=yes started=unknown",
                Some(HostOwnership::Legacy),
            ),
            (
                "ownership item=KEN-H repo=o/r proof=sandbox-a.bad handed=yes started=no",
                None,
            ),
            (
                "ownership item=KEN-H repo=o/r proof=sandbox-a.4 proof=sandbox-b.3 handed=yes started=no",
                None,
            ),
            ("ownership item=KEN-H repo=o/r handed=yes started=no", None),
            ("ownership-none item=KEN-H", Some(HostOwnership::Absent)),
        ] {
            assert_eq!(parse_ownership(line, "KEN-H", "o/r"), expected, "{line}");
        }
    }

    #[test]
    fn guarded_close_carries_the_proof_and_reports_a_changed_generation() {
        let proof = SandboxProof("sandbox-a.4".into());
        assert_eq!(
            close_args("KEN-H", false, true, Some(&proof)),
            [
                "close",
                "--item",
                "KEN-H",
                "--if-unstarted",
                "sandbox-a.4",
                "--preserve-branch"
            ]
        );
        let changed = "close-proof-changed item=KEN-H expected=sandbox-a.4 found=sandbox-a.5 started=yes fix=lane-host-daytona ownership --item KEN-H";
        assert_eq!(
            close_answer("KEN-H", false, true, 75, "", changed),
            Ok(HostClosed::Refused {
                path: "unknown".into(),
                cause: changed.into(),
            }),
        );
        assert!(matches!(
            close_answer("KEN-H", true, true, 0, "kept=none\n", ""),
            Err(Asked::Unknown(_))
        ));
    }

    #[test]
    fn a_file_close_distinguishes_the_records_archive_from_bundles() {
        let head = "a".repeat(40);
        let sha256 = "b".repeat(64);
        let sum = format!("kept-sha256={sha256} path=/items/one.bundle");
        let archive = "kept=/items/records.tar";
        for (kept, line, count) in [
            (
                format!("kept=/items/one.bundle\n{archive}\n{sum}"),
                archive,
                1,
            ),
            (format!("kept=/items/one.bundle\n{sum}"), "kept=none", 1),
            (sum, "kept=none", 1),
            (archive.to_owned(), archive, 0),
        ] {
            let text = format!("preserved={head}\n{kept}");
            let files = close_files("KEN-H", &text).unwrap();
            assert_eq!(files.line, line);
            assert_eq!(files.head, head);
            assert_eq!(files.bundles.len(), count);
            if let Some(saved) = files.bundles.first() {
                assert_eq!(saved.path, "/items/one.bundle");
                assert_eq!(saved.sha256, sha256);
            }
        }
        let malformed = format!("preserved={head}\nkept-sha256=short path=/items/one.bundle");
        assert!(matches!(
            close_files("KEN-H", &malformed),
            Err(Asked::Unknown(_))
        ));
    }

    #[test]
    fn a_provider_row_window_preserves_absolute_floor_and_cursor() {
        let tail = concat!(
            "{\"event\":\"UserPromptSubmit\",\"digest\":123}\n",
            "\n",
            "{\"event\":\"StopFailure\",\"error\":\"server_error\"}",
        );
        let reply = format!("58000\t{}\n{tail}", tail.len());
        let window = SessionRows::from_window(reply.into_bytes()).unwrap();
        assert_eq!(window.last_position(), 58_003);
        assert_eq!(window.complete_position(), 58_002);
        assert!(matches!(window.last_row(), Reading::Live(row) if row.position == 58_003));
        assert!(window.after(57_999, None).is_none());
        assert!(window.after(58_000, Some(58_000)).unwrap().next().is_none());
        let mut later = window.after(58_000, None).unwrap();
        assert!(matches!(
            later.next(), Some(Reading::Live(row)) if row.position == 58_001 && row.digest == Some(123)
        ));
        assert!(later.next().is_none());
    }

    /// A provider call read by the runner's three values: a provider that
    /// is not there made nothing (`host-create-failed`); one whose bound
    /// passed, or that a signal ended, may hold the item
    /// (`host-create-unanswered`): a create or wait past its bound read as
    /// failed would settle the launch while the provider holds the item.
    #[test]
    fn a_provider_call_that_never_started_fails_and_one_with_no_answer_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let ask = |name: &str, body: Option<&str>, bound: Duration| {
            let path = dir.path().join(name);
            if let Some(body) = body {
                crate::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
            }
            call(
                dir.path(),
                path.to_str().unwrap(),
                "capabilities",
                &["capabilities"],
                bound,
                "host-create",
            )
        };
        assert!(matches!(
            ask("absent", None, Duration::from_secs(10)),
            Err(Asked::Failed(cause)) if cause.starts_with("host-create-failed cause=host-unavailable")
        ));
        assert!(matches!(
            ask("slow", Some("exec sleep 5"), Duration::from_millis(300)),
            Err(Asked::Unknown(cause)) if cause.starts_with("host-create-unanswered cause=")
        ));
        assert!(matches!(
            ask("killed", Some("kill -KILL $$"), Duration::from_secs(10)),
            Err(Asked::Unknown(cause)) if cause.starts_with("host-create-unanswered capabilities exit=-1")
        ));
        assert!(ask("answers", Some("exit 0"), Duration::from_secs(10)).is_ok());
    }

    /// A failed create names no other holder of the item only where it
    /// never reached the provider, met the ssh provider's lock, or exited a
    /// refusal below `128` other than `75`. An exit `75` (the ssh provider's
    /// answer to a clone another item's marker holds), the ssh provider's
    /// lost lifecycle reply, which may follow its act, and an unusable
    /// answer line are another failure, so a relaunch reads none of them as
    /// leaving its sandbox as it stood.
    #[test]
    fn a_create_names_no_other_holder_only_on_a_refusal_other_than_an_owned_item() {
        let dir = tempfile::tempdir().unwrap();
        for (case, body, unclaimed) in [
            (
                "refusal",
                Some("echo 'create-failed item=KEN-1 fix=retry' >&2; exit 1"),
                true,
            ),
            (
                "ssh lock",
                Some("echo 'lane-host-ssh: ownership-busy target=t clone=c exit=75' >&2; exit 75"),
                true,
            ),
            ("never started", None, true),
            (
                "another item's clone",
                Some("echo 'lane-host-ssh: remote-failed target=t exit=75' >&2; exit 75"),
                false,
            ),
            (
                "lost lifecycle reply",
                Some(
                    "echo 'lane-host-ssh: ownership-channel-failed target=t clone=c fix=retry once SSH to the target holds the connection' >&2; exit 255",
                ),
                false,
            ),
            ("unusable line", Some("printf 'path=/w\\n'"), false),
        ] {
            let path = dir.path().join(case.replace(' ', "-"));
            if let Some(body) = body {
                crate::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
            }
            let failed = create(
                dir.path(),
                path.to_str().unwrap(),
                "KEN-1",
                "o/r",
                "claude",
                "/account",
                CreateOptions {
                    relaunch: true,
                    admission: false,
                },
            )
            .expect_err(case);
            assert_eq!(
                matches!(failed, CreateFailed::Unclaimed(_)),
                unclaimed,
                "{case}: {failed:?}"
            );
        }
    }

    /// A close verb that printed no reply: its usage refusal (2) or a
    /// failure before it acted (1) closed nothing and is failed with the
    /// status and its first line; a panic's 101 or a signal may follow its
    /// act and is unanswered, so its marker stands.
    #[test]
    fn a_confirmed_close_reports_a_copy_failure_in_its_detail() {
        let copy = serde_json::json!({"cause": "archive-read exit=1", "retry": "orch-runtime private copy --item KEN-1"});
        let closed = closed_of(&serde_json::json!({
            "ok": true, "result": {"item": "KEN-1", "word": "closed", "observation": {
                "host_close": "kept=none", "preserve_copy": copy
            }}
        }));
        let mut out = Produced::default();
        say_closed("KEN-1", &closed, &mut out);
        assert_eq!(
            out.events,
            [
                Event::LaneClosed {
                    item: "KEN-1".into()
                },
                Event::Tail(format!("kept=none preserve-copy-failed item=KEN-1 {copy}")),
            ]
        );
    }

    #[test]
    fn a_close_that_printed_no_reply_is_failed_on_one_or_two_and_unanswered_otherwise() {
        use std::os::unix::process::ExitStatusExt;
        let end = |raw: i32, stderr: &str| {
            ended(&std::process::Output {
                status: std::process::ExitStatus::from_raw(raw),
                stdout: Vec::new(),
                stderr: stderr.as_bytes().to_vec(),
            })
        };
        let cases = [
            (
                1 << 8,
                "\nrefused before acting\n",
                Closed::Failed {
                    cause: "exit=1 refused before acting".to_owned(),
                },
            ),
            (
                2 << 8,
                "error: unexpected argument\n",
                Closed::Failed {
                    cause: "exit=2 error: unexpected argument".to_owned(),
                },
            ),
            (
                101 << 8,
                "thread 'main' panicked\n",
                Closed::Unanswered {
                    cause: "exit status: 101 thread 'main' panicked".to_owned(),
                },
            ),
            (
                9,
                "",
                Closed::Unanswered {
                    cause: "signal: 9 (SIGKILL) stderr=empty".to_owned(),
                },
            ),
        ];
        for (raw, stderr, closed) in cases {
            assert_eq!(end(raw, stderr), closed, "{raw}");
        }
    }

    #[test]
    fn status_activity_is_advisory_and_legacy_status_stays_exact() {
        for (answer, negotiated, expected) in [
            ("running", false, Some((HostStatus::Running, None))),
            (
                "running\nlast_activity=42",
                true,
                Some((HostStatus::Running, Some(42))),
            ),
            ("running\nlast_activity=42", false, None),
            ("running", true, Some((HostStatus::Running, None))),
            (
                "running\nlast_activity=unknown",
                true,
                Some((HostStatus::Running, None)),
            ),
            (
                "running\nlast_activity=-1",
                true,
                Some((HostStatus::Running, None)),
            ),
            ("exited", true, Some((HostStatus::Exited, None))),
            ("invalid\nlast_activity=42", true, None),
        ] {
            assert_eq!(decode_status(answer, negotiated), expected, "{answer}");
        }
    }

    /// The capability line read whole: every key once, each value in its
    /// set; a line short of any key (`pane` among them), with a key outside
    /// the sets, a key twice, a value outside its key's set or a second
    /// line is refused by the key it fails on.
    #[test]
    fn the_capability_line_is_read_whole() {
        const SSH: &str = "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local";
        assert_eq!(
            Capabilities::parse(&format!("{SSH}\n")),
            Ok(Capabilities {
                kind: "ssh",
                files: Files::Verb,
                status: Status::Verb,
                pane: PaneKind::Local,
                launch: Some(Launch::Ssh),
                stop: Some(StopKind::Verb),
                park: ParkKind::None,
                pool: CreditPool::Plan,
                validate: UnitKind::None,
                session_rows: false,
                worktree_status: false,
                status_activity: false,
                preserve_branch: false,
                preserve_file: false,
                admission: false,
            })
        );
        assert_eq!(
            Capabilities::parse(&format!("{SSH}\tvalidate=verb")).map(|c| c.validate),
            Ok(UnitKind::Verb)
        );
        assert!(
            Capabilities::parse(&format!("{SSH}\tpreserve-file=verb"))
                .unwrap()
                .preserve_file
        );
        let refused = |line: String| Capabilities::parse(&line).unwrap_err();
        for (line, key) in [
            (
                SSH.replace("\tpane=local", ""),
                "capability-invalid key=pane value=",
            ),
            (
                SSH.replace("pool=plan", "pool=free"),
                "capability-invalid key=pool value=free",
            ),
            (
                format!("{SSH}\tcolour=red"),
                "capability-invalid key=colour value=red",
            ),
            (
                format!("{SSH}\tkind=ssh"),
                "capability-invalid key=kind value=ssh",
            ),
            (
                format!("{SSH}\tvalidate=none"),
                "capability-invalid key=validate value=none",
            ),
            (
                format!("{SSH}\tvalidate=verb\tvalidate=verb"),
                "capability-invalid key=validate value=verb",
            ),
            (
                format!("{SSH}\nkind=ssh"),
                "capability-invalid key=line value=lines",
            ),
            (String::new(), "capability-invalid key= value="),
        ] {
            assert_eq!(refused(line.clone()), key, "{line:?}");
        }
    }

    /// The stamps a record carries, with and without a fractional second.
    #[test]
    fn a_stamp_reads_with_or_without_a_fractional_second() {
        assert_eq!(epoch_of("2027-01-15T04:29:59Z"), Some(1_799_987_399));
        assert_eq!(epoch_of("2027-01-15T04:29:59.123Z"), Some(1_799_987_399));
        assert_eq!(epoch_of("2027-01-15T04:29:59.Z"), None);
        assert_eq!(epoch_of("yesterday"), None);
    }
}
