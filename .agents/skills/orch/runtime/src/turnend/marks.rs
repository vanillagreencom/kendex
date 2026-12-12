//! The handoff marks a launched lane's lead is judged on: the context mark
//! at its turn end, and the context mark less the attached-agent reserve at
//! an attached launch, the bound overseer's launch beside it. A lane whose handoff record already stands is
//! handing itself off and is never held here. The reading is the one
//! agent-runtime's reader takes of the session's own file, recorded to the
//! lane's mailbox for the watch and the report, and judged by the one judge
//! of a reading, `watch::overseer::lane_marks`, under this checkout's
//! settings.

use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agent_runtime::clock;
use agent_runtime::context::{self, Usage};
use serde_json::{Value, json};

use super::agents::{self, Deadline, Roster, State};
use super::answer::{Harness, Said};
use super::controller;
use super::identity::{Lane, shell_quoted};
use super::model;
use super::payload::{Caller, Invalid, Leads, Payload};
use super::role;
use super::{Answer, Arm, Flow, Turn, Vars};
use crate::marker::CONTEXT_RECORD;
use crate::ops::store::handoff_standing;
use crate::settings::{self, Flags, HANDOFF_AGENT_RESERVE_KEY, Settings};
use crate::watch::context::{CodexContextMark, ContextRecord};
use crate::watch::mail::overseer_dir;
use crate::watch::overseer::{
    ContextRule, ContextSample, handoff_judgment, lane_marks, plain_window_mark, scripts_dir,
};

/// The most an unset attached-launch reserve keeps, and all it keeps on a
/// reading with no window.
const RESERVE_CEILING: u64 = 150_000;

/// An unset reserve's share of the reading's plain window mark, as a
/// divisor: a sixth gives a 1000000-token window's 900000 mark the
/// ceiling, so a window that size or larger keeps the full reserve, and a
/// smaller one, a Copilot capacity of 128000 among them, keeps room below
/// its mark in proportion rather than a reserve past its whole window.
const RESERVE_SHARE: u64 = 6;

/// The attached-launch reserve as the setting names it.
#[derive(Clone, Copy)]
pub(super) enum Reserve {
    /// The setting's whole number, applied as written.
    Set(u64),
    /// Unset: a share of the reading's plain window mark.
    Scaled,
}

impl Reserve {
    /// The tokens this reserve keeps on a reading of `window` under the
    /// context share `pct`.
    fn tokens(self, window: Option<u64>, pct: u32) -> u64 {
        match self {
            Self::Set(tokens) => tokens,
            Self::Scaled => plain_window_mark(window, pct).map_or(RESERVE_CEILING, |mark| {
                (mark / RESERVE_SHARE).min(RESERVE_CEILING)
            }),
        }
    }
}

const AGENT_INSTRUCTION: &str = "Take no new work. Let each running command finish and return before succession. Wait for each attached subagent this session launched to return in this turn before normal succession. Use the harness wait or result tool; another Stop refusal alone is not a wait. If the session cannot wait, name each unfinished agent, its known output path, and any unknown state in the existing handoff. The successor reads available agent output before repeating its task.";

const DETACHED_ROUTE: &str = "lane-mail-check: detached-route=orch-job-runner\nUse the orch job runner described in waiter-launch.md, Launch, or a separate session for work that must survive this session.";

/// The gap of a session no source measures: no reader of its own answered
/// and its own record holds no figure.
const CONTEXT_UNMEASURABLE: &str = "context-unmeasurable";

/// What one read of the session's own file took.
pub(super) enum Reading {
    Measured {
        tokens: u64,
        window: Option<u64>,
        model: String,
    },
    /// A usage line stands that the adapter does not read.
    Unread,
    /// No reading, with the gap that names why where one does.
    None(Option<&'static str>),
    /// Copilot flagged this session's automatic compaction: past the mark
    /// whatever a reading says.
    Compacted,
}

/// Whose marks a judgement reads: the seat decides where the reading is
/// recorded and the hand-over a refusal names.
pub(super) enum Seat {
    /// A launched lane's lead, recorded under its item's mailbox.
    Lane,
    /// The fleet's controller. A tmux pane can be passed to the successor
    /// command. Herdr uses a fleet handoff and manual restart.
    Overseer {
        key: String,
        pane: Option<String>,
        home: String,
    },
    /// A managed Jarvis session: its own succession clears a reached mark,
    /// and any other gap is said and passed, since retiring the session
    /// cannot clear it. Its reading is recorded only where the fleet record
    /// binds it, under `key`, in the overseer mailbox; unbound, it reads
    /// nothing there, and its Copilot reading comes from its lead record.
    Jarvis {
        key: Option<String>,
        home: PathBuf,
        /// The installed Jarvis package's scripts directory.
        scripts: PathBuf,
    },
}

/// One session's judgement: its item, its settings, the state file its
/// handoff is recorded in and the mailbox its reading is recorded in.
pub(super) struct Judge<'a> {
    lane: &'a Lane,
    item: &'a str,
    vars: &'a Vars,
    payload: &'a Payload,
    pub(super) settings: Settings,
    /// The state file the handoff read named.
    file: PathBuf,
    pub(super) mailbox: PathBuf,
    seat: Seat,
    /// The capacity source of the reading taken, where it names one; the
    /// handoff record's context carries it.
    source: Cell<Option<&'static str>>,
    /// The compaction limit this Codex session's settings establish.
    compaction_limit: Cell<Option<u64>>,
    /// Whether the reading found a flagged automatic compaction.
    compacted: Cell<bool>,
}

/// Where a gate leaves a judgement: judged; no lane a mark is judged for;
/// or a lane whose handoff record stands, which nothing here may hold.
enum Gate<'a> {
    Judge(Box<Judge<'a>>),
    NoMark,
    Stands,
}

/// The lane's own context mark at its turn end, then its account mark
/// where the context mark held nothing. A session that is no launched
/// lane's lead, and a lane whose handoff record stands, meets no mark here;
/// the overseer's marks are judged elsewhere.
pub(super) fn handoff_check(
    turn: &mut Turn,
    arm: &Arm,
    lane: &Lane,
    vars: &Vars,
    payload: &Payload,
) -> Flow {
    if *arm != Arm::Stop || turn.caller != Caller::Lead {
        return Ok(());
    }
    if lane.item.is_none() {
        return controller::turn_end(turn, lane, vars, payload);
    }
    let gate = mark_gate(turn, lane, vars, payload)?;
    if !matches!(gate, Gate::NoMark) {
        model::reset(turn, vars, lane, payload);
    }
    let judge = match gate {
        Gate::Judge(judge) => judge,
        Gate::NoMark => return Ok(()),
        Gate::Stands => return Err(turn.pass()),
    };
    let held = lane_holds(turn, &judge, lane, vars, payload);
    judge.told_once(turn, held)
}

/// A launched lane's marks past its gate: every turn end they hold is held
/// with the handoff that clears it.
fn lane_holds(turn: &mut Turn, judge: &Judge, lane: &Lane, vars: &Vars, payload: &Payload) -> Flow {
    let pct = judge.context_share(turn)?;
    let mailbox = judge.mailbox.clone();
    let model = match judge.read_and_record(turn, &mailbox)? {
        Reading::Measured {
            tokens,
            window,
            model,
        } => {
            let marks = judge.judged_marks(turn, tokens, window, None)?;
            match marks["context"].as_str() {
                Some("due") => {
                    let decision = marks["context_decision"].clone();
                    let cap = decision_cap(&decision);
                    let codex_mark = decision["context_mark_tokens"].as_u64();
                    let instruction = judge.handoff_instruction(turn, decision)?;
                    let said = Said::Context {
                        tokens,
                        window,
                        cap,
                        mark: pct,
                        codex_mark,
                        instruction,
                    };
                    return Err(turn.refuse(said, ""));
                }
                Some("room") => {}
                _ => {
                    let named = if model.is_empty() {
                        harness_word(turn.harness).to_owned()
                    } else {
                        model.clone()
                    };
                    turn.note(&Said::WindowUnread(named), "");
                }
            }
            model
        }
        Reading::Unread => {
            turn.note(&Said::UsageUnread(payload.transcript.clone()), "");
            String::new()
        }
        Reading::None(gap) => {
            if gap == Some(CONTEXT_UNMEASURABLE) {
                judge.record_gap(turn, &mailbox, CONTEXT_UNMEASURABLE);
            }
            String::new()
        }
        Reading::Compacted => {
            let instruction = judge.handoff_instruction(turn, Value::Null)?;
            return Err(turn.refuse(Said::Compacted { instruction }, ""));
        }
    };
    model::account_mark(turn, judge, lane, vars, &model)
}

/// The record, in a judgement's mailbox directory, of the native sessions
/// told at a handoff mark: one session id a line, `none` for a payload
/// naming none. A headroom reset wait has its own line with the reset
/// appended, so it cannot consume the session's handoff refusal.
const TOLD_RECORD: &str = "handoff-told";

/// `session` added to the told record at `path`.
#[allow(
    clippy::disallowed_methods,
    reason = "the told record's one append, a line naming the session a handoff mark's hold was given to"
)]
fn record_told(path: &Path, session: &str) -> Result<(), String> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(format!("{session}\n").as_bytes())
        .map_err(|e| e.to_string())
}

/// The harness and tool names an attached launch is made with. Codex
/// writes a tool name as its canonical name or a configured namespace
/// before it, so its launches match by suffix.
fn attached_launch(harness: Harness, tool: &str) -> bool {
    match harness {
        Harness::Claude => tool == "Agent",
        Harness::Codex => tool.ends_with("spawn_agent") || tool.ends_with("followup_task"),
        Harness::Pi => matches!(tool, "subagent" | "delegate_subagent"),
        Harness::Copilot => matches!(tool, "task" | "Agent" | "Task"),
        Harness::Unlisted => false,
    }
}

pub(super) fn checks_attached_launch(
    turn: &Turn,
    lane: &Lane,
    vars: &Vars,
    payload: &Payload,
) -> bool {
    // Copilot's lead cache may be absent. For a Herdr overseer the fleet
    // record and live foreground can still prove a launch caller.
    (turn.caller == Caller::Lead
        || turn.caller == Caller::Unknown
            && turn.harness == Harness::Copilot
            && lane.item.is_none()
            && (vars.herdr_terminal || vars.managed_herdr.is_some()))
        && attached_launch(turn.harness, &payload.tool)
}

/// An attached launch by a launched lane's lead or the bound overseer:
/// refused at the context mark, and at the mark less the reserve while an
/// attached agent may still be out. Only a launch tool pays for this read;
/// wait, result and handoff tools stay usable.
pub(super) fn attached_launch_check(
    turn: &mut Turn,
    lane: &Lane,
    vars: &Vars,
    payload: &Payload,
) -> Flow {
    if !checks_attached_launch(turn, lane, vars, payload) {
        return Ok(());
    }
    let judge = match mark_gate(turn, lane, vars, payload)? {
        Gate::Judge(judge) => judge,
        Gate::NoMark | Gate::Stands => return Ok(()),
    };
    judge.context_share(turn)?;
    let reserve = judge.agent_reserve(turn)?;
    let (tokens, window) = match judge.launch_reading(turn)? {
        Ok(reading) => reading,
        Err(gap) => return Err(judge.refuse_input(turn, gap)),
    };
    let marks = judge.judged_marks(turn, tokens, window, Some(reserve))?;
    let tool = &payload.tool;
    match marks["context"].as_str() {
        Some("due") => {
            let instruction = judge.handoff_instruction(turn, marks["context_decision"].clone())?;
            let said = Said::AgentLaunch {
                value: format!("{tool} tokens={tokens}"),
                instruction,
            };
            return Err(turn.refuse(said, ""));
        }
        Some("room") => {}
        _ => return Err(judge.refuse_input(turn, "context-unmeasured")),
    }
    let reserved = &marks["reserve"];
    match reserved["context"].as_str() {
        Some("room") => return Ok(()),
        Some("due") => {}
        _ => return Err(judge.refuse_input(turn, "context-unmeasured")),
    }
    let Roster { state, rows } = agents::roster(turn.harness, payload, &turn.deadline);
    let reserve = &reserved["context_decision"]["reserve_tokens"];
    let value = format!("{tool} tokens={tokens} reserve={reserve}");
    let said = match state {
        State::None => return Ok(()),
        State::Out => Said::AgentReserve {
            value,
            rows,
            codex: turn.harness == Harness::Codex,
        },
        // No wait clears a roster that cannot be read: a lane is named its
        // handoff record, which stands at any reading, and the overseer no
        // succession, which refuses below the plain mark.
        State::Unknown => Said::AgentUnobserved {
            value,
            rows,
            instruction: match judge.seat {
                Seat::Overseer { .. } => String::new(),
                Seat::Lane | Seat::Jarvis { .. } => {
                    judge.handoff_instruction(turn, reserved["context_decision"].clone())?
                }
            },
        },
    };
    Err(turn.refuse(said, ""))
}

/// The gap a lane's record names where a tool call bound it: no reading is
/// taken there.
const TOOL_CALL_GAP: &str = "tool-call";

/// A launched lane's record bound to this session at a tool call, wherever
/// the standing record names another session or none: the review admission
/// reads the session and its transcript from it, the lane naming neither,
/// so a lane that reaches review inside its first turn is bound. A record of
/// this session stands as it is; one that cannot be read is left to the
/// reader that refuses it; a write that fails is reported.
pub(super) fn session_record(turn: &mut Turn, lane: &Lane, vars: &Vars, payload: &Payload) -> Flow {
    let Some(item) = lane.item.as_deref() else {
        return Ok(());
    };
    if turn.caller != Caller::Lead || payload.session.is_empty() || !lane.launched(turn)? {
        return Ok(());
    }
    let mailbox = lane.mail_root.join(item);
    let path = mailbox.join(CONTEXT_RECORD);
    match std::fs::read_to_string(&path) {
        Ok(text) => match ContextRecord::parse(&text) {
            Ok(record) if record.session_id.as_deref() == Some(payload.session.as_str()) => {
                return Ok(());
            }
            Ok(_) => {}
            Err(_) => return Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Ok(()),
    }
    let nul = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let record = ContextRecord {
        harness: nul(harness_word(turn.harness)),
        tokens: None,
        window: None,
        model: None,
        capacity_source: None,
        codex: None,
        session_id: Some(payload.session.clone()),
        pane_key: role::pane_key(vars),
        transcript: nul(&payload.transcript),
        gap: Some(TOOL_CALL_GAP.to_owned()),
        at: Some(record_stamp()),
    };
    if let Err(cause) = record.write_to(&mailbox) {
        turn.note(&Said::ContextUnrecorded(path), &cause);
    }
    Ok(())
}

/// The settings and the standing handoff a launched lane's marks are judged
/// under, or at an attached launch the bound overseer's, under the fleet
/// item's. A lane no launch recorded, and any other session naming no lane
/// item, has no mark here. Settings that do not load and a handoff that
/// cannot be read pass a turn end with the gap reported, and refuse an
/// attached launch on that input. A Codex Stop leaves an unread item to
/// the workflow gate, which reads the failure after honoring any halt.
/// A lane's standing record passes both, the
/// overseer's only where it names this session.
fn mark_gate<'a>(
    turn: &mut Turn,
    lane: &'a Lane,
    vars: &'a Vars,
    payload: &'a Payload,
) -> Flow<Gate<'a>> {
    let halt = turn.arm == Some(Arm::Halt);
    let unanswered = |turn: &mut Turn, value: &str, cause: &str| {
        if halt {
            let instruction = format!("{DETACHED_ROUTE}\n{AGENT_INSTRUCTION}");
            let said = Said::AgentInput {
                value: value.to_owned(),
                instruction,
            };
            return turn.refuse(said, cause);
        }
        turn.note(&Said::HandoffUnanswered, cause);
        turn.pass()
    };
    let (item, seat) = match lane.item.as_deref() {
        Some(item) => {
            if !lane.launched(turn)? {
                return Ok(Gate::NoMark);
            }
            (item, Seat::Lane)
        }
        None => match controller::launch_seat(turn) {
            Ok(Some(seat)) => (OVERSEER_ITEM, seat),
            Ok(None) => return Ok(Gate::NoMark),
            Err((source, cause)) => {
                let cause = format!("{source}: {cause}");
                return Err(unanswered(turn, "controller-binding", &cause));
            }
        },
    };
    let settings = match marks_settings(turn, &lane.root, vars.private_env) {
        Ok(settings) => settings,
        Err(cause) => return Err(unanswered(turn, "unanswered", &cause)),
    };
    let (root, mailbox) = match &seat {
        Seat::Lane => (Some(lane.root.as_path()), lane.mail_root.join(item)),
        Seat::Overseer { .. } | Seat::Jarvis { .. } => (None, overseer_dir(&settings.roots.common)),
    };
    let standing = match handoff_standing(&settings.state_dir, item, root) {
        Ok(standing) => standing,
        Err(e) => return Err(unanswered(turn, "unanswered", &e.to_string())),
    };
    let judge = Judge {
        lane,
        item,
        vars,
        payload,
        settings,
        file: PathBuf::from(standing["file"].as_str().unwrap_or_default()),
        mailbox,
        seat,
        source: Cell::new(None),
        compaction_limit: Cell::new(None),
        compacted: Cell::new(false),
    };
    match standing["standing"].as_str() {
        Some("stands") if judge.handoff_ends(&standing["record"]) => Ok(Gate::Stands),
        Some("stands" | "none") => Ok(Gate::Judge(Box::new(judge))),
        _ if halt => Err(judge.refuse_input(turn, "unreadable")),
        _ if turn.harness == Harness::Codex && matches!(judge.seat, Seat::Lane) => Ok(Gate::NoMark),
        _ => {
            let file = judge.file.display().to_string();
            turn.note(&Said::HandoffUnreadable(file), "");
            Err(turn.pass())
        }
    }
}

/// This checkout's settings, read from the lane's root by the load every
/// verb takes, with the caller's environment and the command line's word on
/// the private env file; the load's notices are kept for the end of the
/// turn's answer.
pub(super) struct SettingsSnapshot {
    root: PathBuf,
    private_env: bool,
    read: Result<Settings, String>,
}

pub(super) fn marks_settings(
    turn: &mut Turn,
    root: &Path,
    private_env: bool,
) -> Result<Settings, String> {
    if let Some(snapshot) = &turn.settings
        && snapshot.root == root
        && snapshot.private_env == private_env
    {
        return snapshot.read.clone();
    }
    let read = read_settings(root, private_env);
    if let Ok(settings) = &read {
        turn.keep_skipped(settings);
    }
    turn.settings = Some(Box::new(SettingsSnapshot {
        root: root.to_owned(),
        private_env,
        read: read.clone(),
    }));
    read
}

fn read_settings(root: &Path, private_env: bool) -> Result<Settings, String> {
    let roots = agent_runtime::settings::roots(root).map_err(|e| e.to_string())?;
    let environment: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let flags = Flags {
        state_dir: None,
        private_env,
    };
    settings::load(&roots, &environment, &flags).map_err(|e| e.to_string())
}

/// The wall time a reading is recorded at, which the watch's stale rule
/// and the report compare with the session's rows.
#[allow(
    clippy::disallowed_methods,
    reason = "the context record's `at`, the wall time it was written, which its readers compare with wall-clock rows"
)]
pub(super) fn record_stamp() -> String {
    clock::now()
}

pub(super) fn harness_word(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Pi => "pi",
        Harness::Copilot => "copilot",
        Harness::Unlisted => "",
    }
}

/// The token cap a context decision was judged at, as a told line prints it.
pub(super) fn decision_cap(decision: &Value) -> String {
    decision["cap"]
        .as_u64()
        .map(|cap| cap.to_string())
        .unwrap_or_default()
}

impl<'a> Judge<'a> {
    /// The fleet controller's judgement under `settings`: its reading
    /// recorded in `mailbox` under its key, its handoff the fleet item's in
    /// `file`.
    pub(super) fn controller(
        lane: &'a Lane,
        vars: &'a Vars,
        payload: &'a Payload,
        settings: Settings,
        file: PathBuf,
        mailbox: PathBuf,
        seat: Seat,
    ) -> Judge<'a> {
        Judge {
            lane,
            item: OVERSEER_ITEM,
            vars,
            payload,
            settings,
            file,
            mailbox,
            seat,
            source: Cell::new(None),
            compaction_limit: Cell::new(None),
            compacted: Cell::new(false),
        }
    }

    /// Review admission outside a hook. In a lane, `mailbox` holds the
    /// reading and `file` names the handoff record.
    pub(super) fn admission(
        lane: &'a Lane,
        item: &'a str,
        vars: &'a Vars,
        payload: &'a Payload,
        settings: Settings,
        file: PathBuf,
        mailbox: PathBuf,
    ) -> Judge<'a> {
        Judge {
            lane,
            item,
            vars,
            payload,
            settings,
            file,
            mailbox,
            seat: Seat::Lane,
            source: Cell::new(None),
            compaction_limit: Cell::new(None),
            compacted: Cell::new(false),
        }
    }

    /// The key the reading is recorded under: the controller's alone.
    fn pane_key(&self) -> Option<String> {
        match &self.seat {
            Seat::Lane => None,
            Seat::Overseer { key, .. } => Some(key.clone()),
            Seat::Jarvis { key, .. } => key.clone(),
        }
    }

    /// The key the context record carries: a lane's own pane, so the review
    /// admission binds the record to the session at the caller's pane; the
    /// controller's key otherwise.
    fn record_key(&self) -> Option<String> {
        match &self.seat {
            Seat::Lane if self.lane.item.is_some() => role::pane_key(self.vars),
            Seat::Lane => None,
            Seat::Overseer { .. } | Seat::Jarvis { .. } => self.pane_key(),
        }
    }

    /// Whether a standing handoff ends this judgement: a lane's always, the
    /// overseer's only where it names this session, since a predecessor's
    /// record clears no successor.
    fn handoff_ends(&self, record: &Value) -> bool {
        match &self.seat {
            Seat::Overseer { key, .. } => {
                controller::handoff_mine(record, &self.payload.session, key)
            }
            Seat::Lane | Seat::Jarvis { .. } => true,
        }
    }

    /// The reading an attached launch is judged on, or the input that left
    /// it unjudged: the overseer's is its turn end's own read.
    fn launch_reading(&self, turn: &mut Turn) -> Flow<Result<(u64, Option<u64>), &'static str>> {
        if let Seat::Overseer { key, home, .. } = &self.seat {
            return controller::launch_read(turn, self, self.payload, home, key);
        }
        Ok(match self.read_and_record(turn, &self.mailbox)? {
            Reading::Measured { tokens, window, .. } => Ok((tokens, window)),
            Reading::Unread => Err("usage-unread"),
            Reading::None(gap) => Err(gap.unwrap_or("usage-absent")),
            Reading::Compacted => Err("usage-absent"),
        })
    }

    /// Whether the reading is recorded: a Jarvis session the fleet record
    /// does not bind keeps no record, since no watch reads one.
    fn records(&self) -> bool {
        match &self.seat {
            Seat::Lane => self.lane.item.is_some(),
            Seat::Overseer { .. } => true,
            Seat::Jarvis { key, .. } => key.is_some(),
        }
    }

    /// The mailbox this judgement reads its own records from: `mailbox`
    /// where it records there, none for a Jarvis session the fleet record
    /// does not bind, which neither writes nor reads the overseer's box.
    fn own_box<'m>(&self, mailbox: &'m Path) -> Option<&'m Path> {
        self.records().then_some(mailbox)
    }

    /// A refusal of the judgement: a Jarvis session is told the gap and
    /// passed, since its succession cannot clear an input it could not
    /// read.
    pub(super) fn refuse(&self, turn: &mut Turn, said: Said, cause: &str) -> Answer {
        match &self.seat {
            Seat::Jarvis { .. } => {
                turn.note(&Said::JarvisUnjudged(Box::new(said)), cause);
                turn.pass()
            }
            Seat::Lane | Seat::Overseer { .. } => turn.refuse(said, cause),
        }
    }

    /// A handoff mark's hold, given once per session. `held` is the turn
    /// end the marks judged: a hold is given where the told record does not
    /// yet name this session, and the session is recorded. A session already
    /// told ends the turn instead under `handoff-stopped`, and a lane's
    /// overseer is sent that fact: each forced turn costs the account it
    /// spends, and a session that did not hand off when told will not when
    /// told again. A record that cannot take the session still holds, and
    /// then only a continued turn (`stop_hook_active`) ends unheld.
    pub(super) fn told_once(&self, turn: &mut Turn, held: Flow) -> Flow {
        self.told_once_for(turn, held, None)
    }

    pub(super) fn told_headroom_wait(&self, turn: &mut Turn, answer: Answer, reset: &str) -> Flow {
        self.told_once_for(turn, Err(answer), Some(reset))
    }

    fn told_once_for(&self, turn: &mut Turn, held: Flow, reset: Option<&str>) -> Flow {
        let answer = match held {
            Err(answer) if answer.holds_stop() => answer,
            other => return other,
        };
        let Some(refused) = turn.refused.take() else {
            unreachable!("a turn end a mark holds is held by the turn's one refusal")
        };
        let path = self.mailbox.join(TOLD_RECORD);
        let session = match self.payload.session.as_str() {
            "" => "none",
            session => session,
        };
        let wait_key = reset.map(|reset| format!("{session}\t{reset}"));
        let session = wait_key.as_deref().unwrap_or(session);
        let told = std::fs::read_to_string(&path)
            .is_ok_and(|text| text.lines().any(|line| line == session));
        if !told {
            let unrecorded = match record_told(&path, session) {
                Ok(()) => return Err(answer),
                Err(cause) => Said::ToldUnrecorded(path).text(&cause),
            };
            if !self.payload.active {
                let mut answer = answer;
                answer.stderr.push_str(&unrecorded);
                answer.stderr.push('\n');
                return Err(answer);
            }
            turn.stderr.push_str(&unrecorded);
            turn.stderr.push('\n');
        }
        let notes = answer.stderr.get(..refused.notes).unwrap_or_default();
        turn.stderr.insert_str(0, notes);
        if reset.is_some() {
            let mut passed = turn.pass();
            passed.ack = answer.ack;
            return Err(passed);
        }
        let key = refused
            .line
            .split_once('=')
            .map_or(refused.line.as_str(), |(key, _)| key);
        turn.note(&Said::HandoffStopped(key.to_owned()), &refused.line);
        if matches!(self.seat, Seat::Lane) {
            super::mail::stop_notice(turn, self.vars, self.lane, key, &refused.line);
        }
        let mut passed = turn.pass();
        passed.ack = answer.ack;
        Err(passed)
    }

    /// The context mark's share, refused, as its token count is, on a value
    /// outside its form.
    pub(super) fn context_share(&self, turn: &mut Turn) -> Flow<u32> {
        let marks = &self.settings.marks;
        let (key, value) = match (&marks.context_pct.read, &marks.context_tokens.read) {
            (Ok(pct), Ok(_)) => return Ok(*pct),
            (Err(refused), _) | (Ok(_), Err(refused)) => refused,
        };
        let instruction = self.handoff_instruction(turn, Value::Null)?;
        let said = Said::SettingRange {
            value: format!("{key}={value}"),
            instruction,
        };
        Err(self.refuse(turn, said, ""))
    }

    /// The attached-launch reserve: the setting's whole number, scaled to
    /// the reading where unset, refused on any other form before any
    /// reading is taken. A figure past what a count holds leaves no room
    /// below the mark, as any reserve at the absolute mark does.
    pub(super) fn agent_reserve(&self, turn: &mut Turn) -> Flow<Reserve> {
        let Some(text) = self.settings.marks.agent_reserve.as_deref() else {
            return Ok(Reserve::Scaled);
        };
        let whole =
            text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
        if !text.is_empty() && whole {
            return Ok(Reserve::Set(text.parse().unwrap_or(u64::MAX)));
        }
        let instruction = self.handoff_instruction(turn, Value::Null)?;
        let said = Said::SettingRange {
            value: format!("{HANDOFF_AGENT_RESERVE_KEY}={text}"),
            instruction,
        };
        Err(self.refuse(turn, said, ""))
    }

    /// The one judge's answer on a reading, the reserve's beside the plain
    /// one where an attached launch names it, its tokens taken on this
    /// reading.
    pub(super) fn judged_marks(
        &self,
        turn: &mut Turn,
        tokens: u64,
        window: Option<u64>,
        reserve: Option<Reserve>,
    ) -> Flow<Value> {
        let reading = self
            .context_sample(turn, tokens, window.filter(|w| *w > 0))
            .argument();
        let pct = self.settings.marks.context_pct.get();
        let judged = pct.map_err(crate::error::Error::from).and_then(|pct| {
            let reserve = reserve.map(|reserve| reserve.tokens(window, pct));
            lane_marks(&self.settings, &reading, reserve)
        });
        match judged {
            Ok(marks) => Ok(marks),
            Err(e) => {
                let instruction = self.handoff_instruction(turn, Value::Null)?;
                let said = Said::SettingRange {
                    value: e.to_string(),
                    instruction,
                };
                Err(self.refuse(turn, said, ""))
            }
        }
    }

    pub(super) fn context_sample(
        &self,
        turn: &Turn,
        tokens: u64,
        window: Option<u64>,
    ) -> ContextSample {
        ContextSample {
            tokens,
            window,
            rule: if turn.harness == Harness::Codex {
                ContextRule::Codex {
                    compaction_limit: self.compaction_limit.get(),
                }
            } else {
                ContextRule::Standard
            },
        }
    }

    /// An attached launch refused on an input it could not be judged on.
    pub(super) fn refuse_input(&self, turn: &mut Turn, value: &str) -> Answer {
        match self.handoff_instruction(turn, Value::Null) {
            Ok(instruction) => {
                let said = Said::AgentInput {
                    value: value.to_owned(),
                    instruction,
                };
                self.refuse(turn, said, "")
            }
            Err(answer) => answer,
        }
    }

    /// This session's context through agent-runtime's reader for its
    /// harness, recorded in `mailbox` for the report and the watch. A
    /// transcript named and unreadable is refused, since the handoff record
    /// is what clears it; a record that cannot be written is reported and
    /// the reading still judged.
    pub(super) fn read_and_record(&self, turn: &mut Turn, mailbox: &Path) -> Flow<Reading> {
        let transcript = self.payload.transcript.as_str();
        let harness = turn.harness;
        if harness == Harness::Unlisted {
            if !transcript.is_empty() {
                turn.note(&Said::HarnessUnlisted(turn.hook_dir.clone()), "");
            }
            return Ok(Reading::None(None));
        }
        if harness == Harness::Copilot {
            return self.copilot_reading(turn, mailbox);
        }
        if transcript.is_empty() {
            return Ok(Reading::None(Some("transcript-unnamed")));
        }
        let path = Path::new(transcript);
        let readable = std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
            && std::fs::File::open(path).is_ok();
        if !readable {
            let said = Said::TranscriptUnreadable {
                transcript: transcript.to_owned(),
                instruction: self.handoff_instruction(turn, Value::Null)?,
            };
            return Err(self.refuse(turn, said, ""));
        }
        let read = match harness {
            Harness::Claude => context::read_claude_hook(path).map(|(usage, source)| {
                self.source.set(source);
                usage
            }),
            Harness::Codex => {
                let read = context::read_file(path, context::codex);
                let window = match &read {
                    Ok(Usage::Measured { window, .. }) => *window,
                    _ => None,
                };
                let overrides = std::env::var("ORCH_COMPACTION_OVERRIDES").ok();
                let config = model::harness_home(agent_runtime::harness::Harness::Codex, self.vars)
                    .join("config.toml");
                let limit =
                    match context::codex_compaction_floor(overrides.as_deref(), &config, window) {
                        Ok(floor) => floor,
                        Err(unread) => {
                            let cause =
                                format!("codex-config={}\n{}", unread.file.display(), unread.cause);
                            turn.note(&Said::CompactionUnread("codex"), &cause);
                            None
                        }
                    };
                self.compaction_limit.set(limit);
                self.source
                    .set(window.map(|_| context::CODEX_WINDOW_SOURCE));
                read
            }
            Harness::Pi | Harness::Copilot | Harness::Unlisted => {
                let named = self.payload.context_window();
                if let Err(invalid) = &named {
                    turn.note(&Said::PayloadWindow, &invalid.0);
                }
                let off = match context::pi_compaction_on(
                    &self.pi_user_settings(),
                    &self.pi_project_settings(),
                ) {
                    Ok(on) => !on,
                    Err(unread) => {
                        let cause =
                            format!("pi-settings={}\n{}", unread.file.display(), unread.cause);
                        turn.note(&Said::CompactionUnread("pi"), &cause);
                        false
                    }
                };
                let deadline = turn.deadline;
                context::read_file(path, |text| {
                    context::pi(text, off, |model| {
                        self.pi_reading_window(&named, mailbox, model, &deadline)
                    })
                })
            }
        };
        self.recorded(turn, mailbox, read)
    }

    /// A reading judged from what one read took, recorded in `mailbox`
    /// under the capacity source the reading names. A read refused on a
    /// line it could not take is refused, since the handoff record is what
    /// clears it.
    fn recorded(
        &self,
        turn: &mut Turn,
        mailbox: &Path,
        read: Result<Usage, String>,
    ) -> Flow<Reading> {
        let transcript = self.payload.transcript.as_str();
        let (tokens, window, model) = match read {
            Ok(Usage::Measured {
                tokens,
                window,
                model,
            }) => (tokens, window, model),
            Ok(Usage::Unread) => return Ok(Reading::Unread),
            Ok(Usage::Absent) => return Ok(Reading::None(Some("usage-absent"))),
            Err(cause) => {
                let said = Said::TranscriptUnread {
                    transcript: transcript.to_owned(),
                    instruction: self.handoff_instruction(turn, Value::Null)?,
                };
                return Err(self.refuse(turn, said, &cause));
            }
        };
        let compaction_limit = self.compaction_limit.get();
        let codex = (turn.harness == Harness::Codex).then(|| {
            let marks = &self.settings.marks;
            let cap = marks.context_tokens.get().ok();
            let pct = marks.context_pct.get().ok();
            let sample = self.context_sample(turn, tokens, window);
            let mark = cap
                .zip(pct)
                .and_then(|(cap, pct)| handoff_judgment(sample, cap, pct, None).codex_mark);
            Box::new(CodexContextMark {
                compaction_limit,
                tokens: mark.map(|(tokens, _)| tokens),
                source: mark.map(|(_, source)| source.to_owned()),
            })
        });
        let record = ContextRecord {
            tokens: Some(tokens),
            window,
            model: (!model.is_empty()).then(|| model.clone()),
            capacity_source: self.source.get().map(str::to_owned),
            codex,
            ..self.own_record(turn)
        };
        if self.records()
            && let Err(cause) = record.write_to(mailbox)
        {
            turn.note(
                &Said::ContextUnrecorded(mailbox.join(CONTEXT_RECORD)),
                &cause,
            );
        }
        Ok(Reading::Measured {
            tokens,
            window,
            model,
        })
    }

    /// This session's record with no reading in it, as its own payload
    /// names the session.
    fn own_record(&self, turn: &Turn) -> ContextRecord {
        let nul = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        ContextRecord {
            harness: Some(harness_word(turn.harness).to_owned()),
            tokens: None,
            window: None,
            model: None,
            capacity_source: None,
            codex: None,
            session_id: nul(&self.payload.session),
            pane_key: self.record_key(),
            transcript: nul(&self.payload.transcript),
            gap: None,
            at: Some(record_stamp()),
        }
    }

    /// A launched lane's record of `gap` in `mailbox`, so its report names
    /// why no reading stands. A write that fails is said under its own key,
    /// since no reading stands behind it.
    fn record_gap(&self, turn: &mut Turn, mailbox: &Path, gap: &str) {
        let record = ContextRecord {
            gap: Some(gap.to_owned()),
            ..self.own_record(turn)
        };
        if let Err(cause) = record.write_to(mailbox) {
            let said = Said::ContextGapUnrecorded(mailbox.join(CONTEXT_RECORD));
            turn.note(&said, &cause);
        }
    }

    fn pi_agent_dir(&self) -> PathBuf {
        model::harness_home(agent_runtime::harness::Harness::Pi, self.vars)
    }

    fn pi_user_settings(&self) -> PathBuf {
        self.pi_agent_dir().join("settings.json")
    }

    /// Pi's project settings file, in the directory the session started in.
    fn pi_project_settings(&self) -> PathBuf {
        let dir = self.vars.project_dir.as_ref().unwrap_or(&self.vars.pwd);
        dir.join(".pi").join("settings.json")
    }

    /// The window a Pi reading on `model` takes with compaction off: the
    /// one the payload `named`, else the one this mailbox's record holds for
    /// the same session and model, else the one Pi's own model registry
    /// holds, read within what is left of the turn end's deadline. A window
    /// named in a shape this install does not take is none: the window the
    /// harness reported is unknown, and another source's figure may not be
    /// it.
    fn pi_reading_window(
        &self,
        named: &Result<Option<u64>, Invalid>,
        mailbox: &Path,
        model: &str,
        deadline: &Deadline,
    ) -> Option<u64> {
        match named {
            Ok(Some(window)) => Some(*window),
            Ok(None) => self
                .pi_record_window(mailbox, model)
                .or_else(|| registry_window(model, &self.pi_agent_dir(), deadline)),
            Err(_) => None,
        }
    }

    /// The window this mailbox's record holds for the payload's session and
    /// `model`.
    fn pi_record_window(&self, mailbox: &Path, model: &str) -> Option<u64> {
        let session = self.payload.session.as_str();
        if session.is_empty() {
            return None;
        }
        let text = std::fs::read_to_string(self.own_box(mailbox)?.join(CONTEXT_RECORD)).ok()?;
        let record = ContextRecord::parse(&text).ok()?;
        (record.harness.as_deref() == Some("pi")
            && record.session_id.as_deref() == Some(session)
            && record.model.as_deref().unwrap_or_default() == model)
            .then_some(record.window)
            .flatten()
    }

    /// A Copilot lead's context at its turn end, which no transcript of
    /// Copilot's holds. A flagged automatic compaction comes first: past the
    /// mark whatever a reading says. Then the reading the context extension
    /// handed over and the usage arm recorded for this session, waited for
    /// while its pending marker stands; then the status-line record, read
    /// beside either for its stop cause and for the reading only where the
    /// extension has none; then, where neither answers, the session's own
    /// record. A flag or a record that stands and cannot be read is
    /// refused, since the handoff record clears it.
    fn copilot_reading(&self, turn: &mut Turn, mailbox: &Path) -> Flow<Reading> {
        let session = self.payload.session.as_str();
        // An unbound Jarvis session's compaction is flagged nowhere.
        let flagged = self.own_box(mailbox).map_or(Ok(false), |mailbox| {
            compaction_flagged(mailbox, session, self.herdr_key())
        });
        match flagged {
            Ok(true) => {
                self.compacted.set(true);
                return Ok(Reading::Compacted);
            }
            Ok(false) => {}
            Err((path, cause)) => return Err(self.refuse_record(turn, path, &cause)),
        }
        let pending = Leads::for_copilot(&self.vars.home).pending(session);
        if turn.arm == Some(Arm::Deliver)
            && pending
                .as_ref()
                .is_some_and(|marker| std::fs::metadata(marker).is_ok())
        {
            // An in-flight write may replace the sample after this tool hook returns.
            return Ok(Reading::None(None));
        }
        let extension = if turn.arm != Some(Arm::Deliver)
            && let Some(marker) = pending
            && pending_outlasts_wait(&marker, &turn.deadline)
        {
            turn.note(&Said::ReadingPending(marker), "");
            Some(Reading::None(None))
        } else {
            self.extension_reading(turn, mailbox)?
        };
        let home = self.copilot_account();
        let transcript = self.payload.transcript.as_str();
        let record = match context::copilot_record(&home, session, transcript, epoch_now()) {
            Ok(record) => record,
            Err(reason) => {
                if let Some(reading) = extension {
                    return Ok(reading);
                }
                return self.session_reading(turn, mailbox, &home, reason);
            }
        };
        let granted = std::env::var("COPILOT_ALLOW_ALL").is_ok_and(|grant| grant == "true");
        if let Some(cause) = record.stop_cause(granted) {
            turn.note(&Said::StopCause(cause), "");
        }
        if let Some(reading) = extension {
            return Ok(reading);
        }
        self.source.set(Some(context::COPILOT_STATUS_LINE_SOURCE));
        self.recorded(turn, mailbox, Ok(record.usage()))
    }

    /// A Copilot lead's context from the CLI's own record of the session,
    /// read only where neither the extension's reading nor the status-line
    /// record answered, whose `reason` the notes carry. A record holding no
    /// figure is a session no source measures, said under its own word and
    /// never read as room; one that could not be read this time leaves the
    /// context unmeasured under `session-record`.
    fn session_reading(
        &self,
        turn: &mut Turn,
        mailbox: &Path,
        home: &Path,
        reason: &'static str,
    ) -> Flow<Reading> {
        let session = self.payload.session.as_str();
        match context::copilot_session(home, session) {
            Ok(Usage::Absent) => {
                turn.note(&Said::ContextUnmeasurable(session.to_owned()), reason);
                Ok(Reading::None(Some(CONTEXT_UNMEASURABLE)))
            }
            Err(cause) => {
                let record = match self.own_box(mailbox) {
                    Some(mailbox) => mailbox.join(CONTEXT_RECORD),
                    None => Leads::for_copilot(&self.vars.home)
                        .file(session)
                        .unwrap_or_default(),
                };
                turn.note(&Said::ReadingUnrecorded(record), "");
                turn.note(&Said::SessionRecord(reason), &cause);
                Ok(Reading::None(Some("session-record")))
            }
            read => {
                self.source.set(Some(context::COPILOT_SESSION_SOURCE));
                self.recorded(turn, mailbox, read)
            }
        }
    }

    /// A Herdr terminal address can be reused, so both mailbox records must
    /// also name the proven terminal and program identities.
    fn herdr_key(&self) -> Option<&str> {
        match &self.seat {
            Seat::Overseer {
                key, pane: None, ..
            } => Some(key),
            _ => None,
        }
    }

    /// The extension's reading of this session from the mailbox's record,
    /// or for a Jarvis session the fleet record does not bind, from its
    /// lead record: `None` where no record stands or it is no reading of
    /// the extension's for this session (another session's, a gap record, a
    /// status-line reading), so the status-line record is read in its place.
    fn extension_reading(&self, turn: &mut Turn, mailbox: &Path) -> Flow<Option<Reading>> {
        let (path, read) = match self.own_box(mailbox) {
            Some(mailbox) => {
                let path = mailbox.join(CONTEXT_RECORD);
                if std::fs::metadata(&path).is_err() {
                    return Ok(None);
                }
                let read = std::fs::read_to_string(&path).map_err(|e| e.to_string());
                (path, read)
            }
            None => {
                let leads = Leads::for_copilot(&self.vars.home);
                let session = &self.payload.session;
                let (Some(path), Some(read)) =
                    (leads.file(session), leads.reading(session).transpose())
                else {
                    return Ok(None);
                };
                (path, read)
            }
        };
        let text = match read {
            Ok(text) => text,
            Err(cause) => return Err(self.refuse_record(turn, path, &cause)),
        };
        let Ok(record) = ContextRecord::parse(&text) else {
            let cause = "it is neither a reading nor a gap record";
            return Err(self.refuse_record(turn, path, cause));
        };
        let own = record.session_id.as_deref().unwrap_or_default() == self.payload.session
            && self
                .herdr_key()
                .is_none_or(|key| record.pane_key.as_deref() == Some(key));
        if !own || record.capacity_source.as_deref() != Some(context::COPILOT_EXTENSION_SOURCE) {
            return Ok(None);
        }
        self.source.set(Some(context::COPILOT_EXTENSION_SOURCE));
        Ok(Some(match record.tokens {
            Some(tokens) => Reading::Measured {
                tokens,
                window: record.window,
                model: record.model.unwrap_or_default(),
            },
            None => Reading::None(None),
        }))
    }

    /// A flag or record that stands and cannot be read, refused with the
    /// handoff that clears it.
    fn refuse_record(&self, turn: &mut Turn, path: PathBuf, cause: &str) -> Answer {
        match self.handoff_instruction(turn, Value::Null) {
            Ok(instruction) => self.refuse(turn, Said::RecordUnread { path, instruction }, cause),
            Err(answer) => answer,
        }
    }

    fn copilot_account(&self) -> PathBuf {
        model::harness_home(agent_runtime::harness::Harness::Copilot, self.vars)
    }

    /// The commands that record this lane's handoff and tell its overseer,
    /// with the agent instruction ahead of them: at a Claude turn end the
    /// roster of attached agents still out, at an attached launch the
    /// detached route. `decision` is the reading the refusal names, which
    /// the record carries as its context.
    fn handoff_instruction(&self, turn: &mut Turn, decision: Value) -> Flow<String> {
        self.instruction(turn, decision, None)
    }

    /// [`Judge::handoff_instruction`] for a refusal a mark sent: a
    /// controller's succession walk leaves the account of an account mark,
    /// and keeps it for the context mark.
    pub(super) fn instruction(
        &self,
        turn: &mut Turn,
        decision: Value,
        mark: Option<&str>,
    ) -> Flow<String> {
        if matches!(self.seat, Seat::Lane) && self.lane.item.is_none() {
            return Ok(String::new());
        }
        let mut agent = AGENT_INSTRUCTION.to_owned();
        if turn.arm == Some(Arm::Stop) && turn.harness == Harness::Claude {
            let roster = agents::claude_roster(self.payload, &turn.deadline);
            agent = format!("{agent}\n{}", roster.rows);
        }
        if turn.arm == Some(Arm::Halt) {
            agent = format!("{DETACHED_ROUTE}\n{agent}");
        }
        if let Seat::Jarvis { home, scripts, .. } = &self.seat {
            let package = scripts.parent().unwrap_or(scripts);
            let home = shell_quoted(home);
            return Ok(format!(
                "{agent}\nReach a safe point. Follow Succession in {}/workflows/session.md. An open voice request is not new work: before succeed, send each one a lane-mail notice with --progress on its ref that this session hands over and the next one continues it; list them with\n  {} --root {home}\nReplace the handoff as that workflow requires, then run:\n  {} succeed --home {home}",
                package.display(),
                shell_quoted(&scripts.join("owner-unanswered")),
                shell_quoted(&scripts.join("jarvis-session")),
            ));
        }
        let context = json!({
            "decision": decision,
            "source": self.source(turn),
        });
        if let Seat::Overseer { key, pane, .. } = &self.seat {
            return Ok(self.succession(&agent, &context, key, pane.as_deref(), mark));
        }
        let state_args = match crate::state::dir_of(&self.file) {
            Some(dir) => {
                format!(" --state-dir {}", shell_quoted(dir))
            }
            _ => String::new(),
        };
        let runtime = shell_quoted(&scripts_dir(&self.settings.roots.project).join("orch-runtime"));
        let item = shell_quoted(Path::new(self.item));
        let mut init = String::new();
        if !std::fs::metadata(&self.file).is_ok_and(|meta| meta.is_file()) {
            let branch = self.lane.branch(turn)?;
            init = if branch.is_empty() {
                format!("  {runtime}{state_args} state init --item {item}\n")
            } else {
                format!(
                    "  {runtime}{state_args} state init --item {item} --branch {}\n",
                    shell_quoted(Path::new(&branch))
                )
            };
        }
        let record = format!(
            r#"{{"op":"record-handoff","merged":["[PR]"],"remaining":["[STEP]"],"branch":"[BRANCH]","worktree":"[WORKTREE_PATH]","open_pr":"[PR_NUMBER_OR_NULL]","traps":["[TRAP]"],"context":{context}}}"#
        );
        let word = format!("'{}'", record.replace('\'', r"'\''"));
        let reader = shell_quoted(&self.settings.lane_mail_cli);
        Ok(format!(
            "{agent}\nReach the next safe point first, a pushed head, a landed merge or a held PR; never interrupt a round or leave an unpushed tree. There, write the handoff record and send the notice, then end the session:\n{init}  {runtime}{state_args} op --item {item} --request-json {word}\n  {reader} notice --item {item} --file [FILE NAMING WHAT IS LEFT]\nThis refusal is given once in this session: a later turn end without that record ends the turn, and the overseer is told this lane stopped."
        ))
    }

    /// The native session a decision was read for, which a handoff record's
    /// context and the review admission's answer carry.
    pub(super) fn source(&self, turn: &Turn) -> Value {
        let nul = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        json!({
            "harness": nul(harness_word(turn.harness)),
            "session_id": nul(&self.payload.session),
            "transcript": nul(&self.payload.transcript),
            "pane_key": self.pane_key(),
            "capacity_source": self.source.get(),
            "compacted": self.compacted.get(),
        })
    }

    /// The controller's route out of a refusal: its own succession through
    /// the runtime, the successor walked for its pane, and where that
    /// refuses, the handoff record naming this session by its native id and
    /// its key, so it ends this refusal for this session and no other.
    fn succession(
        &self,
        agent: &str,
        context: &Value,
        key: &str,
        pane: Option<&str>,
        mark: Option<&str>,
    ) -> String {
        let record = json!({
            "op": "record-overseer-ledger",
            "entry": "handoff",
            "handoff_file": "[OVERSEER_HANDOFF_PATH]",
            "pane_key": key,
            "session_id": self.payload.session,
            "context": context,
        });
        let word = format!("'{}'", record.to_string().replace('\'', r"'\''"));
        let runtime = shell_quoted(&scripts_dir(&self.settings.roots.project).join("orch-runtime"));
        let Some(pane) = pane else {
            return format!(
                "{agent}\nReach a safe point, with no merged event part-handled and no lane waiting on an answer only the root can give. Write the overseer handoff file and record it for this session:\n  {runtime} op --fleet --request-json {word}\nTell the user to start a fresh overseer session by hand, then end this session."
            );
        };
        let root = shell_quoted(&self.lane.root);
        let predecessor = shell_quoted(Path::new(pane));
        let headroom = mark == Some("headroom");
        let mark = mark
            .map(|kind| format!(" --mark {kind}"))
            .unwrap_or_default();
        let (prepare, transfer, stop) = if headroom {
            (
                "choose the successor with",
                "For a headroom_reset wait reply, save the reply and follow the headroom reset steps under Succession in the orch skill's workflows/oversee.md. The headroom-reset command checks the saved account and session during the wait. With no successor and a room reply, continue this session. When a successor is chosen for a fresh handoff, rewrite the overseer handoff file and ask",
                "With no successor or reset action, or when an ordinary succession refuses or exits nonzero, write the progress report and snapshot through the existing Succession workflow before telling the user and recording the handoff below. Then",
            )
        } else {
            (
                "rewrite the overseer handoff file and succeed this session through the orch runtime: choose the successor with",
                "then ask",
                "Where either refuses or exits nonzero,",
            )
        };
        format!(
            "{agent}\nReach a safe point first, with no merged event part-handled and no lane waiting on an answer only the root can give. There, {prepare}\n  {runtime} successor --fleet --cwd {root} --predecessor {predecessor}{mark}\n{transfer} for request-transfer with cause live, the reply's .result.successor as the successor and its .result.expected as the expected record, the call waiting for the transfer's own outcome:\n  {runtime} op --fleet --effect-exit --request [REQUEST FILE]\n{stop} tell the user a fresh overseer session must be started by hand, then record the handoff and end this session:\n  {runtime} op --fleet --request-json {word}\nWrite the record as it stands above: the two names in it are what end this refusal for this session and for no other. It is given once in this session: a later turn end without the succession or that record ends the turn."
        )
    }
}

/// The fleet's own work item, whose state file holds the controller's
/// handoff.
pub(super) const OVERSEER_ITEM: &str = "oversee";

/// The polls of a standing pending marker before a reading on its way is
/// judged not to arrive in this turn end, and the pause between them.
const PENDING_POLLS: u32 = 25;
const PENDING_POLL: Duration = Duration::from_millis(200);

/// Whether `mailbox`'s compaction flag names `session` (an empty session
/// matching a flag naming none). `Err` with the flag and the cause where
/// one stands and cannot be read as a flag.
fn compaction_flagged(
    mailbox: &Path,
    session: &str,
    key: Option<&str>,
) -> Result<bool, (PathBuf, String)> {
    let path = mailbox.join(super::copilot::COMPACTION_FLAG);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err((path, error.to_string())),
    }
    let flag = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()));
    match flag {
        Ok(Value::Object(flag)) => Ok(key
            .is_none_or(|key| flag.get("pane_key").and_then(Value::as_str) == Some(key))
            && match flag.get("session_id") {
                None | Some(Value::Null | Value::Bool(false)) => session.is_empty(),
                Some(Value::String(named)) => named == session,
                Some(_) => false,
            }),
        Ok(_) => Err((path, "not a compaction flag".to_owned())),
        Err(cause) => Err((path, cause)),
    }
}

/// Whether `marker` still stands after the polls, or once the turn end's
/// deadline leaves no time for another.
fn pending_outlasts_wait(marker: &Path, deadline: &Deadline) -> bool {
    let mut polls = 0;
    while std::fs::metadata(marker).is_ok() {
        if polls >= PENDING_POLLS || deadline.left().is_none() {
            return true;
        }
        deadline.pause(PENDING_POLL);
        polls += 1;
    }
    false
}

/// The wall clock in whole seconds, which a status-line record's stamp is
/// judged against.
#[allow(
    clippy::disallowed_methods,
    reason = "the status-line record's freshness, judged against the wall clock its writer stamped it with"
)]
pub(super) fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Pi's model registry read for `model` by the `node` and `pi` on this
/// turn end's `PATH`, within what is left of its deadline; nothing once
/// that is spent.
#[allow(
    clippy::disallowed_methods,
    reason = "Pi's registry window, read by running node over the pi on PATH only where neither the payload nor the record names a window"
)]
fn registry_window(model: &str, agent_dir: &Path, deadline: &Deadline) -> Option<u64> {
    let bound = deadline.left()?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    context::pi_registry_window(model, agent_dir, &path, bound)
}

#[cfg(test)]
mod tests {
    use super::Reserve;

    /// An unset reserve keeps a sixth of the plain window mark up to its
    /// ceiling: a 128000 capacity's 115200 mark keeps 19200, a 1200000
    /// window's 1080000 mark, whose sixth is 180000, keeps 150000, and a
    /// reading with no window keeps the ceiling.
    #[test]
    fn an_unset_reserve_scales_with_the_window_up_to_its_ceiling() {
        assert_eq!(Reserve::Scaled.tokens(Some(128_000), 90), 19_200);
        assert_eq!(Reserve::Scaled.tokens(Some(1_200_000), 90), 150_000);
        assert_eq!(Reserve::Scaled.tokens(None, 90), 150_000);
    }
}
