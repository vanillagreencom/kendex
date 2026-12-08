//! A host-local read of every live watch that can compact an overseer mailbox.
//! The process table supplies the candidates, including watches from before
//! claims recorded their cleanup reach. The claim and the bound mailbox
//! program supply the proof for each candidate.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::clock::{Clock, SystemClock};
use agent_runtime::host;
use agent_runtime::process::{self, CommandLine};
use agent_runtime::reading::{Reading, Unreadable};
use serde::Serialize;

use crate::mailbox::{BOUND, Mailbox};
use crate::watch::{claim, mail};

#[derive(Debug, Default)]
pub struct Launch {
    pub state: Option<PathBuf>,
    pub mail_root: Option<PathBuf>,
    pub mail_program: Option<PathBuf>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Retention {
    Proved,
    Unproved,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Inventory {
    Complete,
    Incomplete,
}

#[derive(Debug, Serialize)]
pub struct Proof {
    retention: Retention,
    inventory: Inventory,
    watches: Vec<Watch>,
    causes: Vec<String>,
}

#[derive(Debug, Serialize)]
struct Watch {
    pid: u32,
    start: Option<String>,
    state: Option<PathBuf>,
    mail_program: Option<PathBuf>,
    retention: Retention,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

impl Proof {
    fn incomplete(&mut self, cause: String) {
        self.retention = Retention::Unproved;
        self.inventory = Inventory::Incomplete;
        self.causes.push(cause);
    }
}

/// The build output and the executables placed by `orch-runtime`'s wrapper.
/// The kernel's command name can truncate the cache key.
fn runtime_name(name: &str) -> bool {
    name == "orch-runtime" || name.starts_with("orch-runtime-")
}

fn runtime_argv(words: &[String]) -> bool {
    words
        .first()
        .and_then(|word| Path::new(word).file_name())
        .and_then(|name| name.to_str())
        .is_some_and(runtime_name)
}

enum CommandProblem {
    MissingRow,
    Empty,
    Unreadable(io::Error),
}

/// How long a candidate that reads live with no command line is reread
/// before it counts as unreadable. A process clears its command line when it
/// releases its memory at exit and reads live until the kernel marks it a
/// zombie; the release takes time in proportion to its resident memory, and
/// a loaded host stretches it.
const EXIT_BOUND: Duration = Duration::from_secs(1);
const EXIT_POLL: Duration = Duration::from_millis(10);

fn runtime_pids(rows: Vec<process::Row>) -> BTreeMap<u32, CommandProblem> {
    rows.into_iter()
        .filter(|row| runtime_name(&row.name))
        .map(|row| (row.pid, CommandProblem::MissingRow))
        .collect()
}

struct MailboxDirectory {
    path: PathBuf,
    device: u64,
    inode: u64,
    missing: PathBuf,
}

impl MailboxDirectory {
    fn matches(&self, other: &Self) -> bool {
        // The same path can become a directory between the two reads.
        self.path == other.path
            || (self.device, self.inode, &self.missing)
                == (other.device, other.inode, &other.missing)
    }
}

/// An uncreated mailbox is identified by its existing ancestor and the
/// suffix to be created. A symlink must resolve, including a `tmp` alias.
fn mailbox_dir(root: &Path) -> io::Result<MailboxDirectory> {
    let mut path = root.canonicalize()?;
    let mut info = std::fs::metadata(&path)?;
    let relative = mail::overseer_dir(Path::new(""));
    let mut parts = relative.iter();
    let mut missing = PathBuf::new();
    while let Some(part) = parts.next() {
        if !info.is_dir() {
            break;
        }
        path.push(part);
        info = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_symlink() => {
                path = path.canonicalize()?;
                std::fs::metadata(&path)?
            }
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(part);
                for part in parts {
                    missing.push(part);
                    path.push(part);
                }
                break;
            }
            Err(error) => return Err(error),
        };
    }
    if !info.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "overseer mailbox",
        ));
    }
    Ok(MailboxDirectory {
        path,
        device: info.dev(),
        inode: info.ino(),
        missing,
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the retention proof reads its own effective user before probing any program named by a watch"
)]
fn effective_uid() -> Result<u32, String> {
    let output = host::run_tagged(
        "watch",
        "id",
        Path::new("/usr/bin/id"),
        "effective-user",
        &["-u"],
        BOUND,
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("id {}", output.status));
    }
    host::stdout_text(&output)
        .trim()
        .parse()
        .map_err(|error| format!("id: {error}"))
}

/// `parse_launch` uses the command's own parser. A candidate with old or
/// unreadable arguments still prevents a proof if we cannot place its mailbox.
#[allow(
    clippy::disallowed_methods,
    reason = "the watch inventory reads the host process table and rechecks candidates whose arguments were missing"
)]
pub fn read(root: &Path, parse_launch: impl Fn(&[String]) -> Option<Launch>) -> Proof {
    read_with(
        root,
        parse_launch,
        process::table,
        process::command_line_readings,
        process::identity,
        &SystemClock,
    )
}

fn read_with(
    root: &Path,
    parse_launch: impl Fn(&[String]) -> Option<Launch>,
    read_table: impl FnOnce() -> Result<Vec<process::Row>, Unreadable>,
    read_commands: impl Fn() -> Result<Vec<(u32, CommandLine)>, Unreadable>,
    read_identity: impl Fn(u32) -> Reading<process::Identity>,
    clock: &dyn Clock,
) -> Proof {
    let mut proof = Proof {
        retention: Retention::Proved,
        inventory: Inventory::Complete,
        watches: Vec::new(),
        causes: Vec::new(),
    };
    let requested = match mailbox_dir(root) {
        Ok(path) => path,
        Err(error) => {
            proof.incomplete(format!(
                "mailbox-unreadable root={} cause={error}",
                root.display()
            ));
            return proof;
        }
    };
    let mut runtime_pids = match read_table() {
        Ok(rows) => runtime_pids(rows),
        Err(error) => {
            proof.incomplete(format!("process-table-unreadable cause={}", error.cause));
            return proof;
        }
    };
    let commands = match read_commands() {
        Ok(commands) => commands,
        Err(error) => {
            proof.incomplete(format!("process-commands-unreadable cause={}", error.cause));
            return proof;
        }
    };
    let own = std::process::id();
    let uid = OnceCell::new();
    let read_identity = &read_identity;
    let examine = |proof: &mut Proof, pid: u32, words: &[String]| {
        if !watch_run(words) {
            return;
        }
        // A lossy argument cannot prove the watch reaches a different mailbox.
        let launch = if words.iter().any(|word| word.contains('\u{fffd}')) {
            Some(Launch::default())
        } else {
            parse_launch(words)
        };
        if let Some(launch) = launch {
            inspect(proof, &requested, &uid, read_identity, pid, launch);
        }
    };
    runtime_pids.remove(&own);
    for (pid, command) in commands {
        if pid == own {
            continue;
        }
        let problem = match command {
            CommandLine::Arguments(words) => {
                let listed = runtime_pids.remove(&pid).is_some();
                if listed || runtime_argv(&words) {
                    examine(&mut proof, pid, &words);
                }
                continue;
            }
            CommandLine::Empty => CommandProblem::Empty,
            CommandLine::Unreadable(error) => CommandProblem::Unreadable(error),
        };
        if let Some(pending) = runtime_pids.get_mut(&pid) {
            *pending = problem;
        }
    }
    // Inspect readable launches before rechecking whether any remaining candidate has exited.
    recheck(
        &mut proof,
        runtime_pids,
        read_commands,
        read_identity,
        clock,
        examine,
    );
    proof.watches.sort_by_key(|watch| watch.pid);
    proof
}

/// Rereads each candidate whose command line could not be read until it is
/// gone, its command line reads, or [`EXIT_BOUND`] passes. A zombie reads
/// gone. A candidate still live at the bound, or whose identity cannot be
/// read, leaves the inventory incomplete.
#[allow(
    clippy::disallowed_methods,
    reason = "the retention proof waits on the one injected clock for an exiting candidate to be reaped"
)]
fn recheck(
    proof: &mut Proof,
    mut pending: BTreeMap<u32, CommandProblem>,
    read_commands: impl Fn() -> Result<Vec<(u32, CommandLine)>, Unreadable>,
    read_identity: impl Fn(u32) -> Reading<process::Identity>,
    clock: &dyn Clock,
    examine: impl Fn(&mut Proof, u32, &[String]),
) {
    let deadline = clock.now() + EXIT_BOUND;
    loop {
        let mut live = BTreeMap::new();
        for (pid, problem) in pending {
            match read_identity(pid) {
                Reading::Gone => {}
                Reading::Live(identity) => {
                    live.insert(pid, (problem, identity.start));
                }
                Reading::Unreadable { cause } => incomplete_command(
                    proof,
                    pid,
                    &format!("Unreadable identity-cause={cause}"),
                    problem,
                ),
            }
        }
        if live.is_empty() {
            return;
        }
        if clock.now() >= deadline {
            return still_live(proof, live);
        }
        clock.sleep(EXIT_POLL);
        let commands = match read_commands() {
            Ok(commands) => commands,
            Err(error) => {
                proof.incomplete(format!("process-commands-unreadable cause={}", error.cause));
                return still_live(proof, live);
            }
        };
        pending = live
            .keys()
            .map(|pid| (*pid, CommandProblem::MissingRow))
            .collect();
        for (pid, command) in commands {
            let Some(problem) = pending.get_mut(&pid) else {
                continue;
            };
            match command {
                CommandLine::Arguments(words) => {
                    pending.remove(&pid);
                    examine(proof, pid, &words);
                }
                CommandLine::Empty => *problem = CommandProblem::Empty,
                CommandLine::Unreadable(error) => *problem = CommandProblem::Unreadable(error),
            }
        }
    }
}

fn still_live(proof: &mut Proof, live: BTreeMap<u32, (CommandProblem, String)>) {
    for (pid, (problem, start)) in live {
        incomplete_command(proof, pid, &format!("Live start={start}"), problem);
    }
}

fn incomplete_command(proof: &mut Proof, pid: u32, identity: &str, problem: CommandProblem) {
    let command = match problem {
        CommandProblem::MissingRow => "missing-row".to_owned(),
        CommandProblem::Empty => "empty".to_owned(),
        CommandProblem::Unreadable(error) => format!("io-error command-line-cause={error}"),
    };
    proof.incomplete(format!(
        "watch-command-unreadable pid={pid} command-line={command} identity={identity}"
    ));
}

#[cfg(test)]
#[path = "../../../../tests/rust/watch_retention_inventory.rs"]
mod tests;

fn watch_run(words: &[String]) -> bool {
    words
        .iter()
        .skip(1)
        .skip_while(|word| word.as_str() != "watch")
        .skip(1)
        .any(|word| word == "run")
}

fn inspect(
    proof: &mut Proof,
    requested: &MailboxDirectory,
    uid: &OnceCell<Result<u32, String>>,
    read_identity: impl Fn(u32) -> Reading<process::Identity>,
    pid: u32,
    launch: Launch,
) {
    let mut watch = Watch {
        pid,
        start: None,
        state: launch.state,
        mail_program: launch.mail_program,
        retention: Retention::Unproved,
        cause: None,
    };
    let root = launch
        .mail_root
        .as_deref()
        .filter(|root| root.is_absolute());
    let confirmed = match root {
        Some(root) => match mailbox_dir(root) {
            Ok(directory) if !directory.matches(requested) => return,
            Err(error) => Err(format!("watch-mailbox-unreadable cause={error}")),
            Ok(_) => match uid.get_or_init(effective_uid) {
                Ok(uid) => claimed(&mut watch, root, *uid).map(|()| root),
                Err(cause) => Err(format!("watch-claim-owner-unreadable cause={cause}")),
            },
        },
        None => Err("watch-mailbox-unrecorded".to_owned()),
    };
    match confirmed {
        Ok(root) => probe(proof, &mut watch, root),
        // A watch that exited can remove its mailbox and claim before its
        // process row goes, and it holds no mailbox.
        Err(_) if matches!(read_identity(pid), Reading::Gone) => return,
        Err(cause) => {
            proof.incomplete(format!("{cause} pid={pid}"));
            watch.cause = Some(cause);
        }
    }
    proof.watches.push(watch);
}

fn claimed(watch: &mut Watch, root: &Path, uid: u32) -> Result<(), String> {
    let state = watch
        .state
        .as_deref()
        .filter(|state| state.is_absolute())
        .ok_or("watch-state-unrecorded")?;
    let paths = claim::Paths::of(state).map_err(|e| e.to_string())?;
    let standing = claim::read_for_cleanup(&paths, uid)
        .map_err(|e| e.to_string())?
        .filter(|claim| claim.pid == watch.pid)
        .ok_or("watch-claim-unrecorded")?;
    let Reading::Live(identity) = claim::read_live(&standing) else {
        return Err("watch-claim-unconfirmed".to_owned());
    };
    watch.start = Some(identity.start);
    watch.state = Some(paths.state);
    let cleanup = standing.cleanup.ok_or("watch-cleanup-unrecorded")?;
    let program = watch
        .mail_program
        .as_deref()
        .filter(|program| program.is_absolute())
        .ok_or("watch-program-unrecorded")?;
    if Path::new(&cleanup.mail_root) != root || program != Path::new(&cleanup.mail_program) {
        return Err("watch-cleanup-moved".to_owned());
    }
    Ok(())
}

fn probe(proof: &mut Proof, watch: &mut Watch, root: &Path) {
    let program = watch
        .mail_program
        .as_ref()
        .expect("confirmed cleanup program");
    match Mailbox::new(program.clone()).presentation_retention(root) {
        Ok(()) => watch.retention = Retention::Proved,
        Err(error) => {
            let cause = format!("watch-cleanup-unproved cause={error}");
            proof.retention = Retention::Unproved;
            proof.causes.push(format!("{cause} pid={}", watch.pid));
            watch.cause = Some(cause);
        }
    }
}
