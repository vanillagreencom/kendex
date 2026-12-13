//! A process group a launch makes in place and records in a file, for a
//! program that runs in no pane this crate owns, such as a hosted lane on its
//! host: `lead` makes the group, records its leader's identity and becomes
//! the program. Later reads and stops use that leader identity.
//!
//! The group is made, never taken from whatever started the caller: an SSH
//! server may run a command in a group it shares with every other session's
//! commands, so a stop of "the caller's group" there would reach them all.
//! A new group is made by `setpgid(0, 0)` before the exec, with no fork, so
//! the recorded pid and start are the program's own. A session is not made:
//! it would need a fork from a session leader and would drop the terminal a
//! pane's `ssh -t` gives, and with it the hang-up that ends the program when
//! the connection does.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::accounts::wall;
use crate::clock;
use crate::error::{Error, Result, ShapeReason};
use crate::host;
use crate::process::{self, Identity, Stop};
use crate::reading::Reading;

/// The recorded leader's identity at `path`, `None` where no record stands:
/// a group no `lead` made, or one whose record its owner removed.
pub fn read(path: &Path) -> Result<Option<Identity>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("read", path, e)),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| Error::RecordShape {
            path: path.to_path_buf(),
            field: String::new(),
            reason: ShapeReason::TypeMismatch,
            cause: e.to_string(),
        })
}

/// The one folder under the account records' root whose records
/// [`charges`] counts, and so the one place a lead with an account writes.
pub fn workers_dir(account_state: &Path) -> PathBuf {
    account_state.join("workers")
}

/// The record of the worker `name` in [`workers_dir`]. A name that is not
/// one path component would place the record outside that folder, and one
/// with a leading `.` is a name [`accounted`] passes over as a write's
/// temporary file: either would leave the worker uncharged, so both refuse
/// `worker-name-invalid`.
pub fn worker_file(account_state: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(Error::refused("worker-name-invalid", &[("name", name)]));
    }
    Ok(workers_dir(account_state).join(name))
}

/// A record a lead wrote with `--account`: the leader and the account its
/// program spends on.
#[derive(Deserialize)]
struct Worker {
    #[serde(flatten)]
    leader: Identity,
    account: Option<String>,
    // A missing or malformed date leaves the account and identity usable.
    #[serde(default)]
    started_at: Value,
}

struct Accounted {
    name: String,
    leader: Identity,
    account: String,
    started: Option<u64>,
}

/// The records under `dir` that name an account, each with its file's name,
/// its leader and the account's one spelling. A record with no account, or
/// of another shape, is none. Each file is its writer's: this read removes
/// none. The names a write's temporary files take (a leading `.`) are not
/// records.
fn accounted(dir: &Path) -> Result<Vec<Accounted>> {
    let mut records = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(records),
        Err(e) => return Err(Error::io("read-dir", dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io("read-dir", dir, e))?;
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let path = entry.path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Error::io("read", &path, e)),
        };
        let Ok(Worker {
            leader,
            account: Some(account),
            started_at,
        }) = serde_json::from_slice(&bytes)
        else {
            continue;
        };
        if account.is_empty() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        records.push(Accounted {
            name,
            leader,
            account: wall::canon(&account),
            started: started_at.as_str().and_then(clock::epoch_secs),
        });
    }
    Ok(records)
}

/// The charges per account of the workers recorded under `dir`, keyed by the
/// account's one spelling. A live or unreadable leader holds its charge.
pub fn charges(
    dir: &Path,
    still_runs: &dyn Fn(&Identity) -> Reading<Identity>,
) -> Result<BTreeMap<String, u32>> {
    Ok(worker_spend(dir, still_runs)?
        .into_iter()
        .map(|(account, starts)| (account, starts.len() as u32))
        .collect())
}

/// Held workers' start times per account. An undated worker or one whose
/// identity reads unreadable still charges without a known start.
pub fn worker_spend(
    dir: &Path,
    still_runs: &dyn Fn(&Identity) -> Reading<Identity>,
) -> Result<BTreeMap<String, Vec<Option<u64>>>> {
    let mut spend: BTreeMap<String, Vec<Option<u64>>> = BTreeMap::new();
    for Accounted {
        leader,
        account,
        started,
        ..
    } in accounted(dir)?
    {
        let start = match still_runs(&leader) {
            Reading::Gone => continue,
            Reading::Live(_) => started,
            Reading::Unreadable { .. } => None,
        };
        spend.entry(account).or_default().push(start);
    }
    Ok(spend)
}

/// The one folder under the account records' root a controller's seat is
/// recorded in: one record per controller, with the worker record's
/// identity and account plus the seat's start.
pub fn seats_dir(account_state: &Path) -> PathBuf {
    account_state.join("seats")
}

/// The name of the seat of the controller whose record is at `record`: the
/// checksum of the record's resolved path, so the successor a hand-over
/// publishes into that record replaces its predecessor's seat, and every
/// reader names one controller's seat alike.
fn seat_name(record: &Path) -> std::io::Result<String> {
    let resolved = std::fs::canonicalize(record)?;
    Ok(crate::record::cksum(resolved.as_os_str().as_encoded_bytes()).to_string())
}

/// Record that the controller published into the record at `record`, its
/// harness `leader`, sits on `account`. Repeating the same seat keeps its
/// start. A predecessor without a usable start gets the current time.
pub fn seat(account_state: &Path, record: &Path, leader: &Identity, account: &str) -> Result<()> {
    let name = seat_name(record).map_err(|e| Error::io("resolve", record, e))?;
    let path = seats_dir(account_state).join(name);
    let previous = match crate::record::read_value(&path) {
        Ok(value) => value,
        Err(Error::Json { .. }) => None,
        Err(error) => return Err(error),
    };
    if let Some(previous) = previous.and_then(|value| serde_json::from_value::<Worker>(value).ok())
        && previous.leader == *leader
        && previous
            .account
            .is_some_and(|old| wall::canon(&old) == wall::canon(account))
        && previous
            .started_at
            .as_str()
            .and_then(clock::epoch_secs)
            .is_some()
    {
        return Ok(());
    }
    let mut value = serde_json::to_value(leader).map_err(|source| Error::Json {
        path: path.clone(),
        source,
    })?;
    value["account"] = json!(account);
    value["started_at"] = json!(clock::now());
    crate::record::replace_atomically(&path, &value)
}

/// This machine's controllers' seats as the controller of one record reads
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seats {
    /// Per account, the seats that stay charged for a successor. An
    /// unreadable identity stays charged, including the caller's.
    pub others: BTreeMap<String, u32>,
    /// The account the caller's seat names and whether its identity is proved live.
    pub own: Option<(String, bool)>,
    /// Dated seats that stay charged, per canonical account.
    pub others_started: BTreeMap<String, Vec<u64>>,
    /// The start of the caller's replaceable seat, if dated.
    pub own_started: Option<u64>,
}

/// The seats recorded under `account_state`, the seat of the controller
/// whose record is at `own` told apart; no record at `own` is no own seat.
pub fn seats(
    account_state: &Path,
    own: Option<&Path>,
    still_runs: &dyn Fn(&Identity) -> Reading<Identity>,
) -> Result<Seats> {
    let own = match own {
        None => None,
        Some(record) => match seat_name(record) {
            Ok(name) => Some(name),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(Error::io("resolve", record, e)),
        },
    };
    let mut seats = Seats::default();
    for Accounted {
        name,
        leader,
        account,
        started,
    } in accounted(&seats_dir(account_state))?
    {
        let own_seat = own.as_deref() == Some(name.as_str());
        let reading = still_runs(&leader);
        let replaceable = own_seat && matches!(reading, Reading::Live(_));
        if own_seat {
            seats.own = Some((account.clone(), replaceable));
        }
        if replaceable {
            seats.own_started = started;
        }
        if !replaceable && matches!(reading, Reading::Live(_) | Reading::Unreadable { .. }) {
            if let Some(start) = started {
                seats
                    .others_started
                    .entry(account.clone())
                    .or_default()
                    .push(start);
            }
            *seats.others.entry(account).or_insert(0) += 1;
        }
    }
    Ok(seats)
}

/// Where the caller stands when it asks to lead: its pid, its process group,
/// the foreground group of its controlling terminal (`None` without one) and
/// how many other processes are in the group it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub pid: u32,
    pub pgrp: u32,
    pub terminal: Option<u32>,
    pub others: usize,
}

/// What a caller's standing allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// It leads no group and holds no terminal: a new group is made.
    Make,
    /// It already leads a group no other process is in, as a session leader
    /// does: that group is the program's. `setpgid` refuses a session leader,
    /// so none is made.
    Keep,
    /// It leads a group other processes are in, which it does not own.
    Shared { others: usize },
    /// It holds a terminal and leads no group: a new group there is a
    /// background group of that terminal, and a program reading it would be
    /// stopped.
    Terminal { tpgid: u32 },
}

pub fn judge(standing: Standing) -> Lead {
    match (standing.pid == standing.pgrp, standing.terminal) {
        (true, _) if standing.others == 0 => Lead::Keep,
        (true, _) => Lead::Shared {
            others: standing.others,
        },
        (false, None) => Lead::Make,
        (false, Some(tpgid)) => Lead::Terminal { tpgid },
    }
}

fn unread(cause: &str) -> Error {
    Error::refused("group-unread", &[("cause", cause)])
}

/// This process's standing, from one table read and its terminal's reading.
fn caller_standing() -> Result<Standing> {
    let pid = std::process::id();
    let rows = process::table().map_err(|e| unread(e.cause))?;
    let Some(own) = rows.iter().find(|row| row.pid == pid) else {
        return Err(unread("own-row-absent"));
    };
    let terminal = match process::foreground_group(pid) {
        Reading::Live(terminal) => terminal,
        Reading::Gone => return Err(unread("own-stat-gone")),
        Reading::Unreadable { cause } => return Err(unread(cause)),
    };
    Ok(Standing {
        pid,
        pgrp: own.pgrp,
        terminal,
        others: rows
            .iter()
            .filter(|row| row.pgrp == own.pgrp && row.pid != pid)
            .count(),
    })
}

/// Lead the group recorded at `path` and become `program` with `args`. A
/// record whose group still runs refuses `group-live`: a launch that skipped
/// its stop never starts a second program over the first. The record is
/// written before the exec and removed where the exec fails; with `account`
/// it names the account the program spends on, which [`charges`] counts.
/// Returns only the refusal; on success this process is the program.
pub fn lead(path: &Path, account: Option<&str>, program: &OsStr, args: &[OsString]) -> Error {
    match lead_checked(path, account, program, args) {
        Ok(never) => match never {},
        Err(error) => error,
    }
}

fn lead_checked(
    path: &Path,
    account: Option<&str>,
    program: &OsStr,
    args: &[OsString],
) -> Result<std::convert::Infallible> {
    let file = path.display().to_string();
    if let Some(recorded) = read(path)? {
        match process::group_members(&recorded) {
            Reading::Gone => {}
            Reading::Live(_) => {
                return Err(Error::refused(
                    "group-live",
                    &[("pid", &recorded.pid.to_string()), ("file", &file)],
                ));
            }
            Reading::Unreadable { cause } => return Err(unread(cause)),
        }
    }
    let standing = caller_standing()?;
    let new_group = match judge(standing) {
        Lead::Make => true,
        Lead::Keep => false,
        Lead::Shared { others } => {
            return Err(Error::refused(
                "group-shared",
                &[
                    ("pid", &standing.pid.to_string()),
                    ("members", &others.to_string()),
                ],
            ));
        }
        Lead::Terminal { tpgid } => {
            return Err(Error::refused(
                "group-unmade",
                &[
                    ("cause", "terminal"),
                    ("pid", &standing.pid.to_string()),
                    ("pgid", &standing.pgrp.to_string()),
                    ("tpgid", &tpgid.to_string()),
                ],
            ));
        }
    };
    let leader = match process::identity(standing.pid) {
        Reading::Live(identity) => identity,
        Reading::Gone => return Err(unread("own-stat-gone")),
        Reading::Unreadable { cause } => return Err(unread(cause)),
    };
    let mut record = serde_json::to_value(&leader).map_err(|source| Error::Json {
        path: path.to_path_buf(),
        source,
    })?;
    if let Some(account) = account {
        record["account"] = json!(account);
        record["started_at"] = json!(clock::now());
    }
    crate::record::replace_atomically(path, &record)?;
    let failed = host::exec(program, args, new_group);
    let removed = match std::fs::remove_file(path) {
        Ok(()) => "yes".to_owned(),
        Err(e) => format!("no:{}", e.kind()),
    };
    Err(Error::refused(
        "exec-failed",
        &[
            ("program", &program.to_string_lossy()),
            ("cause", &failed.kind().to_string()),
            ("record-removed", &removed),
        ],
    ))
}

/// The recorded group's reading: `live` with the leader's identity and the
/// count of its members, `gone`, or `unreadable` with the cause; with
/// `member`, whether that pid is the group's ([`descends_into`]). No record
/// reads `gone`.
pub fn reading(path: &Path, member: Option<u32>) -> Result<Value> {
    let Some(leader) = read(path)? else {
        return Ok(with_member(
            json!({"reading": "gone"}),
            member.map(|_| false),
        ));
    };
    Ok(match process::group_table(&leader) {
        Reading::Live(rows) => with_member(
            json!({
                "reading": "live",
                "pid": leader.pid,
                "start": leader.start,
                "members": rows.iter().filter(|row| row.pgrp == leader.pid).count(),
            }),
            member.map(|pid| descends_into(&rows, pid, leader.pid)),
        ),
        Reading::Gone => with_member(json!({"reading": "gone"}), member.map(|_| false)),
        Reading::Unreadable { cause } => json!({"reading": "unreadable", "cause": cause}),
    })
}

/// Whether `pid` is the group `group`'s, read from one table: it or one of
/// its ancestors is a member. A hook is a child its harness waits for, and
/// the harness is the member, so the answer holds whether a harness runs its
/// hook in its own group or in a new one. The walk ends at pid 1 or at a
/// process the table does not hold, either of which is no member.
fn descends_into(rows: &[process::Row], pid: u32, group: u32) -> bool {
    let by_pid: std::collections::HashMap<u32, &process::Row> =
        rows.iter().map(|row| (row.pid, row)).collect();
    let mut next = pid;
    for _ in 0..=rows.len() {
        let Some(row) = by_pid.get(&next).filter(|_| next > 1) else {
            return false;
        };
        if row.pgrp == group {
            return true;
        }
        next = row.ppid;
    }
    false
}

fn with_member(mut value: Value, member: Option<bool>) -> Value {
    if let Some(member) = member {
        value["member"] = json!(member);
    }
    value
}

/// Stop the recorded group by member identity. A predecessor's stop job
/// can be its descendant in a separate group.
pub fn stop(path: &Path, grace: Duration) -> Result<Value> {
    Ok(json!({"stop": stopped(path, grace, StopScope::Group)?}))
}

/// Stop the recorded worker's group members and their descendants by
/// identity: TERM, `grace`, then KILL. A descendant orphaned outside the
/// group before the first read has no discoverable link to it. The caller
/// owns the record.
pub fn stop_worker_file(path: &Path, grace: Duration) -> Result<Value> {
    Ok(json!({"stop": stopped(path, grace, StopScope::WorkerTree)?}))
}

/// Stop the worker whose [`worker_file`] is `path` as [`stop_worker_file`]
/// does, then remove its record by that stop's own verdict ([`retire`]).
pub fn stop_worker(path: &Path, grace: Duration) -> Result<Value> {
    retire(path, stopped(path, grace, StopScope::WorkerTree)?)
}

enum StopScope {
    Group,
    WorkerTree,
}

#[allow(
    clippy::disallowed_methods,
    reason = "stop the group or worker tree named by the command's own record"
)]
fn stopped(path: &Path, grace: Duration, scope: StopScope) -> Result<Stop> {
    let Some(leader) = read(path)? else {
        return Ok(Stop::AlreadyGone);
    };
    match scope {
        StopScope::Group => process::stop_group(&leader, grace),
        StopScope::WorkerTree => process::stop_worker_tree(&leader, grace),
    }
}

/// Remove the worker record at `path` once `stop` reads its group ended.
/// A group still live after the stop refuses `group-live`, and one the stop
/// could not read refuses `stop-unreadable`: each keeps its record, the one
/// handle a later stop or group read reaches the group by, its leader
/// exited or not.
fn retire(path: &Path, stop: Stop) -> Result<Value> {
    let file = path.display().to_string();
    match &stop {
        Stop::Stopped { .. } | Stop::AlreadyGone => match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io("remove", path, e)),
        },
        Stop::Timeout { pid } => {
            return Err(Error::refused(
                "group-live",
                &[("pid", &pid.to_string()), ("file", &file)],
            ));
        }
        Stop::Unreadable {
            pid,
            cause,
            signalled,
        } => {
            return Err(Error::refused(
                "stop-unreadable",
                &[
                    ("cause", cause),
                    ("pid", &pid.to_string()),
                    ("signalled", &signalled.to_string()),
                    ("file", &file),
                ],
            ));
        }
        Stop::IdentityStale => {
            unreachable!("a group stop reads each member by its own identity, never one stale")
        }
    }
    Ok(json!({"stop": stop}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each standing a caller can hold, with the lead it allows; the ids are
    /// synthetic.
    #[test]
    fn a_standing_allows_the_one_lead_its_group_and_terminal_permit() {
        let rows = [
            ((40, 7, None, 3), Lead::Make),
            ((40, 40, None, 0), Lead::Keep),
            ((40, 40, Some(40), 0), Lead::Keep),
            ((40, 40, None, 2), Lead::Shared { others: 2 }),
            ((40, 40, Some(40), 1), Lead::Shared { others: 1 }),
            ((40, 7, Some(7), 0), Lead::Terminal { tpgid: 7 }),
        ];
        for ((pid, pgrp, terminal, others), lead) in rows {
            let standing = Standing {
                pid,
                pgrp,
                terminal,
                others,
            };
            assert_eq!(judge(standing), lead, "{standing:?}");
        }
    }

    /// A worker's name places its record in the counted folder only as one
    /// path component the count does not pass over.
    #[test]
    fn a_worker_name_places_its_record_in_the_counted_folder_or_refuses() {
        let root = Path::new("/state");
        for (name, placed) in [
            ("w", Some("/state/workers/w")),
            ("lane.1", Some("/state/workers/lane.1")),
            ("", None),
            (".", None),
            ("..", None),
            (".w", None),
            ("a/b", None),
            ("../w", None),
            ("/w", None),
        ] {
            match (worker_file(root, name), placed) {
                (Ok(path), Some(placed)) => assert_eq!(path, Path::new(placed), "{name:?}"),
                (Err(e), None) => assert_eq!(e.key(), "worker-name-invalid", "{name:?}"),
                (answer, _) => panic!("{name:?}: {answer:?}"),
            }
        }
    }

    /// A worker's record goes once its stop reads the group ended, and stays
    /// with the stop's refusal while the group may still run; the pids are
    /// synthetic.
    #[test]
    fn a_worker_record_is_removed_only_by_a_stop_that_read_its_group_ended() {
        let rows = [
            (Stop::Stopped { signaled: 2 }, None),
            (Stop::AlreadyGone, None),
            (Stop::Timeout { pid: 41 }, Some("group-live")),
            (
                Stop::Unreadable {
                    pid: 41,
                    cause: "stat-read".to_owned(),
                    signalled: true,
                },
                Some("stop-unreadable"),
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w");
        for (stop, refused) in rows {
            std::fs::write(&path, r#"{"pid":41,"start":"ticks:9"}"#).unwrap();
            let answer = retire(&path, stop.clone());
            match refused {
                None => {
                    assert_eq!(answer.unwrap(), json!({"stop": stop}), "{stop:?}");
                    assert!(!path.exists(), "{stop:?}");
                }
                Some(key) => {
                    assert_eq!(answer.unwrap_err().key(), key, "{stop:?}");
                    assert!(path.exists(), "{stop:?}");
                }
            }
        }
        assert_eq!(
            retire(&path.with_file_name("absent"), Stop::AlreadyGone).unwrap(),
            json!({"stop": Stop::AlreadyGone})
        );
    }

    #[test]
    fn a_record_reads_absent_as_none_and_a_foreign_shape_as_record_shape() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record");
        assert_eq!(read(&path).unwrap(), None);
        std::fs::write(&path, "4242 Tue Nov 11 09:00:00 2026\n").unwrap();
        assert_eq!(read(&path).unwrap_err().key(), "record-shape");
        std::fs::write(&path, r#"{"pid":4242,"start":"ticks:9"}"#).unwrap();
        assert_eq!(
            read(&path).unwrap(),
            Some(Identity {
                pid: 4242,
                start: "ticks:9".to_owned()
            })
        );
    }
}
