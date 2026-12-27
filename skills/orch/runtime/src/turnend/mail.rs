//! A launched lane's mail at a turn end. Its unread lines hold a turn end
//! and travel as context after a tool call, at a session start and at a
//! prompt; a halt among them refuses every tool call but the one read that
//! acknowledges it; a harness question tool is refused, since a dialog on a
//! pane reaches no overseer. A bound writing Codex lead's open validation or
//! landing holds its stop. Otherwise an unreported turn end is held once.
//! The mailbox package owns the cursor and every read of the boxes
//! ([`crate::mailbox`]); this module decides what the turn end answers.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use agent_runtime::effects::fleet_view;
use agent_runtime::intent::EffectOp;
use agent_runtime::reading::Reading;
use agent_runtime::record::{self, Locking, Wait};
use serde_json::Value;

use super::answer::{self, Harness, OpenWork, Routes, Said};
use super::identity::{Lane, Seat, shell_quoted};
use super::payload::{Caller, Payload};
use super::role::Binding;
use super::{Answer, Arm, Flow, Turn, Vars};
use crate::mailbox::{Envelope, Mailbox, Noticed, Refusal, standing_halt};
use crate::marker::{self, ReadOnlyRecord};
use crate::state::{self, ItemState};
use crate::validate::files;
use crate::watch::claim;
use crate::watch::mail::overseer_dir;

/// The harness question tools by the names their tool-call payloads carry:
/// Claude Code's `AskUserQuestion` and `EnterPlanMode`, whose plan ends in
/// an approval dialog; Codex's `request_user_input`; and the `question`
/// tool pi-questions registers on Pi.
const QUESTION_TOOLS: [&str; 4] = [
    "AskUserQuestion",
    "EnterPlanMode",
    "request_user_input",
    "question",
];

/// The bound on the reader's run under the fleet lock: half the transfer
/// writers' own wait on that lock, so a writer queued behind an
/// acknowledgement still takes the lock within its wait.
const GATED_ACK: Duration = Duration::from_secs(Wait::DEFAULT.limit.as_secs() / 2);

/// The cursor move for the lines an answer carried, made once the answer
/// is written: a run killed before then leaves the lines unread for the
/// next point that delivers them, never consumed unseen.
#[derive(Debug, PartialEq, Eq)]
pub struct Ack {
    reader: PathBuf,
    item: String,
    root: PathBuf,
    count: u64,
    /// The overseer mailbox's binding, judged again when the cursor moves;
    /// a launched lane's own mail has none.
    gate: Option<Gate>,
}

/// The fleet record and the controller member a turn end handed the
/// overseer mailbox to.
#[derive(Debug, PartialEq, Eq)]
struct Gate {
    fleet: PathBuf,
    recorded: Value,
}

/// How an [`Ack`] ended, with what it says on stderr.
#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    Acknowledged,
    /// The record no longer hands this session the mailbox: the lines stay
    /// unread for the session it binds next.
    Held(String),
    /// The lock, the record or the reader failed: a repeat at the next
    /// delivery, never a loss.
    Failed(String),
}

impl Settled {
    pub fn stderr(&self) -> &str {
        match self {
            Settled::Acknowledged => "",
            Settled::Held(text) | Settled::Failed(text) => text,
        }
    }
}

impl Ack {
    /// The overseer mailbox's acknowledgement for a caller that hands the
    /// lines on itself, as the `mail-ack` verb rebuilds it.
    pub fn gated(
        reader: PathBuf,
        item: String,
        root: PathBuf,
        count: u64,
        fleet: PathBuf,
        recorded: Value,
    ) -> Ack {
        Ack {
            reader,
            item,
            root,
            count,
            gate: Some(Gate { fleet, recorded }),
        }
    }

    /// Move the cursor. The overseer mailbox's cursor moves only under the
    /// fleet record's lock, which both transfer writers commit under, and
    /// only while the record still binds the controller the lines were
    /// handed to with no transfer open: a transfer that opened after the
    /// turn end's own read leaves them unread for the successor.
    #[allow(
        clippy::disallowed_methods,
        reason = "the overseer mailbox's acknowledgement, judged and run under the fleet record's lock the transfer writers commit under; it writes nothing of the record"
    )]
    pub fn settle(&self) -> Settled {
        let Some(gate) = &self.gate else {
            return self.acknowledge(Mailbox::new(self.reader.clone()));
        };
        let mailbox = Mailbox::new(self.reader.clone()).bounded(GATED_ACK);
        let settled = record::locked(&gate.fleet, Locking::FLOCK, || {
            if !binds(&gate.fleet, &gate.recorded)? {
                let held = Said::AckHeld(gate.fleet.clone()).text("");
                return Ok::<_, agent_runtime::Error>(Settled::Held(format!("{held}\n")));
            }
            Ok(self.acknowledge(mailbox))
        });
        settled.unwrap_or_else(|cause| Settled::Failed(format!("{cause}\n")))
    }

    fn acknowledge(&self, mailbox: Mailbox) -> Settled {
        match mailbox.acknowledge(&self.item, &self.root, self.count) {
            Ok(()) => Settled::Acknowledged,
            Err(refusal) => {
                let mut cause = cause(&refusal);
                if !cause.is_empty() && !cause.ends_with('\n') {
                    cause.push('\n');
                }
                Settled::Failed(cause)
            }
        }
    }

    /// The words a caller that hands the lines on itself runs once its send
    /// returns: the reader's `--ack` for a launched lane's own mail, and for
    /// the overseer mailbox this runtime's `mail-ack`, which takes the gate
    /// [`Ack::settle`] takes. `None` where this runtime's path cannot be
    /// named, and the lines are handed again at the next delivery.
    fn caller_argv(&self) -> Option<Vec<String>> {
        let Some(gate) = &self.gate else {
            return Some(
                Mailbox::new(self.reader.clone()).ack_argv(&self.item, &self.root, self.count),
            );
        };
        let runtime = std::env::current_exe().ok()?;
        let path = |path: &Path| path.display().to_string();
        Some(
            [
                path(&runtime),
                "mail-ack".to_owned(),
                "--fleet".to_owned(),
                path(&gate.fleet),
                "--controller".to_owned(),
                gate.recorded.to_string(),
                "--reader".to_owned(),
                path(&self.reader),
                "--item".to_owned(),
                self.item.clone(),
                "--root".to_owned(),
                path(&self.root),
                "--count".to_owned(),
                self.count.to_string(),
            ]
            .into(),
        )
    }
}

/// The session's unread mail: held at a turn end, refused at a tool call
/// only where a halt stands, handed over as context at the arms that carry
/// one. A launched lane's mailbox is read by the lane's lead, as the head of
/// the judgement told it from a job in its checkout; a session with no lane item
/// reads the checkout's overseer mailbox only as [`overseer_reader`] admits
/// it. A session that reads neither, or whose mailbox has never been
/// written, has nothing here. The halt arm acknowledges nothing; every
/// other answer that carries the lines moves the cursor past them once
/// written, but a Copilot prompt, whose context the CLI may drop, and a
/// caller that sends the context on itself.
pub(super) fn check(
    turn: &mut Turn,
    vars: &Vars,
    arm: &Arm,
    lane: &Lane,
    payload: &Payload,
) -> Flow {
    let overseer_box = overseer_dir(&lane.root);
    let (item, reader, gate) = match &lane.item {
        Some(item) => {
            // Anything at the path, a dangling link included, goes on to the
            // reader, whose own rule refuses what it cannot read.
            let file = lane.mail_root.join(item).join("to-lane.jsonl");
            if std::fs::symlink_metadata(&file).is_err() || !lane.launched(turn)? {
                return Ok(());
            }
            // Lane mail is the lead's: a subagent's turn end is handed none.
            if *arm == Arm::Stop && turn.caller != Caller::Lead {
                return Ok(());
            }
            let reader =
                mail_reader(turn, lane, vars).map_err(|(said, cause)| turn.refuse(said, &cause))?;
            (item.as_str(), reader, None)
        }
        None => {
            let Some((reader, gate)) = overseer_reader(turn, vars, arm, lane, &overseer_box)?
            else {
                return Ok(());
            };
            let item = overseer_box
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            (item, reader, Some(gate))
        }
    };
    let overseer = lane.item.is_none();
    let mailbox = Mailbox::new(reader);
    let peeked = mailbox.inbox_peek(item, &lane.root).map_err(|refusal| {
        let said = match &refusal {
            Refusal::Reply {
                cause: "envelope", ..
            } => Said::InboxEnvelope,
            Refusal::Reply { .. } => Said::InboxHeader,
            _ => Said::Inbox(status(&refusal)),
        };
        turn.refuse(said, &cause(&refusal))
    })?;
    // The reader's `--ack` stops short of an unread halt, so no answer here
    // consumes one: it stands until the lane runs the plain read named
    // here, which names the lane's root so it reads this mailbox from any
    // checkout the lane's shell is in.
    let halt = peeked
        .unread
        .iter()
        .map(|(_, envelope)| envelope)
        .find(|envelope| envelope.halt == Some(true));
    if peeked.unread.is_empty() || (*arm == Arm::Halt && halt.is_none()) {
        return Ok(());
    }
    // The record that names the lane's lead could not be read: the lines
    // are handed to no one.
    if let Seat::Unread(cause) = &turn.seat {
        let cause = cause.clone();
        return Err(turn.refuse(Said::LaneRecord, &cause));
    }
    let command = halt.map(|_| read_command(mailbox.cli(), item, &lane.root));
    if *arm == Arm::Halt {
        let (Some(halt), Some(command)) = (halt, command) else {
            return Ok(());
        };
        // A subagent is never passed the read, which would clear the lead's
        // halt; a caller the payload leaves unknown is, since it may be the
        // lead whose record could not be written.
        if turn.caller != Caller::Subagent {
            let call = payload
                .command()
                .map_err(|invalid| turn.refuse(Said::PayloadInvalid, &invalid.0))?;
            if call == command {
                return Err(turn.pass());
            }
        }
        let said = Said::Halt {
            id: halt.id().to_owned(),
            text: halt.text.clone().unwrap_or_default(),
            caller: turn.caller,
            command,
        };
        return Err(turn.refuse(said, ""));
    }
    let count = peeked.unread.len();
    let advisory = if overseer
        && peeked
            .unread
            .iter()
            .any(|(_, envelope)| takes_advisory(envelope))
    {
        overseer_advisory(turn, vars, lane).unwrap_or_default()
    } else {
        String::new()
    };
    let lines = delivery_lines(&peeked.unread, &advisory);
    let command = command.filter(|_| turn.caller == Caller::Lead);
    let unread = if overseer {
        Said::OverseerUnread {
            count,
            lines,
            command,
        }
    } else {
        Said::Unread {
            count,
            lines,
            command,
        }
    };
    let ack = Box::new(Ack {
        reader: mailbox.cli().to_path_buf(),
        item: item.to_owned(),
        root: lane.root.clone(),
        count: peeked.count,
        gate,
    });
    let Some(event) = arm.context_event() else {
        turn.ack = Some(ack);
        return Err(turn.refuse(unread, ""));
    };
    // On Copilot a custom subagent's finished call hands its context to the
    // subagent's own model, so a caller no lead record names is handed
    // nothing and the lines wait for the lead's turn end.
    if turn.caller == Caller::Unknown {
        let session = if payload.session.is_empty() {
            "none"
        } else {
            &payload.session
        };
        turn.note(&Said::CallUnrecorded(session.to_owned()), "");
        return Err(turn.pass());
    }
    let text = unread.text("");
    if payload.ack_by_caller {
        let argv = ack.caller_argv();
        return Err(hand_over(turn, event, &text, argv.as_deref(), None));
    }
    let prompt_on_copilot = turn.harness == Harness::Copilot && *arm == Arm::Prompt;
    Err(hand_over(
        turn,
        event,
        &text,
        None,
        (!prompt_on_copilot).then_some(ack),
    ))
}

/// An envelope that holds a question for the owner: an ask, a notice with
/// choices, or a batch forwarding either.
fn takes_advisory(envelope: &Envelope) -> bool {
    let question = |kind: &str, options: bool| kind == "ask" || (kind == "notice" && options);
    question(envelope.kind(), !envelope.options.is_empty())
        || envelope
            .forwarded
            .iter()
            .any(|row| question(&row.kind, row.options))
}

fn overseer_advisory(turn: &mut Turn, vars: &Vars, lane: &Lane) -> Option<String> {
    let settings = super::marks::marks_settings(turn, &lane.root, vars.private_env).ok()?;
    let path = settings
        .roots
        .project
        .join(settings.overseer_mail_advisory_file?);
    // A named pipe or device can wait for a writer instead of yielding text.
    if !std::fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn delivery_lines(unread: &[(String, Envelope)], advisory: &str) -> String {
    let mut lines = String::new();
    for (line, envelope) in unread {
        if !lines.is_empty() && !lines.ends_with('\n') {
            lines.push('\n');
        }
        lines.push_str(line);
        if !advisory.is_empty() && takes_advisory(envelope) {
            lines.push('\n');
            lines.push_str(advisory);
        }
    }
    lines
}

/// A launched lane's harness question tool, refused after the halt arm has
/// had its say, so a halted lane meets its halt first. A lane asks its
/// overseer only through lane mail; a subagent's call is refused without
/// the commands, since lane mail is the lead's.
pub(super) fn question_tool_check(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    payload: &Payload,
) -> Flow {
    let Some(item) = &lane.item else {
        return Ok(());
    };
    if !QUESTION_TOOLS.contains(&payload.tool.as_str()) || !lane.launched(turn)? {
        return Ok(());
    }
    let route = (turn.caller != Caller::Subagent).then(|| routes(turn, lane, vars, item).ask);
    let said = Said::QuestionTool {
        tool: payload.tool.clone(),
        route,
    };
    Err(turn.refuse(said, ""))
}

/// The idle judge: a bound writing Codex lead with validation or a landing open
/// continues until that work closes or a halt stands. Otherwise, a lane
/// lead's turn end that reported nothing since the
/// last judged one is held once. A report is an ask or a notice the lane
/// sent, counted against the record, or a status file update; a halt
/// standing passes; a handoff record ends the run before this judge. A turn
/// end this judge already held, or any continued one on Pi, whose carrier
/// runs no further request after a continued turn, tells the overseer
/// through the lane's own mailbox instead and ends. A gap in the reader,
/// the listing or the record passes the turn end unjudged, since nothing
/// the lane does at its turn end repairs its mailbox, and so does a lane
/// record that cannot say who the lane's lead is.
pub(super) fn idle_check(
    turn: &mut Turn,
    vars: &Vars,
    arm: &Arm,
    lane: &Lane,
    continued: bool,
) -> Flow {
    let Some(item) = &lane.item else {
        return Ok(());
    };
    if *arm != Arm::Stop || turn.caller != Caller::Lead || !lane.launched(turn)? {
        return Ok(());
    }
    if let Seat::Unread(cause) = &turn.seat {
        let cause = cause.clone();
        turn.note(&Said::LaneRecord, &cause);
        return Ok(());
    }
    let Ok(reader) = mail_reader(turn, lane, vars) else {
        return Ok(());
    };
    let mailbox = Mailbox::new(reader);
    let events = match mailbox.events_of(item, &lane.root) {
        Ok(events) => events,
        Err(refusal @ Refusal::Reply { .. }) => {
            turn.note(&Said::EventsEnvelope, &cause(&refusal));
            return Ok(());
        }
        Err(refusal) => {
            turn.note(&Said::Events(status(&refusal)), &cause(&refusal));
            return Ok(());
        }
    };
    let sent = events
        .iter()
        .filter(|e| e.mailbox.as_deref() == Some("to-overseer"))
        .filter(|e| matches!(e.kind(), "ask" | "notice"))
        .count();
    let halted = standing_halt(&events);
    let open = if turn.harness == Harness::Codex
        && !halted
        && !marker::checkout(&lane.root)
            .and_then(|checkout| {
                marker::read_only_record(&marker::read_only_path(&checkout.git_dir))
            })
            .is_ok_and(|record| record == ReadOnlyRecord::Held)
    {
        let work = open_work(turn, vars, lane, item)
            .map_err(|cause| turn.refuse(Said::WorkflowUnreadable, &cause))?;
        if let Some(work @ (OpenWork::Validation(_) | OpenWork::Restacked(_))) = work {
            return Err(turn.refuse(Said::WorkflowOpen(work), ""));
        }
        work
    } else {
        None
    };
    let status_file = crate::state::status_file(&lane.root, item);
    let record = Record {
        path: lane.mail_root.join(item).join("sent-count"),
        status: status_state(turn, &status_file),
    };
    let Some(recorded) = record.read() else {
        turn.note(&Said::IdleRecord(record.path.clone()), "");
        record.write(turn, Said::IdleUnrecorded, sent, false);
        return Ok(());
    };
    // A count other than the recorded one is a send since the last judged
    // turn end; a smaller one is a mailbox replaced under the record. A
    // status file removed or unreadable is no report.
    let reported = sent.to_string() != recorded.count
        || record
            .status
            .as_ref()
            .is_some_and(|state| Some(state) != recorded.status.as_ref());
    if reported {
        record.write(turn, Said::IdleUnrecorded, sent, false);
        return Ok(());
    }
    if halted {
        if recorded.held {
            record.write(turn, Said::IdleUnrecorded, sent, false);
        }
        return Ok(());
    }
    // The flag says a stop hook's refusal continued this turn, not whose:
    // the recorded hold says it was this judge's. A turn another hook
    // continued is held as a fresh one, and the hold bounds the loop at
    // one more turn.
    if continued && (recorded.held || turn.harness == Harness::Pi) {
        let open = if turn.harness == Harness::Codex {
            Ok(open)
        } else {
            open_work(turn, vars, lane, item)
        };
        idle_notice(turn, &mailbox, lane, item, &record, sent, open);
        return Ok(());
    }
    if !record.write(turn, Said::IdleHoldUnrecorded, sent, true) {
        return Ok(());
    }
    let said = Said::Idle {
        item: item.clone(),
        routes: Box::new(routes(turn, lane, vars, item)),
        status_file,
    };
    Err(turn.refuse(said, ""))
}

/// The overseer told through the lane's own mailbox, as a notice from the
/// lane, that a continued turn reported nothing; it lands in the lane's
/// outbound box, so the record counts it.
fn idle_notice(
    turn: &mut Turn,
    mailbox: &Mailbox,
    lane: &Lane,
    item: &str,
    record: &Record,
    sent: usize,
    open: Result<Option<OpenWork>, String>,
) {
    let identity = work_detail(open);
    let text = Said::LaneIdle(item.to_owned()).text(&identity);
    let noticed = match Scratch::holding(&text) {
        Ok(scratch) => mailbox.notice(item, &lane.root, &scratch.0, None),
        Err(cause) => {
            turn.note(&Said::IdleNoticeUnsent("unwritten".to_owned()), &cause);
            return;
        }
    };
    let count = match noticed {
        Ok(Noticed::Sent { .. }) => sent + 1,
        // The same notice already stood there, counted in `sent`.
        Ok(Noticed::Repeated { .. }) => sent,
        Err(refusal) => {
            turn.note(&Said::IdleNoticeUnsent(status(&refusal)), &cause(&refusal));
            return;
        }
    };
    record.write(turn, Said::IdleNoticeUnrecorded, count, false);
    turn.note(&Said::IdleNotice(item.to_owned()), "");
}

/// The lane's live run, its pending restack, or the open workflow round
/// recorded for its checkout. A round alone is context for a notice.
#[allow(
    clippy::disallowed_methods,
    reason = "the bound lane's item snapshot for the stop answer and notice, read without writes"
)]
fn open_work(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    item: &str,
) -> Result<Option<OpenWork>, String> {
    if let Some((dir, _)) = files::live_for_stop(&lane.root).map_err(|e| e.to_string())? {
        return Ok(Some(OpenWork::Validation(dir)));
    }
    let settings = super::marks::marks_settings(turn, &lane.root, vars.private_env)?;
    let path = state::item_path(&settings.state_dir, item);
    let result: crate::error::Result<_> = (|| {
        let Some(snapshot) = state::load(&path)? else {
            return Ok(None);
        };
        if let Some(head) = crate::ops::push::open_restack(&snapshot.doc, item, &lane.root)? {
            return Ok(Some(OpenWork::Restacked(head)));
        }
        let state = snapshot.view::<ItemState>(&path)?;
        Ok(state.stages.into_iter().rev().find_map(|stage| {
            (stage.end.is_none() && stage.superseded != Some(true)).then_some(OpenWork::Round {
                id: stage.round_id?,
                kind: stage.kind.word(),
            })
        }))
    })();
    result.map_err(|e| e.to_string())
}

fn work_detail(work: Result<Option<OpenWork>, String>) -> String {
    match work {
        Ok(Some(work)) => work.identity(),
        Ok(None) => String::new(),
        Err(cause) => format!("workflow-open=unreadable {cause}"),
    }
}

/// The overseer told through the lane's own mailbox, as a notice from the
/// lane, that the lane stopped at the handoff mark it was told at under
/// `told`, the line its turn end met under it. A send that fails is said;
/// the turn ends either way.
pub(super) fn stop_notice(turn: &mut Turn, vars: &Vars, lane: &Lane, told: &str, line: &str) {
    let Some(item) = &lane.item else {
        return;
    };
    let reader = match mail_reader(turn, lane, vars) {
        Ok(reader) => reader,
        Err((said, cause)) => {
            turn.note(&said, &cause);
            return;
        }
    };
    let said = Said::LaneStopped {
        item: item.clone(),
        told: told.to_owned(),
    };
    let mut text = said.text(line);
    let detail = work_detail(open_work(turn, vars, lane, item));
    if !detail.is_empty() {
        text.push('\n');
        text.push_str(&detail);
    }
    let noticed = match Scratch::holding(&text) {
        Ok(scratch) => Mailbox::new(reader).notice(item, &lane.root, &scratch.0, None),
        Err(cause) => {
            turn.note(&Said::StopNoticeUnsent("unwritten".to_owned()), &cause);
            return;
        }
    };
    if let Err(refusal) = noticed {
        turn.note(&Said::StopNoticeUnsent(status(&refusal)), &cause(&refusal));
    }
}

/// The lane's last judged turn end: the count of asks and notices it had
/// sent, whether this judge held it, and the status file's state then,
/// one line `COUNT[ held][ status=STATE]` in the lane's mailbox directory.
struct Record {
    path: PathBuf,
    /// The status file's state now; `None` where it stands nowhere or
    /// could not be read.
    status: Option<String>,
}

/// What a [`Record`] holds.
struct Recorded {
    count: String,
    held: bool,
    status: Option<String>,
}

impl Record {
    /// The record, a count of none where none stands; `None` where what
    /// stands is no plain file holding the line's form.
    fn read(&self) -> Option<Recorded> {
        let Ok(meta) = std::fs::symlink_metadata(&self.path) else {
            return Some(Recorded {
                count: "0".to_owned(),
                held: false,
                status: None,
            });
        };
        if !meta.is_file() {
            return None;
        }
        let text = std::fs::read_to_string(&self.path).ok()?;
        let line = text.lines().next().unwrap_or_default();
        let mut words = line.split(' ').filter(|word| !word.is_empty());
        let count = words.next().unwrap_or_default().to_owned();
        let mut held = false;
        let mut status = None;
        for word in words {
            match word.strip_prefix("status=") {
                Some(state) if status.is_none() && is_state(state) => {
                    status = Some(state.to_owned());
                }
                None if word == "held" && !held && status.is_none() => held = true,
                _ => return None,
            }
        }
        whole_number(&count).then_some(Recorded {
            count,
            held,
            status,
        })
    }

    /// Write `count`, the hold where `held` and the status state, beside
    /// the record and renamed over it, so a reader never meets a half
    /// written count. What stands there in another form than a plain file
    /// is left, and `said` reports it, as it reports a write that failed.
    #[allow(
        clippy::disallowed_methods,
        reason = "the idle judge's one record, the lane's sent count in its own mailbox directory, which no workflow record holds"
    )]
    fn write(&self, turn: &mut Turn, said: fn(PathBuf) -> Said, count: usize, held: bool) -> bool {
        if std::fs::symlink_metadata(&self.path).is_ok_and(|meta| !meta.is_file()) {
            turn.note(&said(self.path.clone()), "");
            return false;
        }
        let mut line = count.to_string();
        if held {
            line.push_str(" held");
        }
        if let Some(state) = &self.status {
            line.push_str(&format!(" status={state}"));
        }
        line.push('\n');
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(format!(".{}", std::process::id()));
        let tmp = PathBuf::from(tmp);
        let written = std::fs::write(&tmp, &line).and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            turn.note(&said(self.path.clone()), &e.to_string());
            return false;
        }
        true
    }
}

/// The status file's state: its device, inode, size and modification time
/// to the nanosecond, so a rewrite within the same second and a replacement
/// both read as an update. A link or anything but a plain file is reported
/// and read as no state, as is one whose metadata cannot be read.
fn status_state(turn: &mut Turn, file: &Path) -> Option<String> {
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            turn.note(&Said::IdleStatus(file.to_path_buf()), &e.to_string());
            None
        }
        Ok(meta) if !meta.is_file() => {
            turn.note(
                &Said::IdleStatus(file.to_path_buf()),
                "The lane status file must be a regular file, with no symbolic link at the file itself.",
            );
            None
        }
        Ok(meta) => Some(format!(
            "{}+{}+{}+{}+{}",
            meta.dev(),
            meta.ino(),
            meta.size(),
            meta.mtime(),
            meta.mtime_nsec()
        )),
    }
}

/// A status state as the record holds it: one word, only ever compared.
fn is_state(state: &str) -> bool {
    !state.is_empty()
        && state
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'/' | b'='))
}

/// Digits with no leading zero, or `0`.
fn whole_number(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'))
}

/// The mailbox reader the settings name (`LANE_MAIL_CLI`, else the mailbox
/// package of the lane's own install), where it is an executable.
fn mail_reader(turn: &mut Turn, lane: &Lane, vars: &Vars) -> Result<PathBuf, (Said, String)> {
    let settings = super::marks::marks_settings(turn, &lane.root, vars.private_env)
        .map_err(|cause| (Said::ReaderUnsettled, cause))?;
    let cli = settings.lane_mail_cli;
    let executable = std::fs::metadata(&cli)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
    if !executable {
        return Err((Said::Reader(cli), String::new()));
    }
    Ok(cli)
}

/// The reader of the checkout's overseer mailbox `overseer_box`, and the
/// binding its acknowledgement is judged on again, where this session is
/// its one reader: its lead's or an unknown caller's, at any arm
/// but a tool call (a halt there halts no one, by the reader's own
/// contract), with a file in the box, its reader installed, the fleet
/// record binding this session, no open transfer and no live watch holding
/// that fleet. `lane-mail peer send --repo` lands a note there for the
/// checkout's controller. A session the owner opened there for other work is no
/// controller, so it is handed nothing; a live watch reads the box itself.
/// Whether a watch holds the fleet that cannot be settled is refused under
/// `fleet-state=`, since reading the box then could take a live watch's
/// mail, and passing could leave the checkout's mail unread.
fn overseer_reader(
    turn: &mut Turn,
    vars: &Vars,
    arm: &Arm,
    lane: &Lane,
    overseer_box: &Path,
) -> Flow<Option<(PathBuf, Gate)>> {
    // A subagent is no reader either: its role carries no binding.
    if *arm == Arm::Halt {
        return Ok(None);
    }
    if std::fs::symlink_metadata(overseer_box.join("to-lane.jsonl")).is_err() {
        return Ok(None);
    }
    let Ok(reader) = mail_reader(turn, lane, vars) else {
        return Ok(None);
    };
    let role = Rc::clone(&turn.role);
    let Binding::Bound(controller) = &role.binding else {
        return Ok(None);
    };
    let fleet = &controller.fleet;
    match binds(fleet, &controller.recorded) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(cause) => {
            turn.stderr.push_str(&format!("{cause}\n"));
            return Ok(None);
        }
    }
    let gate = Gate {
        fleet: fleet.clone(),
        recorded: controller.recorded.clone(),
    };
    match watch_live(fleet) {
        Ok(true) => Ok(None),
        Ok(false) => Ok(Some((reader, gate))),
        Err((path, cause)) => Err(turn.refuse(Said::FleetState(path), &cause)),
    }
}

/// Whether the fleet record at `fleet` binds the controller member
/// `recorded` with no transfer open. The binding and the transfer are
/// judged on one snapshot: the role read may still name the predecessor
/// after publication.
fn binds(fleet: &Path, recorded: &Value) -> agent_runtime::Result<bool> {
    let view = fleet_view(fleet)?;
    let recorded =
        serde_json::from_value(recorded.clone()).map_err(|source| agent_runtime::Error::Json {
            path: fleet.to_path_buf(),
            source,
        })?;
    Ok(view.overseer == Some(recorded)
        && !view
            .intents
            .iter()
            .any(|intent| intent.op == EffectOp::RequestTransfer && intent.open()))
}

/// Whether a live watch holds the fleet record at `fleet`: its claim names
/// this record and its process runs under the identity it recorded. A
/// directory that does not resolve holds no claim; a claim that cannot be
/// read, or whose process cannot be judged, is the claim's path and the
/// cause, never an absent claim.
fn watch_live(fleet: &Path) -> Result<bool, (PathBuf, String)> {
    let Ok(paths) = claim::Paths::of(fleet) else {
        return Ok(false);
    };
    let held = claim::read(&paths).map_err(|e| (paths.pid.clone(), e.to_string()))?;
    let Some(held) = held else {
        return Ok(false);
    };
    match claim::read_live(&held) {
        Reading::Live(_) => Ok(true),
        Reading::Gone => Ok(false),
        Reading::Unreadable { cause } => Err((paths.pid, cause.to_owned())),
    }
}

/// The plain read that acknowledges a halt, as the lead runs it.
fn read_command(reader: &Path, item: &str, root: &Path) -> String {
    format!(
        "{} inbox --item {} --root {}",
        shell_quoted(reader),
        shell_quoted(Path::new(item)),
        shell_quoted(root)
    )
}

/// The routes a refusal names, through the lane's reader where it
/// resolves and by the verb's name where it does not: the route is the
/// rule, and the gap in the install has its own line at the mail check.
fn routes(turn: &mut Turn, lane: &Lane, vars: &Vars, item: &str) -> Routes {
    let asker = mail_reader(turn, lane, vars).unwrap_or_else(|_| PathBuf::from("lane-mail"));
    let (asker, item, root) = (
        shell_quoted(&asker),
        shell_quoted(Path::new(item)),
        shell_quoted(&lane.root),
    );
    Routes {
        ask: format!(
            "  {asker} ask --item {item} --root {root} --file [PATH]\n  {asker} wait --item {item} --root {root} --id [MSGID]"
        ),
        inbox: format!("  {asker} inbox --item {item} --root {root}"),
        notice: format!("  {asker} notice --item {item} --root {root} --file [PATH]"),
    }
}

/// The context answer for `text` under `event`, with the cursor move made
/// once it is written; one that cannot be written is refused as the arm
/// refuses, so nothing meant to be handed over passes as handed. The
/// controller's notice of the same call rides ahead of the mail and is
/// recorded told, as a refusal carries it, so mail never withholds it.
fn hand_over(
    turn: &mut Turn,
    event: &str,
    text: &str,
    kendex_ack: Option<&[String]>,
    ack: Option<Box<Ack>>,
) -> Answer {
    let mut stderr = std::mem::take(&mut turn.stderr);
    let text = match turn.notice.take() {
        Some(notice) => {
            stderr.push_str(&notice.text);
            stderr.push('\n');
            notice.told();
            format!("{}\n{text}", notice.text)
        }
        None => text.to_owned(),
    };
    Answer {
        stdout: answer::context(turn.harness, event, &text, kendex_ack),
        stderr,
        code: 0,
        ack,
        unwritten: Some(answer::refusal(turn.harness, turn.arm.as_ref(), "").1),
    }
}

/// The exit status a refusal of the reader names, or the word for a run
/// that gave none.
fn status(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Exit {
            status: Some(code), ..
        } => code.to_string(),
        Refusal::Exit { status: None, .. } => "signal".to_owned(),
        Refusal::NotStarted { .. } => "unstarted".to_owned(),
        Refusal::Unanswered { .. } => "unanswered".to_owned(),
        Refusal::Reply { cause, .. } => format!("reply-{cause}"),
    }
}

/// The reader's own words for a refusal, for the line under the key.
fn cause(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Exit { stderr, .. } => stderr.clone(),
        Refusal::NotStarted { cause, .. } | Refusal::Unanswered { cause, .. } => cause.clone(),
        Refusal::Reply { line, .. } => line.clone(),
    }
}

/// The idle notice's text as the file the mailbox's `notice` reads,
/// removed when the send returns.
struct Scratch(PathBuf);

impl Scratch {
    #[allow(
        clippy::disallowed_methods,
        reason = "the idle notice's text, written once for the mailbox's own notice to read; removed when the send returns"
    )]
    fn holding(text: &str) -> Result<Scratch, String> {
        let path =
            std::env::temp_dir().join(format!("lane-mail-check-idle.{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, format!("{text}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    #[allow(
        clippy::disallowed_methods,
        reason = "the idle notice's text removed once the send returns"
    )]
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
