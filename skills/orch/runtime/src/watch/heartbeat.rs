//! The heartbeat's body: the one periodic line, due every `max-loops ×
//! interval` seconds from the last heartbeat on the runner's own schedule,
//! and under it every `--repo`'s open pull requests, a Dependabot one
//! marked by the GitHub duty's `bot-fix` row; the account roster through
//! the accounts judge; the `verifying` lines of the verification duty's
//! last pass; the `owed` lines of the tracker duty's last pass with their
//! wall verdicts through the accounts judge's chooser; fresh launch
//! verdicts and file waits for queued items when the lane cap has room;
//! the standing tracker quota receipt; the reducer's attention; and one line
//! naming the open unblocked items no lane holds. The tracker, GitHub and
//! verification duties' slots supply its inventory. The queue verdicts
//! use live admission reads. The body hands back `next_due: None`, so
//! nothing it does moves its own due time.
//!
//! Ahead of the line stand the `lane-ended` lines of the lanes whose
//! harness ended while no read says their item ended (`watch::ended`), over
//! the tracker duty's open items and terminal reads. For them the body reads
//! the fleet state file, and asks `capabilities` of each provider host of an
//! item's latest `running` or `stopped` record and `list --json` of each
//! such host that declares `park=verb`.
//!
//! A read the body could not make (the open list, the roster) is its line
//! with `unread` in that place: the one periodic line is never dropped.
//! The owed list has the same word, `owed unread`, while the tracker duty
//! has read nothing: a standing tracker failure never reads as nothing
//! owed.
//!
//! The roster read also compares each account's status, verdict and
//! binding reset with the reading the baseline holds under its `account`
//! row: an `account` event ahead of the heartbeat line when one changed,
//! the row advanced after the line is durable. This body is the one duty
//! that reads the roster, so the comparison runs on the heartbeat's
//! cadence. A roster that could not be read is the pass's partial failure
//! and moves no row: the next readable pass compares against the last
//! reading, never against nothing.
//!
//! The roster is the listing under the machine's own retirement
//! statement, so a retired account keeps its figures in the roster and a
//! stated end its credential contradicts is a line under it.

use agent_runtime::intent::{EffectOp, Owner};
use agent_runtime::record::Locking;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::Error;
use crate::state::{self, FleetState, Lane};
use crate::verify::wire::Pull;
use agent_runtime::clock;

use crate::ops::Host;
use crate::ops::admission::{HeartbeatReads, ListedPull, narrow_published_holds};
use crate::ops::{Clis, accounts, lane};
use crate::settings::Settings;
use crate::watch::tracker::{OwedItem, Shared};
use crate::watch::verifying::Lines;
use crate::watch::{Body, Change, Event, Produced, Runner, Tick, ended, github};
use agent_runtime::accounts::{Naming, PickAnswer, PickRequest, ReadTime, Roster, text_or_dash};
use agent_runtime::harness::Harness;
use agent_runtime::journal::Env;

/// The host word of a lane record with no host.
const LOCAL: &str = "local";

/// What the duty runs with, fixed at registration.
pub struct Context {
    pub settings: Settings,
    /// The fleet state the owed verdicts' judge reads its seats and live
    /// charges from.
    pub path: PathBuf,
    /// The watch's `--max-loops`, `--interval` and `--since`, the line's
    /// own fields.
    pub max_loops: u32,
    pub interval: Duration,
    pub since: Option<String>,
    /// The `--repo` names whose open pull requests the body lists.
    pub repos: Vec<String>,
    /// The `gh` program the open list runs; `gh` on `PATH` in production.
    pub gh: PathBuf,
    pub shared: Shared,
    pub verifying: Lines,
    /// The stamp inputs and the lock policy of the notice retry's marks.
    pub locking: Locking,
    pub nonce: u32,
    pub owner: Option<Owner>,
}

pub fn body<'a>(ctx: Context) -> Body<'a> {
    with_recovery(None, ctx)
}

fn with_recovery<'a>(mut recovery: Option<String>, ctx: Context) -> Body<'a> {
    Box::new(move |tick: &Tick| Ok(run(&ctx, tick, recovery.take())))
}

/// Register the body on `runner`, replacing the runner's
/// placeholder: the three flags the line carries, `repos` the watch's
/// `--repo` names, `shared` the tracker and GitHub duties' slot,
/// `verifying` the verification duty's lines, `env` and `locking` the
/// notice retry's stamp and lock policy.
#[allow(
    clippy::too_many_arguments,
    reason = "the one registration line names each input the body has; a struct for them would be built on that line alone"
)]
pub fn register(
    runner: &mut Runner<'_>,
    path: &Path,
    settings: &Settings,
    interval: Duration,
    max_loops: u32,
    since: Option<String>,
    repos: Vec<String>,
    shared: Shared,
    verifying: Lines,
    env: &Env,
    locking: Locking,
    recovery: Option<String>,
) {
    let body = |ctx| with_recovery(recovery, ctx);
    runner.register(
        crate::schedule::Duty::Heartbeat,
        body(Context {
            settings: settings.clone(),
            path: path.to_path_buf(),
            max_loops,
            interval,
            since,
            repos,
            gh: PathBuf::from("gh"),
            shared,
            verifying,
            locking,
            nonce: env.nonce,
            owner: env.owner.clone(),
        }),
    );
}

/// A read that did not answer, said once on stderr for the launcher's
/// record of this run; the body's line names it `unread`.
fn note(what: &str, cause: &str) {
    let _ = writeln!(std::io::stderr(), "heartbeat-{what}-unread {cause}");
}

// --- the open pull requests ------------------------------------------------------------

pub(super) const OPEN_ROW: &str = "open-pr-idle";
const OPEN_UNREAD: &str = "Unread open pull requests for ";
const LANES_UNREAD: &str = "Fleet lane status unread";
const IDLE_BOUND: u64 = 12 * 60 * 60;
type Lanes<'a> = BTreeMap<&'a str, (&'a Lane, bool)>;

fn owns_pull(lane: &Lane, pull: &Pull, repo: &str, primary_repo: Option<&str>) -> bool {
    let recorded = github::recorded(lane);
    let recorded_repo = recorded.as_ref().map(|(repo, _)| repo.as_str());
    let lane_repo = lane.repo.as_deref().or(recorded_repo).or(primary_repo);
    let number = recorded
        .as_ref()
        .filter(|(known, _)| known.eq_ignore_ascii_case(repo))
        .map(|(_, n)| *n);
    let owner = repo.split('/').next().unwrap_or(repo);
    let here = |known: &str| known.eq_ignore_ascii_case(repo);
    (lane_repo.is_some_and(here) && github::lane_own(pull, &lane.item, owner, number))
        || lane.carried.iter().any(|item| {
            item.repo.as_deref().or(lane_repo).is_some_and(here)
                && github::lane_own(pull, &item.item, owner, None)
        })
}

fn open_lines(
    ctx: &Context,
    repo: &str,
    reads: &HeartbeatReads,
    lanes: Option<&Lanes<'_>>,
    bot_fix: &BTreeMap<String, String>,
    now: u64,
    idle: &mut Vec<String>,
) -> Vec<String> {
    let pulls = match reads.listing(&ctx.gh, repo) {
        Ok(pulls) => pulls,
        Err(cause) => {
            note("open-pulls", &format!("repo={repo} cause={cause}"));
            idle.push(format!("{OPEN_UNREAD}{repo}"));
            return vec![format!("{repo}\topen-prs unread")];
        }
    };
    if pulls.is_empty() {
        return vec![format!("{repo}\topen-prs empty")];
    }
    let mut lines = Vec::new();
    for ListedPull { pull, updated_at } in pulls.iter() {
        let number = pull.number;
        let key = format!("{repo}#{number}");
        let updated = updated_at.as_deref().and_then(super::tracker::stamp_epoch);
        let age = updated.and_then(|updated| now.checked_sub(updated));
        let primary = ctx.repos.first().map(String::as_str);
        let mut owners = lanes
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter(|(lane, _)| owns_pull(lane, pull, repo, primary));
        let (status, item, active, cause) = match (owners.next(), owners.next()) {
            (None, _) if lanes.is_none() => ("unread", "-", false, ""),
            (None, _) => ("none", "-", false, ""),
            (Some((lane, active)), None) => {
                let cause = if !active && lane.status.in_flight() {
                    " cause=lane-ended"
                } else {
                    ""
                };
                (lane.status.word(), lane.item.as_str(), *active, cause)
            }
            (Some((_, first)), Some((_, second))) => (
                "ambiguous",
                "-",
                *first || *second || owners.any(|(_, active)| *active),
                "",
            ),
        };
        let age_word = age.map_or_else(|| "unread".to_owned(), |age| format!("{age}s"));
        let facts = format!("idle={age_word} lane={status} item={item}{cause}");
        let row = match bot_fix.get(&key) {
            Some(alerts) => format!("{repo}\tbot-fix pr={number} alert={alerts}"),
            None => format!("{repo}\t{number}\t{}\t{}", pull.head.branch, pull.title),
        };
        lines.push(format!("{row}\t{facts}"));
        if lanes.is_some() && !active && age.is_some_and(|age| age >= IDLE_BOUND) {
            let row = format!("{key} {facts}");
            lines.push(format!("open-pr-idle {row}"));
            idle.push(row);
        }
    }
    lines
}

// --- the roster -------------------------------------------------------------------------

/// The baseline row kind each account's reading is kept under.
const ACCOUNT_ROW: &str = "account";

/// The account comparison over one listing: per
/// record the `status|verdict|resets` reading beside the row's
/// `status|verdict|resets|unmeasured`, an `account` event where the
/// status, the verdict or a passed reset changed from the row's, the row
/// advanced on every reading that differs. The first sighting is the
/// baseline and says nothing. An `unmeasured` verdict leaves the row on
/// the reading before it unless its status is `expired` or `retired`,
/// which need the operator, so each such status after a measured reading
/// is news. A reset is news once the reset the row holds has passed
/// (against the pass's wall, every reset written as one whole-second UTC
/// stamp) and the reading moved off it; one that
/// moved while still ahead is a different binding, not a reset; one no
/// date can read settles no reset and is noted. An account the listing
/// stops naming keeps its row.
fn check_accounts(listing: &Roster, tick: &Tick) -> (Vec<Event>, Vec<Change>) {
    let mut events = Vec::new();
    let mut changes = Vec::new();
    for record in &listing.rows {
        let key = record.key();
        let prior = tick
            .baseline
            .get(ACCOUNT_ROW, &key)
            .map(str::to_owned)
            .unwrap_or_default();
        let mut was = prior.splitn(4, '|');
        let was_status = was.next().unwrap_or_default();
        let was_verdict = was.next().unwrap_or_default();
        let was_resets = was.next().unwrap_or_default();
        let was_unmeasured = was.next().unwrap_or_default();
        let status = record.status.clone();
        let verdict = record.verdict.clone();
        let resets = text_or_dash(&record.raw, "binding_resets_at");
        let mut unmeasured = if was_unmeasured.is_empty() {
            "-"
        } else {
            was_unmeasured
        };
        if verdict == "unmeasured" {
            if status != "expired" && status != "retired" {
                continue;
            }
            unmeasured = status.as_str();
        }
        let row = format!("{status}|{verdict}|{resets}|{unmeasured}");
        if prior == row {
            continue;
        }
        changes.push(Change::Set {
            kind: ACCOUNT_ROW.to_owned(),
            identity: key.clone(),
            value: row,
        });
        if prior.is_empty() {
            continue;
        }
        let mut change = Vec::new();
        if was_status != status {
            change.push("status");
        }
        if was_verdict != verdict {
            change.push("headroom");
        }
        if was_resets != "-" && was_resets != resets {
            match clock::epoch_secs(was_resets) {
                Some(reset_epoch) => {
                    if reset_epoch <= tick.wall {
                        change.push("reset");
                    }
                }
                None => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "account-reset-unparsed account={key} binding_resets_at={was_resets}"
                    );
                }
            }
        }
        if change.is_empty() {
            continue;
        }
        events.push(Event::Account {
            fields: record.fields(),
            change: change.join(","),
            was_status: was_status.to_owned(),
            was_verdict: was_verdict.to_owned(),
        });
    }
    (events, changes)
}

// --- the owed verdict ------------------------------------------------------------------------

/// The verdict of one host, harness and model, judged on that host's
/// listing and the accounts judge's chooser (`ops::accounts::pick_fleet`):
/// an account to spend is `queue`; no account, some walled, is `dated`
/// until the earliest reset the judge names; anything else, an unjudged
/// pick among it, is `unjudged`, never a verdict.
fn wall_verdict(
    ctx: &Context,
    host: &Host,
    listings: &mut BTreeMap<String, Option<Roster>>,
    owed: &OwedItem,
    time: ReadTime<'_>,
) -> String {
    let unjudged = format!("verdict=unjudged harness={}", owed.harness);
    // The item's host as recorded, `local` included: the judge reads a
    // local item on this machine's listing whatever provider is set.
    let listing = listings.entry(owed.host.clone()).or_insert_with(|| {
        accounts::roster_in_fleet(&ctx.settings, Some(&owed.host), time, &ctx.path)
            .map_err(|cause| note("accounts", &cause))
            .ok()
    });
    let Some(listing) = listing else {
        return unjudged;
    };
    // A harness none of the four, or a model whose provider nothing bills,
    // spends no account a listing bills.
    let harness = Harness::parse(&owed.harness);
    let (Some(harness), Some(billed)) = (harness, harness.and_then(|h| h.billed(&owed.model)))
    else {
        return "verdict=queue".to_owned();
    };
    // A roster whose provider read failed is partial: an account the
    // provider holds may bill this pick, so the pick judges it, asking the
    // provider again.
    if listing.provider_failure.is_none() && !listing.bills(billed, harness.pool(&owed.model)) {
        return "verdict=queue".to_owned();
    }
    let request = PickRequest {
        model: (owed.model != "-").then(|| owed.model.clone()),
        ..PickRequest::new(harness)
    };
    match accounts::pick_fleet(
        &ctx.settings,
        &ctx.path,
        host,
        Some(&owed.host),
        None,
        &request,
        Naming::Judge,
        time,
    ) {
        PickAnswer::Lane(_) => "verdict=queue".to_owned(),
        PickAnswer::None {
            walled,
            walled_resets_at,
            ..
        } if walled > 0 => format!(
            "verdict=dated harness={} until={}",
            owed.harness,
            walled_resets_at.unwrap_or_else(|| "-".to_owned())
        ),
        PickAnswer::None { .. } => unjudged,
        PickAnswer::Unjudged { cause } => {
            note(
                "pick",
                &format!("host={} harness={} {cause}", owed.host, owed.harness),
            );
            unjudged
        }
        // A grant pool nobody measured is no verdict; a named-lane answer
        // never reaches a chooser's request.
        PickAnswer::ProviderUnmeasured { .. }
        | PickAnswer::Unbilled { .. }
        | PickAnswer::Walled(_)
        | PickAnswer::Reserved(_)
        | PickAnswer::Retired { .. }
        | PickAnswer::Excluded(_)
        | PickAnswer::Unmeasured(_)
        | PickAnswer::CloudRepoUnset(_)
        | PickAnswer::NoRecord => unjudged,
    }
}

/// The `owed` line: the record's fields, then the verdict,
/// a merged delivery or a queue verdict needing no account read.
fn owed_line(
    ctx: &Context,
    host: &Host,
    listings: &mut BTreeMap<String, Option<Roster>>,
    owed: &OwedItem,
    time: ReadTime<'_>,
) -> String {
    let verdict = match &owed.delivery {
        Some(delivery) => format!("verdict=merged {delivery}"),
        None if owed.harness == "-" => "verdict=queue".to_owned(),
        None => wall_verdict(ctx, host, listings, owed, time),
    };
    format!(
        "owed {} state={} priority={} lane={} {verdict}",
        owed.id,
        owed.state.word(),
        owed.priority,
        owed.lane
    )
}

/// The comparison hint reuses the open pulls already displayed by this pass.
fn queued_compare(
    ctx: &Context,
    reads: &HeartbeatReads,
    fleet: &FleetState,
    error: &Error,
) -> Option<u64> {
    let (_, holder) = queued_file(error)?;
    let lane = fleet.lanes.iter().find(|lane| lane.item == holder)?;
    let repo = lane.repo.as_deref()?;
    let displayed = ctx
        .repos
        .iter()
        .find(|name| name.eq_ignore_ascii_case(repo))?;
    let listing = reads.listing(&ctx.gh, displayed).ok()?;
    let primary = ctx.repos.first().map(String::as_str);
    let mut pulls = listing
        .iter()
        .filter(|row| owns_pull(lane, &row.pull, displayed, primary));
    let pull = &pulls.next()?.pull;
    if pulls.next().is_some()
        || fleet
            .lanes
            .iter()
            .any(|other| other.item != holder && owns_pull(other, pull, displayed, primary))
    {
        return None;
    }
    Some(pull.number)
}

fn queued_line(item: &str, verdict: crate::error::Result<()>, compare: Option<u64>) -> String {
    let key = verdict.as_ref().err().map_or("ready", |e| e.key());
    let mut line = format!("launch-queue {} verdict={key}", item.escape_debug());
    if let Err(error) = verdict {
        for (field, value) in error
            .fields()
            .into_iter()
            // Fleet and hyprtrade read this heartbeat line. The complete
            // overlap list is available in the operation refusal.
            .filter(|(field, _)| {
                field != "item" && !(key == "launch-overlap" && field == "overlaps")
            })
        {
            let _ = write!(line, " {field}={}", value.escape_debug());
        }
        if let Some(pr) = compare {
            let _ = write!(line, " compare=pulls/{pr}/files");
        }
    }
    line
}

pub(super) fn queued_unread(error: &Error) -> bool {
    match error {
        Error::TouchedUnreadable { read, .. } => *read != "location",
        Error::LaunchBlockedUnread { .. }
        | Error::HolderUnreadable { .. }
        | Error::HoldersUnreadable { .. } => true,
        other => matches!(
            other.key(),
            "overseer-unjudged" | "item-repo-unresolved" | "harness-unreadable" | "tier-unjudged"
        ),
    }
}

pub(super) fn queued_file(error: &Error) -> Option<(String, String)> {
    if !matches!(error.key(), "launch-overlap" | "join-unreachable") {
        return None;
    }
    let (mut file, mut holder) = (None, None);
    for (field, value) in error.fields() {
        match field.as_str() {
            "file" => file = Some(value),
            "holder" => holder = Some(value),
            _ => {}
        }
    }
    file.zip(holder)
}

const QUEUE_WAIT_ROW: &str = "launch-queue-file-wait";
const QUEUE_WAIT_BOUND: u64 = 12 * 60 * 60;

fn queue_file_waits(
    tick: &Tick,
    queue: &[String],
    checks: &[(&str, crate::error::Result<()>)],
    changes: &mut Vec<Change>,
) -> Vec<String> {
    let clear = |identity| Change::Clear {
        kind: QUEUE_WAIT_ROW.to_owned(),
        identity,
    };
    for item in tick.baseline.identities(QUEUE_WAIT_ROW) {
        if !queue.contains(&item) {
            changes.push(clear(item));
        }
    }
    let mut files = BTreeMap::<_, (Vec<&str>, u64)>::new();
    for &(item, ref verdict) in checks {
        let prior = tick.baseline.get(QUEUE_WAIT_ROW, item);
        let refusal = verdict.as_ref().err();
        if let Some((file, holder)) = refusal.and_then(queued_file) {
            // The queue records order without timestamps. Count from the
            // first observed wait on this file, even if its holder changes.
            let since = prior
                .and_then(|row| row.split_once(' '))
                .filter(|(_, was_file)| *was_file == file)
                .and_then(|(since, _)| since.parse::<u64>().ok())
                .unwrap_or_else(|| {
                    changes.push(Change::Set {
                        kind: QUEUE_WAIT_ROW.to_owned(),
                        identity: item.to_owned(),
                        value: format!("{} {file}", tick.wall),
                    });
                    tick.wall
                });
            let (waiting, oldest) = files.entry((file, holder)).or_default();
            waiting.push(item);
            *oldest = (*oldest).max(tick.wall.saturating_sub(since));
        } else if prior.is_some()
            && !refusal.is_some_and(|error| {
                queued_unread(error)
                    || matches!(error.key(), "tracker-quota-held" | "queue-repo-unresolved")
            })
        {
            changes.push(clear(item.to_owned()));
        }
    }
    files
        .into_iter()
        .filter(|(_, (waiting, oldest))| waiting.len() >= 2 || *oldest >= QUEUE_WAIT_BOUND)
        .map(|((file, holder), (waiting, oldest))| {
            format!(
                "launch-contention file={} holder={} waiting={} oldest={oldest}s",
                file.escape_debug(),
                holder.escape_debug(),
                waiting.join(",")
            )
        })
        .collect()
}

// --- the body ----------------------------------------------------------------------------------

#[allow(
    clippy::disallowed_methods,
    reason = "the heartbeat validates one fleet snapshot for lane inventory and read-only queue verdicts"
)]
fn read_fleet(path: &Path) -> crate::error::Result<FleetState> {
    let snapshot = state::load(path)?.ok_or_else(|| {
        agent_runtime::Error::refused("fleet-missing", &[("path", &path.display().to_string())])
    })?;
    let has_queue = snapshot
        .doc
        .get("launch_queue")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|queue| !queue.is_empty());
    // Queue checks reject any open intent on the item. Join admission reads
    // the latest launch even if it failed, and occupancy reads the exact
    // close that owns a wall handoff even after confirmation.
    snapshot.into_fleet_matching(path, |intent| {
        has_queue
            && (intent.open()
                || matches!(
                    intent.op,
                    EffectOp::LaunchSession | EffectOp::CloseResources
                ))
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the heartbeat and report use the same read-only admission host for queue verdicts"
)]
pub(super) fn admission_host<'a>(settings: &'a Settings, gh: &Path) -> Host<'a> {
    let project = &settings.roots.project;
    Host::kernel()
        .caps(settings)
        .admitting(Clis {
            tracker: settings.reads.tracker_cli.clone(),
            gh: gh.to_path_buf(),
            scope_paths: settings.scope_paths_cli.clone(),
            resolver: crate::repo::resolver(project),
            scripts: crate::watch::overseer::scripts_dir(project),
        })
        .judging(settings)
}

fn run(ctx: &Context, tick: &Tick, recovery: Option<String>) -> Produced {
    let host = admission_host(&ctx.settings, &ctx.gh);
    let (owed, quota, open, github, (open_items, terminal)) = {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        (
            latest.tracker.as_ref().map(|t| t.owed.clone()),
            latest.quota.clone(),
            latest.tracker.as_ref().map(|t| t.open_unblocked.clone()),
            latest.github.clone(),
            (
                latest.tracker.as_ref().map(|t| t.open.clone()),
                latest.terminal.clone(),
            ),
        )
    };
    let reads = HeartbeatReads::new(
        quota
            .as_ref()
            .is_some_and(|receipt| receipt.holds(tick.wall)),
    );
    // The roster, the listing under the fleet's own host (the provider
    // `ORCH_LANE_HOST` names, else this machine), read once through the
    // accounts judge: the account events ahead of the heartbeat line, then
    // the roster lines under it; the owed verdicts of records on that same
    // host reuse it. A roster that could not be read is the pass's partial
    // failure with the `account-unread` fields, said by the runner.
    let time = ReadTime {
        snapshot: tick.wall,
        clock: tick.clock,
    };
    let roster = accounts::roster_in_fleet(&ctx.settings, None, time, &ctx.path);
    let (mut events, mut changes, mut failed) = match &roster {
        Ok(listing) => {
            let (events, changes) = check_accounts(listing, tick);
            (events, changes, None)
        }
        Err(cause) => (
            Vec::new(),
            Vec::new(),
            Some(format!(
                "account-unread path={} {cause}",
                crate::watch::overseer::scripts_dir(&ctx.settings.roots.project).display()
            )),
        ),
    };
    // The ended lanes, ahead of the heartbeat line as the account events
    // are. Each cause is said beside any other failure of the pass: a host
    // whose list did not read keeps its lanes' notice stops.
    let mut fail = |cause: String| match &mut failed {
        Some(said) => {
            said.push('\n');
            said.push_str(&cause);
        }
        None => failed = Some(cause),
    };
    let items = ended::Items {
        open: open_items.as_ref(),
        terminal: &terminal,
    };
    let mut fleet = read_fleet(&ctx.path);
    match &fleet {
        Ok(fleet) => {
            let scripts = crate::watch::overseer::scripts_dir(&ctx.settings.roots.project);
            let listed = ended::listed(&scripts, fleet, &items);
            for cause in listed.failed {
                fail(cause);
            }
            events.extend(ended::events(fleet, &items, &listed.stops, tick.baseline));
        }
        Err(e) => {
            fail(format!("ended-lanes-unread cause={e}"));
        }
    }
    let mut lanes: Option<Lanes<'_>> = fleet.as_ref().ok().map(|fleet| {
        fleet
            .lanes
            .iter()
            .map(|lane| (lane.item.as_str(), (lane, lane.status.in_flight())))
            .collect()
    });
    for event in &events {
        if let Event::LaneEnded { item, .. } = event
            && let Some((_, active)) = lanes
                .as_mut()
                .and_then(|lanes| lanes.get_mut(item.as_str()))
        {
            *active = false;
        }
    }
    events.push(Event::Heartbeat {
        loops: ctx.max_loops,
        interval: ctx.interval,
        since: ctx.since.clone(),
    });
    let mut body = |line: String| events.push(Event::Body { line });
    recovery.into_iter().for_each(&mut body);
    let bot_fix = github
        .as_ref()
        .map(|g| g.bot_fix.clone())
        .unwrap_or_default();
    let mut idle = Vec::new();
    if lanes.is_none() {
        idle.push(LANES_UNREAD.to_owned());
    }
    if ctx.repos.is_empty() {
        body("open-prs empty".to_owned());
    }
    for repo in &ctx.repos {
        for line in open_lines(
            ctx,
            repo,
            &reads,
            lanes.as_ref(),
            &bot_fix,
            tick.wall,
            &mut idle,
        ) {
            body(line);
        }
    }
    changes.push(Change::Set {
        kind: OPEN_ROW.to_owned(),
        identity: "fleet".to_owned(),
        value: serde_json::json!([tick.wall, idle]).to_string(),
    });
    match &roster {
        Err(_) => body("account-roster unread".to_owned()),
        Ok(listing) => {
            body(format!("account-roster accounts={}", listing.rows.len()));
            for line in listing.lines(&agent_runtime::accounts::today(tick.wall)) {
                body(line);
            }
        }
    }
    let mut listings: BTreeMap<String, Option<Roster>> = BTreeMap::new();
    // A refused account setting left the roster unread above, with its
    // cause; the fleet's own host then names that unread entry.
    let roster_host = ctx
        .settings
        .provider
        .get()
        .ok()
        .and_then(|provider| provider.host)
        .unwrap_or_else(|| LOCAL.to_owned());
    listings.insert(roster_host, roster.ok());
    for line in ctx
        .verifying
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
    {
        body(line.clone());
    }
    // The owed list, or `owed unread` while the tracker duty has read
    // nothing, so a standing tracker failure never reads as nothing owed.
    match &owed {
        None => body("owed unread".to_owned()),
        Some(items) => {
            for item in items {
                body(owed_line(ctx, &host, &mut listings, item, time));
            }
        }
    }
    let env = Env {
        now_secs: tick.wall,
        now_nanos: u128::from(tick.wall) * 1_000_000_000,
        nonce: ctx.nonce,
        owner: ctx.owner.clone(),
    };
    if let Ok(standing) = &fleet {
        match narrow_published_holds(
            &ctx.path,
            standing,
            ctx.repos.first().map(String::as_str),
            &host,
            &reads,
            ctx.locking,
            &mut fail,
        ) {
            Ok(lines) if !lines.is_empty() => {
                lines.into_iter().for_each(&mut body);
                drop(fleet);
                fleet = read_fleet(&ctx.path);
            }
            Ok(_) => {}
            Err(error) => fail(format!(
                "launch-hold-narrow-unread cause={} {error}",
                error.key()
            )),
        }
    }
    match &fleet {
        Ok(fleet) => match lane::queued_launch_checks(
            &ctx.path,
            fleet,
            &env,
            // The oversee workflow passes the item repository first.
            ctx.repos.first().map(String::as_str),
            &host,
            &reads,
        ) {
            Ok(checks) => {
                let checks = match checks {
                    lane::QueuedLaunchChecks::AtCapacity => Vec::new(),
                    lane::QueuedLaunchChecks::Judged(checks) => checks,
                };
                let waits = queue_file_waits(tick, &fleet.launch_queue, &checks, &mut changes);
                for (item, verdict) in checks {
                    if let Err(error) = &verdict
                        && queued_unread(error)
                    {
                        fail(format!(
                            "launch-queue-unread item={} key={} {error}",
                            item.escape_debug(),
                            error.key()
                        ));
                    }
                    let compare = verdict
                        .as_ref()
                        .err()
                        .and_then(|error| queued_compare(ctx, &reads, fleet, error));
                    body(queued_line(item, verdict, compare));
                }
                waits.into_iter().for_each(&mut body);
            }
            Err(error) => {
                fail(format!("launch-queue-unread cause={} {error}", error.key()));
                body("launch-queue unread".to_owned());
            }
        },
        Err(_) => body("launch-queue unread".to_owned()),
    }
    drop(fleet);
    if let Some(quota) = quota {
        body(quota.line(tick.wall));
    }
    // `pr_watch_context`: the reducer's standing attention, as the GitHub
    // duty's last pass left it.
    if let Some(context) = github.as_ref().and_then(|g| g.pr_watch.as_ref()) {
        body(format!("pr-watch rc={}", context.rc));
        for line in context.out.lines().chain(context.err.lines()) {
            body(line.to_owned());
        }
    }
    // The one capacity line, every open unblocked item no lane holds, from
    // the tracker duty's inventory; `unread` until it has read one.
    match open {
        None => body("open-unblocked count=unread items=-".to_owned()),
        Some(items) => body(format!(
            "open-unblocked count={} items={}",
            items.len(),
            if items.is_empty() {
                "-".to_owned()
            } else {
                items.join(",")
            }
        )),
    }
    // The notices whose send got no answer, sent once more here and never
    // on every request: a mark the store refused is its line, a retry that
    // could not run the pass's partial failure.
    match crate::effects::send_unanswered_notices(
        &ctx.path,
        &ctx.settings,
        &env,
        ctx.locking,
        tick.clock,
    ) {
        Ok(unmarked) => events.extend(unmarked.into_iter().map(|n| Event::NoticeUnmarked {
            intent: n.intent,
            cause: n.refusal,
        })),
        Err(e) => {
            failed.get_or_insert(format!("notice-retry-failed cause={e}"));
        }
    }
    Produced {
        events,
        changes,
        failed,
        ..Produced::default()
    }
}
