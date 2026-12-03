//! The runner's claim on one fleet state: `oversee-watch.pid` beside the
//! state file, naming the runner's identity, its pid and its process start,
//! the state file it holds, its pane, origin, script and working directory.
//! A second runner reads the claim's identity three-valued: live refuses
//! `watch-running`, gone (a dead pid, or its pid reused under another
//! start) is taken over, unreadable is refused and never taken. A record
//! naming a pid with no start names no identity and is read by its pid
//! alone: a pid no process holds reads gone and is taken over with
//! `start=none`; a running pid reads unreadable (`start-missing`) and is
//! never taken or signalled.
//!
//! One reader answers whether a record names an identity, [`Claim::names`]:
//! the pid and the start, both.
//!
//! The record is published by linking a whole, synced, pid-named temporary
//! onto the record's path, which fails where a record already stands, so of
//! two starts that both read the path free exactly one claims. A runner
//! re-reads the record every slice and ends `watch-claim-moved` when it no
//! longer names it, without touching what stands.
//!
//! A stop is a request file beside the claim naming the identity to stop;
//! the runner reads it between duties and ends, releasing the claim. A
//! terminal signal ends the process at its default disposition and leaves
//! the claim, which the next runner reads gone and takes over, unless a
//! stop finds it gone first and removes it.
//!
//! A live claim is followed by its controller's waiter, `follow.sh` on the
//! watch's log in a `tmp/waiter.*` directory of the claim's working
//! directory: [`waiter`] names it and [`running`] reads whether one runs,
//! for the turn end and the wake duty alike.
//!
//! Beside the claim, the runner that holds it records the flags it was
//! started with ([`StartFlags`]), so a start from that record (`watch start
//! --foreground`, what a service manager restarts) runs with the same
//! merge discovery floor and repositories. The record outlives the claim: a stop
//! releases the claim and leaves the flags for the next start.

use agent_runtime::record::FLEET_FILE_NAME;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::process::{self, CommandLine, Identity};
use agent_runtime::reading::Reading;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Result, WatchError};
use agent_runtime::clock::Clock;

/// The claim record.
pub const PID_FILE: &str = "oversee-watch.pid";
/// The event log the controller session follows.
pub const LOG_FILE: &str = "oversee-watch.log";
/// The typed baseline record.
pub const BASELINE_FILE: &str = "oversee-watch.baseline.json";
/// The stop request a `watch stop` writes and the runner reads.
pub const STOP_FILE: &str = "oversee-watch.stop";
/// The flags the claimed runner was started with.
pub const FLAGS_FILE: &str = "oversee-watch.flags";
/// What [`read_live`] answers for a record with no start whose pid runs.
pub const START_MISSING: &str = "start-missing";

/// How long a stop waits for the claimed runner to release its claim: the
/// runner reads the request between duties, so a duty in flight is waited
/// out.
pub const STOP_BOUND: Duration = Duration::from_secs(60);
/// How often the stop re-reads the claim within its bound.
const STOP_POLL: Duration = Duration::from_millis(100);

/// The record files beside the fleet state: the directory canonical, so two
/// spellings of one state file name one record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub dir: PathBuf,
    /// The fleet state as the record's `state=` names it.
    pub state: PathBuf,
    pub pid: PathBuf,
    pub log: PathBuf,
    pub baseline: PathBuf,
    pub stop: PathBuf,
    pub flags: PathBuf,
}

impl Paths {
    /// The record paths for the fleet state at `state`.
    pub fn of(state: &Path) -> Result<Paths> {
        let dir = state.parent().unwrap_or(Path::new("."));
        let dir = std::fs::canonicalize(dir).map_err(|e| WatchError::Record {
            path: dir.to_path_buf(),
            op: "resolve",
            cause: e.to_string(),
        })?;
        let name = state
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(FLEET_FILE_NAME));
        Ok(Paths {
            state: dir.join(name),
            pid: dir.join(PID_FILE),
            log: dir.join(LOG_FILE),
            baseline: dir.join(BASELINE_FILE),
            stop: dir.join(STOP_FILE),
            flags: dir.join(FLAGS_FILE),
            dir,
        })
    }

    /// The prefix the runner's own files beside the log share: the log's
    /// stem and a `.`.
    pub fn runner_prefix(&self) -> String {
        format!(
            "{}.",
            self.log
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        )
    }
}

/// The claim as recorded: the runner's identity and what it recorded of
/// itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Claim {
    pub pid: u32,
    /// `None` on a record that carries no `start=` line.
    pub start: Option<String>,
    pub state: String,
    pub pane: String,
    pub origin: String,
    pub script: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<Cleanup>,
}

/// The overseer mailbox and the compaction program named by this watch's launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleanup {
    pub mail_root: String,
    pub mail_program: String,
}

impl Claim {
    /// Whether the record names `identity`: its pid and its start. A record
    /// with no start names no identity.
    pub fn names(&self, identity: &Identity) -> bool {
        self.pid == identity.pid && self.start.as_deref() == Some(identity.start.as_str())
    }
}

fn record_error(path: &Path, op: &'static str, e: std::io::Error) -> WatchError {
    WatchError::Record {
        path: path.to_path_buf(),
        op,
        cause: e.to_string(),
    }
}

/// The claim `paths.pid` holds; `None` where no record stands or the record
/// names another state file or no pid, as `watch_pid_live` reads those. A
/// record of this state naming a pid with no start is a claim with no
/// start, never read as free: [`read_live`] reads it by its pid.
pub fn read(paths: &Paths) -> Result<Option<Claim>> {
    read_record(paths, None)
}

/// The cleanup reader can run a program from a claim only if the opened
/// record belongs to its own user.
pub(crate) fn read_for_cleanup(paths: &Paths, uid: u32) -> Result<Option<Claim>> {
    read_record(paths, Some(uid))
}

fn read_record(paths: &Paths, cleanup_owner: Option<u32>) -> Result<Option<Claim>> {
    let text = match cleanup_owner.map_or_else(
        || std::fs::read_to_string(&paths.pid),
        |owner| cleanup_text(&paths.pid, owner),
    ) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(record_error(&paths.pid, "read", e).into()),
    };
    let mut claim = Claim {
        pid: 0,
        start: None,
        state: String::new(),
        pane: String::new(),
        origin: String::new(),
        script: String::new(),
        cwd: String::new(),
        cleanup: None,
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "pid" => claim.pid = value.parse().unwrap_or(0),
            "start" => claim.start = Some(value.to_owned()),
            "state" => claim.state = value.to_owned(),
            "pane" => claim.pane = value.to_owned(),
            "origin" => claim.origin = value.to_owned(),
            "script" => claim.script = value.to_owned(),
            "cwd" => claim.cwd = value.to_owned(),
            "cleanup" => claim.cleanup = serde_json::from_str(value).ok(),
            _ => {}
        }
    }
    if claim.pid == 0 || claim.state != paths.state.display().to_string() {
        return Ok(None);
    }
    Ok(Some(claim))
}

fn cleanup_text(path: &Path, uid: u32) -> std::io::Result<String> {
    let expected = std::fs::symlink_metadata(path)?;
    let refused = || {
        std::io::Error::new(
            ErrorKind::PermissionDenied,
            "watch claim ownership changed or untrusted",
        )
    };
    let trusted =
        |meta: &std::fs::Metadata| meta.is_file() && meta.uid() == uid && meta.mode() & 0o022 == 0;
    if !trusted(&expected) {
        return Err(refused());
    }
    let mut file = std::fs::File::open(path)?;
    let opened = file.metadata()?;
    if !trusted(&opened) || opened.dev() != expected.dev() || opened.ino() != expected.ino() {
        return Err(refused());
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// Whether the record at `paths.pid` still names `identity`: the runner's
/// own re-read each slice. An absent record names no one.
pub fn names_runner(paths: &Paths, identity: &Identity) -> Result<bool> {
    Ok(read(paths)?.is_some_and(|c| c.names(identity)))
}

/// Whether the claim's process still runs, by its recorded identity: live
/// under the same start, gone where the pid is dead or reused under
/// another start, unreadable where the process table cannot be read. A
/// claim with no start is read by its pid alone: gone where no process
/// holds it, else unreadable (`start-missing`), since a running pid with no
/// start to match is no identity to refuse or stop by.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim's one identity read: the runner it refuses or takes over by"
)]
pub fn read_live(claim: &Claim) -> Reading<Identity> {
    let Some(start) = &claim.start else {
        return match process::identity(claim.pid) {
            Reading::Live(_) => Reading::Unreadable {
                cause: START_MISSING,
            },
            Reading::Gone => Reading::Gone,
            Reading::Unreadable { cause } => Reading::Unreadable { cause },
        };
    };
    process::still_runs(&Identity {
        pid: claim.pid,
        start: start.clone(),
    })
}

/// What the runner records of itself.
pub struct Record<'a> {
    pub identity: &'a Identity,
    pub pane: &'a str,
    pub origin: &'a str,
    pub script: &'a str,
    pub cwd: &'a str,
    pub cleanup: Option<&'a Cleanup>,
}

/// How a write of the claim ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The record now names this runner.
    Claimed,
    /// A record already stood when the link was tried: another start
    /// claimed first. Nothing of this runner's is left on disk.
    Held,
}

/// Write the claim as this runner: the record whole in a pid-named
/// temporary, synced, then linked onto the record's path, which fails where
/// one stands, so two starts cannot both claim.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim's one writer: the record beside the fleet state, linked into place exclusively"
)]
pub fn write(paths: &Paths, record: &Record) -> Result<Written> {
    let tmp = temporary(paths, record);
    let link = || -> std::io::Result<Written> {
        whole(&tmp, text(paths, record).as_bytes())?;
        let linked = std::fs::hard_link(&tmp, &paths.pid);
        std::fs::remove_file(&tmp)?;
        match linked {
            Ok(()) => Ok(Written::Claimed),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(Written::Held),
            Err(e) => Err(e),
        }
    };
    let written = link().map_err(|e| record_error(&paths.pid, "write", e))?;
    Ok(written)
}

/// Write the claim this runner already holds over itself, renamed onto the
/// record's path whole: a watch that replaced its program in place keeps its
/// identity and records the program it now runs. The caller has read the
/// standing record naming `record.identity`; no other start takes a live
/// claim, so nothing but this runner writes the path meanwhile.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim's one writer: the runner's own record, rewritten whole by the identity it names"
)]
pub fn rewrite(paths: &Paths, record: &Record) -> Result<()> {
    let tmp = temporary(paths, record);
    whole(&tmp, text(paths, record).as_bytes())
        .and_then(|()| std::fs::rename(&tmp, &paths.pid))
        .map_err(|e| record_error(&paths.pid, "write", e).into())
}

/// The record's lines for `record` over `paths`' state file.
fn text(paths: &Paths, record: &Record) -> String {
    let mut text = format!(
        "pid={}\nstate={}\npane={}\norigin={}\nscript={}\ncwd={}\nstart={}\n",
        record.identity.pid,
        paths.state.display(),
        record.pane,
        record.origin,
        record.script,
        record.cwd,
        record.identity.start
    );
    if let Some(cleanup) = record.cleanup {
        let value = serde_json::to_string(cleanup).expect("serializable cleanup record");
        text.push_str("cleanup=");
        text.push_str(&value);
        text.push('\n');
    }
    text
}

/// The pid-named temporary a record is written whole in before it lands.
fn temporary(paths: &Paths, record: &Record) -> PathBuf {
    paths
        .pid
        .with_extension(format!("{}.tmp", record.identity.pid))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the claim's writers' one temporary, written whole and synced before it is linked or renamed into place"
)]
fn whole(tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(tmp)?;
    file.write_all(bytes)?;
    file.sync_data()
}

/// The `watch run` flags a start from the record repeats. `--fresh` is not
/// among them, since only a fleet's first start empties the log, and the
/// mailbox and server flags are not either, since each start names its own
/// reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartFlags {
    pub interval: u64,
    pub max_loops: u32,
    pub since: Option<String>,
    pub repos: Vec<String>,
}

/// Record the flags the runner `identity` was started with, replacing any
/// record an earlier runner left: written whole in a pid-named temporary,
/// then renamed into place. Only a runner that holds the claim writes it,
/// so a refused start never changes it.
#[allow(
    clippy::disallowed_methods,
    reason = "the start flags' one writer: the claimed runner's record beside its claim, renamed into place whole"
)]
pub fn record_flags(paths: &Paths, identity: &Identity, flags: &StartFlags) -> Result<()> {
    let tmp = paths.dir.join(format!("{FLAGS_FILE}.{}.tmp", identity.pid));
    let bytes = serde_json::to_vec(flags).map_err(|e| WatchError::Record {
        path: paths.flags.clone(),
        op: "write",
        cause: e.to_string(),
    })?;
    whole(&tmp, &bytes)
        .and_then(|()| std::fs::rename(&tmp, &paths.flags))
        .map_err(|e| record_error(&paths.flags, "write", e).into())
}

/// The flags recorded beside the claim; `None` where no runner has
/// recorded any. A record that cannot be read or parsed is the error, never
/// an absent record.
pub fn read_flags(paths: &Paths) -> Result<Option<StartFlags>> {
    let bytes = match std::fs::read(&paths.flags) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(record_error(&paths.flags, "read", e).into()),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        WatchError::Record {
            path: paths.flags.clone(),
            op: "parse",
            cause: e.to_string(),
        }
        .into()
    })
}

/// Remove a record read gone, so the taker's link can land. A record that
/// is already gone is nothing to remove.
#[allow(
    clippy::disallowed_methods,
    reason = "the takeover's removal of a record whose identity read gone, before the taker's claim is linked"
)]
pub fn remove_gone(paths: &Paths) -> Result<()> {
    match std::fs::remove_file(&paths.pid) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(record_error(&paths.pid, "remove", e).into()),
    }
}

/// Remove the claim where it still names `identity` (`watch_pid_release`),
/// so a runner already replaced never removes its successor's.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim's release: the runner removes the record it wrote"
)]
pub fn release(paths: &Paths, identity: &Identity) -> Result<()> {
    if names_runner(paths, identity)?
        && let Err(e) = std::fs::remove_file(&paths.pid)
    {
        return Err(record_error(&paths.pid, "remove", e).into());
    }
    Ok(())
}

/// Ask the runner `identity` to stop: the request names it, so a request
/// left for a runner that is gone never stops the one that took over.
#[allow(
    clippy::disallowed_methods,
    reason = "the stop request's one writer, beside the claim it names"
)]
pub fn request_stop(paths: &Paths, identity: &Identity) -> Result<()> {
    let text = format!("pid={}\nstart={}\n", identity.pid, identity.start);
    std::fs::write(&paths.stop, text).map_err(|e| record_error(&paths.stop, "write", e).into())
}

/// Whether a stop request naming `identity` stands.
pub fn stop_requested(paths: &Paths, identity: &Identity) -> Result<bool> {
    let text = match std::fs::read_to_string(&paths.stop) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(record_error(&paths.stop, "read", e).into()),
    };
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
    };
    Ok(field("pid") == Some(identity.pid.to_string().as_str())
        && field("start") == Some(identity.start.as_str()))
}

/// Remove a stop request, served or stale.
#[allow(
    clippy::disallowed_methods,
    reason = "the stop request's removal by the runner it was for, or by the claim that supersedes it"
)]
pub fn clear_stop(paths: &Paths) -> Result<()> {
    match std::fs::remove_file(&paths.stop) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(record_error(&paths.stop, "remove", e).into()),
    }
}

/// How a stop ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "claim", rename_all = "kebab-case")]
pub enum Stopped {
    /// The claimed runner released its claim within the bound.
    Released { pid: u32, start: String },
    /// The claim read gone, and its record and any stop request were
    /// removed, so no start reads it as a watch to bring back.
    Removed { pid: u32, start: Option<String> },
    /// No claim stood to stop or remove: no record, or a gone record that a
    /// new runner replaced before its removal.
    None,
}

/// Stop the runner that holds the claim, where one does: write the request
/// and wait, on `clock`, until the claim no longer names that identity or
/// the bound passes (`watch_stop`). A claim whose identity reads gone is
/// removed with any stop request; no record is nothing to stop; one that
/// reads unreadable is refused, never signalled.
#[allow(
    clippy::disallowed_methods,
    reason = "the stop's wait on the one injected clock for the claim's release"
)]
pub fn stop(paths: &Paths, clock: &dyn Clock) -> Result<Stopped> {
    let Some(claim) = read(paths)? else {
        return Ok(Stopped::None);
    };
    let identity = match read_live(&claim) {
        Reading::Live(identity) => identity,
        Reading::Gone if remove_dead(paths, &claim)? => {
            return Ok(Stopped::Removed {
                pid: claim.pid,
                start: claim.start,
            });
        }
        Reading::Gone => return Ok(Stopped::None),
        Reading::Unreadable { cause } => {
            return Err(WatchError::ClaimUnreadable {
                path: paths.pid.clone(),
                pid: claim.pid,
                cause: cause.to_owned(),
            }
            .into());
        }
    };
    request_stop(paths, &identity)?;
    let deadline = clock.now() + STOP_BOUND;
    loop {
        if !names_runner(paths, &identity)? {
            return Ok(Stopped::Released {
                pid: identity.pid,
                start: identity.start,
            });
        }
        if clock.now() >= deadline {
            return Err(WatchError::StopTimeout {
                pid: identity.pid,
                start: identity.start,
            }
            .into());
        }
        clock.sleep(STOP_POLL);
    }
}

/// Remove the record `dead` was read from, and any stop request, where the
/// record still names the same pid and start, as [`release`] checks, so a
/// claim a new runner linked since the read is kept. Answers whether it
/// removed the record.
pub fn remove_dead(paths: &Paths, dead: &Claim) -> Result<bool> {
    let same = read(paths)?.is_some_and(|c| c.pid == dead.pid && c.start == dead.start);
    if same {
        remove_gone(paths)?;
        clear_stop(paths)?;
    }
    Ok(same)
}

/// The waiter a live claim's controller runs on the watch's log.
const FOLLOW: &str = "sh \"[RUN_DIR]/follow.sh\" \"[RUN_DIR]/watch.log\" [NEXT_LINE]";

/// A live claim's follow: the waiter processes `pattern` matches, `None`
/// where none can be named, and the command that starts one.
pub(crate) struct Follow {
    pub(crate) pattern: Option<Regex>,
    pub(crate) start: String,
    log: PathBuf,
}

pub(crate) enum SinglePass {
    Running(u64),
    Unarmed(SinglePassMiss),
}

// Order follows the match checks. When no pass matches, report the process
// that got furthest through them, irrespective of process table order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SinglePassMiss {
    NoWaiterPattern,
    NoWaiterArgv,
    ScriptPath,
    Shell,
    Cursor,
    LogIdentity,
    RecipeMismatch,
}

impl SinglePassMiss {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::NoWaiterPattern => "no-waiter-pattern",
            Self::NoWaiterArgv => "no-waiter-argv",
            Self::ScriptPath => "script-path",
            Self::Shell => "shell",
            Self::Cursor => "cursor",
            Self::LogIdentity => "log-identity",
            Self::RecipeMismatch => "recipe-mismatch",
        }
    }
}

impl Follow {
    pub(crate) fn linked_start(&self) -> String {
        linked_start(&self.log)
    }

    /// Copilot needs the documented pass on this log, not just a shell
    /// following a log under the same working directory.
    pub(crate) fn running_single_pass(
        &self,
        body: &str,
    ) -> std::result::Result<SinglePass, String> {
        // The detached duty has no hook session tree. Its host-wide
        // inventory contributes readable argv, and the strict matcher
        // still reports an unreadable file for a matching candidate.
        let own = std::process::id();
        let lines = process::command_lines().map_err(|error| error.cause.to_owned())?;
        let candidates = lines.into_iter().filter_map(|(pid, words)| {
            (pid != own).then_some((pid, CommandLine::Arguments(words)))
        });
        self.single_pass_in(body, candidates)
    }

    pub(crate) fn single_pass_in(
        &self,
        body: &str,
        lines: impl IntoIterator<Item = (u32, CommandLine)>,
    ) -> std::result::Result<SinglePass, String> {
        let Some(pattern) = &self.pattern else {
            return Ok(SinglePass::Unarmed(SinglePassMiss::NoWaiterPattern));
        };
        let mut best_miss = SinglePassMiss::NoWaiterArgv;
        let running = scan_waiters(lines, |line| {
            match single_pass_start(pattern, &self.log, body, line) {
                Ok(start) => Ok(Some(start)),
                Err(CandidateError::Miss(miss)) => {
                    best_miss = best_miss.max(miss);
                    Ok(None)
                }
                Err(CandidateError::Unreadable(cause)) => Err(cause),
            }
        })?;
        Ok(running.map_or(SinglePass::Unarmed(best_miss), SinglePass::Running))
    }
}

/// One readable match establishes a wake. The check needs a whole reading
/// before it can say no eligible waiter runs.
fn scan_waiters(
    lines: impl IntoIterator<Item = (u32, CommandLine)>,
    mut inspect: impl FnMut(&str) -> std::result::Result<Option<u64>, String>,
) -> std::result::Result<Option<u64>, String> {
    let mut unreadable = None;
    let mut running: Option<u64> = None;
    for (pid, line) in lines {
        let observed = match line {
            CommandLine::Arguments(words) => inspect(&words.join(" ")),
            CommandLine::Empty => Err(format!("process {pid} has no readable arguments")),
            CommandLine::Unreadable(error) => Err(format!("read process {pid} arguments: {error}")),
        };
        match observed {
            Ok(Some(start)) => {
                running = Some(running.map_or(start, |previous| previous.min(start)))
            }
            Ok(None) => {}
            Err(cause) => {
                unreadable.get_or_insert(cause);
            }
        }
    }
    match (running, unreadable) {
        (None, Some(cause)) => Err(cause),
        (observed, _) => Ok(observed),
    }
}

fn linked_start(log: &Path) -> String {
    format!(
        "Link [RUN_DIR]/watch.log to {}, then {FOLLOW}",
        log.display()
    )
}

pub(crate) fn single_pass_recipe_path(project: &Path) -> PathBuf {
    super::overseer::scripts_dir(project)
        .with_file_name("references")
        .join("watch-delivery.md")
}

pub(crate) fn single_pass_recipe(path: &Path) -> agent_runtime::Result<String> {
    // A guide-only refresh does not change the watch's cached executable.
    let guide = std::fs::read_to_string(path)
        .map_err(|e| agent_runtime::Error::io("read", path, e))?
        .replace("\r\n", "\n");
    let section = guide
        .split_once("\n## Single passes\n")
        .and_then(|(_, rest)| rest.split("\n## ").next());
    section
        .and_then(|section| section.split_once("\n```sh\n"))
        .and_then(|(_, fenced)| fenced.split_once("\n```\n"))
        .map(|(body, _)| body.to_owned())
        .ok_or_else(|| {
            agent_runtime::Error::io(
                "parse",
                path,
                std::io::Error::new(ErrorKind::InvalidData, "no shell recipe in § Single passes"),
            )
        })
}

enum CandidateError {
    Miss(SinglePassMiss),
    Unreadable(String),
}

impl From<SinglePassMiss> for CandidateError {
    fn from(miss: SinglePassMiss) -> Self {
        Self::Miss(miss)
    }
}

fn single_pass_start(
    pattern: &Regex,
    claimed_log: &Path,
    body: &str,
    line: &str,
) -> std::result::Result<u64, CandidateError> {
    use SinglePassMiss::*;

    let (shell, args) = line.split_once(' ').ok_or(NoWaiterArgv)?;
    let log = pattern
        .find(args)
        .and_then(|matched| matched.as_str().strip_prefix("follow.sh "))
        .ok_or(NoWaiterArgv)?
        .trim_end();
    let script = Path::new(log).with_file_name("follow.sh");
    let script_arg = script.to_str().ok_or(ScriptPath)?;
    let args = args
        .strip_prefix(script_arg)
        .and_then(|rest| rest.strip_prefix(' '))
        .ok_or(ScriptPath)?;
    if Path::new(shell).file_name().and_then(|name| name.to_str()) != Some("sh") {
        return Err(Shell.into());
    }
    let cursor = args
        .strip_prefix(log)
        .and_then(|rest| rest.strip_prefix(' '))
        .and_then(|word| word.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or(Cursor)?;
    let identity = |path: &Path| {
        file_identity(path).map_err(|error| {
            CandidateError::Unreadable(format!("read {}: {error}", path.display()))
        })
    };
    if identity(Path::new(log))? != identity(claimed_log)? {
        return Err(LogIdentity.into());
    }
    // The optional final newline is the only permitted difference from the
    // published script. Read one extra byte to detect longer replacements.
    let limit = body.len() as u64 + 2;
    let unreadable = |error: std::io::Error| {
        CandidateError::Unreadable(format!("read {}: {error}", script.display()))
    };
    let meta = std::fs::metadata(&script).map_err(unreadable)?;
    if !meta.is_file() {
        return Err(CandidateError::Unreadable(format!(
            "read {}: script is not a regular file",
            script.display()
        )));
    }
    if meta.len() >= limit {
        return Err(RecipeMismatch.into());
    }
    let mut actual = Vec::new();
    std::fs::File::open(&script)
        .map_err(unreadable)?
        .take(limit)
        .read_to_end(&mut actual)
        .map_err(unreadable)?;
    if actual.strip_suffix(b"\n").unwrap_or(&actual) != body.as_bytes() {
        return Err(RecipeMismatch.into());
    }
    Ok(cursor)
}

fn file_identity(path: &Path) -> std::io::Result<(u64, u64)> {
    std::fs::metadata(path).map(|meta| (meta.dev(), meta.ino()))
}

/// The waiter of a live claim working in `cwd`: `follow.sh` on the
/// `watch.log` of any of its waiter directories; a watch a succession
/// restarted is followed only through a waiter whose log is the watch's
/// own `log`, linked there first.
pub(crate) fn waiter(cwd: &Path, origin: &str, log: &Path) -> Follow {
    if origin != "succession" {
        return pass_waiter(cwd, origin, log);
    }
    let alternatives: Vec<String> = std::fs::read_dir(cwd.join("tmp"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("waiter."))
        .map(|entry| entry.path())
        .filter(|dir| same_file(&dir.join("watch.log"), log))
        .map(|dir| {
            format!(
                "follow[.]sh {}/watch[.]log([[:space:]]|$)",
                regex::escape(&dir.display().to_string())
            )
        })
        .collect();
    let pattern = (!alternatives.is_empty())
        .then(|| Regex::new(&alternatives.join("|")).ok())
        .flatten();
    Follow {
        pattern,
        start: linked_start(log),
        log: log.to_path_buf(),
    }
}

/// The waiter pattern before resolving its log link. The strict Copilot
/// matcher resolves each candidate's link and can report a failed read.
pub(crate) fn pass_waiter(cwd: &Path, origin: &str, log: &Path) -> Follow {
    let pattern = format!(
        "follow[.]sh {}/tmp/waiter[.][^/]*/watch[.]log",
        regex::escape(&cwd.display().to_string())
    );
    Follow {
        pattern: Regex::new(&pattern).ok(),
        start: if origin == "succession" {
            linked_start(log)
        } else {
            FOLLOW.to_owned()
        },
        log: log.to_path_buf(),
    }
}

/// Whether `a` and `b` name one file, links followed.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    file_identity(a).is_ok_and(|a| file_identity(b).is_ok_and(|b| a == b))
}

/// The start line of the waiter a process other than this one runs, by a
/// command line `pattern` matches (the line's words joined by spaces): the
/// number after the match, the follow's first unhandled line, the least
/// where several run; `None` where none runs; a table that cannot be read
/// is the cause. A follow given no number hands the session no line, so it
/// says nothing of what was consumed and reads as line 1.
pub(crate) fn running(pattern: &Regex) -> std::result::Result<Option<u64>, String> {
    running_matching(|line| matched_start(pattern, line))
}

pub(crate) fn running_in(
    pattern: &Regex,
    lines: impl IntoIterator<Item = (u32, CommandLine)>,
) -> std::result::Result<Option<u64>, String> {
    scan_waiters(lines, |line| Ok(matched_start(pattern, line)))
}

fn matched_start(pattern: &Regex, line: &str) -> Option<u64> {
    let matched = pattern.find(line)?;
    let start = line[matched.end()..]
        .split_whitespace()
        .next()
        .and_then(|word| word.parse().ok());
    Some(start.unwrap_or(1))
}

fn running_matching(
    mut start: impl FnMut(&str) -> Option<u64>,
) -> std::result::Result<Option<u64>, String> {
    let own = std::process::id();
    let lines = process::command_lines().map_err(|e| e.cause.to_owned())?;
    Ok(lines
        .iter()
        .filter(|(pid, _)| *pid != own)
        .filter_map(|(_, words)| start(&words.join(" ")))
        .min())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_waiter_requires_readable_candidate_arguments() {
        let pattern = Regex::new("[f]leet-ops/scripts/vm-wake").unwrap();
        let unreadable = || {
            (
                7,
                CommandLine::Unreadable(std::io::Error::from(ErrorKind::PermissionDenied)),
            )
        };
        let unrelated = || (8, CommandLine::Arguments(vec!["sleep".to_owned()]));
        let waiter = || {
            (
                9,
                CommandLine::Arguments(vec![
                    "bash".to_owned(),
                    "skills/fleet-ops/scripts/vm-wake".to_owned(),
                ]),
            )
        };
        assert_eq!(running_in(&pattern, [unrelated()]), Ok(None));
        assert!(running_in(&pattern, [unreadable(), unrelated()]).is_err());
        assert!(running_in(&pattern, [(7, CommandLine::Empty)]).is_err());
        assert_eq!(running_in(&pattern, [unreadable(), waiter()]), Ok(Some(1)));
    }

    /// The record is read whole: a record naming another state file or no
    /// pid is no claim, and a record of this state naming a pid with no
    /// start is a claim with no start, never read as free.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the row writes the record file it reads"
    )]
    fn a_claim_is_read_whole_and_a_record_without_a_start_is_a_claim_with_none() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::of(&dir.path().join(FLEET_FILE_NAME)).unwrap();
        assert_eq!(read(&paths).unwrap(), None, "no record");
        let state = paths.state.display().to_string();
        std::fs::write(
            &paths.pid,
            format!(
                "pid=4242\nstate={state}\npane=%3\norigin=hand\nscript=/w\ncwd=/c\nstart=ticks:9\n"
            ),
        )
        .unwrap();
        let claim = read(&paths).unwrap().expect("a claim");
        assert_eq!(
            (claim.pid, claim.start.as_deref(), claim.pane.as_str()),
            (4242, Some("ticks:9"), "%3")
        );
        std::fs::write(
            &paths.pid,
            "pid=4242\nstate=/elsewhere/x.json\nstart=ticks:9\n",
        )
        .unwrap();
        assert_eq!(read(&paths).unwrap(), None, "another state file");
        std::fs::write(&paths.pid, format!("state={state}\nstart=ticks:9\n")).unwrap();
        assert_eq!(read(&paths).unwrap(), None, "no pid");
        std::fs::write(
            &paths.pid,
            format!("pid=4242\nstate={state}\npane=%3\norigin=hand\nscript=/w\ncwd=/c\n"),
        )
        .unwrap();
        let startless = read(&paths).unwrap().expect("a claim with no start");
        assert_eq!((startless.pid, startless.start), (4242, None));
    }

    /// A reader by pid alone beside one by pid and start lets a stop read
    /// another runner's claim as released: the one reader takes the pid
    /// and the start, both.
    #[test]
    fn a_record_names_an_identity_by_its_pid_and_start() {
        let claim = |pid: u32, start: Option<&str>| Claim {
            pid,
            start: start.map(str::to_owned),
            state: String::new(),
            pane: String::new(),
            origin: String::new(),
            script: String::new(),
            cwd: String::new(),
            cleanup: None,
        };
        let identity = Identity {
            pid: 7,
            start: "ticks:70".into(),
        };
        let rows = [
            (claim(7, Some("ticks:70")), true, "pid and start equal"),
            (claim(7, Some("ticks:71")), false, "another start"),
            (claim(8, Some("ticks:70")), false, "another pid, same start"),
            (claim(7, None), false, "same pid, no start"),
        ];
        for (record, named, why) in rows {
            assert_eq!(record.names(&identity), named, "{why}");
        }
    }

    /// A stop request is read only by the identity it names: a request a
    /// gone runner was left never stops the runner that took over.
    #[test]
    fn a_stop_request_names_one_identity() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::of(&dir.path().join(FLEET_FILE_NAME)).unwrap();
        let me = Identity {
            pid: 7,
            start: "ticks:7".into(),
        };
        let other = Identity {
            pid: 7,
            start: "ticks:8".into(),
        };
        assert!(!stop_requested(&paths, &me).unwrap());
        request_stop(&paths, &other).unwrap();
        assert!(
            !stop_requested(&paths, &me).unwrap(),
            "same pid, other start"
        );
        assert!(stop_requested(&paths, &other).unwrap());
        clear_stop(&paths).unwrap();
        assert!(!stop_requested(&paths, &other).unwrap());
        clear_stop(&paths).unwrap();
    }
}
