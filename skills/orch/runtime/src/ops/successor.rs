//! What an overseer adds to the hand-over's choice (agent-runtime's
//! `controller::successor`): the fleet's ground it walks on, the default
//! handoff and the takeover brief a controller opens on ([`brief`]'s, for
//! every launch of one), and the snapshot writer's open-lane-asks line.

use std::path::Path;

use agent_runtime::clock::{epoch_secs, iso_utc};
use agent_runtime::controller::Overseer;
use agent_runtime::controller::handoff::{self, Opener};
use agent_runtime::controller::successor::{self as choice, Choosing, Ground, HeadroomReset};
use agent_runtime::controller::transition::{OverseerExpected, RequestTransfer, TransferRequested};
use agent_runtime::controller::views::{MarkKind, Record};
use agent_runtime::harness::Harness;
use agent_runtime::settings::{AccountSettings, Judged};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::marker::CONTEXT_RECORD;
use crate::ops::accounts;
use crate::watch::overseer::ResetReading;
use crate::watch::{context, mail, overseer};
use agent_runtime::accounts::walk::WalkRequest;
use agent_runtime::accounts::{Naming, PickRequest};

use crate::settings::Settings;

/// The handoff a controller is pointed at where its launch names no other.
pub const HANDOFF: &str = "tmp/handoffs/OVERSEER-HANDOFF.md";

/// The brief a controller opens on: the takeover workflow with the overseer
/// handoff at `handoff`, in the form `harness` opens on, Pi on its skill
/// command.
pub fn brief(harness: Harness, handoff: &str) -> String {
    const TAKEOVER: &str = ".agents/skills/orch/workflows/oversee-takeover.md";
    let takeover = format!(
        "Read .agents/skills/orch/SKILL.md and follow {TAKEOVER} with the overseer handoff at {handoff}"
    );
    match harness {
        Harness::Pi => {
            format!("/skill:orch follow {TAKEOVER} with the overseer handoff at {handoff}")
        }
        Harness::Claude | Harness::Copilot => takeover,
        Harness::Codex => format!(
            "{takeover}. Keep the watch inside this turn as described in \
             .agents/skills/orch/references/codex-runtime.md § Standing watch. Start the numbered \
             follow with unified exec (exec_command) and a 600-second process deadline. \
             Immediately poll its session_id with write_stdin, empty chars and yield_time_ms 300000. \
             On each return read the mailbox and handle all new watch log lines. Poll the same \
             session again while it runs. On exit or deadline, re-arm from the next unhandled line. \
             Keep the turn open between polls."
        ),
    }
}

/// What an overseer adds to a controller start or transfer that names no
/// handoff or brief: the default handoff, and the takeover brief naming it,
/// a file in the fleet state's `intents/` named by its own checksum, so the
/// same brief is one file however often it is asked. The request names the
/// file at once; the caller writes it ([`HeldBrief::write`]) only once the
/// request's intent stands, so a refusal writes nothing. The hand-over holds
/// no default of its own and refuses `brief-missing`; these are the
/// overseer's. A harness outside the four is refused by its name first,
/// since no brief is spelled for it. A pending that names no repository
/// takes the item repository: a start's own watch words' first `--repo`
/// ([`words_repo`]), else the watch's flags record ([`watch_repo`]):
/// `oversee-watch.flags` beside the fleet state, which stays after the
/// watch stops.
pub fn overseer_defaults(
    request: &mut crate::ops::Request,
    path: &Path,
) -> Result<Option<HeldBrief>> {
    let (pending, brief_file, watch) = match request {
        crate::ops::Request::RequestTransfer(r) => (&mut r.successor, &mut r.brief_file, None),
        crate::ops::Request::StartController(r) => {
            (&mut r.controller, &mut r.brief_file, r.watch.as_deref())
        }
        _ => return Ok(None),
    };
    let handoff = pending
        .handoff
        .get_or_insert_with(|| HANDOFF.to_owned())
        .clone();
    if pending.repo().is_none()
        && let Some(repo) = match watch.and_then(words_repo) {
            Some(repo) => Some(repo),
            None => watch_repo(path)?,
        }
    {
        pending
            .extra
            .insert(agent_runtime::controller::REPO_KEY.to_owned(), repo.into());
    }
    if brief_file.is_some() {
        return Ok(None);
    }
    let Some(word) = pending.harness.as_deref() else {
        return Ok(None);
    };
    let text = format!("{}\n", brief(Harness::named(word)?, &handoff));
    let file = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("intents")
        .join(format!(
            "overseer-{}.brief",
            agent_runtime::record::cksum(text.as_bytes())
        ));
    *brief_file = Some(file.clone());
    Ok(Some(HeldBrief { file, text }))
}

/// The item repository a start's watch words name: the value after their
/// first `--repo`, the pair oversee.md writes the item repository in. It
/// wins over the record, which a fleet's first start has none of, or an
/// earlier watch on another repository left.
fn words_repo(words: &[String]) -> Option<String> {
    let at = words.iter().position(|word| word == "--repo")?;
    words.get(at + 1).cloned()
}

/// The item repository the fleet's watch was started for: the first of the
/// repositories its flags record beside the fleet state names (oversee.md
/// § 4). None before a watch recorded any. A record that cannot be read
/// refuses, never reads as none.
fn watch_repo(path: &Path) -> Result<Option<String>> {
    use crate::watch::claim;
    let flags = claim::read_flags(&claim::Paths::of(path)?)?;
    Ok(flags.and_then(|flags| flags.repos.into_iter().next()))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows plant the watch's flags record the defaults read"
)]
mod defaults_tests {
    use super::*;
    use crate::watch::claim::{FLAGS_FILE, StartFlags};

    #[test]
    fn a_controller_takes_the_watchs_item_repository_unless_its_request_names_one() {
        // (row, the recorded watch's repositories, the start's watch words'
        // `--repo` values, the request's repo, the repo after)
        type Row<'a> = (
            &'a str,
            Option<&'a [&'a str]>,
            Option<&'a [&'a str]>,
            Option<&'a str>,
            Option<&'a str>,
        );
        let rows: [Row; 5] = [
            (
                "flags",
                Some(&["owner/item", "owner/other"]),
                None,
                None,
                Some("owner/item"),
            ),
            (
                "named",
                Some(&["owner/item"]),
                Some(&["owner/words"]),
                Some("owner/named"),
                Some("owner/named"),
            ),
            ("no-flags", None, None, None, None),
            (
                "words-no-flags",
                None,
                Some(&["owner/item", "owner/other"]),
                None,
                Some("owner/item"),
            ),
            (
                "words-over-stale-flags",
                Some(&["owner/earlier"]),
                Some(&["owner/item"]),
                None,
                Some("owner/item"),
            ),
        ];
        for (row, repos, words, named, expected) in rows {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(agent_runtime::record::FLEET_FILE_NAME);
            if let Some(repos) = repos {
                let flags = StartFlags {
                    interval: 60,
                    max_loops: 0,
                    since: None,
                    repos: repos.iter().map(|repo| (*repo).to_owned()).collect(),
                };
                std::fs::write(
                    dir.path().join(FLAGS_FILE),
                    serde_json::to_vec(&flags).unwrap(),
                )
                .unwrap();
            }
            // The watch words that
            // ../../../workflows/oversee.md § Controller start and adoption
            // writes: the program, `watch run --file`, the cadence, `--since`
            // and one `--repo` pair per repository.
            let words = words.map(|repos| {
                let mut words: Vec<String> = [
                    "/abs/orch-runtime",
                    "watch",
                    "run",
                    "--file",
                    "/abs/state.json",
                    "--interval",
                    "240",
                    "--since",
                    "2026-01-01T00:00:00Z",
                ]
                .map(str::to_owned)
                .to_vec();
                for repo in repos {
                    words.extend(["--repo".to_owned(), (*repo).to_owned()]);
                }
                words
            });
            let mut request = crate::ops::Request::StartController(Box::new(
                serde_json::from_value(json!({
                    "controller": {"harness": "claude", "repo": named},
                    "watch": words,
                }))
                .unwrap(),
            ));
            overseer_defaults(&mut request, &path).unwrap();
            let crate::ops::Request::StartController(start) = request else {
                unreachable!("the defaults keep the request's operation");
            };
            assert_eq!(start.controller.repo(), expected, "{row}");
        }
    }
}

/// The takeover brief [`overseer_defaults`] named, to write once the
/// request's intent stands.
pub struct HeldBrief {
    file: std::path::PathBuf,
    text: String,
}

impl HeldBrief {
    /// Write the brief as a private staged file renamed over its name.
    #[allow(
        clippy::disallowed_methods,
        reason = "the overseer's takeover brief's one writer: its own staged file renamed over the brief its checksum names"
    )]
    pub fn write(&self) -> Result<()> {
        let held = |e: std::io::Error| agent_runtime::Error::io("write-brief", &self.file, e);
        let dir = self.file.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir).map_err(held)?;
        let staged = dir.join(format!(".overseer-brief.{}", std::process::id()));
        std::fs::write(&staged, &self.text)
            .and_then(|()| std::fs::rename(&staged, &self.file))
            .map_err(held)?;
        Ok(())
    }
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// The hand-over's choice read with orch's settings: the account judge's
/// over `accounts` ([`Settings::accounts_now`]), the launch's posture, the
/// hand-over's preference and the overseer's wall mark.
fn choosing<'a>(settings: &'a Settings, accounts: &'a Judged<AccountSettings>) -> Choosing<'a> {
    Choosing {
        accounts: accounts::env(settings, accounts),
        launch: &settings.launch,
        controller: &settings.controller,
        wall_minutes: &settings.marks.wall_minutes,
        omit_accounts: &[],
    }
}

/// The fleet at `path` read whole, each member through its type, as orch's
/// verbs read their own record before the choice reads the controller's
/// member alone: a record whose other members do not read is never walked
/// on. `None` where no record stands; the view's refusal is its own.
#[allow(
    clippy::disallowed_methods,
    reason = "the successor's one read of its own fleet, before the choice reads its member"
)]
fn read_whole(path: &Path) -> Result<Option<Result<crate::state::FleetState>>> {
    Ok(crate::state::load(path)?.map(|snapshot| snapshot.view(path)))
}

/// The overseer's additions to a choice's reply: the default handoff where
/// the pending names none, and the brief it opens on (`null` where the walk
/// chose none).
fn with_overseer_brief(mut reply: Value) -> Value {
    let pending = reply.get_mut("successor").filter(|s| s.is_object());
    let opens_on = pending.map(|pending| {
        if pending.get("handoff").is_none_or(Value::is_null) {
            pending["handoff"] = json!(HANDOFF);
        }
        let handoff = pending["handoff"].as_str().unwrap_or(HANDOFF).to_owned();
        pending
            .get("harness")
            .and_then(Value::as_str)
            .and_then(Harness::parse)
            .map(|harness| brief(harness, &handoff))
    });
    reply["brief"] = json!(opens_on.flatten());
    reply
}

/// The `successor` verb: the hand-over's choice for the fleet at `path` on
/// the fleet's ground (each entry's host through the provider, every pick
/// with the fleet's seats and lanes' live charges), with the overseer's
/// default handoff and its takeover brief.
#[allow(
    clippy::disallowed_methods,
    reason = "the kernel host for the judge's occupancy read, which acts on nothing"
)]
pub fn successor(
    settings: &Settings,
    path: &Path,
    predecessor: Option<&str>,
    mark: Option<MarkKind>,
    cwd: &Path,
    handoff: Option<&str>,
    now: u64,
) -> Result<Value> {
    let fleet = if predecessor.is_some() {
        read_whole(path)?.transpose()?
    } else {
        None
    };
    let host = crate::ops::Host::kernel();
    let mut walk = |request: &WalkRequest| {
        accounts::walk(settings, path, &host, None, request, now)
            .map_err(agent_runtime::Error::from)
    };
    let mut pick = |request: &PickRequest, judge_host: Option<&str>| {
        accounts::pick_fleet(
            settings,
            path,
            &host,
            judge_host,
            None,
            request,
            Naming::Judge,
            now,
        )
    };
    let accounts = Judged {
        read: Ok(settings.accounts_now()?.accounts),
    };
    let mut reply = choice::successor(
        &choosing(settings, &accounts),
        path,
        predecessor,
        mark,
        cwd,
        handoff,
        Ground {
            walk: &mut walk,
            pick: &mut pick,
        },
        now,
    )?;
    if mark == Some(MarkKind::Headroom)
        && let Some(standing) = fleet.as_ref().and_then(|fleet| fleet.overseer.as_ref())
        && let Some(record) = Record::read(Some(standing))
        && Some(record.predecessor_name().as_str()) == predecessor
        && record.harness == Some(Harness::Claude)
        && serde_json::to_value(record.expected()).ok().as_ref() == Some(&reply["expected"])
        && let Some(reading) = reset_context(settings, &record, standing, now)
        && let Some(session) = reading.session_id.as_deref()
        && let Some(context) = reading.context_arg()
        && let Ok(marks) =
            overseer::record_marks(settings, path, &record, Some(&context), None, None, now)
        && let Some(reset) = marks.headroom_reset(
            Harness::Claude,
            now,
            settings.controller.reset_wait_secs.get().unwrap_or(0),
        )
    {
        reset.include_in(&mut reply);
        if let Some(result) = reply.get_mut("headroom_reset") {
            result["session_id"] = json!(session);
            result["account"] = json!(record.account);
        }
    }
    Ok(with_overseer_brief(reply))
}

fn reset_context(
    settings: &Settings,
    record: &Record,
    standing: &Overseer,
    now: u64,
) -> Option<context::ContextRecord> {
    let path = mail::overseer_dir(&settings.roots.common).join(CONTEXT_RECORD);
    let context::Owned::Own(reading) = context::own(
        &path,
        record.session_rows.as_deref(),
        &record.terminal_key(),
        record.harness,
    ) else {
        return None;
    };
    let session = reading.session_id.as_deref().filter(|id| !id.is_empty())?;
    (standing
        .session_id
        .as_deref()
        .is_none_or(|id| id == session)
        && overseer::reset_context_fresh(&reading, &path, record, now))
    .then_some(reading)
}

#[derive(Deserialize)]
struct ResetChoice {
    expected: OverseerExpected,
    headroom_reset: ResetIdentity,
}

#[derive(Deserialize)]
struct ResetIdentity {
    resets_at: String,
    session_id: String,
    account: String,
}

fn saved_wait(file: &Path) -> Result<ResetChoice> {
    let bad = |cause: &str| Error::Request {
        path: file.to_path_buf(),
        cause: cause.to_owned(),
    };
    let text = std::fs::read_to_string(file).map_err(|error| bad(&error.to_string()))?;
    let response: Value = serde_json::from_str(&text).map_err(|error| bad(&error.to_string()))?;
    let result = &response["result"];
    if response["protocol"] != "orch-runtime-v1"
        || response["ok"] != true
        || result["headroom_reset"]["action"] != "wait"
        || !result["successor"].is_null()
        || !HeadroomReset::complete_walk(result)
    {
        return Err(bad("expected a successful headroom wait choice"));
    }
    serde_json::from_value(result.clone()).map_err(|error| bad(&error.to_string()))
}

fn wait_reading(settings: &Settings, path: &Path, choice: &ResetChoice, now: u64) -> ResetReading {
    let fleet = match read_whole(path).and_then(|fleet| fleet.transpose()) {
        Ok(fleet) => fleet,
        Err(_) => return ResetReading::Unavailable("record-unavailable"),
    };
    let Some(standing) = fleet.as_ref().and_then(|fleet| fleet.overseer.as_ref()) else {
        return ResetReading::Stop("launch-changed");
    };
    let Some(record) = Record::read(Some(standing)) else {
        return ResetReading::Unavailable("record-unavailable");
    };
    let expected = &choice.headroom_reset;
    if record.harness != Some(Harness::Claude)
        || record.expected() != choice.expected
        || record.account.as_deref() != Some(&expected.account)
        || standing
            .session_id
            .as_ref()
            .is_some_and(|id| id != &expected.session_id)
        || record.exit_status.is_some()
    {
        return ResetReading::Stop("launch-changed");
    }
    let Some(reading) = reset_context(settings, &record, standing, now) else {
        return ResetReading::Unavailable("context-unavailable");
    };
    if reading.session_id.as_deref() != Some(&expected.session_id) {
        return ResetReading::Stop("launch-changed");
    }
    let Some(context) = reading.context_arg() else {
        return ResetReading::Unavailable("context-unavailable");
    };
    match overseer::record_marks(settings, path, &record, Some(&context), None, None, now) {
        Ok(marks) => marks.reset_reading(),
        Err(_) => ResetReading::Unavailable("marks-unavailable"),
    }
}

fn stop_wait(reason: &str) -> Value {
    json!({"action": "stop", "reason": reason})
}

fn check_wait(reading: ResetReading, now: u64, reset: u64, deadline: u64, interval: u64) -> Value {
    let reason = match reading {
        ResetReading::Room => return json!({"action": "room"}),
        ResetReading::Stop(reason) => return stop_wait(reason),
        ResetReading::AtMark(binding) if binding > deadline => {
            return stop_wait("binding-reset-far");
        }
        ResetReading::AtMark(_) => "account-at-mark",
        ResetReading::Unavailable(reason) => reason,
    };
    if now >= deadline {
        return stop_wait("deadline");
    }
    let next = if now < reset {
        reset
    } else {
        now.saturating_add(interval).min(deadline)
    };
    json!({
        "action": "pending", "reason": reason,
        "recheck_at": iso_utc(next), "recheck_epoch": next,
    })
}

#[cfg(test)]
mod reset_tests {
    use super::*;

    #[test]
    fn the_original_reset_bounds_every_recheck() {
        let reset = 2_000;
        let deadline = 2_600;
        let cases = [
            (
                1_999,
                ResetReading::AtMark(reset),
                "pending",
                "account-at-mark",
                Some(reset),
            ),
            (
                2_000,
                ResetReading::Unavailable("account-unavailable"),
                "pending",
                "account-unavailable",
                Some(2_020),
            ),
            (
                2_590,
                ResetReading::AtMark(reset),
                "pending",
                "account-at-mark",
                Some(deadline),
            ),
            (2_600, ResetReading::AtMark(reset), "stop", "deadline", None),
            (
                2_600,
                ResetReading::Unavailable("context-unavailable"),
                "stop",
                "deadline",
                None,
            ),
            (
                2_001,
                ResetReading::AtMark(8_000),
                "stop",
                "binding-reset-far",
                None,
            ),
            (
                2_001,
                ResetReading::Stop("context-due"),
                "stop",
                "context-due",
                None,
            ),
            (2_600, ResetReading::Room, "room", "", None),
        ];
        for (now, reading, action, reason, next) in cases {
            let reply = check_wait(reading, now, reset, deadline, 20);
            assert_eq!(reply["action"], action, "{now}: {reading:?}");
            assert_eq!(
                reply["reason"].as_str().unwrap_or_default(),
                reason,
                "{now}: {reading:?}"
            );
            assert_eq!(reply["recheck_epoch"].as_u64(), next, "{now}: {reading:?}");
        }
    }
}

/// The original Claude account's reading, with the next instant a quiet
/// fleet's Monitor needs to deliver.
pub fn headroom_reset(settings: &Settings, path: &Path, file: &Path, now: u64) -> Result<Value> {
    let choice = saved_wait(file)?;
    let reset = epoch_secs(&choice.headroom_reset.resets_at)
        .ok_or_else(|| refused("headroom-reset-unreadable", &[]))?;
    let bound = settings.controller.reset_wait_secs.get()?;
    if bound == 0 || reset.saturating_sub(now) > bound {
        return Ok(stop_wait("reset-outside-bound"));
    }
    let deadline = reset.saturating_add(bound);
    if now > deadline {
        return Ok(stop_wait("deadline"));
    }
    let reading = wait_reading(settings, path, &choice, now);
    let interval = settings.watch.get()?.mail_interval.as_secs().max(1);
    Ok(check_wait(reading, now, reset, deadline, interval))
}

/// The successor a model recovery opens for the recorded controller whose
/// pane `predecessor` names, the hand-over's own launch replayed, under the
/// overseer's default handoff where the record names none. A record orch
/// cannot read whole refuses `record-missing` here; no record at all is the
/// hand-over's own refusal.
pub fn recovery(settings: &Settings, path: &Path, predecessor: &str) -> Result<Value> {
    if let Some(Err(_)) = read_whole(path)? {
        return Err(refused(
            "record-missing",
            &[("path", &path.display().to_string())],
        ));
    }
    let mut reply = choice::recovery(&settings.launch, path, predecessor)?;
    if let Some(pending) = reply.get_mut("successor").filter(|s| s.is_object())
        && pending.get("handoff").is_none_or(Value::is_null)
    {
        pending["handoff"] = json!(HANDOFF);
    }
    Ok(reply)
}

/// The handoff State line naming the open lane asks; the snapshot writer
/// owns it, so a body's own spelling of it is replaced.
const ASKS_LINE: &str = "Open lane asks:";

/// One lane's open asks as its mailbox answered them, or the read that
/// failed with its cause: an unread mailbox is never a lane with no ask.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "read", rename_all = "kebab-case")]
pub enum LaneAsks {
    Read { lane: String, asks: Vec<OpenAsk> },
    Unread { lane: String, cause: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OpenAsk {
    pub id: String,
    pub text: String,
}

/// Every running lane's open asks, read from its own mailbox through the one
/// mailbox client (a hosted lane's through its record's host), never from a
/// controller's memory. A cloud session lane has no mailbox to read.
#[allow(
    clippy::disallowed_methods,
    reason = "the snapshot's one read of the fleet state, the running lanes whose mailboxes it lists"
)]
pub fn open_asks(settings: &Settings, path: &Path) -> Result<Vec<LaneAsks>> {
    let Some(snapshot) = crate::state::load(path)? else {
        return Err(refused(
            "record-missing",
            &[("path", &path.display().to_string())],
        ));
    };
    let lanes = super::lanes(path, &snapshot.doc)?;
    let mail = crate::mailbox::Mailbox::new(settings.lane_mail_cli.clone());
    let mut out = Vec::new();
    for lane in lanes
        .iter()
        .filter(|l| l.status == crate::state::LaneStatus::Running && !l.session_channel())
    {
        let Some(root) = lane.mail_root.as_deref().filter(|r| !r.is_empty()) else {
            out.push(LaneAsks::Unread {
                lane: lane.item.clone(),
                cause: "mail-root-missing".to_owned(),
            });
            continue;
        };
        let host = lane.host.as_deref().filter(|h| !h.is_empty());
        out.push(match mail.pending(&lane.item, Path::new(root), host) {
            Ok(envelopes) => LaneAsks::Read {
                lane: lane.item.clone(),
                asks: envelopes
                    .iter()
                    .filter(|e| e.kind() == "ask")
                    .map(|e| OpenAsk {
                        id: e.id.clone().unwrap_or_else(|| "unread".to_owned()),
                        text: e.text.clone().unwrap_or_default(),
                    })
                    .collect(),
            },
            Err(refusal) => LaneAsks::Unread {
                lane: lane.item.clone(),
                cause: refusal.to_string(),
            },
        });
    }
    Ok(out)
}

/// The State line the snapshot carries: each open ask by its id and lane,
/// `none` only where every running lane's mailbox answered with none, and
/// each mailbox that did not answer named with its cause.
fn asks_line(asks: &[LaneAsks]) -> String {
    let mut named = Vec::new();
    let mut unread = Vec::new();
    for lane in asks {
        match lane {
            LaneAsks::Read { lane, asks } => {
                named.extend(asks.iter().map(|a| format!("{} ({lane})", a.id)));
            }
            LaneAsks::Unread { lane, cause } => unread.push(format!("{lane} ({cause})")),
        }
    }
    let mut line = format!("{ASKS_LINE} ");
    match (named.is_empty(), unread.is_empty()) {
        (true, true) => line.push_str("none"),
        (false, _) => line.push_str(&named.join(", ")),
        (true, false) => {}
    }
    if !unread.is_empty() {
        if !named.is_empty() {
            line.push_str("; ");
        }
        line.push_str("unread for ");
        line.push_str(&unread.join(", "));
    }
    line
}

/// Which labeled record a Progress log line is, and the home it belongs
/// to: rulings and filing history in the fleet log, Verifying readings on
/// their tracker items. None for any other line.
fn progress_record(line: &str) -> Option<(&'static str, &'static str)> {
    let lead = line.trim_start_matches(['-', '*', ' ']);
    let word_end = |rest: &str| {
        rest.chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    };
    if lead.starts_with("Ruling:") || lead.starts_with("Rulings:") {
        return Some(("ruling", "fleet-log"));
    }
    let filed_colon = line.match_indices("Filed:").any(|(at, _)| {
        line[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    });
    let filed_id = line.match_indices(" filed").any(|(at, word)| {
        let id = line[..at].rsplit(' ').next().unwrap_or("");
        let tracker = id.split_once('-').is_some_and(|(team, n)| {
            !team.is_empty()
                && team.chars().all(|c| c.is_ascii_uppercase())
                && !n.is_empty()
                && n.chars().all(|c| c.is_ascii_digit())
        });
        let pr = id
            .strip_prefix('#')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        (tracker || pr) && word_end(&line[at + word.len()..])
    });
    if filed_colon || filed_id {
        return Some(("filing", "fleet-log"));
    }
    let boxed = line.match_indices("box ").any(|(at, word)| {
        let rest = &line[at + word.len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        digits > 0
            && ["failed", "passed"].iter().any(|v| {
                rest[digits..]
                    .strip_prefix(' ')
                    .and_then(|r| r.strip_prefix(v))
                    .is_some_and(word_end)
            })
    });
    if lead.starts_with("Verifying read:") || lead.starts_with("Verifying reads:") || boxed {
        return Some(("verifying", "tracker-item"));
    }
    None
}

/// The `handoff` verb's write: the hand-over's snapshot writer
/// (agent-runtime's `controller::handoff::write`) with the overseer's State
/// line naming every open lane ask the running lanes' mailboxes hold, and
/// its refusal of a labeled ruling, filing or Verifying record under
/// `## Progress log`, since each belongs elsewhere.
pub fn write_handoff(
    settings: &Settings,
    path: &Path,
    body: &Path,
    handoff: &Path,
    keep_prior: bool,
    env: &agent_runtime::journal::Env,
    locking: agent_runtime::record::Locking,
) -> Result<Value> {
    let asks = std::cell::RefCell::new(Vec::new());
    let amend = |text: &str| -> agent_runtime::Result<String> {
        let (amended, read) = amend_handoff(settings, path, text)?;
        *asks.borrow_mut() = read;
        Ok(amended)
    };
    let written = handoff::write(
        path,
        body,
        handoff,
        keep_prior,
        &Opener {
            misplaced: &progress_record,
            amend: &amend,
        },
        env,
        locking,
    )?;
    Ok(json!({
        "path": written.path,
        "generation": written.generation,
        "written_at": written.written_at,
        "bytes": written.bytes,
        "replaced_bytes": written.replaced_bytes,
        "asks": asks.into_inner(),
    }))
}

pub(super) fn prepare_recovery_handoff(
    path: &Path,
    request: &RequestTransfer,
    transfer: &TransferRequested,
    env: &agent_runtime::journal::Env,
    settings: Option<&Settings>,
) -> Result<Option<handoff::Prepared>> {
    let Some(recovery) = request.recovery.as_ref() else {
        return Ok(None);
    };
    let Some(prepared) = recovery.prepared.as_ref() else {
        return Ok(None);
    };
    let settings =
        settings.ok_or_else(|| refused("op-not-transition", &[("op", "request-transfer")]))?;
    let named = transfer
        .pending
        .handoff
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| refused("brief-missing", &[("field", "handoff")]))?;
    let snapshot = if named.is_absolute() {
        named.to_path_buf()
    } else {
        let cwd = transfer
            .pending
            .cwd
            .as_deref()
            .ok_or_else(|| refused("cwd-missing", &[]))?;
        Path::new(cwd).join(named)
    };
    let opener = Opener {
        misplaced: &progress_record,
        amend: &|text| amend_handoff(settings, path, text).map(|(amended, _)| amended),
    };
    Ok(Some(handoff::prepare_recovery(
        &prepared.handoff_body,
        &snapshot,
        transfer.generation,
        &json!({"launch": recovery.launch_identity(), "check": prepared.check}),
        &opener,
        env,
    )?))
}

fn amend_handoff(
    settings: &Settings,
    path: &Path,
    text: &str,
) -> agent_runtime::Result<(String, Vec<LaneAsks>)> {
    let asks = open_asks(settings, path).map_err(agent_runtime::Error::from)?;
    Ok((with_asks_line(text, &asks_line(&asks)), asks))
}

/// The snapshot with the State line: any line of the text spelling it is
/// dropped, and the generated one leads the first `## State` section, or a
/// new one ahead of the text where it has none.
fn with_asks_line(text: &str, line: &str) -> String {
    let mut out = String::new();
    let mut placed = false;
    for row in text.lines() {
        if row.starts_with(ASKS_LINE) {
            continue;
        }
        out.push_str(row);
        out.push('\n');
        if !placed && row.trim_end() == "## State" {
            out.push_str(line);
            out.push('\n');
            placed = true;
        }
    }
    if placed {
        out
    } else {
        format!("## State\n{line}\n\n{out}")
    }
}

#[cfg(test)]
mod handoff_tests {
    use super::write_handoff;
    use agent_runtime::journal::Env;
    use agent_runtime::record::{FLEET_FILE_NAME, Locking};
    use agent_runtime::settings::Roots;
    use serde_json::json;
    use std::fs;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plants the fleet and handoff inputs"
    )]
    fn the_handoff_reply_counts_installed_and_replaced_snapshot_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let fleet = root.join(FLEET_FILE_NAME);
        let body = root.join("body.md");
        let handoff = root.join("handoff.md");
        fs::write(&fleet, r#"{"controller":{"generation":1}}"#).unwrap();
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root),
                private_env: false,
            },
        )
        .unwrap();
        let env = Env {
            now_secs: 1,
            now_nanos: 1_000_000_000,
            nonce: 0,
            owner: None,
        };
        let mut previous_bytes = None;
        for text in ["## State\nRésumé ☀\n", "## State\nCafé ☕ is ready\n"] {
            fs::write(&body, text).unwrap();
            let reply = write_handoff(
                &settings,
                &fleet,
                &body,
                &handoff,
                false,
                &env,
                Locking::FLOCK,
            )
            .unwrap();
            let bytes = fs::metadata(&handoff).unwrap().len();
            assert_eq!(reply["bytes"], json!(bytes));
            assert_eq!(reply.get("replaced_bytes"), Some(&json!(previous_bytes)));
            previous_bytes = Some(bytes);
        }
    }
}
