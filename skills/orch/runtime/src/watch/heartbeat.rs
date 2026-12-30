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
//! use live admission reads.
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
//! row: an `account` event when one changed, with the row advanced after
//! the line is durable. The earliest future binding reset schedules an
//! extra roster and launch-queue read between regular heartbeats. A
//! roster that could not be read is the pass's partial failure and keeps
//! every account comparison row for the next readable pass.
//!
//! The roster is the listing under the machine's own retirement
//! statement, so a retired account keeps its figures in the roster and a
//! stated end its credential contradicts is a line under it.

use agent_runtime::intent::{EffectOp, Owner};
use agent_runtime::record::Locking;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::error::Error;
use crate::state::{self, FleetState, Lane, LaneStatus};
use crate::verify::wire::Pull;
use agent_runtime::clock;

use crate::ops::Host;
use crate::ops::admission::{HeartbeatReads, ListedPull, narrow_published_holds};
use crate::ops::{CLOUD_KIND, Clis, Occupancy, accounts, lane};
use crate::settings::Settings;
use crate::watch::hosted::PassReads;
use crate::watch::tracker::{OpenHold, OwedItem, Shared, TerminalState, priority_rank};
use crate::watch::verifying::Lines;
use crate::watch::{Baseline, Body, Change, Event, Paths, Produced, Runner, Tick, ended, github};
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
    let mut run = with_recovery(None, Arc::new(ctx));
    Box::new(move |tick| run(tick, &super::hosted::PassReads::default()))
}

enum Pass {
    Heartbeat { recovery: Option<String> },
    AccountReset,
}

fn with_recovery<'a>(mut recovery: Option<String>, ctx: Arc<Context>) -> super::ReadBody<'a> {
    Box::new(move |tick, reads| {
        Ok(run(
            &ctx,
            tick,
            Pass::Heartbeat {
                recovery: recovery.take(),
            },
            reads,
        ))
    })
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
    let ctx = Arc::new(Context {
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
    });
    runner.register_with_reads(
        crate::schedule::Duty::Heartbeat,
        with_recovery(recovery, Arc::clone(&ctx)),
    );
    runner.register_account_reset(Box::new(move |tick, reads| {
        Ok(run(&ctx, tick, Pass::AccountReset, reads))
    }));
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
const ACCOUNT_RESET_ROW: &str = "account-reset";
const RESET_FORMAT: &str = "per-account";

fn has_account_deadlines(baseline: &Baseline) -> bool {
    baseline.get(ACCOUNT_RESET_ROW, "fleet") == Some(RESET_FORMAT)
}

fn account_deadlines(baseline: &Baseline) -> impl Iterator<Item = (&str, u64)> {
    let migrated = has_account_deadlines(baseline);
    baseline.rows.iter().filter_map(move |row| {
        let at = if migrated {
            (row.kind == ACCOUNT_RESET_ROW && row.identity != "fleet")
                .then(|| row.value.parse().ok())
                .flatten()
        } else if row.kind == ACCOUNT_ROW {
            // Old comparison rows include past resets and are kept for
            // accounts no longer in the roster.
            clock::epoch_secs(row.value.split('|').nth(2)?)
        } else {
            None
        }?;
        Some((row.identity.as_str(), at))
    })
}

pub(super) fn account_reset_at(baseline: &Baseline, wall: u64) -> Option<u64> {
    let migrated = has_account_deadlines(baseline);
    account_deadlines(baseline)
        .map(|(_, at)| at)
        .filter(|&at| migrated || at > wall)
        .min()
}

fn schedule_account_reset(listing: Option<&Roster>, tick: &Tick, changes: &mut Vec<Change>) {
    let rows: BTreeMap<_, _> = listing
        .into_iter()
        .flat_map(|listing| &listing.rows)
        .map(|row| (row.key(), row))
        .collect();
    let incomplete = listing.is_none_or(|listing| listing.provider_failure.is_some());
    let migrated = has_account_deadlines(tick.baseline);
    let mut prior: BTreeMap<_, _> = account_deadlines(tick.baseline).collect();
    let set = |identity: String, value: String| Change::Set {
        kind: ACCOUNT_RESET_ROW.to_owned(),
        identity,
        value,
    };
    if !migrated {
        changes.push(set("fleet".to_owned(), RESET_FORMAT.to_owned()));
    }
    for (key, row) in rows {
        let was = prior.remove(key.as_str());
        let binding = clock::epoch_secs(row.binding_resets_at.as_deref().unwrap_or_default())
            // A failed local usage read can return a row without figures.
            .or_else(|| {
                was.filter(|_| {
                    row.verdict == "unmeasured"
                        && !matches!(row.status.as_str(), "expired" | "retired")
                })
            });
        // A window of `AccountRow::walled_models` stays walled until its own
        // reset, which the row's binding does not name.
        let next = binding
            .into_iter()
            .chain(
                row.walled_models
                    .iter()
                    .filter_map(|window| clock::epoch_secs(window.resets_at.as_deref()?)),
            )
            .filter(|&reset| reset > tick.wall)
            .min();
        match next {
            Some(at) if !migrated || Some(at) != was => changes.push(set(key, at.to_string())),
            None if migrated && was.is_some() => changes.push(Change::Clear {
                kind: ACCOUNT_RESET_ROW.to_owned(),
                identity: key,
            }),
            _ => {}
        }
    }
    for (key, at) in prior {
        if incomplete && at > tick.wall {
            if !migrated {
                changes.push(set(key.to_owned(), at.to_string()));
            }
        } else if migrated {
            changes.push(Change::Clear {
                kind: ACCOUNT_RESET_ROW.to_owned(),
                identity: key.to_owned(),
            });
        }
    }
}

/// The account comparison over one listing: per
/// record the `status|verdict|resets|walled` reading beside the row's
/// `status|verdict|resets|unmeasured|walled`, an `account` event where the
/// status, the verdict, a passed reset or the walled model windows
/// changed from the row's, the row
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
        let mut was = prior.splitn(5, '|');
        let was_status = was.next().unwrap_or_default();
        let was_verdict = was.next().unwrap_or_default();
        let was_resets = was.next().unwrap_or_default();
        let was_unmeasured = was.next().unwrap_or_default();
        // A row written before the walled windows were compared names none.
        let was_walled = was.next().unwrap_or("-");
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
        let walled = record.walled_labels().unwrap_or_else(|| "-".to_owned());
        let row = format!("{status}|{verdict}|{resets}|{unmeasured}|{walled}");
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
        if was_walled != walled {
            change.push("models");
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
    placement: (&str, &str, &str),
    time: ReadTime<'_>,
    reads: &PassReads,
) -> String {
    let (placed_host, harness_word, model) = placement;
    let unjudged = format!("verdict=unjudged harness={harness_word}");
    // The item's host as recorded, `local` included: the judge reads a
    // local item on this machine's listing whatever provider is set.
    let listing = listings.entry(placed_host.to_owned()).or_insert_with(|| {
        accounts::roster_with_reads(
            &ctx.settings,
            Some(placed_host),
            time,
            &agent_runtime::record::fleet_path(&ctx.settings.state_dir),
            Some(reads),
        )
        .map_err(|cause| note("accounts", &cause))
        .ok()
    });
    let Some(listing) = listing else {
        return unjudged;
    };
    // A harness none of the four, or a model whose provider nothing bills,
    // spends no account a listing bills.
    let harness = Harness::parse(harness_word);
    let (Some(harness), Some(billed)) = (harness, harness.and_then(|h| h.billed(model))) else {
        return "verdict=queue".to_owned();
    };
    // A roster whose provider read failed is partial: an account the
    // provider holds may bill this pick, so the pick judges it, asking the
    // provider again.
    if listing.provider_failure.is_none() && !listing.bills(billed, harness.pool(model)) {
        return "verdict=queue".to_owned();
    }
    let request = PickRequest {
        model: (model != "-").then(|| model.to_owned()),
        ..PickRequest::new(harness)
    };
    match accounts::pick_fleet_with_reads(
        &ctx.settings,
        &ctx.path,
        host,
        Some(placed_host),
        None,
        &request,
        Naming::Judge,
        time,
        Some(reads),
    ) {
        PickAnswer::Lane(_) => "verdict=queue".to_owned(),
        PickAnswer::None {
            walled,
            walled_resets_at,
            ..
        } if walled > 0 => format!(
            "verdict=dated harness={} until={}",
            harness_word,
            walled_resets_at.unwrap_or_else(|| "-".to_owned())
        ),
        PickAnswer::None { .. } => unjudged,
        PickAnswer::Unjudged { cause } => {
            note(
                "pick",
                &format!("host={placed_host} harness={harness_word} {cause}"),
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
fn owed_verdict(
    ctx: &Context,
    host: &Host,
    listings: &mut BTreeMap<String, Option<Roster>>,
    owed: &OwedItem,
    time: ReadTime<'_>,
    reads: &PassReads,
) -> String {
    match &owed.delivery {
        Some(delivery) => format!("verdict=merged {delivery}"),
        None if owed.harness == "-" => "verdict=queue".to_owned(),
        None => wall_verdict(
            ctx,
            host,
            listings,
            (&owed.host, &owed.harness, &owed.model),
            time,
            reads,
        ),
    }
}

fn owed_line(owed: &OwedItem, verdict: &str) -> String {
    format!(
        "owed {} state={} priority={} lane={} {verdict}",
        owed.id,
        owed.state.word(),
        owed.priority,
        owed.lane
    )
}

/// Local recovery spends the recorded account, not the chooser's pick.
fn recovery_account(
    ctx: &Context,
    host: &Host,
    record: Option<&Lane>,
    time: ReadTime<'_>,
    reads: &PassReads,
) -> Option<crate::error::Result<()>> {
    let record = record.filter(|r| {
        matches!(r.status, LaneStatus::Stopped | LaneStatus::Parked)
            && r.host.as_deref().is_none_or(|h| h.is_empty() || h == LOCAL)
            && r.kind.as_deref() != Some(CLOUD_KIND)
    })?;
    let account = record.account.as_deref().filter(|a| !a.is_empty())?;
    let Some(harness) = record.harness.as_deref().and_then(Harness::parse) else {
        return Some(Err(agent_runtime::Error::refused(
            "harness-unreadable",
            &[("item", &record.item)],
        )
        .into()));
    };
    Some(lane::named_account_room(
        &ctx.settings,
        &ctx.path,
        &lane::NamedAccount {
            item: &record.item,
            account,
            harness,
            model: record.model.as_deref().filter(|model| !model.is_empty()),
            host: record.host.as_deref(),
            naming: Naming::Judge,
        },
        Some(&record.item),
        host,
        time,
        Some(reads),
    ))
}

fn owed_candidate<'a>(
    item: &'a OwedItem,
    fleet: &'a FleetState,
    latest: &BTreeMap<&str, usize>,
    repo: Option<&'a str>,
) -> Option<lane::QueuedLaunchCandidate<'a>> {
    let record = latest
        .get(item.id.as_str())
        .map(|&index| &fleet.lanes[index]);
    if record.is_some_and(|r| {
        r.item != item.id || r.status.in_flight() || r.extra.contains_key(state::PARK_OWED)
    }) || fleet.launch_queue.contains(&item.id)
        && record.is_none_or(|r| r.status != LaneStatus::Parked)
    {
        return None;
    }
    Some(lane::QueuedLaunchCandidate::new(&item.id, record, repo))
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

fn queued_line(
    item: &str,
    verdict: &crate::error::Result<lane::LaunchPlace>,
    compare: Option<u64>,
    winner: Option<&str>,
) -> String {
    if let Some(winner) = winner {
        return format!(
            "launch-queue {} verdict=outranked by={}",
            item.escape_debug(),
            winner.escape_debug()
        );
    }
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
        | Error::HoldersUnreadable { .. }
        | Error::AccountUnjudged { .. }
        | Error::AccountUnmeasured { .. } => true,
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

pub(crate) const LAUNCH_PRIORITY: &str = "launch_priority";
pub(crate) const LAUNCH_PRIORITY_AT: &str = "launch_priority_at";
const PRIORITY_ROW: &str = "launch-priority";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PriorityCause {
    None,
    File,
    Account,
    Dependency,
    WorkerLimit,
    Unread,
}

impl PriorityCause {
    fn refused(error: &Error) -> Self {
        match error {
            Error::LaunchBlocked { .. } => Self::Dependency,
            Error::CapReached { .. } => Self::WorkerLimit,
            Error::AccountWalled { .. }
            | Error::AccountReserved { .. }
            | Error::AccountRetired { .. }
            | Error::AccountExcluded { .. } => Self::Account,
            error if queued_file(error).is_some() => Self::File,
            _ => Self::Unread,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PrioritySkip {
    #[serde(skip_serializing_if = "Option::is_none")]
    higher: Option<String>,
    cause: PriorityCause,
}

#[derive(Serialize, Deserialize)]
struct PriorityEvidence {
    at: u64,
    until: u64,
    team: String,
    repo: String,
    host: Option<String>,
    occupied: Occupancy,
    fleet: u64,
    priorities: BTreeMap<String, Option<u64>>,
    candidates: BTreeMap<String, PriorityCause>,
}

fn priority_fleet(fleet: &FleetState) -> u64 {
    let controller = fleet
        .overseer
        .as_ref()
        .map(|record| (record.generation, record.session_id.as_deref()));
    let active: Vec<_> = fleet
        .lanes
        .iter()
        .filter(|lane| lane.status != LaneStatus::Done)
        .collect();
    let intents: Vec<_> = fleet
        .intents
        .iter()
        .filter(|intent| intent.open())
        .map(|intent| &intent.id)
        .collect();
    let mut hash = DefaultHasher::new();
    json!([
        controller,
        active,
        intents,
        fleet.alert_verdicts,
        fleet.launch_queue
    ])
    .to_string()
    .hash(&mut hash);
    hash.finish()
}

/// Compare the launch with the last watch pass over the same fleet inputs.
/// The caller persists this advice with the intent even if the baseline failed.
pub(crate) fn launch_priority(
    path: &Path,
    fleet: Option<&FleetState>,
    (item, repo, host): (&str, Option<&str>, Option<&str>),
    now: u64,
    scope: Option<(&str, &Occupancy)>,
) -> Option<Value> {
    let compare = || {
        let (fleet, repo) = (fleet?, repo?);
        let baseline = Baseline::load(&Paths::of(path).ok()?.baseline).ok()?;
        let evidence: PriorityEvidence =
            serde_json::from_str(baseline.get(PRIORITY_ROW, "fleet")?).ok()?;
        let tracker_moved = baseline
            .passes
            .get(&crate::schedule::Duty::Tracker)
            .is_some_and(|&at| at > evidence.at);
        if tracker_moved
            || baseline.get(super::tracker::QUOTA_ROW, "fleet").is_some()
            || !(evidence.at..evidence.until).contains(&now)
            || !evidence.repo.eq_ignore_ascii_case(repo)
            || evidence.host.as_deref() != host
            || scope.is_some_and(|(team, occupied)| {
                evidence.team != team || &evidence.occupied != occupied
            })
            || evidence.fleet != priority_fleet(fleet)
        {
            return None;
        }
        let rank = priority_rank(*evidence.priorities.get(item)?);
        let mut skips: Vec<_> = evidence
            .candidates
            .into_iter()
            .filter_map(|(higher, cause)| {
                let higher_rank = priority_rank(*evidence.priorities.get(&higher)?);
                (higher_rank < rank).then_some((higher_rank, higher, cause))
            })
            .collect();
        skips.sort_unstable_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Some(
            skips
                .into_iter()
                .map(|(_, higher, cause)| PrioritySkip {
                    higher: Some(higher),
                    cause,
                })
                .collect::<Vec<_>>(),
        )
    };
    let skips = compare().unwrap_or_else(|| {
        vec![PrioritySkip {
            higher: None,
            cause: PriorityCause::Unread,
        }]
    });
    (!skips.is_empty()).then(|| json!(skips))
}

fn wrong_choices(fleet: &FleetState, tick: &Tick) -> impl Iterator<Item = String> {
    let last = tick
        .baseline
        .passes
        .get(&crate::schedule::Duty::Heartbeat)
        .copied()
        .unwrap_or(0);
    let recent = move |at| (last..=tick.wall).contains(&at);
    let launches = fleet
        .intents
        .iter()
        .filter(move |intent| {
            intent.op == EffectOp::LaunchSession
                && intent.outcome == agent_runtime::protocol::Outcome::Confirmed
                && intent.reconciled.is_none()
                && intent
                    .completed_at
                    .as_deref()
                    .and_then(clock::epoch_secs)
                    .is_some_and(recent)
        })
        .map(|intent| (intent.target.as_str(), intent.extra.get(LAUNCH_PRIORITY)));
    let external = fleet
        .lanes
        .iter()
        .filter(move |lane| {
            lane.surface
                .as_deref()
                .is_some_and(|surface| surface != "tmux")
                && lane
                    .launched_at
                    .as_deref()
                    .and_then(clock::epoch_secs)
                    .is_some_and(|at| {
                        recent(at)
                            && lane.extra.get(LAUNCH_PRIORITY_AT).and_then(Value::as_u64)
                                == Some(at)
                    })
        })
        .map(|lane| (lane.item.as_str(), lane.extra.get(LAUNCH_PRIORITY)));
    launches.chain(external).flat_map(|(item, priority)| {
        priority
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(move |skip| {
                let higher = skip.get("higher")?.as_str()?;
                (skip["cause"] == "none").then(|| {
                    format!(
                        "launch-order wrong-choice item={} higher={} cause=none",
                        item.escape_debug(),
                        higher.escape_debug()
                    )
                })
            })
    })
}

const QUEUE_WAIT_ROW: &str = "launch-queue-file-wait";
const QUEUE_WAIT_BOUND: u64 = 12 * 60 * 60;

fn queue_file_waits(
    tick: &Tick,
    queue: &[String],
    checks: &[(&str, crate::error::Result<lane::LaunchPlace>)],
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
fn read_fleet(path: &Path, compare_owed: bool) -> crate::error::Result<FleetState> {
    let snapshot = state::load(path)?.ok_or_else(|| {
        agent_runtime::Error::refused("fleet-missing", &[("path", &path.display().to_string())])
    })?;
    let has_queue = snapshot
        .doc
        .get("launch_queue")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|queue| !queue.is_empty());
    // Admission rejects an open intent even for an item outside the queue.
    // Join admission and occupancy also need some settled launch and close intents.
    snapshot.into_fleet_matching(path, |intent| {
        intent.extra.contains_key(LAUNCH_PRIORITY)
            || (has_queue || compare_owed)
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

fn run(ctx: &Context, tick: &Tick, pass: Pass, reads: &super::hosted::PassReads) -> Produced {
    let time = ReadTime {
        snapshot: tick.wall,
        clock: tick.clock,
    };
    let roster = accounts::roster_with_reads(&ctx.settings, None, time, &ctx.path, Some(reads));
    produce(ctx, tick, pass, time, roster, reads)
}

fn produce(
    ctx: &Context,
    tick: &Tick,
    pass: Pass,
    time: ReadTime<'_>,
    roster: std::result::Result<Roster, String>,
    pass_reads: &super::hosted::PassReads,
) -> Produced {
    let host = admission_host(&ctx.settings, &ctx.gh);
    let (owed, held, priorities, quota, open, github, (open_items, terminal), mut ranking_current) = {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        (
            latest.tracker.as_ref().map(|t| t.owed.clone()),
            latest.launch_held.clone(),
            latest.tracker.as_ref().map(|t| t.priorities.clone()),
            latest.quota.clone(),
            latest.tracker.as_ref().map(|t| t.open_unblocked.clone()),
            latest.github.clone(),
            (
                latest.tracker.as_ref().map(|t| t.open.clone()),
                latest.terminal.clone(),
            ),
            latest.ranking_current,
        )
    };
    let reads = HeartbeatReads::new(
        quota
            .as_ref()
            .is_some_and(|receipt| receipt.holds(tick.wall)),
    );
    // The roster, the listing under the fleet's own host (the provider
    // `ORCH_LANE_HOST` names, else this machine), read once through the
    // accounts judge. Account events precede the rest of the output and
    // the owed verdicts of records on that same host reuse the listing.
    let regular = matches!(pass, Pass::Heartbeat { .. });
    let (mut events, mut changes, mut failed) = match &roster {
        Ok(listing) => {
            let (events, changes) = check_accounts(listing, tick);
            let failed = if regular {
                None
            } else {
                listing
                    .provider_failure
                    .as_ref()
                    .map(|cause| format!("account-roster partial cause={cause}"))
            };
            (events, changes, failed)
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
    schedule_account_reset(roster.as_ref().ok(), tick, &mut changes);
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
    let rank = |item: &str| priority_rank(priorities.as_ref().and_then(|p| p.get(item).copied()));
    let compare_owed = owed.as_ref().is_some_and(|items| {
        items
            .first()
            .zip(items.last())
            .is_some_and(|(first, last)| rank(&first.id) != rank(&last.id))
            || items
                .last()
                .is_some_and(|last| held.iter().any(|(item, _)| rank(&item.id) < rank(&last.id)))
    });
    let mut fleet = read_fleet(&ctx.path, compare_owed);
    if let Pass::Heartbeat { recovery } = pass {
        let items = ended::Items {
            open: open_items.as_ref(),
            terminal: &terminal,
        };
        match &fleet {
            Ok(fleet) => {
                let scripts = crate::watch::overseer::scripts_dir(&ctx.settings.roots.project);
                let listed = ended::listed(&scripts, fleet, &items, pass_reads);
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
        for line in ctx
            .verifying
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
        {
            body(line.clone());
        }
    } else {
        events.push(Event::AccountReset { at: tick.wall });
    }
    let mut body = |line: String| events.push(Event::Body { line });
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
    let mut owed_verdicts: Vec<_> = owed
        .iter()
        .flatten()
        .map(|item| {
            (
                item,
                owed_verdict(ctx, &host, &mut listings, item, time, pass_reads),
            )
        })
        .collect();
    let env = Env {
        now_secs: tick.wall,
        now_nanos: u128::from(tick.wall) * 1_000_000_000,
        nonce: ctx.nonce,
        owner: ctx.owner.clone(),
    };
    if regular && let Ok(standing) = &fleet {
        match narrow_published_holds(
            &ctx.path,
            standing,
            ctx.repos.first().map(String::as_str),
            &host,
            &reads,
            ctx.locking,
            &mut |cause| {
                ranking_current = false;
                fail(cause);
            },
        ) {
            Ok(lines) if !lines.is_empty() => {
                lines.into_iter().for_each(&mut body);
                drop(fleet);
                fleet = read_fleet(&ctx.path, compare_owed);
            }
            Ok(_) => {}
            Err(error) => {
                ranking_current = false;
                fail(format!(
                    "launch-hold-narrow-unread cause={} {error}",
                    error.key()
                ));
            }
        }
    }
    let mut ranked_queue = Vec::new();
    let mut priority_evidence = None;
    let queue_lines = match &fleet {
        Ok(fleet) => {
            let repo = ctx.repos.first().map(String::as_str);
            let queued: Vec<_> = lane::queued_launch_candidates(fleet, repo).collect();
            if queued.is_empty() && !compare_owed {
                if regular {
                    queue_file_waits(tick, &fleet.launch_queue, &[], &mut changes)
                } else {
                    Vec::new()
                }
            } else {
                match lane::ordinary_occupancy(&ctx.path, fleet, &env, &host) {
                    Ok(occupied) => {
                        let free = occupied.cap.saturating_sub(occupied.occupancy);
                        let replaces =
                            |record| lane::replaces_ordinary_charge(&occupied, record, &host);
                        let has_room =
                            |replaces| free > 0 || (occupied.occupancy == occupied.cap && replaces);
                        let judge = |candidate| {
                            lane::queued_launch_check(
                                &ctx.path, fleet, candidate, &env, &host, &reads,
                            )
                        };
                        let open_hold =
                            |item: &str| open_items.as_ref().and_then(|open| open.get(item));
                        let due = |candidate: &lane::QueuedLaunchCandidate<'_>| {
                            candidate.record.is_none_or(|record| {
                                record.kind.as_deref() != Some(CLOUD_KIND)
                                    && !record.extra.contains_key(state::PARK_OWED)
                                    && match record.status {
                                        LaneStatus::Parked => {
                                            terminal.get(candidate.item)
                                                == Some(&TerminalState::Open)
                                                && github
                                                    .as_ref()
                                                    .is_some_and(|g| g.park_released(record))
                                        }
                                        LaneStatus::Stopped => {
                                            terminal.get(candidate.item)
                                                == Some(&TerminalState::Open)
                                        }
                                        LaneStatus::Done => true,
                                        LaneStatus::Running | LaneStatus::Preparing => false,
                                    }
                            })
                        };
                        let mut checks = Vec::new();
                        let mut startable = Vec::new();
                        let mut replacement_rank = None;
                        let mut owed_checks = Vec::new();
                        let mut queued_workers = std::collections::BTreeSet::new();
                        let mut causes: BTreeMap<_, _> = held
                            .iter()
                            .map(|(item, _)| (item.id.as_str(), PriorityCause::Dependency))
                            .collect();
                        for candidate in queued {
                            let item = candidate.item;
                            let record = candidate.record;
                            let replaces = replaces(record);
                            if !has_room(replaces) {
                                causes.entry(item).or_insert(PriorityCause::WorkerLimit);
                                continue;
                            }
                            let eligible = ranking_current
                                && due(&candidate)
                                && open_hold(item) == Some(&OpenHold::Unblocked);
                            let mut verdict = judge(candidate);
                            if matches!(verdict, Ok(lane::LaunchPlace::Worker)) {
                                let mut cause = PriorityCause::Unread;
                                let account =
                                    recovery_account(ctx, &host, record, time, pass_reads);
                                let can_spend = match account {
                                    Some(Err(error)) => {
                                        verdict = Err(error);
                                        false
                                    }
                                    Some(Ok(())) => true,
                                    None => record
                                        .filter(|r| r.status == LaneStatus::Stopped)
                                        .is_none_or(|r| {
                                            r.harness.as_deref().is_none_or(|harness| {
                                                let verdict = wall_verdict(
                                                    ctx,
                                                    &host,
                                                    &mut listings,
                                                    (
                                                        r.host.as_deref().unwrap_or(LOCAL),
                                                        harness,
                                                        r.model.as_deref().unwrap_or("-"),
                                                    ),
                                                    time,
                                                    pass_reads,
                                                );
                                                if verdict.starts_with("verdict=dated ") {
                                                    cause = PriorityCause::Account;
                                                }
                                                verdict == "verdict=queue"
                                            })
                                        }),
                                };
                                if eligible && can_spend {
                                    cause = PriorityCause::None;
                                    if replaces {
                                        replacement_rank = replacement_rank.max(Some(rank(item)));
                                    } else {
                                        startable.push((rank(item), item));
                                        queued_workers.insert(item);
                                    }
                                }
                                if verdict.is_ok() {
                                    causes.entry(item).or_insert(cause);
                                }
                            }
                            if let Err(error) = &verdict {
                                causes
                                    .entry(item)
                                    .or_insert_with(|| PriorityCause::refused(error));
                            }
                            checks.push((item, verdict));
                        }
                        let latest =
                            state::latest_carrying_rows(fleet.lanes.iter().map(Lane::item_keys));
                        for (index, (item, verdict)) in owed_verdicts.iter_mut().enumerate() {
                            let item = *item;
                            let Some(candidate) = owed_candidate(item, fleet, &latest, repo) else {
                                continue;
                            };
                            let record = candidate.record;
                            if item.delivery.is_some() {
                                continue;
                            }
                            let hold = open_hold(candidate.item);
                            let resume = record.is_some_and(|r| {
                                matches!(r.status, LaneStatus::Stopped | LaneStatus::Parked)
                            });
                            let replaces = replaces(record);
                            let item_key = item.id.as_str();
                            let due = due(&candidate);
                            if matches!(hold, Some(OpenHold::Label | OpenHold::Relation)) {
                                causes.insert(item_key, PriorityCause::Dependency);
                            } else if !due {
                                causes.insert(item_key, PriorityCause::Unread);
                            } else if !has_room(replaces) {
                                causes.insert(item_key, PriorityCause::WorkerLimit);
                            }
                            if !ranking_current
                                || !due
                                || !has_room(replaces)
                                || !(hold == Some(&OpenHold::Unblocked)
                                    || (hold == Some(&OpenHold::Relation) && resume))
                            {
                                continue;
                            }
                            if let Some(account) =
                                recovery_account(ctx, &host, record, time, pass_reads)
                            {
                                match account {
                                    Ok(()) => *verdict = "verdict=queue".to_owned(),
                                    Err(error) => {
                                        causes.insert(item_key, PriorityCause::refused(&error));
                                        *verdict = match &error {
                                            Error::AccountWalled { window, .. } => format!(
                                                "verdict=dated harness={} until={}",
                                                item.harness,
                                                window.resets_at.as_deref().unwrap_or("-")
                                            ),
                                            Error::AccountExcluded { account, .. } => format!(
                                                "verdict={} account={} harness={}",
                                                error.key(),
                                                account.escape_debug(),
                                                item.harness
                                            ),
                                            _ => {
                                                format!("verdict=unjudged harness={}", item.harness)
                                            }
                                        };
                                        if queued_unread(&error) {
                                            fail(format!(
                                                "owed-launch-unread item={} key={} {error}",
                                                item.id,
                                                error.key()
                                            ));
                                        }
                                        continue;
                                    }
                                }
                            }
                            if verdict != "verdict=queue" {
                                if verdict.starts_with("verdict=dated ") {
                                    causes.insert(item_key, PriorityCause::Account);
                                } else {
                                    causes.entry(item_key).or_insert(PriorityCause::Unread);
                                }
                                continue;
                            }
                            match judge(candidate) {
                                Ok(lane::LaunchPlace::Worker)
                                    if hold == Some(&OpenHold::Unblocked) =>
                                {
                                    causes.insert(item_key, PriorityCause::None);
                                    let rank = rank(&item.id);
                                    if replaces {
                                        replacement_rank = replacement_rank.max(Some(rank));
                                    } else {
                                        owed_checks.push((index, rank));
                                        startable.push((rank, item.id.as_str()));
                                    }
                                }
                                Err(Error::LaunchBlocked { blockers, .. }) if resume => {
                                    causes.insert(item_key, PriorityCause::Dependency);
                                    *verdict = format!(
                                        "verdict=launch-blocked blockers={}",
                                        blockers.join(",").escape_debug()
                                    );
                                }
                                Err(error) if queued_unread(&error) => {
                                    causes.insert(item_key, PriorityCause::Unread);
                                    fail(format!(
                                        "owed-launch-unread item={} key={} {error}",
                                        item.id,
                                        error.key()
                                    ));
                                    *verdict = format!("verdict=unjudged harness={}", item.harness);
                                }
                                Err(error) => {
                                    causes
                                        .entry(item_key)
                                        .or_insert_with(|| PriorityCause::refused(&error));
                                }
                                Ok(_) => {}
                            }
                        }
                        startable.sort_unstable();
                        // Independent admissions do not reserve places together. This
                        // cutoff is provisional until the next launch or refusal.
                        let cutoff = free.checked_sub(1).and_then(|i| startable.get(i as usize));
                        let lowest_ready = cutoff
                            .or_else(|| startable.last())
                            .map(|&(rank, _)| rank)
                            .max(replacement_rank);
                        if regular
                            && ranking_current
                            && let Some(last_rank) = lowest_ready
                        {
                            for (item, hold) in &held {
                                if rank(&item.id) >= last_rank
                                    || !matches!(item.priority.as_str(), "1" | "2")
                                    || fleet.launch_queue.contains(&item.id)
                                {
                                    continue;
                                }
                                let cause = match hold {
                                    OpenHold::Label => "blocked-label",
                                    OpenHold::Relation => "dependency",
                                    OpenHold::Unblocked => continue,
                                };
                                let held_verdict = format!("verdict=held cause={cause}");
                                if let Some((_, verdict)) = owed_verdicts
                                    .iter_mut()
                                    .find(|(owed, _)| owed.id == item.id)
                                {
                                    if verdict == "verdict=queue" {
                                        *verdict = held_verdict;
                                    }
                                } else {
                                    ranked_queue
                                        .push((rank(&item.id), owed_line(item, &held_verdict)));
                                }
                            }
                        }
                        if ranking_current
                            && let (Some(team), Some(repo), Some(open)) =
                                (&ctx.settings.linear_team, repo, &open_items)
                            && let Ok(provider) = ctx.settings.provider.get()
                        {
                            priority_evidence = Some(PriorityEvidence {
                                at: tick.wall,
                                until: tick.wall.saturating_add(ctx.interval.as_secs()),
                                team: team.clone(),
                                repo: repo.to_owned(),
                                host: provider.host.clone(),
                                occupied: occupied.clone(),
                                fleet: priority_fleet(fleet),
                                priorities: open
                                    .keys()
                                    .map(|id| {
                                        (
                                            id.clone(),
                                            priorities.as_ref().and_then(|p| p.get(id).copied()),
                                        )
                                    })
                                    .collect(),
                                candidates: causes
                                    .into_iter()
                                    .map(|(item, cause)| (item.to_owned(), cause))
                                    .collect(),
                            });
                        }
                        let outranked_by = |rank| {
                            cutoff
                                .filter(|(cutoff_rank, _)| *cutoff_rank < rank)
                                .and(startable.first())
                                .map(|&(_, item)| item)
                        };
                        for (index, rank) in owed_checks {
                            if let Some(winner) = outranked_by(rank) {
                                owed_verdicts[index].1 =
                                    format!("verdict=outranked by={}", winner.escape_debug());
                            }
                        }
                        for (item, verdict) in &checks {
                            if let Err(error) = verdict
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
                            let winner = queued_workers
                                .contains(item)
                                .then(|| outranked_by(rank(item)))
                                .flatten();
                            ranked_queue
                                .push((rank(item), queued_line(item, verdict, compare, winner)));
                        }
                        if regular {
                            queue_file_waits(tick, &fleet.launch_queue, &checks, &mut changes)
                        } else {
                            Vec::new()
                        }
                    }
                    Err(error) => {
                        fail(format!("launch-queue-unread cause={} {error}", error.key()));
                        vec!["launch-queue unread".to_owned()]
                    }
                }
            }
        }
        Err(error) => {
            if !regular {
                fail(format!("launch-queue-unread cause={} {error}", error.key()));
            }
            vec!["launch-queue unread".to_owned()]
        }
    };
    match priority_evidence.and_then(|evidence| serde_json::to_string(&evidence).ok()) {
        Some(value) => changes.push(Change::Set {
            kind: PRIORITY_ROW.to_owned(),
            identity: "fleet".to_owned(),
            value,
        }),
        None if tick.baseline.get(PRIORITY_ROW, "fleet").is_some() => changes.push(Change::Clear {
            kind: PRIORITY_ROW.to_owned(),
            identity: "fleet".to_owned(),
        }),
        None => {}
    }
    // No successful tracker read is distinct from an empty owed list.
    if owed.is_none() {
        body("owed unread".to_owned());
    }
    let mut ranked_rows: Vec<_> = owed_verdicts
        .into_iter()
        .map(|(item, verdict)| (rank(&item.id), owed_line(item, &verdict)))
        .chain(ranked_queue)
        .collect();
    if !ranking_current && !ranked_rows.is_empty() {
        body("launch-order advisory cause=ranking-evidence-not-current".to_owned());
    }
    if regular && let Ok(fleet) = &fleet {
        wrong_choices(fleet, tick).for_each(&mut body);
    }
    // Keep tracker ID order among owed ties and existing selection order among queued ties.
    ranked_rows.sort_by_key(|&(rank, _)| rank);
    for (_, line) in ranked_rows {
        body(line);
    }
    queue_lines.into_iter().for_each(&mut body);
    if regular {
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
        // The one capacity line, every open unblocked item no lane holds,
        // from the tracker duty's inventory; `unread` until it has read one.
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
        // The notices whose send got no answer, sent once more here and
        // never on every request. A retry that could not run is a partial failure.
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
    }
    Produced {
        events,
        changes,
        failed,
        ..Produced::default()
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the reset fixture writes its own fleet record and injects the observation time"
)]
mod tests {
    use crate::schedule::Duty;
    use crate::settings;
    use agent_runtime::accounts::AccountRow;
    use agent_runtime::clock::{Clock, SystemClock};
    use agent_runtime::record;
    use agent_runtime::settings::Roots;
    use serde_json::json;

    use super::*;

    #[test]
    fn account_reset_preserves_future_deadlines_across_unread_roster_rows() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = record::fleet_path(&dir);
        let doc = json!({"issue_id": "oversee", "launch_queue": [], "lanes": []});
        record::create_document(&path, doc.as_object().unwrap()).unwrap();
        let settings = settings::load(
            &Roots {
                project: dir.clone(),
                common: dir.clone(),
            },
            &[],
            &settings::Flags {
                state_dir: Some(dir),
                private_env: false,
            },
        )
        .unwrap();
        let ctx = Context {
            settings,
            path,
            max_loops: 25,
            interval: Duration::from_secs(240),
            since: None,
            repos: Vec::new(),
            gh: PathBuf::new(),
            shared: Shared::default(),
            verifying: Lines::default(),
            locking: Locking::FLOCK,
            nonce: 1,
            owner: None,
        };
        let account_settings = ctx.settings.accounts.get().unwrap();
        let account = |alias: &str, verdict: &str, reset: Option<&str>| {
            AccountRow::parse(
                &json!({
                    "alias": alias,
                    "harness": "codex",
                    "config_dir": temp.path().join(alias),
                    "measured_through": "local",
                    "status": "ok",
                    "verdict": verdict,
                    "binding_resets_at": reset
                }),
                &account_settings,
            )
            .unwrap()
        };
        let initial = 1_800_000_000;
        let first_reset = initial + 10;
        let second_reset = initial + 20;
        let third_reset = initial + 30;
        let fourth_reset = initial + 40;
        let first = clock::iso_utc(first_reset);
        let second = clock::iso_utc(second_reset);
        let third = clock::iso_utc(third_reset);
        let fourth = clock::iso_utc(fourth_reset);
        let clock = SystemClock;
        let now = clock.now();
        let mut baseline = Baseline::default();
        // A pre-upgrade baseline has comparison rows only.
        let old_rows = [
            account("a", "walled", Some(&first)),
            account("b", "walled", Some(&second)),
            account("c", "walled", Some(&third)),
            account("d", "walled", Some(&fourth)),
        ];
        for row in &old_rows {
            baseline.apply(Change::Set {
                kind: ACCOUNT_ROW.to_owned(),
                identity: row.key(),
                value: format!("ok|walled|{}|-", row.binding_resets_at.as_deref().unwrap()),
            });
        }
        assert_eq!(account_reset_at(&baseline, initial), Some(first_reset));
        assert_eq!(account_reset_at(&baseline, first_reset), Some(second_reset));
        // A stale wait is cleared only on the next regular heartbeat.
        let wait = Change::Set {
            kind: QUEUE_WAIT_ROW.to_owned(),
            identity: "KEN-Q".to_owned(),
            value: format!("{initial} src/main.rs"),
        };
        let listing = |rows, provider_failure: Option<&str>| {
            Ok(Roster {
                rows,
                provider_failure: provider_failure.map(str::to_owned),
                notes: Vec::new(),
            })
        };
        let passes = [
            (
                initial,
                Err("fixture read failure".into()),
                [
                    Some(first_reset),
                    Some(second_reset),
                    Some(third_reset),
                    Some(fourth_reset),
                ],
                true,
                None,
            ),
            (
                first_reset,
                listing(
                    vec![account("a", "room", None)],
                    Some("fixture provider read failure"),
                ),
                [
                    None,
                    Some(second_reset),
                    Some(third_reset),
                    Some(fourth_reset),
                ],
                true,
                Some("headroom,reset"),
            ),
            (
                first_reset + 1,
                listing(
                    vec![
                        account("b", "unmeasured", None),
                        account("c", "walled", None),
                        account("malformed", "walled", Some("unreadable")),
                    ],
                    None,
                ),
                [None, Some(second_reset), None, None],
                false,
                None,
            ),
            (
                second_reset,
                listing(vec![account("b", "walled", Some(&second))], None),
                [None; 4],
                false,
                None,
            ),
            (
                second_reset + 1,
                listing(vec![account("b", "walled", Some(&second))], None),
                [None; 4],
                false,
                None,
            ),
        ];
        for (wall, listing, deadlines, failed, change) in passes {
            if wall == first_reset {
                baseline.apply(wait.clone());
            }
            let tick = Tick {
                duty: Duty::Heartbeat,
                now: now + Duration::from_secs(wall - initial),
                wall,
                baseline: &baseline,
                clock: &clock,
            };
            let regular = wall != first_reset && wall != second_reset;
            let pass = if regular {
                Pass::Heartbeat { recovery: None }
            } else {
                Pass::AccountReset
            };
            let produced = produce(
                &ctx,
                &tick,
                pass,
                ReadTime {
                    snapshot: wall,
                    clock: &clock,
                },
                listing,
                &crate::watch::hosted::PassReads::default(),
            );
            assert_eq!(produced.failed.is_some(), failed);
            if change.is_some() {
                assert!(matches!(
                    produced.events.first(),
                    Some(Event::Account { .. })
                ));
            }
            assert_eq!(
                produced
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        Event::Account { change, .. } => Some(change.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                change.into_iter().collect::<Vec<_>>()
            );
            for change in produced.changes {
                baseline.apply(change);
            }
            if wall == first_reset {
                assert!(baseline.get(QUEUE_WAIT_ROW, "KEN-Q").is_some());
            }
            for (row, deadline) in old_rows.iter().zip(deadlines) {
                assert_eq!(
                    baseline
                        .get(ACCOUNT_RESET_ROW, &row.key())
                        .and_then(|value| value.parse().ok()),
                    deadline,
                    "wall={wall} account={}",
                    row.alias,
                );
            }
            assert_eq!(
                account_reset_at(&baseline, wall),
                deadlines.into_iter().flatten().min()
            );
        }
    }

    /// The account settings an empty state folder loads, for the rows the
    /// tests below parse.
    fn account_settings(dir: &Path) -> agent_runtime::settings::AccountSettings {
        let settings = settings::load(
            &Roots {
                project: dir.to_path_buf(),
                common: dir.to_path_buf(),
            },
            &[],
            &settings::Flags {
                state_dir: Some(dir.to_path_buf()),
                private_env: false,
            },
        )
        .unwrap();
        settings.accounts.get().unwrap().clone()
    }

    /// A Claude row with room on its week, resetting at `weekly`, and the
    /// labelled model windows `walled` lists at or past the bound.
    fn walled_row(
        settings: &agent_runtime::settings::AccountSettings,
        walled: &[(&str, u64)],
        weekly: u64,
    ) -> AccountRow {
        AccountRow::parse(
            &json!({
                "alias": "a", "harness": "claude", "config_dir": "/h/.a",
                "measured_through": "local", "status": "ok", "verdict": "room",
                "headroom_pct": 29, "binding_bucket": "weekly",
                "binding_resets_at": clock::iso_utc(weekly),
                "walled_models": walled.iter().map(|(label, reset)| json!({
                    "label": label, "pct": 96, "resets_at": clock::iso_utc(*reset),
                })).collect::<Vec<_>>(),
            }),
            settings,
        )
        .unwrap()
    }

    /// A walled model window ([`AccountRow::walled_models`]) stays walled
    /// until its own reset, so the account's next reading is due at the
    /// earliest reset still ahead, the binding's or a walled window's. Each
    /// row: the case, the walled windows with their resets, and the
    /// deadline written.
    #[test]
    fn a_walled_model_window_schedules_a_reading_at_its_own_reset() {
        let temp = tempfile::tempdir().unwrap();
        let settings = account_settings(&temp.path().canonicalize().unwrap());
        let wall = 1_800_000_000;
        let weekly = wall + 5 * 86_400;
        let fable = wall + 2 * 86_400;
        for (case, walled, deadline) in [
            ("no walled window", vec![], weekly),
            (
                "a Fable window resetting first",
                vec![("Fable", fable)],
                fable,
            ),
            (
                "a Fable window resetting after the week",
                vec![("Fable", weekly + 3600)],
                weekly,
            ),
            (
                "a Fable window whose reset has passed",
                vec![("Fable", wall - 60)],
                weekly,
            ),
            (
                "two walled windows",
                vec![("Opus", fable + 60), ("Fable", fable)],
                fable,
            ),
        ] {
            let row = walled_row(&settings, &walled, weekly);
            let key = row.key();
            let roster = Roster {
                rows: vec![row],
                provider_failure: None,
                notes: Vec::new(),
            };
            let mut baseline = Baseline::default();
            let clock = SystemClock;
            let tick = Tick {
                duty: Duty::Heartbeat,
                now: clock.now(),
                wall,
                baseline: &baseline,
                clock: &clock,
            };
            let mut changes = Vec::new();
            schedule_account_reset(Some(&roster), &tick, &mut changes);
            for change in changes {
                baseline.apply(change);
            }
            assert_eq!(
                (
                    baseline
                        .get(ACCOUNT_RESET_ROW, &key)
                        .and_then(|value| value.parse().ok()),
                    account_reset_at(&baseline, wall)
                ),
                (Some(deadline), Some(deadline)),
                "{case}"
            );
        }
    }

    /// A labelled model window crossing or clearing the bound changes which
    /// launches the account refuses while its verdict stays the same, so it
    /// raises an `account` event; a row written before the walled windows
    /// were compared reads as naming none. Each row: the case, the stored
    /// comparison row, the walled windows now, and the event's change.
    #[test]
    fn a_walled_model_window_change_raises_an_account_event() {
        let temp = tempfile::tempdir().unwrap();
        let settings = account_settings(&temp.path().canonicalize().unwrap());
        let wall = 1_800_000_000;
        let weekly = wall + 5 * 86_400;
        let fable = wall + 2 * 86_400;
        let reset = clock::iso_utc(weekly);
        for (case, stored, walled, change) in [
            (
                "Fable crosses the bound",
                format!("ok|room|{reset}|-|-"),
                vec![("Fable", fable)],
                Some("models"),
            ),
            (
                "Fable clears the bound",
                format!("ok|room|{reset}|-|Fable"),
                vec![],
                Some("models"),
            ),
            (
                "Opus joins Fable",
                format!("ok|room|{reset}|-|Fable"),
                vec![("Fable", fable), ("Opus", fable)],
                Some("models"),
            ),
            (
                "Fable stays walled",
                format!("ok|room|{reset}|-|Fable"),
                vec![("Fable", fable)],
                None,
            ),
            (
                "a row stored before walled windows were compared",
                format!("ok|room|{reset}|-"),
                vec![],
                None,
            ),
            (
                "Fable walled since a row stored before the comparison",
                format!("ok|room|{reset}|-"),
                vec![("Fable", fable)],
                Some("models"),
            ),
        ] {
            let row = walled_row(&settings, &walled, weekly);
            let mut baseline = Baseline::default();
            baseline.apply(Change::Set {
                kind: ACCOUNT_ROW.to_owned(),
                identity: row.key(),
                value: stored,
            });
            let roster = Roster {
                rows: vec![row],
                provider_failure: None,
                notes: Vec::new(),
            };
            let clock = SystemClock;
            let tick = Tick {
                duty: Duty::Heartbeat,
                now: clock.now(),
                wall,
                baseline: &baseline,
                clock: &clock,
            };
            let (events, _) = check_accounts(&roster, &tick);
            let got: Vec<&str> = events
                .iter()
                .filter_map(|event| match event {
                    Event::Account { change, .. } => Some(change.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(got, change.into_iter().collect::<Vec<_>>(), "{case}");
        }
    }
}
