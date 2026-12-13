//! Whether a turn end is a launched lane's: the lane's root, its item and
//! the launch marker that binds them. A launch writes the lane's root to
//! the marker under the common git directory, which no checkout carries, so
//! a mailbox a repository commits never poses as a lane; the marker's
//! spelling and its reader are `marker`'s.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::ReadDir;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::effects::Target;
use agent_runtime::harness::Harness as NativeHarness;
use agent_runtime::host::{self, Place};
use agent_runtime::journal::Env;
use agent_runtime::process::{self, Identity};
use agent_runtime::reading::{Reading, Unreadable};
use agent_runtime::record::Locking;
use agent_runtime::{group, rows};

use super::answer::{Harness, Said};
use super::payload::{Caller, Payload};
use super::{Answer, Arm, Flow, Turn, Vars};
use super::{marks, model};
use crate::marker;
use crate::ops::store::{self, Write};
use crate::send;
use crate::settings::Settings;

/// The bound on one `git` read of the lane's checkout.
const GIT_BOUND: Duration = Duration::from_secs(30);

/// The lane a turn end's identity names: its root, the common git
/// directory its markers live in, its mailbox root and its item.
pub struct Lane {
    pub root: PathBuf,
    /// `None` where a managed home that is no repository is read without
    /// lane discovery: no marker stands there.
    pub common: Option<PathBuf>,
    pub mail_root: PathBuf,
    /// The mailbox this lane reads, empty where the root holds no fleet lane.
    pub item: Option<String>,
}

/// Who a call in a launched lane is, by [`Lane::seat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seat {
    Lead,
    /// Another process in the lane's checkout: a job the lead started, or a
    /// one-shot run.
    Elsewhere,
    /// The lane record could not be read, with the cause: the lane's mail
    /// is handed to no one, and every other judgement is the lead's.
    Unread(String),
}

impl Lane {
    /// Resolve the launch at the session's checkout. An unbound caller in
    /// the main clone may use the brief to name its lane during post-merge work.
    pub(super) fn read(turn: &mut Turn, vars: &Vars, payload: &Payload) -> Flow<Lane> {
        let lane_dir = match (&turn.arm, &vars.project_dir) {
            (Some(Arm::Usage), _) => PathBuf::from(&payload.cwd),
            (_, Some(project)) => project.clone(),
            (_, None) => vars.pwd.clone(),
        };
        let (mut root, common) = match marker::located(&lane_dir) {
            Ok(Ok(checkout)) => (checkout.root, Some(checkout.common)),
            Ok(Err(words)) => unlocated(turn, vars, lane_dir, &words)?,
            Err(e) => unlocated(turn, vars, lane_dir, &e.to_string())?,
        };
        let mut marked = marked_item(turn, common.as_deref(), &root)?;
        if marked.is_none()
            && vars.project_dir.is_none()
            && let Some(item) = &vars.item
            && marker::item_name(item).is_ok()
            && let Some(bound) = bound_root(turn, common.as_deref(), item)?
            && is_dir(Path::new(&bound))
        {
            root = PathBuf::from(bound);
            marked = marked_item(turn, common.as_deref(), &root)?;
        }
        let mail_root = root.join("tmp").join("lane-mail");
        let mut lane = Lane {
            root,
            common,
            mail_root,
            item: None,
        };
        match std::fs::read_dir(&lane.mail_root) {
            Ok(entries) => {
                lane.item = lane.item_of(turn, vars, marked.as_deref(), entries)?;
                if let (None, Some(item)) = (&lane.item, marked) {
                    return Err(if turn.arm == Some(Arm::Lane) {
                        turn.said("lane\n")
                    } else {
                        identity_gap(turn, Said::MailboxPending(item), "")
                    });
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                lane.refuse_missing_mailbox(turn, payload, marked.as_deref())?;
            }
            Err(e) => return Err(mailbox_unreadable(turn, lane.mail_root, e)),
        }
        Ok(lane)
    }

    /// A root its launch marker binds is a lane whatever else it lacks, and
    /// a lane with no mailbox directory reads no halt and no directive while
    /// its overseer's sends have nowhere to land. So it is refused, naming
    /// the marker and the one command that restores the directory; that
    /// command alone passes a tool call. A subagent is refused it and told to
    /// report the gap; a caller the payload leaves unknown may run it, since
    /// the directory holds no mail it could consume. The command makes the
    /// directory and no more: the item is known here only in lower case, and
    /// a mailbox made in that case would be refused by `lane-mail` as a case
    /// variant of the one the overseer's first send creates.
    fn refuse_missing_mailbox(
        &self,
        turn: &mut Turn,
        payload: &Payload,
        marked: Option<&str>,
    ) -> Flow {
        if matches!(turn.arm, Some(Arm::Row { .. } | Arm::Lane)) {
            return Ok(());
        }
        let (Some(common), Some(item)) = (&self.common, marked) else {
            return Ok(());
        };
        let command = format!("mkdir -p -- {}", shell_quoted(&self.mail_root));
        let subagent = turn.caller == Caller::Subagent;
        if !subagent && matches!(turn.arm, Some(Arm::Halt)) {
            let call = payload
                .command()
                .map_err(|invalid| turn.refuse(Said::PayloadInvalid, &invalid.0))?;
            if call == command {
                return Err(turn.pass());
            }
        }
        let marker = marker::marker_path(common, item);
        let said = Said::MailboxMissing {
            mail_root: self.mail_root.clone(),
            marker,
            command: (!subagent).then_some(command),
        };
        Err(turn.refuse(said, ""))
    }

    /// Use the mailbox's spelling, which the overseer's first send restores.
    fn item_of(
        &self,
        turn: &mut Turn,
        vars: &Vars,
        marked: Option<&str>,
        entries: ReadDir,
    ) -> Flow<Option<String>> {
        if marked.is_none()
            && let Some(item) = &vars.item
        {
            if marker::item_name(item).is_err() {
                return Err(turn.stall(Said::ItemInvalid, ""));
            }
            return Ok(Some(item.clone()));
        }
        let branch;
        let item = if let Some(item) = marked {
            item
        } else {
            branch = self.branch(turn)?;
            &branch
        };
        if marker::item_name(item).is_err() {
            return Ok(None);
        }
        let mut matched = None;
        for entry in entries {
            let entry = entry.map_err(|e| mailbox_unreadable(turn, self.mail_root.clone(), e))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.eq_ignore_ascii_case(item) || name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) if marked.is_some() => {
                    return Err(mailbox_unreadable(
                        turn,
                        path,
                        io::ErrorKind::NotADirectory.into(),
                    ));
                }
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(mailbox_unreadable(turn, path, e)),
            }
            if matched.replace(name).is_some() {
                return Err(identity_gap(
                    turn,
                    Said::ItemAmbiguous(marked.map(str::to_owned)),
                    "",
                ));
            }
        }
        Ok(matched)
    }

    /// Whether a launch recorded this lane: the marker for its item binds
    /// this root.
    pub(super) fn launched(&self, turn: &mut Turn) -> Flow<bool> {
        let Some(item) = &self.item else {
            return Ok(false);
        };
        let bound = bound_root(turn, self.common.as_deref(), item)?;
        Ok(self.bound_here(bound))
    }

    /// Whether this call is the lane's lead, for a launched lane's item. The
    /// lead is the lane's own harness process: a call whose session is the
    /// one the lane record names is it, and any other is it where the
    /// record's launch process stands on the call's ancestor chain with no
    /// other harness process between and still runs, so a native session
    /// change in that process keeps the lane's mail and a job the lead's
    /// shell started gets none. Hosted Claude and Codex launches record
    /// their lead on the worker, where fleet state may be absent. Before a
    /// fleet binds a native session, its recorded Claude or Codex process
    /// can already identify the lead. A relaunch with a recorded session
    /// and no process waits for confirmation. The lead's own session start
    /// from a cleared session is kept on the item record for the watch to
    /// bind the lane record to.
    pub(super) fn seat(&self, turn: &mut Turn, vars: &Vars, payload: &Payload) -> Flow<Seat> {
        let Some(item) = &self.item else {
            return Ok(Seat::Lead);
        };
        if !self.launched(turn)? {
            return Ok(Seat::Lead);
        }
        // A model switch has its own predecessor check and diagnostics.
        let native = matches!(turn.harness, Harness::Claude | Harness::Codex)
            && turn.arm != Some(Arm::ModelSwitch);
        if native {
            match hosted_seat(self, turn, vars) {
                Ok(Some(seat)) => return Ok(seat),
                Ok(None) => {}
                Err(cause) => {
                    turn.note(&Said::LaneLeadUnjudged, &cause);
                    return Ok(Seat::Elsewhere);
                }
            }
        }
        let settings = match marks::marks_settings(turn, &self.root, vars.private_env) {
            Ok(settings) => settings,
            Err(cause) => return Ok(Seat::Unread(cause)),
        };
        let record = match send::lane_record(&settings, item) {
            Ok(Some(record)) => record,
            Ok(None) => return Ok(Seat::Lead),
            Err(e) => return Ok(Seat::Unread(e.to_string())),
        };
        let bound = record.session_id.as_deref().filter(|id| !id.is_empty());
        if bound == Some(payload.session.as_str()) || (bound.is_none() && !native) {
            return Ok(Seat::Lead);
        }
        let Some(served) = send::lead_call(&settings, &record) else {
            return Ok(if bound.is_none() {
                Seat::Lead
            } else {
                Seat::Elsewhere
            });
        };
        let launch = match served {
            Reading::Live(launch) => launch,
            Reading::Gone => return Ok(Seat::Elsewhere),
            Reading::Unreadable { cause } if bound.is_none() => {
                turn.note(&Said::LaneLeadUnjudged, cause);
                return Ok(Seat::Elsewhere);
            }
            Reading::Unreadable { cause } => {
                turn.note(&Said::LaneProcess(cause), "");
                return Ok(Seat::Lead);
            }
        };
        if bound.is_some() && cleared_start(turn, payload) && !payload.session.is_empty() {
            rebind(turn, &settings, &self.root, item, &payload.session, &launch);
        }
        Ok(Seat::Lead)
    }

    fn bound_here(&self, bound: Option<String>) -> bool {
        bound.is_some_and(|bound| OsStr::new(&bound) == self.root.as_os_str())
    }

    /// The branch the root has checked out, empty for a HEAD that names
    /// none. `symbolic-ref -q` exits 1 for a HEAD that names no branch
    /// and 128 for a repository it cannot read,
    /// so the two are told apart without reading git's prose.
    #[allow(
        clippy::disallowed_methods,
        reason = "the turn end's one read of the branch a lane's root has checked out, `git symbolic-ref` through the one runner; it acts on nothing"
    )]
    pub(super) fn branch(&self, turn: &mut Turn) -> Flow<String> {
        let root = self.root.display().to_string();
        let command = format!("-C {root} symbolic-ref -q --short HEAD");
        let env = [("LC_ALL", OsStr::new("C"))];
        let ran = host::run_tagged_in(
            "turn-end",
            "git",
            Path::new("git"),
            "symbolic-ref",
            &["-C", &root, "symbolic-ref", "-q", "--short", "HEAD"],
            Place {
                cwd: None,
                env: &env,
            },
            GIT_BOUND,
        );
        let out = match ran {
            Ok(out) => out,
            Err(e) => return Err(turn.stall(Said::Git(command), &e.to_string())),
        };
        let stdout = host::stdout_text(&out);
        match out.status.code() {
            Some(0) => Ok(stdout.trim_end_matches('\n').to_owned()),
            Some(1) => Ok(String::new()),
            _ => {
                let words = format!("{stdout}{}", host::stderr_text(&out));
                Err(turn.stall(Said::Git(command), &words))
            }
        }
    }
}

fn hosted_seat(lane: &Lane, turn: &mut Turn, vars: &Vars) -> Result<Option<Seat>, String> {
    let Some(model::HostedLaunch { file, .. }) = model::hosted_launch(lane)? else {
        return Ok(None);
    };
    let Some(leader) = group::read(&file).map_err(|error| error.to_string())? else {
        return Ok(Some(Seat::Elsewhere));
    };
    let settings = marks::marks_settings(turn, &lane.root, vars.private_env)?;
    let lead = served_by_hosted_lead(&settings, &leader).map_err(|error| error.cause.to_owned())?;
    Ok(Some(if lead { Seat::Lead } else { Seat::Elsewhere }))
}

/// The provider's recorded Bash may exec the harness or keep it as a child.
/// The last harness found walking from the hook back to that launch is the
/// lead. The strict reader checks whether two adjacent harness names are
/// an installed Node launcher and its own native process.
/// A nested caller can use a different harness from its lead, so configured
/// executable names count for every harness.
#[allow(
    clippy::disallowed_methods,
    reason = "read the hosted hook or session command's ancestry and verify the launch identity; this path signals nothing"
)]
pub(super) fn served_by_hosted_lead(
    settings: &Settings,
    launch: &Identity,
) -> Result<bool, Unreadable> {
    let binaries = settings
        .engine
        .harness_binaries
        .get()
        .map_err(|_| Unreadable {
            cause: "harness-binaries-invalid",
        })?;
    let is_harness = |name: &str| {
        NativeHarness::ALL.iter().any(|harness| {
            let program = binaries.get(harness).map(PathBuf::as_path);
            harness.owns_process_of(program, name)
        })
    };
    let table = process::table()?;
    let by_pid: HashMap<_, _> = table.iter().map(|row| (row.pid, row)).collect();
    let mut pid = std::os::unix::process::parent_id();
    let mut lead: Option<&process::Row> = None;
    let mut possible_node_launch = false;
    for _ in 0..64 {
        let Some(row) = by_pid.get(&pid).filter(|_| pid > 1) else {
            break;
        };
        if is_harness(&row.name)
            && let Some(inner) = lead.replace(row)
        {
            if possible_node_launch || inner.ppid != row.pid {
                break;
            }
            possible_node_launch = true;
        }
        if pid == launch.pid {
            let Some(lead) = lead else {
                break;
            };
            if possible_node_launch && !rows::served_by_here(lead.pid, &is_harness)? {
                break;
            }
            return match process::still_runs(launch) {
                Reading::Live(_) => Ok(true),
                Reading::Gone => Ok(false),
                Reading::Unreadable { cause } => Err(Unreadable { cause }),
            };
        }
        pid = row.ppid;
    }
    Ok(false)
}

pub(super) fn served_by_harness(
    settings: &Settings,
    harness: NativeHarness,
    pid: u32,
) -> Result<bool, Unreadable> {
    let target = Target::new(&settings.engine.harness_binaries, harness).ok();
    rows::served_by_here(pid, &|name| {
        NativeHarness::ALL
            .iter()
            .any(|harness| harness.owns_process(name))
            || target.as_ref().is_some_and(|target| target.owns(name))
    })
}

fn marked_item(turn: &mut Turn, common: Option<&Path>, root: &Path) -> Flow<Option<String>> {
    let Some(common) = common else {
        return Ok(None);
    };
    marker::item_at(common, root)
        .map_err(|(path, cause)| identity_gap(turn, Said::Marker(path), &cause.to_string()))
}

fn mailbox_unreadable(turn: &mut Turn, path: PathBuf, cause: io::Error) -> Answer {
    identity_gap(turn, Said::MailboxUnreadable(path), &cause.to_string())
}

fn identity_gap(turn: &mut Turn, said: Said, cause: &str) -> Answer {
    // An unresolved mailbox cannot prove that no halt is pending.
    if turn.arm == Some(Arm::Halt) {
        turn.refuse(said, cause)
    } else {
        turn.stall(said, cause)
    }
}

/// The root and common git directory of `lane_dir`, which git could not
/// read and answered with `words`. A managed assistant home need not be a
/// repository: its controller or visible identity gap is read with no lane
/// discovery. Elsewhere a directory with no mailbox is no lane.
fn unlocated(
    turn: &mut Turn,
    vars: &Vars,
    lane_dir: PathBuf,
    words: &str,
) -> Flow<(PathBuf, Option<PathBuf>)> {
    let has_mailbox = is_dir(&lane_dir.join("tmp").join("lane-mail"));
    if (vars.controller_launch && !has_mailbox) || vars.tmux_without_pane {
        return Ok((lane_dir, None));
    }
    if !has_mailbox {
        return Err(turn.no_lane());
    }
    let command = format!(
        "-C {} rev-parse --show-toplevel --git-common-dir",
        lane_dir.display()
    );
    Err(turn.stall(Said::Git(command), words))
}

/// The root the marker for `item` under `common` binds, `None` where no
/// marker stands. A marker present in any form but a readable plain file is
/// reported rather than read as no lane.
fn bound_root(turn: &mut Turn, common: Option<&Path>, item: &str) -> Flow<Option<String>> {
    let Some(common) = common else {
        return Ok(None);
    };
    match marker::read_in(common, item) {
        Reading::Live(root) => Ok(Some(root)),
        Reading::Gone => Ok(None),
        Reading::Unreadable { cause } => Err(identity_gap(
            turn,
            Said::Marker(marker::marker_path(common, item)),
            cause,
        )),
    }
}

/// A session start whose payload names its source `clear`: a new native
/// session in the same harness process. A start, a resume and a compaction
/// keep the session the launch bound.
pub(super) fn cleared_start(turn: &Turn, payload: &Payload) -> bool {
    let start = match &turn.arm {
        Some(Arm::Row { event }) => event == "SessionStart",
        Some(Arm::Start) => true,
        _ => false,
    };
    start && payload.field("source").and_then(|s| s.as_str()) == Some("clear")
}

/// The lead's new session `session` in the process `launch` names, kept on
/// the item's own record, which its lane may write, for the watch to bind
/// the fleet's lane record to. A write that fails is noted and the call
/// goes on as the lead's.
fn rebind(
    turn: &mut Turn,
    settings: &Settings,
    root: &Path,
    item: &str,
    session: &str,
    launch: &Identity,
) {
    let path = crate::state::item_path(&settings.state_dir, item);
    let write = Write::Set {
        pointer: format!("/{}", store::LANE_SESSION),
        value: serde_json::json!({
            "session_id": session,
            "launch": {"pid": launch.pid, "start": launch.start},
        }),
    };
    let written = super::model::item_record(&path, root)
        .and_then(|()| {
            let env = Env::system()?;
            store::run_write(&path, Locking::FLOCK, &settings.store, &env, &write)
        })
        .map_err(|e| e.to_string());
    if let Err(cause) = written {
        turn.note(&Said::LaneSessionUnbound, &cause);
    }
}

/// A directory, through a link where one stands; unreadable reads as none,
/// as a shell's `-d` test reads it.
fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// `path` as one shell word, spelled as bash's `printf %q` spells an
/// absolute path, so the command a refusal names is the call the halt arm
/// compares with.
pub(super) fn shell_quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    if text.chars().any(char::is_control) {
        let mut quoted = String::from("$'");
        for c in text.chars() {
            match c {
                '\\' => quoted.push_str("\\\\"),
                '\'' => quoted.push_str("\\'"),
                '\n' => quoted.push_str("\\n"),
                '\t' => quoted.push_str("\\t"),
                '\r' => quoted.push_str("\\r"),
                c if c.is_control() => quoted.push_str(&format!("\\{:03o}", u32::from(c))),
                c => quoted.push(c),
            }
        }
        quoted.push('\'');
        return quoted;
    }
    let mut quoted = String::with_capacity(text.len());
    for c in text.chars() {
        let special = matches!(
            c,
            ' ' | '\''
                | '"'
                | '\\'
                | '$'
                | '&'
                | '|'
                | ';'
                | '('
                | ')'
                | '<'
                | '>'
                | '!'
                | '{'
                | '}'
                | '['
                | ']'
                | '*'
                | '?'
                | '^'
                | ','
                | '`'
        );
        if special {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spellings bash 5.3's `printf %q` gave for the same paths.
    #[test]
    fn a_path_is_quoted_as_bash_quotes_it() {
        for (path, bash) in [
            ("/a/b-c_d.e/tmp/lane-mail", "/a/b-c_d.e/tmp/lane-mail"),
            ("/a b/x", "/a\\ b/x"),
            ("/a,b=c+d@e%f^g:h~i", "/a\\,b=c+d@e%f\\^g:h~i"),
            ("/a'b", "/a\\'b"),
            ("/a\"b$c", "/a\\\"b\\$c"),
            ("/a\nb", "$'/a\\nb'"),
            ("/é/x", "/é/x"),
            ("/a[b]*?", "/a\\[b\\]\\*\\?"),
            ("/a#b{c}", "/a#b\\{c\\}"),
            ("/~a", "/~a"),
        ] {
            assert_eq!(shell_quoted(Path::new(path)), bash, "{path:?}");
        }
    }
}
