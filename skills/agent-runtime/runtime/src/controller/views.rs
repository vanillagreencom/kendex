//! The controller record as the hand-over and its opener read it: the
//! record's fields ([`Record`]), the session they describe ([`Caller`]), its
//! own account through the judge ([`Caller::own_account`]) and the marks a
//! succession is sent by ([`MarkKind`]).

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::transition::OverseerExpected;
use super::{Overseer, Pending};
use crate::accounts::walk;
use crate::accounts::{PickAnswer, PickRequest};
use crate::harness::Harness;
use crate::launch::Permission;
use crate::process::Identity;

/// The mark a succession is sent by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MarkKind {
    Context,
    Headroom,
    Rate,
    Memory,
    Dead,
}

impl MarkKind {
    pub fn word(self) -> &'static str {
        match self {
            MarkKind::Context => "context",
            MarkKind::Headroom => "headroom",
            MarkKind::Rate => "rate",
            MarkKind::Memory => "memory",
            MarkKind::Dead => "dead",
        }
    }

    pub fn parse(word: &str) -> Option<MarkKind> {
        [
            MarkKind::Context,
            MarkKind::Headroom,
            MarkKind::Rate,
            MarkKind::Memory,
            MarkKind::Dead,
        ]
        .into_iter()
        .find(|kind| kind.word() == word)
    }
}

/// The session the marks are judged for: the recorded controller's own
/// launch fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Caller {
    pub harness: Option<Harness>,
    pub account: Option<String>,
    pub home: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<String>,
    pub permission: Option<Permission>,
    pub extra_args: Vec<String>,
    /// The handoff the controller's brief named, kept by its successor.
    pub handoff: Option<String>,
    pub identity: Option<Identity>,
}

impl Caller {
    /// The recorded controller's launch fields under `posture`: the one its
    /// [`Record::posture`] read, where a succession decides for it, or
    /// [`Posture::Stored`], the record's snapshot, where only its account,
    /// home or directory is read.
    pub fn of(record: &Record, posture: Posture) -> Caller {
        let mut caller = Self::from_launch(
            &record.raw,
            record.harness,
            record.account.clone(),
            record.identity.clone(),
        );
        match posture {
            Posture::Stored => {}
            Posture::Reported {
                permission,
                extra_args,
            } => {
                caller.permission = Some(permission);
                caller.extra_args = extra_args;
            }
        }
        caller
    }

    /// The caller already proved that the adopted foreground serves its hook.
    pub fn of_herdr(
        raw: &serde_json::Map<String, Value>,
        binding: &crate::host::HerdrController,
    ) -> Caller {
        Self::from_launch(
            raw,
            text(raw.get("harness")).as_deref().and_then(Harness::parse),
            text(raw.get("account")),
            Some(binding.foreground.clone()),
        )
    }

    fn from_launch(
        raw: &serde_json::Map<String, Value>,
        harness: Option<Harness>,
        account: Option<String>,
        identity: Option<Identity>,
    ) -> Caller {
        Caller {
            harness,
            account,
            home: text(raw.get("home")),
            model: text(raw.get("model")),
            effort: text(raw.get("effort")),
            cwd: text(raw.get("cwd")),
            permission: permission(raw.get("permission")),
            extra_args: raw
                .get("extra_args")
                .and_then(|a| serde_json::from_value(a.clone()).ok())
                .unwrap_or_default(),
            handoff: text(raw.get("handoff")),
            identity,
        }
    }

    /// The model the account is judged on: a Claude or Pi session on its
    /// model, a Codex or Copilot session on the account's binding bucket.
    fn mark_model(&self) -> Option<String> {
        match self.harness {
            Some(Harness::Claude | Harness::Pi) => self.model.clone().filter(|m| !m.is_empty()),
            Some(Harness::Codex | Harness::Copilot) | None => None,
        }
    }

    /// The walk's caller entry: this session's own harness and lane, its
    /// model and effort where the record names them.
    pub fn walk_entry(&self, harness: Harness) -> walk::Caller {
        walk::Caller {
            harness,
            lane: self.account.clone(),
            model: self.model.clone().filter(|m| !m.is_empty()),
            effort: self.effort.clone().filter(|e| !e.is_empty()),
            pick_model: self.mark_model(),
            keep: false,
        }
    }

    /// A dead session cannot vouch for its account. Require a launch
    /// judgement with measured room on the recorded account itself. The
    /// named overseer pick skips standing and owner exclusions so a live
    /// mark can still read them; a fresh start must honor them.
    pub(super) fn has_replacement_room(
        &self,
        harness: Harness,
        pick: &mut dyn FnMut(&PickRequest) -> PickAnswer,
        trigger: u32,
        now: u64,
    ) -> bool {
        let Some(account) = &self.account else {
            return false;
        };
        let answer = pick(&PickRequest {
            model: self.mark_model(),
            lane: Some(account.clone()),
            for_overseer: true,
            min_headroom_pct: Some(trigger),
            projected: true,
            opens_here: true,
            binding_floor: matches!(harness, Harness::Codex | Harness::Copilot),
            ..PickRequest::new(harness)
        });
        matches!(answer, PickAnswer::Lane(judged)
            if judged.verdict == "room"
                && judged.row.configured
                && !judged.row.excluded
                && judged.row.standing(&crate::accounts::today(now)) == crate::accounts::Standing::Open)
    }

    /// This session's own account through the judge's named form at the
    /// trigger: the judged record's wall, alias, reset, rate and status,
    /// read as the state the marks and a mark's succession dispatch on.
    pub fn own_account(
        &self,
        harness: Harness,
        pick: &mut dyn FnMut(&PickRequest) -> PickAnswer,
        trigger: u32,
        now: u64,
    ) -> AccountRead {
        match self.account.as_deref() {
            Some(account) => {
                let answer = pick(&PickRequest {
                    model: self.mark_model(),
                    lane: Some(account.to_owned()),
                    for_overseer: true,
                    min_headroom_pct: Some(trigger),
                    ..PickRequest::new(harness)
                });
                match answer {
                    PickAnswer::Lane(j) => {
                        read_account(&j, AccountState::HasRoom, Seat::Room, false, now)
                    }
                    PickAnswer::Walled(j)
                    | PickAnswer::Reserved(j)
                    | PickAnswer::Retired { judged: j, .. }
                    | PickAnswer::Excluded(j)
                    | PickAnswer::CloudRepoUnset(j) => {
                        read_account(&j, AccountState::AtTrigger, Seat::NoRoom, true, now)
                    }
                    PickAnswer::Unmeasured(j) => {
                        read_account(&j, AccountState::Unmeasured, Seat::Unmeasured, false, now)
                    }
                    PickAnswer::NoRecord
                    | PickAnswer::ProviderUnmeasured { .. }
                    | PickAnswer::Unbilled { .. } => unmeasured_account(),
                    PickAnswer::None { .. } | PickAnswer::Unjudged { .. } => unreadable_account(),
                }
            }
            None => unmeasured_account(),
        }
    }

    /// This session's own account as [`judge_marks`] reads it: its state,
    /// and the account mark it reaches, which a succession leaves the
    /// account by whatever mark sent it.
    pub fn account_departure(
        &self,
        harness: Harness,
        wall_minutes: u32,
        trigger: u32,
        pick: &mut dyn FnMut(&PickRequest) -> PickAnswer,
        now: u64,
    ) -> (AccountState, Option<MarkKind>) {
        let read = self.own_account(harness, pick, trigger, now);
        let reached = read.reached(wall_minutes);
        (read.state, reached)
    }

    /// The pending the walk's choice opens: its harness, account, model,
    /// effort and class, in this session's directory; a same-harness entry
    /// keeps this session's posture and words. Another harness runs under
    /// the posture the walk selected for it. The launch prepares
    /// the home its harness and account run under; the one home named is
    /// this session's own root, kept by a same-harness successor whose
    /// account is not its home (a Pi seat). An account the walk admitted
    /// with its model's window unread carries `scope: unread` to the launch,
    /// and one it took with nothing measuring it `scope: unmeasured`.
    pub fn successor_of(&self, chosen: &walk::Chosen) -> Pending {
        let same = self.harness == Some(chosen.harness);
        Pending {
            harness: Some(chosen.harness.name().to_owned()),
            account: chosen.account.clone(),
            home: self
                .harness
                .filter(|h| same && h.account_var(Some(&chosen.model)) != h.home_var())
                .and(self.home.clone()),
            home_implicit: false,
            model: Some(chosen.model.clone()).filter(|m| !m.is_empty()),
            effort: Some(chosen.effort.clone()).filter(|e| !e.is_empty()),
            cwd: self.cwd.clone(),
            class: chosen.class.clone(),
            resume: None,
            resume_file: None,
            permission: if same {
                self.permission
            } else {
                chosen.cross_permission
            },
            extra_args: if same {
                self.extra_args.clone()
            } else {
                Vec::new()
            },
            handoff: self.handoff.clone(),
            extra: chosen
                .record
                .as_ref()
                .and_then(|r| r.get("scope"))
                .filter(|scope| matches!(scope.as_str(), Some("unread" | "unmeasured")))
                .map(|scope| serde_json::Map::from_iter([("scope".to_owned(), scope.clone())]))
                .unwrap_or_default(),
        }
    }
}

/// The state of a session's own account as the judge read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    HasRoom,
    AtTrigger,
    Unmeasured,
    Unreadable,
}

/// What the judge's named pick answered of a start on a session's own
/// account, kept apart from [`AccountState`], which reads neither an
/// exclusion nor a stated end, and reads a verdict with no plan window
/// figure, as an API credit grant's, unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    /// The judged account is leaving
    /// ([`crate::accounts::AccountRow::leaving`]), whatever the provider
    /// reserves; an answer that judged no row reads no leaving word.
    Leaving(&'static str),
    /// The pick admits the account at the trigger.
    Room,
    /// The pick refuses the account at the trigger.
    NoRoom,
    /// Nothing measured the account's room, or no account is named.
    Unmeasured,
    /// The pick could not judge the account.
    Unread,
}

/// A reset just passed can still bind the provider's latest usage reading.
/// Only a subsequent account read with room clears a wait.
pub fn near_binding_reset(stamp: &str, now: u64, bound: u64) -> Option<u64> {
    let reset = crate::clock::epoch_secs(stamp)?;
    (bound > 0 && reset.abs_diff(now) <= bound).then_some(reset)
}

/// A session's own account as the judge read it at the trigger.
pub struct AccountRead {
    pub state: AccountState,
    pub seat: Seat,
    pub headroom: Option<u32>,
    pub account: String,
    pub resets: String,
    pub ended: bool,
    pub reserve_only: bool,
    pub rate_state: String,
    /// The minutes to the wall at the measured rate, counted from the
    /// sample's instant.
    pub projected: Option<u64>,
    /// The listing's status for the account, empty where the judge held
    /// no record of it.
    pub status: String,
}

impl AccountRead {
    /// The account mark this reading reaches: a stated retirement or the
    /// headroom trigger, else a wall the measured rate projects inside the
    /// setting. Retirement uses the headroom mark to leave the account.
    pub fn reached(&self, wall_minutes: u32) -> Option<MarkKind> {
        if self.seat == Seat::Leaving("retired") || self.state == AccountState::AtTrigger {
            return Some(MarkKind::Headroom);
        }
        (wall_minutes > 0
            && self.rate_state == "measured"
            && self
                .projected
                .is_some_and(|projected| projected <= u64::from(wall_minutes)))
        .then_some(MarkKind::Rate)
    }

    pub fn headroom_field(&self) -> String {
        match (self.state, self.headroom) {
            (AccountState::HasRoom | AccountState::AtTrigger, Some(h)) => h.to_string(),
            (AccountState::Unmeasured, _) => "none".to_owned(),
            (AccountState::HasRoom | AccountState::AtTrigger | AccountState::Unreadable, _) => {
                "unreadable".to_owned()
            }
        }
    }
}

fn record_text(record: &Value, key: &str) -> String {
    match record.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_)) | None => {
            String::new()
        }
    }
}

/// A percentage figure as the shell callers read one: a whole number of
/// at most three digits; anything else is unreadable.
fn whole_pct(record: &Value, key: &str) -> Option<u32> {
    let text = record_text(record, key);
    (text.len() <= 3 && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// The caller's own account through the judge's named form at the
/// trigger: the judged record's wall, alias, reset, rate and status, read
/// as the account state the marks dispatch on.
fn read_account(
    judged: &crate::accounts::Judged,
    answer: AccountState,
    seat: Seat,
    at_trigger: bool,
    now: u64,
) -> AccountRead {
    let record = judged.record();
    let headroom = whole_pct(&record, "wall").map(|wall| 100 - wall);
    // A provider rejection decides the mark even when usage has no wall.
    // Other room or trigger answers without a wall lack their figure.
    let state = match (answer, headroom) {
        (AccountState::AtTrigger, None) if judged.row.rejected => AccountState::AtTrigger,
        (AccountState::HasRoom | AccountState::AtTrigger, None) => AccountState::Unreadable,
        (AccountState::Unmeasured, _) if judged.row.usage_read_failed() => AccountState::Unreadable,
        (state, _) => state,
    };
    let projected = (record_text(&record, "usage_rate_state") == "measured")
        .then(|| {
            let age = record.get("usage_age_s")?.as_f64()?;
            let minutes = record.get("projected_wall_minutes")?.as_f64()?;
            let wall_at = now as f64 - age + minutes * 60.0;
            Some(((wall_at - now as f64 + 59.0) / 60.0).floor().max(0.0) as u64)
        })
        .flatten();
    AccountRead {
        state,
        seat: judged
            .row
            .leaving(&crate::accounts::today(now))
            .map_or(seat, Seat::Leaving),
        headroom,
        account: record_text(&record, "alias"),
        resets: record_text(&record, "binding_resets_at"),
        ended: judged.row.plan_ended(),
        reserve_only: at_trigger && crate::accounts::credit_room(&judged.row, 0.0),
        rate_state: record_text(&record, "usage_rate_state"),
        projected,
        status: record_text(&record, "status"),
    }
}

fn unmeasured_account() -> AccountRead {
    AccountRead {
        state: AccountState::Unmeasured,
        seat: Seat::Unmeasured,
        headroom: None,
        account: String::new(),
        resets: String::new(),
        ended: false,
        reserve_only: false,
        rate_state: String::new(),
        projected: None,
        status: String::new(),
    }
}

fn unreadable_account() -> AccountRead {
    AccountRead {
        state: AccountState::Unreadable,
        seat: Seat::Unread,
        ..unmeasured_account()
    }
}

/// The posture a successor of the recorded controller launches under, read
/// from what its harness stated ([`Record::posture`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Posture {
    /// The record's own fields: a Codex, Copilot or Pi controller's, or a
    /// launch no statement since contradicts.
    Stored,
    /// The mode its harness last stated, in the record's words
    /// ([`Harness::reported_posture`]).
    Reported {
        permission: Permission,
        extra_args: Vec<String>,
    },
}

/// Why the recorded controller's permission could not be read: the word
/// [`crate::rows::mode_window`] or the mode map fails with, or, for a
/// controller whose adoption recorded its permission unread, why no row
/// states one yet. A succession refuses on it before it walks or picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionUnread {
    pub cause: &'static str,
}

impl PermissionUnread {
    pub fn refusal(self) -> crate::Error {
        crate::Error::refused("permission-unread", &[("cause", self.cause)])
    }

    /// The refusal as one line, in the form a walk's refusal is logged.
    pub fn line(self) -> String {
        format!("permission-unread cause={}", self.cause)
    }
}

/// The terminal the controller record names. A tmux server start may be
/// absent on older records. A Herdr binding carries both exact processes.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordHost {
    Tmux {
        server: u64,
        server_start: Option<u64>,
        pane: String,
        window: String,
    },
    Herdr(crate::host::HerdrController),
}

impl RecordHost {
    pub fn predecessor_name(&self) -> String {
        match self {
            Self::Tmux { pane, .. } => pane.clone(),
            Self::Herdr(binding) => herdr_name(binding),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub host: RecordHost,
    pub generation: Option<u64>,
    pub session_id: Option<String>,
    pub harness: Option<Harness>,
    pub identity: Option<Identity>,
    pub session_rows: Option<PathBuf>,
    pub exit_status: Option<String>,
    pub account: Option<String>,
    pub pending: Option<Pending>,
    pub raw: serde_json::Map<String, Value>,
}

/// A member's number, a numeric string read as one.
pub fn number(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// A member's text, a number spelled as one.
pub fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// A member's permission posture; `None` where it names none a launch reads.
pub fn permission(value: Option<&Value>) -> Option<Permission> {
    value.and_then(|p| serde_json::from_value(p.clone()).ok())
}

impl Record {
    /// The record as the controller member holds it; `None` where it names
    /// no server or pane.
    pub fn read(overseer: Option<&Overseer>) -> Option<Record> {
        let overseer = overseer?;
        let raw = &overseer.extra;
        let (host, identity) = match overseer.herdr().ok()? {
            Some(binding) => {
                let identity = binding.foreground.clone();
                (RecordHost::Herdr(binding), Some(identity))
            }
            None => {
                let pid = number(raw.get("harness_pid")).and_then(|p| u32::try_from(p).ok());
                let start = text(raw.get("harness_start"));
                let identity = pid.zip(start).map(|(pid, start)| Identity { pid, start });
                let host = RecordHost::Tmux {
                    server: number(raw.get("server"))?,
                    server_start: number(raw.get("server_start")),
                    pane: text(raw.get("pane"))?,
                    window: text(raw.get("window")).unwrap_or_default(),
                };
                (host, identity)
            }
        };
        Some(Record {
            host,
            generation: overseer.generation,
            session_id: overseer.session_id.clone(),
            harness: text(raw.get("harness")).as_deref().and_then(Harness::parse),
            identity,
            session_rows: text(raw.get("session_rows")).map(PathBuf::from),
            exit_status: raw
                .get("exit")
                .and_then(|e| e.get("status"))
                .and_then(|s| text(Some(s))),
            account: text(raw.get("account")),
            pending: overseer.pending.clone(),
            raw: raw.clone(),
        })
    }

    pub fn terminal_key(&self) -> String {
        match &self.host {
            RecordHost::Tmux { server, pane, .. } => format!("{server} {pane}"),
            RecordHost::Herdr(binding) => herdr_name(binding),
        }
    }

    pub fn predecessor_name(&self) -> String {
        self.host.predecessor_name()
    }

    pub(super) fn expected_predecessor(&self, requested: &str) -> crate::Result<OverseerExpected> {
        let mut expected = self.expected();
        match &self.host {
            RecordHost::Tmux { .. } => expected.pane = json!(requested),
            RecordHost::Herdr(binding) if herdr_name(binding) != requested => {
                return Err(crate::Error::refused("hc-predecessor-mismatch", &[]));
            }
            RecordHost::Herdr(_) => {}
        }
        Ok(expected)
    }

    /// The successor a dead session's recovery replays: the pending the
    /// fleet last chose where it launches under `posture`, else this
    /// record's own launch fields, a fresh session in the same place on the
    /// home its launch prepares, its own root kept where its account is not
    /// its home. The dead session's handoff is what its successor reads, so
    /// no held successor resumes the dead session.
    pub fn held_successor(&self, posture: &Posture) -> Option<Pending> {
        if let Some(pending) = &self.pending
            && self.holds(pending, posture)
        {
            return Some(pending.clone());
        }
        self.own_successor(posture)
    }

    /// Whether [`Record::held_successor`] answers a successor, whatever the
    /// posture.
    pub fn names_successor(&self) -> bool {
        self.pending.is_some() || self.harness.is_some()
    }

    /// Whether the held `pending` launches under `posture`: a same-harness
    /// one in its words too. A pending chosen before the harness stated
    /// another mode yields to the record's own successor.
    fn holds(&self, pending: &Pending, posture: &Posture) -> bool {
        match posture {
            Posture::Stored => true,
            Posture::Reported {
                permission,
                extra_args,
            } => {
                let same = self
                    .harness
                    .is_some_and(|h| pending.harness.as_deref() == Some(h.name()));
                pending.permission == Some(*permission)
                    && (!same || pending.extra_args == *extra_args)
            }
        }
    }

    /// The permission the recorded controller runs under now: what its
    /// Claude harness last stated in the rows of its current window
    /// ([`crate::rows::mode_window`]) on its record's conversation, mapped
    /// onto the record's words. Where no row of that window states a mode,
    /// and the window is the launch's own first start or no window is
    /// recorded at all, as for a launch whose harness writes no rows, the
    /// stored posture stands unless relevant tmux rows have an unknown
    /// writer. An adoption records no posture it did not read
    /// (`permission_unread`), so its controller reads unread until
    /// a row states a mode. A Codex, Copilot or Pi controller keeps its
    /// stored posture: Codex documents no launch word for a stated mode, and
    /// the others' hooks state none.
    pub fn posture(&self) -> Result<Posture, PermissionUnread> {
        let harness = match self.harness {
            Some(harness @ Harness::Claude) => harness,
            Some(Harness::Codex | Harness::Copilot | Harness::Pi) | None => {
                return Ok(Posture::Stored);
            }
        };
        let id = self.session_id.as_deref().filter(|id| !id.is_empty());
        let window = self.rows_file().and_then(|file| {
            let writer = match &self.host {
                RecordHost::Tmux { .. } => crate::rows::RowWriter::Tmux(self.identity.as_ref()),
                RecordHost::Herdr(_) => crate::rows::RowWriter::Herdr,
            };
            crate::rows::mode_window(&file, harness.name(), id, writer)
        });
        let unrecorded = match window {
            Ok(crate::rows::ModeWindow {
                mode: crate::rows::WindowMode::Reported(mode),
                ..
            }) => {
                let stored = Caller::of(self, Posture::Stored);
                let (permission, extra_args) = harness
                    .reported_posture(&mode, &stored.extra_args)
                    .map_err(|cause| PermissionUnread { cause })?;
                return Ok(Posture::Reported {
                    permission,
                    extra_args,
                });
            }
            Ok(crate::rows::ModeWindow {
                mode: crate::rows::WindowMode::Launched,
                ..
            }) => "mode-unreported",
            Err(cause @ "rows-unrecorded") => cause,
            Err(cause) => return Err(PermissionUnread { cause }),
        };
        match self.raw.get(PERMISSION_UNREAD) {
            None => Ok(Posture::Stored),
            Some(_) => Err(PermissionUnread { cause: unrecorded }),
        }
    }

    /// The rows file the record's harness writes: the one it names, as a
    /// registration, an adoption and a Herdr successor's confirmation
    /// record it, else, for a tmux successor kendex launched, whose
    /// confirmation records none, the one the hook keeps for its pane in
    /// the overseer mailbox of its directory's checkout, as its launch
    /// reads its start row (`effect::start_record`).
    fn rows_file(&self) -> Result<PathBuf, &'static str> {
        if let Some(file) = &self.session_rows {
            return Ok(file.clone());
        }
        let (RecordHost::Tmux { server, pane, .. }, Some(cwd)) =
            (&self.host, text(self.raw.get("cwd")))
        else {
            return Err("rows-unrecorded");
        };
        let server = u32::try_from(*server).map_err(|_| "rows-unrecorded")?;
        Ok(crate::rows::session_file(
            &crate::rows::overseer_dir(Path::new(&cwd))?,
            server,
            pane,
        ))
    }

    /// This record's own launch fields as a fresh session's: the same
    /// harness, account, model, effort, directory and handoff, on the home
    /// its launch prepares, under `posture`.
    pub fn own_successor(&self, posture: &Posture) -> Option<Pending> {
        let caller = Caller::of(self, posture.clone());
        let harness = caller.harness?;
        Some(Pending {
            harness: Some(harness.name().to_owned()),
            account: caller.account,
            home: caller
                .home
                .filter(|_| harness.account_var(caller.model.as_deref()) != harness.home_var()),
            home_implicit: false,
            model: caller.model,
            effort: caller.effort,
            cwd: caller.cwd,
            class: text(self.raw.get("class")),
            resume: None,
            resume_file: None,
            permission: caller.permission,
            extra_args: caller.extra_args,
            handoff: caller.handoff,
            extra: serde_json::Map::new(),
        })
    }

    /// The compare-and-swap set the request carries: the record as read.
    pub fn expected(&self) -> OverseerExpected {
        let get = |key: &str| self.raw.get(key).cloned().unwrap_or(Value::Null);
        OverseerExpected {
            herdr: get(super::HERDR_BINDING),
            runtime: if matches!(self.host, RecordHost::Herdr(_)) {
                get("runtime")
            } else {
                Value::Null
            },
            server: get("server"),
            server_start: get("server_start"),
            pane: get("pane"),
            // The typed fields of the record are not in `raw`.
            generation: self.generation.map_or(Value::Null, Value::from),
            launch_line: get("launch_line"),
            cwd: get("cwd"),
            session_id: if matches!(self.host, RecordHost::Herdr(_)) {
                self.session_id.clone()
            } else {
                None
            },
            pending: self
                .pending
                .as_ref()
                .and_then(|p| serde_json::to_value(p).ok())
                .unwrap_or(Value::Null),
        }
    }
}

/// The record's key for the cause its adoption could not read its
/// controller's permission by.
pub const PERMISSION_UNREAD: &str = "permission_unread";

fn herdr_name(binding: &crate::host::HerdrController) -> String {
    binding.terminal.local_name()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{self, AccountRow, Env, FleetFacts, Naming};
    use crate::controller::successor::{self, Choosing};
    use crate::settings::{
        self, AccountSettings, ControllerSettings, Judged, Keys, LaunchSettings,
    };

    #[test]
    fn retirement_reaches_the_account_mark_and_leaves_the_account_in_the_successor_walk() {
        use AccountState::{AtTrigger, HasRoom};
        use MarkKind::Headroom;
        use Seat::{Leaving, Room};

        let now = crate::clock::epoch_secs("2026-12-21T00:00:00Z").unwrap();
        let world = tempfile::tempdir().unwrap();
        let dir = world.path().join("caller");
        std::fs::create_dir(&dir).unwrap();
        let account = dir.to_str().unwrap();
        let path = world.path().join("record.json");
        std::fs::write(
            &path,
            json!({"controller": {"server": 1, "pane": "%3", "harness": "copilot",
                "account": account, "permission": "bypass"}})
            .to_string(),
        )
        .unwrap();
        let caller = Caller {
            harness: Some(Harness::Copilot),
            account: Some(account.to_owned()),
            ..Caller::default()
        };
        for (retire, exclude, status, state, seat, mark) in [
            (
                "caller=2026-12-20",
                "",
                "ok",
                HasRoom,
                Leaving("retired"),
                Some(Headroom),
            ),
            (
                "caller=2026-12-21",
                "",
                "ok",
                HasRoom,
                Leaving("retired"),
                Some(Headroom),
            ),
            (
                "caller=2026-12-21",
                "caller",
                "ok",
                HasRoom,
                Leaving("retired"),
                Some(Headroom),
            ),
            ("caller=2026-12-22", "", "ok", HasRoom, Room, None),
            (
                "caller=2026-12-22",
                "caller",
                "ok",
                HasRoom,
                Leaving("excluded"),
                None,
            ),
            ("", "caller", "ok", HasRoom, Leaving("excluded"), None),
            (
                "",
                "",
                "plan_ended",
                AtTrigger,
                Leaving("plan_ended"),
                Some(Headroom),
            ),
            (
                "caller=2026-12-21",
                "caller",
                "plan_ended",
                AtTrigger,
                Leaving("plan_ended"),
                Some(Headroom),
            ),
        ] {
            let values = settings::layered(
                world.path(),
                &[
                    (settings::ACCOUNT_RETIRE_KEY.into(), retire.into()),
                    (settings::ACCOUNT_EXCLUDE_KEY.into(), exclude.into()),
                    (settings::CONTROLLER_PREFERENCE_KEY.into(), "".into()),
                ],
                false,
                &Keys {
                    read: &[],
                    load: &[],
                },
            )
            .unwrap();
            let accounts = AccountSettings::read(&values);
            let account_settings = accounts.get().unwrap();
            let controller = ControllerSettings::read(&values);
            let launch = LaunchSettings::read(&values);
            let account_state = Judged::of("account-state", Ok(world.path().to_owned()));
            let wall_minutes = Judged::of("wall-minutes", Ok(0));
            let choosing = Choosing {
                accounts: Env {
                    accounts: &accounts,
                    account_state: &account_state,
                    home: None,
                    copilot_home: None,
                    controller_preference: &controller.preference,
                    account_tokens: &controller.account_tokens,
                },
                launch: &launch,
                controller: &controller,
                wall_minutes: &wall_minutes,
                omit_accounts: &[],
            };
            let raw = json!({"alias": "caller", "config_dir": account, "harness": "copilot",
                "status": status, "verdict": "pick", "measured_through": "local",
                "monthly_pct": (status == "ok").then_some(10),
                "headroom_pct": (status == "ok").then_some(90), "binding_bucket": "monthly"});
            let row = AccountRow::parse(&raw, &account_settings).unwrap();
            let mut pick = |req: &PickRequest| {
                accounts::pick(
                    std::slice::from_ref(&row),
                    req,
                    Naming::Judge,
                    &FleetFacts::default(),
                    &account_settings,
                    &controller.account_tokens,
                    now,
                )
            };
            let read = caller.own_account(
                Harness::Copilot,
                &mut pick,
                account_settings.controller_headroom_pct,
                now,
            );
            assert_eq!(read.state, state, "{retire} {exclude} {status}");
            assert_eq!(read.seat, seat, "{retire} {exclude} {status}");
            assert_eq!(read.reached(0), mark, "{retire} {exclude} {status}");
            assert_eq!(
                caller.account_departure(
                    Harness::Copilot,
                    0,
                    account_settings.controller_headroom_pct,
                    &mut pick,
                    now
                ),
                (state, mark)
            );
            // Even a context succession must leave a retiring account. The
            // walk has only the caller's account, so it must choose none.
            let choice = successor::successor(
                &choosing,
                &path,
                Some("%3"),
                Some(MarkKind::Context),
                world.path(),
                None,
                successor::Ground {
                    pick: &mut |req, _| pick(req),
                    walk: &mut |req| {
                        walk::walk(
                            &choosing.accounts,
                            walk::Ground {
                                host: &mut |_, _, _| {
                                    Ok(walk::Hosted::Judge {
                                        host: None,
                                        launch: None,
                                    })
                                },
                                pick: &mut |req, _| pick(req),
                                controller_launch: Some(&launch),
                            },
                            req,
                            now,
                        )
                    },
                },
                now,
            )
            .unwrap();
            assert_eq!(choice["successor"].is_null(), mark.is_some(), "{choice}");
            assert_eq!(
                choice["successor"]["account"],
                json!(mark.is_none().then_some(account)),
                "{retire} {exclude} {status}: {choice}"
            );
        }
    }
}
