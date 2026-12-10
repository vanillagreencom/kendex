//! The wake duty: a lead or lane the mail duty reports unread mail for is
//! read positively idle, by identity and markers, and typed one line,
//! confirmed by a new user turn in that session's own bound file or a
//! hosted prompt row with the sent text's digest; a harness with no confirmable
//! route gets its limit reported. The duty acts only through
//! agent-runtime's `deliver` verb, run by the one runner under the `wake`
//! tag, and records its mark in the watch's own record (`ops::wake`),
//! durably, before it types, so a crash between the mark and the paste
//! never repeats a nudge for the same unread state; a later unread state
//! is a new wake. The record is read at the start of each pass: nothing
//! the fleet record's writers do to a lane or overseer record moves a mark.
//!
//! Lost outcome: a pass that stops after its mark and before the send's
//! answer leaves the mark with no outcome, the line typed whole, in part or
//! not at all. The next pass that meets that mark, for its unread state or
//! its resume, reconciles it once and types nothing for it: a local target's
//! bound file read past the mark's count, a later user turn being the
//! delivery and none `wake-unconfirmed cause=outcome-lost`; a hosted lane's
//! prompt rows are read for the saved digest. A refused Claude resume
//! receipt read keeps the mark open for the next pass.
//!
//! Slot: the mail duty sets a baseline row of kind [`UNREAD_KIND`], its
//! identity the target (an item key, or [`OVERSEER_TARGET`]), its value the
//! unread state it announced (the newest unread envelope's id or index),
//! while the target's box holds mail the target has not read, and clears
//! the row once read. The wake reads that row from its tick's snapshot and
//! keeps its own row for a pending resume's status or cursor refusal.
//!
//! Resume: the lane and controller duties set a row of kind [`RESUME_KIND`]
//! for a passed lane wall (`usage-limit|<identity>|<reset>`), or a failed
//! turn (`<cause>|<key>|pass:<epoch>`) on a reachable session. The identity
//! is the lane's name or [`OVERSEER_TARGET`]. The wake types the resume
//! sentence before the inbox line once per row value: the mark keeps the
//! value typed. A failed turn's row carries the pass's own second, so the
//! wake resumes it once per pass while the failure stands: the overseer's
//! on every pass, a worker's on each pass after the wake delivered the last
//! one. A lane wall's resume
//! waits for the lane's account, read through the close's own account read,
//! to read room and for any standing halt to lift, then is typed past its usage banner (`deliver
//! --account-room`). The overseer's wall is asked as
//! `usage-limit|<key>|<reset>|wall:<epoch>` once the controller duty reads
//! its account with room, and is typed past its banner the same way. A
//! Herdr controller's row ends in `|room:<json>`, the generation, native
//! session and account that reading read room on ([`Room`]); only a target
//! that still holds all three carries that account, so a row bound to
//! another is typed nothing, and every delivery to that target, mail and
//! follow included, is typed past the banner under it. Herdr controller
//! digest confirmation reads the session file without capturing the screen.
//! Tmux confirmation still captures the screen before reading the file.
//!
//! Hosted: a running lane whose host's line reads `launch=ssh`,
//! `pane=local`, `status=verb` runs its harness on that host under the ssh
//! client its window here holds. Its unread mail is typed into that window
//! through `deliver --transport` once the provider's `status` reads the
//! harness running. A running lane whose host's line reads `launch=ssh`,
//! `pane=verb` runs its harness in the provider's own session: its window
//! here is a viewer's, typed nothing, and its line goes through the
//! provider's `send --file` once the watch's judge reads the provider's
//! capture idle. On a `files=verb` host, Claude Code, Codex and Copilot
//! prompt rows past the pre-send complete-line cursor confirm the digest.
//! Pending, unmatched or failed post-send reads are read once on later
//! passes without resending. No evidence gives final `session-hosted`; a
//! failed pre-send cursor read on an inbox wake still sends, final
//! `rows-host-unread`. An unanswered transport paste keeps
//! `paste-unanswered`. A Claude provider stop uses the confirmed launch's
//! root for both reads. A refused status or cursor read leaves the request
//! pending. A retired continuation keeps its own receipt if another wake
//! replaces its mark on the same launch. A wall's resume is local alone.
//!
//! The duty starts no detached process: nothing new charges the lane cap.
//!
//! The owner: an overseer the duty leaves idle
//! with its mail unread, `wake-limit` or `wake-unconfirmed` for the
//! [`OVERSEER_TARGET`], has no reader of the log but itself, so the owner
//! is told through the overseer mailbox's owner channel
//! (`super::owner_alert`): the event on the pass that reads it, the alert
//! on the next, once per unread state, the turn's word kept in the mark
//! beside the outcome. A lane's limit is the overseer's to handle.
//!
//! Follow: an overseer that follows the watch's log is woken by the log's
//! next line however its turn ended, a harness whose background exit starts
//! no turn included. Each pass reads the live claim's waiter through the
//! claim's one judge: a running waiter's start line is recorded
//! (`WakeRecord::follow_start`, what the overseer had consumed) and the
//! follow mark cleared. With no waiter running, a recorded start, a line at
//! or past it in the log, no unread row for the overseer (the mail line
//! wakes it then), no pending succession, no stop and no standing overseer
//! handoff, the idle overseer is typed one line naming the claim's start
//! command, once per mark under [`FOLLOW_TARGET`], confirmed by a new user
//! turn. A confirmed line writes no log line, since that line would stand
//! past the start again; a limit or an unconfirmed paste is said once and
//! the owner told once, as for its mail.

use agent_runtime::controller::Overseer;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::harness::Harness;
use agent_runtime::host;
use agent_runtime::intent::Intent;
use agent_runtime::reading::Reading;
use agent_runtime::stop::{self, Kind};
use serde_json::Value;

use super::claim;
use super::events;
use super::hosted::{self, Capabilities, Files, HostStatus, Launch, PaneKind, Status};
use super::lanes::LaneState;
use super::owner_alert::{self, Word};
use super::{Body, Event, Produced, Runner, Tick, context};
use crate::error::{Error, Result, WatchError};
use crate::mailbox::{DATA_RULE, Mailbox};
pub use crate::ops::wake::OVERSEER_TARGET;
use crate::ops::wake::{
    HerdrWake, OUTCOME_LOST, ProviderWake, ROWS_CURSOR_UNREAD, WakeMark, WakeOutcome, WakeRecord,
    WakeTarget,
};
use crate::schedule::Duty;
use crate::settings::Settings;
use crate::state::{self, FleetState, Lane, LaneStatus, Record};
use agent_runtime::effects::overseer_socket;

/// The baseline row kind the mail duty signals unread mail with.
pub const UNREAD_KIND: &str = "unread";
/// The baseline row kind the lane and controller duties ask a resume with.
pub const RESUME_KIND: &str = "resume";
pub(super) const RESTACK_CAUSE: &str = "restack";
const RESUME_READ_ROW: &str = "resume-read-unavailable";
/// The resume row's cause for a session at a usage wall: typed past the
/// banner once its account reads room.
pub const WALL_CAUSE: &str = "usage-limit";
/// The separator of a Herdr wall resume's room binding, last in its row.
const ROOM_FIELD: &str = "|room:";

/// The controller binding and account the room reading belongs to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Room {
    pub target: HerdrWake,
    pub account: String,
}

impl Room {
    pub(super) fn of(overseer: &Overseer, target: HerdrWake) -> Option<Self> {
        let account = overseer.extra.get("account")?.as_str()?;
        (!account.is_empty()).then(|| Self {
            target,
            account: account.to_owned(),
        })
    }
}

pub(super) fn herdr_wake(
    overseer: &Overseer,
    binding: agent_runtime::host::HerdrController,
) -> Option<HerdrWake> {
    Some(HerdrWake {
        binding,
        generation: overseer.generation?,
        lookup: overseer.native_lookup()?,
    })
}

/// The overseer's wall resume row under the terminal `key`
/// (`usage-limit|<key>|<reset>|wall:<walled_at>`), with `room` appended
/// for a Herdr controller.
pub fn wall_resume_row(key: &str, reset: &str, walled_at: &str, room: Option<&Room>) -> String {
    let row = format!("{WALL_CAUSE}|{key}|{reset}|wall:{walled_at}");
    match room.and_then(|room| serde_json::to_string(room).ok()) {
        Some(room) => format!("{row}{ROOM_FIELD}{room}"),
        None => row,
    }
}

/// The room a wall resume row binds; none for a row without one. The key
/// before it is a terminal name, which never holds the separator, so the
/// first separator opens the binding whatever its account holds.
pub fn wall_room(row: &str) -> Option<Room> {
    let (_, room) = row.split_once(ROOM_FIELD)?;
    serde_json::from_str(room).ok()
}

pub(super) fn wall_announced_at(row: &str) -> Option<u64> {
    let (request, _) = row.split_once(ROOM_FIELD)?;
    request.rsplit_once("|wall:")?.1.parse().ok()
}

pub(super) fn bound_wall_room(row: &str, current: Option<&Room>) -> bool {
    current.is_some_and(|room| {
        resume_cause(row, &room.target.binding.terminal.local_name()) == Some(WALL_CAUSE)
            && wall_room(row).as_ref() == Some(room)
    })
}

pub(super) fn restack_key(item: &str) -> String {
    format!("{RESTACK_CAUSE}:{item}")
}

pub(super) fn restack_item(key: &str) -> Option<&str> {
    key.strip_prefix(RESTACK_CAUSE)?.strip_prefix(':')
}

fn receipt_key(target: &str, cause: Option<&str>) -> String {
    match cause {
        Some(RESTACK_CAUSE) => restack_key(target),
        _ => target.to_owned(),
    }
}

const RETIRED_RESUME: &str = "retired-resume:";

struct RetiredReceipt<'a> {
    item: &'a str,
    row: &'a str,
    through: Option<u64>,
}

impl<'a> RetiredReceipt<'a> {
    fn for_row(item: &'a str, row: &'a str) -> Self {
        Self {
            item,
            row,
            through: None,
        }
    }

    fn from_key(key: &'a str) -> Option<Self> {
        let (item, rest) = key.strip_prefix(RETIRED_RESUME)?.split_once(':')?;
        let (through, row) = rest.split_once(':')?;
        let through = if through.is_empty() {
            None
        } else {
            Some(through.parse().ok()?)
        };
        Some(Self { item, row, through })
    }

    fn key(&self) -> String {
        let through = self
            .through
            .map(|position| position.to_string())
            .unwrap_or_default();
        format!("{RETIRED_RESUME}{}:{through}:{}", self.item, self.row)
    }
}

/// The cause of the resume row `row` where its key opens with the session
/// key `session` (`<cause>|<session>|…`), the one reading of whose session
/// a row asks for.
pub(super) fn resume_cause<'r>(row: &'r str, session: &str) -> Option<&'r str> {
    let (cause, key) = row.split_once('|')?;
    key.strip_prefix(session)?.starts_with('|').then_some(cause)
}

/// Whether a turn that ended on `cause` can spend a continuation: a
/// provider stop as agent-runtime names it, from a row word or a
/// pane-classified API error, or a reading lane's output limit.
pub(super) fn can_continue(harness: Harness, cause: &str, reading: bool) -> bool {
    stop::of_cause(harness, cause) == Some(Kind::Provider) || (reading && cause == "length")
}

/// Whether the wake resumes a session for a `resume` row's value: a row an
/// earlier watch wrote under a cause it no longer resumes (`told|<key>`)
/// asks nothing.
pub(super) fn asks_resume(row: &str) -> bool {
    Resume::of("", row).is_some()
}

/// The watch's wake record, beside the fleet state: it shares the runner's
/// own records' stem, which the retention duty never judges.
pub const WAKE_FILE: &str = "oversee-watch.wake.json";
/// What the verb may take past its own bound to read the pane and answer.
const ANSWER_MARGIN: Duration = Duration::from_secs(15);
/// Each read fetches the whole file through an ssh broker. One second
/// between calls keeps one wake from making sixty requests in fifteen seconds.
const HOST_ROWS_POLL: Duration = Duration::from_secs(1);
/// The owner alert's notice file under the state directory.
const ALERT_FILE: &str = "overseer-wake-unread.txt";
/// The follow wake's target word: its mark's key and its lines' target.
pub const FOLLOW_TARGET: &str = "overseer-follow";
/// The follow wake's owner notice file under the state directory.
const FOLLOW_ALERT_FILE: &str = "overseer-wake-follow.txt";
/// The limit an API error's resume refused before typing stands under: its
/// idle line is told instead, and the mark has an outcome, so no later pass
/// reconciles it as a lost send.
const RESUME_REFUSED: &str = "resume-refused";

/// The wake record's path for the fleet state at `fleet`.
pub fn record_path(fleet: &Path) -> PathBuf {
    fleet.parent().unwrap_or(Path::new(".")).join(WAKE_FILE)
}

/// The one line typed, which runs the target's inbox read. Only the
/// overseer's own box takes a data notice, so only its line says the data
/// rule.
fn line_for(target: &str) -> String {
    if target == OVERSEER_TARGET {
        return format!(
            "Run .agents/skills/mailbox/scripts/lane-mail inbox --item {target}. {DATA_RULE} Act on every other envelope it prints, answers and directives alike, as its text directs."
        );
    }
    format!(
        "Run .agents/skills/mailbox/scripts/lane-mail inbox --item {target} and act on every envelope it prints, answers and directives alike, as its text directs."
    )
}

fn line_digest(line: &str) -> u32 {
    agent_runtime::session::text_digest(line)
}

/// The follow wake's line: `start` is the claim's start command, its
/// `[RUN_DIR]` and `[NEXT_LINE]` the session's own to fill.
fn follow_line(start: &str) -> String {
    format!(
        "The fleet watch log has lines past your last follow and no follow runs: handle each numbered line from your next unhandled line, then re-arm with {start}"
    )
}

/// A resume the lanes duty asked for the lane `lane`: its row's value,
/// which the mark keeps once typed, and the cause the row names.
struct Resume {
    lane: String,
    row: String,
    cause: String,
    /// How the session's last turn ended, as the sentence says it.
    ended: &'static str,
    /// Whether the turn ended at a wall: its pane stands at a usage banner
    /// only the account's reading with room judges past.
    wall: bool,
    /// A posted reading takes the normal idle report into verification.
    reading_has_result: bool,
}

impl Resume {
    /// The resume a row's value asks for; none for a cause the wake does
    /// not resume.
    fn of(lane: &str, row: &str) -> Option<Resume> {
        let (cause, _) = row.split_once('|')?;
        let ended = match cause {
            WALL_CAUSE => "its account's usage limit, which has since reset",
            RESTACK_CAUSE => "an open guarded restack",
            "length" => "the output limit",
            stop::API_ERROR => "an API error",
            cause
                if Harness::ALL
                    .iter()
                    .any(|harness| stop::of_cause(*harness, cause) == Some(Kind::Provider)) =>
            {
                "a provider error"
            }
            _ => return None,
        };
        Some(Resume {
            lane: lane.to_owned(),
            row: row.to_owned(),
            cause: cause.to_owned(),
            ended,
            wall: cause == WALL_CAUSE,
            reading_has_result: false,
        })
    }

    /// The line typed for `target`: the resume sentence, then the inbox
    /// line, so the resumed turn reads the mail that waited too.
    fn line(&self, target: &str) -> String {
        if self.cause == RESTACK_CAUSE {
            let head = self.row.strip_prefix("restack|").expect("restack row");
            return format!(
                "Continue the orch landing for {target} at restacked head {head}. Resume the guarded restack workflow from this head through validation and publication."
            );
        }
        if super::verifying::is_reading_lane(target) {
            return format!(
                "Continue the post-merge check for {target} using your original brief and box. Your last turn ended on {}. {}",
                self.ended,
                line_for(target)
            );
        }
        format!(
            "Resume the orch workflow for {target} from where this session stopped: your last turn ended on {}. {}",
            self.ended,
            line_for(target)
        )
    }

    fn rows_root(&self, lane: &Lane) -> RowsRoot {
        if lane.mail_host().is_some()
            && lane
                .harness
                .as_deref()
                .and_then(Harness::parse)
                .is_some_and(|harness| {
                    harness == Harness::Claude
                        && stop::of_cause(harness, &self.cause) == Some(Kind::Provider)
                })
        {
            RowsRoot::Confirmed
        } else {
            RowsRoot::Recorded
        }
    }
}

/// Whether the wake types into `lane`, whose host declares `caps`, at all;
/// the lanes duty asks an API error's resume for such a lane alone.
pub fn reaches(lane: &Lane, caps: Option<Capabilities>) -> bool {
    // The socket only names where a paste would go.
    target_of(lane, &Ok(LaneSocket::default()), || caps).is_some()
}

/// Whether the wake resumes `lane` at a passed wall: a lane it types into,
/// spending an account the wall's account reading measures. The lanes duty
/// asks a wall's resume for such a lane alone.
pub fn resumable(lane: &Lane) -> bool {
    lane_target(lane, &Ok(LaneSocket::default()))
        .is_some_and(|target| crate::effects::room_measured(lane, Some(target.harness)).is_some())
}

/// The outcome that left the target's mail unread, as the log said it;
/// none for a delivery or a mark with no outcome yet.
fn unwoken(target: &str, outcome: Option<&WakeOutcome>) -> Option<Event> {
    match outcome? {
        WakeOutcome::Delivered { .. } => None,
        WakeOutcome::Unconfirmed { cause } => Some(Event::WakeUnconfirmed {
            target: target.to_owned(),
            cause: cause.clone(),
            resume: None,
        }),
        WakeOutcome::Limit { harness, cause } => Some(Event::WakeLimit {
            target: target.to_owned(),
            harness: harness.clone(),
            cause: cause.clone(),
            resume: None,
        }),
    }
}

/// Where the owner's turn stands once `mark`'s outcome is on the log: told
/// for the overseer left unwoken, for its mail or its follow, where no turn
/// stands yet (an alerted state is never alerted again, whatever its later
/// outcome); nothing for a delivery or a lane, whose limit the overseer
/// handles (`lane-reach.md` § Mail the wake cannot deliver).
fn owner_word(target: &str, mark: &WakeMark) -> Option<Word> {
    if !matches!(target, OVERSEER_TARGET | FOLLOW_TARGET)
        || unwoken(target, mark.outcome.as_ref()).is_none()
    {
        return None;
    }
    mark.owner.or(Some(Word::Told))
}

/// The line a confirmed delivery to `target` writes: none for the follow
/// wake, whose own line would stand past the start it woke the session for.
fn delivered(target: &str, resume: Option<String>) -> Option<Event> {
    (target != FOLLOW_TARGET).then(|| Event::WakeDelivered {
        target: target.to_owned(),
        resume,
    })
}

/// The owner's alert for an overseer left idle with its mail unread, in
/// the shape of `context::alert_text`: what stands unread, why no wake
/// reached it, what the owner can do.
fn alert_text(place: &str, unread: &str, said: &Event) -> String {
    let why = said.render();
    let why = why.strip_prefix("EVENT ").unwrap_or(&why);
    let line = line_for(OVERSEER_TARGET);
    format!(
        "{why}: the overseer in {place} is idle with mail past its read cursor that has no recorded reply, newest unread={unread}, and the watch could not wake it, so nothing acts on that mail until a turn runs there. Type one line into {place}, such as: {line} The remedy for this line is under idle-unread in the orch skill's references/oversee-events.md.\n"
    )
}

/// The owner's alert for an overseer left idle with watch lines past its
/// last follow and no follow running.
fn follow_alert_text(place: &str, said: &Event) -> String {
    let why = said.render();
    let why = why.strip_prefix("EVENT ").unwrap_or(&why);
    format!(
        "{why}: the overseer in {place} is idle, the fleet watch log has lines past its last follow and no follow runs, and the watch could not wake it, so nothing acts on those lines until a turn runs there. Type one line into {place} that asks it to handle each numbered line of the fleet watch log from its next unhandled line and re-arm its follow. The remedy for this line is under wake-limit in the orch skill's references/oversee-events.md.\n"
    )
}

/// A target's recorded facts, as `deliver` takes them: the pane by its
/// exact key on its server, the harness and the identity holding the pane,
/// and the home, directory and id its session file is found by; and how
/// its line reaches it.
struct Target {
    name: String,
    harness: Harness,
    key: WakeTarget,
    /// The tmux socket its pane is on, or the refusal key of a lane's own
    /// server that could not be resolved; none for a Herdr binding.
    socket: Option<std::result::Result<PathBuf, &'static str>>,
    identity: Option<(u64, String)>,
    home: Option<PathBuf>,
    cwd: PathBuf,
    session_id: Option<String>,
    route: Route,
    prompt_rows: Option<std::result::Result<Capabilities, String>>,
    rows_root: RowsRoot,
    /// Every delivery carries the account guard of this bound request.
    room: Option<RoomRequest>,
}

struct RoomRequest {
    row: String,
    account: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowsRoot {
    Recorded,
    Confirmed,
}

impl Target {
    fn stands_for(&self, mark: &WakeMark, unread: &str) -> bool {
        match &self.key {
            WakeTarget::Tmux { pane, server, .. } => mark.stands_for(unread, pane, *server),
            WakeTarget::Herdr { .. } | WakeTarget::Provider { .. } => {
                mark.unread == unread && self.key == mark.target
            }
        }
    }

    /// The refusal of the lane's own server, where the route types into or
    /// reads the pane here. A provider-held session's line goes through its
    /// provider, so it never needs that server.
    fn unreached(&self) -> Option<&'static str> {
        match (&self.route, &self.socket) {
            (Route::Pane | Route::Transport { .. }, Some(Err(cause))) => Some(cause),
            (Route::Send { .. }, _) | (_, None | Some(Ok(_))) => None,
        }
    }

    fn address(&self) -> (&'static str, &str) {
        match &self.key {
            WakeTarget::Tmux { pane, .. } => ("pane", pane),
            WakeTarget::Herdr { herdr } => ("terminal", herdr.binding.terminal.address.as_str()),
            WakeTarget::Provider { provider } => ("lane", provider.item.as_str()),
        }
    }

    /// The same resolved lane and root policy own cursor and receipt reads.
    fn session_rows(&self, scripts: &Path) -> Option<hosted::Answer<hosted::SessionRows>> {
        let caps = self.prompt_rows.as_ref()?;
        let lane = match &self.route {
            Route::Transport { lane, .. } | Route::Send { lane, .. } => lane,
            Route::Pane => return None,
        };
        let caps = match caps {
            Ok(caps) => *caps,
            Err(cause) => {
                return Some(hosted::session_rows_unreadable(
                    hosted::host_of(lane),
                    &lane.item,
                    cause,
                ));
            }
        };
        Some(match self.rows_root {
            RowsRoot::Recorded => hosted::session_rows(scripts, lane, caps),
            RowsRoot::Confirmed => hosted::confirmed_session_rows(scripts, lane, caps),
        })
    }
}

/// How a target's line reaches it.
enum Route {
    /// Typed into its pane here, where its harness runs.
    Pane,
    /// Typed into its pane here, whose ssh client runs the harness on
    /// `host` (`deliver --transport`).
    Transport { host: String, lane: Box<Lane> },
    /// Sent through `host`'s own `send`, the provider holding the harness's
    /// session, keyed by the lane's host, item and launch attempt: a pane
    /// here, where one stands, is a viewer's window, and nothing is typed
    /// into it. `lane` is the record the watch's judge reads the harness by.
    Send { host: String, lane: Box<Lane> },
}

fn u64_of(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// A lane as a target: its launch pane on the fleet server, its recorded
/// harness identity, and its session under the account home, else the
/// harness's default home (as `effects::launch` reads them). Pi uses its
/// recorded launch home because its account can be a provider seat.
/// A lane with no harness, pane, server or
/// directory is nobody to type into. Nor is a lane whose record names
/// another host: its session runs there, the pane here holds the client,
/// and no file here confirms its turn; [`hosted_target`] names such a lane
/// for the unread wake alone. Nor is a lane that is not running: it is
/// relaunched, never woken, and the mail duty's unread row for it stands
/// until that duty's next turn.
fn lane_target(lane: &Lane, socket: &LaneReach) -> Option<Target> {
    if lane.host.as_deref().is_some_and(|h| h != "local") {
        return None;
    }
    window_target(lane, socket)
}

/// A hosted lane as a target: a running lane whose host's line reads
/// `launch=ssh`, and either `pane=local` with `status=verb`, its window here
/// holding the ssh client its harness runs under on the host, or
/// `pane=verb`, the provider holding the harness's session, which needs no
/// window here. It names no identity, home or session: the pane's
/// foreground is the client or a viewer, and the session's file is on the
/// host.
fn hosted_target(lane: &Lane, caps: Capabilities, socket: &LaneReach) -> Option<Target> {
    if caps.launch != Some(Launch::Ssh) {
        return None;
    }
    let host = hosted::host_of(lane).to_owned();
    let target = match caps.pane {
        PaneKind::Local if caps.status == Status::Verb => Target {
            route: Route::Transport {
                host,
                lane: Box::new(lane.clone()),
            },
            ..window_target(lane, socket)?
        },
        PaneKind::Local => return None,
        PaneKind::Verb => Target {
            route: Route::Send {
                host,
                lane: Box::new(lane.clone()),
            },
            ..running_target(
                lane,
                WakeTarget::Provider {
                    provider: provider_wake(lane),
                },
                socket,
            )?
        },
    };
    Some(Target {
        identity: None,
        home: None,
        session_id: None,
        prompt_rows: (caps.files == Files::Verb && target.harness != Harness::Pi)
            .then_some(Ok(caps)),
        ..target
    })
}

/// A provider-held lane's key as its record stands.
fn provider_wake(lane: &Lane) -> ProviderWake {
    ProviderWake {
        host: hosted::host_of(lane).to_owned(),
        item: lane.item.clone(),
        attempt: lane.launch_attempt().map(str::to_owned),
    }
}

/// A lane as the wake's target: its window here, else a hosted lane's under
/// the line `line` gives, asked only where no local window answers.
fn target_of(
    lane: &Lane,
    socket: &LaneReach,
    line: impl FnOnce() -> Option<Capabilities>,
) -> Option<Target> {
    lane_target(lane, socket).or_else(|| hosted_target(lane, line()?, socket))
}

type RootReads<'a> = BTreeMap<&'a str, std::result::Result<Cow<'a, Lane>, String>>;

#[derive(Clone, Default)]
struct LaneSocket {
    path: PathBuf,
    start: Option<u64>,
}

/// A lane's own server as [`Wake::lane_socket`] resolved it, or the key it
/// refused with. Only a route that uses the pane here refuses on it
/// ([`Target::unreached`]).
type LaneReach = std::result::Result<LaneSocket, &'static str>;

fn wake_target<'a>(
    scripts: &Path,
    lane: &'a Lane,
    intents: &[Intent],
    rows_root: RowsRoot,
    socket: &LaneReach,
    caps: Option<Capabilities>,
    roots: &mut RootReads<'a>,
) -> Option<Target> {
    if rows_root == RowsRoot::Recorded {
        if let Some(target) = lane_target(lane, socket) {
            return Some(target);
        }
        if !hosted::needs_mail_root(lane) {
            return hosted_target(lane, caps?, socket);
        }
    }
    let caps = caps?;
    let rooted = roots
        .entry(&lane.item)
        .or_insert_with(|| hosted::with_session_root(scripts, lane, intents, caps));
    let mut target = hosted_target(rooted.as_deref().unwrap_or(lane), caps, socket)?;
    if let Err(cause) = rooted
        && target.prompt_rows.is_some()
    {
        target.prompt_rows = Some(Err(cause.clone()));
    }
    target.rows_root = rows_root;
    Some(target)
}

/// The line `lane`'s host declares, read once per pass into `lines`; none
/// for a local lane or a line that could not be read.
fn host_line(
    lines: &mut BTreeMap<String, std::result::Result<Capabilities, String>>,
    scripts: &Path,
    lane: &Lane,
) -> Option<Capabilities> {
    let host = hosted::host_of(lane);
    if host == crate::provider::LOCAL {
        return None;
    }
    lines
        .entry(host.to_owned())
        .or_insert_with(|| hosted::capabilities(scripts, host))
        .as_ref()
        .ok()
        .copied()
}

/// Whether `lane`'s standing mark is the one for `unread` on the key its
/// record names: a provider-held lane's host, item and attempt, else its
/// recorded window.
fn marked(record: &WakeRecord, lane: &Lane, unread: &str) -> bool {
    let Some(mark) = record.get(&lane.item) else {
        return false;
    };
    match &mark.target {
        WakeTarget::Provider { provider } => {
            mark.unread == unread && *provider == provider_wake(lane)
        }
        WakeTarget::Tmux { .. } | WakeTarget::Herdr { .. } => {
            lane.launch.as_ref().is_some_and(|launch| {
                matches!(
                    (launch.pane.as_deref(), launch.server),
                    (Some(pane), Some(server)) if mark.stands_for(unread, pane, server)
                )
            })
        }
    }
}

fn hosted_open(mark: &WakeMark) -> bool {
    mark.turns_before != ROWS_CURSOR_UNREAD
        && match &mark.outcome {
            None => true,
            Some(WakeOutcome::Unconfirmed { cause }) => {
                matches!(
                    cause.as_str(),
                    "turn-pending" | "turn-unmatched" | "rows-host-unread"
                ) || hosted_rows_refused(cause)
            }
            Some(WakeOutcome::Delivered { .. } | WakeOutcome::Limit { .. }) => false,
        }
}

fn resume_receipt(item: &str, mark: &WakeMark) -> Option<Resume> {
    if !hosted_open(mark) {
        return None;
    }
    let resume = Resume::of(item, mark.resume.as_deref()?)?;
    // The inbox mark also carries the last request. The digest identifies
    // whether this mark was recorded before typing the continuation itself.
    (mark.line_digest == line_digest(&resume.line(item))).then_some(resume)
}

fn herdr_resume_attempt(target: &Target, resume: &Resume, mark: &WakeMark) -> bool {
    mark.target == target.key
        && mark.resume.as_deref() == Some(resume.row.as_str())
        && mark.line_digest == line_digest(&resume.line(&target.name))
}

/// Move a replaced continuation's receipt into the same durable write as
/// the new mark. A Herdr wall keeps even a settled attempt while its bound
/// request stands, so a mail wake cannot make the wake type it again.
fn retain_receipt(
    record: &mut WakeRecord,
    target: &Target,
    standing: Option<&WakeMark>,
) -> Option<String> {
    let mark = standing?;
    let item = &target.name;
    let resume = match &target.route {
        Route::Pane => {
            let resume = Resume::of(item, &target.room.as_ref()?.row)?;
            herdr_resume_attempt(target, &resume, mark).then_some(resume)?
        }
        Route::Transport { lane, .. } | Route::Send { lane, .. } => {
            let resume = resume_receipt(item, mark)?;
            (resume.rows_root(lane) == RowsRoot::Confirmed && mark.target == target.key)
                .then_some(resume)?
        }
    };
    let key = RetiredReceipt::for_row(item, &resume.row).key();
    if record.get(&key).is_some() {
        return None;
    }
    record.set(&key, mark.clone());
    Some(key)
}

/// A later send with the same digest makes rows after its cursor ambiguous
/// for the earlier send. Keep the first such boundary with each receipt.
fn bound_retired_receipts(
    record: &mut WakeRecord,
    item: &str,
    sending: &WakeMark,
) -> Vec<(String, String)> {
    let moved: Vec<_> = record
        .marks
        .iter()
        .filter_map(|(key, mark)| {
            let mut retired = RetiredReceipt::from_key(key)?;
            if retired.item != item
                || retired.through.is_some()
                || mark.line_digest != sending.line_digest
                || mark.target != sending.target
            {
                return None;
            }
            retired.through = Some(sending.turns_before);
            Some((key.clone(), retired.key()))
        })
        .collect();
    for (before, after) in &moved {
        move_receipt(record, before, after);
    }
    moved
}

fn move_receipt(record: &mut WakeRecord, before: &str, after: &str) {
    if let Some(mark) = record.marks.remove(before) {
        record.set(after, mark);
    }
}

fn hosted_rows_refused(cause: &str) -> bool {
    cause.split_ascii_whitespace().next() == Some(hosted::SESSION_ROWS_READ_FAILED)
}

/// A running lane's recorded window as a target, wherever its harness runs,
/// on the server `socket` names; a launch with no recorded server start
/// takes the start the socket was resolved with.
fn window_target(lane: &Lane, socket: &LaneReach) -> Option<Target> {
    let launch = lane.launch.as_ref()?;
    let identity = match (launch.pid, &launch.start) {
        (Some(pid), Some(start)) => Some((pid, start.clone())),
        (None, _) | (Some(_), None) => None,
    };
    let key = WakeTarget::Tmux {
        pane: launch.pane.clone()?,
        server: launch.server?,
        server_start: launch
            .server_start
            .or(socket.as_ref().ok().and_then(|socket| socket.start)),
    };
    Some(Target {
        identity,
        ..running_target(lane, key, socket)?
    })
}

/// A running lane as a target under `key`, with its recorded harness, its
/// session under the account home, else the harness's default home (as
/// `effects::launch` reads them), and its directory; Pi uses its recorded
/// launch home because its account can be a provider seat. A lane that is
/// not running, or names no harness or directory, is no target.
fn running_target(lane: &Lane, key: WakeTarget, socket: &LaneReach) -> Option<Target> {
    if lane.status != LaneStatus::Running {
        return None;
    }
    let harness = Harness::parse(lane.harness.as_deref()?)?;
    let home = match harness {
        Harness::Pi => lane.home.as_deref().map(PathBuf::from),
        Harness::Claude | Harness::Codex | Harness::Copilot => {
            lane.account.as_deref().map(PathBuf::from)
        }
    };
    Some(Target {
        name: lane.item.clone(),
        harness,
        key,
        socket: Some(
            socket
                .as_ref()
                .map(|socket| socket.path.clone())
                .map_err(|cause| *cause),
        ),
        identity: None,
        home,
        cwd: PathBuf::from(lane.mail_root.as_deref()?),
        session_id: lane.session_id.clone(),
        route: Route::Pane,
        prompt_rows: None,
        rows_root: RowsRoot::Recorded,
        room: None,
    })
}

/// The overseer as a target: the session record's pane, server, harness
/// identity, home and directory, as the launchers wrote them, on `socket`.
fn overseer_target(
    overseer: &Overseer,
    herdr: Option<agent_runtime::host::HerdrController>,
    socket: Option<PathBuf>,
) -> Option<Target> {
    let extra = &overseer.extra;
    let text = |key: &str| extra.get(key).and_then(Value::as_str);
    let harness = Harness::parse(text("harness")?)?;
    let identity = match (
        extra.get("harness_pid").and_then(u64_of),
        text("harness_start"),
    ) {
        (Some(pid), Some(start)) => Some((pid, start.to_owned())),
        (None, _) | (Some(_), None) => None,
    };
    let key = match herdr {
        Some(binding) => WakeTarget::Herdr {
            herdr: herdr_wake(overseer, binding)?,
        },
        None => WakeTarget::Tmux {
            pane: text("pane")?.to_owned(),
            server: extra.get("server").and_then(u64_of)?,
            server_start: extra.get("server_start").and_then(u64_of),
        },
    };
    Some(Target {
        name: OVERSEER_TARGET.to_owned(),
        harness,
        key,
        socket: socket.map(Ok),
        identity,
        home: text("home").map(PathBuf::from),
        cwd: PathBuf::from(text("cwd")?),
        session_id: overseer.session_id.clone(),
        route: Route::Pane,
        prompt_rows: None,
        rows_root: RowsRoot::Recorded,
        room: None,
    })
}

/// What a `--no-paste` read of the target answered.
enum Read {
    /// Positively idle, with the bound file's user-turn count.
    Idle { turns: u64 },
    /// Idle, and no confirmable route: nothing to type into.
    Limit { harness: String, cause: String },
    /// Not idle, or the pane gone or unreadable.
    Refused,
}

/// What a paste answered.
enum Paste {
    Confirmed {
        turns_after: u64,
    },
    Unconfirmed {
        cause: String,
    },
    /// Refused before anything was typed: the pane was no longer idle, or
    /// gone or unreadable, or the line never reached it.
    Refused,
}

enum ReceiptProgress {
    Answer(Paste),
    Waiting(&'static str),
    Exhausted,
}

struct SavedReceipt<'a> {
    key: &'a str,
    resume: Option<&'a str>,
    snapshot: Option<&'a hosted::Answer<hosted::SessionRows>>,
}

fn read_receipt(
    snapshot: Option<&hosted::Answer<hosted::SessionRows>>,
    root: RowsRoot,
    cursor: u64,
    digest: u32,
    through: Option<u64>,
) -> ReceiptProgress {
    let unconfirmed = |cause: &str| {
        ReceiptProgress::Answer(Paste::Unconfirmed {
            cause: cause.to_owned(),
        })
    };
    if cursor == ROWS_CURSOR_UNREAD {
        return unconfirmed("rows-host-unread");
    }
    let rows = match snapshot {
        Some(hosted::Answer::Live(rows)) => rows,
        Some(hosted::Answer::Unreadable { cause }) if root == RowsRoot::Confirmed => {
            return unconfirmed(cause);
        }
        Some(hosted::Answer::Gone | hosted::Answer::Unreadable { .. }) => {
            return unconfirmed("rows-host-unread");
        }
        None => return unconfirmed("session-hosted"),
    };
    let Some(readings) = rows.after(cursor, through) else {
        return unconfirmed("rows-host-unread");
    };
    let mut unmatched = false;
    for reading in readings {
        let row = match reading {
            Reading::Live(row) => row,
            Reading::Gone => continue,
            Reading::Unreadable { .. } => return unconfirmed("rows-host-unread"),
        };
        if row.event.as_deref() != Some("UserPromptSubmit") {
            continue;
        }
        match row.digest {
            Some(value) if value == digest => {
                return ReceiptProgress::Answer(Paste::Confirmed {
                    turns_after: row.position as u64,
                });
            }
            Some(_) => unmatched = true,
            None if root == RowsRoot::Confirmed => return unconfirmed("rows-host-unread"),
            None => return unconfirmed("session-hosted"),
        }
    }
    if through.is_some_and(|through| rows.complete_position() >= through) {
        ReceiptProgress::Exhausted
    } else if unmatched {
        ReceiptProgress::Waiting("turn-unmatched")
    } else {
        ReceiptProgress::Waiting("turn-pending")
    }
}

enum Confirmation {
    Matched { turns_after: u64 },
    Unconfirmed { cause: String },
    Limit { harness: String, cause: String },
    Refused,
}

/// The refusals `deliver --key` answers, each with nothing pressed: the key
/// verb's own, field for field.
const KEY_REFUSALS: [&str; 8] = [
    "key-invalid",
    "pane-gone",
    "pane-unreadable",
    "pane-self",
    "process-mismatch",
    "deliver-refused",
    "key-unsent",
    "server-unmatched",
];

/// `lane key --item --key`: one key pressed into the dialog the item's
/// in-flight lane shows. The pane is resolved from the lane's record as the
/// wake resolves it: its window here, or a hosted lane's window whose ssh
/// client runs its harness. The checks and the key are agent-runtime's
/// `deliver --key`, whose refusal is this verb's. A lane the resolver gives
/// no pane refuses `lane-unreachable`; one whose provider holds its session
/// names `route=provider`, whose keys go through the provider's `send`.
pub fn press_key(settings: &Settings, fleet_path: &Path, item: &str, key: &str) -> Result<Value> {
    let unreachable = |fields: &[(&str, &str)]| {
        Error::from(agent_runtime::Error::refused("lane-unreachable", fields))
    };
    let fleet = super::lanes::read_fleet(fleet_path)?;
    let lane = super::lanes::in_flight(&fleet, item)?;
    let wake = Wake {
        fleet: fleet_path.to_path_buf(),
        record: record_path(fleet_path),
        settings: settings.clone(),
        clock: Box::new(agent_runtime::clock::SystemClock),
    };
    let saved = crate::ops::lane::saved_tmux_reach(fleet_path, lane)?;
    let socket: LaneReach = Ok(wake.lane_socket(&fleet, lane, saved.is_some())?);
    let host_name = hosted::host_of(lane);
    let target = if host_name == crate::provider::LOCAL {
        lane_target(lane, &socket)
    } else {
        let scripts = super::overseer::scripts_dir(&settings.roots.project);
        let caps = hosted::capabilities(&scripts, host_name).map_err(|cause| {
            unreachable(&[("item", item), ("host", host_name), ("cause", &cause)])
        })?;
        hosted_target(lane, caps, &socket)
    };
    let target = match target {
        Some(Target {
            route: Route::Send { .. },
            ..
        }) => {
            return Err(unreachable(&[
                ("item", item),
                ("host", host_name),
                ("route", "provider"),
            ]));
        }
        Some(target) => target,
        None => return Err(unreachable(&[("item", item)])),
    };
    let mut args = wake.target_args(&target, false)?;
    args.extend(["--key".to_owned(), key.to_owned()]);
    let reply = match wake.deliver("lane-key", &args)? {
        Delivery::Reply(reply) => reply,
        Delivery::Unbuilt(build) => {
            let setup = settings.roots.project.join(crate::settings::ORCH_SETUP);
            let mut cause = format!("unbuilt: run {}", setup.display());
            if let Some(build) = build {
                cause.push_str(&format!("; its build refused: {build}"));
            }
            return Err(Error::Runtime(agent_runtime::Error::External {
                program: "agent-runtime",
                operation: "deliver",
                cause,
            }));
        }
    };
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        let mut result = reply.get("result").cloned().unwrap_or(Value::Null);
        if let Value::Object(fields) = &mut result {
            fields.insert("item".to_owned(), Value::from(item));
        }
        return Ok(result);
    }
    let refusal = reply.get("refusal");
    let key = refusal
        .and_then(|r| r.get("key"))
        .and_then(Value::as_str)
        .and_then(|k| KEY_REFUSALS.into_iter().find(|known| *known == k))
        .ok_or_else(|| protocol_error("refused", &reply))?;
    let fields = refusal
        .and_then(|r| r.get("fields"))
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .filter_map(|field| {
                    Some((
                        field.get(0)?.as_str()?.to_owned(),
                        field.get(1)?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Err(Error::Runtime(agent_runtime::Error::Refused {
        key,
        fields,
    }))
}

/// Target proofs that refused before typing. The wake can retry its read
/// on the next pass. Other failures are reported as delivery errors.
const TARGET_REFUSALS: &[&str] = &[
    "deliver-refused",
    "pane-gone",
    "pane-unreadable",
    "paste-unsent",
    "hc-adoption-binding-missing",
    "hc-adoption-binding-moved",
    "hc-adoption-label-missing",
    "hc-address-mismatch",
    "hc-core-mismatch",
    "hc-program-mismatch",
    "hc-room-account-moved",
];

/// Register the wake duty on `runner` for the fleet state at `fleet`, as
/// `watch run` registers every duty. The duty writes no fleet record: its
/// mark is the runner-private record beside the fleet state.
pub fn register(runner: &mut Runner<'_>, fleet: &Path, settings: &Settings) {
    runner.register(Duty::Wake, body(fleet, settings));
}

/// The wake duty's body for the fleet state at `fleet`.
pub fn body<'a>(fleet: &Path, settings: &Settings) -> Body<'a> {
    let wake = Wake {
        fleet: fleet.to_path_buf(),
        record: record_path(fleet),
        settings: settings.clone(),
        clock: Box::new(agent_runtime::clock::SystemClock),
    };
    Box::new(move |tick: &Tick| wake.run(tick))
}

struct Wake {
    fleet: PathBuf,
    /// The watch's wake record, [`record_path`] of `fleet`.
    record: PathBuf,
    settings: Settings,
    clock: Box<dyn agent_runtime::clock::Clock + Send>,
}

/// One pass for a tmux controller outside `watch run`. Jarvis consumes the
/// same event lines a fleet watch writes to its log. `pane` and `session`
/// bind the request to the controller the caller saw.
#[allow(
    clippy::disallowed_methods,
    reason = "concurrent standalone passes serialize the wake's mark and paste on its own record"
)]
pub fn controller_pass(
    controller: &Path,
    pane: &str,
    session: &str,
    settings: Settings,
    locking: agent_runtime::record::Locking,
) -> Result<Vec<Event>> {
    let wake = Wake {
        fleet: controller.to_path_buf(),
        record: controller.with_extension("wake.json"),
        settings,
        clock: Box::new(agent_runtime::clock::SystemClock),
    };
    agent_runtime::record::locked(&wake.record, locking, || {
        let mail = crate::effects::fleet_mailbox(&wake.settings);
        let unread =
            super::mail::read_controller_unread(&Mailbox::new(mail.mail_program), &mail.mail_root)
                .map_err(|cause| Error::Artifact {
                    key: "wake-mail-unreadable",
                    cause,
                })?;
        let Some(unread) = unread else {
            return Ok(Vec::new());
        };
        let Some(fleet) = load_fleet(controller)? else {
            return Ok(Vec::new());
        };
        let baseline = super::Baseline::default();
        let Some(target) = wake.controller_target(&fleet, &baseline)?.filter(|target| {
            target.session_id.as_deref() == Some(session)
                && matches!(&target.key, WakeTarget::Tmux { pane: id, server, .. }
                    if pane == format!("{server} {id}"))
        }) else {
            return Ok(Vec::new());
        };
        let clock = wake.clock.as_ref();
        let tick = Tick {
            duty: Duty::Wake,
            now: clock.now(),
            wall: super::epoch(clock),
            baseline: &baseline,
            clock,
        };
        let mut record = load_record(&wake.record)?;
        let mut produced = Produced::default();
        wake.serve(&target, &unread, &tick, &mut record, &mut produced)?;
        if let Some(cause) = produced.failed {
            return Err(Error::Artifact {
                key: "wake-pass-failed",
                cause,
            });
        }
        Ok(produced.events)
    })
}

impl Wake {
    /// One pass: the unread and resume rows, then the overseer's follow. A
    /// follow arm that fails leaves the lines the rows earned standing, with
    /// its cause.
    fn run(&self, tick: &Tick) -> Result<Produced> {
        let mut produced = self.unread_and_resumes(tick)?;
        let mail_owed = tick
            .baseline
            .rows
            .iter()
            .any(|r| r.kind == UNREAD_KIND && r.identity == OVERSEER_TARGET);
        if let Err(cause) = self.follow(tick, mail_owed, &mut produced) {
            let failed = produced.failed.get_or_insert_with(String::new);
            if !failed.is_empty() {
                failed.push('\n');
            }
            failed.push_str(&cause.to_string());
        }
        Ok(produced)
    }

    /// The fleet watch's socket the targets' panes are on: the overseer
    /// record's, else the fleet's reach.
    fn socket(&self, fleet: &FleetState) -> Result<PathBuf> {
        Ok(match fleet.overseer.as_ref().and_then(overseer_socket) {
            Some(socket) => socket,
            None => crate::effects::fleet_reach(&self.settings)?
                .socket()?
                .to_path_buf(),
        })
    }

    /// The server `lane`'s pane is on: the fleet's socket where nothing
    /// retains a server and the lane saved no reach of its own (`saved`),
    /// else its exact server among those the fleet keeps.
    fn lane_socket(&self, fleet: &FleetState, lane: &Lane, saved: bool) -> Result<LaneSocket> {
        if fleet.lane_tmux_servers.is_empty() && !saved {
            return Ok(LaneSocket {
                path: self.socket(fleet)?,
                start: None,
            });
        }
        let server = fleet.lane_tmux_server(
            &self.fleet,
            lane,
            crate::effects::fleet_reach(&self.settings)?.socket,
        )?;
        Ok(LaneSocket {
            path: server.socket,
            start: Some(server.start),
        })
    }

    /// A Herdr target carries room only from the current binding's request.
    fn controller_target(
        &self,
        fleet: &FleetState,
        baseline: &super::Baseline,
    ) -> Result<Option<Target>> {
        let Some(overseer) = fleet.overseer.as_ref().filter(|overseer| {
            overseer.extra.get("off").is_none_or(Value::is_null)
                && !fleet
                    .intents
                    .iter()
                    .any(|i| i.open() && i.op.on_controller())
        }) else {
            return Ok(None);
        };
        let herdr = overseer.herdr()?;
        let socket = herdr.is_none().then(|| self.socket(fleet)).transpose()?;
        let Some(mut target) = overseer_target(overseer, herdr, socket) else {
            return Ok(None);
        };
        if let WakeTarget::Herdr { herdr } = &target.key {
            let current = Room::of(overseer, herdr.clone());
            if let Some(row) = baseline.get(RESUME_KIND, OVERSEER_TARGET)
                && bound_wall_room(row, current.as_ref())
            {
                target.room = current.map(|room| RoomRequest {
                    row: row.to_owned(),
                    account: room.account,
                });
            }
        }
        Ok(Some(target))
    }

    fn unread_and_resumes(&self, tick: &Tick) -> Result<Produced> {
        let mut produced = Produced::default();
        let rows = |kind: &str| -> Vec<(String, String)> {
            tick.baseline
                .rows
                .iter()
                .filter(|r| r.kind == kind)
                .map(|r| (r.identity.clone(), r.value.clone()))
                .collect()
        };
        let unread = rows(UNREAD_KIND);
        let resumes = rows(RESUME_KIND);
        for lane in tick.baseline.identities(RESUME_READ_ROW) {
            if !resumes.iter().any(|(name, _)| *name == lane) {
                produced
                    .changes
                    .push(super::lanes::clear(RESUME_READ_ROW, &lane));
            }
        }
        // The marks as the record holds them at the start of this pass:
        // nothing is carried in memory between passes.
        let mut record = load_record(&self.record)?;
        let retired_overseer: Vec<_> = record
            .marks
            .keys()
            .filter_map(|key| {
                let retired = RetiredReceipt::from_key(key)?;
                (retired.item == OVERSEER_TARGET).then(|| (key.clone(), retired.row.to_owned()))
            })
            .collect();
        let pending: Vec<_> = record
            .marks
            .iter()
            .filter_map(|(key, mark)| {
                let item =
                    RetiredReceipt::from_key(key).map_or(key.as_str(), |retired| retired.item);
                if item == OVERSEER_TARGET {
                    return None;
                }
                resume_receipt(item, mark).map(|resume| (key.clone(), mark.clone(), resume))
            })
            .collect();
        if unread.is_empty()
            && resumes.is_empty()
            && pending.is_empty()
            && retired_overseer.is_empty()
        {
            return Ok(produced);
        }
        let Some(fleet) = load_fleet(&self.fleet)? else {
            return Ok(produced);
        };
        if !retired_overseer.is_empty() {
            let current = match fleet.overseer.as_ref() {
                Some(overseer) => overseer
                    .herdr()?
                    .and_then(|binding| herdr_wake(overseer, binding))
                    .and_then(|target| Room::of(overseer, target)),
                None => None,
            };
            let standing = tick.baseline.get(RESUME_KIND, OVERSEER_TARGET);
            for (key, row) in retired_overseer {
                if standing != Some(row.as_str()) || !bound_wall_room(&row, current.as_ref()) {
                    self.write(&mut record, &key, None)?;
                }
            }
        }
        // Keyed on every input of `lane_socket` a lane's record carries;
        // the fleet's own inputs hold for the whole pass.
        let mut sockets = BTreeMap::new();
        let mut lane_socket = |lane: &Lane| -> LaneReach {
            let saved =
                crate::ops::lane::saved_tmux_reach(&self.fleet, lane).map_err(|e| e.key())?;
            let launch = lane.launch.as_ref();
            let identity = (
                launch.and_then(|launch| launch.server),
                launch.and_then(|launch| launch.server_start),
                saved.map(|saved| (saved.socket, saved.pid, saved.start)),
            );
            let saved = identity.2.is_some();
            sockets
                .entry(identity)
                .or_insert_with(|| self.lane_socket(&fleet, lane, saved).map_err(|e| e.key()))
                .clone()
        };
        let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
        // Each host's line is shared by new sends and open receipt reads
        // in this pass.
        let mut lines = BTreeMap::new();
        let mut roots = RootReads::new();
        let mut provider_resumes = BTreeSet::new();
        let mut covered_unread = BTreeSet::new();
        let mut receipt_rows = BTreeMap::new();
        // One snapshot of each running attempt serves its saved receipts.
        // An active request holds off new mail. A matching unread value is
        // already covered by the continuation.
        for (key, mark, resume) in pending {
            let item = &resume.lane;
            let Some(lane) = fleet
                .lanes
                .iter()
                .find(|lane| lane.item == *item && lane.status == LaneStatus::Running)
            else {
                if RetiredReceipt::from_key(&key).is_some() {
                    self.write(&mut record, &key, None)?;
                }
                continue;
            };
            let socket = lane_socket(lane);
            let names_lane = match &mark.target {
                WakeTarget::Provider { provider } => *provider == provider_wake(lane),
                WakeTarget::Tmux { .. } | WakeTarget::Herdr { .. } => {
                    lane.launch.as_ref().is_some_and(|launch| {
                        mark.target.tmux(
                            launch.pane.as_deref(),
                            launch.server,
                            launch
                                .server_start
                                .or(socket.as_ref().ok().and_then(|socket| socket.start)),
                        )
                    })
                }
            };
            if !names_lane {
                if RetiredReceipt::from_key(&key).is_some() {
                    self.write(&mut record, &key, None)?;
                }
                continue;
            }
            let rows_root = resume.rows_root(lane);
            if rows_root != RowsRoot::Confirmed {
                continue;
            }
            let name = super::lanes::lane_name(lane);
            if resumes
                .iter()
                .any(|(lane_name, row)| lane_name == &name && row == &resume.row)
            {
                provider_resumes.insert(item.clone());
            }
            if unread
                .iter()
                .any(|(target, state)| target == item && state == &mark.unread)
            {
                covered_unread.insert(item.clone());
            }
            let evidence = receipt_rows.entry(&lane.item).or_insert_with(|| {
                let caps = host_line(&mut lines, &scripts, lane);
                let target = wake_target(
                    &scripts,
                    lane,
                    &fleet.intents,
                    rows_root,
                    &socket,
                    caps,
                    &mut roots,
                )?;
                let snapshot = target.session_rows(&scripts)?;
                Some((target, snapshot))
            });
            if let Some((target, snapshot)) = evidence {
                self.repeat_at(
                    target,
                    SavedReceipt {
                        key: &key,
                        resume: Some(&resume.cause),
                        snapshot: Some(snapshot),
                    },
                    mark,
                    &mut record,
                    &mut produced,
                )?;
            }
        }
        // A resume goes first: its line runs the inbox read too, so the
        // unread state it types for stands marked when the mail is served.
        for (name, row) in resumes {
            let Some(mut resume) = Resume::of(&name, &row) else {
                continue;
            };
            if resume.cause == RESTACK_CAUSE {
                let Some(item) = restack_item(&name) else {
                    continue;
                };
                let Some(lane) = fleet.lanes.iter().find(|lane| lane.item == item) else {
                    continue;
                };
                // The ordinary route spends one row once its mark has
                // an outcome. A held Stop can leave that row in the baseline.
                let ordinary_pending = tick
                    .baseline
                    .get(RESUME_KIND, &super::lanes::lane_name(lane))
                    .filter(|row| asks_resume(row))
                    .is_some_and(|row| {
                        record.get(item).is_none_or(|mark| {
                            mark.resume.as_deref() != Some(row) || mark.outcome.is_none()
                        })
                    });
                if !ordinary_pending
                    && self.restack(
                        lane,
                        &resume,
                        &lane_socket(lane),
                        tick,
                        &mut record,
                        &mut produced,
                    )?
                {
                    provider_resumes.insert(item.to_owned());
                }
                continue;
            }
            if name == OVERSEER_TARGET {
                let Some(target) = self.controller_target(&fleet, tick.baseline)? else {
                    continue;
                };
                let session = match &target.key {
                    WakeTarget::Tmux { pane, server, .. } => format!("{server} {pane}"),
                    WakeTarget::Herdr { herdr } => herdr.binding.terminal.local_name(),
                    WakeTarget::Provider { .. } => continue,
                };
                if resume_cause(&row, &session).is_none() {
                    continue;
                }
                if resume.wall && matches!(target.key, WakeTarget::Herdr { .. }) {
                    if target.room.is_some()
                        && let Err(cause) = self.herdr_resume(
                            &target,
                            &resume,
                            &unread,
                            tick,
                            &mut record,
                            &mut produced,
                        )
                    {
                        // A failed receipt read is reported independently of mail.
                        super::lanes::fail(&mut produced, cause.to_string());
                    }
                    continue;
                }
                if let Some(mark) = record
                    .get(&name)
                    .filter(|m| m.resume.as_deref() == Some(row.as_str()))
                    .cloned()
                {
                    self.repeat(
                        &target,
                        mark,
                        Some(&resume.cause),
                        &mut record,
                        &mut produced,
                    )?;
                } else {
                    let state = wake_unread(&unread, &name, record.get(&name)).to_owned();
                    self.first_pass(
                        &target,
                        &state,
                        Some(&resume),
                        tick,
                        &mut record,
                        &mut produced,
                    )?;
                }
                continue;
            }
            let Some(lane) = fleet
                .lanes
                .iter()
                .find(|l| super::lanes::lane_name(l) == name)
            else {
                continue;
            };
            if provider_resumes.contains(&lane.item) {
                continue;
            }
            let marked = record.get(&lane.item);
            if let Some(mark) = marked.filter(|m| m.resume.as_deref() == Some(row.as_str())) {
                if mark.outcome.is_none() {
                    let socket = lane_socket(lane);
                    let mark = mark.clone();
                    let caps = host_line(&mut lines, &scripts, lane);
                    let target = wake_target(
                        &scripts,
                        lane,
                        &fleet.intents,
                        resume.rows_root(lane),
                        &socket,
                        caps,
                        &mut roots,
                    );
                    self.reconcile(
                        lane,
                        target,
                        mark,
                        SavedReceipt {
                            key: &lane.item,
                            resume: Some(&resume.cause),
                            snapshot: None,
                        },
                        &mut record,
                        &mut produced,
                    )?;
                }
                continue;
            }
            let caps = host_line(&mut lines, &scripts, lane);
            if resume.wall && !resumable(lane) {
                continue;
            }
            let rows_root = resume.rows_root(lane);
            let resolved;
            let target = if rows_root == RowsRoot::Confirmed
                && let Some(Some((target, _))) = receipt_rows.get(&lane.item)
            {
                target
            } else {
                let socket = lane_socket(lane);
                let Some(target) = wake_target(
                    &scripts,
                    lane,
                    &fleet.intents,
                    rows_root,
                    &socket,
                    caps,
                    &mut roots,
                ) else {
                    continue;
                };
                resolved = target;
                &resolved
            };
            if rows_root == RowsRoot::Confirmed {
                // The resume line includes the inbox read. A second send
                // would replace its unresolved delivery mark.
                provider_resumes.insert(lane.item.clone());
            }
            if resume.wall {
                // A wall resume reaches local lanes alone. Check the halt
                // after the account reads room: a halt can land while this
                // resume is already owed.
                if crate::effects::account_room(
                    &self.settings,
                    &self.fleet,
                    "local",
                    lane,
                    Some(target.harness),
                    tick.wall,
                ) != "room"
                {
                    continue;
                }
                let mailbox =
                    Mailbox::new(crate::effects::fleet_mailbox(&self.settings).mail_program);
                match mailbox.lane_halted(lane) {
                    Ok(false) => {}
                    Ok(true) => continue,
                    Err(cause) => {
                        super::lanes::fail(
                            &mut produced,
                            format!("wall-resume {}: halt-unread cause={cause}", lane.item),
                        );
                        continue;
                    }
                }
            }
            let state = wake_unread(&unread, &target.name, marked).to_owned();
            if !resume.wall && super::verifying::is_reading_lane(&lane.item) {
                match super::verifying::reading_lane_has_result(&self.settings, lane) {
                    Ok(posted) => resume.reading_has_result = posted,
                    Err(cause) => {
                        super::lanes::fail(
                            &mut produced,
                            format!("reading-lane {}: {cause}", lane.item),
                        );
                        continue;
                    }
                }
            }
            self.first_pass(
                target,
                &state,
                Some(&resume),
                tick,
                &mut record,
                &mut produced,
            )?;
        }
        for (name, state) in unread {
            if provider_resumes.contains(&name) || covered_unread.contains(&name) {
                continue;
            }
            let target = if name == OVERSEER_TARGET {
                self.controller_target(&fleet, tick.baseline)?
            } else {
                let Some(lane) = fleet.lanes.iter().find(|l| l.item == name) else {
                    continue;
                };
                let socket = lane_socket(lane);
                let caps = (!marked(&record, lane, &state)
                    || record.get(&lane.item).is_some_and(hosted_open))
                .then(|| host_line(&mut lines, &scripts, lane))
                .flatten();
                let target = wake_target(
                    &scripts,
                    lane,
                    &fleet.intents,
                    RowsRoot::Recorded,
                    &socket,
                    caps,
                    &mut roots,
                );
                if let Some(mark) = record
                    .get(&lane.item)
                    .filter(|m| m.outcome.is_none() && marked(&record, lane, &state))
                    .cloned()
                {
                    self.reconcile(
                        lane,
                        target,
                        mark,
                        SavedReceipt {
                            key: &name,
                            resume: None,
                            snapshot: None,
                        },
                        &mut record,
                        &mut produced,
                    )?;
                    continue;
                }
                target
            };
            let Some(target) = target else {
                continue;
            };
            self.serve(&target, &state, tick, &mut record, &mut produced)?;
        }
        Ok(produced)
    }

    /// Recheck the exact head and the mailbox halt before the first paste.
    /// An attempted head keeps its own receipt through subsequent mail.
    fn restack(
        &self,
        lane: &Lane,
        resume: &Resume,
        socket: &LaneReach,
        tick: &Tick,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<bool> {
        let Some(mut target) = lane_target(lane, socket) else {
            return Ok(false);
        };
        if let Some(mark) = record
            .get(&resume.lane)
            .filter(|mark| mark.resume.as_deref() == Some(resume.row.as_str()))
            .cloned()
        {
            if mark.target == target.key {
                self.repeat(&target, mark, Some(RESTACK_CAUSE), record, produced)?;
            }
            return Ok(false);
        }
        let failure = |produced: &mut Produced, cause: &str| {
            super::lanes::fail(
                produced,
                format!("restack-unread item={} cause={cause}", lane.item),
            );
        };
        match super::lanes::open_restack(
            lane,
            &self.settings.roots.project,
            &self.settings.state_dir,
        ) {
            Ok(Some((cwd, head))) if resume.row.strip_prefix("restack|") == Some(head.as_str()) => {
                target.cwd = cwd;
            }
            Ok(_) => return Ok(false),
            Err(cause) => {
                failure(produced, &cause);
                return Ok(false);
            }
        }
        let mailbox = Mailbox::new(crate::effects::fleet_mailbox(&self.settings).mail_program);
        match mailbox.lane_halted(lane) {
            Ok(false) => {}
            Ok(true) => return Ok(false),
            Err(cause) => {
                failure(produced, &format!("halt-unread {cause}"));
                return Ok(false);
            }
        }
        self.first_pass(&target, "", Some(resume), tick, record, produced)?;
        Ok(record
            .get(&resume.lane)
            .is_some_and(|mark| mark.resume.as_deref() == Some(resume.row.as_str())))
    }

    /// Set or drop the target's mark in `record` and write the record
    /// whole, durably, before the caller goes on.
    fn write(&self, record: &mut WakeRecord, target: &str, mark: Option<WakeMark>) -> Result<()> {
        match mark {
            Some(mark) => record.set(target, mark),
            None => record.clear(target),
        }
        store_record(&self.record, record)
    }

    /// One target with the unread state `unread`: a standing mark for it
    /// is re-read and never typed for again, and the overseer's owed alert
    /// goes out on it; a new state is read idle, marked, typed and
    /// confirmed.
    fn serve(
        &self,
        target: &Target,
        unread: &str,
        tick: &Tick,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        if let Some(mark) = record.get(&target.name)
            && target.stands_for(mark, unread)
        {
            // The active reset arm already reconciled this very inbox state.
            if target.room.as_ref().is_some_and(|room| {
                Resume::of(&target.name, &room.row)
                    .is_some_and(|resume| herdr_resume_attempt(target, &resume, mark))
            }) {
                return Ok(());
            }
            self.repeat(target, mark.clone(), None, record, produced)
        } else {
            self.first_pass(target, unread, None, tick, record, produced)
        }
    }

    fn herdr_resume(
        &self,
        target: &Target,
        resume: &Resume,
        unread: &[(String, String)],
        tick: &Tick,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        let name = &target.name;
        let retained = RetiredReceipt::for_row(name, &resume.row).key();
        for key in [&retained, name] {
            if let Some(mark) = record.get(key)
                && herdr_resume_attempt(target, resume, mark)
            {
                return self.repeat_at(
                    target,
                    SavedReceipt {
                        key,
                        resume: Some(&resume.cause),
                        snapshot: None,
                    },
                    mark.clone(),
                    record,
                    produced,
                );
            }
        }
        let state = wake_unread(unread, name, record.get(name)).to_owned();
        self.first_pass(target, &state, Some(resume), tick, record, produced)
    }

    /// A lane's standing `mark` with no outcome (module doc, Lost outcome),
    /// `resume` the cause where the mark is the resume's: the target's
    /// evidence is re-read by [`Wake::repeat`]. A lane that
    /// is no target is relaunched, never woken.
    fn reconcile(
        &self,
        lane: &Lane,
        target: Option<Target>,
        mark: WakeMark,
        receipt: SavedReceipt<'_>,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        if hosted::host_of(lane) != crate::provider::LOCAL {
            if mark.turns_before != ROWS_CURSOR_UNREAD
                && let Some(target) = target
                && target.prompt_rows.is_some()
            {
                return self.repeat_at(&target, receipt, mark, record, produced);
            }
            return self.lost(&lane.item, mark, receipt, record, produced);
        }
        match target {
            Some(target) => self.repeat_at(&target, receipt, mark, record, produced),
            None => Ok(()),
        }
    }

    /// A mark with no outcome that no reading resolves: unconfirmed with
    /// [`OUTCOME_LOST`], told once, with the owner's word, and final.
    fn lost(
        &self,
        name: &str,
        mut mark: WakeMark,
        receipt: SavedReceipt<'_>,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        mark.outcome = Some(WakeOutcome::Unconfirmed {
            cause: OUTCOME_LOST.to_owned(),
        });
        mark.owner = owner_word(name, &mark);
        self.write(record, receipt.key, Some(mark))?;
        produced.events.push(Event::WakeUnconfirmed {
            target: name.to_owned(),
            cause: OUTCOME_LOST.to_owned(),
            resume: receipt.resume.map(str::to_owned),
        });
        Ok(())
    }

    /// A pass over the target's standing `mark`: never typed again; the
    /// file re-read for a late turn, a mark with no outcome reconciled, and
    /// the owner's turn for an overseer still unwoken. `resume` is the cause
    /// a reconciled resume's line names.
    fn repeat(
        &self,
        target: &Target,
        mark: WakeMark,
        resume: Option<&str>,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        self.repeat_at(
            target,
            SavedReceipt {
                key: &receipt_key(&target.name, resume),
                resume,
                snapshot: None,
            },
            mark,
            record,
            produced,
        )
    }

    fn repeat_at(
        &self,
        target: &Target,
        receipt: SavedReceipt<'_>,
        mut mark: WakeMark,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        let name = target.name.clone();
        let key = receipt.key;
        let resume = receipt.resume;
        let retired = RetiredReceipt::from_key(key);
        match &mark.outcome {
            Some(WakeOutcome::Delivered { .. }) => return Ok(()),
            // A limit stands as read: the pane is not read again for it,
            // and the owner's turn is all that is left.
            Some(WakeOutcome::Limit { .. }) => {
                return self.owner_turn(target, key, mark, record, produced);
            }
            None | Some(WakeOutcome::Unconfirmed { .. }) => {}
        }
        // A matching turn settles the mark before the separate idle check.
        // Tmux confirmation needs a screen capture. Herdr controller digest
        // confirmation needs only the live binding and its transcript.
        let confirmation = if matches!(target.route, Route::Pane) {
            if let Some(cause) = target.unreached() {
                unreached(produced, &name, cause);
                return Ok(());
            }
            match self.confirm(target, &mark)? {
                matched @ Confirmation::Matched { .. } => matched,
                unmatched => match self.read(target, false)? {
                    Read::Idle { .. } => unmatched,
                    Read::Limit { harness, cause } => Confirmation::Limit { harness, cause },
                    Read::Refused => Confirmation::Refused,
                },
            }
        } else {
            if mark.outcome.is_some() && !hosted_open(&mark) {
                return Ok(());
            }
            let read = if receipt.snapshot.is_none() && mark.turns_before != ROWS_CURSOR_UNREAD {
                let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
                target.session_rows(&scripts)
            } else {
                None
            };
            let paste = match read_receipt(
                receipt.snapshot.or(read.as_ref()),
                target.rows_root,
                mark.turns_before,
                mark.line_digest,
                retired.as_ref().and_then(|receipt| receipt.through),
            ) {
                ReceiptProgress::Answer(paste) => paste,
                ReceiptProgress::Waiting(cause) => Paste::Unconfirmed {
                    cause: cause.to_owned(),
                },
                ReceiptProgress::Exhausted => {
                    self.write(record, key, None)?;
                    if !matches!(&mark.outcome, Some(WakeOutcome::Unconfirmed { cause }) if cause == "turn-unmatched")
                    {
                        produced.events.push(Event::WakeUnconfirmed {
                            target: name,
                            cause: "turn-unmatched".to_owned(),
                            resume: resume.map(str::to_owned),
                        });
                    }
                    return Ok(());
                }
            };
            match paste {
                Paste::Confirmed { turns_after } => Confirmation::Matched { turns_after },
                Paste::Unconfirmed { ref cause }
                    if mark.outcome.is_none()
                        && target.rows_root != RowsRoot::Confirmed
                        && !hosted_rows_refused(cause) =>
                {
                    return self.lost(&name, mark, receipt, record, produced);
                }
                Paste::Unconfirmed { cause } => Confirmation::Unconfirmed { cause },
                Paste::Refused => Confirmation::Refused,
            }
        };
        match confirmation {
            Confirmation::Matched { turns_after } => {
                mark.outcome = Some(WakeOutcome::Delivered { turns_after });
                // Woken after all: nothing is owed to the owner.
                mark.owner = None;
                let keeps_attempt = retired.is_none() || target.room.is_some();
                self.write(record, key, keeps_attempt.then_some(mark))?;
                produced
                    .events
                    .extend(delivered(&name, resume.map(str::to_owned)));
                Ok(())
            }
            Confirmation::Unconfirmed { cause }
                if cause == "turn-unmatched" || !matches!(target.route, Route::Pane) =>
            {
                let outcome = WakeOutcome::Unconfirmed {
                    cause: cause.clone(),
                };
                if mark.outcome.as_ref() == Some(&outcome) {
                    return self.owner_turn(target, key, mark, record, produced);
                }
                let had_outcome = mark.outcome.is_some();
                mark.outcome = Some(outcome);
                if !had_outcome {
                    mark.owner = owner_word(&name, &mark);
                }
                self.write(record, key, Some(mark))?;
                produced.events.push(Event::WakeUnconfirmed {
                    target: name,
                    cause,
                    resume: resume.map(str::to_owned),
                });
                Ok(())
            }
            Confirmation::Unconfirmed { .. } if mark.outcome.is_none() => {
                self.lost(&name, mark, receipt, record, produced)
            }
            // Still idle and unwoken: the owner's turn.
            Confirmation::Unconfirmed { .. } => {
                self.owner_turn(target, key, mark, record, produced)
            }
            // Not idle, or the pane gone or unreadable: the reading the
            // alert would stand on is not there this pass.
            Confirmation::Refused => Ok(()),
            Confirmation::Limit { harness, cause } => {
                mark.outcome = Some(WakeOutcome::Limit {
                    harness: harness.clone(),
                    cause: cause.clone(),
                });
                mark.owner = owner_word(&name, &mark);
                self.write(record, key, Some(mark))?;
                produced.events.push(Event::WakeLimit {
                    target: name,
                    harness,
                    cause,
                    resume: resume.map(str::to_owned),
                });
                Ok(())
            }
        }
    }

    /// The overseer's follow (module doc, Follow): the claim's waiter read
    /// through the claim's one judge, its start recorded where one runs,
    /// else the follow line typed where a line stands at or past the start
    /// and no guard holds. `mail_owed` is an overseer unread row standing.
    fn follow(&self, tick: &Tick, mail_owed: bool, produced: &mut Produced) -> Result<()> {
        let now = tick.wall;
        let paths = claim::Paths::of(&self.fleet)?;
        let Some(held) = claim::read(&paths)? else {
            return Ok(());
        };
        // No live claim: no watch for a follow to read.
        if held.cwd.is_empty() || !matches!(claim::read_live(&held), Reading::Live(_)) {
            return Ok(());
        }
        let cwd = Path::new(&held.cwd);
        let fleet = load_fleet(&self.fleet)?;
        let harness = fleet
            .as_ref()
            .and_then(|fleet| fleet.overseer.as_ref())
            .and_then(|overseer| overseer.extra.get("harness"))
            .and_then(Value::as_str)
            .and_then(Harness::parse);
        let copilot = harness == Some(Harness::Copilot);
        let follow = if copilot {
            claim::pass_waiter(cwd, &held.origin, &paths.log)
        } else {
            claim::waiter(cwd, &held.origin, &paths.log)
        };
        let running = if copilot {
            let guide = claim::single_pass_recipe_path(&self.settings.roots.project);
            let body = claim::single_pass_recipe(&guide)?;
            follow.running_single_pass(&body).map(|pass| match pass {
                claim::SinglePass::Running(start) => Some(start),
                claim::SinglePass::Unarmed(_) => None,
            })
        } else {
            follow.pattern.as_ref().map_or(Ok(None), claim::running)
        }
        .map_err(|cause| {
            Error::Runtime(agent_runtime::Error::External {
                program: "process-table",
                operation: "read",
                cause,
            })
        })?;
        let mut record = load_record(&self.record)?;
        if let Some(start) = running {
            if record.follow_start != Some(start) || record.get(FOLLOW_TARGET).is_some() {
                record.follow_start = Some(start);
                self.write(&mut record, FOLLOW_TARGET, None)?;
            }
            return Ok(());
        }
        // No follow seen: the turn end holds a session that never armed one.
        let Some(start) = record.follow_start else {
            return Ok(());
        };
        if mail_owed || events::line_count(&paths.log)? < start {
            return Ok(());
        }
        let Some(fleet) = fleet else {
            return Ok(());
        };
        let Some(overseer) = fleet.overseer.as_ref() else {
            return Ok(());
        };
        // A succession under way, a stopped controller or a handoff that
        // stands is the controller's own lifecycle, not an idle follower.
        if overseer.pending.is_some() || overseer.extra.get("off").is_some_and(|o| !o.is_null()) {
            return Ok(());
        }
        // The controller's handoff is the fleet record's own item's.
        let Some(item) = state::item_of(&self.fleet) else {
            return Ok(());
        };
        let dir = self.fleet.parent().unwrap_or(Path::new("."));
        let handoff = crate::ops::store::handoff_standing(dir, item, None)?;
        if handoff["standing"].as_str() != Some("none") {
            return Ok(());
        }
        let Some(target) = self.controller_target(&fleet, tick.baseline)? else {
            return Ok(());
        };
        let target = Target {
            name: FOLLOW_TARGET.to_owned(),
            ..target
        };
        match record.get(FOLLOW_TARGET) {
            Some(mark) if target.stands_for(mark, "") => {
                self.repeat(&target, mark.clone(), None, &mut record, produced)
            }
            Some(_) | None => self.follow_first(&target, &follow.start, now, &mut record, produced),
        }
    }

    /// The follow line for an overseer no mark on its pane stands for: read
    /// idle, marked, typed and confirmed; a limit or an unconfirmed paste is
    /// said, with the owner's word; a paste refused before typing leaves
    /// the mark that stood.
    fn follow_first(
        &self,
        target: &Target,
        start: &str,
        now: u64,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        let name = target.name.clone();
        let standing = record.get(&name).cloned();
        let line = follow_line(start);
        let mut mark = WakeMark {
            target: target.key.clone(),
            unread: String::new(),
            turns_before: 0,
            line_digest: line_digest(&line),
            at: now,
            outcome: None,
            owner: None,
            resume: None,
        };
        let events = match self.read(target, false)? {
            Read::Refused => return Ok(()),
            Read::Limit { harness, cause } => {
                mark.outcome = Some(WakeOutcome::Limit {
                    harness: harness.clone(),
                    cause: cause.clone(),
                });
                vec![Event::WakeLimit {
                    target: name.clone(),
                    harness,
                    cause,
                    resume: None,
                }]
            }
            Read::Idle { turns } => {
                mark.turns_before = turns;
                // The mark is on disk before anything is typed.
                self.write(record, &name, Some(mark.clone()))?;
                match self.paste(target, &line, turns, false)? {
                    Paste::Confirmed { turns_after } => {
                        mark.outcome = Some(WakeOutcome::Delivered { turns_after });
                        delivered(&name, None).into_iter().collect()
                    }
                    Paste::Unconfirmed { cause } => {
                        mark.outcome = Some(WakeOutcome::Unconfirmed {
                            cause: cause.clone(),
                        });
                        vec![Event::WakeUnconfirmed {
                            target: name.clone(),
                            cause,
                            resume: None,
                        }]
                    }
                    Paste::Refused => return self.write(record, &name, standing),
                }
            }
        };
        mark.owner = owner_word(&name, &mark);
        self.write(record, &name, Some(mark))?;
        produced.events.extend(events);
        Ok(())
    }

    /// The owner's turn for a standing overseer mark whose outcome left the
    /// mail unread: the alert on the pass after the outcome was said, the
    /// mark advanced to `alerted` only once the owner holds the words, so
    /// an alert the owner did not get is sent again on the next pass;
    /// nothing after for this unread state. A mark that owes nothing (a
    /// lane's, a delivery's, one alerted already) is left as it is.
    fn owner_turn(
        &self,
        target: &Target,
        key: &str,
        mut mark: WakeMark,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        if mark.owner != Some(Word::Told) {
            return Ok(());
        }
        let Some(said) = unwoken(&target.name, mark.outcome.as_ref()) else {
            return Ok(());
        };
        let (kind, id) = target.address();
        let place = format!("{kind} {id}");
        let (file, text, fields) = if target.name == FOLLOW_TARGET {
            (
                FOLLOW_ALERT_FILE,
                follow_alert_text(&place, &said),
                format!("{kind}={id} target={FOLLOW_TARGET}"),
            )
        } else {
            (
                ALERT_FILE,
                alert_text(&place, &mark.unread, &said),
                format!("{kind}={id} unread={}", mark.unread),
            )
        };
        match owner_alert::send(&self.settings, file, &text) {
            Ok(()) => {
                mark.owner = Some(Word::Alerted);
                self.write(record, key, Some(mark))?;
                context::note("wake-owner-alerted", &fields);
            }
            Err(cause) => {
                produced.failed = Some(format!("overseer-notice-failed {cause}"));
            }
        }
        Ok(())
    }

    /// A new unread state, or the resume `resume` asks: the target read
    /// idle, marked, typed where its harness has a route and confirmed, the
    /// outcome and the owner's word written with the mark. A resume types its
    /// sentence before the inbox line and says `resume=` on its line, with no
    /// `idle-unread`; a wall's reads the pane past its usage banner; every
    /// mark carries the last resume typed for the target.
    fn first_pass(
        &self,
        target: &Target,
        unread: &str,
        resume: Option<&Resume>,
        tick: &Tick,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<()> {
        let name = target.name.clone();
        let key = receipt_key(&name, resume.map(|r| r.cause.as_str()));
        let standing = record.get(&key).cloned();
        let line = resume.map_or_else(|| line_for(&name), |r| r.line(&name));
        let mut mark = WakeMark {
            target: target.key.clone(),
            unread: unread.to_owned(),
            turns_before: 0,
            line_digest: line_digest(&line),
            at: tick.wall,
            outcome: None,
            owner: None,
            resume: if let Some(resume) = resume {
                Some(resume.row.clone())
            } else if target.room.is_some() {
                None
            } else {
                standing.as_ref().and_then(|mark| mark.resume.clone())
            },
        };
        let said = resume.map(|r| r.cause.to_owned());
        let lines = |event: Event| match resume {
            Some(_) => vec![event],
            None => vec![Event::IdleUnread { lane: name.clone() }, event],
        };
        let limit = |mark: &mut WakeMark, harness: String, cause: String| {
            mark.outcome = Some(WakeOutcome::Limit {
                harness: harness.clone(),
                cause: cause.clone(),
            });
            lines(Event::WakeLimit {
                target: name.clone(),
                harness,
                cause,
                resume: said.clone(),
            })
        };
        let room = resume.is_some_and(|r| r.wall);
        let provider_stop = resume.filter(|_| target.rows_root == RowsRoot::Confirmed);
        let report_refusal = |produced: &mut Produced, resume: &Resume, cause: &str| {
            super::lanes::report_unreadable(
                produced,
                tick.baseline,
                RESUME_READ_ROW,
                &resume.lane,
                cause,
            );
        };
        let clear_refusal = |produced: &mut Produced| {
            if let Some(resume) =
                resume.filter(|r| provider_stop.is_some() || r.cause == RESTACK_CAUSE)
                && tick.baseline.get(RESUME_READ_ROW, &resume.lane).is_some()
            {
                produced
                    .changes
                    .push(super::lanes::clear(RESUME_READ_ROW, &resume.lane));
            }
        };
        if resume.is_some_and(|r| r.reading_has_result) {
            clear_refusal(produced);
            self.untyped(target, standing.as_ref(), resume, &mark, record, produced)?;
            return Ok(());
        }
        if let Some(cause) = target.unreached() {
            unreached(produced, &name, cause);
            return Ok(());
        }
        let read = match &target.route {
            // This read separates a refused probe for a provider stop
            // from an exited harness before starting the rows cursor read.
            // A transport window's screen is judged by the paste itself; a
            // provider-held session's screen is the provider's capture, read
            // by the watch's one judge, and only an idle one is sent its line.
            Route::Transport { host, .. } => {
                let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
                match (
                    hosted::status(&scripts, host, &name, target.harness.name()),
                    provider_stop,
                ) {
                    (Ok(HostStatus::Running), _) => Read::Idle { turns: 0 },
                    (Err(cause), Some(resume)) => {
                        report_refusal(produced, resume, &format!("host={host} {cause}"));
                        return Ok(());
                    }
                    (Ok(HostStatus::Exited) | Err(_), _) => Read::Refused,
                }
            }
            Route::Send { lane, .. } => {
                match (
                    super::lanes::judge(
                        &self.settings,
                        &self.fleet,
                        lane,
                        target
                            .socket
                            .as_ref()
                            .and_then(|socket| socket.as_deref().ok()),
                        None,
                    ),
                    provider_stop,
                ) {
                    (LaneState::Idle { .. }, _) => Read::Idle { turns: 0 },
                    (
                        LaneState::Unreadable { cause } | LaneState::Unjudged { cause },
                        Some(resume),
                    ) => {
                        report_refusal(produced, resume, &cause);
                        return Ok(());
                    }
                    (
                        LaneState::Gone
                        | LaneState::Unreadable { .. }
                        | LaneState::Exited
                        | LaneState::Walled { .. }
                        | LaneState::Asking
                        | LaneState::RateLimitSwitch
                        | LaneState::Working
                        | LaneState::Unjudged { .. },
                        _,
                    ) => Read::Refused,
                }
            }
            Route::Pane => self.read(target, room)?,
        };
        let events = match read {
            Read::Refused => {
                clear_refusal(produced);
                self.untyped(target, standing.as_ref(), resume, &mark, record, produced)?;
                return Ok(());
            }
            Read::Limit { harness, cause } => {
                if let Some(resume) = resume.filter(|r| r.cause == RESTACK_CAUSE) {
                    report_refusal(produced, resume, &cause);
                    return Ok(());
                }
                if target.room.is_some() {
                    retain_receipt(record, target, standing.as_ref());
                }
                limit(&mut mark, harness, cause)
            }
            Read::Idle { turns } => {
                mark.turns_before = if matches!(target.route, Route::Pane) {
                    turns
                } else {
                    match (self.hosted_cursor(target), provider_stop) {
                        (Ok(cursor), _) => cursor,
                        (Err(cause), Some(resume)) => {
                            report_refusal(produced, resume, &cause);
                            return Ok(());
                        }
                        (Err(_), _) => ROWS_CURSOR_UNREAD,
                    }
                };
                clear_refusal(produced);
                let retained = retain_receipt(record, target, standing.as_ref());
                let bounded = if mark.turns_before != ROWS_CURSOR_UNREAD
                    && !matches!(target.route, Route::Pane)
                {
                    bound_retired_receipts(record, &name, &mark)
                } else {
                    Vec::new()
                };
                // The new mark and any displaced receipt stand on disk
                // before anything is typed.
                self.write(record, &key, Some(mark.clone()))?;
                match self.paste(target, &line, mark.turns_before, room)? {
                    Paste::Confirmed { turns_after } => {
                        mark.outcome = Some(WakeOutcome::Delivered { turns_after });
                        lines(Event::WakeDelivered {
                            target: name.clone(),
                            resume: said.clone(),
                        })
                    }
                    Paste::Unconfirmed { cause } => {
                        mark.outcome = Some(WakeOutcome::Unconfirmed {
                            cause: cause.clone(),
                        });
                        lines(Event::WakeUnconfirmed {
                            target: name.clone(),
                            cause,
                            resume: said.clone(),
                        })
                    }
                    Paste::Refused => {
                        // Nothing was typed: the mark that stood before
                        // stands again.
                        for (before, after) in bounded {
                            move_receipt(record, &after, &before);
                        }
                        if !self.untyped(
                            target,
                            standing.as_ref(),
                            resume,
                            &mark,
                            record,
                            produced,
                        )? {
                            if let Some(retained) = retained {
                                record.clear(&retained);
                            }
                            self.write(record, &key, standing)?;
                        }
                        return Ok(());
                    }
                }
            }
        };
        mark.owner = owner_word(&name, &mark);
        self.write(record, &key, Some(mark))?;
        produced.events.extend(events);
        Ok(())
    }

    /// A read or paste refused before anything was typed, for an API error's
    /// resume: the lanes duty left that end's line to the resume, so the
    /// line is told here instead, once, and the target's mark keeps the
    /// resume under [`RESUME_REFUSED`], so it is never typed afterwards and
    /// no delivery an earlier mark recorded reads as this resume's. Where
    /// none stood, the mark stands for no unread state, so a mail wake for
    /// the target is still new. Answers whether it told; a wall's resume
    /// waits for the next pass.
    fn untyped(
        &self,
        target: &Target,
        standing: Option<&WakeMark>,
        resume: Option<&Resume>,
        mark: &WakeMark,
        record: &mut WakeRecord,
        produced: &mut Produced,
    ) -> Result<bool> {
        let Some(resume) = resume.filter(|r| !r.wall && r.cause != RESTACK_CAUSE) else {
            return Ok(false);
        };
        let kept = WakeMark {
            resume: Some(resume.row.clone()),
            outcome: Some(WakeOutcome::Limit {
                harness: target.harness.name().to_owned(),
                cause: RESUME_REFUSED.to_owned(),
            }),
            ..standing.cloned().unwrap_or_else(|| WakeMark {
                unread: String::new(),
                turns_before: 0,
                ..mark.clone()
            })
        };
        let _ = retain_receipt(record, target, standing);
        self.write(record, &target.name, Some(kept))?;
        produced.events.push(Event::IdleAfterReturn {
            lane: resume.lane.clone(),
            note: Some(format!("cause={}", resume.cause)),
        });
        Ok(true)
    }

    /// Read the target through `deliver --no-paste`; `room` passes the
    /// account read with room, which judges a usage banner past.
    fn read(&self, target: &Target, room: bool) -> Result<Read> {
        let mut args = self.target_args(target, room)?;
        args.push("--no-paste".to_owned());
        match self.call(&args)? {
            Answer::Refused => Ok(Read::Refused),
            Answer::Result(result) => match result.get("delivery").and_then(Value::as_str) {
                Some("read") => Ok(Read::Idle {
                    turns: result
                        .get("turns")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| protocol_error("a read without its turn count", &result))?,
                }),
                Some("limit") => Ok(Read::Limit {
                    harness: word(&result, "harness")?,
                    cause: word(&result, "cause")?,
                }),
                Some(_) | None => Err(protocol_error("not a read", &result)),
            },
        }
    }

    fn confirm(&self, target: &Target, mark: &WakeMark) -> Result<Confirmation> {
        let mut args = self.target_args(target, false)?;
        args.extend([
            "--no-paste".to_owned(),
            "--line-digest".to_owned(),
            mark.line_digest.to_string(),
            "--turns-before".to_owned(),
            mark.turns_before.to_string(),
            "--bound-secs".to_owned(),
            "0".to_owned(),
        ]);
        match self.call(&args)? {
            Answer::Refused => Ok(Confirmation::Refused),
            Answer::Result(result) => match result.get("delivery").and_then(Value::as_str) {
                Some("confirmed") => Ok(Confirmation::Matched {
                    turns_after: result
                        .get("turns_after")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            protocol_error("a confirmation without its turn count", &result)
                        })?,
                }),
                Some("unconfirmed") => Ok(Confirmation::Unconfirmed {
                    cause: word(&result, "cause")?,
                }),
                Some("limit") => Ok(Confirmation::Limit {
                    harness: word(&result, "harness")?,
                    cause: word(&result, "cause")?,
                }),
                Some(_) | None => Err(protocol_error("not a confirmation", &result)),
            },
        }
    }

    /// Type `line` into the target through `deliver`, confirmed by equal
    /// text after `turns_before`; `room` as [`Wake::read`] takes it. A
    /// hosted target is confirmed by its prompt rows where available.
    /// A provider-held session takes the line through its provider's `send`:
    /// an unwritten input or a busy provider leaves the state for the next
    /// pass; any other failure may have typed
    /// part of the line, so it is final with its cause and never sent
    /// again for this state.
    fn paste(&self, target: &Target, line: &str, turns_before: u64, room: bool) -> Result<Paste> {
        if let Route::Send { host, .. } = &target.route {
            let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
            return Ok(
                match hosted::send_text(
                    &scripts,
                    host,
                    &target.name,
                    &self.settings.state_dir,
                    line,
                ) {
                    Ok(()) => self.hosted_confirmation(
                        target,
                        turns_before,
                        line_digest(line),
                        self.settings.engine.verify.get()?,
                    ),
                    Err(hosted::Asked::Failed(cause))
                        if matches!(
                            cause.split_whitespace().next(),
                            Some(hosted::BUSY | hosted::SEND_INPUT_UNWRITTEN)
                        ) =>
                    {
                        Paste::Refused
                    }
                    Err(hosted::Asked::Failed(cause) | hosted::Asked::Unknown(cause)) => {
                        Paste::Unconfirmed { cause }
                    }
                },
            );
        }
        let mut args = self.target_args(target, room)?;
        args.extend([
            "--bound-secs".to_owned(),
            self.settings.engine.verify.get()?.as_secs().to_string(),
        ]);
        if matches!(target.route, Route::Pane) {
            args.extend(["--turns-before".to_owned(), turns_before.to_string()]);
        }
        args.extend(["--line".to_owned(), line.to_owned()]);
        match self.call(&args)? {
            Answer::Refused => Ok(Paste::Refused),
            Answer::Result(result) => match result.get("delivery").and_then(Value::as_str) {
                Some("confirmed") => Ok(Paste::Confirmed {
                    turns_after: result
                        .get("turns_after")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            protocol_error("a confirmation without its turn count", &result)
                        })?,
                }),
                Some("unconfirmed") => Ok(Paste::Unconfirmed {
                    cause: word(&result, "cause")?,
                }),
                Some("pasted")
                    if result.get("cause").and_then(Value::as_str) == Some("paste-unanswered") =>
                {
                    Ok(Paste::Unconfirmed {
                        cause: "paste-unanswered".to_owned(),
                    })
                }
                Some("pasted") => Ok(self.hosted_confirmation(
                    target,
                    turns_before,
                    line_digest(line),
                    self.settings.engine.verify.get()?,
                )),
                Some(_) | None => Err(protocol_error("not a paste", &result)),
            },
        }
    }

    fn hosted_cursor(&self, target: &Target) -> std::result::Result<u64, String> {
        let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
        match target.session_rows(&scripts) {
            Some(hosted::Answer::Live(rows)) => Ok(rows.complete_position()),
            None | Some(hosted::Answer::Gone) => Ok(0),
            Some(hosted::Answer::Unreadable { cause }) => Err(cause),
        }
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the wake has no intent handle; its bounded provider receipt poll waits on its own injected clock"
    )]
    fn hosted_confirmation(
        &self,
        target: &Target,
        cursor: u64,
        digest: u32,
        bound: Duration,
    ) -> Paste {
        let unconfirmed = |cause: &str| Paste::Unconfirmed {
            cause: cause.to_owned(),
        };
        if cursor == ROWS_CURSOR_UNREAD {
            return unconfirmed("rows-host-unread");
        }
        let scripts = super::overseer::scripts_dir(&self.settings.roots.project);
        let deadline = self.clock.now() + bound;
        loop {
            let snapshot = target.session_rows(&scripts);
            let pending =
                match read_receipt(snapshot.as_ref(), target.rows_root, cursor, digest, None) {
                    ReceiptProgress::Answer(paste) => return paste,
                    ReceiptProgress::Waiting(cause) => cause,
                    ReceiptProgress::Exhausted => unreachable!("a new paste has no upper cursor"),
                };
            let remaining = deadline.saturating_duration_since(self.clock.now());
            if remaining.is_zero() {
                return unconfirmed(pending);
            }
            self.clock.sleep(HOST_ROWS_POLL.min(remaining));
            if self.clock.now() >= deadline {
                return unconfirmed(pending);
            }
        }
    }

    fn target_args(&self, target: &Target, room: bool) -> Result<Vec<String>> {
        let (pane, server, server_start) = match &target.key {
            WakeTarget::Herdr { herdr } => {
                let binding =
                    serde_json::to_string(&herdr.binding).map_err(|error| Error::Artifact {
                        key: "wake-binding-encode",
                        cause: error.to_string(),
                    })?;
                let lookup = &herdr.lookup;
                let encoded_lookup =
                    serde_json::to_string(lookup).map_err(|error| Error::Artifact {
                        key: "wake-lookup-encode",
                        cause: error.to_string(),
                    })?;
                let mut args = vec![
                    "deliver".to_owned(),
                    "--controller-record".to_owned(),
                    self.fleet.display().to_string(),
                    "--controller-generation".to_owned(),
                    herdr.generation.to_string(),
                    "--controller-binding".to_owned(),
                    binding,
                    "--controller-lookup".to_owned(),
                    encoded_lookup,
                    "--session-id".to_owned(),
                    lookup.session_id.clone(),
                ];
                if let Some(room) = &target.room {
                    args.extend(["--controller-room-account".to_owned(), room.account.clone()]);
                }
                return Ok(args);
            }
            WakeTarget::Tmux {
                pane,
                server,
                server_start,
            } => (pane, server, server_start),
            // Its line goes through the provider's `send` ([`Wake::paste`]),
            // and its receipt through the provider's rows.
            WakeTarget::Provider { .. } => {
                return Err(agent_runtime::Error::refused(
                    "wake-provider-deliver",
                    &[("item", &target.name)],
                )
                .into());
            }
        };
        let mut args = vec![
            "deliver".to_owned(),
            "--harness".to_owned(),
            target.harness.name().to_owned(),
            "--socket".to_owned(),
            match &target.socket {
                Some(Ok(socket)) => socket.display().to_string(),
                // A route that uses the pane refuses before it asks.
                Some(Err(cause)) => {
                    return Err(
                        agent_runtime::Error::refused(cause, &[("item", &target.name)]).into(),
                    );
                }
                None => unreachable!("a tmux target resolved its socket"),
            },
            "--server-pid".to_owned(),
            server.to_string(),
            "--pane".to_owned(),
            pane.clone(),
            "--cwd".to_owned(),
            target.cwd.display().to_string(),
        ];
        if let Some(start) = server_start {
            args.extend(["--server-start".to_owned(), start.to_string()]);
        }
        match target.route {
            Route::Transport { .. } => args.push("--transport".to_owned()),
            Route::Pane | Route::Send { .. } => {}
        }
        if let Some(program) = self
            .settings
            .engine
            .harness_binaries
            .get()?
            .get(&target.harness)
        {
            args.extend(["--program".to_owned(), program.display().to_string()]);
        }
        if let Some((pid, start)) = &target.identity {
            args.extend([
                "--pid".to_owned(),
                pid.to_string(),
                "--start".to_owned(),
                start.clone(),
            ]);
        }
        if let Some(home) = &target.home {
            args.extend(["--home".to_owned(), home.display().to_string()]);
        }
        if let Some(id) = &target.session_id {
            args.extend(["--session-id".to_owned(), id.clone()]);
        }
        if room {
            args.push("--account-room".to_owned());
        }
        Ok(args)
    }

    /// One run of agent-runtime's `deliver` counted under `tag`, its reply
    /// read whole, or its wrapper's 69 for an unbuilt key with the setup's
    /// refusal where it built first. No reply is the program failing, not a
    /// reading of the pane.
    #[allow(
        clippy::disallowed_methods,
        reason = "the wake and the key verb act only through agent-runtime's own `deliver` verb, run by the one runner under their own tag"
    )]
    fn deliver(&self, tag: &'static str, args: &[String]) -> Result<Delivery> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = host::run_tagged(
            tag,
            "agent-runtime",
            &self.settings.agent_runtime,
            "deliver",
            &args,
            self.settings.engine.verify.get()? + ANSWER_MARGIN,
        )?;
        let code = output.status.code();
        if crate::ready::setup_required(code) {
            return Ok(Delivery::Unbuilt(crate::ready::build_refusal(&output)));
        }
        let reply: Value = serde_json::from_slice(&output.stdout).map_err(|_| {
            Error::Runtime(agent_runtime::Error::External {
                program: "agent-runtime",
                operation: "deliver",
                cause: format!("no reply (exit {code:?}): {}", host::stderr_text(&output)),
            })
        })?;
        Ok(Delivery::Reply(reply))
    }

    /// The wake's run of `deliver`: a result, or the refusal's key; the
    /// mark is recorded before it types.
    fn call(&self, args: &[String]) -> Result<Answer> {
        // agent-runtime unbuilt under a running watch: the pass fails with
        // the cause the watch's admission gives the same state, which names
        // orch's setup.
        let reply = match self.deliver("wake", args)? {
            Delivery::Reply(reply) => reply,
            Delivery::Unbuilt(build) => {
                return Err(crate::ready::unbuilt(
                    crate::ready::Duty::Watch,
                    "agent-runtime",
                    &self.settings,
                    build,
                )
                .refusal());
            }
        };
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(Answer::Result(
                reply.get("result").cloned().unwrap_or(Value::Null),
            ));
        }
        let key = reply
            .get("refusal")
            .and_then(|r| r.get("key"))
            .and_then(Value::as_str)
            .ok_or_else(|| protocol_error("neither a result nor a refusal", &reply))?;
        if TARGET_REFUSALS.contains(&key) {
            return Ok(Answer::Refused);
        }
        Err(protocol_error("refused", &reply))
    }
}

/// A target whose route uses the pane here, on a lane server that could not
/// be resolved: the pass's failure with its cause, and nothing read or typed.
fn unreached(produced: &mut Produced, name: &str, cause: &str) {
    super::lanes::fail(produced, format!("lane-wake {name}: cause={cause}"));
}

fn wake_unread<'a>(
    unread: &'a [(String, String)],
    target: &str,
    standing: Option<&'a WakeMark>,
) -> &'a str {
    unread
        .iter()
        .find(|(name, _)| name == target)
        .map(|(_, state)| state.as_str())
        .or_else(|| standing.map(|mark| mark.unread.as_str()))
        .unwrap_or_default()
}

/// What a run of `deliver` gave: its reply, or the wrapper's unbuilt
/// answer with the setup's refusal where it built first.
enum Delivery {
    Reply(Value),
    Unbuilt(Option<String>),
}

/// A reply of `deliver`: its result, or a refusal that read the pane.
enum Answer {
    Result(Value),
    Refused,
}

fn protocol_error(what: &str, reply: &Value) -> Error {
    Error::Runtime(agent_runtime::Error::External {
        program: "agent-runtime",
        operation: "deliver",
        cause: format!("{what}: {reply}"),
    })
}

fn word(result: &Value, key: &str) -> Result<String> {
    result
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| protocol_error(&format!("no `{key}`"), result))
}

fn record_error(path: &Path, op: &'static str, cause: String) -> Error {
    WatchError::Record {
        path: path.to_path_buf(),
        op,
        cause,
    }
    .into()
}

/// The wake record as it stands: empty where none was written yet. An
/// unreadable or malformed record is the pass failing, never an empty
/// record, since an empty record would type for a state already marked.
pub(crate) fn load_record(path: &Path) -> Result<WakeRecord> {
    match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| record_error(path, "parsed", e.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(WakeRecord::default()),
        Err(e) => Err(record_error(path, "read", e.to_string())),
    }
}

/// Write the wake record whole: a temporary file beside it, synced, then
/// renamed into place, so the mark is on disk before anything is typed and
/// a reader never sees half of one.
#[allow(
    clippy::disallowed_methods,
    reason = "the wake record's one writer: the watch's own record beside the fleet state, replaced atomically before anything is typed"
)]
fn store_record(path: &Path, record: &WakeRecord) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| record_error(path, "serialized", e.to_string()))?;
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_data()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| record_error(path, "written", e.to_string()))
}

/// The fleet record as it stands; none where no record stands yet.
#[allow(
    clippy::disallowed_methods,
    reason = "the wake duty's one read of the fleet record each pass, for the recorded pane, identity and session of each target with unread mail; it writes no fleet record"
)]
fn load_fleet(path: &Path) -> Result<Option<FleetState>> {
    let Some(snapshot) = state::load(path)? else {
        return Ok(None);
    };
    Ok(Some(FleetState::view(path, &snapshot.doc)?))
}
