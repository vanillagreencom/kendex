//! The close verb, `close-lane`: one lane ended by what its record, its host
//! and its tracker say. The verb reads before it acts: the record, the
//! identity the request fills, the tracker's verdict, the lane's state as the
//! observation duty judges it, the host's capability line, and for a park the
//! provider, the pull request and the lane's clean head. A merge-based
//! close reads the current attempt's proof and checks branch-provable
//! boxes. The locked close transition binds the attempt and delivery before
//! its effect stops the provider or removes resources. The effect ends the
//! recorded processes and window, archives the item's files on terminal
//! disposition, and completes or holds the close. A park then stops its
//! sandbox with its disk kept and records the park. Retries use the held
//! disposition and effects already recorded.

use agent_runtime::record::{Document, Locking};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::ops::{
    self, CloseIdentity, CloseLane, CloseMode, CloseOwnedResources, Ended, NoLanding, OwedPark,
    ParkLane, ParkWait, Report, Request, Terminal, boxes,
};
use crate::settings::Settings;
use crate::state::{self, CloseKind, CloseMail, FleetState, Lane, LaneStatus};
use crate::verify::Answer;
use crate::verify::wire::{Nullable, ParkPull, ParkPullAnswer};
use crate::watch::hosted::{
    self, Answer as HostAnswer, Asked, Capabilities, CloseOutProof, HostOwnership, HostStopped,
    PaneKind, ParkKind, ParkWorktree, SandboxProof, SandboxStopError, Status, StopKind,
    WorktreeHead,
};
use crate::watch::lanes::{self, LaneState};
use crate::watch::tracker::{self, CloseRead, TerminalState};
use agent_runtime::clock::Clock;
use agent_runtime::harness::Harness;
use agent_runtime::intent::Intent;
use agent_runtime::journal::Env;
use agent_runtime::observe::WallKind;
use agent_runtime::stop::reset;

use super::Effected;
use super::lane_operation::{self, CloseReads, Unread};

/// How the close ended, by the record it left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Word {
    /// The record reads done.
    Closed,
    /// The harness ended and the sandbox was kept: the record reads stopped.
    Stopped,
    /// The sandbox stopped with its disk kept: the record reads parked.
    Parked,
    /// The tracker's verdict alone was asked (`terminal-state`).
    State,
    /// The close's effect left something standing: the intent stays open
    /// with what it observed, for the repeat or the operator.
    Unconfirmed,
    /// The close's effect failed with nothing moved.
    Failed,
}

/// The close's answer: the word, the record's status, the tracker's verdict
/// for `terminal-state`, the notes a step left (`stop-skipped`,
/// `item-files-kept cause=`, `host-absent mail-status=`, `host-kept kind=
/// session=`, `merged-unjudged`, the box completion's `boxes-ticked`,
/// `boxes-unread cause=direct-delivery`, missing evidence and
/// `boxes-comment=`, or a disposed cycle's `cycle-unrecorded cause=`,
/// and `base-follow refused cause=` where the base checkout could not
/// follow a recorded landing), and the close transition's effect as
/// recorded.
#[derive(Debug, Serialize)]
pub struct Closed {
    pub item: String,
    pub word: Word,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<LaneStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The observation the close's effect recorded: the provider's archive
    /// line under `host_close`, or its refusal's `path` and `cause`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effected>,
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

pub(super) enum FailedLaunchClose {
    Ordinary(Option<String>),
    Absent,
    Unstarted(SandboxProof),
}

pub(super) fn root_pending(detail: &str) -> Unread {
    Unread::Failed {
        cause: format!("root-pending {detail}"),
    }
}

/// The preflight and effect read independently. Only the effect's proof
/// goes to the provider, which checks it again under its teardown lock.
pub(super) fn failed_launch_close(
    scripts: &Path,
    host: &str,
    lane: &Lane,
    caps: Capabilities,
    journal_root: Option<&str>,
) -> std::result::Result<FailedLaunchClose, Unread> {
    if !lane.pending_host_ownership() || !caps.admission {
        return Ok(FailedLaunchClose::Ordinary(None));
    }
    if !caps.preserve_branch {
        return Err(root_pending("host-preserve-branch-unsupported"));
    }
    let repo = lane
        .repo
        .as_deref()
        .filter(|repo| !repo.is_empty())
        .ok_or_else(|| root_pending("repo-unrecorded"))?;
    match hosted::ownership(scripts, host, &lane.item, repo) {
        Ok(HostOwnership::Unstarted(proof)) => Ok(FailedLaunchClose::Unstarted(proof)),
        Ok(HostOwnership::Absent) => Ok(FailedLaunchClose::Absent),
        Ok(HostOwnership::Started) if journal_root.is_some() => {
            Ok(FailedLaunchClose::Ordinary(journal_root.map(str::to_owned)))
        }
        Ok(HostOwnership::Started) => Err(root_pending("confirmed-launch-root-unproved")),
        Ok(HostOwnership::Legacy) => Err(root_pending("host-start-history-unproved")),
        Ok(HostOwnership::Refused) => Err(root_pending("host-ownership-unproved")),
        Ok(HostOwnership::Foreign(cause)) | Err(cause) => Err(root_pending(&cause)),
    }
}

/// What a close reads in its provider's stop answer: the count of processes
/// signalled; a stop skipped with its cause; or the refusal's key and
/// fields, which a close before its transition refuses with and a close's
/// effect holds with.
pub(super) enum StopRead {
    Stopped(u32),
    Skipped(&'static str),
    Refused(&'static str, Vec<(&'static str, String)>),
}

/// The provider's stop `answer` read for a close: an item whose worktree
/// its close-out removed, or of which the host holds no lane, skips the stop
/// on a full close, which the provider's close ends; a keep or a park
/// (`keep`) refuses it, since the sandbox it keeps may still run the harness.
/// Any other refusal carries the provider's refusal line as `detail`.
pub(super) fn read_stop(answer: std::result::Result<HostStopped, Asked>, keep: bool) -> StopRead {
    let provider = |status: &str| {
        vec![
            ("cause", "provider".to_owned()),
            ("status", status.to_owned()),
        ]
    };
    match answer {
        Ok(HostStopped::Stopped { processes }) => StopRead::Stopped(processes),
        Ok(HostStopped::WorktreeRemoved) if !keep => StopRead::Skipped("worktree-removed"),
        Ok(HostStopped::WorktreeRemoved) => StopRead::Refused("stop-failed", provider("4")),
        Ok(HostStopped::Unowned) if !keep => StopRead::Skipped("unowned"),
        Ok(HostStopped::Unowned) => StopRead::Refused("stop-failed", provider("75")),
        Err(Asked::Failed(cause)) if cause.starts_with(hosted::BUSY) => {
            StopRead::Refused(hosted::BUSY, vec![("step", "stop".to_owned())])
        }
        Ok(HostStopped::Refused { status, cause }) => {
            let mut fields = provider(&status.to_string());
            fields.push(("detail", cause));
            StopRead::Refused("stop-failed", fields)
        }
        Ok(HostStopped::Unparsed) => {
            StopRead::Refused("stop-failed", vec![("cause", "answer-unparsed".to_owned())])
        }
        Err(Asked::Failed(cause) | Asked::Unknown(cause)) => {
            StopRead::Refused("stop-failed", vec![("cause", cause)])
        }
    }
}

/// The identity the close works with: the record's, else the request's,
/// else the item key's tracker (`issue-N` names none).
struct Identity {
    harness: Option<String>,
    tracker: String,
    repo: Option<String>,
    derived: bool,
}

impl Identity {
    fn of(lane: &Lane, given: &CloseIdentity) -> Result<Identity> {
        ops::identity_fills(lane, given)?;
        let pick = |recorded: &Option<String>, supplied: &Option<String>| {
            recorded
                .clone()
                .filter(|v| !v.is_empty())
                .or_else(|| supplied.clone().filter(|v| !v.is_empty()))
        };
        let tracker = pick(&lane.tracker, &given.tracker);
        let derived = tracker.is_none();
        Ok(Identity {
            harness: pick(&lane.harness, &given.harness),
            tracker: tracker::tracker_of(tracker.as_deref(), &lane.item).to_owned(),
            repo: pick(&lane.repo, &given.repo),
            derived,
        })
    }

    fn source(&self) -> &'static str {
        if self.derived { "derived" } else { "given" }
    }

    fn may_have_linear_primary(&self, item: &str) -> bool {
        // Local lane keys can acquire the legacy Linear default. Linear's
        // bulk-get accepts numeric issue keys and 36-character UUIDs.
        // A derived local alias otherwise carries no primary obligation.
        self.tracker == "linear"
            && (!self.derived
                || item.len() == 36
                || item.rsplit_once('-').is_some_and(|(_, number)| {
                    !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
                }))
    }
}

/// The configured command can be a name on PATH or a file path. Absence
/// permits skipping supersession settlement, but leaves required boxes unread.
fn linear_cli_absent(path: &Path) -> bool {
    if path
        .parent()
        .is_some_and(|parent| parent.as_os_str().is_empty())
        && let Some(name) = path.to_str()
    {
        return std::env::var_os("PATH").is_some() && crate::ready::on_path(name).is_none();
    }
    std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The verdict the tracker answered, or its refusal naming the read.
fn verdict(
    read: &CloseRead<'_>,
    lane: &Lane,
    who: &Identity,
    waits: bool,
    assignment: bool,
) -> Result<TerminalState> {
    let state = if assignment {
        tracker::assignment_verdict(
            read,
            Path::new("gh"),
            lane,
            &who.tracker,
            who.repo.as_deref(),
            None,
        )
        .map(|assignment| match assignment {
            tracker::Assignment::Completed => TerminalState::Completed,
            tracker::Assignment::Canceled => TerminalState::Canceled,
            tracker::Assignment::Verifying | tracker::Assignment::Open => TerminalState::Open,
        })
    } else {
        tracker::lane_verdict(
            read,
            Path::new("gh"),
            lane,
            &who.tracker,
            who.repo.as_deref(),
            waits,
        )
    };
    state.map_err(|error| error.refusal(&lane.item, &who.tracker, who.source()))
}

fn has_merge_binding(members: &state::LaneMembers) -> bool {
    members
        .close_attempt
        .as_ref()
        .is_some_and(|attempt| attempt.proven_delivery().is_some() || attempt.tokenless_exit())
}

/// The close ground a tracker verdict gives, the cause word an unread or
/// open one leaves for the item's files.
fn terminal(state: TerminalState) -> Option<Terminal> {
    state.verdict().map(|verdict| Terminal {
        verdict,
        source: "close-lane".to_owned(),
    })
}

struct LaneSnapshot {
    doc: Document,
    lane: Lane,
    socket: Option<PathBuf>,
    intents: Vec<Intent>,
    valid_mail_root: bool,
    phase: Option<ops::cycle::PhaseWindow>,
}

/// The item's one lane record, with the tmux socket the controller record
/// names, open intents, settled launch and close evidence, and whether its mail root has a valid shape.
#[allow(
    clippy::disallowed_methods,
    reason = "the close verb's one read of the fleet record before it acts, a snapshot it judges; the close transition re-reads under the lock"
)]
fn read_lane(path: &Path, item: &str, watch: Option<PathBuf>) -> Result<LaneSnapshot> {
    let snapshot = state::load(path)?.ok_or_else(|| refused("lane-missing", &[("item", item)]))?;
    let fleet = FleetState::view_matching(path, &snapshot.doc, |intent| {
        intent.target == item
            && (intent.open()
                || matches!(
                    intent.op,
                    agent_runtime::intent::EffectOp::LaunchSession
                        | agent_runtime::intent::EffectOp::CloseResources
                ))
    })?;
    let records: Vec<_> = fleet
        .lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| lane.item == item)
        .collect();
    match records.as_slice() {
        [] => Err(refused("lane-missing", &[("item", item)])),
        [(index, lane)] => {
            // A hosted confirmation can write an explicit null. The typed view
            // also maps an omitted member to None, so check the same snapshot.
            let valid_mail_root = match lane.mail_root.as_deref() {
                Some(root) => !root.is_empty(),
                None => {
                    lane.mail_host().is_some_and(|host| !host.is_empty())
                        && snapshot
                            .doc
                            .get("lanes")
                            .and_then(|lanes| lanes.get(*index))
                            .and_then(|row| row.get("mail_root"))
                            .is_some_and(Value::is_null)
                }
            };
            let sockets = fleet.tmux_sockets(path, watch)?;
            let socket = if let Some((server, start)) = lane
                .launch
                .as_ref()
                .and_then(|launch| launch.server.map(|server| (server, launch.server_start)))
            {
                match sockets.server(server, start)? {
                    agent_runtime::effects::Observed::Present(server) => Some(server.socket),
                    agent_runtime::effects::Observed::Gone { .. }
                    | agent_runtime::effects::Observed::Unobservable { .. } => {
                        sockets.candidates(server, start)?.0.first().cloned()
                    }
                }
            } else {
                sockets.fallback().first().cloned()
            };
            Ok(LaneSnapshot {
                doc: snapshot.doc,
                lane: (*lane).clone(),
                socket,
                intents: fleet.intents,
                valid_mail_root,
                phase: ops::cycle::phase_window(lane, &fleet.fleet_log),
            })
        }
        many => Err(refused(
            "lane-duplicate",
            &[("item", item), ("count", &many.len().to_string())],
        )),
    }
}

/// End the lane `r` names. The answer is how far the close got; a refusal
/// changed nothing past the reads it names.
pub fn close_lane(
    path: &Path,
    r: &CloseLane,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
    gh: &Path,
) -> Result<Closed> {
    let LaneSnapshot {
        doc,
        lane,
        socket,
        intents,
        valid_mail_root,
        phase,
    } = read_lane(path, &r.item, super::fleet_reach(settings)?.socket)?;
    let who = Identity::of(&lane, &r.identity)?;
    let requires_merge = r.require_merge || r.recover_close_out;
    if requires_merge && !matches!(r.mode, CloseMode::Close | CloseMode::IfTerminal) {
        return Err(refused(
            "request-invalid",
            &[("item", &r.item), ("requires", "full-close")],
        ));
    }
    let answer = |word: Word, status: Option<LaneStatus>| Closed {
        item: r.item.clone(),
        word,
        status,
        state: None,
        notes: Vec::new(),
        observation: None,
        effect: None,
    };
    let done_sandbox = matches!(r.mode, CloseMode::Close | CloseMode::IfTerminal)
        .then(|| state::DoneSandbox::read(&lane))
        .flatten();
    if lane.status == LaneStatus::Done
        && r.mode != CloseMode::TerminalState
        && done_sandbox.is_none()
    {
        return Ok(answer(Word::Closed, Some(LaneStatus::Done)));
    }
    if !valid_mail_root && done_sandbox.is_none() {
        return Err(refused(
            "record-invalid",
            &[("item", &r.item), ("field", "mail_root")],
        ));
    }
    let open_intent = intents.iter().find(|intent| {
        intent.open() && intent.op == agent_runtime::intent::EffectOp::CloseResources
    });
    let watch_resume = r.identity.watch_resume.as_deref();
    // The watch names the intent its reconcile read. One since settled or
    // replaced is not that close's to resume.
    if watch_resume.is_some() && !open_intent.is_some_and(|i| super::close_resumes(i, watch_resume))
    {
        return Err(refused("watch-resume-stale", &[("item", &r.item)]));
    }
    let terminal_retry = if r.mode == CloseMode::IfTerminal {
        open_intent
            .map(|intent| state::LaneMembers::of(path, intent))
            .transpose()?
    } else {
        None
    };
    let assignment = requires_merge || terminal_retry.as_ref().is_some_and(has_merge_binding);
    let mut prechecked = None;
    let read = CloseRead::new(
        &settings.reads,
        &lane,
        who.may_have_linear_primary(&r.item),
        if assignment {
            &CloseMode::Close
        } else {
            &r.mode
        },
    );
    let asked = match &r.mode {
        CloseMode::TerminalState => {
            let state = verdict(&read, &lane, &who, true, false)?;
            let mut closed = answer(Word::State, Some(lane.status));
            closed.state = Some(state.word());
            return Ok(closed);
        }
        CloseMode::IfTerminal => {
            // The watch's resume of an admitted close whose sandbox is gone
            // retries its recorded ground, not a new terminal close of the
            // tracker item.
            if watch_resume.is_none() {
                let state = verdict(&read, &lane, &who, true, assignment)?;
                if state == TerminalState::Open {
                    return Err(refused("item-open", &[("item", &r.item)]));
                }
                prechecked = Some(state);
            }
            CloseKind::Full
        }
        CloseMode::Close => CloseKind::Full,
        CloseMode::KeepSandbox => CloseKind::Keep,
        CloseMode::Park(_) => CloseKind::Park,
    };
    if let CloseMode::Park(wait) = &r.mode
        && wait.pr.is_none()
        && wait.until_pr.is_none()
        && wait.ask.is_none()
        && !wait.hold
    {
        return Err(refused(
            "request-invalid",
            &[
                ("item", &r.item),
                ("field", "park"),
                ("requires", "pr|ask|hold"),
            ],
        ));
    }
    if let CloseMode::Park(wait) = &r.mode
        && wait.hold
        && (wait.pr.is_some()
            || wait.until_pr.is_some()
            || wait.until_repo.is_some()
            || wait.ask.is_some())
    {
        return Err(refused(
            "request-invalid",
            &[
                ("item", &r.item),
                ("field", "park"),
                ("conflict", "hold|wait"),
            ],
        ));
    }
    let mut cleanup_retry = false;
    if let Some(target) = done_sandbox.as_ref() {
        for intent in intents
            .iter()
            .filter(|i| i.op == agent_runtime::intent::EffectOp::CloseResources)
        {
            let members = state::LaneMembers::of(path, intent)?;
            if members
                .close
                .as_ref()
                .and_then(state::CloseGround::done_sandbox)
                != Some(target)
            {
                continue;
            }
            cleanup_retry |= intent.open();
            if intent.outcome == agent_runtime::protocol::Outcome::Confirmed
                && intent
                    .observation
                    .as_ref()
                    .and_then(|o| o.get("host_close"))
                    .and_then(Value::as_str)
                    .is_some_and(|receipt| hosted::close_receipt(&lane.item, receipt))
            {
                let mut closed = answer(Word::Closed, Some(LaneStatus::Done));
                closed.observation = intent.observation.clone();
                return Ok(closed);
            }
        }
    }
    let replace_preservation =
        ops::lane::preservation_keep_handoff(path, &doc, &intents, &lane, asked, env)?;
    let scripts = crate::watch::overseer::scripts_dir(&settings.roots.project);
    let host = hosted::host_of(&lane).to_owned();
    let caps = if host == "local" {
        Capabilities::local()
    } else {
        hosted::capabilities(&scripts, &host).map_err(|cause| {
            refused(
                "host-capabilities-unread",
                &[("item", &r.item), ("host", &host), ("cause", &cause)],
            )
        })?
    };
    let open = open_intent
        .filter(|_| replace_preservation.is_none())
        .map(|intent| {
            let members = match terminal_retry {
                Some(members) => members,
                None => state::LaneMembers::of(path, intent)?,
            };
            Ok::<_, Error>((intent, members))
        })
        .transpose()?;
    let retry_mail_guard = open
        .as_ref()
        .map(|(_, members)| members)
        .is_some_and(|members| members.mail_guard == Some(true));
    let legacy_exit = r.require_merge
        && !r.recover_close_out
        && matches!(caps.stop, Some(StopKind::Window | StopKind::Verb))
        && lane.status == LaneStatus::Running
        && !lane.extra.contains_key(state::LAUNCH_ATTEMPT);
    let retry_close = open.as_ref().map(|(intent, _)| intent.id.as_str());
    let journal_root = (caps.admission && lane.pending_host_ownership())
        .then(|| hosted::confirmed_session_root(&lane, &intents))
        .flatten();
    let close = Close {
        path,
        r,
        settings,
        env,
        locking,
        clock,
        gh,
        merge_repositories: None,
        scripts: &scripts,
        host: &host,
        caps,
        who,
        prechecked,
        read,
        lane: &lane,
        socket,
        journal_root,
        mail_guard: Cell::new(retry_mail_guard),
        close_reads: RefCell::new(CloseReads::preflight(&lane, caps)),
        delivery_cycle: OnceCell::new(),
        close_attempt: RefCell::new(None),
        legacy_exit,
        retry_close,
        replace_preservation,
        phase,
        admitted_intent: RefCell::new(None),
        carried_merge: None,
        delivery_proof: RefCell::new(None),
        legacy_recovery: RefCell::new(None),
        admits: true,
    };
    if replace_preservation.is_some() {
        // Preservation follows the full close's harness-end proof. Bind
        // the keep to that attempt before replacing its intent.
        close
            .close_attempt
            .replace(Some(state::CloseAttempt::independent(&lane)));
        return close.persist(Ground::Keep(None), Landing::default());
    }
    if let Some((intent, members)) = open
        && (members.close_attempt.is_some()
            || matches!(r.mode, CloseMode::Close | CloseMode::IfTerminal) && !legacy_exit)
    {
        if let Some(proof) = &members.close_attempt {
            if !proof.matches(&lane, phase) {
                return Err(refused("lane-moved", &[("item", &r.item)]));
            }
            close.close_attempt.replace(Some(proof.clone()));
        }
        let recovery = match members.delivery_key(lane.repo.as_deref()) {
            Ok(key) => (key, None),
            Err(cause) => {
                let proof = close.recover_legacy_delivery(&members, cause)?;
                (Some(proof.key.clone()), Some(proof))
            }
        };
        let (held_key, recovered) = recovery;
        if let Some(requested) = close.requested_delivery() {
            let matches = match &held_key {
                Some(held) => close.matches_requested(held, &requested)?,
                None => false,
            };
            if !matches {
                return Err(refused("merge-delivery-mismatch", &[("item", &r.item)]));
            }
        }
        let proof = if recovered.is_some() {
            recovered
        } else if let Some(held) = &members.held_delivery {
            Some(held.proof.clone())
        } else if let Some(key) = held_key {
            let phase = close.phase.unwrap_or(ops::cycle::PhaseWindow::Unread);
            Some(state::DeliveryProof {
                key,
                phase,
                at: members
                    .cycle
                    .as_ref()
                    .and_then(|row| ops::cycle::merged_stamp(&row.cycle)),
                named: members
                    .close_attempt
                    .as_ref()
                    .and_then(state::CloseAttempt::named_delivery)
                    .or_else(|| members.box_check_delivery.as_ref().map(|_| true)),
            })
        } else {
            None
        };
        close.delivery_proof.replace(proof);
        if requires_merge
            && !has_merge_binding(&members)
            && close.legacy_recovery.borrow().is_none()
        {
            let original = close.close_attempt.take();
            let checked = close.merged_and_done();
            if let Some(original) = original {
                close.close_attempt.replace(Some(original));
            }
            checked?.require(&r.item)?;
        }
        if members.close_attempt.is_none()
            && (close.delivery_proof.borrow().is_some() || close.close_attempt.borrow().is_some())
        {
            let mut attempt = close.close_attempt.borrow_mut();
            let attempt = attempt.get_or_insert_with(|| state::CloseAttempt::independent(&lane));
            attempt.stop_host = super::stop::provider_stops(members.close.as_ref(), &lane);
        }
        let ground = Ground::Held(members.close.clone().unwrap_or(state::CloseGround::Exited));
        let mut notes = Vec::new();
        let host_absent =
            lane.status == LaneStatus::Stopped && close.stopped_mail(&ground, &mut notes)?;
        let landing = close.landing(&ground, host_absent, Some(&members))?;
        let mut closed = close.persist_with_retry(ground, landing, Some(intent.id.clone()))?;
        closed.notes.splice(0..0, notes);
        return Ok(closed);
    }
    if requires_merge && !legacy_exit {
        close.merged_and_done()?.require(&r.item)?;
    }
    if let Some(target) = done_sandbox {
        if !cleanup_retry {
            let listed = close
                .close_reads
                .borrow_mut()
                .sandbox(&scripts, &lane)
                .map_err(|cause| {
                    refused(
                        "host-list-unread",
                        &[("item", &r.item), ("host", &host), ("cause", &cause)],
                    )
                })?;
            if listed.is_none() {
                return Ok(answer(Word::Closed, Some(LaneStatus::Done)));
            }
        }
        return close.persist(Ground::DoneCleanup(target), Landing::default());
    }
    match caps.stop {
        Some(StopKind::None) => close.cloud(),
        Some(StopKind::Window | StopKind::Verb) => match close.lane.status {
            LaneStatus::Stopped => close.stopped(),
            LaneStatus::Parked => close.parked(),
            LaneStatus::Preparing if close.prepare_step() != Some("selection") => close.preparing(),
            LaneStatus::Preparing | LaneStatus::Running => close.running(),
            LaneStatus::Done => unreachable!("a done record answered above"),
        },
        None => Err(refused(
            "host-capabilities-unread",
            &[("item", &r.item), ("host", &host), ("stop", "missing")],
        )),
    }
}

/// A direct `close-owned-resources` request, the `op` command's or the
/// watch's terminal close, takes the landing `close-lane` takes, before its
/// own transition: the boxes this phase's merged pull request proves are
/// completed, or the request refuses with no transition made. The answer is
/// the landing's notes. A lane with no merge this phase can prove (the
/// request's cycle or delivery proof, the record's current cycle, or the
/// pull request its saved wait names) has no landing to take; a repeat that
/// finds the close's intent open reconciles that close, whose first request
/// took it.
pub fn owned_landing(
    path: &Path,
    r: &CloseOwnedResources,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
    gh: &Path,
) -> Result<Vec<String>> {
    owned_landing_with_github(
        path,
        r,
        settings,
        env,
        locking,
        clock,
        LandingGithub {
            program: gh,
            repositories: None,
        },
    )
}

pub(crate) struct LandingGithub<'a> {
    pub(crate) program: &'a Path,
    /// The watch's inventory for lanes without a repository binding.
    pub(crate) repositories: Option<&'a [String]>,
}

pub(crate) fn owned_landing_with_github(
    path: &Path,
    r: &CloseOwnedResources,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    clock: &dyn Clock,
    github: LandingGithub<'_>,
) -> Result<Vec<String>> {
    // A no-landing stop reads no evidence, and a request that states two
    // grounds is the transition's to refuse.
    if r.no_landing.is_some() || r.terminal.is_some() && r.ended.is_some() {
        return Ok(Vec::new());
    }
    let LaneSnapshot {
        lane,
        socket,
        intents,
        phase,
        ..
    } = read_lane(path, &r.item, None)?;
    if lane.status == LaneStatus::Done
        || intents
            .iter()
            .any(|i| i.open() && i.op == agent_runtime::intent::EffectOp::CloseResources)
    {
        return Ok(Vec::new());
    }
    let asked = CloseLane {
        item: r.item.clone(),
        mode: CloseMode::Close,
        identity: r.identity.clone().unwrap_or_default(),
        delivery: None,
        recover_close_out: false,
        require_merge: false,
        landing: r
            .disposed
            .clone()
            .map(|disposed| ops::lane::Landing { disposed }),
    };
    let who = Identity::of(&lane, &asked.identity)?;
    let carried = carried_merge(r, who.repo.as_deref(), phase)?;
    if carried.is_none()
        && ops::cycle::current_cycle(&lane, phase).is_none()
        && own_wait(&lane, who.repo.as_deref()).is_none()
    {
        return Ok(Vec::new());
    }
    // With no stated ground the transition refuses a lane whose harness
    // still runs: that refusal comes before any tracker write.
    if r.terminal.is_none() && r.ended.is_none() {
        lane_operation::session_ended(&lane)?;
    }
    let scripts = crate::watch::overseer::scripts_dir(&settings.roots.project);
    let host = hosted::host_of(&lane).to_owned();
    // The landing reads no capability: the transition's stop effect reads
    // the host's own line and holds the close on its failure.
    let caps = Capabilities::local();
    let read = CloseRead::new(
        &settings.reads,
        &lane,
        who.may_have_linear_primary(&r.item),
        &asked.mode,
    );
    let close = Close {
        path,
        r: &asked,
        settings,
        env,
        locking,
        clock,
        gh: github.program,
        merge_repositories: github.repositories,
        scripts: &scripts,
        host: &host,
        caps,
        who,
        prechecked: None,
        read,
        lane: &lane,
        socket,
        journal_root: None,
        mail_guard: Cell::new(false),
        close_reads: RefCell::new(CloseReads::preflight(&lane, caps)),
        delivery_cycle: OnceCell::new(),
        close_attempt: RefCell::new(None),
        legacy_exit: false,
        retry_close: None,
        replace_preservation: None,
        phase,
        admitted_intent: RefCell::new(None),
        carried_merge: carried.as_ref().map(|proof| proof.key.clone()),
        delivery_proof: RefCell::new(None),
        legacy_recovery: RefCell::new(None),
        admits: false,
    };
    if let Some(proof) = carried {
        let proof = match proof.key.identity {
            state::DeliveryIdentity::Pr { pr } => {
                let checked = close.proved_delivery(Some(&proof.key.repo), pr, false)?;
                if proof.phase != checked.phase || proof.at.is_some() && proof.at != checked.at {
                    return Err(refused("merge-delivery-mismatch", &[("item", &r.item)]));
                }
                if checked.phase.needs_attempt_proof() {
                    return Err(refused("delivery-phase-unproved", &[("item", &r.item)]));
                }
                checked
            }
            state::DeliveryIdentity::Commit { .. } => proof,
        };
        close.delivery_proof.replace(Some(proof));
    }
    // A stated `ended` ground ends the lane as an exited one does: the
    // landing reads no source from it.
    let ground = r.terminal.clone().map_or(Ground::Exited, Ground::Terminal);
    let mut landing = close.landing(&ground, false, None)?;
    // The request already names its boxes disposal, and no confirmation
    // of this close returns here to post the comment it owes.
    if let Some(comment) = landing.comment.take() {
        landing.notes.push(post_gap(settings, &comment));
    }
    Ok(landing.notes)
}

/// Before a merged close retires its retry route, judge the
/// live merged body using the GitHub package's receipt parser (also used at
/// the arm). A missing receipt, or a pull or body this close cannot read,
/// leaves the delivery owed to the overseer.
#[allow(
    clippy::disallowed_methods,
    reason = "the terminal close's read-only consumer receipt check, fed the exact pull response through the counted runner"
)]
fn terminal_consumer_notices(
    settings: &Settings,
    gh: &Path,
    proof: &state::DeliveryProof,
    watch_owned: bool,
) -> Result<()> {
    let state::DeliveryIdentity::Pr { pr } = proof.key.identity else {
        return Ok(());
    };
    let repo = &proof.key.repo;
    let number = pr.to_string();
    let mut gh = crate::watch::github::handle(gh);
    let renewed = crate::watch::github::renewed_credential();
    let mut unselected = None;
    if !watch_owned && renewed.is_empty() {
        // The watch's handle owns its selected credential and renewal.
        // A manual close selects through the project's existing ladder,
        // including resolution of inherited references and saved-login fallback.
        // A project without the ladder, or one whose ladder selects nothing,
        // reads under this process's own credential, as every command outside
        // `watch run` does: the selection only picks the credential, and the
        // read below still has to succeed before the body is judged.
        let project = &settings.roots.project;
        match crate::watch::github::select_sign_in(project, &renewed) {
            Ok(credentials) => gh = gh.adding_env(credentials).in_dir(project),
            Err(e) => unselected = Some(e.to_string()),
        }
    }
    let refused_notice = |cause: &str| {
        let mut fields = vec![("repo", repo.as_str()), ("pr", &number), ("cause", cause)];
        if let Some(sign_in) = &unselected {
            fields.push(("sign-in", sign_in));
        }
        refused("consumer-notice-unsettled", &fields)
    };
    let snapshot: Value = gh
        .object("consumer-notices", &format!("repos/{repo}/pulls/{pr}"))
        .map_err(|e| refused_notice(&e.to_string()))?
        .ok_or_else(|| refused_notice("pull-absent"))?;
    let merged_at = snapshot["merged_at"]
        .as_str()
        .and_then(agent_runtime::clock::epoch_secs);
    if snapshot.get("body").is_none()
        || merged_at.is_none()
        || proof.at.is_some() && merged_at != proof.at
    {
        return Err(refused_notice("merged-body-or-time-unreadable"));
    }
    // A GitHub REST null body means an empty body. Every declaration the
    // parser recognizes contains this literal, so unrelated pulls need no
    // additional process.
    match &snapshot["body"] {
        Value::Null => return Ok(()),
        Value::String(body) if !body.contains("Consumer notice for ") => return Ok(()),
        Value::String(_) => {}
        Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            return Err(refused_notice("body-unreadable"));
        }
    }
    let script = settings
        .roots
        .project
        .join(".agents/skills/github/scripts/commands/pr-merge.sh");
    let out = agent_runtime::host::run_tagged_fed(
        "tracker",
        "pr-merge",
        &script,
        "check-consumer-notices",
        &[&number, "--check-consumer-notices"],
        agent_runtime::host::Place {
            cwd: Some(&settings.roots.project),
            env: &[],
        },
        snapshot.to_string().as_bytes(),
        std::time::Duration::from_secs(30),
    )
    .map_err(|e| refused_notice(&e.to_string()))?;
    if !out.status.success() {
        return Err(refused_notice(&format!(
            "exit={} {}",
            out.status.code().unwrap_or(-1),
            agent_runtime::host::stderr_text(&out).trim()
        )));
    }
    Ok(())
}

/// The delivery a direct request claims. Pull requests still need the
/// close's GitHub read before they can authorize box completion.
fn carried_merge(
    r: &CloseOwnedResources,
    repo: Option<&str>,
    phase: Option<ops::cycle::PhaseWindow>,
) -> Result<Option<state::DeliveryProof>> {
    let cycle = r.cycle.as_ref().and_then(|row| {
        let key = state::DeliveryKey::cycle(&row.cycle, repo)?;
        Some((key, ops::cycle::merged_stamp(&row.cycle)))
    });
    let proof = r
        .identity
        .as_ref()
        .and_then(|identity| identity.delivery_proof.clone());
    Ok(match (proof, cycle) {
        (Some(proof), Some((key, at)))
            if proof.key != key || proof.at.zip(at).is_some_and(|(p, c)| p != c) =>
        {
            return Err(refused("merge-delivery-mismatch", &[("item", &r.item)]));
        }
        (Some(mut proof), cycle) => {
            proof.at = proof.at.or(cycle.and_then(|(_, at)| at));
            Some(proof)
        }
        (None, Some((key, at))) => {
            let phase = phase.unwrap_or(ops::cycle::PhaseWindow::Unread);
            (matches!(key.identity, state::DeliveryIdentity::Pr { .. })
                || at.is_some_and(|at| phase.contains(at)))
            .then_some(state::DeliveryProof {
                key,
                phase,
                at,
                named: Some(false),
            })
        }
        (None, None) => None,
    })
}

/// The lane's own pull request its saved wait names: a park's, or the
/// `pending_pr` a relaunch kept. A wait on a dependency alone names none.
fn own_wait(lane: &Lane, repo: Option<&str>) -> Option<state::DeliveryKey> {
    let wait = crate::watch::github::terminal_wait(lane)?;
    let repo = wait["repo"].as_str().or(repo)?;
    Some(state::DeliveryKey::pull(repo, wait["pr"].as_u64()?))
}

/// The lane's saved wait names a dependency's pull request and none of
/// its own.
fn dependency_wait_only(lane: &Lane) -> bool {
    crate::watch::github::terminal_wait(lane)
        .is_some_and(|wait| wait["until_pr"].is_u64() && !wait["pr"].is_u64())
}

/// Post the comment naming the boxes a close left open, answered by the
/// note that reports it.
fn post_gap(settings: &Settings, comment: &state::BoxGapComment) -> String {
    let posted = boxes::post(settings, &comment.item, &comment.body);
    format!("boxes-comment={posted}")
}

/// Which attempt's merge authorizes a merge close.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AttemptLanding {
    /// Merged at or after the current attempt began: this attempt landed.
    Current,
    /// Merged earlier in the same phase: the merge and the replacement's
    /// close-out are proved, not that the replacement's checkout landed,
    /// so its teardown preserves the retained tip.
    Recovery,
}

enum MergeClose {
    Proven,
    CloseOutOwed,
    MergeProofMissing,
}

impl MergeClose {
    fn require(self, item: &str) -> Result<()> {
        let key = match self {
            Self::Proven => return Ok(()),
            Self::CloseOutOwed => "close-out-owed",
            Self::MergeProofMissing => "merge-proof-missing",
        };
        Err(refused(key, &[("item", item)]))
    }
}

/// One close in progress.
struct Close<'a> {
    path: &'a Path,
    r: &'a CloseLane,
    settings: &'a Settings,
    env: &'a Env,
    locking: Locking,
    clock: &'a dyn Clock,
    /// The `gh` every GitHub read of the close runs: the watch's own for
    /// its terminal close.
    gh: &'a Path,
    merge_repositories: Option<&'a [String]>,
    scripts: &'a Path,
    host: &'a str,
    /// The host kind's capability line, read before the close.
    caps: Capabilities,
    who: Identity,
    prechecked: Option<TerminalState>,
    read: CloseRead<'a>,
    lane: &'a Lane,
    /// The lane's recorded tmux socket, where its server is
    /// looked for first.
    socket: Option<PathBuf>,
    journal_root: Option<&'a str>,
    mail_guard: Cell<bool>,
    close_reads: RefCell<CloseReads>,
    delivery_cycle: OnceCell<std::result::Result<state::CycleRow, String>>,
    close_attempt: RefCell<Option<state::CloseAttempt>>,
    legacy_exit: bool,
    retry_close: Option<&'a str>,
    replace_preservation: Option<&'a str>,
    phase: Option<ops::cycle::PhaseWindow>,
    admitted_intent: RefCell<Option<String>>,
    /// The merge of this phase a direct `close-owned-resources` request
    /// carries ([`carried_merge`]); `close-lane` carries none.
    carried_merge: Option<state::DeliveryKey>,
    delivery_proof: RefCell<Option<state::DeliveryProof>>,
    legacy_recovery: RefCell<Option<state::CloseAttempt>>,
    /// The close persists its intent before the checklist write and records
    /// the cycle it reads; a direct `close-owned-resources` request makes
    /// its own transition after its landing, with the cycle it carries
    /// ([`owned_landing`]).
    admits: bool,
}

/// What the wall's account reading said: the `account=` word of a
/// `lane-live state=walled` refusal (`room`, `walled`, `unlisted`,
/// `unmeasured`, `read-failed`, or `none` with no account or a harness the
/// judge reads none for), and the reset still ahead or `unresolved`.
struct WallRead {
    account: &'static str,
    resets: Option<String>,
}

impl WallRead {
    fn lifts(&self) -> bool {
        self.account == "room" && self.resets.is_none()
    }
}

/// The account `lane` spends and its harness, where the wall's account
/// reading measures it: a record naming its account and its harness. The
/// accounts judge reads usage for all four harnesses, Copilot's and Pi's
/// pools among them.
pub(crate) fn room_measured(lane: &Lane, harness: Option<Harness>) -> Option<(&str, Harness)> {
    let account = lane.account.as_deref().filter(|a| !a.is_empty())?;
    Some((account, harness?))
}

/// A walled lane's account read, the judge's own read of the record's
/// account in process ([`ops::accounts::pick_fleet`] under `Naming::Judge`),
/// the one
/// reading a wall's lift and the watch's resume weigh: for the model the
/// record names, the whole account where it names none, the widest reading,
/// so it lifts no wall the model's own would keep; under the record's host
/// `host`, `local` for a local lane, never the caller's setting. The word is
/// `room`, `walled`, `unlisted`, `unmeasured`, `read-failed`, or `none` for a
/// lane [`room_measured`] does not measure.
pub(crate) fn account_room(
    settings: &Settings,
    fleet: &Path,
    host: &str,
    lane: &Lane,
    harness: Option<Harness>,
    now: u64,
) -> &'static str {
    let Some((account, harness)) = room_measured(lane, harness) else {
        return "none";
    };
    let request = agent_runtime::accounts::PickRequest {
        harness,
        model: lane.model.clone().filter(|m| !m.is_empty()),
        exclude: Vec::new(),
        for_overseer: false,
        lane: Some(account.to_owned()),
        projected: false,
        max_pct: None,
        min_headroom_pct: None,
        binding_floor: false,
        provider_key: None,
        opens_here: false,
    };
    match super::lane_operation::pick_account(settings, fleet, host, None, &request, now).exit() {
        0 => "room",
        3 => "walled",
        4 => "unlisted",
        5 => "unmeasured",
        _ => "read-failed",
    }
}

/// How often the exit wait reads the lane again.
pub(super) const EXIT_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// The ground the close transition persists; a keep carries the judged park
/// its sandbox stop follows.
#[derive(Clone)]
enum Ground {
    Terminal(Terminal),
    Exited,
    DoneCleanup(state::DoneSandbox),
    Held(state::CloseGround),
    Ended(&'static str),
    Keep(Option<OwedPark>),
}

/// What the close records of the lane's landing: the merge cycle, the
/// disposal of what it could not record, the notes, and the one comment
/// about open boxes it posts once the record reads done.
#[derive(Default)]
struct Landing {
    cycle: Option<state::CycleRow>,
    disposed: Option<state::LandingDisposal>,
    notes: Vec<String>,
    comment: Option<state::BoxGapComment>,
    box_gap: Option<String>,
    box_gap_delivery: Option<state::BoxDelivery>,
    box_check_delivery: Option<state::BoxDelivery>,
}

struct BoxCompletion<'a> {
    item: Option<&'a str>,
    delivery: Option<state::BoxDelivery>,
    result: boxes::Completion,
}

impl Close<'_> {
    fn item(&self) -> &str {
        &self.r.item
    }

    fn hosted(&self) -> bool {
        self.host != "local" && self.lane.kind.as_deref() != Some(crate::ops::CLOUD_KIND)
    }

    fn prepare_step(&self) -> Option<&str> {
        self.lane
            .extra
            .get("prepare")
            .and_then(|p| p.get("step"))
            .and_then(Value::as_str)
    }

    fn keep(&self) -> bool {
        matches!(self.r.mode, CloseMode::KeepSandbox | CloseMode::Park(_))
    }

    fn park(&self) -> Option<&ParkWait> {
        match &self.r.mode {
            CloseMode::Park(wait) => Some(wait),
            CloseMode::Close
            | CloseMode::KeepSandbox
            | CloseMode::TerminalState
            | CloseMode::IfTerminal => None,
        }
    }

    /// The ground on a terminal verdict, else the one `open` gives, with
    /// the cause the item's files stay for.
    fn by_verdict(&self, open: Ground, notes: &mut Vec<String>) -> Result<Ground> {
        match self.close_verdict() {
            Ok(state) => match terminal(state) {
                Some(t) => Ok(Ground::Terminal(t)),
                None => {
                    notes.push("item-files-kept cause=open".to_owned());
                    Ok(open)
                }
            },
            Err(e) => {
                notes.push(format!("item-files-kept cause={}", cause_word(&e)));
                Ok(open)
            }
        }
    }

    fn close_verdict(&self) -> Result<TerminalState> {
        self.prechecked.map_or_else(
            || verdict(&self.read, self.lane, &self.who, false, false),
            Ok,
        )
    }

    /// A Claude cloud session, which nothing here stops: the item's files
    /// where its tracker ended it, the window its launch opened, its local
    /// worktree and the record; the session stays the operator's.
    fn cloud(self) -> Result<Closed> {
        // A keep ends the harness and keeps its sandbox; here no stop ends
        // the session, so the only close is the full one, which a keep
        // never asks for.
        if self.r.mode == CloseMode::KeepSandbox {
            return Err(refused(
                "keep-refused",
                &[
                    ("item", self.item()),
                    ("reason", "stop-none"),
                    ("host", self.host),
                ],
            ));
        }
        if self.park().is_some() {
            self.park_check()?;
        }
        let mut notes = Vec::new();
        let ground = self.by_verdict(Ground::Ended("stop-none"), &mut notes)?;
        let session = self.lane.session_id.clone().unwrap_or_default();
        let mut closed = self.close_on(ground, false)?;
        if closed.word == Word::Closed {
            notes.push(format!(
                "host-kept kind={} session={session}",
                crate::ops::CLOUD_KIND
            ));
        }
        closed.notes.splice(0..0, notes);
        Ok(closed)
    }

    /// A record an earlier keep or a failed park left stopped: no pane, no
    /// harness; its asks are read only for an item its tracker holds open,
    /// and a sandbox its provider no longer lists has none to read. A park
    /// the record already owes reads its sandbox for nothing: its mailbox
    /// was read when the mark was written, and no session has run since to
    /// add an ask. A full close reads the asks only where the record's box
    /// is read at all ([`Lane::close_mail`]).
    fn stopped(self) -> Result<Closed> {
        if let Some(wait) = self.park() {
            let owed = self.owed(wait);
            if owed.is_none() {
                self.refuse_ask()?;
            }
            let judged = self.park_judge(wait, owed.clone())?;
            if owed.is_none() {
                self.owe_park(&judged)?;
            }
            return self.park_sandbox(&judged, Vec::new());
        }
        let mut notes = Vec::new();
        let ground = if self.keep() {
            Ground::Keep(None)
        } else {
            self.by_verdict(Ground::Exited, &mut notes)?
        };
        let host_absent = self.stopped_mail(&ground, &mut notes)?;
        if self.keep() {
            return Ok(self.word(Word::Stopped, Some(LaneStatus::Stopped)));
        }
        let mut closed = self.close_on(ground, host_absent)?;
        closed.notes.splice(0..0, notes);
        Ok(closed)
    }

    /// Read the stopped lane's asks before a new or held full close.
    fn stopped_mail(&self, ground: &Ground, notes: &mut Vec<String>) -> Result<bool> {
        if self.mail_guard.get()
            || matches!(
                ground,
                Ground::Terminal(_) | Ground::Held(state::CloseGround::Terminal { .. })
            )
        {
            return Ok(false);
        }
        let mail = if self.keep() {
            FailedLaunchClose::Ordinary(None)
        } else {
            failed_launch_close(
                self.scripts,
                self.host,
                self.lane,
                self.caps,
                self.journal_root,
            )
            .map_err(|unread| self.unread(unread))?
        };
        if let FailedLaunchClose::Ordinary(root) = mail
            && matches!(
                self.lane.close_mail(),
                CloseMail::Read | CloseMail::AsksOnly
            )
        {
            return self.refuse_ask_unless_gone(notes, root.as_deref());
        }
        Ok(false)
    }

    /// A parked record: its sandbox is stopped and no session ran since the
    /// park read its mailbox, so a full close is the provider's close alone;
    /// a park or a keep changes nothing.
    fn parked(self) -> Result<Closed> {
        if self.keep() {
            let mut closed = self.word(Word::Parked, Some(LaneStatus::Parked));
            if let Some(parked) = self.lane.extra.get("parked") {
                closed.observation = Some(json!({"parked": parked}));
            }
            return Ok(closed);
        }
        let mut notes = Vec::new();
        let ground = self.by_verdict(Ground::Exited, &mut notes)?;
        let mut closed = self.close_on(ground, false)?;
        closed.notes.splice(0..0, notes);
        Ok(closed)
    }

    /// Preparation before harness start: a park has nothing to judge; the
    /// close supersedes the launch intent and ends the record.
    fn preparing(self) -> Result<Closed> {
        if self.park().is_some() {
            return Err(refused(
                "record-invalid",
                &[
                    ("item", self.item()),
                    ("field", "status"),
                    ("value", "preparing"),
                ],
            ));
        }
        let mut notes = Vec::new();
        let ground = if self.keep() {
            Ground::Keep(None)
        } else {
            self.by_verdict(Ground::Exited, &mut notes)?
        };
        let mut closed = self.close_on(ground, false)?;
        closed.notes.splice(0..0, notes);
        Ok(closed)
    }

    /// A running lane: judged by its state, its harness stopped through its
    /// provider where it is hosted, then closed, kept or parked.
    fn running(mut self) -> Result<Closed> {
        let socket = self.socket.as_deref();
        let mut judged = lanes::judge(self.settings, self.path, self.lane, socket, None);
        // A limit banner stays on a parked lane's screen after its window
        // resets, since the lane takes no turn to scroll it away: a usage
        // wall is weighed against the record's account and lifts only where
        // that reading has room and the banner names no reset ahead.
        let mut wall = None;
        if let LaneState::Walled {
            kind: WallKind::Usage,
            banner,
            ..
        } = &judged
        {
            let read = self.wall(banner);
            if read.lifts() {
                judged = lanes::judge(self.settings, self.path, self.lane, socket, Some(true));
            }
            wall = Some(read);
        }
        let mut notes = Vec::new();
        // The provider can read the recorded Pi as exited while its
        // session still holds panes. Give its stop a chance to end them.
        let stop = !matches!(judged, LaneState::Exited)
            || (self.hosted()
                && self.who.harness.as_deref() == Some("pi")
                && self.caps.stop == Some(StopKind::Verb));
        if let Some(wait) = self.park() {
            let park = self.park_judge(wait, None)?;
            if stop || wait.hold {
                self.refuse_ask()?;
            }
            if stop {
                self.host_stop(&mut notes)?;
            }
            let closed = self.close_on(Ground::Keep(Some(park.owed_mark())), false)?;
            if closed.word != Word::Stopped {
                return Ok(closed);
            }
            return self.park_sandbox(&park, notes);
        }
        if self.legacy_exit {
            if let LaneState::Unreadable { cause } = &judged {
                return Err(refused(
                    "pane-read-failed",
                    &[("item", self.item()), ("cause", cause)],
                ));
            }
            if matches!(judged, LaneState::Exited) {
                if matches!(
                    self.merge_delivery(),
                    Some(ops::Delivery::Pr { repo: None, .. })
                ) {
                    return Err(refused("merge-proof-missing", &[("item", self.item())]));
                }
                self.close_attempt
                    .replace(Some(state::CloseAttempt::legacy_exit(self.lane)));
            } else {
                self.merged_and_done()?.require(self.item())?;
            }
        }
        let ground = match &judged {
            LaneState::Exited => self.by_verdict(Ground::Exited, &mut notes)?,
            LaneState::Gone if !self.hosted() => {
                if let Some(ground) = self.finished(&mut notes)? {
                    ground
                } else {
                    notes.push("item-files-kept cause=open".to_owned());
                    Ground::Ended("pane-gone")
                }
            }
            LaneState::Gone => self.windowless(&mut notes)?,
            LaneState::Unjudged { cause } if cause == "pane-unrecorded" => {
                self.windowless(&mut notes)?
            }
            LaneState::Idle { .. } | LaneState::RateLimitSwitch => {
                match self.finished(&mut notes)? {
                    Some(ground) => ground,
                    None => return Err(self.live("idle")),
                }
            }
            // A lane whose landing is recorded and whose work left nothing on
            // its host is over whatever its screen reads: the two records are
            // the proof, the screen none. An unanswered ask still refuses
            // below: it is owed mail, a record.
            LaneState::Unjudged { .. }
            | LaneState::Walled { .. }
            | LaneState::Working
            | LaneState::Asking
            | LaneState::Unreadable { .. }
                if matches!(self.merged_and_done()?, MergeClose::Proven) =>
            {
                self.by_verdict(Ground::Ended("merged"), &mut notes)?
            }
            // A host that holds no lane of the item runs nothing to protect:
            // the lane ends as an exited one does.
            LaneState::Unjudged { cause } if hosted::status_unowned(cause, self.item()) => {
                self.by_verdict(Ground::Exited, &mut notes)?
            }
            LaneState::Unjudged { .. } => return Err(self.live("unjudged")),
            LaneState::Walled { .. } => return Err(self.walled(wall.as_ref())),
            LaneState::Working => return Err(self.live("working")),
            LaneState::Asking => return Err(self.live("asking")),
            LaneState::Unreadable { cause } => {
                return Err(refused(
                    "pane-read-failed",
                    &[("item", self.item()), ("cause", cause)],
                ));
            }
        };
        let ground = if self.keep() {
            Ground::Keep(None)
        } else {
            ground
        };
        let acts = stop && self.hosted();
        let host_absent = matches!(ground, Ground::Ended(state::HOST_ABSENT))
            || (acts || self.legacy_exit)
                && !self.mail_guard.get()
                && self.refuse_ask_unless_gone(&mut notes, None)?;
        if !self.keep() {
            if acts && !host_absent && self.who.harness.is_none() {
                return Err(refused(
                    "harness-unsupported",
                    &[("item", self.item()), ("harness", "unknown")],
                ));
            }
            let attempt = self.close_attempt.borrow_mut();
            let mut attempt = std::cell::RefMut::map(attempt, |attempt| {
                attempt.get_or_insert_with(|| state::CloseAttempt::independent(self.lane))
            });
            attempt.stop_host = (acts || self.lane.exits_in_window()) && !host_absent;
        }
        // A sandbox gone asks no provider stop. An ended item's asks the
        // provider nothing more; an open item's keeps its ground, the
        // provider's close answering its sandbox absent and the item's files
        // staying.
        let ground = if !host_absent {
            if acts && !self.mail_guard.get() && self.keep() {
                self.host_stop(&mut notes)?;
            }
            ground
        } else if let Ground::Terminal(Terminal { verdict, .. }) = ground {
            self.prechecked = Some(match verdict {
                state::TerminalVerdict::Completed => TerminalState::Completed,
                state::TerminalVerdict::Canceled => TerminalState::Canceled,
            });
            Ground::Ended(state::HOST_ABSENT)
        } else {
            ground
        };
        let landing = self.landing(&ground, host_absent, None)?;
        let mut closed = self.persist(ground, landing)?;
        closed.notes.splice(0..0, notes);
        Ok(closed)
    }

    /// The close on `ground` with the landing its delivery names recorded.
    fn close_on(&self, ground: Ground, host_absent: bool) -> Result<Closed> {
        let landing = self.landing(&ground, host_absent, None)?;
        self.persist(ground, landing)
    }

    /// The landing the close records, read before it acts: the merge cycle
    /// the request's delivery names, and the completion of the boxes its
    /// merged pull request proves. Both are read here because the close is
    /// the last reader of their inputs: the record's confirm deletes the
    /// pull request it parked and the item's files leave with it, and a done
    /// record answers a later close at once. So a cycle
    /// the recorder refuses, or a completion that failed, holds the close
    /// unless the request's disposal gives that part up. Missing evidence
    /// from a named delivery is reported with the close.
    fn landing(
        &self,
        ground: &Ground,
        host_absent: bool,
        held: Option<&state::LaneMembers>,
    ) -> Result<Landing> {
        if let Some(members) = held {
            let cycle_owed = members.cycle.is_none()
                && !members
                    .disposed
                    .as_ref()
                    .is_some_and(|disposed| disposed.of.record());
            let work_owed = members.checklist_pending == Some(true)
                || members.box_gap.is_some()
                || self.r.landing.is_some()
                || cycle_owed && self.landing_delivery().is_some();
            if !work_owed {
                // The prior attempt settled its checklist and cycle, but the
                // merged PR body may have changed while the close was held.
                self.require_terminal_consumer_notices(ground)?;
                return Ok(Landing::default());
            }
        }
        let disposal = self
            .r
            .landing
            .as_ref()
            .map(|l| &l.disposed)
            .or_else(|| held.and_then(|members| members.disposed.as_ref()));
        let mut landing = Landing::default();
        let checklist_ground = self.prechecked.and_then(terminal).map(Ground::Terminal);
        let checklist_ground = checklist_ground.as_ref().unwrap_or(ground);
        let completed = matches!(
            checklist_ground,
            Ground::Terminal(Terminal {
                verdict: state::TerminalVerdict::Completed,
                ..
            }) | Ground::Held(state::CloseGround::Terminal {
                verdict: state::TerminalVerdict::Completed,
                ..
            })
        );
        let current_cycle = ops::cycle::current_cycle(self.lane, self.phase);
        self.infer_delivery(ground, completed)?;
        if held.is_none()
            && self.parked_delivery_wait()
            && !matches!(ground, Ground::Keep(_) | Ground::DoneCleanup(_))
            && let Some(ops::Delivery::Pr { repo, pr }) = self.requested_delivery()
        {
            let proof = self.proved_delivery(repo.as_deref(), pr, true)?;
            self.delivery_proof.replace(Some(proof));
        }
        let delivery = self.landing_delivery();
        let mode = self.named_delivery();
        let named = mode == Some(true);
        let standing_key = current_cycle
            .and_then(|cycle| state::DeliveryKey::cycle(cycle, self.who.repo.as_deref()));
        let recorded_for_boxes = standing_key.as_ref().is_some_and(|key| {
            self.delivery_proof
                .borrow()
                .as_ref()
                .is_some_and(|proof| &proof.key == key)
        });
        let held_for_boxes = held
            .and_then(|held| held.box_check_delivery.as_ref())
            .is_some_and(|checked| {
                self.delivery_proof.borrow().as_ref().is_some_and(|proof| {
                    proof.key == state::DeliveryKey::pull(&checked.repo, checked.pr)
                })
            });
        // This phase's own merge: the one the record holds, the one a direct
        // request carries, or the pull request the lane's saved wait names,
        // which this close's own read proved merged in the phase. A wait on
        // a dependency alone proves none of the lane's.
        let dependency_only = dependency_wait_only(self.lane);
        let own_for_boxes = !dependency_only
            && self.delivery_proof.borrow().as_ref().is_some_and(|proof| {
                standing_key.as_ref() == Some(&proof.key)
                    || self.carried_merge.as_ref() == Some(&proof.key)
                    || held.is_none()
                        && own_wait(self.lane, self.who.repo.as_deref()).as_ref()
                            == Some(&proof.key)
            });
        let direct_or_no_pr = match &delivery {
            // An inferred PR supplies attribution. It cannot replace the
            // approval gate unless the close already has a checklist binding.
            Some(ops::Delivery::Pr { .. }) => {
                completed && !named && !own_for_boxes && !held_for_boxes
            }
            Some(ops::Delivery::Commit { .. }) => !matches!(
                ground,
                Ground::Keep(_) | Ground::Held(state::CloseGround::NoLanding { .. })
            ),
            None => completed,
        };
        if self.who.tracker == "linear" && direct_or_no_pr {
            let item = self.item();
            let unread =
                |cause: String| refused("boxes-unsettled", &[("item", item), ("cause", &cause)]);
            if let Some(scope) = boxes::approved_checklist(self.settings, item).map_err(unread)? {
                scope
                    .require_complete(self.settings, item)
                    .map_err(unread)?;
            }
        }
        let (mut record, mut open) = (false, false);
        if self.admits
            && !(held.is_none() && !named && recorded_for_boxes)
            && held.is_none_or(|held| {
                held.cycle.is_none()
                    && !held
                        .disposed
                        .as_ref()
                        .is_some_and(|disposed| disposed.of.record())
            })
            && let Some(delivery) = &delivery
            && !matches!(
                ground,
                Ground::Keep(_) | Ground::Held(state::CloseGround::NoLanding { .. })
            )
        {
            match self.delivery_cycle(delivery) {
                Ok(row) => {
                    landing.notes.extend(row.notes.iter().cloned());
                    landing.cycle = Some(row.clone());
                }
                Err(cause) if disposal.is_some_and(|d| d.of.record()) => {
                    landing
                        .notes
                        .push(format!("cycle-unrecorded cause={cause}"));
                    record = true;
                }
                Err(cause) => return Err(self.cycle_unrecorded(cause)),
            }
        }
        if let Some(proof) = self.delivery_proof.borrow_mut().as_mut()
            && let Some(row) = &landing.cycle
        {
            let key = state::DeliveryKey::cycle(&row.cycle, self.who.repo.as_deref());
            let stamp = ops::cycle::merged_stamp(&row.cycle);
            if key.as_ref() != Some(&proof.key)
                || stamp
                    .zip(proof.at)
                    .is_some_and(|(recorded, admitted)| recorded != admitted)
            {
                return Err(refused("merge-delivery-mismatch", &[("item", self.item())]));
            }
            proof.at = proof.at.or(stamp);
        }
        // The boxes are owed on the merge's proof, never on the ground the
        // close takes: a delivery named on the close, this phase's own merge,
        // or the delivery an earlier attempt of this close checked. A kept
        // sandbox ends no lane; a canceled item is judged by its tracker
        // state where the boxes are read ([`Self::boxes`]).
        let merge_proved = delivery.is_some() && (named || own_for_boxes || held_for_boxes);
        let ends_lane = !matches!(
            ground,
            Ground::Keep(_) | Ground::Held(state::CloseGround::NoLanding { .. })
        );
        let cause = if host_absent {
            boxes::Cause::SandboxGone
        } else {
            boxes::Cause::LaneEnded
        };
        let box_work = (merge_proved && ends_lane).then_some((cause, completed));
        if self.who.tracker == "linear"
            && mode.is_none()
            && matches!(delivery, Some(ops::Delivery::Pr { .. }))
            && !disposal.is_some_and(|d| d.of.boxes())
        {
            return Err(refused(
                "held-checklist-mode-unresolved",
                &[("item", self.item())],
            ));
        }
        let box_work = box_work.filter(|_| mode.is_some());
        if self.admits
            && delivery.is_some()
            && !matches!(ground, Ground::Keep(_) | Ground::DoneCleanup(_))
            && self.delivery_proof.borrow().is_none()
            && let Some(delivery) = self.requested_delivery()
        {
            let phase = self.phase.unwrap_or(ops::cycle::PhaseWindow::Unread);
            let cycle_key = landing
                .cycle
                .as_ref()
                .and_then(|row| state::DeliveryKey::cycle(&row.cycle, self.who.repo.as_deref()));
            let key = cycle_key.or_else(|| match delivery {
                ops::Delivery::Pr {
                    repo: Some(repo),
                    pr,
                } => Some(state::DeliveryKey::pull(&repo, pr)),
                // Waiving unread metrics can still pin a whole commit name.
                // It supplies no merge timestamp or join credit.
                ops::Delivery::Commit { commit }
                    if self
                        .r
                        .landing
                        .as_ref()
                        .is_some_and(|d| d.disposed.of.record()) =>
                {
                    state::DeliveryKey::commit(self.who.repo.as_deref()?, &commit)
                }
                ops::Delivery::Pr { repo: None, .. } | ops::Delivery::Commit { .. } => None,
            });
            let Some(key) = key else {
                return Err(refused("delivery-unresolved", &[("item", self.item())]));
            };
            let at = landing
                .cycle
                .as_ref()
                .and_then(|row| ops::cycle::merged_stamp(&row.cycle));
            self.delivery_proof.replace(Some(state::DeliveryProof {
                key,
                phase,
                at,
                named: Some(true),
            }));
        }
        self.require_terminal_consumer_notices(ground)?;
        if self.admits && delivery.is_some() {
            self.admit_before_checklist(ground, &landing, box_work.is_some())?;
        }
        let mut refresh_primary = false;
        if let Some((cause, done)) = box_work
            && let Some(BoxCompletion {
                item: key,
                delivery,
                result: completion,
            }) = self.boxes(cause, done, &mut landing.notes)?
        {
            refresh_primary = completion.may_have_written();
            let boxes_disposed = disposal.is_some_and(|d| d.of.boxes());
            let record_disposed_gap =
                |landing: &mut Landing, note: &str, comment: Option<String>| {
                    if boxes_disposed
                        && held.is_none_or(|held| held.box_gap.is_none())
                        && let Some(comment) = comment
                    {
                        landing.box_gap = Some(note.to_owned());
                        landing.comment = key.map(|item| state::BoxGapComment {
                            item: item.to_owned(),
                            body: comment,
                        });
                    }
                };
            let checked = match completion {
                boxes::Completion::Settled(note) => {
                    landing.notes.extend(note);
                    true
                }
                boxes::Completion::KnownGap {
                    ticked,
                    note,
                    comment,
                    requires_disposal,
                } if !requires_disposal || boxes_disposed => {
                    landing.notes.extend(ticked);
                    landing.box_gap = Some(note.clone());
                    landing.notes.push(note);
                    landing.comment = key.map(|item| state::BoxGapComment {
                        item: item.to_owned(),
                        body: comment,
                    });
                    open = boxes_disposed;
                    true
                }
                boxes::Completion::NumberingUnread { note, comment } if named && held.is_none() => {
                    // Leave the numbered proofs for manual matching.
                    landing.box_gap = Some(note.clone());
                    landing.notes.push(note);
                    landing.comment = key.map(|item| state::BoxGapComment {
                        item: item.to_owned(),
                        body: comment,
                    });
                    open = boxes_disposed;
                    true
                }
                boxes::Completion::NumberingUnread { note, comment }
                    if boxes_disposed
                        || held.is_some_and(|prior| {
                            prior.checklist_pending != Some(true)
                                && (prior.checklist_pending == Some(false)
                                    || prior.box_gap.is_some())
                        }) =>
                {
                    record_disposed_gap(&mut landing, &note, Some(comment));
                    landing.notes.push(note);
                    open = boxes_disposed;
                    false
                }
                boxes::Completion::Supersession(retry) => {
                    return Err(refused(
                        "supersession-unsettled",
                        &[("item", self.item()), ("cause", &retry.cause)],
                    ));
                }
                boxes::Completion::Unsettled { note, comment, .. } if boxes_disposed => {
                    record_disposed_gap(&mut landing, &note, comment);
                    landing.notes.push(note);
                    open = true;
                    false
                }
                boxes::Completion::KnownGap { note, .. }
                | boxes::Completion::NumberingUnread { note, .. }
                | boxes::Completion::Unsettled { note, .. } => {
                    let mut words = note.split_whitespace();
                    let state = words.next().unwrap_or("").trim_start_matches("boxes-");
                    let cause = words
                        .find_map(|w| w.strip_prefix("cause="))
                        .unwrap_or("unread");
                    return Err(refused(
                        "boxes-unsettled",
                        &[("item", self.item()), ("state", state), ("cause", cause)],
                    ));
                }
            };
            if landing.box_gap.is_some() {
                landing.box_gap_delivery = delivery.clone();
            }
            if checked {
                landing.box_check_delivery = delivery;
            }
        }
        if !matches!(
            ground,
            Ground::Keep(_) | Ground::Held(state::CloseGround::NoLanding { .. })
        ) && !linear_cli_absent(&self.settings.reads.tracker_cli)
        {
            // Close ground can keep the item files after an unread tracker
            // verdict. A full close still removes the lane's retry route.
            self.read.settle(self.settings, refresh_primary)?;
        }
        landing.disposed = disposal
            .filter(|_| record || open)
            .map(|d| state::LandingDisposal {
                of: match (record, open) {
                    (true, true) => state::Disposed::Both,
                    (true, false) => state::Disposed::Record,
                    (false, _) => state::Disposed::Boxes,
                },
                ..d.clone()
            });
        Ok(landing)
    }

    /// A merged item's branch-provable boxes completed from its merged pull
    /// request's evidence where the close ends a lane that did not complete
    /// them; `None` where the close completes none: an item no Linear
    /// tracker holds (the completion is the linear package's), a canceled
    /// or Duplicate item, or a delivery no pull request names. A direct
    /// delivery has no evidence section to read, which its note says.
    fn boxes(
        &self,
        cause: boxes::Cause,
        done: bool,
        notes: &mut Vec<String>,
    ) -> Result<Option<BoxCompletion<'_>>> {
        if self.who.tracker != "linear" {
            return Ok(None);
        }
        let (pr, repo) = match &self.landing_delivery() {
            Some(ops::Delivery::Pr { pr, repo }) => (*pr, repo.clone()),
            Some(ops::Delivery::Commit { .. }) => {
                notes.push("boxes-unread cause=direct-delivery".to_owned());
                return Ok(None);
            }
            None => return Ok(None),
        };
        let item = match self.read.primary_key() {
            Ok(item) => item,
            Err(_) if !self.who.may_have_linear_primary(self.item()) => {
                return Ok(None);
            }
            Err(_) if linear_cli_absent(&self.settings.reads.tracker_cli) => {
                return Ok(Some(BoxCompletion {
                    item: None,
                    delivery: None,
                    result: boxes::Completion::Unsettled {
                        note: "boxes-unticked cause=item-unread".to_owned(),
                        comment: None,
                        may_have_written: false,
                    },
                }));
            }
            Err(error) => return Err(error),
        };
        // A canceled or Duplicate item is owed no completion, whatever
        // ground the close took: its tracker state, as read for this close,
        // decides before any evidence is read.
        if self.read.primary_dropped()? {
            return Ok(None);
        }
        let Some(repo) = repo.or_else(|| self.who.repo.clone()) else {
            return Ok(Some(BoxCompletion {
                item: None,
                delivery: None,
                result: boxes::Completion::Unsettled {
                    note: "boxes-unticked cause=repo-missing".to_owned(),
                    comment: None,
                    may_have_written: false,
                },
            }));
        };
        let merged = boxes::Merged {
            repo: &repo,
            pr,
            explicit: self.named_delivery() == Some(true),
        };
        let result = boxes::complete(self.settings, self.gh, item, &merged, cause, done);
        let bound = merged.explicit || self.delivery_proof.borrow().is_some();
        Ok(Some(BoxCompletion {
            item: Some(item),
            delivery: bound.then_some(state::BoxDelivery { repo, pr }),
            result,
        }))
    }

    /// The ground a lane whose work may be over closes on: its item ended
    /// by its tracker, else its merge landed with its work over
    /// ([`Self::merged_and_done`]); `None` is a lane still at work on an
    /// open item. A tracker that does not answer refuses, unless the landing
    /// and the work's end prove the lane over, as they do whatever its
    /// screen reads: the item's files then stay with the tracker's cause.
    fn finished(&self, notes: &mut Vec<String>) -> Result<Option<Ground>> {
        let open = match self.close_verdict() {
            Ok(state) => match terminal(state) {
                Some(t) => return Ok(Some(Ground::Terminal(t))),
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        match self.merged_and_done() {
            Ok(MergeClose::Proven) => {
                let cause = open
                    .as_ref()
                    .map_or_else(cause_word, |()| "open".to_owned());
                notes.push(format!("item-files-kept cause={cause}"));
                Ok(Some(Ground::Ended("merged")))
            }
            Ok(MergeClose::CloseOutOwed | MergeClose::MergeProofMissing) => open.map(|()| None),
            Err(e) => Err(open.err().unwrap_or(e)),
        }
    }

    /// A hosted lane's missing pane proves nothing about its harness.
    /// Without a recorded pane, a local lane has no pane exit proof either.
    /// Close on the item's end or its landed merge; otherwise `pane-missing`.
    fn windowless(&self, notes: &mut Vec<String>) -> Result<Ground> {
        if let Some(ground) = self.finished(notes)? {
            return Ok(ground);
        }
        if self.hosted()
            && !self.r.require_merge
            && !self.r.recover_close_out
            && self.merge_delivery().is_some()
            && matches!(
                hosted::worktree_absence(self.scripts, self.lane),
                HostAnswer::Gone
            )
        {
            notes.push("item-files-kept cause=open".to_owned());
            return Ok(Ground::Ended("worktree-removed"));
        }
        Err(refused(
            "pane-missing",
            &[("item", self.item()), ("window", &self.window())],
        ))
    }

    fn window(&self) -> String {
        self.lane
            .window
            .clone()
            .unwrap_or_else(|| self.item().to_owned())
    }

    fn walled(&self, wall: Option<&WallRead>) -> Error {
        let window = self.window();
        let mut fields = vec![
            ("item", self.item()),
            ("state", "walled"),
            ("window", window.as_str()),
            ("account", wall.map_or("none", |w| w.account)),
        ];
        if let Some(resets) = wall.and_then(|w| w.resets.as_deref()) {
            fields.push(("resets", resets));
        }
        refused("lane-live", &fields)
    }

    /// The record's account read for the wall ([`account_room`]); then, on
    /// room, the reset the banner names: a dated reset still ahead keeps the
    /// wall with it, a clause that keys to no time (a zone with no zoneinfo
    /// here, a date that names no day) keeps it `unresolved`, and a clock or
    /// weekday reset names no day, which the account's reading answers
    /// alone.
    fn wall(&self, banner: &str) -> WallRead {
        let account = account_room(
            self.settings,
            self.path,
            self.host,
            self.lane,
            self.who.harness.as_deref().and_then(Harness::parse),
            self.env.now_secs,
        );
        let read = |resets: Option<String>| WallRead { account, resets };
        if account != "room" {
            return read(None);
        }
        let Some(key) = reset::key(banner) else {
            return read(reset::clause(banner).then(|| "unresolved".to_owned()));
        };
        let now = self.env.now_secs;
        let Some(zone) = (lanes::Readers::kernel().zone)(key.zone.as_deref()) else {
            return read(Some("unresolved".to_owned()));
        };
        if !matches!(key.day, reset::Day::Dated { .. }) {
            return read(None);
        }
        match reset::epoch(&key, now, &zone) {
            None => read(Some("unresolved".to_owned())),
            Some(at) if at > now => read(Some(agent_runtime::clock::iso_utc(at))),
            Some(_) => read(None),
        }
    }

    fn live(&self, state: &str) -> Error {
        refused(
            "lane-live",
            &[
                ("item", self.item()),
                ("state", state),
                ("window", &self.window()),
            ],
        )
    }

    fn delivery_cycle(
        &self,
        delivery: &ops::Delivery,
    ) -> &std::result::Result<state::CycleRow, String> {
        self.delivery_cycle.get_or_init(|| {
            if let Some(cycle) = ops::cycle::current_cycle(self.lane, self.phase)
                && (self.r.delivery.is_none() || cycle.get("delivery_phase").is_some())
                && let Some(key) = state::DeliveryKey::cycle(cycle, self.who.repo.as_deref())
                && &key.request() == delivery
            {
                return Ok(state::CycleRow {
                    cycle: cycle.clone(),
                    lines: vec![ops::cycle::line_of(self.item(), cycle)],
                    notes: Vec::new(),
                });
            }
            crate::ops::cycle::recorded(
                self.settings,
                self.gh,
                self.path,
                self.lane,
                delivery,
                self.env.now_secs,
            )
        })
    }

    fn cycle_unrecorded(&self, cause: &str) -> Error {
        refused(
            "cycle-unrecorded",
            &[("item", self.item()), ("cause", cause)],
        )
    }

    fn requested_delivery(&self) -> Option<ops::Delivery> {
        self.r
            .delivery
            .clone()
            .map(|delivery| delivery.with_repo(self.who.repo.as_deref()))
    }

    fn matches_requested(
        &self,
        held: &state::DeliveryKey,
        requested: &ops::Delivery,
    ) -> Result<bool> {
        let (
            state::DeliveryIdentity::Commit { commit: admitted },
            ops::Delivery::Commit { commit },
        ) = (&held.identity, requested)
        else {
            return Ok(&held.request() == requested);
        };
        if let Some(repo) = &self.who.repo {
            if !repo.eq_ignore_ascii_case(&held.repo) {
                return Ok(false);
            }
            if commit.eq_ignore_ascii_case(admitted) {
                return Ok(true);
            }
        }
        let row = self
            .delivery_cycle(requested)
            .as_ref()
            .map_err(|cause| self.cycle_unrecorded(cause))?;
        Ok(state::DeliveryKey::cycle(&row.cycle, self.who.repo.as_deref()).as_ref() == Some(held))
    }

    fn require_terminal_consumer_notices(&self, ground: &Ground) -> Result<()> {
        if !matches!(
            ground,
            Ground::Keep(_)
                | Ground::DoneCleanup(_)
                | Ground::Held(state::CloseGround::NoLanding { .. })
        ) && let Some(proof) = self.delivery_proof.borrow().as_ref()
        {
            terminal_consumer_notices(
                self.settings,
                self.gh,
                proof,
                self.merge_repositories.is_some(),
            )?;
        }
        Ok(())
    }

    fn landing_delivery(&self) -> Option<ops::Delivery> {
        self.delivery_proof
            .borrow()
            .as_ref()
            .map(|proof| proof.key.request())
            .or_else(|| self.requested_delivery())
    }

    fn named_delivery(&self) -> Option<bool> {
        self.delivery_proof
            .borrow()
            .as_ref()
            .map_or_else(|| Some(self.r.delivery.is_some()), |proof| proof.named)
    }

    fn infer_delivery(&self, ground: &Ground, completed: bool) -> Result<()> {
        if self.landing_delivery().is_some()
            || matches!(
                ground,
                Ground::Held(_) | Ground::Keep(_) | Ground::DoneCleanup(_)
            )
        {
            return Ok(());
        }
        let delivery_wait = self.parked_delivery_wait();
        let own_wait = own_wait(self.lane, self.who.repo.as_deref());
        if let Some(cycle) = ops::cycle::current_cycle(self.lane, self.phase)
            && let Some(key) = state::DeliveryKey::cycle(cycle, self.who.repo.as_deref())
            && let Some(at) = ops::cycle::merged_stamp(cycle)
            && (!delivery_wait || own_wait.as_ref() == Some(&key))
        {
            self.delivery_proof.replace(Some(state::DeliveryProof {
                key,
                phase: self.phase.unwrap_or(ops::cycle::PhaseWindow::Unread),
                at: Some(at),
                named: Some(false),
            }));
            return Ok(());
        }
        if !(delivery_wait || completed && !self.lane.carried.is_empty()) {
            // A relaunch keeps the pull request its park waited on as
            // `pending_pr`: that one counts once GitHub reads it merged in
            // this phase.
            if let Some(own) = own_wait
                && let state::DeliveryIdentity::Pr { pr } = own.identity
                && let Some(phase) = self.phase.filter(|phase| !phase.needs_attempt_proof())
                && let Some(landing) = self.terminal_landing(phase, Some((&own.repo, pr)))?
            {
                self.delivery_proof.replace(Some(state::DeliveryProof {
                    key: state::DeliveryKey::pull(&landing.repo, landing.pr),
                    phase,
                    at: Some(landing.at),
                    named: Some(false),
                }));
            }
            return Ok(());
        }
        let Some(phase) = self.phase else {
            if delivery_wait {
                return Err(refused("delivery-phase-unread", &[("item", self.item())]));
            }
            return Ok(());
        };
        if phase.needs_attempt_proof() {
            return Err(refused("delivery-phase-unproved", &[("item", self.item())]));
        }
        if let Some(landing) = self.terminal_landing(phase, None)? {
            self.delivery_proof.replace(Some(state::DeliveryProof {
                key: state::DeliveryKey::pull(&landing.repo, landing.pr),
                phase,
                at: Some(landing.at),
                named: Some(false),
            }));
        }
        Ok(())
    }

    fn parked_delivery_wait(&self) -> bool {
        ops::cycle::parked_pull_wait(self.lane)
    }

    fn proved_delivery(
        &self,
        repo: Option<&str>,
        pr: u64,
        named: bool,
    ) -> Result<state::DeliveryProof> {
        let missing = || refused("merge-proof-missing", &[("item", self.item())]);
        let repo = repo.ok_or_else(missing)?;
        let phase = self
            .phase
            .ok_or_else(|| refused("delivery-phase-unread", &[("item", self.item())]))?;
        let landing = self
            .terminal_landing(phase, Some((repo, pr)))?
            .filter(|landing| phase.contains(landing.at))
            .ok_or_else(missing)?;
        Ok(state::DeliveryProof {
            key: state::DeliveryKey::pull(&landing.repo, landing.pr),
            phase,
            at: Some(landing.at),
            named: Some(named),
        })
    }

    fn terminal_landing(
        &self,
        phase: ops::cycle::PhaseWindow,
        exact: Option<(&str, u64)>,
    ) -> Result<Option<ops::cycle::TerminalLanding>> {
        let mut defaults;
        let repos = if let Some(repos) = self.merge_repositories {
            repos
        } else {
            let primary = crate::repo::of_lane(None, &self.settings.roots.project).ok();
            defaults = self.settings.reads.watched(primary.as_deref());
            defaults.retain(|repo| repo.contains('/'));
            &defaults
        };
        let gh = crate::watch::github::handle(self.gh);
        ops::cycle::terminal_landing(
            &gh,
            self.lane,
            repos,
            self.who.repo.as_deref(),
            phase,
            exact,
            crate::watch::github::TerminalMergeSource::Live,
        )
    }

    fn merge_delivery(&self) -> Option<ops::Delivery> {
        self.landing_delivery().or_else(|| {
            if self.retry_close.is_some() {
                return None;
            }
            ops::cycle::current_cycle(self.lane, self.phase)
                .and_then(ops::Delivery::from_cycle_value)
                .map(|delivery| delivery.with_repo(self.who.repo.as_deref()))
        })
    }

    /// The close stops the session before releasing its worktree. A standing
    /// worktree therefore needs affirmative close-out evidence. The merge
    /// must also belong to the current session, including a named delivery.
    fn merged_and_done(&self) -> Result<MergeClose> {
        if self.close_attempt.borrow().is_some() {
            return Ok(MergeClose::Proven);
        }
        let Some(delivery) = self.merge_delivery() else {
            return Ok(MergeClose::MergeProofMissing);
        };
        let pull = match &delivery {
            ops::Delivery::Pr {
                repo: Some(repo),
                pr,
            } => Some(state::BoxDelivery {
                repo: repo.clone(),
                pr: *pr,
            }),
            ops::Delivery::Pr { repo: None, .. } => return Ok(MergeClose::MergeProofMissing),
            ops::Delivery::Commit { .. } => None,
        };
        let replacement = if self.r.recover_close_out {
            let Some(ops::Delivery::Pr { .. }) = self.r.delivery else {
                return Ok(MergeClose::MergeProofMissing);
            };
            let Some(pull) = &pull else {
                return Ok(MergeClose::MergeProofMissing);
            };
            Some(pull)
        } else {
            None
        };
        let proof = pull
            .as_ref()
            .map_or(CloseOutProof::Unnamed, CloseOutProof::Named);
        if !self.confirmed_close_out(proof)? {
            return Ok(MergeClose::CloseOutOwed);
        }
        let landing = if let Some(replacement) = replacement {
            self.recovery_landed_at(self.lane, replacement)?
                .map(|_| AttemptLanding::Recovery)
        } else if self.r.delivery.is_some() || self.delivery_proof.borrow().is_some() {
            let row = self
                .delivery_cycle(&delivery)
                .as_ref()
                .map_err(|cause| self.cycle_unrecorded(cause))?;
            if matches!(delivery, ops::Delivery::Commit { .. })
                && let Some(cause) = row.notes.iter().find_map(|note| {
                    note.strip_prefix("cycle: merged-unread commit=")?
                        .split_once(" cause=")
                        .map(|(_, cause)| cause)
                })
            {
                return Err(self.cycle_unrecorded(cause));
            }
            self.merge_landing(&delivery, &row.cycle)
        } else {
            ops::cycle::current_cycle(self.lane, self.phase)
                .and_then(|cycle| self.merge_landing(&delivery, cycle))
        };
        let Some(landing) = landing else {
            return Ok(MergeClose::MergeProofMissing);
        };
        let delivery = self
            .delivery_cycle
            .get()
            .and_then(|cycle| cycle.as_ref().ok())
            .and_then(|row| state::DeliveryKey::cycle(&row.cycle, self.who.repo.as_deref()))
            .map_or(delivery, |key| key.request());
        self.close_attempt.replace(Some(state::CloseAttempt::merged(
            self.lane,
            self.phase,
            delivery,
            landing == AttemptLanding::Recovery,
            self.r.delivery.is_none() && self.retry_close.is_none(),
        )));
        Ok(MergeClose::Proven)
    }

    /// How `cycle`, the merge of `delivery`, authorizes the close: merged at
    /// or after the current attempt began, or merged earlier in the phase
    /// for a relaunch whose saved wait names that same pull request. Such a
    /// relaunch was brought back to finish close-out of its own merge, and
    /// the caller has already required close-out proof bound to the
    /// current attempt and this pull request.
    fn merge_landing(&self, delivery: &ops::Delivery, cycle: &Value) -> Option<AttemptLanding> {
        if super::stop::attempt_landed(self.lane, cycle) {
            return Some(AttemptLanding::Current);
        }
        let ops::Delivery::Pr {
            repo: Some(repo),
            pr,
        } = delivery
        else {
            return None;
        };
        (own_wait(self.lane, self.who.repo.as_deref()) == Some(state::DeliveryKey::pull(repo, *pr))
            && self
                .phase
                .filter(|phase| !phase.needs_attempt_proof())
                .zip(super::stop::merge_epoch(cycle))
                .is_some_and(|(phase, at)| phase.contains(at)))
        .then_some(AttemptLanding::Recovery)
    }

    fn confirmed_close_out(&self, proof: CloseOutProof<'_>) -> Result<bool> {
        let root = self.lane.mail_root.as_deref().unwrap_or("");
        let left = if self.hosted() {
            hosted::record_left_for(self.scripts, self.lane, proof)
        } else {
            hosted::left_locally_for(
                &self.settings.roots.project,
                &self.settings.state_dir,
                self.lane,
                proof,
            )
        };
        match left {
            HostAnswer::Gone => Ok(true),
            HostAnswer::Live(()) => Ok(false),
            HostAnswer::Unreadable { cause } if !self.hosted() => Err(refused(
                "state-unreadable",
                &[("item", self.item()), ("cause", &cause)],
            )),
            HostAnswer::Unreadable { cause } => Err(refused(
                if cause.split_whitespace().nth(1) == Some(hosted::BUSY) {
                    hosted::BUSY
                } else {
                    "worktree-read-failed"
                },
                &[("item", self.item()), ("root", root), ("cause", &cause)],
            )),
        }
    }

    fn recover_legacy_delivery(
        &self,
        members: &state::LaneMembers,
        cause: &'static str,
    ) -> Result<state::DeliveryProof> {
        let refuse = || refused(cause, &[("item", self.item())]);
        let Some(ops::Delivery::Pr {
            repo: Some(repo),
            pr,
        }) = self
            .requested_delivery()
            .filter(|_| self.r.recover_close_out && self.r.landing.is_none())
        else {
            return Err(refuse());
        };
        let delivery = state::BoxDelivery { repo, pr };
        let key = state::DeliveryKey::pull(&delivery.repo, pr);
        if members.cycle.as_ref().is_some_and(|row| {
            state::DeliveryKey::cycle(&row.cycle, Some(&delivery.repo)).as_ref() != Some(&key)
        }) || !self.confirmed_close_out(CloseOutProof::Named(&delivery))?
        {
            return Err(refuse());
        }
        let mut original = self.lane.clone();
        for key in ["cycle", "pending_pr", "parked"] {
            original.extra.remove(key);
        }
        let at = self
            .recovery_landed_at(&original, &delivery)?
            .ok_or_else(refuse)?;
        self.legacy_recovery
            .replace(Some(state::CloseAttempt::merged(
                self.lane,
                self.phase,
                key.request(),
                true,
                false,
            )));
        Ok(state::DeliveryProof {
            key,
            phase: self.phase.unwrap_or(ops::cycle::PhaseWindow::Unread),
            at: Some(at),
            named: Some(true),
        })
    }

    fn recovery_landed_at(
        &self,
        lane: &Lane,
        delivery: &state::BoxDelivery,
    ) -> Result<Option<u64>> {
        let phase = lane
            .extra
            .get(state::PHASE_SINCE)
            .and_then(Value::as_str)
            .and_then(agent_runtime::clock::epoch_secs);
        let session = lane
            .session_since
            .as_deref()
            .and_then(agent_runtime::clock::epoch_secs);
        let Some((phase, session)) = phase.zip(session) else {
            return Ok(None);
        };
        let merged = crate::watch::github::recovered_merge_at(
            &self.settings.roots.project,
            lane,
            self.phase,
            delivery,
        )?;
        Ok(merged.filter(|at| (phase..session).contains(at)))
    }

    /// An ask the lane holds unanswered refuses the close: the answer would
    /// reach the session the close ends. A mailbox that cannot be read
    /// refuses too ([`Self::unread`]).
    fn refuse_ask(&self) -> Result<()> {
        // A park on the lane's own ask reads it in its judge. The answer
        // reaches the relaunched session.
        if self.park().is_some_and(|wait| wait.ask.is_some()) {
            return Ok(());
        }
        self.no_open_ask(self.open_ask()?)
    }

    fn no_open_ask(&self, ask: Option<String>) -> Result<()> {
        match ask {
            None => Ok(()),
            Some(ask) => Err(refused(
                "ask-unanswered",
                &[("item", self.item()), ("ask", &ask)],
            )),
        }
    }

    /// [`Self::refuse_ask`] on a full close, passed for a mailbox in a
    /// sandbox its provider no longer lists ([`Unread::listed`]), which no
    /// session can answer from: `true`, with its `host-absent mail-status=`
    /// note.
    fn refuse_ask_unless_gone(
        &self,
        notes: &mut Vec<String>,
        journal_root: Option<&str>,
    ) -> Result<bool> {
        let read =
            || lane_operation::pending_ask(&self.settings.lane_mail_cli, self.lane, journal_root);
        let read = if self.keep() {
            read()
        } else {
            hosted::read_close_mail(
                || {
                    self.close_reads
                        .borrow_mut()
                        .sandbox(self.scripts, self.lane)
                },
                read,
            )
        };
        match read {
            Ok(ask) => {
                self.no_open_ask(ask)?;
                Ok(false)
            }
            Err(Unread::Gone { cause }) => {
                let status = cause.split_whitespace().next().unwrap_or_default();
                notes.push(format!("host-absent mail-status={status}"));
                Ok(true)
            }
            Err(stopped @ Unread::Stopped { .. })
                if self.caps.park == ParkKind::Verb
                    && (journal_root.is_some() || hosted::mail_root(self.lane).is_ok()) =>
            {
                self.mail_guard.set(true);
                self.close_reads
                    .borrow_mut()
                    .defer_ask(self.lane, journal_root, stopped);
                Ok(false)
            }
            Err(unread) => Err(self.unread(unread)),
        }
    }

    /// The oldest ask the lane's mailbox holds unanswered; a mailbox that
    /// cannot be read refuses.
    fn open_ask(&self) -> Result<Option<String>> {
        lane_operation::pending_ask(&self.settings.lane_mail_cli, self.lane, None)
            .map_err(|unread| self.unread(unread))
    }

    /// The refusal of a box that did not read: `host-busy` with its step,
    /// which the caller asks again, else `mail-read-failed` with the cause.
    /// A sandbox gone is the caller's to pass where it can; one that cannot
    /// refuses it as a failed read.
    fn unread(&self, unread: Unread) -> Error {
        match unread {
            Unread::Busy { step } => {
                refused(hosted::BUSY, &[("item", self.item()), ("step", step)])
            }
            Unread::Gone { cause } | Unread::Stopped { cause, .. } | Unread::Failed { cause } => {
                refused(
                    "mail-read-failed",
                    &[("item", self.item()), ("cause", &cause)],
                )
            }
        }
    }

    /// The hosted harness ended: a Copilot lane on a provider that captures
    /// its pane first gets `C-c` and `/exit` through the provider's input,
    /// so it writes its session totals, and needs no stop where that ends
    /// it; otherwise the provider's stop, then its pane read exited within
    /// the close bound. A lane that exits in its window is stopped by the
    /// close's own effect, after its exit (`stop.rs` `finish`).
    fn host_stop(&self, notes: &mut Vec<String>) -> Result<()> {
        if self.lane.exits_in_window() {
            return Ok(());
        }
        if self.who.harness.as_deref() == Some("copilot")
            && self.caps.pane == PaneKind::Verb
            && self.copilot_exit()?
        {
            return Ok(());
        }
        match self.provider_stop(notes)? {
            Some(processes) => self.await_exit(Some(processes)),
            None => Ok(()),
        }
    }

    /// Copilot's own exit through the provider's input, where the provider
    /// reads it running: `C-c`, then `/exit` as the input file's text, then
    /// the exit wait. `false` is a lane that did not exit within the bound,
    /// or whose input the provider refused, left to the provider's stop.
    fn copilot_exit(&self) -> Result<bool> {
        match hosted::status(self.scripts, self.host, self.item(), "copilot") {
            Ok(hosted::HostStatus::Running) => {}
            Ok(hosted::HostStatus::Exited) => return Ok(true),
            Err(cause) => {
                return Err(refused(
                    "pane-read-failed",
                    &[("item", self.item()), ("cause", &cause)],
                ));
            }
        }
        Ok(hosted::send_copilot_exit(
            self.scripts,
            self.host,
            self.item(),
            &self.settings.state_dir,
        ) && self.await_exit(None).is_ok())
    }

    /// The lane's pane read exited within the close bound
    /// (`ORCH_LANE_CLOSE_SECS`), counted from now, after the stop returned:
    /// its provider's status and capture where the kind captures its pane,
    /// the recorded local pane otherwise; a pane gone reads exited. A lane
    /// with neither has nothing to wait on. An unjudged reading waits on,
    /// a hosted Pi pane between turns among them; a read that fails, the
    /// provider's status or its capture, refuses `pane-read-failed`.
    fn await_exit(&self, processes: Option<u32>) -> Result<()> {
        let pane = self.lane.launch.as_ref().and_then(|l| l.pane.clone());
        if pane.is_none() && self.caps.pane != PaneKind::Verb {
            return Ok(());
        }
        let socket = self.socket.as_deref();
        let read = || match lanes::judge(self.settings, self.path, self.lane, socket, None) {
            LaneState::Exited | LaneState::Gone => Some(Ok(())),
            LaneState::Unreadable { cause } => Some(Err(refused(
                "pane-read-failed",
                &[("item", self.item()), ("cause", &cause)],
            ))),
            LaneState::Unjudged { cause }
                if self.caps.status == Status::Verb
                    && cause.starts_with("harness-probe-failed") =>
            {
                Some(Err(refused(
                    "pane-read-failed",
                    &[("item", self.item()), ("cause", &cause)],
                )))
            }
            LaneState::Unjudged { .. }
            | LaneState::Walled { .. }
            | LaneState::Asking
            | LaneState::RateLimitSwitch
            | LaneState::Working
            | LaneState::Idle { .. } => None,
        };
        if let Some(answer) = agent_runtime::effects::poll_until(
            self.clock,
            self.settings.close_grace.get()?,
            EXIT_POLL,
            read,
        ) {
            return answer;
        }
        let harness = self.who.harness.as_deref().unwrap_or("unknown");
        let count = processes.map(|p| p.to_string()).unwrap_or_default();
        let pane = pane.as_deref().unwrap_or("");
        Err(refused(
            "exit-timeout",
            &[
                ("item", self.item()),
                ("harness", harness),
                ("pane", pane),
                ("processes", &count),
            ],
        ))
    }

    /// The provider's stop: the count of processes it signalled, or `None`
    /// where [`read_stop`] skips it, or its refusal.
    fn provider_stop(&self, notes: &mut Vec<String>) -> Result<Option<u32>> {
        let harness = self.who.harness.as_deref().ok_or_else(|| {
            refused(
                "harness-unsupported",
                &[("item", self.item()), ("harness", "unknown")],
            )
        })?;
        let answer = hosted::stop_answer(self.scripts, self.host, self.item(), harness);
        match read_stop(answer, self.keep()) {
            StopRead::Stopped(processes) => Ok(Some(processes)),
            StopRead::Skipped(cause) => {
                notes.push(format!(
                    "stop-skipped item={} harness={harness} cause={cause}",
                    self.item()
                ));
                Ok(None)
            }
            StopRead::Refused(key, fields) => {
                let mut all = vec![("item", self.item()), ("harness", harness)];
                all.extend(fields.iter().map(|(name, value)| (*name, value.as_str())));
                Err(refused(key, &all))
            }
        }
    }

    fn word(&self, word: Word, status: Option<LaneStatus>) -> Closed {
        Closed {
            item: self.item().to_owned(),
            word,
            status,
            state: None,
            notes: Vec::new(),
            observation: None,
            effect: None,
        }
    }

    fn request(
        &self,
        ground: Ground,
        landing: &Landing,
        retry_close: Option<String>,
        checklist_pending: Option<bool>,
    ) -> CloseOwnedResources {
        let mut identity = self.r.identity.clone();
        identity.mail_guard = self.mail_guard.get();
        identity.close_attempt = self.close_attempt.borrow().clone();
        identity.retry_close = retry_close;
        identity.replace_preservation = self.replace_preservation.map(str::to_owned);
        identity.checklist_pending = checklist_pending;
        identity.box_gap_comment = landing.comment.clone();
        identity.delivery_proof = self.delivery_proof.borrow().clone();
        identity.legacy_delivery_recovery = self.legacy_recovery.borrow().clone();
        identity.close_completion = self.prechecked.and_then(TerminalState::verdict);
        let (terminal, no_landing, ended) = match ground {
            Ground::Terminal(t) => (Some(t), None, None),
            Ground::Exited => (None, None, None),
            Ground::DoneCleanup(target) => {
                identity.done_sandbox = Some(target);
                (None, None, None)
            }
            Ground::Held(held) => match held {
                state::CloseGround::Terminal { verdict, source } => {
                    (Some(Terminal { verdict, source }), None, None)
                }
                state::CloseGround::NoLanding {
                    reason,
                    source,
                    interrupt,
                    park,
                } => (
                    None,
                    Some(NoLanding {
                        reason,
                        source,
                        interrupt,
                        park,
                    }),
                    None,
                ),
                state::CloseGround::Ended { source } => (None, None, Some(Ended { source })),
                state::CloseGround::DoneCleanup { target } => {
                    identity.done_sandbox = Some(target);
                    (None, None, None)
                }
                state::CloseGround::Exited => (None, None, None),
            },
            Ground::Ended(source) => (
                None,
                None,
                Some(Ended {
                    source: source.to_owned(),
                }),
            ),
            Ground::Keep(park) => (
                None,
                Some(NoLanding {
                    reason: "keep-sandbox".to_owned(),
                    source: "close-lane".to_owned(),
                    interrupt: true,
                    park,
                }),
                None,
            ),
        };
        CloseOwnedResources {
            item: self.item().to_owned(),
            terminal,
            no_landing,
            ended,
            identity: Some(identity),
            cycle: landing.cycle.clone(),
            disposed: landing.disposed.clone(),
            box_gap: landing.box_gap.clone().map(|note| state::CloseBoxGap {
                note,
                comment_at_confirmation: "not-attempted".to_owned(),
            }),
            box_gap_delivery: landing.box_gap_delivery.clone(),
            box_check_delivery: landing.box_check_delivery.clone(),
        }
    }

    fn admit_before_checklist(
        &self,
        ground: &Ground,
        landing: &Landing,
        check_boxes: bool,
    ) -> Result<()> {
        if matches!(ground, Ground::Keep(_) | Ground::DoneCleanup(_)) {
            return Ok(());
        }
        if self.close_attempt.borrow().is_none() {
            self.close_attempt
                .replace(Some(state::CloseAttempt::independent(self.lane)));
        }
        let retry = self.retry_close.map(str::to_owned);
        let mut close_request = self.request(ground.clone(), landing, retry, Some(true));
        if check_boxes
            && let Some(ops::Delivery::Pr {
                repo: Some(repo),
                pr,
            }) = self.landing_delivery()
        {
            close_request.box_check_delivery = Some(state::BoxDelivery { repo, pr });
        }
        let request = Request::CloseOwnedResources(Box::new(close_request));
        let applied =
            super::lane_operation::apply_request(self.path, &request, self.env, self.locking)?;
        let Report::CloseOwnedResources(close) = applied.report else {
            unreachable!("close-owned-resources reports its intent");
        };
        let intent = match close.effect {
            agent_runtime::journal::Effect::Persisted { intent }
            | agent_runtime::journal::Effect::Reconciled { intent } => intent,
            agent_runtime::journal::Effect::Supersedes { intent } => {
                let Request::CloseOwnedResources(request) = request else {
                    unreachable!("a close reports a close request");
                };
                let run =
                    super::Run::new(self.path, self.settings, self.env, self.locking, self.clock)?;
                let superseded = super::supersede_launch(&run, &request, &intent.id)?;
                let Report::RecordOutcome(outcome) = superseded.report else {
                    unreachable!("superseding a launch records its close");
                };
                outcome.intent
            }
        };
        self.admitted_intent.replace(Some(intent.id));
        Ok(())
    }

    /// The one close transition on `ground` and its effect, read by the
    /// outcome it recorded; the landing's comment is posted once the record
    /// reads done.
    fn persist(&self, ground: Ground, landing: Landing) -> Result<Closed> {
        let retry = self
            .retry_close
            .filter(|_| self.close_attempt.borrow().is_some())
            .map(str::to_owned);
        self.persist_with_retry(ground, landing, retry)
    }

    fn persist_with_retry(
        &self,
        ground: Ground,
        landing: Landing,
        retry_close: Option<String>,
    ) -> Result<Closed> {
        let close_reads = self.close_reads.take();
        let admitted = self.admitted_intent.borrow().clone().or(retry_close);
        let checklist_done = self.admitted_intent.borrow().is_some().then_some(false);
        let request = Request::CloseOwnedResources(Box::new(self.request(
            ground,
            &landing,
            admitted,
            checklist_done,
        )));
        let Landing { notes, .. } = landing;
        let applied =
            super::lane_operation::apply_request(self.path, &request, self.env, self.locking)?;
        let effected = super::run_configured(&request, &applied.report, || {
            let mut run =
                super::Run::new(self.path, self.settings, self.env, self.locking, self.clock)?;
            run.close_reads = close_reads;
            Ok(run)
        })?;
        let mut closed = self.word(Word::Unconfirmed, Some(self.lane.status));
        closed.notes = notes;
        let mut comment = None;
        if let Some(Effected::Recorded(recorded)) = &effected
            && let Report::RecordOutcome(outcome) = &recorded.report
        {
            let intent = &outcome.intent;
            closed.observation = intent.observation.clone();
            closed.status = outcome.lane.as_ref().map(|l| l.status);
            if let Some(skipped) = intent.observation.as_ref().and_then(|observation| {
                observation["host_stop"]
                    .as_str()
                    .filter(|word| word.starts_with("stop-skipped "))
            }) && !closed.notes.iter().any(|note| note == skipped)
            {
                closed.notes.push(skipped.to_owned());
            }
            closed.word = match (intent.open(), intent.outcome) {
                (true, _) => Word::Unconfirmed,
                (false, agent_runtime::protocol::Outcome::Confirmed) => match closed.status {
                    Some(LaneStatus::Stopped) => Word::Stopped,
                    Some(_) | None => Word::Closed,
                },
                (false, _) => Word::Failed,
            };
            if outcome.recorded_now && outcome.reconciled.is_none() && closed.word == Word::Closed {
                let members = state::LaneMembers::of(self.path, intent)?;
                if let (Some(gap), Some(owed)) = (members.box_gap, members.box_gap_comment) {
                    if !closed.notes.contains(&gap.note) {
                        closed.notes.push(gap.note);
                    }
                    comment = Some(owed);
                }
            }
        }
        if closed.word == Word::Failed
            && let Some(observation) = closed.observation.as_ref()
            && let Some(key) = observation["mail_guard_refusal"].as_str()
        {
            let (key, name, field) = match key {
                "ask-unanswered" => ("ask-unanswered", "ask", "ask"),
                hosted::BUSY => (hosted::BUSY, "step", "mail_step"),
                _ => ("mail-read-failed", "cause", "mail_detail"),
            };
            if let Some(value) = observation[field].as_str() {
                return Err(refused(key, &[("item", self.item()), (name, value)]));
            }
        }
        if let Some(refused) = closed
            .observation
            .as_ref()
            .and_then(|o| o.get("base"))
            .and_then(Value::as_str)
            .filter(|base| base.starts_with("refused "))
        {
            closed.notes.push(format!("base-follow {refused}"));
        }
        if let Some(comment) = comment {
            closed.notes.push(post_gap(self.settings, &comment));
        }
        closed.effect = effected;
        Ok(closed)
    }

    // --- the park ---------------------------------------------------------------

    /// The provider asked without effect whether it can stop the sandbox it
    /// will later start: a provider without the stop-sandbox and start pair
    /// refuses with the absent-verb status.
    fn park_check(&self) -> Result<()> {
        if self.host == "local" {
            return Err(refused(
                "park-refused",
                &[("item", self.item()), ("reason", "local")],
            ));
        }
        match hosted::stop_sandbox(
            self.scripts,
            self.host,
            self.item(),
            true,
            hosted::READ_BOUND,
        ) {
            Ok(()) => Ok(()),
            Err(SandboxStopError::Asked(Asked::Failed(cause)))
                if cause.starts_with(hosted::BUSY) =>
            {
                Err(refused(
                    hosted::BUSY,
                    &[("item", self.item()), ("step", "stop-sandbox-check")],
                ))
            }
            Err(
                SandboxStopError::Asked(Asked::Failed(cause) | Asked::Unknown(cause))
                | SandboxStopError::TeardownBusy(cause),
            ) => Err(refused(
                "park-refused",
                &[
                    ("item", self.item()),
                    ("reason", "provider-unsupported"),
                    ("host", self.host),
                    ("cause", &cause),
                ],
            )),
        }
    }

    fn park_refused(&self, reason: &str, fields: &[(&str, &str)]) -> Error {
        let mut all = vec![("item", self.item()), ("reason", reason)];
        all.extend_from_slice(fields);
        refused("park-refused", &all)
    }

    /// The one reading that admits a park, made before anything is
    /// signalled: the provider's check, the ask it names the lane's oldest
    /// open one, the pull request open on the lane's own head and branch (a
    /// queue park) or the dependency open in a watched repository, a head
    /// read from the worktree pushed to its sandbox's `origin`, no stash, the lane's
    /// clean-status record bound to that head, and for a queue park the
    /// merge queue holding it, or auto-merge armed with GitHub reading it
    /// CLEAN, and the github skill's reducer silent on it. A park the record
    /// owes (`owed`, its judged head) reads its sandbox for nothing: its
    /// check, ask, head and clean status were judged when its mark was
    /// written and no session can have moved them since; its sandbox stop is
    /// the provider's own answer to the check. What GitHub holds can move,
    /// so every read of it is made again, the head match against the
    /// judged head among them.
    fn park_judge(&self, wait: &ParkWait, owed: Option<String>) -> Result<ParkLane> {
        if owed.is_none() {
            self.park_check()?;
        }
        if let Some(ask) = wait.ask.as_ref().filter(|_| owed.is_none()) {
            let open = self.open_ask()?;
            if open.as_deref() != Some(ask.as_str()) {
                return Err(self.park_refused(
                    "ask-not-open",
                    &[("ask", ask), ("open", open.as_deref().unwrap_or("none"))],
                ));
            }
        }
        let gh = crate::watch::github::handle(self.gh);
        // A lane that parks is hosted, and a hosted launch records the
        // repository it names.
        let repo = crate::repo::of_lane(self.who.repo.as_deref(), &self.settings.roots.project)
            .map_err(|unread| {
                self.park_refused("repo-unresolved", &[("cause", &unread.to_string())])
            })?;
        let until_repo = wait.until_repo.as_ref().map(|r| r.to_ascii_lowercase());
        if let Some(until) = &until_repo
            && !self.settings.reads.watched([repo.as_str()]).contains(until)
        {
            return Err(self.park_refused("repo-unwatched", &[("repo", until)]));
        }
        let target = match wait.until_pr {
            Some(n) => Some((n, until_repo.clone().unwrap_or_else(|| repo.clone()))),
            None => wait.pr.map(|n| (n, repo.clone())),
        };
        let pull = match target {
            Some((number, target_repo)) => {
                let pull = self.park_pull(&gh, &target_repo, number)?;
                if pull.state != "OPEN" {
                    return Err(self.park_refused(
                        "pr-not-open",
                        &[("pr", &number.to_string()), ("state", &pull.state)],
                    ));
                }
                Some(pull)
            }
            None => None,
        };
        // A queue park's pull request is the lane's own; a dependency park
        // and an ask park read none of its checks.
        let queue = pull.as_ref().filter(|_| wait.until_pr.is_none());
        // An owed park's head, branch and clean status were judged when its
        // mark was written; a pull request's head branch cannot change, so
        // only its head is matched again.
        let (head, branch, source) = match owed {
            Some(head) => (head, None, "park-owed"),
            None => {
                let (head, branch, source) = self.worktree_head(queue)?;
                (head, Some(branch), source)
            }
        };
        let pr = wait.pr.unwrap_or_default().to_string();
        if let Some(pull) = queue {
            if let Some(branch) = &branch
                && pull.head_ref_name != *branch
            {
                return Err(self.park_refused(
                    "pr-branch-mismatch",
                    &[
                        ("pr", &pr),
                        ("branch", &pull.head_ref_name),
                        ("branch-source", source),
                    ],
                ));
            }
            if pull.head_ref_oid != head {
                return Err(self.park_refused(
                    "pr-head-mismatch",
                    &[("pr", &pr), ("branch-source", source)],
                ));
            }
        }
        if let Some(branch) = &branch {
            self.clean_status(&head, branch, source)?;
        }
        if let Some(pull) = queue {
            let queued =
                pull.is_in_merge_queue || matches!(pull.merge_queue_entry, Nullable::Present(_));
            if !queued {
                if !matches!(pull.auto_merge_request, Nullable::Present(_)) {
                    return Err(self
                        .park_refused("not-armed", &[("pr", &pr), ("head", &pull.head_ref_oid)]));
                }
                if pull.merge_state_status != "CLEAN" {
                    return Err(self.park_refused(
                        "merge-state",
                        &[("pr", &pr), ("state", &pull.merge_state_status)],
                    ));
                }
            }
            self.reducer_silent(&repo, &pr)?;
        }
        Ok(ParkLane {
            item: self.item().to_owned(),
            head,
            repo,
            hold: wait.hold,
            pr: wait.pr,
            until_pr: wait.until_pr,
            until_repo,
            ask: wait.ask.clone(),
            reservation: None,
            owed: false,
        })
    }

    /// The lane's head and branch for a park judged in full, and where they
    /// were read: a head read from the worktree is the sandbox's alone until
    /// its remote-tracking ref names it, since the park would strand it with
    /// the agent that can push it stopped. Once stash absence is known, a
    /// queue park can take an unread head from the pull request.
    fn worktree_head(&self, queue: Option<&ParkPull>) -> Result<(String, String, &'static str)> {
        let root = self.lane.mail_root.as_deref().unwrap_or("");
        let evidence = hosted::park_worktree(self.scripts, self.host, self.item(), root)
            .map_err(|cause| self.park_refused("worktree-unread", &[("cause", &cause)]))?;
        match (evidence, queue) {
            (ParkWorktree::Stash(stash), _) => {
                Err(self.park_refused("unpushed", &[("stash", &stash)]))
            }
            (ParkWorktree::Head(Some(read)), _) => {
                let pushed = read.pushed();
                let WorktreeHead {
                    head,
                    branch,
                    remote,
                } = read;
                if !pushed {
                    return Err(self.park_refused(
                        "unpushed",
                        &[
                            ("head", &head),
                            ("remote", remote.as_deref().unwrap_or("absent")),
                        ],
                    ));
                }
                Ok((head, branch, "worktree"))
            }
            (ParkWorktree::Head(None), None) => Err(self.park_refused("worktree-unread", &[])),
            (ParkWorktree::Head(None), Some(pull)) => {
                match self.recorded_branch() {
                    Some(branch) => Ok((pull.head_ref_oid.clone(), branch, "workflow-state")),
                    None => Err(self
                        .park_refused("worktree-unread", &[("branch-source", "workflow-state")])),
                }
            }
        }
    }

    /// The lane's clean-status record bound to `head` on `branch`, read
    /// through the provider's `cat`.
    fn clean_status(&self, head: &str, branch: &str, source: &str) -> Result<()> {
        let root = self.lane.mail_root.as_deref().unwrap_or("");
        let path = format!("{root}/tmp/park-status.json");
        let clean = match hosted::fetch(self.scripts, self.host, self.item(), &path) {
            HostAnswer::Live(text) => text,
            HostAnswer::Gone => {
                let cause = format!("missing {path}");
                return Err(self.park_refused("clean-status-unread", &[("cause", &cause)]));
            }
            HostAnswer::Unreadable { cause } => {
                return Err(self.park_refused("clean-status-unread", &[("cause", &cause)]));
            }
        };
        let clean: Value = serde_json::from_str(&clean).unwrap_or(Value::Null);
        let bound = clean.get("head").and_then(Value::as_str) == Some(head)
            && clean.get("branch").and_then(Value::as_str) == Some(branch)
            && clean.get("porcelain").and_then(Value::as_str) == Some("")
            && clean
                .get("at")
                .and_then(Value::as_str)
                .is_some_and(|at| !at.is_empty());
        if !bound {
            return Err(self.park_refused("clean-status-invalid", &[("branch-source", source)]));
        }
        Ok(())
    }

    /// The judged head of the park this record owes for `wait`, the one
    /// reading that says a park is owed: the record's mark asks the same
    /// wait, its dependency repository in the lower case the judge records.
    /// A mark carrying no head owes nothing, and its park is judged in full.
    fn owed(&self, wait: &ParkWait) -> Option<String> {
        let mark = self.lane.extra.get(state::PARK_OWED)?;
        let mark: OwedPark = serde_json::from_value(mark.clone()).ok()?;
        let asked = ParkWait {
            until_repo: wait.until_repo.as_ref().map(|r| r.to_ascii_lowercase()),
            ..wait.clone()
        };
        (mark.wait == asked).then_some(mark.head)
    }

    /// A stopped record's park, judged in full, recorded owed with its judged
    /// head before its sandbox stop: a stop that fails then leaves the park
    /// for the watch to complete, never a kept sandbox.
    fn owe_park(&self, park: &ParkLane) -> Result<()> {
        let owed = ParkLane {
            owed: true,
            ..park.clone()
        };
        super::lane_operation::apply_request(
            self.path,
            &Request::ParkLane(owed),
            self.env,
            self.locking,
        )?;
        Ok(())
    }

    /// The pull request's state, head, arm, merge state and queue
    /// membership, in one GraphQL read.
    fn park_pull(&self, gh: &crate::verify::Gh, repo: &str, number: u64) -> Result<ParkPull> {
        let pr = number.to_string();
        let failed = |cause: &str| {
            self.park_refused(
                "pr-read-failed",
                &[("pr", &pr), ("repo", repo), ("cause", cause)],
            )
        };
        let (owner, name) = repo.split_once('/').ok_or_else(|| failed("repo-shape"))?;
        let query = "query=query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { state headRefOid headRefName autoMergeRequest { enabledAt } mergeStateStatus isInMergeQueue mergeQueueEntry { position } } } }";
        let owner = format!("owner={owner}");
        let name = format!("name={name}");
        let number = format!("number={pr}");
        let args = [
            "api", "graphql", "-f", query, "-F", &owner, "-F", &name, "-F", &number,
        ];
        let stdout = match gh.run("park-pull", &args, None) {
            Ok(Answer::Printed { stdout, .. }) => stdout,
            Ok(Answer::Failed(failed_call)) => return Err(failed(&failed_call.detail())),
            Err(unrun) => return Err(failed(&unrun.detail())),
        };
        let answer: ParkPullAnswer =
            serde_json::from_slice(&stdout).map_err(|_| failed("payload-unparsed"))?;
        match answer.data.repository {
            Nullable::Present(repository) => match repository.pull_request {
                Nullable::Present(pull) => Ok(pull),
                Nullable::Absent | Nullable::Null => Err(failed("pr-absent")),
            },
            Nullable::Absent | Nullable::Null => Err(failed("repo-absent")),
        }
    }

    /// The branch the item's own workflow state recorded, for a queue park
    /// whose remote Git read failed.
    #[allow(
        clippy::disallowed_methods,
        reason = "the park's fallback read of the item's own recorded branch, a read it acts on nothing by"
    )]
    fn recorded_branch(&self) -> Option<String> {
        let path = state::item_path(&self.settings.state_dir, self.item());
        let snapshot = state::load(&path).ok().flatten()?;
        snapshot
            .doc
            .get("branch")
            .and_then(Value::as_str)
            .filter(|b| !b.is_empty())
            .map(str::to_owned)
    }

    /// The github skill's reducer silent on the pull request: no open thread,
    /// no standing objection, no disarmed or stale-review line. Its silence
    /// is no approval, which CLEAN or the queue proves.
    #[allow(
        clippy::disallowed_methods,
        reason = "the park's one run of the github skill's reducer through the one runner, its repository named"
    )]
    fn reducer_silent(&self, repo: &str, pr: &str) -> Result<()> {
        let reducer = match std::env::var_os("OVERSEE_WATCH_PR_WATCH") {
            Some(path) if !path.is_empty() => std::path::PathBuf::from(path),
            Some(_) | None => self
                .settings
                .roots
                .project
                .join(".agents/skills/github/scripts/pr-watch.sh"),
        };
        if !reducer.is_file() {
            return Err(self.park_refused(
                "reducer-missing",
                &[("path", &reducer.display().to_string())],
            ));
        }
        let env = [("GH_REPO", std::ffi::OsStr::new(repo))];
        let out = agent_runtime::host::run_tagged_in(
            "close",
            "pr-watch",
            &reducer,
            "park-reducer",
            &[pr],
            agent_runtime::host::Place {
                cwd: Some(&self.settings.roots.project),
                env: &env,
            },
            std::time::Duration::from_secs(120),
        )
        .map_err(|e| {
            self.park_refused("reducer-failed", &[("pr", pr), ("cause", &e.to_string())])
        })?;
        match out.status.code() {
            Some(0) => Ok(()),
            Some(1) => {
                let kinds: Vec<String> = agent_runtime::host::stdout_text(&out)
                    .lines()
                    .filter_map(|l| {
                        let mut f = l.split('\t');
                        (f.next() == Some(pr)).then(|| f.nth(1).unwrap_or("").to_owned())
                    })
                    .collect();
                let kinds = if kinds.is_empty() {
                    "unlisted".to_owned()
                } else {
                    kinds.join(",")
                };
                Err(self.park_refused("attention", &[("pr", pr), ("kinds", &kinds)]))
            }
            code => Err(self.park_refused(
                "reducer-failed",
                &[
                    ("pr", pr),
                    (
                        "exit",
                        &code.map_or_else(|| out.status.to_string(), |c| c.to_string()),
                    ),
                ],
            )),
        }
    }

    /// The sandbox stop and the record it earns, from a lane whose harness
    /// is gone and whose window is closed: the record reads stopped, so a
    /// stop that fails or answers without its line refuses with the record
    /// stopped, and only the confirmed line records parked.
    fn park_sandbox(&self, park: &ParkLane, notes: Vec<String>) -> Result<Closed> {
        stop_for_park(self.scripts, self.host, self.item())?;
        let applied = super::lane_operation::apply_request(
            self.path,
            &Request::ParkLane(park.clone()),
            self.env,
            self.locking,
        )?;
        let mut closed = self.word(Word::Parked, Some(LaneStatus::Parked));
        closed.notes = notes;
        if let Report::ParkLane(parked) = &applied.report {
            closed.observation = parked
                .lane
                .extra
                .get("parked")
                .map(|p| json!({"parked": p}));
        }
        Ok(closed)
    }
}

fn stop_for_park(scripts: &Path, host: &str, item: &str) -> Result<()> {
    match hosted::stop_sandbox(scripts, host, item, false, hosted::CLOSE_BOUND) {
        Ok(()) => Ok(()),
        Err(SandboxStopError::TeardownBusy(cause)) => Err(refused(
            hosted::TEARDOWN_BUSY,
            &[("item", item), ("cause", &cause)],
        )),
        Err(SandboxStopError::Asked(Asked::Failed(cause))) if cause.starts_with(hosted::BUSY) => {
            Err(refused(
                hosted::BUSY,
                &[("item", item), ("step", "stop-sandbox")],
            ))
        }
        Err(SandboxStopError::Asked(Asked::Failed(cause) | Asked::Unknown(cause))) => Err(refused(
            "park-failed",
            &[
                ("item", item),
                ("session", "ended"),
                ("status", "stopped"),
                ("park", "owed"),
                ("cause", &cause),
            ],
        )),
    }
}

/// The cause word a refusal carries, for a note that names it.
fn cause_word(error: &Error) -> String {
    let text = error.to_string();
    text.split_whitespace()
        .find_map(|w| w.strip_prefix("cause="))
        .unwrap_or_else(|| error.key())
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{hosted, stop_for_park};
    use crate::provider::Failure;
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::{ExitStatus, Output};
    use std::time::Duration;

    #[test]
    fn park_stop_allows_a_provider_answer_after_the_read_bound() {
        hosted::NEXT_PROVIDER_CALL.set(Some(|host, args, _, bound, _| {
            assert_eq!(host, "fleet");
            assert_eq!(args, ["stop-sandbox", "--item", "KEN-1"]);
            if Duration::from_secs(121) > bound {
                return Err(Failure::Unanswered("fixture deadline elapsed".to_owned()));
            }
            assert_eq!(bound, Duration::from_secs(900));
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: b"sandbox-stopped item=KEN-1\n".to_vec(),
                stderr: Vec::new(),
            })
        }));
        stop_for_park(Path::new("."), "fleet", "KEN-1").unwrap();
        assert!(hosted::NEXT_PROVIDER_CALL.take().is_none());
    }
}
