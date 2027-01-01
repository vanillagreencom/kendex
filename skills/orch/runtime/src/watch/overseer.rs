//! The overseer observation duty: one verdict of the controller's session
//! per pass, in one reading order (the login wall, the exit record, the
//! session rows, the pane as the fallback), each reading three-valued,
//! stored in the one [`Slot`] the lanes' observation reads in the same
//! pass, so the controller is judged once per pass and the mail duty takes
//! no gate from it.
//!
//! A death the reads prove (the exit record or the session's end row over
//! a pane holding only shells, such a pane whose recorded process is gone,
//! or the pane itself gone) is said on its first pass; one the shells alone
//! show is counted on `ORCH_OVERSEER_DEAD_PASSES` consecutive passes, never
//! on an unreadable read; a record marked `off` is not judged. A wall the
//! rows or the account state needs one pass, a wall the screen alone shows
//! takes the death's count and the account judgement's confirmation. Every
//! death said is the owner's alert once, since the session that would read
//! the log is the one that ended. The case is
//! said on the log before anything moves, then the one existing request,
//! `request-transfer` with its cause and the spent account, asks for the
//! succession, whose terminal proof runs inside that transfer. The
//! controller's own marks are judged here
//! ([`judge_marks`]): the watch asks in-process every pass with the
//! overseer's own context reading, and the turn end asks in process through
//! [`controller_marks`]; the successor of a walled succession is the overseer
//! walk's choice (`ops::walk`).
//!
//! The overseer's context record (`watch::context`) is judged beside a
//! live session: a reading that fills the window with no Stop row after it
//! is the session gone with `source=context`, on the death's count of
//! passes; a working overseer's stale record and its gap are said every
//! pass, the gap's owner alert sent once it stood two passes and marked
//! only once sent.
//!
//! The wall relaunch the lanes pass starts runs detached and lands its
//! exit status beside its marker; every pass reads each outcome
//! (`relaunch_outcomes`) independent of the pane observation, since a
//! completed launch can leave a healthy window with a failed record write.

// Every reading is matched variant by variant.
#![deny(clippy::wildcard_enum_match_arm)]

use agent_runtime::controller::successor::{self as choice, HeadroomReset, Leaving};
use agent_runtime::controller::{Pending, TransferCause};
use agent_runtime::effects::job::Launch as JobLaunch;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_runtime::harness::Harness;
use agent_runtime::host::PaneState;
use agent_runtime::observe::{self, IdleTurn, ProcessReading, State, WallKind};
use agent_runtime::process::{Identity, Level, Memory};
use agent_runtime::reading::Reading;
use agent_runtime::rows::{self, SessionIdle, SessionObservation, SessionVerdict};
use agent_runtime::stop::{self, Action, Kind, Session};
use serde::Serialize;
use serde_json::{Value, json};

#[cfg(test)]
use super::Tick;
use super::baseline::{Baseline, Change};
use super::context::{self, Freshness, Owned, Times};
use super::events::{Event, OverseerCase};
use super::hosted::PassReads;
use super::lanes::{
    FLEET_WATCH_PREFIX, Readers as LaneReaders, Relaunch, WallRoute, banner_payload,
    fleet_watch_key, fleet_watch_state_dir, read_fleet_if_present,
};
use super::owner_alert::{self, Word};
use super::wake;
use super::{Produced, ReadBody, Runner};
use crate::ops::{accounts, wall};
use agent_runtime::accounts::walk::{self, WalkRequest};
use agent_runtime::accounts::wall::canon;
use agent_runtime::accounts::{PickRequest, ReadTime};
use agent_runtime::controller::transition::{DeathCause, RequestTransfer};
use agent_runtime::controller::views::{
    AccountState, Caller, MarkKind, Posture, Record, RecordHost, Seat, near_binding_reset, text,
};
use agent_runtime::effects::overseer_socket;
use agent_runtime::settings::{
    DEFAULT_CONTROLLER_PREFERENCE, DEFAULT_CONTROLLER_RESET_WAIT_SECS, Succession,
};

use crate::settings::{Settings, WatchSettings};
use crate::state::{FleetState, LaneStatus};

/// The gap alert's notice file under the state directory.
const GAP_ALERT_FILE: &str = "overseer-context-gap.txt";
/// The death alert's notice file under the state directory.
const DEAD_ALERT_FILE: &str = "overseer-dead.txt";

/// Where the verdict was read, the `source=` word of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Auth,
    Record,
    Rows,
    Context,
    Process,
    Pane,
    Account,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::Auth => "auth",
            Source::Record => "record",
            Source::Rows => "rows",
            Source::Context => "context",
            Source::Process => "process",
            Source::Pane => "pane",
            Source::Account => "account",
        }
    }
}

/// The one verdict of the controller's session a pass gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum Verdict {
    /// The harness runs and may be working.
    Live,
    /// The harness is gone from its pane.
    Exited { source: Source },
    /// The harness runs and its account refuses every turn.
    Walled {
        source: Source,
        kind: WallKind,
        /// The wall's own words: the row's message, the screen's banner, or
        /// the account line.
        text: String,
    },
    /// A controller operation the runtime holds open is replacing the
    /// session; nothing is judged beside it.
    Transferring { intent: String },
    /// No controller record names a pane to read, or the record is `off`.
    Unwatched { cause: &'static str },
    /// The pane, its process or its screen could not be read; nothing is
    /// counted on it.
    Unreadable { cause: String },
}

/// The verdict with the pass that gave it and the pane it was read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Judged {
    pub verdict: Verdict,
    /// `<server pid> <pane id>`, the key the rows are kept under.
    pub pane_key: Option<String>,
    /// The epoch second of the pass.
    pub at: u64,
}

/// The slot the observation duty stores each pass's verdict in, read by
/// the wall relaunch's gate; the mail duty reads no gate from it.
#[derive(Debug, Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Judged>>>);

impl Slot {
    pub fn new() -> Slot {
        Slot::default()
    }

    pub fn store(&self, judged: Judged) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(judged);
    }

    /// The last verdict stored, or `None` before the first observation.
    pub fn read(&self) -> Option<Judged> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// The largest window share a handoff mark uses.
const CONTEXT_PCT_CEILING: u32 = 90;

/// The judge's answer: a mark reached, a figure one mark needed that could
/// not be taken while no other fired (never a mark that lifted), or every
/// mark read and none reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKey {
    Reached(MarkKind),
    Unmeasured(MarkKind),
    Below,
}

/// What the context reading settled, carried on a below-mark answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextRead {
    /// No reading was handed in: the account marks alone were judged.
    Unjudged,
    /// A reading whose window nothing named, below the token cap.
    Unmeasured,
    /// Below both marks.
    Room {
        tokens: u64,
        window: u64,
    },
    Due {
        tokens: u64,
        window: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Marks {
    pub key: MarkKey,
    /// The figure read at the mark, as the line prints it.
    pub value: String,
    pub mark: String,
    pub succession: Succession,
    /// The caller's own account and its binding reset, on an account mark.
    pub account: String,
    pub resets: String,
    /// `plan_ended` where the caller's own account ended, or `retired`
    /// when it reached its stated end.
    pub status: String,
    /// A headroom mark where spendable credits remain below their floor.
    pub reserve_only: bool,
    /// The figure an unmeasured answer could not take.
    pub reason: String,
    /// The caller's own headroom as read: a figure, `none` for an account
    /// nothing measured, `unreadable` for a judge that could not answer.
    pub headroom: String,
    pub context: ContextRead,
    /// The judged reading as the handoff record carries it.
    pub decision: Option<Value>,
    /// The caller's own account as this answer read it, its state and the
    /// seat a dead controller's recovery starts by ([`dead_successor`]);
    /// `None` for an answer given before the account is read, a due context
    /// reading.
    pub own: Option<(AccountState, Seat)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResetReading {
    Room,
    AtMark(u64),
    Unavailable(&'static str),
    Stop(&'static str),
}

impl Marks {
    fn new(key: MarkKey, succession: Succession) -> Marks {
        Marks {
            key,
            value: String::new(),
            mark: String::new(),
            succession,
            account: String::new(),
            resets: String::new(),
            status: String::new(),
            reserve_only: false,
            reason: String::new(),
            headroom: String::new(),
            context: ContextRead::Unjudged,
            decision: None,
            own: None,
        }
    }

    /// The account judgement read the caller's own account with room, the
    /// one reading that lifts a usage wall, whatever mark it answers.
    fn reads_room(&self) -> bool {
        matches!(self.own, Some((AccountState::HasRoom, _)))
    }

    /// The headroom wait requires a live usage reading and context room.
    /// The watch handles an actual wall and a leaving account separately.
    pub(crate) fn headroom_reset(
        &self,
        harness: Harness,
        now: u64,
        bound: u64,
    ) -> Option<HeadroomReset> {
        if harness != Harness::Claude || bound == 0 {
            return None;
        }
        match self.reset_reading() {
            ResetReading::Room => Some(HeadroomReset::Room),
            ResetReading::AtMark(_) => {
                near_binding_reset(&self.resets, now, bound).map(HeadroomReset::Near)
            }
            ResetReading::Unavailable(_) | ResetReading::Stop(_) => None,
        }
    }

    pub(crate) fn reset_reading(&self) -> ResetReading {
        if self.succession != Succession::On {
            return ResetReading::Stop("succession-off");
        }
        match self.context {
            ContextRead::Room { .. } => {}
            ContextRead::Due { .. } => return ResetReading::Stop("context-due"),
            ContextRead::Unjudged | ContextRead::Unmeasured => {
                return ResetReading::Unavailable("context-unavailable");
            }
        }
        if matches!(self.own, Some((_, Seat::Leaving(_)))) {
            return ResetReading::Stop("account-leaving");
        }
        if self.own == Some((AccountState::HasRoom, Seat::Room)) {
            return ResetReading::Room;
        }
        if self.own != Some((AccountState::AtTrigger, Seat::NoRoom))
            || self.key != MarkKey::Reached(MarkKind::Headroom)
        {
            return ResetReading::Unavailable("account-unavailable");
        }
        if !self.status.is_empty() || self.reserve_only || self.value == "0" {
            return ResetReading::Stop("account-walled");
        }
        match (self.value.parse::<u32>(), self.mark.parse::<u32>()) {
            (Ok(room), Ok(mark)) if room <= mark => agent_runtime::clock::epoch_secs(&self.resets)
                .map_or(
                    ResetReading::Unavailable("reset-unavailable"),
                    ResetReading::AtMark,
                ),
            _ => ResetReading::Unavailable("account-unavailable"),
        }
    }

    /// The cause where this answer left the caller's own account unread:
    /// its headroom unmeasured or unreadable, or not read at all.
    fn account_unread(&self) -> Option<&'static str> {
        match self.own {
            Some((AccountState::HasRoom | AccountState::AtTrigger, _)) => None,
            Some((AccountState::Unmeasured, _)) => Some("headroom-none"),
            Some((AccountState::Unreadable, _)) => Some("headroom-unreadable"),
            None => Some("account-not-read"),
        }
    }

    /// The account reached its measured usage trigger. A stated retirement
    /// alone still allows a live handoff.
    fn reached_usage_trigger(&self) -> bool {
        self.key == MarkKey::Reached(MarkKind::Headroom)
            && matches!(self.own, Some((AccountState::AtTrigger, _)))
    }

    /// A non-reserve usage trigger confirms a wall read off the screen.
    fn confirms_wall(&self) -> bool {
        self.reached_usage_trigger() && !self.reserve_only
    }

    /// The reply the `marks` verb prints, for its callers outside the process.
    pub fn reply(&self) -> Value {
        let (key, kind) = match self.key {
            MarkKey::Reached(kind) => ("mark-reached", Some(kind.word())),
            MarkKey::Unmeasured(kind) => ("mark-unmeasured", Some(kind.word())),
            MarkKey::Below => ("below-mark", None),
        };
        let mut reply = serde_json::Map::new();
        reply.insert("key".to_owned(), json!(key));
        reply.insert("kind".to_owned(), json!(kind));
        reply.insert("succession".to_owned(), json!(self.succession.word()));
        let text = |value: &str| (!value.is_empty()).then(|| json!(value));
        for (name, value) in [
            ("value", &self.value),
            ("mark", &self.mark),
            ("account", &self.account),
            ("resets", &self.resets),
            ("status", &self.status),
            ("reason", &self.reason),
            ("headroom", &self.headroom),
        ] {
            if let Some(value) = text(value) {
                reply.insert(name.to_owned(), value);
            }
        }
        if self.reserve_only {
            reply.insert("reserve_only".to_owned(), json!(true));
        }
        let context = match &self.context {
            ContextRead::Unjudged => json!("unjudged"),
            ContextRead::Unmeasured => json!("unmeasured"),
            ContextRead::Room { tokens, window } => {
                reply.insert("tokens".to_owned(), json!(tokens));
                reply.insert("window".to_owned(), json!(window));
                json!("room")
            }
            ContextRead::Due { tokens, window } => {
                reply.insert("tokens".to_owned(), json!(tokens));
                reply.insert("window".to_owned(), json!(window));
                json!("due")
            }
        };
        reply.insert("context".to_owned(), context);
        if let Some(decision) = &self.decision {
            reply.insert("context_decision".to_owned(), decision.clone());
        }
        Value::Object(reply)
    }
}

/// The reading passed to the mark judge. Codex reports its model window
/// independently of the compaction limit its settings may establish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContextSample {
    pub tokens: u64,
    pub window: Option<u64>,
    pub rule: ContextRule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextRule {
    Standard,
    Codex { compaction_limit: Option<u64> },
}

impl ContextSample {
    /// The existing two-part word for other harnesses. A third field
    /// identifies Codex, including when its compaction limit is unknown.
    pub(crate) fn argument(self) -> String {
        let count = |count: Option<u64>| count.map(|n| n.to_string()).unwrap_or_default();
        let tokens = self.tokens;
        let window = count(self.window);
        match self.rule {
            ContextRule::Standard => format!("{tokens}:{window}"),
            ContextRule::Codex { compaction_limit } => {
                format!("{tokens}:{window}:{}", count(compaction_limit))
            }
        }
    }
}

/// A reading's window mark with no reserve: `pct` percent of the window,
/// rounded down, `pct` held to [`CONTEXT_PCT_CEILING`].
pub(crate) fn plain_window_mark(window: Option<u64>, pct: u32) -> Option<u64> {
    window_mark(window, pct, false)
}

fn window_mark(window: Option<u64>, pct: u32, round_up: bool) -> Option<u64> {
    let pct = u128::from(pct.min(CONTEXT_PCT_CEILING));
    let scaled = u128::from(window.filter(|w| *w > 0)?) * pct;
    let mark = if round_up {
        scaled.div_ceil(100)
    } else {
        scaled / 100
    };
    // The percentage is at most 100, so the mark fits within the window.
    Some(mark as u64)
}

pub(crate) struct ContextJudgment {
    sample: ContextSample,
    cap: u64,
    pct: u32,
    reserve: Option<u64>,
    cap_mark: u64,
    window_mark: Option<i128>,
    pub(crate) codex_mark: Option<(u64, &'static str)>,
    due: Option<bool>,
}

impl ContextJudgment {
    fn decision(&self) -> Value {
        let mut decision = json!({
            "tokens": self.sample.tokens,
            "window": self.sample.window.filter(|w| *w > 0),
            "cap": self.cap,
            "mark_pct": self.pct,
            "cap_mark": self.cap_mark,
            "window_mark": self.window_mark,
            "reserve_applied": self.reserve.is_some(),
            "reserve_tokens": self.reserve.unwrap_or(0),
        });
        if let (ContextRule::Codex { compaction_limit }, Some((mark, source))) =
            (self.sample.rule, self.codex_mark)
        {
            decision["compaction_limit"] = json!(compaction_limit);
            decision["context_mark_tokens"] = json!(mark);
            decision["context_mark_source"] = json!(source);
        }
        decision
    }
}

/// Below the marks a reading with no window stays unmeasured. Codex and
/// reserved readings are due at the first whole token at or past the share.
pub(crate) fn handoff_judgment(
    sample: ContextSample,
    cap: u64,
    pct: u32,
    reserve: Option<u64>,
) -> ContextJudgment {
    let ContextSample {
        tokens,
        window,
        rule,
    } = sample;
    let codex = matches!(rule, ContextRule::Codex { .. });
    let inclusive = codex || reserve.is_some();
    let reserved = reserve.unwrap_or(0);
    let cap_mark = cap.saturating_sub(reserved);
    let window_mark = (cap_mark > 0 || reserve.is_none())
        .then(|| window_mark(window, pct, inclusive))
        .flatten()
        .map(|mark| i128::from(mark) - i128::from(reserved));
    let codex_mark = match rule {
        ContextRule::Standard => None,
        ContextRule::Codex { .. } if reserve.is_some() && cap_mark == 0 => Some((0, "token-cap")),
        ContextRule::Codex { compaction_limit } => {
            let (mark, source) = [
                (window_mark, "window-percent"),
                (
                    compaction_limit.map(|limit| i128::from(limit) - i128::from(reserved)),
                    "compaction-limit",
                ),
            ]
            .into_iter()
            .filter_map(|(mark, source)| mark.map(|mark| (mark, source)))
            .fold(
                (i128::from(cap_mark), "token-cap"),
                |earliest, candidate| {
                    if candidate.0 < earliest.0 {
                        candidate
                    } else {
                        earliest
                    }
                },
            );
            Some((mark.max(0) as u64, source))
        }
    };
    let due = match codex_mark {
        Some((mark, _)) => (tokens >= mark)
            .then_some(true)
            .or(window_mark.map(|_| false)),
        None => (tokens >= cap_mark).then_some(true).or_else(|| {
            let tokens = i128::from(tokens);
            window_mark.map(|mark| tokens > mark || inclusive && tokens == mark)
        }),
    };
    ContextJudgment {
        sample,
        cap,
        pct: pct.min(CONTEXT_PCT_CEILING),
        reserve,
        cap_mark,
        window_mark,
        codex_mark,
        due,
    }
}

/// The `marks` verb's lane form: a lane's context reading under the one
/// context rule, read-only, with nothing read but the reading and the
/// settings. The reply carries the plain answer and, where an attached
/// launch names its `reserve`, the reserve's answer beside it.
pub fn lane_marks(
    settings: &Settings,
    context: &str,
    reserve: Option<u64>,
) -> crate::error::Result<Value> {
    let sample = parse_context(context).ok_or_else(|| {
        crate::error::Error::from(agent_runtime::Error::refused(
            "context-invalid",
            &[("value", context)],
        ))
    })?;
    let pct = settings.marks.context_pct.get()?;
    let cap = settings.marks.context_tokens.get()?;
    let judged = |reserve: Option<u64>| {
        let judged = handoff_judgment(sample, cap, pct, reserve);
        let context = match judged.due {
            Some(true) => "due",
            Some(false) => "room",
            None => "unmeasured",
        };
        json!({"context": context, "context_decision": judged.decision()})
    };
    let mut reply = judged(None);
    reply["tokens"] = json!(sample.tokens);
    reply["window"] = json!(sample.window);
    reply["mark"] = json!(pct.min(CONTEXT_PCT_CEILING));
    if let Some(reserve) = reserve {
        reply["reserve"] = judged(Some(reserve));
    }
    Ok(reply)
}

/// `TOKENS:WINDOW` or, for Codex, `TOKENS:WINDOW:COMPACTION_LIMIT`.
/// Either optional count is empty where its source gave no reading.
fn parse_context(text: &str) -> Option<ContextSample> {
    let (tokens, bounds) = text.split_once(':')?;
    let (window, limit) = bounds
        .split_once(':')
        .map_or((bounds, None), |(window, limit)| (window, Some(limit)));
    let digits = |s: &str, zero: bool| {
        (!s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s == "0" && zero || !s.starts_with('0')))
        .then(|| s.parse::<u64>().ok())
        .flatten()
    };
    let tokens = digits(tokens, true)?;
    let window = if window.is_empty() {
        None
    } else {
        Some(digits(window, false)?)
    };
    let compaction_limit = match limit {
        None | Some("") => None,
        Some(limit) => Some(digits(limit, true)?),
    };
    Some(ContextSample {
        tokens,
        window,
        rule: if limit.is_some() {
            ContextRule::Codex { compaction_limit }
        } else {
            ContextRule::Standard
        },
    })
}

/// One ask of the judge: the caller, its context reading, and the reads
/// the judge makes beyond the fleet's own state.
pub struct MarksAsk<'a> {
    pub settings: &'a Settings,
    pub fleet_path: &'a Path,
    pub host: &'a crate::ops::Host<'a>,
    pub caller: &'a Caller,
    /// The native turn end's reading in the [`ContextSample`] format.
    /// An omitted reading leaves the context mark unjudged.
    pub context: Option<&'a str>,
    /// The cap of the level the judge picks on the caller's harness
    /// process's path, read only where the memory mark is set.
    pub memory: &'a dyn Fn(&Identity, Level) -> Reading<Option<Memory>>,
    pub now: u64,
}

/// The controller's own marks, judged once: the context mark on the
/// reading handed in, then the account marks on the account the session
/// spends and the memory mark on its process. One answer names one mark;
/// the account marks lead where several fire on one reading, since they
/// name the account to leave. An unmeasured figure is its own answer, never
/// a mark that lifted and never zero.
pub fn judge_marks(ask: &MarksAsk) -> crate::error::Result<Marks> {
    judge_marks_with_reads(ask, &agent_runtime::clock::SystemClock, None)
}

fn judge_marks_with_reads(
    ask: &MarksAsk,
    clock: &dyn agent_runtime::clock::Clock,
    pass: Option<&PassReads>,
) -> crate::error::Result<Marks> {
    let settings = ask.settings;
    let context_pct = settings.marks.context_pct.get()?;
    let context_cap = settings.marks.context_tokens.get()?;
    let wall_minutes = settings.marks.wall_minutes.get()?;
    let memory_pct = settings.marks.memory_pct.get()?;
    // The process's own group, or the level the setting names: a cap above
    // it, such as a user slice, holds every session's memory, so it fills
    // whatever this session holds and a hand-over frees none of it.
    let memory_level = match &settings.marks.memory_cgroup {
        None => Level::Own,
        Some(name) => Level::Named(name),
    };
    let succession = settings.controller.succession.get()?;
    let trigger = settings.accounts.get()?.controller_headroom_pct;
    let context = match ask.context {
        Some(text) => Some(parse_context(text).ok_or_else(|| {
            crate::error::Error::from(agent_runtime::Error::refused(
                "context-invalid",
                &[("value", text)],
            ))
        })?),
        None => None,
    };
    let (context_read, decision) = match context {
        None => (ContextRead::Unjudged, None),
        Some(sample) => {
            let ContextSample { tokens, window, .. } = sample;
            let judged = handoff_judgment(sample, context_cap, context_pct, None);
            let read = match judged.due {
                Some(true) => ContextRead::Due { tokens, window },
                Some(false) => ContextRead::Room {
                    tokens,
                    window: window.unwrap_or(0),
                },
                None => ContextRead::Unmeasured,
            };
            (read, Some(judged.decision()))
        }
    };
    // A due reading answers before the account is read: the mark that
    // fired is what the caller acts on, whatever the account would say.
    if let ContextRead::Due { tokens, .. } = &context_read {
        let mut m = Marks::new(MarkKey::Reached(MarkKind::Context), succession);
        m.value = tokens.to_string();
        m.mark = context_pct.min(CONTEXT_PCT_CEILING).to_string();
        m.headroom = "unreadable".to_owned();
        m.context = context_read;
        m.decision = decision;
        return Ok(m);
    }
    let Some(harness) = ask.caller.harness else {
        return Err(agent_runtime::Error::refused("harness-unnamed", &[]).into());
    };
    let mut pick = |request: &PickRequest| {
        let time = ReadTime {
            snapshot: ask.now,
            clock,
        };
        accounts::pick_account_for_marks(settings, ask.fleet_path, ask.host, request, time, pass)
    };
    let account = ask.caller.own_account(harness, &mut pick, trigger, ask.now);
    let memory = match (memory_pct, &ask.caller.identity) {
        (None, _) => MemoryRead::Inert,
        (Some(_), None) => MemoryRead::Unmeasured("identity-unrecorded".to_owned()),
        (Some(pct), Some(identity)) => match (ask.memory)(identity, memory_level) {
            Reading::Live(Some(m)) if m.max > 0 => {
                let used =
                    u32::try_from(u128::from(m.anon) * 100 / u128::from(m.max)).unwrap_or(u32::MAX);
                if used >= pct {
                    MemoryRead::Reached { used, mark: pct }
                } else {
                    MemoryRead::Below
                }
            }
            Reading::Live(Some(_)) => MemoryRead::Unmeasured("cap-zero".to_owned()),
            Reading::Live(None) => MemoryRead::Inert,
            Reading::Gone => MemoryRead::Unmeasured("process-gone".to_owned()),
            Reading::Unreadable { cause } => MemoryRead::Unmeasured(cause.to_owned()),
        },
    };
    let reached = |kind: MarkKind, value: String, mark: String| {
        let mut m = Marks::new(MarkKey::Reached(kind), succession);
        m.own = Some((account.state, account.seat));
        m.value = value;
        m.mark = mark;
        m.account = if account.account.is_empty() {
            "unknown".to_owned()
        } else {
            account.account.clone()
        };
        m.resets = if account.resets.is_empty() {
            "none".to_owned()
        } else {
            account.resets.clone()
        };
        m.context = context_read.clone();
        m.decision = decision.clone();
        m
    };
    let account_mark = account.reached(wall_minutes);
    if account_mark == Some(MarkKind::Headroom) {
        let mut m = reached(
            MarkKind::Headroom,
            account.headroom_field(),
            trigger.to_string(),
        );
        m.reserve_only = account.reserve_only;
        if account.ended {
            m.status = "plan_ended".to_owned();
        } else if account.seat == Seat::Leaving("retired") {
            m.status = "retired".to_owned();
        }
        return Ok(m);
    }
    if account_mark == Some(MarkKind::Rate)
        && let Some(projected) = account.projected
    {
        let mut m = reached(
            MarkKind::Rate,
            projected.to_string(),
            wall_minutes.to_string(),
        );
        m.resets = String::new();
        return Ok(m);
    }
    if let MemoryRead::Reached { used, mark } = memory {
        let mut m = reached(MarkKind::Memory, used.to_string(), mark.to_string());
        m.resets = String::new();
        return Ok(m);
    }
    let unmeasured = |kind: MarkKind, reason: String| {
        let mut m = Marks::new(MarkKey::Unmeasured(kind), succession);
        m.own = Some((account.state, account.seat));
        m.reason = reason;
        m.context = context_read.clone();
        m.decision = decision.clone();
        m
    };
    let headroom_field = account.headroom_field();
    // The unmeasured figures, each its own answer where no mark fired: a
    // caller holding a standing mark keeps it across a pass that could not
    // measure.
    match account.state {
        AccountState::Unmeasured | AccountState::Unreadable => {
            return Ok(unmeasured(
                MarkKind::Headroom,
                format!("headroom-{headroom_field}"),
            ));
        }
        AccountState::HasRoom | AccountState::AtTrigger => {}
    }
    if context_read == ContextRead::Unmeasured {
        return Ok(unmeasured(MarkKind::Context, "window-unnamed".to_owned()));
    }
    if wall_minutes > 0 && account.rate_state != "measured" && account.rate_state != "credits" {
        let reason = if account.rate_state.is_empty() {
            "unreadable".to_owned()
        } else {
            account.rate_state.clone()
        };
        return Ok(unmeasured(MarkKind::Rate, reason));
    }
    if let MemoryRead::Unmeasured(reason) = memory {
        return Ok(unmeasured(MarkKind::Memory, reason));
    }
    let mut m = Marks::new(MarkKey::Below, succession);
    m.own = Some((account.state, account.seat));
    m.headroom = headroom_field;
    m.mark = context_pct.min(CONTEXT_PCT_CEILING).to_string();
    m.context = context_read;
    m.decision = decision;
    Ok(m)
}

enum MemoryRead {
    /// No mark set, or no cap on the level judged.
    Inert,
    Below,
    Reached {
        used: u32,
        mark: u32,
    },
    Unmeasured(String),
}

/// The calls the duty makes beyond its own reads, injected so a row plants
/// the answers; production assembles them in [`register`]'s body from
/// [`judge_marks`], the walk, the accounts judge, the runtime's job launcher
/// and the one runner.
pub struct Judges<'a> {
    /// The directory the lanes pass's scripts run from.
    pub scripts: PathBuf,
    /// The controller's own marks for the caller and its context reading.
    pub marks: MarksRead<'a>,
    /// The overseer walk a walled succession chooses its successor by.
    pub walk: WalkRead<'a>,
    /// The wall relaunch, the walled lane's close and its `launch-lane`
    /// (`lanes::Relaunch`), started as a detached job.
    pub relaunch: RelaunchStart<'a>,
    /// The capped groups' OOM kill count on the pane process's cgroup path.
    pub memory: PaneMemoryRead<'a>,
}

pub type MarksRead<'a> = &'a dyn Fn(&Caller, Option<&str>) -> Result<Marks, String>;
pub type WalkRead<'a> = &'a dyn Fn(&WalkRequest) -> crate::error::Result<walk::Walked>;
/// The relaunch started as a detached job; `Err` the launcher's refusal.
pub type RelaunchStart<'a> = &'a dyn Fn(&Relaunch) -> Result<(), String>;
pub type PaneMemoryRead<'a> = &'a dyn Fn(u32) -> Reading<Option<u64>>;

/// The job name and record of a wall relaunch, beside its log.
fn relaunch_record(item: &str, log: &Path) -> (String, PathBuf) {
    (format!("wall-relaunch-{item}"), log.with_extension("unit"))
}

/// Where a relaunch's exit status lands: `<marker>.exit`, the file its
/// wrapper writes last.
pub fn relaunch_exit_path(marker: &Path) -> PathBuf {
    PathBuf::from(format!("{}.exit", marker.display()))
}

/// The relaunch runs in its controller's checkout for a local lane and
/// publishes its status, account
/// move and runtime replies together, so a later pass can settle it
/// without interpreting an earlier attempt's output in the shared log.
/// The mailbox halt check already requires jq before starting recovery.
const RELAUNCH_WRAPPER: &str = r#"
log="$1"; exit_file="$2"; launch_cwd="$3"; export AGENT_RUNTIME_TMUX_SESSION="$4"
move="$5"; entry="$6"; state="$7"; close="$8"; launch="$9"
run_op() {
    rc=0
    reply=$(exec 2>>"$log" || exit; cd -- "$launch_cwd" &&
        "$entry" --state-dir "$state" op --fleet --effect-exit --request "$1") || rc=$?
    printf '%s\n' "$reply" >>"$log"
}
rc=0
if [ -n "$close" ]; then
    stage=close
    run_op "$close"
fi
if [ "$rc" -eq 0 ]; then
    stage=launch
    run_op "$launch"
fi
receipt=$(mktemp "${exit_file%/*}/.relaunch-exit.XXXXXX") || exit 1
trap 'rm -f -- "$receipt"' EXIT
printf '%s' "${reply##*$'\n'}" |
    jq -Rsc --argjson exit "$rc" --argjson move "$move" --arg stage "$stage" \
        --arg cwd "$launch_cwd" --arg session "$AGENT_RUNTIME_TMUX_SESSION" \
        --arg entry "$entry" --arg state "$state" --arg launch "$launch" '
        {protocol: "orch-wall-relaunch-v1", exit: $exit, move: $move,
         stage: $stage, reply: (try fromjson catch null)}
        | if $stage == "close" and $exit == 75 then
              .continuation = {$cwd, $session, $entry, $state, $launch}
          else . end
    ' >"$receipt" 2>>"$log" &&
    mv -- "$receipt" "$exit_file" || exit 1
exit "$rc"
"#;

#[derive(Serialize, serde::Deserialize)]
struct RelaunchMove {
    to: String,
    from: String,
    route: RelaunchRoute,
}

#[derive(serde::Deserialize)]
struct RelaunchContinuation {
    cwd: PathBuf,
    session: String,
    entry: String,
    state: String,
    launch: String,
}

fn continue_relaunch(
    marker: &Marker,
    marker_path: &Path,
    destination: &RelaunchMove,
    next: RelaunchContinuation,
    now: u64,
) -> Result<JobLaunch, String> {
    let log = Path::new(&marker.log);
    let exit = relaunch_exit_path(marker_path);
    let args = relaunch_argv(
        &exit,
        log,
        &next.cwd,
        &next.session,
        destination,
        vec![next.entry, next.state, String::new(), next.launch],
    );
    // The launch owns a fresh prepare window. Replacing the marker also
    // consumes the close receipt before the job can publish its receipt.
    wall::write_relaunch_marker(marker_path, &marker.item, now, log).map_err(|e| e.to_string())?;
    Ok(relaunch_through_runtime(
        &marker.item,
        log,
        &args,
        now,
        &agent_runtime::clock::SystemClock,
    ))
}

#[allow(
    clippy::disallowed_methods,
    reason = "write the relaunch's terminal receipt when its continuation could not start"
)]
fn record_relaunch_start(
    started: JobLaunch,
    marker: &Marker,
    exit: &Path,
    destination: &RelaunchMove,
    out: &mut Produced,
) -> Result<(), String> {
    match started {
        JobLaunch::Started { .. } => Ok(()),
        JobLaunch::Unanswered { cause } => {
            let detail = format!(
                "relaunch-start-unanswered item={} cause={cause}",
                marker.item
            );
            out.failed.get_or_insert_with(|| detail.clone());
            out.events.push(Event::Tail(detail));
            Ok(())
        }
        JobLaunch::Refused { cause } => {
            let error = agent_runtime::Error::refused("job-launch-failed", &[("cause", &cause)]);
            let reply = crate::protocol::Reply::<Value>::refused(&error.into());
            // Only a definite refusal can stand in for the job's receipt.
            agent_runtime::record::replace_atomically(
                exit,
                &json!({
                    "protocol": "orch-wall-relaunch-v1",
                    "exit": 1,
                    "stage": RelaunchStage::Launch,
                    "move": destination,
                    "reply": reply,
                }),
            )
            .map_err(|e| e.to_string())
        }
    }
}

#[derive(Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(super) enum RelaunchRoute {
    Wall {
        lane: String,
        session_since: Option<String>,
    },
    Provider {
        note: String,
    },
    Restart,
}

pub(super) fn relaunch_command(
    relaunch: &Relaunch,
    route: RelaunchRoute,
    args: Vec<String>,
) -> Vec<String> {
    relaunch_argv(
        &relaunch_exit_path(&relaunch.marker),
        &relaunch.log,
        &relaunch.cwd,
        &relaunch.session,
        &RelaunchMove {
            to: relaunch.to.clone(),
            from: relaunch.spent.clone(),
            route,
        },
        args,
    )
}

fn relaunch_argv(
    exit: &Path,
    log: &Path,
    cwd: &Path,
    session: &str,
    moved: &RelaunchMove,
    args: Vec<String>,
) -> Vec<String> {
    let mut command = vec![
        "bash".to_owned(),
        "-c".to_owned(),
        RELAUNCH_WRAPPER.to_owned(),
        "wall-relaunch".to_owned(),
        log.display().to_string(),
        exit.display().to_string(),
        cwd.display().to_string(),
        session.to_owned(),
        serde_json::to_string(moved).expect("relaunch move consists of strings"),
    ];
    command.extend(args);
    command
}

/// The scripts directory under the project's orch install.
pub fn scripts_dir(project: &Path) -> PathBuf {
    project.join(".agents/skills/orch/scripts")
}

/// The wall relaunch as a job of the runtime's launcher: the record's own
/// line, detached, its exit status landing beside the marker. The unit is
/// keyed by the pass's wall second, so a relaunch never takes the name of
/// an earlier one of the same item that still runs.
fn relaunch_through_runtime(
    item: &str,
    log: &Path,
    args: &[String],
    now: u64,
    clock: &dyn agent_runtime::clock::Clock,
) -> JobLaunch {
    let (name, record) = relaunch_record(item, log);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let launched = agent_runtime::effects::job::launch_recorded(
        &name,
        &now.to_string(),
        &record,
        &argv,
        None,
        agent_runtime::effects::job::Bounds::default(),
        clock,
    );
    launched.answer()
}

/// A launch that may have started is read as started: the marker written
/// before it owns its outcome, said from the relaunch's status or as stuck
/// past the prepare bound. A refused launch ran nothing.
fn relaunch_started(launch: agent_runtime::effects::job::Launch) -> Result<(), String> {
    use agent_runtime::effects::job::Launch;
    match launch {
        Launch::Started { .. } | Launch::Unanswered { .. } => Ok(()),
        Launch::Refused { cause } => Err(cause),
    }
}

/// The reads of one pass, three-valued each.
struct Reads {
    process: ProcessReading,
    screen: Result<String, String>,
    rows: Option<Reading<SessionObservation>>,
    /// The row is a Codex or Copilot session's own record of its failed
    /// last turn (`Readers::session_failure`), not a hook's.
    record_failure: bool,
    /// A pane holding only shells whose harness is proven gone: its
    /// recorded process read gone, or no process recorded under a record
    /// that names a harness, the reading a start takes as `harness-gone`.
    /// What makes such a pane the session's end rather than a moment
    /// between programs. Read nowhere else.
    harness_gone: bool,
}

/// One pass's inputs.
pub struct Pass<'a> {
    pub fleet: &'a FleetState,
    pub readers: &'a LaneReaders<'a>,
    pub judges: &'a Judges<'a>,
    pub baseline: &'a Baseline,
    pub settings: &'a WatchSettings,
    pub succession: Succession,
    /// `AGENT_RUNTIME_CONTROLLER_PREFERENCE`, which the mark line's payload names;
    /// `None` where the setting names none.
    pub preference: Option<&'a str>,
    pub now: u64,
    /// The one request the duty makes: `request-transfer`, as the `op`
    /// command runs it; `Ok` is the intent it persisted, `Err` the
    /// refusal's text.
    pub transfer: &'a dyn Fn(RequestTransfer) -> Result<String, String>,
    /// The overseer's context record, `context.json` in the overseer
    /// mailbox; `None` where the fleet has no mailbox root to read it in.
    pub context_record: Option<&'a Path>,
    /// The owner's alert for a standing gap or a death, one notice through
    /// the overseer mailbox (`lane-mail notice --item overseer --to owner`)
    /// written to the named file under the state directory; `Ok` once the
    /// owner holds the words, `Err` with the cause where it was not sent.
    pub alert: &'a dyn Fn(&str, &str) -> Result<(), String>,
    /// The tmux server the fleet's reach names, where the controller's
    /// server is looked for after the one its record names.
    pub server: Option<&'a Path>,
}

/// The verdict of the record's session from the reads: a terminal pane
/// failure or login wall before the exit record, rows and other pane states.
fn judge(
    record: &Record,
    reads: &Reads,
    pane: Option<&State>,
    marks: &mut dyn FnMut() -> Option<Marks>,
) -> Verdict {
    let bare = matches!(reads.process, ProcessReading::ShellsOnly);
    if let Err(cause) = &reads.screen {
        return Verdict::Unreadable {
            cause: cause.clone(),
        };
    }
    if let ProcessReading::Unread { cause } = reads.process {
        return Verdict::Unreadable {
            cause: cause.to_owned(),
        };
    }
    let Some(state) = pane else {
        return Verdict::Unreadable {
            cause: "harness-unrecorded".to_owned(),
        };
    };
    if *state == State::ManagedPolicyFailed {
        return Verdict::Exited {
            source: Source::Pane,
        };
    }
    if let State::Walled {
        kind: WallKind::Auth,
        banner,
    } = state
    {
        return Verdict::Walled {
            source: Source::Auth,
            kind: WallKind::Auth,
            text: banner.clone(),
        };
    }
    if record.exit_status.is_some() && bare {
        return Verdict::Exited {
            source: Source::Record,
        };
    }
    if let Some(Reading::Live(row)) = &reads.rows {
        match row.verdict {
            SessionVerdict::Ended if bare => {
                return Verdict::Exited {
                    source: Source::Rows,
                };
            }
            // The last row is the harness's record of its own wall, and a
            // pane holding only shells has no harness left behind that wall.
            SessionVerdict::Walled { .. } if bare => {
                return Verdict::Exited {
                    source: Source::Process,
                };
            }
            SessionVerdict::Walled { kind } => {
                let message = row
                    .message
                    .clone()
                    .unwrap_or_else(|| "message=unrecorded".to_owned());
                // A hook row's usage wall stands unless the account
                // judgement measures room (`overseer-wall-lifted`); an auth
                // wall stands whatever it reads, and so does a failed turn
                // the session's own record holds, since no turn ran after
                // it and Copilot's 429 rate limit is no window an account
                // reading measures.
                if kind == WallKind::Usage
                    && !reads.record_failure
                    && marks().is_some_and(|m| m.reads_room())
                {
                    return Verdict::Live;
                }
                return Verdict::Walled {
                    source: Source::Rows,
                    kind,
                    text: message,
                };
            }
            SessionVerdict::Wedged => {
                return Verdict::Exited {
                    source: if bare {
                        Source::Process
                    } else {
                        Source::Context
                    },
                };
            }
            SessionVerdict::Ended | SessionVerdict::Live => {
                return if bare {
                    Verdict::Exited {
                        source: Source::Process,
                    }
                } else {
                    Verdict::Live
                };
            }
            SessionVerdict::Unsupported => {}
        }
    }
    match state {
        State::ManagedPolicyFailed => unreachable!("terminal pane failure takes precedence"),
        State::Exited => Verdict::Exited {
            source: Source::Process,
        },
        State::Walled {
            kind: WallKind::Usage,
            banner,
        } => {
            // The screen never decides alone: the overseer's pane carries
            // every lane's banner it relayed. The account judgement
            // confirms it or the session reads as the working overseer it
            // looks like.
            if marks().is_some_and(|m| m.confirms_wall()) {
                Verdict::Walled {
                    source: Source::Pane,
                    kind: WallKind::Usage,
                    text: banner.clone(),
                }
            } else {
                Verdict::Live
            }
        }
        State::Walled {
            kind: WallKind::Auth,
            ..
        }
        | State::Idle
        | State::Working
        | State::Asking { .. }
        | State::RateLimitSwitch
        | State::Unjudged { .. } => Verdict::Live,
    }
}

/// A controller its provider stopped (`stop::Kind::Provider`) is resumed
/// on its own account once per pass, a fresh resume row each pass, which
/// the wake types once: a Claude or Pi StopFailure row names the stop, a
/// Codex or Copilot session's own record or its screen below the current
/// user turn does, Codex's capacity refusal among them. Past the patience
/// `stop::action` holds, and under succession on, it moves to the first
/// entry on another provider the walk finds room on, asked and settled as
/// every other succession is ([`request`], [`transfer_settled`]); with
/// none, a move refused or asked no more, it is resumed still. The first
/// turn that returns ends the episode and its rows.
fn continue_overseer(
    record: &Record,
    reads: &Reads,
    idle: IdleTurn,
    pass: &Pass,
    out: &mut Produced,
) {
    let (Some(harness), Ok(screen)) = (record.harness, &reads.screen) else {
        return;
    };
    let pane_key = record.terminal_key();
    let target = wake::OVERSEER_TARGET;
    // A wall's resume is the walled case's, asked on a turn that already
    // returned: that return does not answer it.
    let prior = pass.baseline.get(wake::RESUME_KIND, target).filter(|row| {
        wake::resume_cause(row, &pane_key).is_some_and(|cause| cause != wake::WALL_CAUSE)
    });
    let row = match &reads.rows {
        Some(Reading::Live(row)) if row.harness.as_deref() == Some(harness.name()) => Some(row),
        Some(Reading::Live(_) | Reading::Gone | Reading::Unreadable { .. }) | None => None,
    };
    let failed = row.and_then(|row| row.idle.as_ref());
    let (cause, finished) = match harness {
        Harness::Claude | Harness::Pi => match failed {
            Some(SessionIdle::Failed { cause }) => (Some(cause.as_str()), false),
            Some(SessionIdle::Returned) => (None, true),
            None => (None, false),
        },
        // The session's own record names the failed turn; the screen's
        // provider error and Codex's capacity refusal are the same stop
        // read off the pane.
        Harness::Codex | Harness::Copilot => match (failed, idle) {
            (Some(SessionIdle::Failed { .. }), _)
            | (_, IdleTurn::ApiError | IdleTurn::Capacity) => (Some(stop::API_ERROR), false),
            (Some(SessionIdle::Returned) | None, IdleTurn::Ordinary { after_prompt }) => {
                (None, after_prompt)
            }
        },
    };
    let episode = pass.baseline.get(PROVIDER_ROW, &pane_key);
    let Some(cause) = cause.filter(|cause| wake::can_continue(harness, cause, false)) else {
        if finished {
            if prior.is_some() {
                out.changes.push(clear(wake::RESUME_KIND, target));
            }
            if episode.is_some() {
                end_provider_episode(&pane_key, out);
            }
        }
        return;
    };
    let key = match harness {
        Harness::Claude | Harness::Pi => {
            let Some(row) = row else { return };
            format!("{pane_key}|row:{}", row.position)
        }
        Harness::Codex | Harness::Copilot => format!(
            "{pane_key}|{:?}|{}",
            row.map(|row| row.position),
            agent_runtime::session::text_digest(screen)
        ),
    };
    let recorded = episode.and_then(|value| {
        let (since, last) = value.split_once('|')?;
        Some(stop::Episode {
            since: since.parse().ok()?,
            last: last.parse().ok()?,
        })
    });
    let standing = stop::standing(recorded, pass.now);
    if standing.is_none() && episode.is_some() {
        end_provider_episode(&pane_key, out);
    }
    let since = standing.unwrap_or(pass.now);
    out.changes.push(set(
        PROVIDER_ROW,
        &pane_key,
        format!("{since}|{}", pass.now),
    ));
    let moving = standing.and_then(|_| pass.baseline.get(PROVIDER_MOVE_ROW, &pane_key));
    let resume = |out: &mut Produced| {
        out.changes.push(set(
            wake::RESUME_KIND,
            target,
            format!("{cause}|{key}|pass:{}", pass.now),
        ));
    };
    if moving == Some("requested") {
        transfer_settled(record, PROVIDER_MOVE_ROW, &pane_key, "", pass, out);
        resume(out);
        return;
    }
    let age = Duration::from_secs(pass.now.saturating_sub(since));
    let ground = |room| stop::Ground {
        own_room: true,
        room,
        reset: false,
        resets: &[],
    };
    // The patience is the action's own: asked as though another provider
    // had room, a session still inside it is resumed with no walk. Under
    // succession off, or once a failed move is asked no more, no move is
    // asked and the session is resumed.
    let may_move = pass.succession == Succession::On && moving != Some("reported");
    let successor = (may_move
        && stop::action(Kind::Provider, age, Session::Overseer, ground(true))
            == Action::MoveProvider)
        .then(|| provider_successor(record, harness, pass, out))
        .flatten();
    match stop::action(
        Kind::Provider,
        age,
        Session::Overseer,
        ground(successor.is_some()),
    ) {
        Action::Resume => resume(out),
        Action::MoveProvider => {
            let (Some(successor), Some(spent)) = (successor, record.account.clone()) else {
                unreachable!("a provider move is asked only on a successor the walk chose")
            };
            let (transfer_cause, exclude_account) = if harness == Harness::Pi
                && successor.harness.as_deref() == Some(Harness::Pi.name())
                && successor
                    .account
                    .as_deref()
                    .or(successor.home.as_deref())
                    .is_some_and(|account| canon(account) == canon(&spent))
            {
                (TransferCause::ProviderMove, None)
            } else {
                (TransferCause::Walled, Some(spent))
            };
            let asked = RequestTransfer {
                expected: record.expected(),
                successor,
                brief_file: None,
                session: None,
                cause: transfer_cause,
                exclude_account,
                handoff_session_id: None,
                recovery: None,
                death: None,
            };
            match request(PROVIDER_MOVE_ROW, &pane_key, "", asked, pass, out) {
                Some(intent) => context::note(
                    "overseer-provider-move",
                    &format!(
                        "pane={} cause={cause} since={since} intent={intent}",
                        record.predecessor_name()
                    ),
                ),
                // A refused move leaves the session where it stopped.
                None => resume(out),
            }
        }
        Action::MoveAccount { .. }
        | Action::WaitForReset
        | Action::Notify { .. }
        | Action::NotifyReset { .. } => {
            unreachable!("a provider stop is resumed or moved to another provider")
        }
    }
}

/// The successor of a provider stop past its patience: the walk's first
/// entry with room on another provider, the accounts a failed attempt left
/// unproved held out. A record naming no account does not move
/// (`successor::stop_walk`); neither does a walk that chose none or left
/// an entry unread, whose next pass walks again, nor a controller whose
/// permission is unread, which nothing walks for.
fn provider_successor(
    record: &Record,
    harness: Harness,
    pass: &Pass,
    out: &mut Produced,
) -> Option<Pending> {
    let caller = match record.posture() {
        Ok(posture) => Caller::of(record, posture),
        Err(unread) => {
            successor_unread(&unread.line(), out);
            return None;
        }
    };
    let mut request = choice::stop_walk(
        &caller,
        harness,
        Leaving::Provider {
            preference: pass.preference.unwrap_or(DEFAULT_CONTROLLER_PREFERENCE),
        },
    )?;
    choice::hold_unproved(&mut request, unproved(pass), pass.now);
    match walk_successor(&caller, &request, pass, out) {
        Found::Successor(pending) => Some(*pending),
        Found::None(_) | Found::Unread(_) => None,
    }
}

/// A provider stop's episode ended: its rows and the move it asked go.
fn end_provider_episode(key: &str, out: &mut Produced) {
    for row in [PROVIDER_ROW, PROVIDER_MOVE_ROW, TRANSFER_ROW, NOTICE_ROW] {
        out.changes.push(clear(row, key));
    }
}

fn set(kind: &str, identity: &str, value: String) -> Change {
    Change::Set {
        kind: kind.to_owned(),
        identity: identity.to_owned(),
        value,
    }
}

fn clear(kind: &str, identity: &str) -> Change {
    Change::Clear {
        kind: kind.to_owned(),
        identity: identity.to_owned(),
    }
}

/// The rows this duty keeps, keyed by the pane key.
const ROWS: [&str; 12] = [
    "overseer-dead",
    "overseer-walled",
    WALLED_AT_ROW,
    WALL_RESET_ROW,
    "overseer-mark",
    TRANSFER_ROW,
    context::GAP_ROW,
    OOM_ROW,
    DEAD_ALERT_ROW,
    PROVIDER_ROW,
    PROVIDER_MOVE_ROW,
    NOTICE_ROW,
];

/// A dead recovery's transfers: the first and one more after a failure the
/// next attempt may not repeat.
const DEAD_ATTEMPTS: u32 = 2;

/// A provider stop's episode on the controller's pane, `<since>|<last>`:
/// the epoch seconds its first failed turn was read at and its latest.
const PROVIDER_ROW: &str = "overseer-provider-stop";

/// The move to another provider a provider stop's episode asked, in the
/// case row's words: `requested` while its transfer row names the intent,
/// `announced` where a failure may be asked again, `reported` once it is
/// asked no more.
const PROVIDER_MOVE_ROW: &str = "overseer-provider-move";

/// The notices an episode on the controller's pane has given, their states
/// (the `*_STATE` constants [`notice`] takes) space-separated, so each is
/// given once per episode.
const NOTICE_ROW: &str = "overseer-notice";

/// One notice owed to the owner, keyed `<pane key>|<state>|<epoch owed>`,
/// its words the value: sent on each pass until the mailbox takes it, then
/// gone. No episode's end clears it, and it is no pane's row.
const OWED_ROW: &str = "overseer-notice-owed";

/// The ended sign-in's notice file under the state directory.
const AUTH_ALERT_FILE: &str = "overseer-auth-wall.txt";
/// The no-successor notice file under the state directory.
const NO_SUCCESSOR_ALERT_FILE: &str = "overseer-no-successor.txt";

/// The owner's alert for the death the `overseer-dead` row said, `alerted`
/// once the owner holds the words; owed while the death stands without it.
const DEAD_ALERT_ROW: &str = "overseer-dead-alert";

/// The live controller's last OOM kill count on its control-group path,
/// the caps' count a death is judged against; `memory-cap` once a death
/// read it risen, which the death's transfer carries.
const OOM_ROW: &str = "overseer-oom";

/// The row naming the transfer a `requested` case row asked for,
/// `<attempt>:<intent>`: the case row is the admission, and the intent's
/// own outcome is what the next pass reads.
const TRANSFER_ROW: &str = "overseer-transfer";

/// The duty's pass: the one verdict, stored in `slot`, then the count, the
/// line and the request.
pub fn observe(pass: &Pass, slot: &Slot) -> Produced {
    observe_with_reset_bound(pass, slot, DEFAULT_CONTROLLER_RESET_WAIT_SECS)
}

fn observe_with_reset_bound(pass: &Pass, slot: &Slot, reset_wait_secs: u64) -> Produced {
    let mut out = Produced::default();
    let judged = pass_verdict(pass, &mut out, reset_wait_secs);
    slot.store(judged);
    out
}

fn pass_verdict(pass: &Pass, out: &mut Produced, reset_wait_secs: u64) -> Judged {
    let at = pass.now;
    let judged = |verdict: Verdict, pane_key: Option<String>| Judged {
        verdict,
        pane_key,
        at,
    };
    owed_notices(pass, out);
    if let Some(intent) = pass
        .fleet
        .intents
        .iter()
        .find(|i| i.open() && i.op.on_controller())
    {
        return judged(
            Verdict::Transferring {
                intent: intent.id.clone(),
            },
            None,
        );
    }
    if let Some(overseer) = pass.fleet.overseer.as_ref() {
        if overseer.extra.get("off").is_some_and(|off| !off.is_null()) {
            return judged(
                Verdict::Unwatched {
                    cause: "controller-off",
                },
                None,
            );
        }
        let verdict = match agent_runtime::controller::status::observe_herdr(overseer) {
            Ok(Some(true)) => Some(Verdict::Live),
            Ok(Some(false)) => Some(Verdict::Exited {
                source: Source::Pane,
            }),
            Ok(None) => None,
            Err(error) => Some(Verdict::Unreadable {
                cause: error.key().to_owned(),
            }),
        };
        if let Some(verdict) = verdict {
            return judged(verdict, None);
        }
    }
    let Some(record) = Record::read(pass.fleet.overseer.as_ref()) else {
        return judged(
            Verdict::Unwatched {
                cause: "record-unnamed",
            },
            None,
        );
    };
    let RecordHost::Tmux {
        server,
        server_start,
        pane: pane_id,
        ..
    } = &record.host
    else {
        unreachable!("a Herdr controller is judged by its binding alone")
    };
    let key = record.terminal_key();
    // Rows of a pane that is no longer the controller's go with it.
    for kind in ROWS {
        for identity in pass.baseline.identities(kind) {
            if identity != key {
                out.changes.push(clear(kind, &identity));
            }
        }
    }
    // `None` is the pane id gone from the very server the record names,
    // confirmed by pid and start, kept there dead after its process exited,
    // or that server proven gone, its pid dead or reused: no session runs in
    // a pane that is gone or dead.
    let sockets = agent_runtime::effects::fleet_sockets(
        &[],
        pass.fleet.overseer.as_ref().and_then(overseer_socket),
        pass.server.map(Path::to_path_buf),
    );
    let (reads, pane_pid) =
        match (pass.readers.pane)(sockets.fallback(), *server, *server_start, pane_id) {
            Reading::Live(PaneState::Running(fields)) => {
                let process =
                    (pass.readers.foreground)(fields.pid, record.harness, record.identity.as_ref());
                let harness_gone = matches!(process, ProcessReading::ShellsOnly)
                    && match record.identity.as_ref() {
                        Some(id) => matches!((pass.readers.start_epoch)(id), Reading::Gone),
                        None => record.harness.is_some(),
                    };
                let (rows, record_failure) = session_rows(&record, pass);
                (
                    Some(Reads {
                        process,
                        screen: (pass.readers.capture)(&fields.pane),
                        rows,
                        record_failure,
                        harness_gone,
                    }),
                    Some(fields.pid),
                )
            }
            Reading::Live(PaneState::Dead(_)) | Reading::Gone => (None, None),
            Reading::Unreadable { cause } => {
                return judged(
                    Verdict::Unreadable {
                        cause: cause.to_owned(),
                    },
                    Some(key),
                );
            }
        };
    // The overseer's own context record, read once per pass where the
    // fleet has a mailbox root: the reading the judge is handed, the
    // wedge and the stale and gap judgements all read this one record.
    let (context, context_ms) = pass.context_record.map_or((None, None), |path| {
        let (owned, at_ms) =
            context::own_with_time(path, record.session_rows.as_deref(), &key, record.harness);
        (Some(owned), at_ms)
    });
    let context_arg = match &context {
        Some(Owned::Own(r)) => r.context_arg(),
        Some(Owned::Other | Owned::Absent | Owned::Unreadable { .. }) | None => None,
    };
    // The account judgement, read at most once per pass and only where a
    // reading asks for it; a failed read keeps its cause for the walled
    // episode's reset (`own_reset`). It is read whatever the controller's
    // permission: it finds a wall and lifts one, which decide no posture;
    // only the replacement refuses on an unread permission.
    let caller = Caller::of(&record, Posture::Stored);
    let read_marks = || (pass.judges.marks)(&caller, context_arg.as_deref());
    let mut marks_read: Option<Result<Marks, String>> = None;
    let mut marks = || -> Option<Marks> { marks_read.get_or_insert_with(read_marks).clone().ok() };
    let pane = reads.as_ref().and_then(|reads| {
        Some(observe::observe_pane(
            reads.screen.as_ref().ok()?,
            record.harness?,
            &reads.process,
            None,
        ))
    });
    // A pending case's pane is judged first: a pane that runs a turn, read
    // without room or with it (Pi keeps the last turn's usage error on its
    // screen while the next turn works), is the overseer resumed, so no
    // standing failure row, account reading or reserve walls or moves it.
    // The case stays pending while a transfer its walk asked is outstanding
    // (its row `requested`, or `announced` again after a failure), marked
    // by the episode's pending notice: a pass that reads it live then still
    // settles that transfer before anything ends the wall.
    let pending = match pass.baseline.get("overseer-walled", &key) {
        Some(PENDING) => true,
        Some("requested" | "announced") => pass
            .baseline
            .get(NOTICE_ROW, &key)
            .is_some_and(|told| told.split(' ').any(|told| told == WALLED_STATE)),
        Some(_) | None => false,
    };
    let with_room = || {
        reads.as_ref().and_then(|reads| {
            Some(
                observe::observe_pane(
                    reads.screen.as_ref().ok()?,
                    record.harness?,
                    &reads.process,
                    Some(true),
                )
                .state,
            )
        })
    };
    // An announced wall whose walk is not yet pending, or the transfer that
    // walk asked, also stays walled until a reading with room or a returned
    // turn ends it, so a pass settles that transfer first.
    let announced = !pending
        && matches!(
            pass.baseline.get("overseer-walled", &key),
            Some("announced" | "requested")
        );
    let turn = || {
        pane.as_ref()
            .is_some_and(|pane| pane.state == State::Working)
            || with_room() == Some(State::Working)
    };
    let working = pending && turn();
    let returned = announced && turn();
    let mut verdict = match &reads {
        Some(_) if working => Verdict::Live,
        Some(reads) => judge(
            &record,
            reads,
            pane.as_ref().map(|pane| &pane.state),
            &mut marks,
        ),
        None => Verdict::Exited {
            source: Source::Pane,
        },
    };
    let mut reserve = false;
    if verdict == Verdict::Live
        && !working
        && let Some(m) = marks()
        && m.reached_usage_trigger()
        && m.value == "0"
    {
        if m.reserve_only {
            reserve = true;
        } else {
            verdict = Verdict::Walled {
                source: Source::Account,
                kind: WallKind::Usage,
                text: format!(
                    "account={} headroom=0 resets={}",
                    if m.account.is_empty() {
                        "unknown"
                    } else {
                        &m.account
                    },
                    if m.resets.is_empty() {
                        "none"
                    } else {
                        &m.resets
                    }
                ),
            };
        }
    }
    // A harness whose recorded context fills its window takes no turn
    // again, and nothing but a relaunch ends that: read as dead,
    // `source=context`, on the same count of passes a death takes, so one
    // reading caught between a turn's reading and its failure never
    // relaunches a session.
    if verdict == Verdict::Live
        && let Some(Owned::Own(r)) = &context
        && r.gap.is_none()
        && wedged(r, &record, pass)
    {
        verdict = Verdict::Exited {
            source: Source::Context,
        };
    }
    let marks_now = marks_read.clone().and_then(Result::ok);
    // A pending wall's episode ends through the walk or on one proof: its
    // own account read with room and its pane, judged with that room, idle
    // for the resume. A running turn holds the episode without ending it,
    // so its rows stand for the passes after it. Any other pass keeps the
    // wall: a screen or account wall reads live where the account read
    // failed or left its headroom unread, a banner screen reads walled
    // until room is judged on it, and a turn that stopped leaves the wall
    // it ran on, so the pass is walked and its reset read as on a walled
    // one.
    let mut resume = false;
    if verdict == Verdict::Live && pending && !working {
        let room = marks_now.as_ref().is_some_and(Marks::reads_room);
        if room && with_room() == Some(State::Idle) {
            resume = true;
        } else {
            verdict = Verdict::Walled {
                source: Source::Account,
                kind: WallKind::Usage,
                text: format!("pending-wall room={room}"),
            };
        }
    }
    if verdict == Verdict::Live
        && announced
        && !returned
        && !marks_now.as_ref().is_some_and(Marks::reads_room)
    {
        verdict = Verdict::Walled {
            source: Source::Account,
            kind: WallKind::Usage,
            text: "announced-wall room=false".to_owned(),
        };
    }
    let held = pending && working;
    let (case, source, passes_needed) = match &verdict {
        Verdict::Exited { source } => (
            Some(OverseerCase::Dead),
            *source,
            if death_proven(*source, reads.as_ref()) {
                1
            } else {
                pass.settings.dead_passes
            },
        ),
        Verdict::Walled { source, .. } => (
            Some(OverseerCase::Walled),
            *source,
            if *source == Source::Pane {
                pass.settings.dead_passes
            } else {
                1
            },
        ),
        Verdict::Live if reserve => (Some(OverseerCase::Reserve), Source::Account, 1),
        Verdict::Live
        | Verdict::Transferring { .. }
        | Verdict::Unwatched { .. }
        | Verdict::Unreadable { .. } => (None, Source::Pane, 0),
    };
    let Some(case) = case else {
        // Live, or a read that settles nothing: the death count is dropped
        // only on a live reading, never on an unreadable one.
        if verdict == Verdict::Live {
            out.changes.push(clear("overseer-dead", &key));
            out.changes.push(clear(DEAD_ALERT_ROW, &key));
            if resume {
                resume_at_reset(&key, pass, out);
            }
            if !held {
                end_wall(&key, marks_now.as_ref(), pass, out);
            }
            let near_reset = matches!(
                marks_now.as_ref().and_then(|marks| {
                    marks.headroom_reset(record.harness?, pass.now, reset_wait_secs)
                }),
                Some(HeadroomReset::Near(_))
            ) && matches!((&context, pass.context_record),
                (Some(Owned::Own(reading)), Some(path))
                    if reset_context_fresh(reading, path, &record, pass.now));
            mark_check(&record, &key, marks_now.as_ref(), pass, out, near_reset);
            context_check(&record, &key, context.as_ref(), context_ms, pass, out);
            if let Some(pid) = pane_pid {
                oom_baseline(&key, pid, pass, out);
            }
            if let (Some(reads), Some(idle)) = (&reads, pane.and_then(|pane| pane.idle)) {
                continue_overseer(&record, reads, idle, pass, out);
            }
        }
        return judged(verdict, Some(key));
    };
    if pass
        .baseline
        .get(wake::RESUME_KIND, wake::OVERSEER_TARGET)
        .is_some()
    {
        out.changes
            .push(clear(wake::RESUME_KIND, wake::OVERSEER_TARGET));
    }
    out.changes.push(clear(PROVIDER_ROW, &key));
    out.changes.push(clear(PROVIDER_MOVE_ROW, &key));
    let (row, other) = match case {
        OverseerCase::Dead => ("overseer-dead", "overseer-walled"),
        OverseerCase::Walled | OverseerCase::Reserve => ("overseer-walled", "overseer-dead"),
    };
    out.changes.push(clear(other, &key));
    out.changes.push(clear("overseer-mark", &key));
    if case != OverseerCase::Dead {
        out.changes.push(clear(DEAD_ALERT_ROW, &key));
    }
    // A working overseer on its reserve is the only cased one with a
    // context to judge: neither a dead nor a walled one runs a turn.
    if case == OverseerCase::Reserve {
        context_check(&record, &key, context.as_ref(), context_ms, pass, out);
    }
    let prefix = case_prefix(case);
    let prior = pass.baseline.get(row, &key).unwrap_or("").to_owned();
    // A reserve attempt neither consumes nor suppresses a real failure's
    // recovery.
    let prior = match (case, prior.strip_prefix("reserve:")) {
        (OverseerCase::Reserve, Some(p)) => p.to_owned(),
        (OverseerCase::Reserve, None) => prior,
        (OverseerCase::Dead | OverseerCase::Walled, Some(_)) => String::new(),
        (OverseerCase::Dead | OverseerCase::Walled, None) => prior,
    };
    let plan_relaunch = pass.succession == Succession::On
        && match case {
            OverseerCase::Dead => record.names_successor(),
            OverseerCase::Walled | OverseerCase::Reserve => true,
        };
    if case == OverseerCase::Dead
        && matches!(
            prior.as_str(),
            "reported" | "requested" | "announced" | PENDING
        )
    {
        let text = dead_alert_text(&record, source, passes_needed, plan_relaunch);
        dead_turn(&record, &key, &text, pass, out);
    }
    match prior.as_str() {
        "reported" => return judged(verdict, Some(key)),
        "requested" => {
            transfer_settled(&record, row, &key, prefix, pass, out);
            return judged(verdict, Some(key));
        }
        "announced" | PENDING => {
            // Only an announced episode's reading is the wall's own: the
            // pass that announces it starts the episode's rows afresh. A
            // failed turn the session's own record holds stays walled
            // whatever its account reads.
            let record_held = reads.as_ref().is_some_and(|reads| reads.record_failure);
            let own = match (case, &verdict) {
                (
                    OverseerCase::Walled,
                    Verdict::Walled {
                        kind: WallKind::Usage,
                        ..
                    },
                ) if !record_held => OwnRoom::Lifts(own_reset(
                    &record,
                    &key,
                    marks_read.get_or_insert_with(read_marks),
                    pass,
                    out,
                )),
                _ => OwnRoom::Never,
            };
            transfer(&record, case, &verdict, &key, own, pass, out);
            return judged(verdict, Some(key));
        }
        _ => {}
    }
    let count = prior.parse::<u32>().unwrap_or(0) + 1;
    if count < passes_needed {
        out.changes.push(set(row, &key, format!("{prefix}{count}")));
        return judged(verdict, Some(key));
    }
    // The line, with the wall's own words under it, before anything moves.
    let record_field = match case {
        OverseerCase::Dead if !record.names_successor() => Some(format!("{server}:{pane_id}")),
        OverseerCase::Dead | OverseerCase::Walled | OverseerCase::Reserve => None,
    };
    // A new episode counts its own transfers, owes its own alerts and keeps
    // its own wall's reset: the one this pass's own reading names, which a
    // later failed read keeps.
    out.changes.push(clear(TRANSFER_ROW, &key));
    out.changes.push(clear(DEAD_ALERT_ROW, &key));
    out.changes.push(clear(NOTICE_ROW, &key));
    let reset = match (&verdict, &marks_now) {
        (
            Verdict::Walled {
                kind: WallKind::Usage,
                ..
            },
            Some(marks),
        ) if marks.account_unread().is_none() => agent_runtime::clock::epoch_secs(&marks.resets),
        _ => None,
    };
    out.changes.push(match reset {
        Some(at) => set(WALL_RESET_ROW, &key, at.to_string()),
        None => clear(WALL_RESET_ROW, &key),
    });
    let cause = match case {
        OverseerCase::Dead => pane_pid.and_then(|pid| memory_cap(&key, pid, pass)),
        OverseerCase::Walled | OverseerCase::Reserve => None,
    };
    if let Some(cause) = cause {
        out.changes
            .push(set(OOM_ROW, &key, cause.word().to_owned()));
    }
    out.events.push(Event::OverseerSession {
        case,
        pane: record.predecessor_name(),
        window: terminal_window(&record).to_owned(),
        passes: passes_needed,
        succession: pass.succession,
        source: source.word().to_owned(),
        cause: cause.map(DeathCause::word),
        record: record_field,
    });
    if let Verdict::Walled { source, text, .. } = &verdict {
        let lines: Vec<String> = match source {
            Source::Pane => {
                let slice = reads
                    .as_ref()
                    .and_then(|r| r.screen.as_deref().ok())
                    .map(observe::below_last_turn)
                    .unwrap_or_default();
                banner_payload(&slice, text, pass.settings.tail_lines as usize).unwrap_or_default()
            }
            Source::Auth
            | Source::Record
            | Source::Rows
            | Source::Context
            | Source::Process
            | Source::Account => text.lines().map(str::to_owned).collect(),
        };
        out.events.extend(lines.into_iter().map(Event::Tail));
    }
    // The request, and a death's owner alert, follow on the duty's next run,
    // after the line is on disk: the row says they are owed and the duty asks
    // to run again at once.
    out.changes.push(set(
        row,
        &key,
        format!(
            "{prefix}{}",
            if plan_relaunch {
                "announced"
            } else {
                "reported"
            }
        ),
    ));
    let patience = match case {
        OverseerCase::Dead | OverseerCase::Walled => plan_relaunch,
        OverseerCase::Reserve => false,
    };
    if patience {
        out.changes
            .push(set(WALLED_AT_ROW, &key, pass.now.to_string()));
    }
    out.next_due = (plan_relaunch || case == OverseerCase::Dead).then_some(pass_next_due());
    judged(verdict, Some(key))
}

fn terminal_window(record: &Record) -> &str {
    match &record.host {
        RecordHost::Tmux { window, .. } => window,
        RecordHost::Herdr(_) => "",
    }
}

/// The rows the session's verdict reads, and whether they are the
/// session's own record of a failed turn. A Codex or Copilot session
/// writes no hook row for a failed turn, so its own record is read first
/// for one under its bound session home. A last turn with no failure
/// leaves the hook rows to read, as for Claude and Pi, and so does a record
/// that could not be read, its cause on the log.
fn session_rows(record: &Record, pass: &Pass) -> (Option<Reading<SessionObservation>>, bool) {
    let hook_rows = || {
        record
            .session_rows
            .as_deref()
            .map(|path| (pass.readers.rows)(path).map(rows::observe_session))
    };
    let caller = Caller::of(record, Posture::Stored);
    let (Some(harness @ (Harness::Codex | Harness::Copilot)), Some(home), Some(cwd), Some(id)) = (
        record.harness,
        record
            .harness
            .and_then(|harness| session_home(&caller, harness)),
        caller.cwd.as_deref(),
        pass.fleet
            .overseer
            .as_ref()
            .and_then(|overseer| overseer.session_id.as_deref()),
    ) else {
        return (hook_rows(), false);
    };
    let home = Path::new(home);
    let cwd = Path::new(cwd);
    match (pass.readers.session_failure)(harness, home, cwd, id) {
        Reading::Live(Some(failure)) => (
            Some(Reading::Live(rows::observe_session(rows::failure_row(
                harness, &failure,
            )))),
            true,
        ),
        Reading::Live(None) | Reading::Gone => (hook_rows(), false),
        Reading::Unreadable { cause } => {
            context::note(
                "overseer-record-unreadable",
                &format!(
                    "pane={} harness={harness} cause={cause}",
                    record.predecessor_name()
                ),
            );
            (hook_rows(), false)
        }
    }
}

/// Copilot's recorded native home locates its transcript. Codex keeps
/// the account-first order of the overseer's native failure reader.
pub(super) fn session_home(caller: &Caller, harness: Harness) -> Option<&str> {
    let home = caller.home.as_deref();
    let account = caller.account.as_deref();
    if harness == Harness::Copilot {
        home.or(account)
    } else {
        account.or(home)
    }
}

/// Whether a dead verdict's reads prove the session ended, so its first
/// pass says it: the pane gone, the exit record or the end
/// row over a pane holding only shells, or such a pane whose harness is
/// proven gone. Shells alone beside a recorded process still running, or a
/// context that fills its window, may be a moment between programs, and
/// take the setting's count.
fn death_proven(source: Source, reads: Option<&Reads>) -> bool {
    match source {
        Source::Pane | Source::Record | Source::Rows => true,
        Source::Process => reads.is_some_and(|r| r.harness_gone),
        Source::Context | Source::Auth | Source::Account => false,
    }
}

/// The state word the death's alert row is kept under.
const DEAD_STATE: &str = "dead";

/// The owner's alert for a death the line said: sent until the owner holds
/// the words, then nothing while that death stands.
fn dead_turn(record: &Record, key: &str, text: &str, pass: &Pass, out: &mut Produced) {
    let alert = Alert {
        row: DEAD_ALERT_ROW,
        state: DEAD_STATE,
        file: DEAD_ALERT_FILE,
        sent: (
            "overseer-dead-alerted",
            format!("pane={}", record.predecessor_name()),
        ),
    };
    alert_once(&alert, key, text, pass, out);
}

/// One owner's alert kept under `row` for `state`: its notice file and the
/// line said once the owner holds it.
struct Alert<'a> {
    row: &'a str,
    state: &'a str,
    file: &'a str,
    sent: (&'a str, String),
}

/// The owed-until-alerted turn: `text` is sent unless the row already reads
/// the owner holding the words, and the row is advanced to `alerted` only
/// once the owner holds them, so a send that failed is owed on the next
/// pass.
fn alert_once(alert: &Alert, key: &str, text: &str, pass: &Pass, out: &mut Produced) {
    let prior = pass.baseline.get(alert.row, key).unwrap_or("");
    if Word::of_row(prior, alert.state) == Some(Word::Alerted) {
        return;
    }
    match (pass.alert)(alert.file, text) {
        Ok(()) => {
            context::note(alert.sent.0, &alert.sent.1);
            out.changes
                .push(set(alert.row, key, Word::Alerted.row(alert.state)));
        }
        Err(cause) => context::note(
            "overseer-notice-failed",
            &format!("channel=owner cause={cause}"),
        ),
    }
}

/// The owner's alert for a death: which session ended, what read it, and
/// whether anything replaces it.
fn dead_alert_text(record: &Record, source: Source, passes: u32, recovery: bool) -> String {
    let generation = record
        .generation
        .map_or_else(|| "unrecorded".to_owned(), |g| g.to_string());
    let next = if recovery {
        "The watch requests its recovery; a failed recovery is said as overseer-relaunch-failed on the watch log."
    } else {
        "Nothing replaces it: start a new overseer as the orch skill's workflows/oversee.md says under Controller start and adoption."
    };
    format!(
        "overseer-dead: the overseer in pane {} (window {}, generation {generation}) has ended, read source={} on passes={passes}. {next} The remedy is under overseer-dead in the orch skill's references/overseer-session-events.md.\n",
        record.predecessor_name(),
        terminal_window(record),
        source.word()
    )
}

/// The live controller's OOM kill count kept under [`OOM_ROW`]: the count
/// where the caps on its path read one, the row cleared where no cap
/// stands, the last count kept where the count is unread. Kept whether or
/// not the memory mark is set.
fn oom_baseline(key: &str, pid: u32, pass: &Pass, out: &mut Produced) {
    let kept = pass.baseline.get(OOM_ROW, key);
    match (pass.judges.memory)(pid) {
        Reading::Live(Some(count)) => {
            let count = count.to_string();
            if kept != Some(count.as_str()) {
                out.changes.push(set(OOM_ROW, key, count));
            }
        }
        Reading::Live(None) if kept.is_some() => out.changes.push(clear(OOM_ROW, key)),
        Reading::Live(_) | Reading::Gone | Reading::Unreadable { .. } => {}
    }
}

/// A death's cause read off its control-group path: `memory-cap` where the
/// caps' OOM kill count rose past the last live pass's, nothing where it is
/// unchanged, no cap stands, or either count is unread.
fn memory_cap(key: &str, pid: u32, pass: &Pass) -> Option<DeathCause> {
    let kept: u64 = pass.baseline.get(OOM_ROW, key)?.parse().ok()?;
    match (pass.judges.memory)(pid) {
        Reading::Live(Some(count)) if count > kept => Some(DeathCause::MemoryCap),
        Reading::Live(_) | Reading::Gone | Reading::Unreadable { .. } => None,
    }
}

/// The session's own reading fills its hard limit as judged by
/// [`context::ContextRecord::window_full`], with no Stop row after the reading.
/// A reading the judge cannot take is noted and settles nothing.
fn wedged(r: &context::ContextRecord, record: &Record, pass: &Pass) -> bool {
    let Some(path) = pass.context_record else {
        return false;
    };
    let harness = r.harness.as_deref().and_then(Harness::parse);
    match harness.and_then(|h| r.window_full(h)) {
        Some(true) => {}
        Some(false) => return false,
        None => {
            context::note(
                "overseer-context-unread",
                &format!(
                    "path={} harness={}",
                    path.display(),
                    r.harness.as_deref().unwrap_or("none")
                ),
            );
            return false;
        }
    }
    match context::times(r, path, record.session_rows.as_deref()) {
        Times::Read { at, stop, .. } => stop <= at,
        Times::Unread { path, cause } => {
            context::note(
                "overseer-context-unread",
                &format!("path={} {cause}", path.display()),
            );
            false
        }
    }
}

/// The context record of a working overseer: a gap is one standing gap's
/// turn (`gap_turn`). A reading clears the gap row and is
/// `overseer-context-stale` on every pass [`context::freshness`] reads it
/// stale. A missing or foreign record settles nothing and moves no row.
/// An unreadable record is noted.
fn context_check(
    record: &Record,
    key: &str,
    context: Option<&Owned>,
    at_ms: Option<u64>,
    pass: &Pass,
    out: &mut Produced,
) {
    let (Some(path), Some(owned)) = (pass.context_record, context) else {
        return;
    };
    let r = match owned {
        Owned::Own(r) => r,
        Owned::Other | Owned::Absent => return,
        Owned::Unreadable { path, cause } => {
            context::note(
                "overseer-context-unread",
                &format!("path={} cause={cause}", path.display()),
            );
            return;
        }
    };
    if let Some(gap) = &r.gap {
        gap_turn(record, key, gap, pass, out);
        return;
    }
    out.changes.push(clear(context::GAP_ROW, key));
    match context::freshness(r, path, record, pass.now, at_ms, pass.readers) {
        Freshness::Current { .. } => {}
        Freshness::Stale { age } => out.events.push(Event::OverseerContextStale {
            pane: record.predecessor_name(),
            age,
        }),
        Freshness::Unread { path, cause } => {
            context::note(
                "overseer-context-unread",
                &format!("path={} {cause}", path.display()),
            );
        }
    }
}

/// A retained reading can authorize a reset wait while it is current.
pub(crate) fn reset_context_fresh(
    reading: &context::ContextRecord,
    path: &Path,
    record: &Record,
    now: u64,
) -> bool {
    matches!(context::freshness(reading, path, record, now, None, &LaneReaders::kernel()),
        Freshness::Current { at } if at <= now)
}

/// One standing gap's turn (the owner's turn of `super::owner_alert`):
/// the event on its first pass, the owner's alert
/// on its second, nothing after. The row is the owed mark: `<gap>|told` is
/// written before the alert is owed, and advanced to `<gap>|alerted` only
/// once the owner holds the words, so an alert the owner did not get is
/// sent again on the next pass. A different gap starts the turn again.
fn gap_turn(record: &Record, key: &str, gap: &str, pass: &Pass, out: &mut Produced) {
    let prior = pass.baseline.get(context::GAP_ROW, key).unwrap_or("");
    match Word::of_row(prior, gap) {
        Some(Word::Alerted) => {}
        Some(Word::Told) => {
            match (pass.alert)(
                GAP_ALERT_FILE,
                &context::alert_text(&record.predecessor_name(), gap),
            ) {
                Ok(()) => {
                    context::note(
                        "overseer-context-alerted",
                        &format!("pane={} gap={gap}", record.predecessor_name()),
                    );
                    out.changes
                        .push(set(context::GAP_ROW, key, Word::Alerted.row(gap)));
                }
                Err(cause) => context::note(
                    "overseer-notice-failed",
                    &format!("channel=owner cause={cause}"),
                ),
            }
        }
        None => {
            out.events.push(Event::OverseerContextUnmeasured {
                pane: record.predecessor_name(),
                gap: gap.to_owned(),
            });
            out.changes
                .push(set(context::GAP_ROW, key, Word::Told.row(gap)));
        }
    }
}

/// The instant the announced request is made at: the duty's next slice.
#[allow(
    clippy::disallowed_methods,
    reason = "the one instant the duty asks to run again at, which the runner floors at its next slice"
)]
fn pass_next_due() -> std::time::Instant {
    std::time::Instant::now()
}

/// The transfer a `requested` row asked for, read by its outcome: in
/// flight, or confirmed, it holds, a confirmed transfer having moved the
/// record; failed, it is said as `overseer-relaunch-failed` with the
/// intent's note as its step. A walled or reserve recovery's failure that
/// left its successor's account unproved is asked again on the next run,
/// whose walk holds that account out (agent-runtime's retry over
/// successors); any other failure would ask for the same successor. A dead
/// recovery, its successor held or walked ([`dead_successor`]), is asked
/// [`DEAD_ATTEMPTS`] times by its row. A recovery asked no more is
/// `reported` and, for a dead or walled controller, the owner told once
/// with the step as its cause, whatever pending notice the episode gave.
fn transfer_settled(
    record: &Record,
    row: &str,
    key: &str,
    prefix: &str,
    pass: &Pass,
    out: &mut Produced,
) {
    let Some((attempt, intent_id)) = pass
        .baseline
        .get(TRANSFER_ROW, key)
        .and_then(|v| v.split_once(':'))
        .and_then(|(n, id)| Some((n.parse::<u32>().ok()?, id.to_owned())))
    else {
        return;
    };
    let Some(intent) = pass.fleet.intents.iter().find(|i| i.id == intent_id) else {
        return;
    };
    if intent.open() || intent.outcome == agent_runtime::protocol::Outcome::Confirmed {
        return;
    }
    let observed = |field: &str| {
        intent
            .observation
            .as_ref()
            .and_then(|o| o.get(field))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let step = observed("note")
        .or_else(|| observed("cause"))
        .unwrap_or_else(|| "failed".to_owned());
    let retry = if row == "overseer-dead" {
        attempt < DEAD_ATTEMPTS
    } else {
        left_unproved(intent, pass)
    };
    context::note(
        if prefix.is_empty() {
            "overseer-relaunch-failed"
        } else {
            "overseer-capacity-failed"
        },
        &format!(
            "pane={} attempt={attempt} retry={} step={step}",
            record.predecessor_name(),
            if retry { "pending" } else { "exhausted" }
        ),
    );
    if retry {
        out.changes
            .push(set(row, key, format!("{prefix}announced")));
        out.next_due = Some(pass_next_due());
    } else {
        out.changes.push(set(row, key, format!("{prefix}reported")));
        out.changes.push(clear(TRANSFER_ROW, key));
        if prefix.is_empty() {
            no_successor(record, key, &format!("transfer failed: {step}"), pass, out);
        }
    }
}

/// The epoch seconds a walled or dead case was announced at, keyed by the
/// pane key: an unread walk's or account's patience runs from it, and it
/// names the wall a walled case's resume at the reset is typed for
/// ([`resume_at_reset`]).
const WALLED_AT_ROW: &str = "overseer-walled-at";

/// A walled or dead case's row word once its walk found no successor, or
/// left a provider or a dead case's account unread past its patience.
/// Unlike `reported`, which succession off and spent attempts also leave,
/// the walk is asked again on each pass; a reading of a walled session
/// live with room resumes it on its own account, and a dead case's
/// account read with room starts its held successor there.
const PENDING: &str = "pending";

/// Whether a reading of a walled case's own account can lift it, with that
/// account's kept reset: never for an ended sign-in or a failed turn the
/// session's own record holds, which stay walled whatever it reads.
#[derive(Debug, Clone, Copy)]
enum OwnRoom {
    Never,
    Lifts(Option<u64>),
}

/// A walled case read live with nothing holding it ends: its rows go, a
/// reserve attempt's only once the account reads room, and so do its
/// transfer and its notices, unless a provider stop's episode keeps them.
fn end_wall(key: &str, marks: Option<&Marks>, pass: &Pass, out: &mut Produced) {
    if pass.baseline.get(PROVIDER_ROW, key).is_none() {
        out.changes.push(clear(TRANSFER_ROW, key));
        out.changes.push(clear(NOTICE_ROW, key));
    }
    let prior = pass.baseline.get("overseer-walled", key).unwrap_or("");
    if !prior.starts_with("reserve:") || marks.is_some_and(Marks::reads_room) {
        out.changes.push(clear("overseer-walled", key));
    }
    for row in [WALLED_AT_ROW, WALL_RESET_ROW] {
        out.changes.push(clear(row, key));
    }
}

/// The confirmed reset of a walled episode's own account, epoch seconds,
/// keyed by the pane key: kept while a later account read fails.
const WALL_RESET_ROW: &str = "overseer-wall-reset";

/// The prefix a case's row words carry: a reserve attempt's are kept apart
/// from a real failure's recovery.
fn case_prefix(case: OverseerCase) -> &'static str {
    match case {
        OverseerCase::Reserve => "reserve:",
        OverseerCase::Dead | OverseerCase::Walled => "",
    }
}

/// The announced succession: `request-transfer` with the case's cause and
/// the spent account; a walled case's successor is agent-runtime's walk
/// leaving the spent account (`successor::stop_walk`), the record's
/// unproved accounts held out. A walled case then takes `stop::action`'s
/// step for its wall, over what its `own` account can do: a move to
/// the walk's successor, an ended sign-in's telling the owner once which
/// account to sign in again; with no successor, the case is [`PENDING`]
/// and the owner gets one notice for the episode, which says whether the
/// walk answered none or could not read a provider. A dead case's
/// successor is [`dead_recovery`]'s.
///
/// A walk refused or leaving an entry unread decides no successor: its
/// cause is the duty's failure and the next pass walks again
/// ([`await_successor`]). A refused request is the duty's failure, said
/// on the log by the runner, and the row stands so the next pass asks
/// again. An admitted transfer is `requested` ([`request`]).
fn transfer(
    record: &Record,
    case: OverseerCase,
    verdict: &Verdict,
    key: &str,
    own: OwnRoom,
    pass: &Pass,
    out: &mut Produced,
) {
    let row = match case {
        OverseerCase::Dead => "overseer-dead",
        OverseerCase::Walled | OverseerCase::Reserve => "overseer-walled",
    };
    let prefix = case_prefix(case);
    let (cause, exclude_account, successor, auth_notice) = match case {
        OverseerCase::Dead => {
            let Some(successor) = dead_recovery(record, key, pass, out) else {
                return;
            };
            (TransferCause::Dead, None, successor, None)
        }
        OverseerCase::Walled | OverseerCase::Reserve => {
            let Some((successor, auth_notice)) =
                walled_recovery(record, case, verdict, key, own, pass, out)
            else {
                return;
            };
            (
                TransferCause::Walled,
                record.account.clone(),
                successor,
                auth_notice,
            )
        }
    };
    let death = match case {
        OverseerCase::Dead => (pass.baseline.get(OOM_ROW, key)
            == Some(DeathCause::MemoryCap.word()))
        .then_some(DeathCause::MemoryCap),
        OverseerCase::Walled | OverseerCase::Reserve => None,
    };
    let asked = RequestTransfer {
        expected: record.expected(),
        successor,
        brief_file: None,
        session: None,
        cause,
        exclude_account,
        handoff_session_id: None,
        recovery: None,
        death,
    };
    if request(row, key, prefix, asked, pass, out).is_some()
        && let Some(text) = auth_notice
    {
        notice(record, key, AUTH_STATE, &text, pass, out);
    }
}

/// A walled or reserve case's successor from the walk that leaves its
/// spent account, or `None` where this pass asks nothing, its row and
/// notices written. The account-move notice follows a reserved transfer.
fn walled_recovery(
    record: &Record,
    case: OverseerCase,
    verdict: &Verdict,
    key: &str,
    own: OwnRoom,
    pass: &Pass,
    out: &mut Produced,
) -> Option<(Pending, Option<String>)> {
    let (row, prefix) = ("overseer-walled", case_prefix(case));
    let deciding = record.posture().map(|posture| Caller::of(record, posture));
    let found = match &deciding {
        // Nothing walks or picks for a controller whose permission is
        // unread.
        Err(unread) => Found::Unread(unread.line()),
        Ok(caller) => match record
            .harness
            .map(|harness| choice::stop_walk(caller, harness, Leaving::Account))
        {
            Some(Some(mut request)) => {
                choice::hold_unproved(&mut request, unproved(pass), pass.now);
                walk_successor(caller, &request, pass, out)
            }
            None => Found::None("harness-unrecorded".to_owned()),
            Some(None) => Found::None("account-unrecorded".to_owned()),
        },
    };
    let (successor, none, unread) = match found {
        Found::Successor(pending) => (Some(*pending), None, None),
        Found::None(cause) => (None, Some(cause), None),
        Found::Unread(line) => (None, None, Some(line)),
    };
    let mut auth_notice = None;
    if let (OverseerCase::Walled, Verdict::Walled { kind, text, .. }) = (case, verdict) {
        let ground = stop::Ground {
            own_room: false,
            room: successor.is_some(),
            reset: matches!(own, OwnRoom::Lifts(Some(_))),
            resets: &[],
        };
        let account = record.account.as_deref().unwrap_or("unrecorded");
        // A wall's step does not turn on its age.
        match stop::action(Kind::from(*kind), Duration::ZERO, Session::Overseer, ground) {
            Action::MoveAccount { tell: None } => {}
            Action::MoveAccount { tell: Some(_) } => {
                let to = successor
                    .as_ref()
                    .and_then(|pending| pending.account.as_deref())
                    .unwrap_or("unrecorded");
                auth_notice = Some(format!(
                    "overseer-auth-wall: the overseer in pane {} can no longer sign in on account {account} ({}). The watch moves it to account {to}. Sign in again on {account}; the remedy is under overseer-walled in the orch skill's references/overseer-session-events.md.\n",
                    record.predecessor_name(),
                    text.lines().next().unwrap_or_default().trim(),
                ));
            }
            // Waiting for the reset is no step of its own: the pending case
            // is walked on each pass and resumed once its account reads
            // room, so a reset only changes what the owner is told.
            Action::Notify { .. } | Action::WaitForReset | Action::NotifyReset { .. } => {
                let found = match &unread {
                    Some(line) if deciding.is_err() => {
                        format!("the watch could not read the overseer's permission mode: {line}")
                    }
                    Some(line) => format!("the walk could not read a provider: {line}"),
                    None => format!(
                        "the walk answered none: {}",
                        none.unwrap_or_else(|| "walk-none".to_owned())
                    ),
                };
                await_successor(row, key, prefix, unread.as_deref(), pass, out, |out| {
                    walled_pending(record, key, *kind, &found, own, pass, out);
                });
                return None;
            }
            Action::Resume | Action::MoveProvider => {
                unreachable!("a wall is moved, waits for its reset or is told")
            }
        }
    } else if let Some(line) = &unread {
        successor_unread(line, out);
        return None;
    }
    if successor.is_none() {
        out.changes.push(set(row, key, format!("{prefix}reported")));
    }
    successor.map(|pending| (pending, auth_notice))
}

/// A dead controller's successor ([`dead_successor`]), or `None` where
/// this pass asks nothing, its row and notices written. A case no later
/// reading can give a successor is `reported`, the owner told once. A
/// controller whose permission is unread decides nothing: its rows may
/// still state a mode, as a hook that ran late does.
fn dead_recovery(record: &Record, key: &str, pass: &Pass, out: &mut Produced) -> Option<Pending> {
    let (row, prefix) = ("overseer-dead", case_prefix(OverseerCase::Dead));
    let found = match record.posture() {
        Err(unread) => DeadFound::Unread(unread.line()),
        Ok(posture) => match record.held_successor(&posture) {
            Some(held) => dead_successor(held, pass, out),
            None => DeadFound::Ends("successor-unrecorded".to_owned()),
        },
    };
    let (unread, found) = match found {
        DeadFound::Start(successor) => return Some(*successor),
        DeadFound::Ends(cause) => {
            out.changes.push(set(row, key, format!("{prefix}reported")));
            no_successor(record, key, &cause, pass, out);
            return None;
        }
        DeadFound::Unread(line) => {
            let found = format!("the watch could not read where to start it: {line}");
            (Some(line), found)
        }
        DeadFound::Waits(cause) => (None, cause),
    };
    await_successor(row, key, prefix, unread.as_deref(), pass, out, |out| {
        dead_pending(record, key, &found, pass, out);
    });
    None
}

/// A case its succession found no successor for on this pass, `unread`
/// the line where the read decided nothing. An unread read is the duty's
/// failure and the next pass asks again, until a whole
/// [`stop::PROVIDER_PATIENCE`] passed since the case was announced; then,
/// as where the read answered none, the case is [`PENDING`], asked again
/// on each pass, and the owner is told by `tell`, once for the episode.
fn await_successor(
    row: &str,
    key: &str,
    prefix: &str,
    unread: Option<&str>,
    pass: &Pass,
    out: &mut Produced,
    tell: impl FnOnce(&mut Produced),
) {
    if let Some(line) = unread
        && !unread_patience_passed(key, pass, out)
    {
        return successor_unread(line, out);
    }
    tell(out);
    out.changes
        .push(set(row, key, format!("{prefix}{PENDING}")));
}

/// A read that decided no successor, as the duty's failure.
fn successor_unread(line: &str, out: &mut Produced) {
    out.failed
        .get_or_insert(format!("successor-unread cause={line}"));
}

/// What a dead controller's recovery found.
enum DeadFound {
    /// The successor to start.
    Start(Box<Pending>),
    /// The account judge or the walk decided nothing: the cause.
    Unread(String),
    /// No successor now, which a later reading can give: the cause.
    Waits(String),
    /// No successor, and none a later reading can give: the cause.
    Ends(String),
}

/// A dead controller's successor: the held one, unless the account it
/// would start on is leaving or reads no room, when the walk that leaves
/// that account chooses, and a walk that answers none waits for one, the
/// account's room returning or another account's. An account nothing
/// measured takes the held one: a successor walled at its first turn is
/// the walled case's to walk off. An account the judge could not read
/// decides nothing, so a start never lands on an account whose word nobody
/// read. An active hold first tries the walk for an eligible replacement.
fn dead_successor(held: Pending, pass: &Pass, out: &mut Produced) -> DeadFound {
    let caller = pending_caller(&held);
    let account = caller.account.as_deref().unwrap_or("unrecorded");
    let walk = || choice::stop_walk(&caller, caller.harness?, Leaving::Account);
    let marked = unproved(pass);
    let mut request = marked.and_then(|_| walk());
    let account_held = request.as_mut().is_some_and(|request| {
        let departing = request.exclude.len();
        choice::hold_unproved(request, marked, pass.now);
        request.exclude[departing..]
            .iter()
            .any(|held| held == account || canon(held) == canon(account))
    });
    let unread = |reason: &str| {
        DeadFound::Unread(format!("account-unread account={account} reason={reason}"))
    };
    let ineligible = match (pass.judges.marks)(&caller, None) {
        Ok(marks) => match marks.own.map(|(_, seat)| seat) {
            Some(Seat::Leaving(word)) => Some(word),
            Some(Seat::NoRoom) => Some("no-room"),
            Some(Seat::Room | Seat::Unmeasured) if account_held => None,
            Some(Seat::Room | Seat::Unmeasured) => return DeadFound::Start(Box::new(held)),
            Some(Seat::Unread) | None => {
                return unread(marks.account_unread().unwrap_or("account-not-read"));
            }
        },
        Err(cause) => return unread(&cause),
    };
    let Some(request) = request.or_else(walk) else {
        return DeadFound::Ends("account-unrecorded".to_owned());
    };
    match (walk_successor(&caller, &request, pass, out), ineligible) {
        (Found::Successor(successor), _) => DeadFound::Start(successor),
        (Found::Unread(line), _) => DeadFound::Unread(line),
        (Found::None(_), None) => DeadFound::Start(Box::new(held)),
        (Found::None(none), Some(ineligible)) => DeadFound::Waits(format!(
            "account {account} is not eligible ({ineligible}) and the walk answered none: {none}"
        )),
    }
}

/// The session a held successor would start, as the account judge and
/// the walk read a caller.
fn pending_caller(pending: &Pending) -> Caller {
    Caller {
        harness: pending.harness.as_deref().and_then(Harness::parse),
        account: pending.account.clone(),
        home: pending.home.clone(),
        model: pending.model.clone(),
        effort: pending.effort.clone(),
        cwd: pending.cwd.clone(),
        permission: pending.permission,
        extra_args: pending.extra_args.clone(),
        handoff: pending.handoff.clone(),
        identity: None,
    }
}

/// The one request a recovery makes: admitted, the case `row` is
/// `requested` and the transfer row names the intent and its attempt, for
/// the next pass to read its outcome ([`transfer_settled`]); refused, the
/// refusal is the duty's failure and the row stands. `None` is a refusal.
fn request(
    row: &str,
    key: &str,
    prefix: &str,
    asked: RequestTransfer,
    pass: &Pass,
    out: &mut Produced,
) -> Option<String> {
    match (pass.transfer)(asked) {
        Ok(intent) => {
            let attempt = pass
                .baseline
                .get(TRANSFER_ROW, key)
                .and_then(|v| v.split_once(':'))
                .and_then(|(n, _)| n.parse::<u32>().ok())
                .unwrap_or(0)
                + 1;
            out.changes
                .push(set(row, key, format!("{prefix}requested")));
            out.changes
                .push(set(TRANSFER_ROW, key, format!("{attempt}:{intent}")));
            Some(intent)
        }
        Err(cause) => {
            out.failed
                .get_or_insert(format!("transfer-refused cause={cause}"));
            None
        }
    }
}

fn kind_word(kind: WallKind) -> &'static str {
    match kind {
        WallKind::Usage => "usage",
        WallKind::Auth => "auth",
    }
}

/// The controller record's `unproved` accounts, each a failed attempt's.
fn unproved<'p>(pass: &Pass<'p>) -> Option<&'p Value> {
    pass.fleet
        .overseer
        .as_ref()
        .and_then(|overseer| overseer.extra.get("unproved"))
}

/// Whether the failed attempt `intent` left its successor's account
/// unproved in the controller record, a stamp at or after the attempt
/// began, so the next walk holds that account out
/// (`successor::hold_unproved`) and chooses another.
fn left_unproved(intent: &agent_runtime::intent::Intent, pass: &Pass) -> bool {
    let Some(began) = agent_runtime::clock::epoch_secs(&intent.created_at) else {
        return false;
    };
    unproved(pass)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("at").and_then(Value::as_str))
        .filter_map(agent_runtime::clock::epoch_secs)
        .any(|at| at >= began)
}

/// What a succession's walk found.
enum Found {
    /// The walk's choice.
    Successor(Box<Pending>),
    /// The walk chose none by its own rule, an entry nothing measures
    /// included, or there was nothing to walk: the cause.
    None(String),
    /// The walk refused, or chose none past an entry it could not read:
    /// no decision, the cause.
    Unread(String),
}

/// What the walk `request` finds for `caller`; a refusal and the unread
/// hosts are each their own line under the overseer's.
fn walk_successor(
    caller: &Caller,
    request: &WalkRequest,
    pass: &Pass,
    out: &mut Produced,
) -> Found {
    match (pass.judges.walk)(request) {
        Ok(walked) => match &walked.answer {
            walk::WalkAnswer::Lane(chosen) => {
                Found::Successor(Box::new(caller.successor_of(chosen)))
            }
            walk::WalkAnswer::None | walk::WalkAnswer::Held { .. } => match unread_line(&walked) {
                Some(line) => {
                    out.events.push(Event::Tail(line.clone()));
                    Found::Unread(line)
                }
                None => Found::None("walk-none".to_owned()),
            },
        },
        Err(refusal) => {
            let line = keyed(&refusal);
            out.events.push(Event::Tail(line.clone()));
            Found::Unread(line)
        }
    }
}

/// Whether a whole [`stop::PROVIDER_PATIENCE`] passed since the walled or
/// dead case under `key` was announced ([`WALLED_AT_ROW`]). An announced case
/// with no instant kept, as a watch of an earlier build leaves one, starts
/// its patience on this pass.
fn unread_patience_passed(key: &str, pass: &Pass, out: &mut Produced) -> bool {
    match pass
        .baseline
        .get(WALLED_AT_ROW, key)
        .and_then(|at| at.parse::<u64>().ok())
    {
        Some(at) => pass.now.saturating_sub(at) >= stop::PROVIDER_PATIENCE.as_secs(),
        None => {
            out.changes
                .push(set(WALLED_AT_ROW, key, pass.now.to_string()));
            false
        }
    }
}

/// The ended sign-in's notice state.
const AUTH_STATE: &str = "auth";
/// The no-successor notice's state: a recovery the watch asks no more.
const NO_SUCCESSOR_STATE: &str = "no-successor";
/// A pending walled case's notice state. A transfer the same episode later
/// asks no more owes its own `no-successor` notice.
const WALLED_STATE: &str = "walled";
/// A pending dead case's notice state, apart from `no-successor` for the
/// same reason as [`WALLED_STATE`].
const DEAD_PENDING_STATE: &str = "dead-pending";
/// The notice state of a walled case whose own account read failed past
/// its reset.
const ACCOUNT_UNREAD_STATE: &str = "account-unread";

/// The owner's one notice for a walled case the walk found no successor
/// for, `found` saying what the walk answered: the case stays pending.
fn walled_pending(
    record: &Record,
    key: &str,
    kind: WallKind,
    found: &str,
    own: OwnRoom,
    pass: &Pass,
    out: &mut Produced,
) {
    let account = record.account.as_deref().unwrap_or("unrecorded");
    let at_reset = match own {
        OwnRoom::Lifts(Some(at)) => format!(
            ", and resumes it on account {account} once that account reads room, its reset being {}",
            agent_runtime::clock::iso_utc(at)
        ),
        OwnRoom::Lifts(None) => {
            format!(", and resumes it on account {account} once that account reads room")
        }
        OwnRoom::Never => String::new(),
    };
    let text = format!(
        "overseer-walled-pending: the overseer in pane {} (window {}) is at a {} wall on account {account} and the watch found no successor for it: {found}. The watch walks again on each pass and moves it to the first account with room{at_reset}; the remedy is under Pending walled case in the orch skill's references/overseer-session-events.md.\n",
        record.predecessor_name(),
        terminal_window(record),
        kind_word(kind)
    );
    notice(record, key, WALLED_STATE, &text, pass, out);
}

/// The confirmed reset of the walled episode under `key`, from this pass's
/// own-account `reading` or else the one kept. A read that failed or left
/// the account unread keeps the kept reset; one still unread a whole
/// [`stop::PROVIDER_PATIENCE`] after that reset tells the owner once, with
/// its cause.
fn own_reset(
    record: &Record,
    key: &str,
    reading: &Result<Marks, String>,
    pass: &Pass,
    out: &mut Produced,
) -> Option<u64> {
    let kept = pass
        .baseline
        .get(WALL_RESET_ROW, key)
        .and_then(|at| at.parse::<u64>().ok());
    let read = match reading {
        Ok(marks) => marks
            .account_unread()
            .map_or(Ok(marks), |cause| Err(cause.to_owned())),
        Err(cause) => Err(cause.clone()),
    };
    match read {
        Ok(marks) => match agent_runtime::clock::epoch_secs(&marks.resets) {
            Some(at) => {
                if kept != Some(at) {
                    out.changes.push(set(WALL_RESET_ROW, key, at.to_string()));
                }
                Some(at)
            }
            None => kept,
        },
        Err(cause) => {
            if let Some(at) = kept
                && pass.now.saturating_sub(at) >= stop::PROVIDER_PATIENCE.as_secs()
            {
                let text = format!(
                    "overseer-account-unread: the overseer in pane {} (window {}) is walled on account {}, whose reset at {} has passed, and the watch has not read that account since: {cause}. The watch reads it again and walks on each pass; the remedy is under Pending walled case in the orch skill's references/overseer-session-events.md.\n",
                    record.predecessor_name(),
                    terminal_window(record),
                    record.account.as_deref().unwrap_or("unrecorded"),
                    agent_runtime::clock::iso_utc(at),
                );
                notice(record, key, ACCOUNT_UNREAD_STATE, &text, pass, out);
            }
            kept
        }
    }
}

/// The resume a pending walled case read live asks of the wake: typed past
/// its usage banner once (`deliver --account-room`), the room being this
/// pass's own reading. The episode's announce instant names the wall, so a
/// newer failure row on the same wall asks nothing new, and a new wall
/// with the same reset asks its own.
fn resume_at_reset(key: &str, pass: &Pass, out: &mut Produced) {
    let field = |kind: &str| pass.baseline.get(kind, key).unwrap_or("unknown");
    out.changes.push(set(
        wake::RESUME_KIND,
        wake::OVERSEER_TARGET,
        format!(
            "{}|{key}|{}|wall:{}",
            wake::WALL_CAUSE,
            field(WALL_RESET_ROW),
            field(WALLED_AT_ROW)
        ),
    ));
}

/// The owner's one notice for a dead case the watch found no successor for
/// yet, `found` saying why: the case stays pending.
fn dead_pending(record: &Record, key: &str, found: &str, pass: &Pass, out: &mut Produced) {
    let text = format!(
        "overseer-dead-pending: the overseer in pane {} (window {}) has stopped and the watch found no successor for it yet: {found}. The watch judges its account and walks again on each pass, and starts it once it finds an eligible successor; the remedy is under Recovery outcomes in the orch skill's references/overseer-session-events.md.\n",
        record.predecessor_name(),
        terminal_window(record)
    );
    notice(record, key, DEAD_PENDING_STATE, &text, pass, out);
}

/// The owner's one notice for a succession the watch asks no more, with
/// its cause.
fn no_successor(record: &Record, key: &str, cause: &str, pass: &Pass, out: &mut Produced) {
    let text = format!(
        "overseer-no-successor: the overseer in pane {} (window {}) has stopped and the watch found no successor for it: {cause}. Replace it as the orch skill's workflows/oversee.md says under Controller start and adoption; the remedy is under Recovery outcomes in the orch skill's references/overseer-session-events.md.\n",
        record.predecessor_name(),
        terminal_window(record)
    );
    notice(record, key, NO_SUCCESSOR_STATE, &text, pass, out);
}

/// One owner notice per episode for the condition `state`: marked for the
/// episode under [`NOTICE_ROW`], owed with its words under [`OWED_ROW`] and
/// sent at once, then sent again on each pass ([`owed_notices`]) until the
/// mailbox takes it.
fn notice(record: &Record, key: &str, state: &str, text: &str, pass: &Pass, out: &mut Produced) {
    // A second notice of the same pass extends the mark this pass left.
    let marked_now = out.changes.iter().rev().find_map(|change| match change {
        Change::Set {
            kind,
            identity,
            value,
        } if kind == NOTICE_ROW && identity == key => Some(value.clone()),
        Change::Clear { kind, identity } if kind == NOTICE_ROW && identity == key => {
            Some(String::new())
        }
        Change::Pass { .. } | Change::Set { .. } | Change::Clear { .. } => None,
    });
    let told =
        marked_now.unwrap_or_else(|| pass.baseline.get(NOTICE_ROW, key).unwrap_or("").to_owned());
    if told.split(' ').any(|told| told == state) {
        return;
    }
    let marked = if told.is_empty() {
        state.to_owned()
    } else {
        format!("{told} {state}")
    };
    out.changes.push(set(NOTICE_ROW, key, marked));
    let owed = format!("{key}|{state}|{}", pass.now);
    out.changes.push(set(OWED_ROW, &owed, text.to_owned()));
    send_notice(&owed, &record.predecessor_name(), state, text, pass, out);
}

/// Every notice still owed, whichever pane it was owed for and whatever its
/// episode has done since, such as a move that replaced the pane or a turn
/// that returned: sent again, and gone once the mailbox takes it.
fn owed_notices(pass: &Pass, out: &mut Produced) {
    for owed in pass.baseline.identities(OWED_ROW) {
        let Some(text) = pass.baseline.get(OWED_ROW, &owed) else {
            continue;
        };
        let mut fields = owed.split('|');
        let (key, state) = (
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        let pane = key.split_once(' ').map_or(key, |(_, pane)| pane);
        send_notice(&owed, pane, state, text, pass, out);
    }
}

/// One send of the notice owed under `owed`: its row goes once the mailbox
/// takes the words, and stays owed where it did not.
fn send_notice(owed: &str, pane: &str, state: &str, text: &str, pass: &Pass, out: &mut Produced) {
    let file = if state == AUTH_STATE {
        AUTH_ALERT_FILE
    } else {
        NO_SUCCESSOR_ALERT_FILE
    };
    match (pass.alert)(file, text) {
        Ok(()) => {
            context::note(
                "overseer-notice-sent",
                &format!("pane={pane} notice={state}"),
            );
            out.changes.push(clear(OWED_ROW, owed));
        }
        Err(cause) => context::note(
            "overseer-notice-failed",
            &format!("channel=owner cause={cause}"),
        ),
    }
}

/// The walk's refusal as the one keyed line the hand-over prints under the
/// overseer's line: `<key> <field>=<value> ...`.
fn keyed(refusal: &crate::error::Error) -> String {
    refusal
        .fields()
        .into_iter()
        .fold(refusal.key().to_owned(), |line, (field, value)| {
            format!("{line} {field}={value}")
        })
}

/// The line a walk that chose no successor prints where it left entries
/// unread, in the walk's own refusal form: each unread host once, with the
/// cause of its first entry, then each other unread entry with the
/// judge's answer for it.
fn unread_line(walked: &walk::Walked) -> Option<String> {
    let mut hosts: Vec<(&str, &str)> = Vec::new();
    let mut entries: Vec<(&str, &str)> = Vec::new();
    for entry in &walked.unread {
        let skipped = walked
            .skipped
            .iter()
            .find(|row| row.get("entry").and_then(Value::as_str) == Some(entry));
        let field = |name: &str| {
            skipped
                .and_then(|row| row.get(name))
                .and_then(Value::as_str)
        };
        match (field("reason"), field("host"), field("cause")) {
            (Some("host-unread"), Some(host), Some(cause)) => {
                if !hosts.iter().any(|(h, _)| *h == host) {
                    hosts.push((host, cause));
                }
            }
            (reason, _, _) => {
                if !entries.iter().any(|(e, _)| e == entry) {
                    entries.push((entry, reason.unwrap_or("unread")));
                }
            }
        }
    }
    if hosts.is_empty() && entries.is_empty() {
        return None;
    }
    let step = if hosts.is_empty() { "entry" } else { "host" };
    let line = hosts.iter().fold(
        format!("account-unjudged step={step}"),
        |line, (host, cause)| format!("{line} host={host} cause={cause}"),
    );
    Some(entries.iter().fold(line, |line, (entry, reason)| {
        format!("{line} entry={entry} reason={reason}")
    }))
}

/// One relaunch marker as the lanes pass wrote it (`ops::wall`,
/// `write_relaunch_marker`).
#[derive(serde::Deserialize)]
pub(super) struct Marker {
    pub(super) item: String,
    since: u64,
    log: String,
}

fn read_relaunch_marker(path: &Path) -> crate::error::Result<Marker> {
    let text =
        std::fs::read_to_string(path).map_err(|e| agent_runtime::Error::io("read", path, e))?;
    Ok(serde_json::from_str(&text)?)
}

/// A released writer keyed its marker on the window, and its log names
/// the configured state directory, which need not be the watched fleet.
/// A matching item or unreadable marker leaves ownership unresolved. An
/// exit receipt can outlive its marker or be from a previous writer of
/// the shared pathname, so its presence alone also holds this window.
pub(super) fn legacy_relaunch_hold(dir: &Path, window: &str, item: &str) -> Option<String> {
    let held = |path: &Path| {
        format!(
            "relaunch-legacy-unconfirmed item={item} path={}",
            path.display()
        )
    };
    let marker = wall::relaunch_marker_path(dir, window);
    let unresolved = match std::fs::read_to_string(&marker) {
        Ok(text) => {
            serde_json::from_str::<Marker>(&text).map_or(true, |marker| marker.item == item)
        }
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    if unresolved {
        return Some(held(&marker));
    }
    let exit = relaunch_exit_path(&marker);
    (!std::fs::symlink_metadata(&exit)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound))
    .then(|| held(&exit))
}

type MarkerRead = (PathBuf, crate::error::Result<Marker>);

pub(super) fn relaunch_markers(dir: &Path) -> crate::error::Result<Vec<MarkerRead>> {
    if !crate::archive::name_of(dir).starts_with(FLEET_WATCH_PREFIX) {
        return Err(agent_runtime::Error::refused(
            "relaunch-state-unscoped",
            &[("path", &dir.display().to_string())],
        )
        .into());
    }
    let mut paths = crate::archive::read_dir(dir)?;
    paths.retain(|path| {
        let name = crate::archive::name_of(path);
        name.starts_with("wall-relaunch.")
            && !name.ends_with(".exit")
            && std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
    });
    paths.sort();
    Ok(paths
        .into_iter()
        .map(|path| {
            let marker = read_relaunch_marker(&path);
            (path, marker)
        })
        .collect())
}

/// Whether a lane's gone window is a relaunch the route started still
/// opening it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelaunchPending {
    /// The job is waiting for its close to settle, or it has no receipt
    /// yet and the marker is within `prepare` of its start.
    Pending,
    /// No marker, a final receipt, or a start without a receipt that is
    /// `prepare` or more ago: the gone window is left to `window-gone`.
    None,
    /// A marker or stamp that could not be read; never "not pending".
    Unreadable { path: PathBuf, cause: String },
}

/// A close receipt with a continuation still owns the marker while the
/// watch waits for confirmation.
pub fn relaunch_pending(marker: &Path, prepare: Duration, now: u64) -> RelaunchPending {
    let unreadable = |path: &Path, cause: String| RelaunchPending::Unreadable {
        path: path.to_path_buf(),
        cause,
    };
    let text = match std::fs::read_to_string(marker) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RelaunchPending::None,
        Err(e) => return unreadable(marker, e.to_string()),
    };
    let exit = relaunch_exit_path(marker);
    match std::fs::read_to_string(&exit) {
        Ok(text) => match parse_relaunch_receipt(&text) {
            Ok(receipt) if receipt.continuation.is_some() => return RelaunchPending::Pending,
            Ok(_) => return RelaunchPending::None,
            Err(cause) => return unreadable(&exit, cause),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return unreadable(&exit, e.to_string()),
    }
    let fields = match serde_json::from_str::<Marker>(&text) {
        Ok(fields) => fields,
        Err(e) => return unreadable(marker, e.to_string()),
    };
    if fields.since > now || now - fields.since < prepare.as_secs() {
        RelaunchPending::Pending
    } else {
        RelaunchPending::None
    }
}

/// Every fleet-scoped relaunch marker with an exit receipt beside it is read once.
/// A confirmed replacement is reported with its account and log. A
/// transition refusal carries the runtime's refusal key. Other failures
/// carry the exit and log. A marker with no status `prepare` past its start
/// is `lane-prepare-stuck ... reason=relaunch-pending` once per start (the
/// `wall-relaunch` row keyed `<since>|stuck`, cleared when the status
/// lands). A receipt naming a persisted or unconfirmed intent waits for
/// that intent to settle. A confirmed close with a saved continuation
/// hands the replacement to the same launcher. A legacy numeric receipt waits for
/// the item's launch intent. A versioned receipt with exit 75 and no
/// intent ID reports failure. An unreadable receipt or a
/// failed release leaves the marker for retry. A terminal event is emitted
/// after the marker is removed, so a retry cannot repeat the event.
/// Shared files only name an unresolved attempt to the operator.
#[allow(
    clippy::disallowed_methods,
    reason = "the relaunch marker and its exit status, the watch's own files written for this reader, removed once their outcome is reported"
)]
pub fn relaunch_outcomes(
    dir: &Path,
    fleet: &FleetState,
    prepare: Duration,
    now: u64,
    baseline: &Baseline,
    release: &dyn Fn(crate::ops::ReleaseLane) -> Result<(), String>,
    halted: &dyn Fn(&crate::state::Lane) -> Result<bool, crate::mailbox::Refusal>,
) -> Produced {
    relaunch_outcomes_from_controller(dir, fleet, prepare, now, baseline, release, halted, None)
}

#[allow(
    clippy::disallowed_methods,
    clippy::too_many_arguments,
    reason = "the watch consumes its receipt in place and passes the same controller folder to a continued local recovery"
)]
fn relaunch_outcomes_from_controller(
    dir: &Path,
    fleet: &FleetState,
    prepare: Duration,
    now: u64,
    baseline: &Baseline,
    release: &dyn Fn(crate::ops::ReleaseLane) -> Result<(), String>,
    halted: &dyn Fn(&crate::state::Lane) -> Result<bool, crate::mailbox::Refusal>,
    controller: Option<&Path>,
) -> Produced {
    let mut out = Produced::default();
    let markers = match relaunch_markers(dir) {
        Ok(markers) => markers,
        Err(cause) => {
            out.failed = Some(format!(
                "state-read-failed path={} cause={cause}",
                dir.display()
            ));
            return out;
        }
    };
    fn failed(out: &mut Produced, op: &str, path: &Path, cause: String) {
        out.failed.get_or_insert(format!(
            "state-{op}-failed path={} cause={cause}",
            path.display()
        ));
    }
    for (marker, fields) in markers {
        let fields = match fields {
            Ok(fields) => fields,
            Err(cause) => {
                failed(&mut out, "read", &marker, cause.to_string());
                continue;
            }
        };
        let exit = relaunch_exit_path(&marker);
        let status = match std::fs::read_to_string(&exit) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                failed(&mut out, "read", &exit, e.to_string());
                continue;
            }
        };
        let receipt = status.as_deref().map(parse_relaunch_receipt).transpose();
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(cause) => {
                failed(&mut out, "read", &exit, cause);
                continue;
            }
        };
        let outcome = match receipt
            .as_ref()
            .map(|r| r.outcome(fleet, &fields.item))
            .transpose()
        {
            Ok(outcome) => outcome.unwrap_or(RelaunchOutcome::Pending),
            Err(cause) => {
                failed(&mut out, "read", &exit, cause.to_owned());
                continue;
            }
        };
        let mut receipt = receipt;
        let continuation = receipt.as_mut().and_then(|r| r.continuation.take());
        let destination = receipt.and_then(|r| r.destination);
        let mut events = Vec::new();
        match outcome {
            RelaunchOutcome::Continue(lane) => {
                if let Some(cause) = dir.parent().and_then(|shared| {
                    legacy_relaunch_hold(
                        shared,
                        lane.window.as_deref().unwrap_or(&lane.item),
                        &lane.item,
                    )
                }) {
                    out.failed.get_or_insert(cause);
                    continue;
                }
                match halted(lane) {
                    Ok(false) => {}
                    Ok(true) => continue,
                    Err(cause) => {
                        out.failed.get_or_insert(format!(
                            "relaunch-halt-unread item={} cause={cause}",
                            fields.item
                        ));
                        continue;
                    }
                }
                let (Some(destination), Some(mut continuation)) = (destination, continuation)
                else {
                    unreachable!("continuation requires a versioned close receipt");
                };
                if dir.file_name().and_then(|name| name.to_str())
                    != Some(fleet_watch_key(Path::new(&continuation.state)).as_str())
                {
                    failed(
                        &mut out,
                        "read",
                        &exit,
                        "relaunch-fleet-mismatch".to_owned(),
                    );
                    continue;
                }
                if let Some(controller) =
                    controller.filter(|_| super::hosted::host_of(lane) == "local")
                {
                    continuation.cwd = controller.to_path_buf();
                }
                match continue_relaunch(&fields, &marker, &destination, continuation, now) {
                    Ok(started) => {
                        out.changes.push(clear("wall-relaunch", &fields.item));
                        if let Err(cause) =
                            record_relaunch_start(started, &fields, &exit, &destination, &mut out)
                        {
                            failed(&mut out, "write", &exit, cause);
                        }
                    }
                    Err(cause) => failed(&mut out, "write", &marker, cause),
                }
                continue;
            }
            RelaunchOutcome::Pending => {
                let age = now.saturating_sub(fields.since);
                if fields.since > now || age < prepare.as_secs() {
                    continue;
                }
                let key = format!("{}|stuck", fields.since);
                if baseline.get("wall-relaunch", &fields.item) == Some(key.as_str()) {
                    continue;
                }
                out.events.push(Event::LanePrepareStuck {
                    item: fields.item.clone(),
                    age,
                    log: fields.log,
                    reason: Some("relaunch-pending".to_owned()),
                });
                out.changes.push(set("wall-relaunch", &fields.item, key));
                continue;
            }
            RelaunchOutcome::Confirmed => {
                if let Some(moved) = destination {
                    events.push(Event::LaneRelaunched {
                        item: fields.item.clone(),
                        lane: moved.to,
                        from: moved.from,
                    });
                    events.push(Event::Tail(format!("log={}", fields.log)));
                    if let RelaunchRoute::Provider { note } = moved.route {
                        events.push(Event::Tail(note));
                    }
                }
            }
            RelaunchOutcome::Failed { exit, key, cause } => {
                events.push(Event::LanePrepareFailed {
                    item: fields.item.clone(),
                    reason: "relaunch-failed".to_owned(),
                    exit,
                    log: fields.log,
                });
                if let Some(cause) = cause {
                    events.push(Event::Tail(format!(
                        "relaunch-start-refused item={} cause={cause}",
                        fields.item
                    )));
                }
                if let Some(RelaunchRoute::Wall {
                    lane,
                    session_since,
                }) = destination.map(|moved| moved.route)
                {
                    if let Some(key) = key {
                        events.push(Event::Tail(format!(
                            "wall-relaunch-refused lane={lane} reason={key}"
                        )));
                    }
                    if let Some(session_since) = session_since
                        && let Err(cause) = release(crate::ops::ReleaseLane {
                            item: fields.item.clone(),
                            session_since,
                            reason: Some(crate::ops::lane::WALL_RESERVATION.to_owned()),
                        })
                    {
                        out.failed.get_or_insert(format!(
                            "wall-slot-release-failed item={} cause={cause}",
                            fields.item
                        ));
                        continue;
                    }
                }
            }
        }
        if let Err(e) = std::fs::remove_file(&marker) {
            failed(&mut out, "write", &marker, e.to_string());
            continue;
        }
        if let Err(e) = std::fs::remove_file(&exit) {
            failed(&mut out, "write", &exit, e.to_string());
        }
        out.events.extend(events);
        out.changes.push(clear("wall-relaunch", &fields.item));
    }
    out.failed = out.failed.or_else(|| {
        let shared = dir.parent()?;
        // The old job can leave its predecessor stopped. This duty still
        // reads that record when the lane observation pass cannot run.
        fleet.lanes.iter().find_map(|lane| {
            legacy_relaunch_hold(
                shared,
                lane.window.as_deref().unwrap_or(&lane.item),
                &lane.item,
            )
        })
    });
    out
}

enum RelaunchOutcome<'a> {
    Pending,
    Continue(&'a crate::state::Lane),
    Confirmed,
    Failed {
        exit: Option<i32>,
        key: Option<String>,
        cause: Option<String>,
    },
}

struct RelaunchReceipt {
    rc: i32,
    stage: Option<RelaunchStage>,
    destination: Option<RelaunchMove>,
    refusal: Option<agent_runtime::protocol::Refusal>,
    settled: Option<(String, bool)>,
    continuation: Option<RelaunchContinuation>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RelaunchStage {
    Close,
    Launch,
}

#[derive(serde::Deserialize)]
#[serde(tag = "protocol")]
enum RelaunchWire {
    #[serde(rename = "orch-wall-relaunch-v1")]
    V1 {
        exit: i32,
        stage: RelaunchStage,
        #[serde(rename = "move")]
        destination: RelaunchMove,
        reply: Value,
        continuation: Option<RelaunchContinuation>,
    },
}

impl RelaunchReceipt {
    fn outcome<'a>(
        &self,
        fleet: &'a FleetState,
        item: &str,
    ) -> Result<RelaunchOutcome<'a>, &'static str> {
        use agent_runtime::intent::EffectOp;
        use agent_runtime::protocol::Outcome;

        let refusal = self.refusal.as_ref();
        let persisted = refusal
            .and_then(|refusal| {
                refusal
                    .fields
                    .iter()
                    .find(|(key, _)| key == "persisted_intent")
            })
            .map(|(_, id)| id);
        let pending = self.rc == agent_runtime::effects::UNCONFIRMED_EXIT;
        let failed = |exit| RelaunchOutcome::Failed {
            exit,
            key: refusal.map(|refusal| refusal.key.clone()),
            cause: refusal
                .filter(|refusal| refusal.key == "job-launch-failed")
                .and_then(|refusal| refusal.fields.iter().find(|(key, _)| key == "cause"))
                .map(|(_, cause)| cause.clone()),
        };
        if persisted.is_some() || pending {
            let id = persisted.or_else(|| self.settled.as_ref().map(|(id, _)| id));
            if id.is_none() && self.stage.is_some() {
                return Ok(failed(Some(self.rc)));
            }
            let intent = fleet
                .intents
                .iter()
                .rev()
                .find(|intent| {
                    intent.target == item
                        && match id {
                            Some(id) => {
                                id == &intent.id
                                    && matches!(
                                        intent.op,
                                        EffectOp::LaunchSession | EffectOp::CloseResources
                                    )
                            }
                            // Old integer receipts name only the item's launch.
                            None => {
                                self.destination.is_none() && intent.op == EffectOp::LaunchSession
                            }
                        }
                })
                .ok_or("relaunch-intent-absent")?;
            return Ok(if intent.open() {
                RelaunchOutcome::Pending
            } else if self.continuation.is_some()
                && intent.op == EffectOp::CloseResources
                && intent.outcome == Outcome::Confirmed
                && intent.reconciled.is_none()
                && fleet
                    .intents
                    .iter()
                    .rev()
                    .find(|other| {
                        other.target == item
                            && matches!(
                                other.op,
                                EffectOp::CloseResources | EffectOp::LaunchSession
                            )
                    })
                    .is_some_and(|latest| latest.id == intent.id)
                && let Some(lane) = fleet
                    .lanes
                    .iter()
                    .find(|lane| lane.item == item && lane.status == LaneStatus::Stopped)
            {
                RelaunchOutcome::Continue(lane)
            } else if (self.stage == Some(RelaunchStage::Launch)
                || (persisted.is_none() && self.stage.is_none()))
                && intent.op == EffectOp::LaunchSession
                && intent.outcome == Outcome::Confirmed
            {
                RelaunchOutcome::Confirmed
            } else {
                failed((self.rc != 0 && !pending).then_some(self.rc))
            });
        }
        Ok(
            if self.rc == 0
                && refusal.is_none()
                && ((self.stage == Some(RelaunchStage::Launch)
                    && self
                        .settled
                        .as_ref()
                        .is_some_and(|(_, confirmed)| *confirmed))
                    || self.destination.is_none())
            {
                RelaunchOutcome::Confirmed
            } else {
                failed((self.rc != 0).then_some(self.rc))
            },
        )
    }
}

/// Numeric receipts from earlier versions already announced their start.
/// A new receipt retains the move and the final orch command's wire reply.
fn parse_relaunch_receipt(text: &str) -> Result<RelaunchReceipt, String> {
    if let Ok(rc) = text.trim().parse() {
        return Ok(RelaunchReceipt {
            rc,
            stage: None,
            destination: None,
            refusal: None,
            settled: None,
            continuation: None,
        });
    }
    let RelaunchWire::V1 {
        exit,
        stage,
        destination,
        reply,
        continuation,
    } = serde_json::from_str(text).map_err(|e| format!("invalid relaunch receipt: {e}"))?;
    let reply = serde_json::from_value::<crate::protocol::Reply<Value>>(reply)
        .ok()
        .filter(|reply| reply.protocol == crate::protocol::PROTOCOL);
    let (refusal, settled) = match reply {
        Some(reply) if reply.ok => {
            let op = match stage {
                RelaunchStage::Close => agent_runtime::intent::EffectOp::CloseResources,
                RelaunchStage::Launch => agent_runtime::intent::EffectOp::LaunchSession,
            };
            let settled = reply
                .result
                .as_ref()
                .map(|result| &result["settled"])
                .filter(|intent| intent["op"] == op.word())
                .and_then(|intent| {
                    Some((
                        intent["id"].as_str()?.to_owned(),
                        intent["outcome"] == "confirmed",
                    ))
                });
            (None, settled)
        }
        Some(reply) => (reply.refusal, None),
        None => (None, None),
    };
    Ok(RelaunchReceipt {
        rc: exit,
        stage: Some(stage),
        destination: Some(destination),
        refusal,
        settled,
        continuation: continuation.filter(|_| {
            stage == RelaunchStage::Close && exit == agent_runtime::effects::UNCONFIRMED_EXIT
        }),
    })
}

/// The marks of a working overseer: the first crossing is a line, then one
/// every `mark_repeat` passes while it stands; a below-mark answer clears
/// the row; an unmeasured or failed judgement leaves it as it was.
fn mark_check(
    record: &Record,
    key: &str,
    marks: Option<&Marks>,
    pass: &Pass,
    out: &mut Produced,
    near_reset: bool,
) {
    let Some(marks) = marks else {
        return;
    };
    let kind = match marks.key {
        MarkKey::Unmeasured(_) => return,
        MarkKey::Below => {
            out.changes.push(clear("overseer-mark", key));
            return;
        }
        MarkKey::Reached(kind) => kind.word(),
    };
    if marks.value.is_empty() || marks.mark.is_empty() {
        return;
    }
    let prior = pass.baseline.get("overseer-mark", key).unwrap_or("");
    let mut passes = 0;
    if let Some(count) = prior.strip_prefix(&format!("{kind}|")) {
        passes = count.parse::<u32>().unwrap_or(0) + 1;
        if passes >= pass.settings.mark_repeat {
            passes = 0;
        }
    }
    if passes == 0 {
        out.events.push(Event::OverseerMark {
            pane: record.predecessor_name(),
            kind: kind.to_owned(),
            value: marks.value.clone(),
            mark: marks.mark.clone(),
            succession: marks.succession,
        });
        // The handling under the line: the succession's own words, naming
        // the walk the verb takes for this mark: at a context mark with no
        // preference set, the session's own entry alone, unless the
        // session's account has reached its own mark: the verb reads the
        // account, which the watch does not, and walks as that mark.
        let walks = match (marks.key, pass.preference) {
            (MarkKey::Reached(MarkKind::Context), None) => format!(
                "this session's own entry alone, AGENT_RUNTIME_CONTROLLER_PREFERENCE being unset; where this session's account has reached its headroom or rate mark, AGENT_RUNTIME_CONTROLLER_PREFERENCE={} without that account",
                agent_runtime::settings::DEFAULT_CONTROLLER_PREFERENCE
            ),
            (_, Some("")) => "AGENT_RUNTIME_CONTROLLER_PREFERENCE=empty".to_owned(),
            (_, preference) => format!(
                "AGENT_RUNTIME_CONTROLLER_PREFERENCE={}",
                preference.unwrap_or(agent_runtime::settings::DEFAULT_CONTROLLER_PREFERENCE)
            ),
        };
        let sentence = match marks.succession {
            Succession::Off => "AGENT_RUNTIME_CONTROLLER_SUCCESSION is off, so no successor opens: rewrite the overseer handoff file and ask the user to start a fresh overseer session.".to_owned(),
            Succession::On if near_reset => format!(
                "Hold new work. Check the successor with orch-runtime successor --fleet --cwd {} --predecessor {} --mark headroom. Follow the headroom reset decision under Succession in the orch skill's workflows/oversee.md.",
                text(record.raw.get("cwd")).unwrap_or_else(|| "[CHECKOUT]".to_owned()),
                record.predecessor_name(),
            ),
            Succession::On => format!(
                "Hand this session over at the next safe point: write the overseer handoff file, choose the successor with orch-runtime successor --fleet --cwd {} --predecessor {} --mark {kind} (it walks {walks}) and ask orch-runtime op --fleet --effect-exit for request-transfer with cause live, its .result.successor as the successor and its .result.expected as the expected record, which answers the transfer's own outcome.",
                text(record.raw.get("cwd")).unwrap_or_else(|| "[CHECKOUT]".to_owned()),
                record.predecessor_name(),
            ),
        };
        out.events.push(Event::Tail(sentence));
    }
    out.changes
        .push(set("overseer-mark", key, format!("{kind}|{passes}")));
}

/// The `marks` verb: [`controller_marks`]' answer as [`Marks::reply`].
pub fn marks_verb(
    settings: &Settings,
    path: &Path,
    context: Option<&str>,
    harness: Option<&str>,
    account: Option<&str>,
    now: u64,
) -> crate::error::Result<Value> {
    Ok(controller_marks(settings, path, context, harness, account, now)?.reply())
}

/// The recorded controller's own marks for the caller its fleet record
/// names, the harness and account the request names standing in where the
/// record names none, as the judge made them.
#[allow(
    clippy::disallowed_methods,
    reason = "the verb's one read of the fleet state, a snapshot the judge reads; the kernel host for the judge's occupancy read, which acts on nothing"
)]
pub fn controller_marks(
    settings: &Settings,
    path: &Path,
    context: Option<&str>,
    harness: Option<&str>,
    account: Option<&str>,
    now: u64,
) -> crate::error::Result<Marks> {
    let harness = harness.map(Harness::named).transpose()?;
    let record = read_fleet_if_present(path)?
        .as_ref()
        .and_then(|fleet| Record::read(fleet.overseer.as_ref()))
        .ok_or_else(|| {
            crate::error::Error::from(agent_runtime::Error::refused(
                "record-missing",
                &[("path", &path.display().to_string())],
            ))
        })?;
    record_marks(settings, path, &record, context, harness, account, now)
}

/// The marks for the same recorded launch that a caller has already read.
pub(crate) fn record_marks(
    settings: &Settings,
    path: &Path,
    record: &Record,
    context: Option<&str>,
    harness: Option<Harness>,
    account: Option<&str>,
    now: u64,
) -> crate::error::Result<Marks> {
    caller_marks(
        settings,
        path,
        Caller::of(record, Posture::Stored),
        context,
        harness,
        account,
        now,
    )
}

/// The same judgment on the launch read during a Herdr hook's live proof.
pub(crate) fn herdr_marks(
    settings: &Settings,
    path: &Path,
    recorded: &Value,
    binding: &agent_runtime::host::HerdrController,
    context: Option<&str>,
    harness: Option<&str>,
    now: u64,
) -> crate::error::Result<Marks> {
    let recorded = recorded.as_object().ok_or_else(|| {
        agent_runtime::Error::refused("record-shape", &[("path", &path.display().to_string())])
    })?;
    caller_marks(
        settings,
        path,
        Caller::of_herdr(recorded, binding),
        context,
        harness.map(Harness::named).transpose()?,
        None,
        now,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the kernel host for the judge's occupancy read, which acts on nothing"
)]
fn caller_marks(
    settings: &Settings,
    path: &Path,
    mut caller: Caller,
    context: Option<&str>,
    harness: Option<Harness>,
    account: Option<&str>,
    now: u64,
) -> crate::error::Result<Marks> {
    caller.harness = caller.harness.or(harness);
    caller.account = caller.account.or_else(|| account.map(str::to_owned));
    let host = crate::ops::Host::kernel();
    let memory = |identity: &Identity, level: Level| {
        agent_runtime::process::memory_at(
            Path::new("/proc"),
            Path::new("/sys/fs/cgroup"),
            identity.pid,
            level,
        )
    };
    judge_marks(&MarksAsk {
        settings,
        fleet_path: path,
        host: &host,
        caller: &caller,
        context,
        memory: &memory,
        now,
    })
}

/// A transfer through the `op` command's store and effect entries. The host
/// supplies the settings for a fresh transfer.
#[allow(
    clippy::disallowed_methods,
    reason = "the overseer duty's one request, request-transfer with its cause: the same sequence the op command runs (admit, the store's entry with the kernel's readers, the effect's start), from the duty that read the session dead or walled"
)]
pub fn run_transfer(
    path: &Path,
    settings: &Settings,
    env: &agent_runtime::journal::Env,
    locking: agent_runtime::record::Locking,
    clock: &dyn agent_runtime::clock::Clock,
    request: RequestTransfer,
) -> crate::error::Result<String> {
    let request = crate::ops::Request::RequestTransfer(Box::new(request));
    let host = crate::ops::Host::kernel().judging(settings);
    let applied = crate::ops::apply_on(path, &request, env, locking, &host)?;
    let crate::ops::Report::RequestTransfer(report) = &applied.report else {
        unreachable!("a transfer request reports its transfer")
    };
    let intent = match &report.effect {
        agent_runtime::journal::Effect::Persisted { intent }
        | agent_runtime::journal::Effect::Reconciled { intent }
        | agent_runtime::journal::Effect::Supersedes { intent } => intent.id.clone(),
    };
    crate::effects::run(
        path,
        &request,
        &applied.report,
        settings,
        env,
        locking,
        clock,
    )?;
    Ok(intent)
}

/// Register the native observation duty: the controller's one verdict
/// first, stored in `slot`; then, where that verdict leaves the fleet
/// watched (live, unwatched or unreadable), the lanes.
/// `env` supplies the request's stamp inputs; the runner's own pane is its
/// `$TMUX_PANE`, never a stray.
pub fn register(
    runner: &mut Runner<'_>,
    path: &Path,
    settings: &Settings,
    env: &agent_runtime::journal::Env,
    locking: agent_runtime::record::Locking,
    slot: Slot,
) {
    #[cfg(target_os = "linux")]
    {
        runner.claude_poll = Some(locking);
    }
    let ctx = Observation {
        path: path.to_path_buf(),
        settings: settings.clone(),
        nonce: env.nonce,
        owner: env.owner.clone(),
        locking,
        slot,
        own_pane: registered_watch_pane(),
    };
    runner.register_with_reads(crate::schedule::Duty::NativeObservation, body(ctx));
}

#[cfg(target_os = "linux")]
type FileStamp = (u64, u64, i64, i64);

#[cfg(target_os = "linux")]
fn file_stamp(path: &Path) -> std::io::Result<Option<FileStamp>> {
    use std::os::unix::fs::MetadataExt;
    match path.metadata() {
        Ok(m) => Ok(Some((m.dev(), m.ino(), m.mtime(), m.mtime_nsec()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct CredentialPoll {
    fleet: Option<FileStamp>,
    sources: crate::effects::ClaudeCredentialSources,
    seen: Vec<Option<FileStamp>>,
    retry_until: Option<std::time::Instant>,
}

#[cfg(target_os = "linux")]
impl CredentialPoll {
    fn tick(
        &mut self,
        path: &Path,
        locking: agent_runtime::record::Locking,
        now: std::time::Instant,
        stopped: &impl Fn() -> bool,
    ) -> Option<()> {
        use crate::effects::{claude_credential_sources, refresh_claude_views};
        let stamp = file_stamp(path).ok()?;
        let mut changed = false;
        if self.fleet != stamp {
            let fleet = read_fleet_if_present(path).ok()?;
            let sources = fleet
                .as_ref()
                .map(claude_credential_sources)
                .unwrap_or_default();
            if self.sources != sources {
                self.sources = sources;
                // A new launch may have copied the old file before its confirmation.
                self.seen.resize(self.sources.len(), None);
                changed = true;
            }
            self.fleet = stamp;
        }
        for ((source, launches), seen) in self.sources.iter().zip(&mut self.seen) {
            // Retirement can remove a copy before the fleet record moves on.
            let active = launches.iter().any(|(_, copy)| {
                !matches!(copy.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            });
            let stamp = if active {
                file_stamp(source).ok().flatten()
            } else {
                None
            };
            changed |= stamp != std::mem::replace(seen, stamp);
        }
        if changed {
            self.retry_until = Some(now + Duration::from_secs(2));
        }
        self.retry_until = self.retry_until.filter(|&until| now < until);
        self.retry_until?;
        let fleet = read_fleet_if_present(path).ok()??;
        // The native observation pass owns failure reporting after this short window.
        if !stopped()
            && refresh_claude_views(path, locking, &fleet, &BTreeSet::new())
                .ok()?
                .is_empty()
        {
            self.retry_until = None;
        }
        Some(())
    }
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "the scoped sender cancels the wait"
)]
pub(super) fn poll_claude_credentials(
    path: &Path,
    locking: agent_runtime::record::Locking,
    lifetime: std::sync::mpsc::Receiver<()>,
    clock: &dyn agent_runtime::clock::Clock,
    stopped: impl Fn() -> bool,
) {
    let mut poll = CredentialPoll::default();
    while !stopped() {
        let _ = poll.tick(path, locking, clock.now(), &stopped);

        if lifetime.recv_timeout(Duration::from_millis(250))
            != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            break;
        }
    }
}

/// What the native observation duty runs with: the fleet state it reads,
/// the settings, the stamp inputs of its one request, and the slot the
/// mail duty reads the controller's verdict from.
struct Observation {
    path: PathBuf,
    settings: Settings,
    nonce: u32,
    owner: Option<agent_runtime::intent::Owner>,
    locking: agent_runtime::record::Locking,
    slot: Slot,
    /// The runner's own pane, never a stray.
    own_pane: Option<(agent_runtime::intent::TmuxEndpoint, String)>,
}

#[allow(
    clippy::disallowed_methods,
    reason = "bind the watch's inherited TMUX_PANE to its own server before the watch can read a different fleet socket"
)]
fn registered_watch_pane() -> Option<(agent_runtime::intent::TmuxEndpoint, String)> {
    let pane = std::env::var("TMUX_PANE").ok()?;
    let tmux = std::env::var("TMUX").ok()?;
    // tmux's environ.c writes socket,pid,session. The socket itself can contain a comma.
    let mut parts = tmux.rsplitn(3, ',');
    let _session = parts.next()?;
    let pid: u64 = parts.next()?.parse().ok()?;
    let socket = Path::new(parts.next()?);
    let server = agent_runtime::host::recorded_server(socket, pid).ok()?;
    if u64::from(server.pid) != pid
        || !matches!(
            agent_runtime::host::pane_state(&server, &pane),
            Reading::Live(_)
        )
    {
        return None;
    }
    Some((agent_runtime::intent::TmuxEndpoint::from(&server), pane))
}

/// One pass of the host's account renewal schedule over the load's account
/// settings. Renewal reads aliases only for configured worker homes.
/// A refused policy read cannot stop a due renewal.
fn renew_ahead(settings: &Settings, time: ReadTime<'_>) -> Vec<String> {
    agent_runtime::accounts::renewal::renew_ahead(
        &accounts::env(settings, &settings.accounts),
        &settings.engine.harness_binaries,
        time,
        || {
            settings
                .account_policy()
                .map(|policy| agent_runtime::settings::account_aliases(&policy))
        },
    )
}

/// The native observation duty's body: the controller's one verdict
/// first, stored in the slot; then, where that verdict leaves the fleet
/// watched (live, unwatched or unreadable), the lanes.
#[allow(
    clippy::disallowed_methods,
    reason = "the observation duty's transfer request goes through `run_transfer` and its wall record through `ops::apply`"
)]
fn body<'a>(ctx: Observation) -> ReadBody<'a> {
    Box::new(move |tick, reads| {
        // The host's account renewal schedule, owned by this duty so it runs
        // every pass whatever the fleet holds or the controller's verdict.
        let time = ReadTime {
            snapshot: tick.wall,
            clock: tick.clock,
        };
        for line in renew_ahead(&ctx.settings, time) {
            let _ = writeln!(std::io::stderr(), "{line}");
        }
        let Some(fleet) = read_fleet_if_present(&ctx.path)? else {
            return Ok(Produced::default());
        };
        let watch = ctx.settings.watch.get()?;
        let succession = ctx.settings.controller.succession.get()?;
        let readers = LaneReaders::kernel();
        // The accounts judge over the fleet's own state and the kernel's
        // identity reader: the marks, the overseer walk and the wall
        // route's pick, each a verdict this duty receives.
        let occupancy_host = crate::ops::Host::kernel();
        let memory = |identity: &Identity, level: Level| {
            agent_runtime::process::memory_at(
                Path::new("/proc"),
                Path::new("/sys/fs/cgroup"),
                identity.pid,
                level,
            )
        };
        let marks = |caller: &Caller, context: Option<&str>| {
            judge_marks_with_reads(
                &MarksAsk {
                    settings: &ctx.settings,
                    fleet_path: &ctx.path,
                    host: &occupancy_host,
                    caller,
                    context,
                    memory: &memory,
                    now: tick.wall,
                },
                tick.clock,
                Some(reads),
            )
            .map_err(|e| e.to_string())
        };
        let walk = |request: &WalkRequest| {
            accounts::walk_with_reads(
                &ctx.settings,
                &ctx.path,
                &occupancy_host,
                None,
                request,
                time,
                Some(reads),
            )
        };
        // The lane walk a worker's recovery lands it by, the lane's own
        // charge left out, and the record's own relaunch of an exited lane.
        let lane_walk = |item: &str, request: &WalkRequest| {
            accounts::walk_with_reads(
                &ctx.settings,
                &ctx.path,
                &occupancy_host,
                Some(item),
                request,
                time,
                Some(reads),
            )
            .map_err(|e| e.to_string())
        };
        let exited = |lane: &crate::state::Lane| {
            crate::effects::relaunch::composed_with_reads(
                &ctx.settings,
                &ctx.path,
                &lane.item,
                &occupancy_host,
                time,
                Some(reads),
            )
            .map_err(|e| e.to_string())
        };
        let pane_memory = |pid: u32| {
            agent_runtime::process::oom_kills(Path::new("/proc"), Path::new("/sys/fs/cgroup"), pid)
        };
        let relaunch = |r: &Relaunch| {
            relaunch_started(relaunch_through_runtime(
                &r.item, &r.log, &r.args, tick.wall, tick.clock,
            ))
        };
        let judges = Judges {
            scripts: scripts_dir(&ctx.settings.roots.project),
            marks: &marks,
            walk: &walk,
            relaunch: &relaunch,
            memory: &pane_memory,
        };
        let reach = crate::effects::fleet_reach(&ctx.settings)?;
        let context_record = reach
            .mail_root
            .join("tmp/lane-mail/overseer")
            .join("context.json");
        let alert = |file: &str, text: &str| owner_alert::send(&ctx.settings, file, text);
        let env = agent_runtime::journal::Env {
            now_secs: tick.wall,
            now_nanos: u128::from(tick.wall) * 1_000_000_000,
            nonce: ctx.nonce,
            owner: ctx.owner.clone(),
        };
        let transfer = |request| {
            run_transfer(
                &ctx.path,
                &ctx.settings,
                &env,
                ctx.locking,
                tick.clock,
                request,
            )
            .map_err(|e| e.to_string())
        };
        let mut produced = observe_with_reset_bound(
            &Pass {
                fleet: &fleet,
                readers: &readers,
                judges: &judges,
                baseline: tick.baseline,
                settings: &watch,
                succession,
                preference: ctx
                    .settings
                    .controller
                    .preference_set
                    .then_some(ctx.settings.controller.preference.as_str()),
                now: tick.wall,
                transfer: &transfer,
                context_record: Some(&context_record),
                alert: &alert,
                server: reach.socket.as_deref(),
            },
            &ctx.slot,
            ctx.settings.controller.reset_wait_secs.get().unwrap_or(0),
        );
        let mailbox = crate::mailbox::Mailbox::new(reach.mail_program);
        let halted = |lane: &crate::state::Lane| mailbox.lane_halted(lane);
        // Every detached relaunch's outcome, whatever the controller's
        // verdict.
        absorb(
            &mut produced,
            relaunch_outcomes_from_controller(
                &fleet_watch_state_dir(&ctx.settings.claim_store, &ctx.path),
                &fleet,
                watch.prepare,
                tick.wall,
                tick.baseline,
                &|request| match crate::ops::apply(
                    &ctx.path,
                    &crate::ops::Request::ReleaseLane(request),
                    &env,
                    ctx.locking,
                ) {
                    Ok(_) => Ok(()),
                    Err(error) if matches!(error.key(), "attempt-stale" | "lane-missing") => Ok(()),
                    Err(error) => Err(error.to_string()),
                },
                &halted,
                Some(&ctx.settings.roots.project),
            ),
        );
        let watched = ctx.slot.read().is_some_and(|j| match j.verdict {
            Verdict::Live | Verdict::Unwatched { .. } | Verdict::Unreadable { .. } => true,
            Verdict::Exited { .. } | Verdict::Walled { .. } | Verdict::Transferring { .. } => false,
        });
        let gone = RefCell::new(BTreeSet::new());
        if watched {
            let route = WallRoute {
                relaunch: watch.wall_relaunch,
                walk: &lane_walk,
                preference: ctx.settings.lane_preference.as_deref(),
                host: ctx
                    .settings
                    .provider
                    .get()
                    .map(|provider| provider.host)
                    .map_err(|e| e.to_string()),
                halted: &halted,
                exited: &exited,
                start: judges.relaunch,
            };
            let wall_pauses = |request| {
                let request = crate::ops::Request::RecordWallPauses(request);
                crate::ops::apply(&ctx.path, &request, &env, ctx.locking)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            };
            // The hosted arms' reads: `gh` as the GitHub duty names it, the
            // account roster for a draft pull request's credit, and the
            // fleet's checkout and settings for a record naming no
            // repository of its own.
            let gh = std::path::PathBuf::from("gh");
            let roster = || {
                accounts::roster_with_reads(
                    &ctx.settings,
                    None,
                    time,
                    &agent_runtime::record::fleet_path(&ctx.settings.state_dir),
                    Some(reads),
                )
            };
            let hosted_reads = super::hosted::Reads {
                gh: &gh,
                roster: &roster,
                project: &ctx.settings.roots.project,
                reads: &ctx.settings.reads,
            };
            let copilot_home = super::lanes::copilot_home(&ctx.settings);
            // Record the proof from the pane read the lanes pass already
            // makes. Another server lifetime can reuse the pid and pane.
            let read_pane = readers.pane;
            let pane = |sockets: &[PathBuf], server, start, pane: &str| {
                let reading = read_pane(sockets, server, start, pane);
                if matches!(reading, Reading::Gone | Reading::Live(PaneState::Dead(_)))
                    && start.is_some()
                {
                    gone.borrow_mut()
                        .extend(fleet.lanes.iter().filter_map(|lane| {
                            let launch = lane.launch.as_ref()?;
                            (launch.server == Some(server)
                                && launch.server_start == start
                                && launch.pane.as_deref() == Some(pane))
                            .then(|| lane.launch_attempt())
                            .flatten()
                        }));
                }
                reading
            };
            let lane_readers = LaneReaders {
                pane: &pane,
                ..readers
            };
            let lanes = super::lanes::observe_with_runner(
                &super::lanes::Pass {
                    fleet: &fleet,
                    fleet_path: &ctx.path,
                    readers: &lane_readers,
                    baseline: tick.baseline,
                    settings: &watch,
                    now: tick.wall,
                    session: ctx.settings.engine.tmux_session.as_deref(),
                    own_panes: &[],
                    state_dir: &ctx.settings.state_dir,
                    claim_store: &ctx.settings.claim_store,
                    account_state: &ctx.settings.account_state,
                    scripts: &judges.scripts,
                    route: &route,
                    wall_pauses: &wall_pauses,
                    hosted: &hosted_reads,
                    copilot_home: copilot_home.as_deref(),
                    server: reach.socket.as_deref(),
                },
                ctx.own_pane
                    .as_ref()
                    .map(|(server, pane)| (server, pane.as_str())),
                reads,
                &ctx.settings,
            );
            absorb(&mut produced, lanes);
        }
        match crate::effects::refresh_claude_views(
            &ctx.path,
            ctx.locking,
            &fleet,
            &gone.into_inner(),
        ) {
            Ok(notes) => {
                for line in notes {
                    let _ = writeln!(std::io::stderr(), "{line}");
                }
            }
            Err(error) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "claude-credential-view-unread cause={error}"
                );
            }
        }
        Ok(produced)
    })
}

/// Fold a later reading's lines, rows and failure into the pass's; the
/// first failure stands.
fn absorb(into: &mut Produced, from: Produced) {
    into.events.extend(from.events);
    into.changes.extend(from.changes);
    if let Some(failed) = from.failed {
        into.failed.get_or_insert(failed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Record;

    #[test]
    #[cfg(target_os = "linux")]
    #[expect(
        clippy::disallowed_methods,
        reason = "a disposable fleet and its replaced credential file exercise the actual copy failure"
    )]
    fn a_failed_copy_retries_only_until_its_observed_stamp_expires() {
        use agent_runtime::clock::{Clock, SystemClock};
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let seat = root.join("seat");
        fs::create_dir(&seat).unwrap();
        let fleet = root.join("fleet.json");
        let item = "KEN-1";
        let launch = "launch-session:KEN-1:fixture";
        // A replacement backing no longer matches the launch's recorded directory.
        fs::write(
            &fleet,
            json!({
                "lanes": [{"item": item, "status": "running", "launch_attempt": launch}],
                "intents": [{"id": launch, "op": "launch-session", "target": item,
                    "created_at": "2026-01-01T00:00:00Z", "outcome": "confirmed",
                    "seat_view": root.join("view"), "observation": {
                        "claude_credential_views": [{"seat": seat, "device": 0, "inode": 0}]
                    }}],
            })
            .to_string(),
        )
        .unwrap();
        let sources = crate::effects::claude_credential_sources(
            &read_fleet_if_present(&fleet).unwrap().unwrap(),
        );
        let (source, copies) = sources.first_key_value().unwrap();
        let (_, copy) = copies.first().unwrap();
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(copy, "old").unwrap();
        fs::write(source, "new").unwrap();

        let mut poll = CredentialPoll::default();
        let locking = agent_runtime::record::Locking::FLOCK;
        let tick = |poll: &mut CredentialPoll, now| poll.tick(&fleet, locking, now, &|| false);
        let now = SystemClock.now();
        let deadline = now + Duration::from_secs(2);
        assert_eq!(tick(&mut poll, now), Some(()));
        assert_eq!(fs::read_to_string(copy).unwrap(), "old");
        assert_eq!(poll.retry_until, Some(deadline));
        assert_eq!(tick(&mut poll, now + Duration::from_secs(1)), Some(()));
        assert_eq!(poll.retry_until, Some(deadline));
        for time in [deadline, deadline + Duration::from_secs(1)] {
            assert_eq!(tick(&mut poll, time), None);
            assert_eq!(poll.retry_until, None);
        }
        let next = seat.join("replacement");
        fs::write(&next, "newer").unwrap();
        fs::rename(next, source).unwrap();
        assert_eq!(tick(&mut poll, deadline + Duration::from_secs(2)), Some(()));
        assert!(poll.retry_until.is_some());
    }

    #[test]
    fn a_relayed_usage_banner_needs_a_measured_wall_even_at_retirement() {
        use agent_runtime::host::{Pane, PaneFields, Server};
        use agent_runtime::settings::Roots;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let document = json!({"controller": {"server": 1, "pane": "%3", "harness": "claude"}});
        let fleet =
            FleetState::view(&root.join("fleet.json"), document.as_object().unwrap()).unwrap();
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let mut watch = settings.watch.get().unwrap();
        watch.dead_passes = 2;
        let pane = |_: &[PathBuf], _, _, _: &str| {
            Reading::Live(PaneState::Running(PaneFields {
                pane: Pane {
                    server: Server {
                        socket: root.join("tmux"),
                        pid: 1,
                        start: 10,
                    },
                    id: "%3".to_owned(),
                    window: "@1".to_owned(),
                    session: "fleet".to_owned(),
                },
                pid: 2,
                command: "claude".to_owned(),
            }))
        };
        let readers = LaneReaders {
            pane: &pane,
            foreground: &|_, _, _| ProcessReading::HarnessUp,
            capture: &|_| Ok("You've hit your session limit · resets 6pm (UTC)\n❯ \n".to_owned()),
            ..LaneReaders::kernel()
        };
        for (state, seat, value, reserve_only, walled) in [
            (
                AccountState::HasRoom,
                Seat::Leaving("retired"),
                "80",
                false,
                false,
            ),
            // A credit-backed account can have room at zero plan headroom.
            (
                AccountState::HasRoom,
                Seat::Leaving("retired"),
                "0",
                false,
                false,
            ),
            (
                AccountState::Unreadable,
                Seat::Leaving("retired"),
                "unreadable",
                false,
                false,
            ),
            (
                AccountState::AtTrigger,
                Seat::Leaving("retired"),
                "4",
                false,
                true,
            ),
            (AccountState::AtTrigger, Seat::NoRoom, "4", false, true),
            (
                AccountState::AtTrigger,
                Seat::Leaving("plan_ended"),
                "0",
                false,
                true,
            ),
            (AccountState::AtTrigger, Seat::NoRoom, "4", true, false),
        ] {
            let mut marks = Marks::new(MarkKey::Reached(MarkKind::Headroom), Succession::On);
            marks.own = Some((state, seat));
            marks.reserve_only = reserve_only;
            marks.value = value.to_owned();
            marks.mark = "5".to_owned();
            let judges = Judges {
                scripts: root.clone(),
                marks: &|_, _| Ok(marks.clone()),
                walk: &|_| panic!("first pane wall observation or a live mark asks no transfer"),
                relaunch: &|_| panic!("there is no walled lane"),
                memory: &|_| Reading::Live(None),
            };
            let pass = Pass {
                fleet: &fleet,
                readers: &readers,
                judges: &judges,
                baseline: &Baseline::default(),
                settings: &watch,
                succession: Succession::On,
                preference: None,
                now: 20,
                transfer: &|_| {
                    panic!("first pane wall observation or a live mark asks no transfer")
                },
                context_record: None,
                alert: &|_, _| Ok(()),
                server: None,
            };
            let slot = Slot::new();
            let out = observe(&pass, &slot);
            assert!(out.failed.is_none(), "{out:?}");
            let verdict = slot.read().unwrap().verdict;
            if walled {
                assert!(
                    matches!(
                        verdict,
                        Verdict::Walled {
                            source: Source::Pane,
                            kind: WallKind::Usage,
                            ..
                        }
                    ),
                    "{marks:?}: {verdict:?}"
                );
            } else {
                assert_eq!(verdict, Verdict::Live, "{marks:?}");
                assert!(out.events.iter().any(|event| matches!(event, Event::OverseerMark { kind, .. } if kind == "headroom")), "{marks:?}: {out:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the wake fixture writes its own fleet and delivery stub and supplies the scheduler timestamp"
    )]
    fn copilot_managed_policy_failure_requests_one_successor_and_types_no_resume() {
        use std::cell::RefCell;
        use std::os::unix::fs::PermissionsExt;

        use agent_runtime::clock::{Clock, SystemClock};
        use agent_runtime::host::{Pane, PaneFields, Server};
        use agent_runtime::session::Failure;
        use agent_runtime::settings::Roots;

        for (error, dead) in [
            (
                "! Managed plugin policy could not be applied. Managed policy application failed. Queued turns remain paused.",
                true,
            ),
            (
                "Error: Execution failed: Error: GenericFailure, Managed MCP policy could not be applied",
                true,
            ),
            (
                "! Managed plugin policy could not be a\npplied. Managed policy application fai\nled. Queued turns remain paused.",
                true,
            ),
            (
                "Error: Execution failed: Error: GenericFailure, Managed MCP policy could not be \napplied",
                true,
            ),
            ("! Managed policy is not\n  ready", true),
            (
                "! Managed plugin policy failed its settings settlement",
                false,
            ),
            ("! Managed plugin policy could not be\n\napplied", false),
            (
                "! Managed plugin policy could not be\n❯ New turn\napplied",
                false,
            ),
            ("✗ Execution failed: CAPIError: Connection error.", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let path = agent_runtime::record::fleet_path(&root);
            let delivery = root.join("deliver");
            // Record a typed line through the wake duty's normal delivery receipt.
            std::fs::write(
                &delivery,
                r#"#!/bin/sh
for arg do
  case "$arg" in
    --no-paste) printf '%s\n' '{"ok":true,"result":{"delivery":"read","turns":1}}'; exit 0 ;;
    --line) printf '%s\n' '{"ok":true,"result":{"delivery":"confirmed","turns_after":2}}'; exit 0 ;;
  esac
done
exit 1
"#,
            )
            .unwrap();
            std::fs::set_permissions(&delivery, std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut settings = crate::settings::load(
                &Roots {
                    project: root.clone(),
                    common: root.clone(),
                },
                &[],
                &crate::settings::Flags {
                    state_dir: Some(root.clone()),
                    private_env: false,
                },
            )
            .unwrap();
            settings.agent_runtime = delivery;
            let document = json!({
                "controller": {
                    "generation": 1, "server": 101, "server_start": 10, "pane": "%7",
                    "window": "@3", "server_socket": root.join("tmux"), "harness": "copilot",
                    "account": root, "home": root, "cwd": root, "session_id": "session",
                },
            });
            std::fs::write(&path, document.to_string()).unwrap();
            let fleet = FleetState::view(&path, document.as_object().unwrap()).unwrap();
            let pane = |_: &[PathBuf], _, _, _: &str| {
                Reading::Live(PaneState::Running(PaneFields {
                    pane: Pane {
                        server: Server {
                            socket: root.join("tmux"),
                            pid: 101,
                            start: 10,
                        },
                        id: "%7".to_owned(),
                        window: "@3".to_owned(),
                        session: "fleet".to_owned(),
                    },
                    pid: 102,
                    command: "copilot".to_owned(),
                }))
            };
            let readers = LaneReaders {
                pane: &pane,
                foreground: &|_, _, _| ProcessReading::HarnessUp,
                capture: &|_| Ok(format!("❯ Brief\n{error}\n❯ \n────────────────────\n")),
                session_failure: &|_, _, _, _| {
                    Reading::Live(Some(Failure {
                        error: Some("query".to_owned()),
                        status: None,
                        message: error.to_owned(),
                        at: None,
                    }))
                },
                ..LaneReaders::kernel()
            };
            let judges = Judges {
                scripts: root.clone(),
                marks: &|_, _| {
                    let mut marks = Marks::new(MarkKey::Below, Succession::On);
                    marks.own = Some((AccountState::HasRoom, Seat::Room));
                    Ok(marks)
                },
                walk: &|_| panic!("the recorded account has room"),
                relaunch: &|_| panic!("there is no walled lane"),
                memory: &|_| Reading::Live(None),
            };
            let transfers = RefCell::new(Vec::new());
            let transfer = |request: RequestTransfer| {
                transfers.borrow_mut().push(request);
                Ok("request-transfer:overseer:1:1-1".to_owned())
            };
            let mut run_wake = wake::body(&path, &settings);
            let mut baseline = Baseline::default();
            baseline.apply(set(
                wake::RESUME_KIND,
                wake::OVERSEER_TARGET,
                "api-error|101 %7|previous-pass".to_owned(),
            ));
            let watch = settings.watch.get().unwrap();
            for now in 10..if dead { 14 } else { 11 } {
                let pass = Pass {
                    fleet: &fleet,
                    readers: &readers,
                    judges: &judges,
                    baseline: &baseline,
                    settings: &watch,
                    succession: Succession::On,
                    preference: None,
                    now,
                    transfer: &transfer,
                    context_record: None,
                    alert: &|_, _| Ok(()),
                    server: None,
                };
                let observed = observe(&pass, &Slot::new());
                assert!(observed.failed.is_none(), "{observed:?}");
                for change in observed.changes {
                    baseline.apply(change);
                }
                let woke = run_wake(&Tick {
                    duty: crate::schedule::Duty::Wake,
                    now: SystemClock.now(),
                    wall: now,
                    baseline: &baseline,
                    clock: &SystemClock,
                })
                .unwrap();
                assert!(woke.failed.is_none(), "{woke:?}");
                if dead {
                    assert!(woke.events.is_empty(), "{error}: {:?}", woke.events);
                } else {
                    assert!(matches!(
                        woke.events.as_slice(),
                        [Event::WakeDelivered { resume: Some(cause), .. }] if cause == stop::API_ERROR
                    ));
                }
            }
            let transfers = transfers.into_inner();
            if dead {
                let [one] = transfers.as_slice() else {
                    panic!(
                        "{error}: expected exactly one succession, got {}",
                        transfers.len()
                    );
                };
                assert_eq!(one.cause, TransferCause::Dead);
                assert!(one.successor.resume.is_none());
            } else {
                assert!(transfers.is_empty());
            }
        }
    }

    #[test]
    fn a_claude_headroom_reset_needs_readable_context_and_the_own_account() {
        use agent_runtime::clock::{epoch_secs, iso_utc};

        let now = epoch_secs("2026-12-01T04:52:00Z").unwrap();
        let room = ContextRead::Room {
            tokens: 50_000,
            window: 200_000,
        };
        let due = ContextRead::Due {
            tokens: 200_000,
            window: Some(200_000),
        };
        let at_mark = Some((AccountState::AtTrigger, Seat::NoRoom));
        let has_room = Some((AccountState::HasRoom, Seat::Room));
        let unread = Some((AccountState::Unreadable, Seat::Unread));
        let leaving = Some((AccountState::AtTrigger, Seat::Leaving("excluded")));
        let rows = [
            (
                Harness::Claude,
                room.clone(),
                at_mark,
                600,
                Some(600),
                Some(HeadroomReset::Near(now + 600)),
            ),
            (
                Harness::Claude,
                room.clone(),
                at_mark,
                600,
                Some(-60),
                Some(HeadroomReset::Near(now - 60)),
            ),
            (Harness::Claude, room.clone(), at_mark, 600, Some(601), None),
            (
                Harness::Claude,
                room.clone(),
                at_mark,
                600,
                Some(-601),
                None,
            ),
            (Harness::Claude, room.clone(), at_mark, 600, None, None),
            (Harness::Claude, room.clone(), at_mark, 0, Some(30), None),
            (Harness::Claude, room.clone(), leaving, 600, Some(30), None),
            (
                Harness::Claude,
                room.clone(),
                Some((AccountState::HasRoom, Seat::Leaving("retired"))),
                600,
                Some(30),
                None,
            ),
            (Harness::Claude, room.clone(), unread, 600, Some(30), None),
            (
                Harness::Claude,
                room.clone(),
                has_room,
                600,
                None,
                Some(HeadroomReset::Room),
            ),
            (
                Harness::Claude,
                ContextRead::Unmeasured,
                at_mark,
                600,
                Some(30),
                None,
            ),
            (Harness::Claude, due, at_mark, 600, Some(30), None),
            (Harness::Codex, room, at_mark, 600, Some(30), None),
        ];
        for (harness, context, own, bound, reset_offset, expected) in rows {
            let mut marks = Marks::new(MarkKey::Reached(MarkKind::Headroom), Succession::On);
            marks.context = context;
            marks.own = own;
            marks.value = "5".to_owned();
            marks.mark = "5".to_owned();
            marks.resets = reset_offset
                .map(|offset| iso_utc(now.checked_add_signed(offset).unwrap()))
                .unwrap_or_else(|| "unread".to_owned());
            assert_eq!(
                marks.headroom_reset(harness, now, bound),
                expected,
                "{marks:?}"
            );
        }
    }

    #[test]
    fn a_continuation_reports_its_start_cause_and_only_a_refusal_settles_it() {
        let fleet = FleetState::view(Path::new("fleet.json"), &serde_json::Map::new()).unwrap();
        let cause = "unit start returned an unreadable manager response";
        let file_stands = |path: &Path| match std::fs::metadata(path) {
            Ok(metadata) => {
                assert!(metadata.is_file(), "expected a file at {}", path.display());
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => panic!("unreadable {}: {error}", path.display()),
        };
        for (answer, refused) in [
            (
                JobLaunch::Unanswered {
                    cause: cause.to_owned(),
                },
                false,
            ),
            (
                JobLaunch::Refused {
                    cause: cause.to_owned(),
                },
                true,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let claims = dir.path().join("claims");
            let fleet_path = dir.path().join("fleet.json");
            let state = fleet_watch_state_dir(&claims, &fleet_path);
            let marker_path = wall::relaunch_marker_path(&state, "gh-4");
            let log = dir.path().join("relaunch.log");
            let marker = Marker {
                item: "KEN-4".to_owned(),
                since: 10,
                log: log.display().to_string(),
            };
            wall::write_relaunch_marker(&marker_path, &marker.item, marker.since, &log).unwrap();
            let exit = relaunch_exit_path(&marker_path);
            let destination = RelaunchMove {
                to: "/new".to_owned(),
                from: "/old".to_owned(),
                route: RelaunchRoute::Restart,
            };
            let mut produced = Produced::default();
            record_relaunch_start(answer, &marker, &exit, &destination, &mut produced).unwrap();
            assert_eq!(file_stands(&exit), refused);
            let observe = || {
                relaunch_outcomes(
                    &state,
                    &fleet,
                    Duration::from_secs(60),
                    marker.since,
                    &Baseline::default(),
                    &|_| unreachable!("this relaunch did not reserve a slot"),
                    &|_| unreachable!("only a confirmed close can hand off a replacement"),
                )
            };
            absorb(&mut produced, observe());
            if refused {
                let [
                    Event::LanePrepareFailed { exit: Some(1), .. },
                    Event::Tail(detail),
                ] = produced.events.as_slice()
                else {
                    panic!("{produced:?}");
                };
                assert!(detail.contains(cause), "{detail}");
            } else {
                let [Event::Tail(detail)] = produced.events.as_slice() else {
                    panic!("{produced:?}");
                };
                assert!(detail.contains(cause), "{detail}");
                assert_eq!(produced.failed.as_ref(), Some(detail));
            }
            assert_eq!(file_stands(&marker_path), !refused);
            assert!(observe().events.is_empty());
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "writes the fleet fixture for the native observation reader"
    )]
    fn the_snapshot_keeps_transfer_intents_and_refuses_unreadable_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = agent_runtime::record::fleet_path(dir.path());
        assert!(read_fleet_if_present(&path).unwrap().is_none());
        assert_eq!(
            crate::watch::lanes::read_fleet(&path).unwrap_err().key(),
            "fleet-missing"
        );

        let intent = json!({
            "id": "request-transfer:overseer:1-1",
            "op": "request-transfer",
            "target": "overseer",
            "created_at": "2026-11-29T00:00:00Z",
            "outcome": "not-started",
        });
        let record = json!({ "intents": [intent.clone()] });
        std::fs::write(&path, record.to_string()).unwrap();
        let fleet = read_fleet_if_present(&path).unwrap().unwrap();
        let [transfer] = fleet.intents.as_slice() else {
            panic!("expected one transfer intent");
        };
        assert_eq!(transfer.id, "request-transfer:overseer:1-1");
        assert!(transfer.open());

        let record = json!({ "intents": [intent, { "op": "request-transfer" }] });
        std::fs::write(&path, record.to_string()).unwrap();
        assert!(matches!(
            read_fleet_if_present(&path),
            Err(crate::error::Error::Runtime(agent_runtime::Error::RecordShape { field, .. }))
                if field == "intents"
        ));
    }

    /// A relaunch the launcher may have started is never refused, since its
    /// marker already owns the outcome; a launch that started nothing is the
    /// route's refusal with the launcher's cause.
    #[test]
    fn a_relaunch_that_may_have_started_is_started_and_one_that_started_nothing_is_refused() {
        use agent_runtime::effects::job::Launch;
        let started = Launch::Started {
            runner: "setsid".to_owned(),
            unit: None,
            pid: Some(7),
            start: Some("ticks:1".to_owned()),
            line: "runner=setsid reason=no-linger pid=7 start=ticks:1".to_owned(),
        };
        let unanswered = Launch::Unanswered {
            cause: "runner=systemd unit=u start-unconfirmed detail=signal".to_owned(),
        };
        let refused = Launch::Refused {
            cause: "launch-failed status=setsid-unrun".to_owned(),
        };
        assert_eq!(relaunch_started(started), Ok(()));
        assert_eq!(relaunch_started(unanswered), Ok(()));
        assert_eq!(
            relaunch_started(refused),
            Err("launch-failed status=setsid-unrun".to_owned())
        );
    }

    fn handoff_due(
        tokens: u64,
        window: Option<u64>,
        cap: u64,
        pct: u32,
        reserve: Option<u64>,
    ) -> Option<bool> {
        handoff_judgment(
            ContextSample {
                tokens,
                window,
                rule: ContextRule::Standard,
            },
            cap,
            pct,
            reserve,
        )
        .due
    }

    /// Room is never read past the token cap, at the window share itself,
    /// under a share the ceiling forbids, or for a reading with no window.
    #[test]
    fn the_context_marks_are_the_token_cap_and_strictly_past_the_window_share() {
        let cap = 650_000;
        assert_eq!(handoff_due(650_000, None, cap, 90, None), Some(true));
        assert_eq!(handoff_due(649_999, None, cap, 90, None), None);
        assert_eq!(handoff_due(649_999, Some(0), cap, 90, None), None);
        assert_eq!(handoff_due(900, Some(1000), cap, 90, None), Some(false));
        assert_eq!(handoff_due(901, Some(1000), cap, 90, None), Some(true));
        assert_eq!(handoff_due(901, Some(1000), cap, 100, None), Some(true));
        assert_eq!(handoff_due(500, Some(1000), cap, 50, None), Some(false));
        assert_eq!(parse_context("0:").unwrap().argument(), "0:");
        assert_eq!(parse_context("12:34").unwrap().argument(), "12:34");
        assert_eq!(parse_context("012:34"), None);
        assert_eq!(parse_context("12:0"), None);
        assert_eq!(parse_context("12"), None);
    }

    /// The reserve lowers both marks and is due at a mark itself: the window
    /// mark rounds up before the reserve comes off, a reserve the cap cannot
    /// hold leaves no room, and with no window the cap less the reserve is
    /// the one mark.
    #[test]
    fn an_agent_reserve_is_due_at_the_lowered_marks_themselves() {
        let (cap, reserve) = (650_000, Some(150_000));
        let window = Some(1_000_000);
        assert_eq!(handoff_due(500_000, window, cap, 90, reserve), Some(true));
        assert_eq!(handoff_due(499_999, window, cap, 90, reserve), Some(false));
        assert_eq!(
            handoff_due(499_999, window, cap, 90, Some(200_000)),
            Some(true)
        );
        assert_eq!(
            handoff_due(232_560, Some(258_400), cap, 90, Some(0)),
            Some(true)
        );
        assert_eq!(
            handoff_due(67_964, Some(131_072), cap, 90, Some(50_000)),
            Some(false)
        );
        assert_eq!(
            handoff_due(67_965, Some(131_072), cap, 90, Some(50_000)),
            Some(true)
        );
        assert_eq!(handoff_due(1, None, cap, 90, Some(650_000)), Some(true));
        assert_eq!(handoff_due(499_999, None, cap, 90, reserve), None);
        assert_eq!(handoff_due(500_000, None, cap, 90, reserve), Some(true));
        let sample = parse_context("67964:131072").unwrap();
        let decision = handoff_judgment(sample, cap, 90, Some(50_000)).decision();
        assert_eq!(decision["cap_mark"], json!(600_000));
        assert_eq!(decision["window_mark"], json!(67_965));
        assert_eq!(decision["reserve_applied"], json!(true));
    }

    #[test]
    fn the_watch_judges_the_codex_record_with_its_compaction_limit() {
        for (tokens, limit, mark, source, due) in [
            (427_499, None, 427_500, "window-percent", false),
            (427_500, None, 427_500, "window-percent", true),
            (409_999, Some(410_000), 410_000, "compaction-limit", false),
            (410_000, Some(410_000), 410_000, "compaction-limit", true),
        ] {
            let record = context::ContextRecord::parse(
                &json!({
                    "harness": "codex",
                    "tokens": tokens,
                    "window": 475_000,
                    "compaction_limit": limit,
                })
                .to_string(),
            )
            .unwrap();
            let sample = parse_context(&record.context_arg().unwrap()).unwrap();
            let judged = handoff_judgment(sample, 650_000, 90, None);
            let decision = judged.decision();
            assert_eq!(judged.due, Some(due), "{record:?}");
            assert_eq!(decision["context_mark_tokens"], mark, "{record:?}");
            assert_eq!(decision["context_mark_source"], source, "{record:?}");
        }
        let decision =
            handoff_judgment(parse_context("900:1001:").unwrap(), 650_000, 90, None).decision();
        assert_eq!(decision["window_mark"], 901);
        assert_eq!(decision["context_mark_tokens"], 901);

        let exhausted = handoff_judgment(
            parse_context("350000:475000:").unwrap(),
            650_000,
            90,
            Some(650_000),
        );
        let decision = exhausted.decision();
        assert_eq!(exhausted.due, Some(true));
        assert_eq!(decision["window_mark"], Value::Null);
        assert_eq!(decision["context_mark_tokens"], 0);
        assert_eq!(decision["context_mark_source"], "token-cap");

        for (compaction, full) in [
            (json!({}), true),
            (json!({"compaction_limit": null}), false),
            (json!({"compaction_limit": 410_000}), false),
            (json!({"compaction_limit": 475_000}), true),
        ] {
            let mut row = json!({"harness": "codex", "tokens": 475_000, "window": 475_000});
            row.as_object_mut()
                .unwrap()
                .extend(compaction.as_object().unwrap().clone());
            let record = context::ContextRecord::parse(&row.to_string()).unwrap();
            assert_eq!(record.window_full(Harness::Codex), Some(full), "{row}");
            let sample = parse_context(&record.context_arg().unwrap()).unwrap();
            assert_eq!(
                handoff_judgment(sample, 650_000, 90, None).due,
                Some(true),
                "{row}"
            );
        }
    }

    /// The schedule over the load's account settings: a retirement
    /// statement refused since the load stops no scheduled renewal of a
    /// confined worker's configured home. The pass reaches the home's
    /// window judgement, which comes after every setting read, so a token
    /// outside its window shows the same reach as a due one.
    #[cfg(target_os = "linux")]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the row writes its own account folder and starts, ends and reaps its own worker process, dated by the wall clock the token's expiry is judged on"
    )]
    fn a_refused_retirement_statement_stops_no_scheduled_renewal() {
        use agent_runtime::settings::{
            ACCOUNT_DIRS_KEY, ACCOUNT_RETIRE_KEY, ACCOUNT_STATE_DIR_KEY, Roots,
        };
        use std::ffi::OsString;
        use std::os::unix::process::CommandExt;

        struct Worker(std::process::Child);
        impl Drop for Worker {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("lane-a");
        std::fs::create_dir(&home).unwrap();
        let now = agent_runtime::clock::Clock::wall(&agent_runtime::clock::SystemClock)
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(
            home.join(".credentials.json"),
            json!({"claudeAiOauth": {
                "accessToken": "fixture-access", "refreshToken": "fixture-refresh",
                "expiresAt": (now + 3600) * 1000,
            }})
            .to_string(),
        )
        .unwrap();
        let state = root.join("account-state");
        let policy = root.join(".config/kendex/account-policy.env");
        std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
        std::fs::write(
            &policy,
            format!(
                "{ACCOUNT_RETIRE_KEY}=lane-a=2027-02-30\n{}=lane-a=scheduled\n",
                agent_runtime::settings::ACCOUNT_ALIASES_KEY
            ),
        )
        .unwrap();
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        let environment: Vec<(OsString, OsString)> = [
            ("HOME".to_owned(), text(&root)),
            ("XDG_CONFIG_HOME".to_owned(), text(&root.join(".config"))),
            ("XDG_DATA_HOME".to_owned(), text(&root.join(".local/share"))),
            (
                "XDG_STATE_HOME".to_owned(),
                text(&root.join(".local/state")),
            ),
            ("XDG_CACHE_HOME".to_owned(), text(&root.join(".cache"))),
            (ACCOUNT_DIRS_KEY.to_owned(), text(&home)),
            (ACCOUNT_STATE_DIR_KEY.to_owned(), text(&state)),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &environment,
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        assert!(
            settings.accounts_now().is_err(),
            "the fixture's retirement statement reads as refused"
        );

        // The system shell runs under whatever name it is started by, as a
        // multi-call `sleep` such as uutils coreutils does not: that refuses
        // a name other than its own and exits at once. The kernel names the
        // process by the file it ran. The shell says it runs, then waits on
        // its stdin, which the fixture holds open until it ends the worker.
        let program = root.join("claude");
        std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
        let mut child = std::process::Command::new(&program)
            .arg0("sh")
            .args(["-c", "echo ready; read held"])
            .env_clear()
            .env("AGENT_RUNTIME_CONFINED", "1")
            .env("CLAUDE_CONFIG_DIR", &home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        let read = std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut said,
        );
        let mut worker = Worker(child);
        if said.trim_end() != "ready" {
            let ended = worker.0.try_wait();
            panic!("the worker exited before it ran: {read:?} {said:?} {ended:?}");
        }
        assert_eq!(
            std::fs::read_to_string(format!("/proc/{}/comm", worker.0.id()))
                .unwrap()
                .trim_end(),
            "claude",
            "the kernel's name for the worker"
        );

        let notes = renew_ahead(
            &settings,
            ReadTime {
                snapshot: now,
                clock: &agent_runtime::clock::SystemClock,
            },
        );
        let log = std::fs::read_to_string(state.join("renewal.log")).unwrap_or_default();
        assert!(
            log.lines()
                .any(|line| line.contains(" account=scheduled by=schedule outcome=not-due ")),
            "{notes:?} {log}"
        );
    }
}
