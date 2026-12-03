//! The report cadence and owner report share one snapshot window. Files
//! advance cadence; only mailbox attachment receipts advance the owner window.

use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::record::Document;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use agent_runtime::{clock, host};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::mailbox::{Mailbox, Refusal};
use crate::ops::cycle::{
    self, DeliveryPlan, DeliveryPolicy, DeliveryWindow, MergeChoice, PrLanding, PullKey, close_log,
    last_close,
};
use crate::ops::lane::{self, QueuedLaunchChecks};
use crate::settings::{LINEAR_TEAM_KEY, Settings};
use crate::state::{self, FleetState, Lane, LaneStatus, Record};
use crate::watch::tracker::{Answered, Quota, TrackerInventory};
use crate::watch::{Body, Change, Event, Produced, Runner, Tick};

pub const DUE_ROW: &str = "report-due";
const FLEET: &str = "fleet";
const BOUND: Duration = Duration::from_secs(300);
const TAG: &str = "report";
const GITHUB_CLI_DEFAULT: &str = ".agents/skills/github/scripts/github.sh";
pub(crate) const LOOKBACK: u64 = 604800;

pub const ENABLED_KEY: &str = "ORCH_REPORT";
pub const MINUTES_KEY: &str = "ORCH_REPORT_EVERY_MINUTES";
pub const ISSUES_KEY: &str = "ORCH_REPORT_EVERY_ISSUES";
pub const UPCOMING_KEY: &str = "ORCH_REPORT_UPCOMING";
pub const QUIET_HOURS_KEY: &str = "ORCH_REPORT_QUIET_HOURS";
pub const ZONE_KEY: &str = "ORCH_OWNER_TIME_ZONE";
const REPEAT_MISSES_KEY: &str = "ORCH_REPORT_REPEAT_MISSES";
const ESCAPE_WEEK_KEY: &str = "ORCH_REPORT_ESCAPE_WEEK";
const TECHNICAL_KEY: &str = "COMMUNICATION_TECHNICAL";
const LINEAR_QUOTA_REASON: &str = "Linear reached its usage limit";
pub(crate) const CYCLE_TARGETS: [(&str, &str, u32); 5] = [
    ("render", "ORCH_REPORT_RENDER_SECS", 300),
    ("trivial", "ORCH_REPORT_TRIVIAL_SECS", 300),
    ("micro", "ORCH_REPORT_MICRO_SECS", 1200),
    ("small", "ORCH_REPORT_SMALL_SECS", 1800),
    ("standard", "ORCH_REPORT_STANDARD_SECS", 5400),
];
/// Report and cycle keys the settings load preserves as raw text, including
/// empty values. Each consumer validates the keys it uses.
pub const KEYS: &[&str] = &[
    ENABLED_KEY,
    MINUTES_KEY,
    ISSUES_KEY,
    UPCOMING_KEY,
    QUIET_HOURS_KEY,
    ZONE_KEY,
    REPEAT_MISSES_KEY,
    ESCAPE_WEEK_KEY,
    TECHNICAL_KEY,
    CYCLE_TARGETS[0].1,
    CYCLE_TARGETS[1].1,
    CYCLE_TARGETS[2].1,
    CYCLE_TARGETS[3].1,
    CYCLE_TARGETS[4].1,
];

fn invalid(key: &str, value: &str) -> Error {
    agent_runtime::Error::refused("settings-invalid", &[("key", key), ("value", value)]).into()
}

pub(crate) fn cycle_target(settings: &Settings, class: &str) -> Result<Option<i64>> {
    CYCLE_TARGETS
        .iter()
        .find(|(name, _, _)| *name == class)
        .map(|&(_, key, default)| cycle_number(settings, key, default).map(i64::from))
        .transpose()
}

pub(crate) fn repeat_threshold(settings: &Settings) -> Result<usize> {
    Ok(cycle_number(settings, REPEAT_MISSES_KEY, 3)? as usize)
}

fn cycle_number(settings: &Settings, key: &str, default: u32) -> Result<u32> {
    let Some(text) = settings.report_value(key).filter(|text| !text.is_empty()) else {
        return Ok(default);
    };
    text.parse::<u32>()
        .ok()
        .filter(|n| n.to_string() == text)
        .ok_or_else(|| invalid(key, text))
}

fn escape_week(settings: &Settings) -> Result<Option<u64>> {
    let Some(date) = settings
        .report_value(ESCAPE_WEEK_KEY)
        .filter(|date| !date.is_empty())
    else {
        return Ok(None);
    };
    clock::epoch_secs(&format!("{date}T00:00:00Z"))
        .filter(|&at| at != 0 && escapes::monday(at) == at && &clock::iso_utc(at)[..10] == date)
        .map(Some)
        .ok_or_else(|| invalid(ESCAPE_WEEK_KEY, date))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub minutes: u64,
    pub issues: u64,
    pub upcoming: u64,
    pub quiet: Option<(i8, i8)>,
    pub zone: String,
}

impl Policy {
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let whole = |key: &str, default: &str, empty: bool| -> Result<u64> {
            let value = get(key).unwrap_or_else(|| default.to_owned());
            if empty && value.is_empty() {
                return Ok(0);
            }
            if value.is_empty()
                || !value.bytes().all(|c| c.is_ascii_digit())
                || (value != "0" && value.starts_with('0'))
            {
                return Err(invalid(key, &value));
            }
            value.parse().map_err(|_| invalid(key, &value))
        };
        let enabled = match get(ENABLED_KEY).as_deref().unwrap_or("on") {
            "on" => true,
            "off" => false,
            value => return Err(invalid(ENABLED_KEY, value)),
        };
        let hours = get(QUIET_HOURS_KEY).unwrap_or_else(|| "0-7".to_owned());
        let quiet = if hours.is_empty() {
            None
        } else {
            let parse = || -> Option<(i8, i8)> {
                let (a, b) = hours.split_once('-')?;
                if a.is_empty()
                    || b.is_empty()
                    || !a.bytes().all(|c| c.is_ascii_digit())
                    || !b.bytes().all(|c| c.is_ascii_digit())
                {
                    return None;
                }
                if (a.len() > 1 && a.starts_with('0')) || (b.len() > 1 && b.starts_with('0')) {
                    return None;
                }
                let (a, b): (i8, i8) = (a.parse().ok()?, b.parse().ok()?);
                (a != b && (0..24).contains(&a) && (0..24).contains(&b)).then_some((a, b))
            };
            Some(parse().ok_or_else(|| invalid(QUIET_HOURS_KEY, &hours))?)
        };
        let zone = get(ZONE_KEY).unwrap_or_else(|| "America/Los_Angeles".to_owned());
        jiff::tz::TimeZone::get(&zone).map_err(|_| invalid(ZONE_KEY, &zone))?;
        Ok(Self {
            enabled,
            minutes: whole(MINUTES_KEY, "0", true)?,
            issues: whole(ISSUES_KEY, "0", false)?,
            upcoming: whole(UPCOMING_KEY, "5", false)?,
            quiet,
            zone,
        })
    }

    /// The policy from the settings' text. A value outside its form refuses
    /// the report's verb and its duty's pass, and no other verb.
    pub fn of(settings: &Settings) -> Result<Self> {
        Self::read(|key| settings.report_value(key).map(str::to_owned))
    }

    pub fn quiet_at(&self, now: u64) -> Result<bool> {
        let Some((start, end)) = self.quiet else {
            return Ok(false);
        };
        let stamp: jiff::Timestamp = clock::iso_utc(now)
            .parse()
            .map_err(|_| unjudged(&[("cause", "clock")]))?;
        let zone =
            jiff::tz::TimeZone::get(&self.zone).map_err(|_| unjudged(&[("cause", "zone")]))?;
        let hour = stamp.to_zoned(zone).hour();
        Ok(if start < end {
            hour >= start && hour < end
        } else {
            hour >= start || hour < end
        })
    }
}

pub struct Context {
    pub fleet: PathBuf,
    pub settings: Settings,
    pub github: PathBuf,
    pub gh: PathBuf,
    pub repos: Vec<String>,
    pub shared: super::tracker::Shared,
}

pub fn body<'a>(ctx: Context) -> Body<'a> {
    Box::new(move |tick: &Tick| run(&ctx, tick))
}

impl Context {
    /// The report over the fleet record at `fleet`, reading GitHub through
    /// `gh` on `PATH` and the timeline through the project's github skill.
    pub fn new(
        fleet: PathBuf,
        settings: &Settings,
        repos: Vec<String>,
        shared: super::tracker::Shared,
    ) -> Context {
        Context {
            fleet,
            github: settings.roots.project.join(GITHUB_CLI_DEFAULT),
            settings: settings.clone(),
            repos,
            gh: PathBuf::from("gh"),
            shared,
        }
    }
}

pub fn register(
    runner: &mut Runner<'_>,
    path: &Path,
    settings: &Settings,
    repos: Vec<String>,
    shared: super::tracker::Shared,
) {
    runner.register(
        crate::schedule::Duty::Report,
        body(Context::new(path.to_path_buf(), settings, repos, shared)),
    );
}

fn unjudged(fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused("report-unjudged", fields).into()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the report reads its fleet snapshot through the store"
)]
fn load_fleet(path: &Path) -> Result<Document> {
    Ok(state::load(path)?
        .ok_or_else(|| {
            Error::Runtime(agent_runtime::Error::RecordMissing {
                path: path.to_path_buf(),
            })
        })?
        .doc)
}

fn lanes(doc: &Document) -> Result<Vec<Lane>> {
    serde_json::from_value(doc.get("lanes").cloned().unwrap_or_else(|| json!([])))
        .map_err(|e| unjudged(&[("cause", &e.to_string())]))
}

fn intents(doc: &Document) -> Result<Vec<Intent>> {
    serde_json::from_value(doc.get("intents").cloned().unwrap_or_else(|| json!([])))
        .map_err(|e| unjudged(&[("cause", &e.to_string())]))
}

/// The hold the watch keeps on `item`'s close, as the report words it: the
/// tracker duty's `terminal-close` row (a landing it could not record, or a
/// close it was refused), else the item's open `close-resources` intent.
struct CloseHold {
    technical: String,
    reason: &'static str,
    blocked: bool,
}

fn hold(baseline: &super::Baseline, intents: &[Intent], item: &str) -> Option<CloseHold> {
    if let Some(value) = baseline.get(super::tracker::TERMINAL_CLOSE_ROW, item) {
        return Some(match super::tracker::held_close(value) {
            Some(cause) => CloseHold {
                technical: format!("landing unrecorded ({cause})"),
                reason: "paused because the finished work could not be recorded",
                blocked: true,
            },
            None => {
                let refusal = super::tracker::refused_close(value);
                CloseHold {
                    technical: format!(
                        "close refused ({})",
                        refusal.map_or(
                            "the recorded refusal has no readable details",
                            |(_, cause)| cause
                        )
                    ),
                    reason: if refusal.is_some() {
                        "paused because closing the finished work failed"
                    } else {
                        "the close status of the finished work could not be read"
                    },
                    blocked: true,
                }
            }
        });
    }
    // An open intent of another operation leaves no close in flight.
    let Ok(Some(intent)) =
        agent_runtime::journal::open_intent(intents, EffectOp::CloseResources, item)
    else {
        return None;
    };
    let seen = |key: &str, missing: &str| {
        intent
            .observation
            .as_ref()
            .and_then(|o| o.get(key))
            .and_then(Value::as_str)
            .unwrap_or(missing)
            .to_owned()
    };
    Some(CloseHold {
        technical: format!(
            "close unconfirmed (host_close={} cause={})",
            seen("host_close", "the host has not reported closure"),
            seen("cause", "no reason has been recorded")
        ),
        reason: "waiting for confirmation that the finished work has closed",
        blocked: false,
    })
}

struct Window {
    latest: Option<u64>,
    owner: Option<u64>,
}

#[allow(
    clippy::disallowed_methods,
    reason = "report windows compare report file times with actual mailbox attachment receipts"
)]
fn window(ctx: &Context, doc: &Document, session_start: Option<u64>) -> Result<Window> {
    let reach = crate::effects::fleet_reach(&ctx.settings)?;
    let events = Mailbox::new(reach.mail_program).events(&reach.mail_root)?;
    let attachments: BTreeSet<PathBuf> = events
        .iter()
        .filter(|e| e.kind() == "notice" && e.to.as_deref() == Some("owner"))
        .filter_map(|e| e.attach.as_deref())
        .map(PathBuf::from)
        .collect();
    let mut latest = None;
    let mut owner = None;
    let dir = &ctx.settings.store.progress_report_dir;
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(unjudged(&[
                ("path", &dir.display().to_string()),
                ("cause", &e.to_string()),
            ]));
        }
    };
    for entry in entries.into_iter().flatten() {
        let entry = entry.map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
        if !super::retention::is_progress_report(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let meta = entry
            .metadata()
            .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
        if !meta.is_file() {
            continue;
        }
        let at = meta
            .modified()
            .and_then(|t| t.duration_since(UNIX_EPOCH).map_err(std::io::Error::other))
            .map_err(|e| unjudged(&[("cause", &e.to_string())]))?
            .as_secs();
        latest = Some(latest.unwrap_or(0).max(at));
        let path = entry
            .path()
            .canonicalize()
            .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
        if attachments.contains(&path) {
            owner = Some(owner.unwrap_or(0).max(at));
        }
    }
    let start = match session_start {
        Some(start) => Some(start),
        None => {
            let mut start = None;
            for lane in doc
                .get("lanes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(stamp) = field(lane, "launched_at") else {
                    continue;
                };
                // An unread launch is never passed over: the fleet start it
                // might be would move every window.
                let at = clock::epoch_secs(stamp).ok_or_else(|| {
                    unjudged(&[
                        ("cause", "launched-at"),
                        ("item", field(lane, "item").unwrap_or("-")),
                    ])
                })?;
                start = Some(start.map_or(at, |s: u64| s.min(at)));
            }
            start
        }
    };
    Ok(Window {
        latest: latest.or(start),
        owner: owner.or(start),
    })
}

#[derive(Default)]
struct PhaseMerges {
    activity: Vec<super::github::Completion>,
    saved: Option<PrLanding>,
}

fn completions(
    ctx: &Context,
    doc: &Document,
    since: u64,
    now: u64,
    closed: &mut super::github::ClosedPulls,
) -> Result<(Vec<super::github::Completion>, BTreeSet<String>)> {
    let gh = super::github::handle(&ctx.gh);
    let lanes = lanes(doc)?;
    let repos = super::github::repositories(&ctx.repos, &lanes, &ctx.settings);
    let log = close_log(doc);
    let mut phases: BTreeMap<(String, Option<u64>), PhaseMerges> = BTreeMap::new();
    let mut rows = Vec::new();
    let mut joined = BTreeSet::new();
    for row in log.iter().filter(|row| field(row, "kind") == Some("cycle")) {
        let Some(at) = field(row, "at").and_then(clock::epoch_secs) else {
            return Err(unjudged(&[("cause", "cycle-time")]));
        };
        if let Some(delivery) = row.get("delivery") {
            let delivery: PrLanding = serde_json::from_value(delivery.clone())
                .map_err(|_| unjudged(&[("cause", "cycle-delivery")]))?;
            let item = field(row, "item").ok_or_else(|| unjudged(&[("cause", "cycle-item")]))?;
            let floor = last_close(log, item, delivery.merged_at);
            phases.entry((item.to_owned(), floor)).or_default().saved = Some(delivery);
        }
        let Some(text) = field(row, "text") else {
            continue;
        };
        if (since..now).contains(&at)
            && text.starts_with("cycle item=")
            && text.contains(" commit=")
        {
            let item = field(row, "item").unwrap_or("-");
            if let Some(lane) = lanes.iter().find(|lane| lane.item == item) {
                credit_joins(&mut joined, lane, last_close(log, item, at), at);
            }
            rows.push(super::github::Completion {
                item: item.to_owned(),
                repo: String::new(),
                number: 0,
                at,
                title: "direct push".to_owned(),
            });
        }
    }

    let mut eligible = BTreeSet::new();
    for lane in &lanes {
        let previous_close = last_close(log, &lane.item, now);
        let window = DeliveryWindow {
            since: Some(since),
            previous_close,
            before: Some(now),
        };
        let plan = DeliveryPlan::of(
            lane,
            lane.repo.as_deref(),
            &repos,
            &ctx.settings,
            window,
            None,
        );
        if lane.tracker.as_deref() == Some("github") {
            // The issue number belongs to its repository. Repository data
            // on undated legacy cycles can still guide ordinary inventory.
            eligible.extend(
                lane.repo
                    .as_deref()
                    .filter(|repo| !repo.is_empty())
                    .map(str::to_ascii_lowercase)
                    .or_else(|| super::github::recorded(lane).map(|(repo, _)| repo)),
            );
        } else {
            let undated_history = lane.status == LaneStatus::Done && previous_close.is_none();
            let legacy_phase = log
                .iter()
                .filter_map(cycle::close_boundary)
                .any(|(item, at)| {
                    item == lane.item
                        && (since..now).contains(&at)
                        && phases
                            .get(&(lane.item.clone(), last_close(log, item, at)))
                            .is_none_or(|phase| phase.saved.is_none())
                });
            eligible.extend(
                if undated_history || legacy_phase {
                    &repos
                } else {
                    plan.repositories()
                }
                .iter()
                .cloned(),
            );
        }
    }
    eligible.extend(
        phases
            .values()
            .filter_map(|phase| phase.saved.as_ref())
            .filter(|saved| (since..now).contains(&saved.merged_at))
            .map(|saved| saved.repo.clone()),
    );
    let ordinary_repos: Vec<_> = repos
        .iter()
        .filter(|repo| eligible.contains(*repo))
        .cloned()
        .collect();
    for row in super::github::report_merges(&gh, &ordinary_repos, &lanes, since, now, closed)? {
        let floor = last_close(log, &row.item, row.at);
        phases
            .entry((row.item.clone(), floor))
            .or_default()
            .activity
            .push(row);
    }

    let mut open = super::github::OpenPulls::default();
    for (
        (item, previous_close),
        PhaseMerges {
            mut activity,
            saved,
        },
    ) in phases
    {
        let saved_in_window = saved
            .as_ref()
            .is_some_and(|saved| (since..now).contains(&saved.merged_at));
        if activity.is_empty() && !saved_in_window {
            continue;
        }
        let lane = lanes.iter().find(|lane| lane.item == item);
        let current = previous_close == last_close(log, &item, now);
        let historical;
        let view = match (current, lane) {
            (true, Some(lane)) if lane.status != LaneStatus::Done => lane,
            (_, Some(lane)) => {
                let mut phase = lane.clone();
                // A later attempt's waiting pull and checkout cannot scope this phase.
                phase.status = LaneStatus::Stopped;
                phase.extra.remove("parked");
                phase.extra.remove("pending_pr");
                if phase.tracker.as_deref() != Some("github") {
                    phase.repo = None;
                }
                historical = phase;
                &historical
            }
            (_, None) => {
                historical = serde_json::from_value(json!({"item": item, "status": "stopped"}))?;
                &historical
            }
        };
        // A merge stamped in the same second as the full close can have
        // occurred before it. The next phase still starts strictly after it.
        let before = log
            .iter()
            .filter_map(cycle::close_boundary)
            .filter_map(|(owner, at)| {
                (owner == item && previous_close.is_none_or(|prior| at > prior)).then_some(at)
            })
            .min()
            .map_or(now, |at| now.min(at.saturating_add(1)));
        let window = DeliveryWindow {
            since: Some(since),
            previous_close,
            before: Some(before),
        };
        let proof = saved
            .as_ref()
            .map(|saved| PullKey::new(&saved.repo, saved.pr));
        let legacy_repo = if view.tracker.as_deref() == Some("github") {
            super::github::recorded(view).map(|(repo, _)| repo)
        } else {
            None
        };
        let plan = DeliveryPlan::of(
            view,
            view.repo
                .as_deref()
                .filter(|repo| !repo.is_empty())
                .or(legacy_repo.as_deref()),
            &repos,
            &ctx.settings,
            window,
            proof,
        );
        if let Some(key) = plan.exact() {
            // Ordinary PR activity remains visible except for a foreign row
            // that would stand in for this phase's bound pull number.
            activity.retain(|row| row.number != key.number || key.matches(&row.repo, row.number));
        }
        if (saved_in_window || (saved.is_none() && !view.carried.is_empty()))
            && let MergeChoice::Found(delivery) = cycle::resolve_delivery(
                &gh,
                view,
                &plan,
                super::github::TerminalMergeSource::Indexed {
                    closed,
                    open: &mut open,
                },
                DeliveryPolicy::Unique,
            )?
        {
            let mut visible = activity
                .iter()
                .any(|row| delivery.key.matches(&row.repo, row.number));
            if !visible && let Some(exact) = delivery.exact {
                activity.push(exact);
                visible = true;
            }
            if visible {
                if let Some(saved) = saved {
                    joined.extend(saved.carried_items);
                } else {
                    credit_joins(&mut joined, view, previous_close, delivery.at);
                }
            }
        }
        rows.extend(activity);
    }
    rows.sort_by_key(|row| row.at);
    Ok((rows, joined))
}

fn credit_joins(joined: &mut BTreeSet<String>, lane: &Lane, previous_close: Option<u64>, at: u64) {
    joined.extend(lane.carried.iter().filter_map(|join| {
        let joined_at = clock::epoch_secs(&join.at)?;
        (joined_at <= at && previous_close.is_none_or(|floor| joined_at > floor))
            .then(|| join.item.clone())
    }));
}

/// One row of the tracker CLI's safe issue list: the fields the created
/// count and the linked section read.
#[derive(serde::Deserialize)]
struct Created {
    id: String,
    title: String,
    url: String,
    created_at: String,
    parent_id: String,
    blocks: Vec<String>,
    blocked_by: Vec<String>,
    related: Vec<String>,
    description: Option<String>,
    blocked_by_launch: Option<Vec<String>>,
}

/// One row of the tracker CLI's triage selection: the times the closed
/// counts read, each empty while the issue is not in that status.
#[derive(serde::Deserialize)]
struct Closed {
    completed_at: String,
    canceled_at: String,
}

/// The issues one `issues list` filter bounds from the window's start
/// (`floor` names it, `select` the selection) across every team, kept where
/// `stamp` dates them in `[since, now)`: one whole list with no team filter,
/// so a count is never one team's or one page's. The report gets a plain
/// cause for a failed read, and stderr keeps the diagnostic under `figure`.
fn dated<T: serde::de::DeserializeOwned>(
    ctx: &Context,
    (figure, floor, select): (&str, &str, &str),
    stamp: fn(&T) -> &str,
    since: u64,
    now: u64,
) -> std::result::Result<Vec<T>, &'static str> {
    let from = clock::iso_utc(since);
    let read = escapes::command(
        &ctx.settings.roots.project,
        &ctx.settings.reads.tracker_cli,
        &[
            "issues",
            "list",
            floor,
            &from,
            "--select",
            select,
            "--max",
            "--format=safe",
        ],
        120,
    )
    .map_err(|failure| match failure {
        escapes::Failure::NotStarted => (
            "no-linear-cli".to_owned(),
            "The Linear reader is unavailable",
        ),
        escapes::Failure::TimedOut => (
            "linear-timed-out".to_owned(),
            "Linear took too long to respond",
        ),
        escapes::Failure::Failed(stderr) => match Quota::of_stderr(&stderr) {
            Some(quota) => (quota.line(now), LINEAR_QUOTA_REASON),
            None => ("linear-failed".to_owned(), "The Linear request failed"),
        },
    })
    .and_then(|text| {
        let unparsed = || {
            (
                "unparsed".to_owned(),
                "The Linear results could not be read",
            )
        };
        let rows: Vec<T> = serde_json::from_str(&text).map_err(|_| unparsed())?;
        let mut kept = Vec::new();
        for row in rows {
            let at = escapes::epoch(stamp(&row)).map_err(|_| unparsed())?;
            if at >= since && at < now {
                kept.push(row);
            }
        }
        Ok(kept)
    });
    read.map_err(|(key, cause)| {
        let _ = writeln!(std::io::stderr(), "report-{figure}-unread cause={key}");
        cause
    })
}

/// The issues created in the window, with the fields the linked section
/// reads.
fn created(ctx: &Context, since: u64, now: u64) -> std::result::Result<Vec<Created>, &'static str> {
    dated(
        ctx,
        ("created", "--created-since", "full"),
        |row: &Created| &row.created_at,
        since,
        now,
    )
}

/// The section's line for `issue` where it links to a fleet item, naming
/// each link: its parent, an issue it blocks, one blocking it, a related one.
fn linked(issue: &Created, items: &BTreeSet<&str>) -> Option<String> {
    let links: Vec<String> = std::iter::once((issue.parent_id.as_str(), "parent"))
        .chain(issue.blocks.iter().map(|id| (id.as_str(), "blocks")))
        .chain(
            issue
                .blocked_by
                .iter()
                .map(|id| (id.as_str(), "blocked by")),
        )
        .chain(issue.related.iter().map(|id| (id.as_str(), "related")))
        .filter(|(id, _)| items.contains(id))
        .map(|(id, kind)| format!("{} ({kind})", cell(id)))
        .collect();
    (!links.is_empty()).then(|| {
        format!(
            "- **[\\[{}\\]]({})** {}; links {}.\n",
            cell(&issue.id),
            cell(&issue.url),
            cell(&issue.title),
            links.join(", ")
        )
    })
}

/// A session's own due: its start is the cadence floor, and the fleet record
/// it names, if any, is the only one it reads; a session that names none
/// reads no fleet, so no fleet on its host counts toward it.
pub struct Session {
    pub start: u64,
    pub fleet: Option<PathBuf>,
}

/// Where the cadence stands before any GitHub read: answered, or owed the
/// landed-item count, the one step that reads GitHub.
pub enum Cadence {
    Answered(Option<String>),
    Count(Count),
}

/// The landed-item count a cadence owes: the fleet it reads and its window.
pub struct Count {
    policy: Policy,
    doc: Document,
    marker: u64,
    floor: u64,
}

pub fn due(ctx: &Context, now: u64, session: Option<&Session>) -> Result<Option<String>> {
    match cadence(ctx, now, session)? {
        Cadence::Answered(line) => Ok(line),
        Cadence::Count(owed) => landed(ctx, now, owed),
    }
}

/// Every due answer that reads no GitHub: off, no marker, the session's
/// quiet hours, the morning catch-up, minutes, no issue trigger.
pub fn cadence(ctx: &Context, now: u64, session: Option<&Session>) -> Result<Cadence> {
    let answered = |line: Option<String>| Ok(Cadence::Answered(line));
    let policy = Policy::of(&ctx.settings)?;
    if !policy.enabled {
        return answered(None);
    }
    let session_start = session.map(|s| s.start);
    let doc = match session {
        Some(Session { fleet: None, .. }) => Document::new(),
        Some(Session {
            fleet: Some(path), ..
        }) => match load_fleet(path) {
            Ok(doc) => doc,
            Err(Error::Runtime(agent_runtime::Error::RecordMissing { .. })) => Document::new(),
            Err(e) => return Err(e),
        },
        None => load_fleet(&ctx.fleet)?,
    };
    let window = window(ctx, &doc, session_start)?;
    let Some(marker) = (if session_start.is_some() {
        window.owner
    } else {
        window.latest
    }) else {
        return answered(None);
    };
    let quiet = policy.quiet_at(now)?;
    if session_start.is_some() && quiet {
        return answered(None);
    }
    let active = policy.minutes > 0 || policy.issues > 0;
    if session_start.is_none()
        && !quiet
        && active
        && let (Some(latest), Some(owner)) = (window.latest, window.owner)
        && latest > owner
        && policy.quiet_at(latest)?
    {
        return answered(Some(format!(
            "report-due reason=minutes since={}",
            clock::iso_utc(owner)
        )));
    }
    if policy.minutes > 0 && now.saturating_sub(marker) >= policy.minutes.saturating_mul(60) {
        return answered(Some(format!(
            "report-due reason=minutes since={}",
            clock::iso_utc(marker)
        )));
    }
    if policy.issues == 0 || (session_start.is_some() && doc.is_empty()) {
        return answered(None);
    }
    Ok(Cadence::Count(Count {
        floor: marker.max(now.saturating_sub(LOOKBACK)),
        policy,
        doc,
        marker,
    }))
}

/// The landed-item count: distinct items landed in the window, each
/// landing's item and the items joined to its lane, one recent item enough
/// where the lookback cut an older window.
pub fn landed(ctx: &Context, now: u64, owed: Count) -> Result<Option<String>> {
    let Count {
        policy,
        doc,
        marker,
        floor,
    } = owed;
    let (rows, mut items) = completions(
        ctx,
        &doc,
        floor,
        now,
        &mut super::github::ClosedPulls::default(),
    )?;
    items.extend(rows.into_iter().map(|row| row.item));
    let count = items.len() as u64;
    Ok(
        (count >= policy.issues || (floor > marker && count > 0)).then(|| {
            format!(
                "report-due reason=issues since={} landed={count}",
                clock::iso_utc(marker)
            )
        }),
    )
}

fn field<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the report duty's phase-stamp read per lane with a pull request and no recorded cycle, through the one runner under its tag"
)]
fn first_commit_of(
    github: &Path,
    number: u64,
    repo: &str,
) -> std::result::Result<Option<String>, String> {
    let number = number.to_string();
    let out = host::run_tagged(
        TAG,
        "github.sh",
        github,
        "pr-timeline",
        &["pr-timeline", &number, "--repo", repo],
        BOUND,
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "pr-timeline exit={}: {}",
            out.status.code().unwrap_or(-1),
            host::stderr_text(&out).trim()
        ));
    }
    let value: Value =
        serde_json::from_str(&host::stdout_text(&out)).map_err(|e| format!("pr-timeline: {e}"))?;
    match value.pointer("/stamps/first_commit") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(stamp)) => Ok(Some(stamp.clone())),
        Some(other) => Err(format!("pr-timeline: first_commit {other}")),
    }
}

fn pull_request(lane: &Value, default_repo: Option<&str>) -> Option<(u64, String)> {
    for key in ["pending_pr", "parked"] {
        let Some(record) = lane.get(key) else {
            continue;
        };
        let Some(number) = record.get("pr").and_then(Value::as_u64) else {
            continue;
        };
        let repo = record
            .get("repo")
            .and_then(Value::as_str)
            .or(field(lane, "repo"))
            .or(default_repo)?;
        return Some((number, repo.to_owned()));
    }
    None
}

fn span_line(github: &Path, lane: &Value, default_repo: Option<&str>) -> String {
    let item = field(lane, "item").unwrap_or("-");
    let launched = field(lane, "launched_at");
    let recorded = lane
        .pointer("/cycle/stamps/first_commit")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let first = match recorded {
        Some(stamp) => Ok(Some(stamp)),
        None => match pull_request(lane, default_repo) {
            Some((number, repo)) => first_commit_of(github, number, &repo),
            None => Ok(None),
        },
    };
    let (first_word, secs) = match &first {
        Ok(Some(stamp)) => {
            let secs = launched
                .and_then(clock::epoch_secs)
                .zip(clock::epoch_secs(stamp))
                .map(|(l, f)| f.saturating_sub(l).to_string());
            (stamp.clone(), secs)
        }
        Ok(None) => ("none".to_owned(), None),
        Err(cause) => {
            let _ = writeln!(std::io::stderr(), "report-span-unread item={item} {cause}");
            ("\"The GitHub timing read failed\"".to_owned(), None)
        }
    };
    let tier = field(lane, "tier").unwrap_or("-");
    format!(
        "  first-commit {item} launched={} first_commit={first_word} secs={} tier={tier}",
        launched.unwrap_or("-"),
        secs.as_deref().unwrap_or("-")
    )
}

/// A `lane-mail` refusal's keyed line naming the lane's own host or mailbox,
/// `(host-unreachable|mail-read-failed)=ITEM( |$)`: the lane is marked and
/// the report goes on; any other refusal stops it.
fn names_lane(keyed: &str, item: &str) -> bool {
    let Some((key, rest)) = keyed.split_once('=') else {
        return false;
    };
    matches!(key, "host-unreachable" | "mail-read-failed") && rest.split(' ').next() == Some(item)
}

fn cell(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

/// The opening accepted by Linear's require_issue_header_shape: an optional
/// owner-action header, then a Story whose quote can continue across lines.
fn story(description: &str) -> Option<StoryOutcome> {
    let mut lines = description.trim_start().lines().peekable();
    if lines.peek().is_some_and(|line| {
        line.strip_prefix("**")
            .and_then(|line| line.split_once(", what you do:** "))
            .is_some_and(|(name, _)| !name.is_empty() && !name.contains(char::is_whitespace))
    }) {
        lines.next();
    }
    let first = lines.by_ref().find(|line| !line.trim().is_empty())?;
    let Some(first) = first.strip_prefix("> **Story:**") else {
        return why(description).map(StoryOutcome::Plain).or_else(|| {
            // Older Linear descriptions begin with a Symptom paragraph.
            let symptom = first.strip_prefix("Symptom:")?;
            let paragraph = std::iter::once(symptom)
                .chain(lines.take_while(|line| !line.trim().is_empty()))
                .collect::<Vec<_>>()
                .join(" ");
            cell(&paragraph).rsplit(". ").find_map(plain_phrase)
        });
    };
    let opening = quoted_block(first, lines);
    let sentences: Vec<_> = opening.split(". ").collect();
    let first = sentences.first()?.trim();
    if first.is_empty() {
        return why(description).map(StoryOutcome::Plain);
    }
    let changes = sentences.iter().copied().filter_map(|text| {
        ["After this change", "After the change"]
            .into_iter()
            .find_map(|cue| text.strip_prefix(cue))
            .and_then(|after| after.strip_prefix(", ").or_else(|| after.strip_prefix(' ')))
            .or_else(|| text.starts_with("The new route ").then_some(text))
    });
    let purposes = sentences.iter().rev().filter(|text| text.contains(", so "));
    let mut unavailable = None;
    for candidate in changes.clone().chain(purposes.copied()).chain([first]) {
        let mut text = candidate.to_owned();
        // Keep the antecedent the author supplied when the outcome uses a
        // substitute noun or a pronoun for it.
        if let Some(rest) = candidate.strip_prefix("the value ")
            && opening
                .split_whitespace()
                .any(|word| word == "credential" || word == "credentials")
        {
            text = format!("The credential value {rest}");
        } else if let Some(rest) = candidate.strip_prefix("They are taken ")
            && opening.contains("those readings")
        {
            text = format!("The readings are taken {rest}");
        } else if let Some((subject, rest)) = candidate.split_once(" carry only ")
            && let Some((owner, files)) = subject.split_once(" `")
            && files.contains(".toml`")
        {
            text = format!("{owner} settings carry only {rest}");
        }
        match story_phrase(text.trim_end_matches('.')) {
            StoryOutcome::Plain(text) => return Some(StoryOutcome::Plain(text)),
            rejected => {
                unavailable.get_or_insert(rejected);
            }
        }
    }
    // A change sentence can include a separate exception or benefit.
    changes
        .flat_map(|sentence| {
            [
                sentence.split_once("; ").map(|(change, _)| change),
                sentence.split_once(", and ").map(|(_, benefit)| benefit),
            ]
            .into_iter()
            .flatten()
        })
        .find_map(plain_phrase)
        .or_else(|| why(description).map(StoryOutcome::Plain))
        .or(unavailable)
}

fn quoted_block<'a>(first: &'a str, lines: impl Iterator<Item = &'a str>) -> String {
    let block = std::iter::once(first)
        .chain(lines.map_while(|line| line.strip_prefix('>')))
        .collect::<Vec<_>>()
        .join(" ");
    cell(&block)
}

fn why(description: &str) -> Option<String> {
    let mut opening = description
        .lines()
        .take_while(|line| !line.starts_with("## "));
    let first = opening.find_map(|line| line.strip_prefix("> **Why this matters:**"))?;
    let block = quoted_block(first, opening);
    // Later sentences can refer back to the harm introduced in the first.
    let reason = block.split(". ").next()?.trim_end_matches('.');
    let reason = if let Some((prose, place)) = reason.rsplit_once(" on `")
        && let Some(place) = place.strip_suffix('`')
        && !place.is_empty()
        && place
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        format!("{prose} on {place}")
    } else {
        reason.to_owned()
    };
    (!reason.is_empty() && !technical_phrase(&reason)).then_some(reason)
}

fn plain_phrase(text: &str) -> Option<StoryOutcome> {
    let outcome = story_phrase(text.trim_end_matches('.'));
    outcome.plain().filter(|text| !text.is_empty())?;
    Some(outcome)
}

fn technical_phrase(text: &str) -> bool {
    text.contains(['`', '/', '#'])
        || text
            .split_whitespace()
            .any(|word| word.contains('_') || word.starts_with("gpt-") || word.contains(".toml"))
}

fn story_phrase(text: &str) -> StoryOutcome {
    if technical_phrase(text) {
        return StoryOutcome::Technical;
    }
    if text.starts_with("Today ")
        || text.starts_with("What remains")
        || [" failed", " could not be read", " were ", " by hand"]
            .iter()
            .any(|marker| text.contains(marker))
    {
        return StoryOutcome::Unclear;
    }
    StoryOutcome::Plain(text.to_owned())
}

enum StoryOutcome {
    Plain(String),
    Technical,
    Unclear,
}

impl StoryOutcome {
    fn plain(&self) -> Option<&str> {
        match self {
            Self::Plain(text) => Some(text),
            Self::Technical | Self::Unclear => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum IssueRef {
    Linear(String),
    GitHub(String, u64),
}

impl IssueRef {
    fn for_github_key(key: &str) -> Option<Self> {
        let (repo, number) = key.rsplit_once('#')?;
        Some(Self::GitHub(
            repo.to_ascii_lowercase(),
            number.parse().ok()?,
        ))
    }

    fn for_item(item: &str, lane: Option<&Lane>, primary: Option<&str>) -> Option<Self> {
        use super::verifying::{ReadingItem, is_reading_lane, reading_item};
        let repo = lane.and_then(|lane| lane.repo.as_deref()).or(primary);
        if is_reading_lane(item) {
            return match reading_item(lane?).ok()?.0 {
                ReadingItem::Linear(item) => Some(Self::Linear(item.to_owned())),
                ReadingItem::GitHub(repo, number) => {
                    Some(Self::GitHub(repo.to_ascii_lowercase(), number))
                }
            };
        }
        Self::from_tracker(
            item,
            super::tracker::tracker_of(lane.and_then(|lane| lane.tracker.as_deref()), item),
            repo,
        )
    }

    fn from_tracker(item: &str, tracker: &str, repo: Option<&str>) -> Option<Self> {
        if tracker == "linear" {
            let (team, number) = item.split_once('-')?;
            (!team.is_empty()
                && team.bytes().all(|b| b.is_ascii_alphanumeric())
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit()))
            .then(|| Self::Linear(item.to_owned()))
        } else {
            Some(Self::GitHub(
                repo?.to_ascii_lowercase(),
                item.strip_prefix("issue-")?.parse().ok()?,
            ))
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Linear(id) => id.clone(),
            Self::GitHub(_, number) => format!("issue-{number}"),
        }
    }
}

#[derive(Default)]
struct ReportIssue {
    url: Option<String>,
    outcome: Option<StoryOutcome>,
    launch: Option<LaunchHold>,
    github_body: Option<String>,
    linear_verification: Option<super::tracker::ReportVerification>,
}

#[derive(Clone)]
enum LaunchHold {
    Clear,
    Prerequisite(Option<String>),
    Other,
}

fn dependency_reason(outcome: Option<&str>) -> String {
    outcome.map_or_else(
        || "waiting for a change it depends on".to_owned(),
        |outcome| format!("waiting for the change that delivers “{outcome}”"),
    )
}

impl LaunchHold {
    fn github(issue: &Value) -> Option<Self> {
        let nodes = issue.pointer("/labels/nodes")?.as_array()?;
        if nodes.iter().any(|label| {
            field(label, "name").is_some_and(crate::ops::admission::is_github_blocked_label)
        }) {
            return Some(Self::Other);
        }
        let complete = issue.pointer("/labels/pageInfo/hasNextPage")?.as_bool() == Some(false)
            && nodes.iter().all(|label| field(label, "name").is_some());
        complete.then_some(Self::Clear)
    }

    fn reason(&self) -> Option<String> {
        match self {
            Self::Clear => None,
            Self::Prerequisite(outcome) => Some(dependency_reason(outcome.as_deref())),
            Self::Other => {
                Some("the issue was marked blocked and the reason is unavailable".to_owned())
            }
        }
    }
}

fn note_issue_read(source: &str, key: Option<&str>, cause: &str) {
    let item = key.map_or(String::new(), |id| format!(" issue={id}"));
    let _ = writeln!(
        std::io::stderr(),
        "report-issues-unread source={source}{item} cause={}",
        cell(cause)
    );
}

fn launch_hold(
    tracker: Option<&TrackerInventory>,
    id: &str,
    relation: Option<LaunchHold>,
) -> Option<LaunchHold> {
    use super::tracker::OpenHold;
    match tracker.and_then(|inventory| inventory.open.get(id)) {
        Some(OpenHold::Label) => Some(LaunchHold::Other),
        Some(OpenHold::Unblocked) => Some(LaunchHold::Clear),
        Some(OpenHold::Relation) => relation
            .filter(|hold| matches!(hold, LaunchHold::Prerequisite(_)))
            .or(Some(LaunchHold::Prerequisite(None))),
        None => relation,
    }
}

fn report_issues(
    ctx: &Context,
    requested: BTreeSet<IssueRef>,
    created: Option<&[Created]>,
    tracker: Option<&TrackerInventory>,
    now: u64,
) -> BTreeMap<IssueRef, ReportIssue> {
    use super::tracker::{BulkNode, Linear};
    use crate::verify::wire::Nullable;

    let mut issues = BTreeMap::new();
    let mut linear = BTreeSet::new();
    for row in created.into_iter().flatten() {
        issues.insert(
            IssueRef::Linear(row.id.clone()),
            ReportIssue {
                url: Some(row.url.clone()),
                outcome: row.description.as_deref().and_then(story),
                launch: launch_hold(
                    tracker,
                    &row.id,
                    row.blocked_by_launch
                        .as_ref()
                        .filter(|blockers| !blockers.is_empty())
                        .map(|_| LaunchHold::Prerequisite(None)),
                ),
                github_body: None,
                linear_verification: None,
            },
        );
    }
    for item in tracker
        .into_iter()
        .flat_map(|inventory| &inventory.verifying)
    {
        issues
            .entry(IssueRef::Linear(item.id.clone()))
            .or_insert_with(|| ReportIssue {
                outcome: story(&item.description),
                ..ReportIssue::default()
            });
        linear.extend(
            item.blocked_by_open
                .iter()
                .map(String::as_str)
                .filter(|id| !issues.contains_key(&IssueRef::Linear((*id).to_owned()))),
        );
    }
    linear.extend(
        created
            .into_iter()
            .flatten()
            .filter(|row| requested.contains(&IssueRef::Linear(row.id.clone())))
            .flat_map(|row| row.blocked_by_launch.iter().flatten().map(String::as_str))
            .filter(|id| !issues.contains_key(&IssueRef::Linear((*id).to_owned()))),
    );
    linear.extend(requested.iter().filter_map(|key| match key {
        IssueRef::Linear(id) if issues.get(key).is_none_or(|facts| facts.url.is_none()) => {
            Some(id.as_str())
        }
        _ => None,
    }));
    let outcome = |node: &BulkNode| match &node.description {
        Nullable::Present(description) => story(description),
        Nullable::Null | Nullable::Absent => None,
    };
    let linear: Vec<_> = linear.into_iter().collect();
    if !linear.is_empty() {
        match Linear::report_issues(&ctx.settings, &linear) {
            Ok(Answered::Value(reply)) => {
                for &id in &linear {
                    let Some(node) = reply.node(id) else {
                        note_issue_read("Linear", Some(id), "missing-row");
                        continue;
                    };
                    let mut launch = launch_hold(tracker, &node.identifier, None);
                    if matches!(launch, Some(LaunchHold::Prerequisite(_)))
                        && let Some(candidates) = node.open_report_blockers()
                    {
                        let mut eligible = candidates.into_iter().filter(|candidate| {
                            tracker.is_some_and(|read| {
                                read.open.contains_key(&candidate.identifier)
                                    && !read
                                        .verifying
                                        .iter()
                                        .any(|item| item.id == candidate.identifier)
                            })
                        });
                        let one = eligible.next().filter(|_| eligible.next().is_none());
                        let reason = one
                            .as_ref()
                            .and_then(outcome)
                            .and_then(|value| value.plain().map(str::to_owned));
                        launch = Some(LaunchHold::Prerequisite(reason));
                    }
                    let facts = issues
                        .entry(IssueRef::Linear(id.to_owned()))
                        .or_insert_with(|| ReportIssue {
                            outcome: outcome(node),
                            ..ReportIssue::default()
                        });
                    facts.url.clone_from(&node.url);
                    facts.linear_verification = node.report_verification();
                    if facts.launch.is_none() {
                        facts.launch = launch;
                    }
                }
            }
            Ok(Answered::Quota(quota)) => note_issue_read("Linear", None, &quota.line(now)),
            Err(cause) => note_issue_read("Linear", None, &cause.to_string()),
        }
    }
    for row in created.into_iter().flatten() {
        let Some([id]) = row.blocked_by_launch.as_deref() else {
            continue;
        };
        let outcome = issues
            .get(&IssueRef::Linear(id.clone()))
            .and_then(|facts| facts.outcome.as_ref())
            .and_then(StoryOutcome::plain)
            .map(str::to_owned);
        if let Some(facts) = issues.get_mut(&IssueRef::Linear(row.id.clone()))
            && matches!(facts.launch, Some(LaunchHold::Prerequisite(_)))
        {
            facts.launch = Some(LaunchHold::Prerequisite(outcome));
        }
    }
    let github: Vec<_> = requested
        .iter()
        .filter_map(|key| match key {
            IssueRef::GitHub(repo, number) => repo
                .split_once('/')
                .map(|(owner, name)| (key, owner, name, number)),
            IssueRef::Linear(_) => None,
        })
        .collect();
    if !github.is_empty() {
        let query: String = github.iter().enumerate().map(|(i, (_, owner, name, number))| {
            format!("i{i}: repository(owner:{}, name:{}) {{ issue(number:{number}) {{ body url labels(first:100) {{ nodes {{ name }} pageInfo {{ hasNextPage }} }} }} }} ",
                json!(owner), json!(name))
        }).collect();
        let query = format!("query=query ReportIssueStories {{ {query} }}");
        let gh = super::github::handle(&ctx.gh).tagged(TAG);
        let reply = match gh.run("issue-stories", &["api", "graphql", "-f", &query], None) {
            Ok(crate::verify::Answer::Printed { stdout, .. }) => {
                serde_json::from_slice::<Value>(&stdout).map_err(|cause| cause.to_string())
            }
            Ok(crate::verify::Answer::Failed(failed)) => {
                match serde_json::from_slice::<Value>(&failed.stdout) {
                    Ok(reply)
                        if reply
                            .get("errors")
                            .and_then(Value::as_array)
                            .is_some_and(|errors| !errors.is_empty()) =>
                    {
                        note_issue_read("GitHub", None, &failed.detail());
                        Ok(reply)
                    }
                    _ => Err(failed.detail()),
                }
            }
            Err(cause) => Err(cause.detail()),
        };
        match reply {
            Ok(reply) => {
                for (i, (key, ..)) in github.iter().enumerate() {
                    let issue = reply.pointer(&format!("/data/i{i}/issue"));
                    let Some(issue) = issue.filter(|issue| issue.is_object()) else {
                        note_issue_read("GitHub", Some(&key.label()), "missing-row");
                        continue;
                    };
                    let body = field(issue, "body");
                    issues.insert(
                        (*key).clone(),
                        ReportIssue {
                            url: field(issue, "url").map(str::to_owned),
                            outcome: body.and_then(story),
                            launch: LaunchHold::github(issue),
                            github_body: body.map(str::to_owned),
                            linear_verification: None,
                        },
                    );
                }
            }
            Err(cause) => note_issue_read("GitHub", None, &cause),
        }
    }
    issues
}

fn item_line(
    label: &str,
    issue: Option<&ReportIssue>,
    status: &str,
    following_reason: Option<&str>,
) -> String {
    let key = issue
        .and_then(|i| i.url.as_deref())
        .filter(|url| !url.is_empty())
        .map_or_else(|| cell(label), |url| format!("[{label}]({url})"));
    let outcome = match issue {
        None => "The issue details could not be read",
        Some(issue) => match &issue.outcome {
            None => "The expected benefit is unavailable",
            Some(StoryOutcome::Plain(text)) => text,
            Some(StoryOutcome::Technical) => "The Story is too technical to give a plain outcome",
            Some(StoryOutcome::Unclear) => "The Story does not state a clear outcome",
        },
    };
    if following_reason == Some(outcome) {
        format!("- {key} {status}.\n")
    } else {
        format!("- {key} {outcome} _({status})_.\n")
    }
}

/// The Verifying list where no tracker duty filled the slot, as in the
/// report verb's own process: the duty's list read for the configured
/// team, or the cause it did not answer.
fn verifying_read(
    ctx: &Context,
    now: u64,
) -> std::result::Result<TrackerInventory, (&'static str, String)> {
    let Some(team) = &ctx.settings.linear_team else {
        return Err((
            "The report needs a Linear team",
            format!("{LINEAR_TEAM_KEY} unset"),
        ));
    };
    match super::tracker::verifying_read(&ctx.settings, team, &ctx.fleet, now) {
        Ok(Answered::Value(inventory)) => Ok(inventory),
        Ok(Answered::Quota(quota)) => Err((LINEAR_QUOTA_REASON, quota.line(now))),
        Err(e) => Err(("The Linear list request failed", e.to_string())),
    }
}

fn queue_checks<'a>(
    ctx: &Context,
    fleet: &'a FleetState,
    repo: Option<&'a str>,
    now: u64,
) -> Result<QueuedLaunchChecks<'a>> {
    let host = super::heartbeat::admission_host(&ctx.settings, &ctx.gh);
    let quota_held = {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        latest.quota.as_ref().is_some_and(|quota| quota.holds(now))
    };
    let reads = crate::ops::admission::HeartbeatReads::new(quota_held);
    let env = agent_runtime::journal::Env {
        now_secs: now,
        now_nanos: u128::from(now) * 1_000_000_000,
        nonce: 0,
        owner: None,
    };
    lane::queued_launch_checks(&ctx.fleet, fleet, &env, repo, &host, &reads)
}

enum QueueWait {
    Ready,
    Blockers(Vec<String>),
    Files,
    MarkedBlocked,
    Terminal,
    Selection(&'static str),
    Unread,
    Other,
}

impl QueueWait {
    fn from_verdict(item: &str, verdict: Result<()>) -> Self {
        match verdict {
            Ok(()) => Self::Ready,
            Err(Error::LaunchBlocked { blockers, .. }) => Self::Blockers(blockers),
            Err(Error::ItemIneligible {
                cause: "selection-blocked",
                ..
            }) => Self::MarkedBlocked,
            Err(Error::ItemIneligible {
                cause: "selection-terminal",
                ..
            }) => Self::Terminal,
            Err(Error::ItemIneligible { cause, .. }) => match cause {
                "selection-verifying" => Self::Selection("the change is in final verification"),
                "selection-triage" => {
                    Self::Selection("waiting for the issue to be reviewed in triage")
                }
                "owner-ask" => {
                    Self::Selection("waiting for the owner's answer before work can continue")
                }
                "parent-with-children" | "agent-multi" => {
                    Self::Selection("the work starts through its individual items")
                }
                _ => Self::Other,
            },
            Err(error) if super::heartbeat::queued_file(&error).is_some() => Self::Files,
            Err(error) if error.key() == "join-unreachable" => error
                .fields()
                .into_iter()
                .find(|(field, _)| field == "blockers")
                .map_or(Self::Other, |(_, blockers)| {
                    Self::Blockers(blockers.split(',').map(str::to_owned).collect())
                }),
            Err(error)
                if super::heartbeat::queued_unread(&error)
                    || matches!(
                        error.key(),
                        "tracker-quota-held" | "queue-repo-unresolved" | "repo-invalid"
                    ) =>
            {
                note_admission_failure(Some(item), &error);
                Self::Unread
            }
            Err(_) => Self::Other,
        }
    }
}

fn note_admission_failure(item: Option<&str>, error: &Error) {
    let item = item.map_or(String::new(), |item| format!(" item={}", cell(item)));
    let _ = writeln!(
        std::io::stderr(),
        "report-admission-unread{item} operation={} cause={}",
        error.key(),
        cell(&error.to_string())
    );
}

/// The members of a lane's post-PR stop its Blocked line names; the store
/// writes each, so none has a default.
#[derive(serde::Deserialize)]
struct StopLine {
    name: String,
    gate: String,
    remaining: Vec<String>,
}

/// The Blocked lines of the fleet's standing launch holds at `now`: each
/// `standing[]` row whose `holds_launches` is `true`, less one whose `end`
/// is a time already past. An `end` naming an event or `until lifted`
/// holds until the overseer lifts the row. A `holds_launches` that is not
/// a boolean leaves open whether the row holds launches, so it is named
/// unread.
fn launch_holds(doc: &Document, now: u64, technical: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for row in doc
        .get("standing")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = row.get("id").map_or("unread".to_owned(), |id| {
            id.as_str().map_or_else(|| id.to_string(), str::to_owned)
        });
        match row.get("holds_launches") {
            None | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => {
                let end = field(row, "end").unwrap_or("unread");
                if crate::ops::store::standing_deadline(&row["end"]).is_some_and(|at| at <= now) {
                    continue;
                }
                let text = field(row, "text").filter(|text| !text.contains(['/', '\\', '`']));
                lines.push(if technical { format!(
                    "- Standing launch hold {}: {}; end: {}; since {}.\n",
                    cell(&id),
                    cell(field(row, "text").unwrap_or("unread")),
                    cell(end),
                    cell(field(row, "at").unwrap_or("unread"))
                ) } else if let Some(text) = text {
                    format!("- New work is on hold: {}\n", cell(text))
                } else {
                    "- New work is on hold and a plain reason is unavailable.\n".to_owned()
                });
            }
            Some(_) if !technical => lines.push("- A standing instruction could not be checked for a delay.\n".into()),
            Some(other) => lines.push(format!(
                "- Unread standing row {}: holds_launches is {}; source: the fleet's standing instructions; as of {}.\n",
                cell(&id),
                cell(&other.to_string()),
                clock::iso_utc(now)
            )),
        }
    }
    lines
}

pub fn render(ctx: &Context, now: u64) -> Result<String> {
    let technical = ctx.settings.report_value(TECHNICAL_KEY) == Some("on");
    let policy = Policy::of(&ctx.settings)?;
    let comparison = escape_week(&ctx.settings)?;
    let doc = load_fleet(&ctx.fleet)?;
    let lanes = lanes(&doc)?;
    let window = window(ctx, &doc, None)?;
    let since = window.owner.unwrap_or(now);
    let floor = since.max(now.saturating_sub(LOOKBACK));
    let window_text = format!("{} to {}", clock::iso_utc(since), clock::iso_utc(now));
    let mut out = String::from(
        "> **Overall:** Work status follows from the fleet records.\n\n> **What's going well:** Completed work is listed below.\n\n> **What's not going well:** Unread figures need a reading before a conclusion.\n\n```\nNumbers\n```\n\n",
    );
    if !technical {
        out.push_str(&format!(
            "Linear counts these issues across all teams from {window_text}.\n\n"
        ));
    }
    let created = created(ctx, since, now);
    // Linear dates a status entry, never a merge, so the Numbers have no
    // merged row: Completed lists the merges GitHub reads. Verified counts
    // every entry into a completed status, whoever set it, Linear's GitHub
    // integration marking an issue Done on merge included.
    let verified = dated(
        ctx,
        ("verified", "--completed-since", "triage"),
        |row: &Closed| &row.completed_at,
        since,
        now,
    );
    let cancelled = dated(
        ctx,
        ("cancelled", "--canceled-since", "triage"),
        |row: &Closed| &row.canceled_at,
        since,
        now,
    );
    for (name, count) in [
        ("Issues created", created.as_ref().map(Vec::len)),
        ("Issues verified", verified.as_ref().map(Vec::len)),
        ("Issues cancelled", cancelled.as_ref().map(Vec::len)),
    ] {
        let count = count.map_or_else(|cause| (*cause).to_owned(), |n| n.to_string());
        out.push_str(&if technical {
            format!("- {name}: {count}; source: Linear, all teams; window: {window_text}.\n")
        } else {
            format!("- {name} in this report period: {count}.\n")
        });
    }
    let known = ["approved-on-rerequest", "fallback", "declined-unchanged"];
    let mut counts = [0_u64; 4];
    for row in doc
        .get("fleet_log")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| field(row, "kind") == Some("use1"))
    {
        let at = field(row, "at")
            .and_then(clock::epoch_secs)
            .ok_or_else(|| unjudged(&[("cause", "use1-time")]))?;
        if at >= since && at < now {
            let index = known
                .iter()
                .position(|outcome| Some(*outcome) == field(row, "outcome"))
                .unwrap_or(3);
            counts[index] += 1;
        }
    }
    if !technical {
        let [approved, fallback, unchanged, unrecognized] = counts;
        if counts != [0; 4] {
            out.push_str(&format!("\nReview approvals: {approved} after a second request, {fallback} from a substitute reviewer, {unchanged} by the overseer after comments were answered on unchanged work, {unrecognized} with no recorded reason.\n"));
        }
    } else if counts.iter().all(|n| *n == 0) {
        out.push_str("\nUse 1: none\n");
    } else {
        out.push_str(&format!(
            "\nUse 1: approved-on-rerequest={} fallback={} declined-unchanged={}",
            counts[0], counts[1], counts[2]
        ));
        if counts[3] > 0 {
            out.push_str(&format!(" unrecognized={}", counts[3]));
        }
        out.push('\n');
    }
    let (slot, github_slot) = {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        (
            latest.tracker.clone(),
            latest
                .github
                .as_ref()
                .filter(|_| !technical)
                .map(|inventory| (inventory.verifying.clone(), inventory.merge_unread.clone())),
        )
    };
    let tracker = match slot {
        Some(inventory) => Ok(inventory),
        None => verifying_read(ctx, now),
    };
    let verifying: BTreeSet<String> = tracker
        .iter()
        .flat_map(|inventory| inventory.verifying.iter().map(|item| item.id.clone()))
        .collect();
    let mut closed = super::github::ClosedPulls::default();
    let mut verification_repos = if technical {
        Vec::new()
    } else {
        super::github::repositories(&ctx.repos, &lanes, &ctx.settings)
    };
    if github_slot.is_some() {
        let audited = super::github::audit_repositories(&ctx.repos, &ctx.settings);
        verification_repos.retain(|repo| !audited.contains(repo));
    }
    let super::github::VerificationRead {
        items,
        unread,
        refused: github_refused,
    } = super::github::report_verifying(
        &super::github::handle(&ctx.gh).tagged(TAG),
        &verification_repos,
        &mut closed,
    );
    let (mut github_items, old_unread) = github_slot.unwrap_or_default();
    github_items.extend(items);
    let mut github_unread: BTreeMap<_, _> = unread
        .into_iter()
        .filter_map(|(id, cause)| Some((IssueRef::for_github_key(&id)?, cause)))
        .collect();
    for key in old_unread
        .iter()
        .filter_map(|id| IssueRef::for_github_key(id))
    {
        github_unread
            .entry(key)
            .or_insert_with(|| "latest merge history is incomplete".to_owned());
    }
    let merged = completions(ctx, &doc, floor, now, &mut closed).map(|(rows, _)| rows);
    let launched: BTreeSet<_> = lanes.iter().map(|lane| lane.item.as_str()).collect();
    let linked_created: Vec<_> = created
        .iter()
        .flatten()
        .filter_map(|issue| linked(issue, &launched).map(|line| (issue, line)))
        .collect();
    let fleet = (!technical).then(|| FleetState::view(&ctx.fleet, &doc));
    let limit = usize::try_from(policy.upcoming).unwrap_or(usize::MAX);
    let queue_repo = ctx.repos.first().map(String::as_str);
    let mut queue_refs = BTreeMap::new();
    let queue: Vec<_> = if let Some(Ok(fleet)) = &fleet {
        lane::queued_launch_candidates(fleet, queue_repo)
            .take(limit)
            .map(|candidate| {
                let repo = candidate
                    .repo
                    .filter(|repo| crate::verify::validate_repo(repo).is_ok());
                queue_refs.insert(
                    candidate.item,
                    candidate
                        .tracker
                        .and_then(|tracker| IssueRef::from_tracker(candidate.item, tracker, repo)),
                );
                candidate.item
            })
            .collect()
    } else {
        doc.get("launch_queue")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|key| !launched.contains(key))
            .take(limit)
            .collect()
    };
    let admission = match &fleet {
        Some(Ok(fleet)) if !queue.is_empty() => queue_checks(ctx, fleet, queue_repo, now)
            .inspect_err(|error| note_admission_failure(None, error))
            .ok(),
        Some(Err(error)) => {
            note_admission_failure(None, error);
            None
        }
        _ => None,
    };
    let (at_capacity, queue_checks) = match admission {
        Some(QueuedLaunchChecks::AtCapacity) => (true, BTreeMap::new()),
        Some(QueuedLaunchChecks::Judged(checks)) => (
            false,
            checks
                .into_iter()
                .map(|(id, verdict)| (id, QueueWait::from_verdict(id, verdict)))
                .collect(),
        ),
        None => (false, BTreeMap::new()),
    };
    let baseline = super::Baseline::load(&super::Paths::of(&ctx.fleet)?.baseline)?;
    let idle = baseline
        .get(super::heartbeat::OPEN_ROW, "fleet")
        .map(serde_json::from_str::<(u64, Vec<String>)>)
        .transpose()?;
    let intents = intents(&doc)?;
    use super::ended::RecordedWait;
    let waits: BTreeMap<_, _> = lanes
        .iter()
        .filter(|_| !technical)
        .filter_map(|lane| super::ended::report_wait(lane).map(|wait| (lane.item.as_str(), wait)))
        .collect();
    let mut recorded_pulls = BTreeMap::new();
    for lane in lanes.iter().filter(|_| !technical) {
        if let Some(pull) = super::github::recorded(lane) {
            recorded_pulls
                .entry(pull)
                .and_modify(|item| *item = None)
                .or_insert(Some(lane.item.as_str()));
        }
    }
    let dependencies: BTreeMap<_, _> = waits
        .iter()
        .filter_map(|(&item, wait)| {
            let (RecordedWait::Dependency(dependency)
            | RecordedWait::MergeAfterDependency(dependency)) = wait
            else {
                return None;
            };
            let key = (
                dependency.repo.as_deref()?.to_ascii_lowercase(),
                dependency.number,
            );
            Some((item, (*recorded_pulls.get(&key)?)?))
        })
        .collect();
    let lane_issue_ref = |item: &str| {
        IssueRef::for_item(
            item,
            lanes.iter().rfind(|lane| lane.item == item),
            ctx.repos.first().map(String::as_str),
        )
    };
    let issue_ref = |item: &str| {
        if !technical && queue.contains(&item) {
            queue_refs.get(item).cloned().flatten()
        } else {
            lane_issue_ref(item)
        }
    };
    let completion_ref = |row: &super::github::Completion| match lane_issue_ref(&row.item) {
        Some(IssueRef::GitHub(_, number)) if !row.repo.is_empty() => {
            Some(IssueRef::GitHub(row.repo.to_ascii_lowercase(), number))
        }
        key @ Some(_) => key,
        None => IssueRef::for_item(&row.item, None, Some(&row.repo)),
    };
    let issues = if technical {
        BTreeMap::new()
    } else {
        let blocked_by = queue
            .iter()
            .filter_map(|id| match queue_checks.get(id) {
                Some(QueueWait::Blockers(blockers)) => Some(blockers),
                _ => None,
            })
            .flatten();
        let items = lanes
            .iter()
            .filter(|lane| lane.status != LaneStatus::Done)
            .map(|lane| lane.item.as_str())
            .chain(verifying.iter().map(String::as_str))
            .chain(queue.iter().copied())
            .chain(blocked_by.map(String::as_str))
            .chain(dependencies.values().copied())
            .chain(linked_created.iter().map(|(issue, _)| issue.id.as_str()))
            .chain(idle.iter().flat_map(|(_, rows)| rows).filter_map(|row| {
                match super::heartbeat::idle_row(row) {
                    super::heartbeat::IdleRow::Item(item) => Some(item),
                    _ => None,
                }
            }))
            .filter_map(issue_ref)
            .chain(merged.iter().flatten().filter_map(completion_ref))
            .chain(github_unread.keys().cloned())
            .chain(
                github_items
                    .iter()
                    .map(|item| IssueRef::GitHub(item.repo.to_ascii_lowercase(), item.number)),
            )
            .collect();
        report_issues(
            ctx,
            items,
            created.as_deref().ok(),
            tracker.as_ref().ok(),
            now,
        )
    };
    let facts = |item: &str| issue_ref(item).and_then(|key| issues.get(&key));
    let plain_key =
        |key: &IssueRef, status: &str| item_line(&key.label(), issues.get(key), status, None);
    let plain = |item: &str, status: &str| {
        if let Some(key) = issue_ref(item) {
            plain_key(&key, status)
        } else {
            let label = if super::verifying::is_reading_lane(item) {
                "Verification worker"
            } else {
                item
            };
            item_line(label, None, status, None)
        }
    };
    let benefit = |id: &str| {
        facts(id)
            .and_then(|issue| issue.outcome.as_ref())
            .and_then(StoryOutcome::plain)
    };
    let launch = |id: &str| {
        launch_hold(
            tracker.as_ref().ok(),
            id,
            facts(id).and_then(|issue| issue.launch.clone()),
        )
    };
    use super::verifying::ReportCheck;
    let check_status = |key: &IssueRef, result: &ReportCheck| -> &'static str {
        match result {
            ReportCheck::Clear => "the checklist has no remaining final checks",
            ReportCheck::Pending(status) => status,
            ReportCheck::Invalid => "the final checklist needs correction before it can be checked",
            ReportCheck::Unread(cause) => {
                let source = if matches!(key, IssueRef::Linear(_)) {
                    "Linear"
                } else {
                    "GitHub"
                };
                note_issue_read(source, Some(&key.label()), cause);
                "the final checklist could not be read"
            }
        }
    };
    let mut extra_checks: BTreeMap<_, _> = github_unread
        .into_iter()
        .map(|(key, cause)| (key, ReportCheck::Unread(cause)))
        .collect();
    for item in github_items {
        let key = IssueRef::GitHub(item.repo.to_ascii_lowercase(), item.number);
        extra_checks.entry(key).or_insert_with(|| {
            super::verifying::report_check(
                &ctx.settings,
                &item.item.description,
                false,
                Some(&item.repo),
                now,
            )
        });
    }
    let mut reviewed = BTreeSet::new();
    for key in merged
        .iter()
        .flatten()
        .filter(|_| !technical)
        .filter_map(completion_ref)
    {
        if extra_checks.contains_key(&key) || !reviewed.insert(key.clone()) {
            continue;
        }
        let check = match &key {
            IssueRef::GitHub(repo, _) => {
                match issues
                    .get(&key)
                    .and_then(|issue| issue.github_body.as_deref())
                {
                    Some(body) if !super::github::has_post_merge_box(body) => continue,
                    Some(body) if !github_refused.contains_key(repo) => {
                        super::verifying::report_check(&ctx.settings, body, false, Some(repo), now)
                    }
                    Some(_) => {
                        ReportCheck::Unread("GitHub verification list unavailable".to_owned())
                    }
                    None => ReportCheck::Unread("issue body unavailable".to_owned()),
                }
            }
            IssueRef::Linear(id) => {
                use super::tracker::ReportVerification;
                if verifying.contains(id) {
                    continue;
                }
                let classify = |evidence: &ReportVerification| match evidence {
                    ReportVerification::Clear => ReportCheck::Clear,
                    ReportVerification::Checklist(body) => {
                        super::verifying::report_check(&ctx.settings, body, false, None, now)
                    }
                    ReportVerification::ReadIssue => {
                        ReportCheck::Unread("issue body unavailable".to_owned())
                    }
                };
                match issues
                    .get(&key)
                    .and_then(|issue| issue.linear_verification.as_ref())
                {
                    Some(
                        evidence @ (ReportVerification::Clear | ReportVerification::Checklist(_)),
                    ) => classify(evidence),
                    None if tracker
                        .as_ref()
                        .is_ok_and(|inventory| inventory.open.contains_key(id)) =>
                    {
                        continue;
                    }
                    Some(ReportVerification::ReadIssue) | None => {
                        match super::tracker::Linear::report_verification(&ctx.settings, id) {
                            Ok(Answered::Value(evidence)) => classify(&evidence),
                            Ok(Answered::Quota(quota)) => ReportCheck::Unread(quota.line(now)),
                            Err(error) => ReportCheck::Unread(error.to_string()),
                        }
                    }
                }
            }
        };
        extra_checks.insert(key, check);
    }
    extra_checks.retain(|_, check| !matches!(check, ReportCheck::Clear));
    let linear_unread = extra_checks.iter().any(|(key, check)| {
        matches!(key, IssueRef::Linear(_)) && matches!(check, ReportCheck::Unread(_))
    });
    match &tracker {
        Ok(inventory) => {
            let count = inventory.verifying.iter().filter(|i| !i.container).count() + extra_checks.len();
            out.push_str(&if technical { format!(
                "\nPost-merge items waiting: {}; source: tracker duty; read at {}.\n",
                count,
                clock::iso_utc(inventory.read_at)
            ) } else { format!("\nPost-merge items waiting: {count}.\n") });
            for item in inventory.verifying.iter().filter(|i| !i.container) {
                out.push_str(&if technical { format!(
                    "- {}: post-merge checks; issue stage age=unread (no stage-entry reader, as of {}); issue created {}.\n",
                    cell(&item.id),
                    clock::iso_utc(now),
                    cell(&item.created_at)
                ) } else {
                    let key = IssueRef::Linear(item.id.clone());
                    let status = check_status(&key, &super::verifying::report_check(
                        &ctx.settings, &item.description, item.container, None, now));
                    let status = match item.blocked_by_open.first() {
                        Some(id) => format!("{} and {status}", dependency_reason(benefit(id))),
                        None => status.to_owned(),
                    };
                    plain(&item.id, &status)
                });
            }
        }
        Err((reason, _)) if !technical => {
            out.push_str(&format!("\nPost-merge items waiting: {reason}.\n"));
        }
        Err((_, cause)) => out.push_str(&format!(
            "\nPost-merge checks waiting: unread ({cause}); source: the tracker duty's verifying read; as of {}.\n",
            clock::iso_utc(now)
        )),
    }
    if !github_refused.is_empty() {
        for (repo, error) in &github_refused {
            note_issue_read("GitHub", None, &format!("repo={repo} {error}"));
        }
        out.push_str("- Some GitHub final checks could not be read.\n");
    }
    for (key, check) in &extra_checks {
        out.push_str(&plain_key(key, check_status(key, check)));
    }
    out.push_str("\nActive workers:\n");
    let scripts = ctx
        .settings
        .roots
        .project
        .join(".agents/skills/orch/scripts");
    let mut past = Vec::new();
    let mut lane_blockers = Vec::new();
    let mut reasons = BTreeMap::new();
    let mut activity = BTreeMap::new();
    if !technical {
        for lane in lanes.iter().filter(|lane| lane.status != LaneStatus::Done) {
            let item = lane.item.as_str();
            let github = matches!(
                IssueRef::for_item(item, Some(lane), Some("")),
                Some(IssueRef::GitHub(..))
            );
            let launch = launch(item);
            let current_hold = launch.as_ref().and_then(LaunchHold::reason);
            let hold = hold(&baseline, &intents, item);
            let reason = if let Some(hold) = hold {
                Some((hold.reason.to_owned(), hold.blocked))
            } else {
                match waits.get(item) {
                    Some(RecordedWait::Merge) if !lane.status.in_flight() => {
                        Some(("waiting for its change to be integrated".to_owned(), false))
                    }
                    Some(RecordedWait::MergeAfterDependency(_) | RecordedWait::Dependency(_)) => {
                        let mut status = dependencies.get(item).and_then(|target| benefit(target))
                            .map_or_else(
                                || "waiting for a related change to be integrated".to_owned(),
                                |outcome| format!("waiting for the change that delivers “{outcome}” to be integrated"),
                            );
                        if launch.is_none() && github {
                            status.push_str(" and the current tracker hold could not be checked");
                        }
                        Some((current_hold.unwrap_or(status), true))
                    }
                    Some(RecordedWait::Owner) => Some((
                        "waiting for the owner's answer before work can continue".to_owned(),
                        true,
                    )),
                    Some(RecordedWait::Hold) => Some((
                        "on hold until the overseer restarts the work".to_owned(),
                        true,
                    )),
                    Some(RecordedWait::Unread) => Some((
                        "the reason work is paused could not be read".to_owned(),
                        true,
                    )),
                    Some(RecordedWait::Merge) | None => current_hold.map(|reason| (reason, true)),
                }
            };
            if let Some(reason) = reason {
                reasons.insert(item, reason);
            } else if launch.is_none()
                && !super::verifying::is_reading_lane(item)
                && matches!(lane.status, LaneStatus::Preparing | LaneStatus::Running)
            {
                reasons.insert(
                    item,
                    (
                        "whether another change is blocking the work could not be read".to_owned(),
                        !github,
                    ),
                );
            }
        }
        for &item in &queue {
            let file_wait = super::heartbeat::queued_file_wait(&baseline, item);
            let with_hold = |status: &str| {
                launch(item)
                    .and_then(|hold| hold.reason())
                    .map_or_else(|| status.to_owned(), |hold| format!("{hold} and {status}"))
            };
            let unread = || {
                with_hold(if file_wait {
                    "last seen waiting for shared files and the current start check could not be read"
                } else {
                    "whether the work can start could not be read"
                })
            };
            let verdict = queue_checks.get(item);
            let reason = match verdict {
                Some(QueueWait::Ready) => None,
                Some(QueueWait::Blockers(blockers)) => {
                    Some(dependency_reason(match blockers.as_slice() {
                        [id] => benefit(id),
                        _ => None,
                    }))
                }
                Some(QueueWait::MarkedBlocked) => LaunchHold::Other.reason(),
                Some(QueueWait::Files) => {
                    Some("waiting for another change that needs the same files".to_owned())
                }
                Some(QueueWait::Terminal) => {
                    Some("the issue has ended and can no longer start".to_owned())
                }
                Some(QueueWait::Selection(reason)) => Some((*reason).to_owned()),
                Some(QueueWait::Other) => {
                    Some("waiting for the overseer to clear a start requirement".to_owned())
                }
                None if at_capacity => Some(with_hold("waiting for a worker slot to open")),
                Some(QueueWait::Unread) => Some(unread()),
                None => Some(with_hold("the current queue admission could not be read")),
            };
            if let Some(reason) = reason {
                reasons.insert(
                    item,
                    (reason, !matches!(verdict, Some(QueueWait::Terminal))),
                );
            }
        }
        for item in
            idle.iter().flat_map(|(_, rows)| rows).filter_map(
                |row| match super::heartbeat::idle_row(row) {
                    super::heartbeat::IdleRow::Item(item) => Some(item),
                    _ => None,
                },
            )
        {
            reasons
                .entry(item)
                .and_modify(|(reason, blocked)| {
                    if !*blocked {
                        reason.push_str(" and no worker was active when the submission last showed a delay");
                        *blocked = true;
                    }
                })
                .or_insert_with(|| {
                    (
                        "the submitted change showed a delay with no active worker at the last check".to_owned(),
                        true,
                    )
                });
        }
    }
    let mut unread = BTreeMap::new();
    for lane in lanes
        .iter()
        .filter(|l| matches!(l.status, LaneStatus::Running | LaneStatus::Preparing))
    {
        let duration = lane
            .launched_at
            .as_deref()
            .and_then(clock::epoch_secs)
            .map(|t| now.saturating_sub(t));
        let row = technical.then(|| {
            let identity = format!(
            "{} account={} host={} session={}",
            lane.harness.as_deref().unwrap_or("unread"),
            lane.account.as_deref().unwrap_or("unread"),
            super::hosted::host_of(lane),
            lane.session_id.as_deref().unwrap_or("unread")
            );
            format!(
            "- {}: {:?}; {identity}; job duration={} seconds; issue stage age=unread (no stage-entry reader, as of {}).\n",
            lane.item,
            lane.status,
            duration.map_or("unread".to_owned(), |n| n.to_string()),
            clock::iso_utc(now)
            )
        });
        if let Some(row) = &row {
            out.push_str(row);
        }
        let mut status = if lane.status == LaneStatus::Preparing {
            "getting ready to start"
        } else if super::verifying::is_reading_lane(&lane.item) {
            "checking whether the change works"
        } else {
            "work is underway"
        };
        match super::lanes::status(&ctx.settings, &ctx.fleet, &lane.item) {
            Ok(facts) => {
                let word = |key| facts.get(key).and_then(Value::as_str).unwrap_or("unread");
                if technical {
                    out.push_str(&format!(
                        "  - Status: {}; stage: {}.\n",
                        cell(word("state")),
                        cell(word("stage"))
                    ));
                    out.push_str(&format!("  - Rounds: review_rounds={} fix_receipts={} validation_runs={} restacks={} repeated_class_rounds={}.\n",word("review_rounds"),word("fix_receipts"),word("validation_runs"),word("restacks"),word("repeated_class_rounds")));
                }
                match word("state") {
                    state @ ("walled" | "asking" | "rate-limit-switch") => {
                        if technical {
                            lane_blockers.push(format!(
                                "- {}: {}; {}.\n",
                                cell(&lane.item),
                                word("state"),
                                cell(
                                    facts
                                        .get("banner")
                                        .and_then(Value::as_str)
                                        .unwrap_or("lane status requires attention")
                                )
                            ));
                        }
                        reasons.insert(
                            lane.item.as_str(),
                            (
                                match (state, word("kind")) {
                                    ("asking", _) => {
                                        "waiting for an answer before work can continue"
                                    }
                                    ("rate-limit-switch", _) => {
                                        "waiting to switch accounts after reaching a usage limit"
                                    }
                                    ("walled", "auth") => {
                                        "paused because the worker could not sign in"
                                    }
                                    ("walled", "usage") => {
                                        "paused because the account reached its usage limit"
                                    }
                                    _ => "paused because the account is unavailable",
                                }
                                .to_owned(),
                                true,
                            ),
                        );
                    }
                    // A read that failed or settles nothing leaves open
                    // whether the lane is blocked.
                    state @ ("unreadable" | "unjudged") => {
                        status = "the current work status is unavailable";
                        unread.insert(&lane.item, format!("{state} ({})", word("cause")));
                    }
                    "exited" | "gone" => status = "the worker stopped",
                    "working" => {
                        status = if super::verifying::is_reading_lane(&lane.item) {
                            "checking whether the change works"
                        } else {
                            "work is underway"
                        }
                    }
                    "idle" => {
                        let reason = if facts.get("capacity").and_then(Value::as_bool) == Some(true)
                        {
                            Some("paused because the provider has no capacity")
                        } else if word("cause") == "api-error" {
                            Some("paused because the provider did not complete the request")
                        } else {
                            None
                        };
                        status = "the worker is paused";
                        if let Some(reason) = reason {
                            reasons.insert(lane.item.as_str(), (reason.to_owned(), true));
                        }
                    }
                    _ => {}
                }
                if let Some(stop) = facts.get("post_pr_stop").filter(|stop| !stop.is_null()) {
                    match serde_json::from_value::<StopLine>(stop.clone()) {
                        Ok(stop) if technical => lane_blockers.push(format!(
                            "- {} waits on a stopped {} gate, {}: {}\n",
                            cell(&lane.item),
                            cell(&stop.gate),
                            cell(&stop.name),
                            cell(&stop.remaining.join("; "))
                        )),
                        Ok(stop) => {
                            reasons.insert(
                                lane.item.as_str(),
                                (
                                    match (stop.gate.as_str(), stop.name.as_str()) {
                                        ("merge", "disarm-unconfirmed") => {
                                            "the change can still merge while no worker is watching"
                                        }
                                        ("merge", _) => {
                                            "paused because the change cannot be merged safely yet"
                                        }
                                        ("review", _) => {
                                            "paused because the review needs attention"
                                        }
                                        ("checks" | "ci", _) => {
                                            "paused because the automated checks need attention"
                                        }
                                        _ => "paused because a required check needs attention",
                                    }
                                    .to_owned(),
                                    true,
                                ),
                            );
                        }
                        // A stop the store's writer would refuse settles
                        // nothing, so the lane is not read as unblocked.
                        Err(cause) => {
                            unread
                                .entry(&lane.item)
                                .or_insert(format!("post_pr_stop unreadable ({cause})"));
                        }
                    }
                } else if word("stage") == "unread" {
                    let cause = unread.entry(&lane.item).or_default();
                    if !cause.is_empty() {
                        cause.push_str("; ");
                    }
                    cause.push_str("post_pr_stop unread");
                    if let Some(detail) = facts.get("counts_cause").and_then(Value::as_str) {
                        cause.push_str(&format!(" ({detail})"));
                    }
                }
            }
            Err(cause) => {
                status = "the current work status is unavailable";
                if technical {
                    out.push_str(&format!(
                        "  - Lane facts: unread ({}).\n",
                        cell(&cause.to_string())
                    ));
                }
                unread.insert(&lane.item, cause.to_string());
            }
        }
        let row = row.unwrap_or_else(|| {
            activity.insert(lane.item.as_str(), status);
            let status = reasons
                .get(lane.item.as_str())
                .map_or(status, |(reason, _)| reason);
            let row = plain(&lane.item, status);
            out.push_str(&row);
            row
        });
        if duration.is_some_and(|n| n > 12600) {
            past.push(
                if !technical
                    && status == "work is underway"
                    && !reasons.contains_key(lane.item.as_str())
                {
                    plain(
                        &lane.item,
                        "work continues and the reason it is taking longer is unavailable",
                    )
                } else {
                    row
                },
            );
        }
        if technical && lane.status == LaneStatus::Running {
            let context = super::hosted::capabilities(&scripts, super::hosted::host_of(lane))
                .map(|caps| super::context::lane(lane, caps.files, &scripts, now));
            let reading = match context {
                Ok(super::context::LaneContext::Own { record, standing }) => match &record.gap {
                    Some(gap) => format!("gap={gap} standing={standing:?}"),
                    None => format!(
                        "tokens={} window={} standing={standing:?}",
                        record.tokens.map_or("unread".to_owned(), |n| n.to_string()),
                        record.window.map_or("unread".to_owned(), |n| n.to_string())
                    ),
                },
                Ok(super::context::LaneContext::Unrecorded) => "unrecorded".to_owned(),
                Ok(super::context::LaneContext::Other) => "other session".to_owned(),
                Ok(super::context::LaneContext::Unreadable { cause }) | Err(cause) => {
                    format!("unread ({cause})")
                }
            };
            out.push_str(&format!("  - Context: {}.\n", cell(&reading)));
        }
    }
    if !lanes
        .iter()
        .any(|l| matches!(l.status, LaneStatus::Running | LaneStatus::Preparing))
    {
        out.push_str("- None recorded.\n");
    }
    out.push_str("\nWorkers past 3.5 hours:\n");
    if past.is_empty() {
        out.push_str("- None.\n");
    } else {
        for line in past {
            out.push_str(&line);
        }
    }
    out.push_str("\n```\nCompleted\n```\n\n");
    match merged {
        Ok(rows) => {
            if floor > since && !technical {
                out.push_str("The list covers the last seven days.\n\n");
            } else if floor > since {
                out.push_str(&format!(
                    "Earlier merges not listed; GitHub window starts {}.\n\n",
                    clock::iso_utc(floor)
                ));
            }
            if rows.is_empty() {
                out.push_str("- None recorded in the window.\n");
            }
            let mut shown = BTreeSet::new();
            for row in rows {
                if !technical {
                    let key = completion_ref(&row);
                    if verifying.contains(&row.item)
                        || key
                            .as_ref()
                            .is_some_and(|key| extra_checks.contains_key(key))
                        || !shown.insert((key.clone(), row.item.clone()))
                    {
                        continue;
                    }
                    match key {
                        Some(key) => {
                            out.push_str(&plain_key(&key, "the change has been integrated"))
                        }
                        None => out.push_str(&plain(&row.item, "the change has been integrated")),
                    }
                    continue;
                }
                let super::github::Completion {
                    item,
                    repo,
                    number,
                    title,
                    ..
                } = row;
                let state = if verifying.contains(&item) {
                    "; Verifying"
                } else {
                    ""
                };
                if number == 0 {
                    out.push_str(&format!("- {}: direct push{state}.\n", cell(&item)));
                } else {
                    out.push_str(&format!(
                        "- {}: {} ([{repo}#{number}](https://github.com/{repo}/pull/{number})){state}.\n",
                        cell(&item),
                        cell(&title)
                    ));
                }
            }
            if linear_unread {
                out.push_str("- The list of completed Linear items could not be checked.\n");
            }
        }
        Err(_) if !technical => out.push_str("- The list of changes that landed is unavailable.\n"),
        Err(e) => out.push_str(&format!(
            "- Unread; source: GitHub; cause: {}.\n",
            cell(&e.to_string())
        )),
    }
    let escaped = escapes::line(ctx, now, comparison);
    if technical {
        out.push_str(&format!("\n{escaped}\n"));
    } else if let Some(reading) = escaped.strip_prefix("Escapes: this week ") {
        out.push_str(&format!(
            "\nChanges that introduced problems: this week {reading}\n"
        ));
    } else {
        out.push_str("\nThe count of changes that introduced problems is unavailable.\n");
    }
    out.push_str("\n```\nIn progress\n```\n\n");
    let mut listed = Vec::new();
    for lane in lanes.iter().filter(|l| l.status != LaneStatus::Done) {
        if !technical && queue.contains(&lane.item.as_str()) {
            continue;
        }
        // A lane out of flight is listed only while the watch holds its
        // close.
        let held = hold(&baseline, &intents, &lane.item);
        if held.is_none()
            && !matches!(
                lane.status,
                LaneStatus::Running | LaneStatus::Preparing | LaneStatus::Parked
            )
        {
            continue;
        }
        // The pending pull request takes precedence over the parked one.
        // A hand-written record without a repository keeps the bare number.
        let recorded = ["pending_pr", "parked"].iter().find_map(|key| {
            let record = lane.extra.get(*key)?;
            let number = record.get("pr")?.as_u64()?;
            Some(match record.get("repo").and_then(Value::as_str) {
                Some(repo) => format!("{}#{number}", repo.to_ascii_lowercase()),
                None => format!("#{number}"),
            })
        });
        listed.push((lane, held, recorded));
    }
    let unrecorded: BTreeMap<_, _> = listed
        .iter()
        .filter(|(_, _, recorded)| technical && recorded.is_none())
        .map(|(lane, _, _)| (lane.item.as_str(), *lane))
        .collect();
    let pulls = if unrecorded.is_empty() {
        Ok(BTreeMap::new())
    } else {
        let repos = super::github::repositories(&ctx.repos, &lanes, &ctx.settings);
        super::github::report_pulls(&super::github::handle(&ctx.gh), &repos, &lanes, &unrecorded)
    };
    for (lane, held, recorded) in listed {
        if !technical {
            let status = reasons
                .get(lane.item.as_str())
                .map(|(reason, _)| reason.as_str())
                .or_else(|| activity.get(lane.item.as_str()).copied())
                .unwrap_or("the worker is paused");
            out.push_str(&plain(&lane.item, status));
            continue;
        }
        let pull = match recorded {
            Some(pull) => pull,
            None => match pulls.as_ref().and_then(|own| own[&lane.item].as_ref()) {
                Ok(keys) if keys.is_empty() => "no pull request".to_owned(),
                Ok(keys) => keys.join(", "),
                Err(e) => format!("pull request unread ({})", cell(&e.to_string())),
            },
        };
        let held = held.map_or(String::new(), |held| {
            format!("; held: {}", cell(&held.technical))
        });
        out.push_str(&format!(
            "- {}: {:?}, {pull}{held}.\n",
            cell(&lane.item),
            lane.status
        ));
    }
    for &item in &queue {
        out.push_str(&if technical {
            format!("- Queued {}: launch admission pending.\n", cell(item))
        } else {
            plain(
                item,
                reasons
                    .get(item)
                    .map_or("waiting to start", |(reason, _)| reason),
            )
        });
    }
    out.push_str("\n```\nBlocked\n```\n\n");
    lane_blockers.extend(launch_holds(&doc, now, technical));
    if let Some((at, rows)) = &idle {
        use super::heartbeat::IdleRow;
        let at = clock::iso_utc(*at);
        let mut unassigned = 0;
        let mut idle_unread = false;
        for row in rows {
            if technical {
                lane_blockers.push(format!("- {}; source: heartbeat; as of {at}.\n", cell(row)));
                continue;
            }
            match super::heartbeat::idle_row(row) {
                IdleRow::Item(_) => {}
                IdleRow::Unassigned => unassigned += 1,
                IdleRow::Unread => idle_unread = true,
            }
        }
        if unassigned > 0 {
            lane_blockers.push(format!(
                "- Submitted changes waiting without a known worker: {unassigned}.\n"
            ));
        }
        if idle_unread {
            lane_blockers.push("- Some stalled work could not be checked.\n".into());
        }
    } else if technical {
        lane_blockers
            .push("- Unread open pull requests; source: heartbeat; no completed reading.\n".into());
    } else {
        lane_blockers.push("- The check for stalled changes is unavailable.\n".into());
    }
    if !technical {
        for (item, (reason, blocked)) in &reasons {
            if *blocked {
                lane_blockers.push(plain(item, reason));
            }
        }
    }
    let blocked = !lane_blockers.is_empty();
    for line in lane_blockers {
        out.push_str(&line);
    }
    for (item, cause) in &unread {
        out.push_str(&if technical {
            format!(
                "- Unread for {}: {}; source: lane status; as of {}.\n",
                cell(item),
                cell(cause),
                clock::iso_utc(now)
            )
        } else if reasons
            .get(item.as_str())
            .is_some_and(|(_, blocked)| *blocked)
        {
            continue;
        } else {
            plain(item, "whether work is blocked is unavailable")
        });
    }
    if !blocked && unread.is_empty() {
        out.push_str(&if technical { format!(
            "- None; source: lane status of every active lane, each lane's post-PR stop and the standing launch holds; as of {}.\n",
            clock::iso_utc(now)
        ) } else { "- Nothing is blocking the work checked.\n".to_owned() });
    }
    out.push_str("\n```\nLinked issues created\n```\n\n");
    if linked_created.is_empty() {
        let reading = match &created {
            Ok(_) => "None",
            Err(cause) => cause,
        };
        if technical {
            out.push_str(&format!(
                "- {reading}; source: Linear, all teams; window: {window_text}.\n"
            ));
        } else if created.is_ok() {
            out.push_str("- No related items opened since the last report.\n");
        } else {
            out.push_str(&format!("- {reading}.\n"));
        }
    }
    for (issue, line) in linked_created {
        let reason = issue.description.as_deref().and_then(why);
        out.push_str(&if technical {
            line
        } else {
            item_line(
                &issue.id,
                issues.get(&IssueRef::Linear(issue.id.clone())),
                "opened since the last report and relates to current work",
                reason.as_deref(),
            )
        });
        let reason = reason
            .as_deref()
            .unwrap_or("The issue gives no plain reason");
        out.push_str(&format!("  - Why: {reason}.\n"));
    }
    out.push_str("\n```\nWaiting on you\n```\n\n");
    let reach = crate::effects::fleet_reach(&ctx.settings)?;
    let mail = Mailbox::new(reach.mail_program);
    let asks = mail.pending_owner_asks(&reach.mail_root)?;
    let events = mail.events(&reach.mail_root)?;
    let answered: BTreeSet<&str> = events
        .iter()
        .filter(|e| e.mail_class.as_deref() == Some("resolution"))
        .filter_map(|e| e.re.as_deref())
        .collect();
    let mut waiting = Vec::new();
    let posted: Vec<String> = asks
        .iter()
        .filter_map(|ask| ask.owner_projection_binding())
        .map(|binding| format!("[{}]({})", binding.identifier, binding.url))
        .collect();
    if !posted.is_empty() {
        waiting.push(format!(
            "- {} on the tracker: {}.\n",
            posted.len(),
            posted.join(", ")
        ));
    }
    for ask in asks
        .iter()
        .filter(|ask| ask.owner_projection_binding().is_none())
    {
        let status = if ask.reserved == Some(true) {
            if answered.contains(ask.id()) {
                " (reserved, answered, awaiting close)".to_owned()
            } else {
                let overdue = ask
                    .deadline
                    .as_deref()
                    .and_then(clock::epoch_secs)
                    .is_some_and(|at| at <= now);
                format!(
                    " (reserved, no default; {} {})",
                    if overdue { "overdue since" } else { "due" },
                    ask.deadline.as_deref().unwrap_or("unread")
                )
            }
        } else if let Some(recommend) = ask.recommend.as_deref() {
            match ask.deadline.as_deref() {
                Some(deadline) => {
                    format!(" (recommended {recommend}; defaults to it after {deadline})")
                }
                None => format!(" (recommended {recommend}; no deadline)"),
            }
        } else {
            String::new()
        };
        let link = ask
            .issue
            .as_deref()
            .map(|i| format!("{i}: "))
            .unwrap_or_default();
        waiting.push(format!(
            "- {link}{}{status}.\n",
            cell(ask.text.as_deref().unwrap_or("unread"))
        ));
    }
    for lane in lanes
        .iter()
        .filter(|l| l.status == LaneStatus::Running && !l.session_channel())
    {
        let root = lane
            .mail_root
            .as_deref()
            .filter(|r| !r.is_empty())
            .ok_or_else(|| unjudged(&[("cause", "mail-root-missing"), ("item", &lane.item)]))?;
        let host = lane.host.as_deref().filter(|h| !h.is_empty());
        match mail.pending(&lane.item, Path::new(root), host) {
            Ok(envelopes) => {
                for ask in envelopes.iter().filter(|e| e.kind() == "ask") {
                    waiting.push(format!(
                        "- {} waits on the overseer to answer: {}.\n",
                        cell(&lane.item),
                        cell(ask.text.as_deref().unwrap_or(""))
                    ));
                }
            }
            Err(Refusal::Exit {
                status: Some(2),
                keyed: Some(line),
                ..
            }) if names_lane(&line, &lane.item) => waiting.push(if technical {
                format!(
                    "- {item} mailbox unreadable (mail-read={item}): lane-mail: {}.\n",
                    cell(&line),
                    item = cell(&lane.item)
                )
            } else {
                plain(&lane.item, "the worker's requests could not be read")
            }),
            Err(refusal) => return Err(refusal.into()),
        }
    }
    if waiting.is_empty() {
        out.push_str("- Nothing.\n");
    }
    for line in waiting {
        out.push_str(&line);
    }
    out.push_str("\n```\nHeadroom remaining\n```\n\n");
    match crate::ops::accounts::roster(&ctx.settings, None, now) {
        Ok(roster) if technical => {
            for line in roster.lines(&agent_runtime::accounts::today(now)) {
                out.push_str(&format!("- {}\n", cell(&line)));
            }
        }
        Ok(roster) => {
            if roster.provider_failure.is_some() {
                out.push_str("- Some accounts could not be checked.\n");
            } else if roster.rows.is_empty() {
                out.push_str("- No accounts were found.\n");
            }
            let label = |alias: &str| {
                if alias.contains(['/', '\\']) || alias.trim().is_empty() {
                    "Account".to_owned()
                } else {
                    cell(alias)
                }
            };
            let mut labels = BTreeMap::<String, usize>::new();
            for account in &roster.rows {
                *labels.entry(label(&account.alias)).or_default() += 1;
            }
            let mut displayed = BTreeMap::<String, usize>::new();
            for account in roster.rows {
                let room = if account.plan_ended() {
                    "the plan ended".to_owned()
                } else {
                    match account.headroom_pct.filter(|_| account.measured()) {
                        Some(percent) => format!("{percent}% of usage remains"),
                        None => "remaining usage is unavailable".to_owned(),
                    }
                };
                let mut name = label(&account.alias);
                if labels[&name] > 1 {
                    let number = displayed.entry(name.clone()).or_default();
                    *number += 1;
                    name.push_str(&format!(" {number}"));
                }
                out.push_str(&format!("- {name}: {room}.\n"));
            }
        }
        Err(_) if !technical => out.push_str("- Account usage is unavailable.\n"),
        Err(cause) => out.push_str(&format!("- Unread: {}.\n", cell(&cause))),
    }
    out.push_str("\n```\nOverseer self-analysis\n```\n\n- Bad: unread report figures remain open; read the named sources before the next report.\n\n");
    let next = if !policy.enabled || (policy.minutes == 0 && policy.issues == 0) {
        "cadence disabled".to_owned()
    } else {
        let mut triggers = Vec::new();
        if policy.minutes > 0 {
            triggers.push(clock::iso_utc(
                now.saturating_add(policy.minutes.saturating_mul(60)),
            ));
        }
        if policy.issues > 0 {
            triggers.push(format!("after {} distinct landed items", policy.issues));
        }
        triggers.join(" or ")
    };
    out.push_str(&format!("`Next report: {next}`\n"));
    Ok(out)
}

/// The owner asks the summary names, read at the write: one named by its id
/// that is no longer pending has closed, so the summary would ask the owner
/// for a choice that no longer stands, and the caller summarizes again
/// before the report's one delivery. An id of any other envelope names no
/// ask.
fn refuse_stale_ask(ctx: &Context, summary: &str) -> Result<()> {
    let reach = crate::effects::fleet_reach(&ctx.settings)?;
    let mail = Mailbox::new(reach.mail_program);
    let root = &reach.mail_root;
    let pending: BTreeSet<String> = mail
        .pending_owner_asks(root)?
        .iter()
        .map(|ask| ask.id().to_owned())
        .collect();
    let asks: BTreeSet<String> = mail
        .events(root)?
        .iter()
        .filter(|e| e.kind() == "ask" && e.to.as_deref() == Some("owner"))
        .map(|e| e.id().to_owned())
        .collect();
    let named = summary
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .find(|word| asks.contains(*word) && !pending.contains(*word));
    match named {
        Some(ask) => Err(unjudged(&[("cause", "summary-stale"), ("ask", ask)])),
        None => Ok(()),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "report bytes and the delivery attempt are durable before the mailbox start; only its attachment confirms delivery"
)]
pub fn write(ctx: &Context, now: u64, summary: &Path, succession: bool) -> Result<Value> {
    let summary_text = std::fs::read_to_string(summary).map_err(|e| {
        unjudged(&[
            ("summary", &summary.display().to_string()),
            ("cause", &e.to_string()),
        ])
    })?;
    // The notice's text is the summary less its trailing blank lines.
    let lines: Vec<&str> = summary_text.lines().collect();
    let Some(last) = lines.iter().rposition(|l| !l.trim().is_empty()) else {
        return Err(unjudged(&[("cause", "summary-empty")]));
    };
    let notice_text = format!("{}\n", lines[..=last].join("\n"));
    let target = crate::ops::store::progress_report_path(
        &ctx.settings.store.progress_report_dir,
        now,
        succession,
    )?;
    let target = target
        .parent()
        .expect("a report path has a directory")
        .canonicalize()
        .map_err(|e| unjudged(&[("cause", &e.to_string())]))?
        .join(target.file_name().expect("a report path has a name"));
    let attempt = target.with_extension("notice.json");
    let quiet = Policy::of(&ctx.settings)?.quiet_at(now)?;
    let stored = match std::fs::read_to_string(&attempt) {
        Ok(text) => {
            let record: Value =
                serde_json::from_str(&text).map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            let at = record
                .get("at")
                .and_then(Value::as_u64)
                .ok_or_else(|| unjudged(&[("cause", "attempt-time-unread")]))?;
            // The name keys on month to minute: an attempt stamped outside
            // this minute is another year's report, never this one's retry.
            if at <= now && now - at < 60 {
                Some((record, at))
            } else {
                std::fs::remove_file(&attempt)
                    .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
                None
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(unjudged(&[("cause", &e.to_string())])),
    };
    let (body, cutoff) = match stored {
        Some((record, cutoff)) => {
            if record.get("summary").and_then(Value::as_str) != Some(&summary_text) {
                return Err(unjudged(&[("cause", "report-exists")]));
            }
            (
                record
                    .get("body")
                    .and_then(Value::as_str)
                    .ok_or_else(|| unjudged(&[("cause", "attempt-unread")]))?
                    .to_owned(),
                cutoff,
            )
        }
        None => {
            if target
                .try_exists()
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?
            {
                return Err(unjudged(&[("cause", "report-exists")]));
            }
            refuse_stale_ask(ctx, &summary_text)?;
            let body = render(ctx, now)?;
            let mut record = std::fs::File::create_new(&attempt)
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            record
                .write_all(
                    json!({"summary":summary_text,"body":body,"state":"attempted","at":now})
                        .to_string()
                        .as_bytes(),
                )
                .and_then(|()| record.sync_all())
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            (body, now)
        }
    };
    match std::fs::read_to_string(&target) {
        Ok(existing) if existing == body => {}
        Ok(_) => return Err(unjudged(&[("cause", "report-exists")])),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let scratch = target.with_extension("writing");
            let mut file = std::fs::File::create_new(&scratch)
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            let publish = (|| -> std::io::Result<()> {
                file.write_all(body.as_bytes())?;
                file.set_times(
                    std::fs::FileTimes::new()
                        .set_modified(UNIX_EPOCH + Duration::from_secs(cutoff)),
                )?;
                file.sync_all()?;
                std::fs::hard_link(&scratch, &target)
            })();
            let cleanup = std::fs::remove_file(&scratch);
            publish
                .and(cleanup)
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
        }
        Err(e) => return Err(unjudged(&[("cause", &e.to_string())])),
    }
    let notice = if quiet {
        None
    } else {
        // The text the notice carries, beside the report and gone with the
        // send: the mailbox runs in the main checkout, so the file it reads
        // is named by an absolute path.
        let text = target.with_extension("notice.txt");
        std::fs::write(&text, &notice_text).map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
        let sent = crate::effects::fleet_reach(&ctx.settings).and_then(|reach| {
            Ok(Mailbox::new(reach.mail_program).report_notice(&reach.mail_root, &target, &text)?)
        });
        let _ = std::fs::remove_file(&text);
        Some(sent?)
    };
    // Delivered, or quiet with nothing owed: the attempt has served. One left
    // behind is harmless: a retry in this minute reconciles by the box, and a
    // later year's write at this minute replaces it.
    let _ = std::fs::remove_file(&attempt);
    Ok(json!({"event":"report-written","path":target,"notice_id":notice,"body":body}))
}

/// The due line the row holds and the epoch second it was last posted at.
fn held(value: &str) -> Option<(&str, u64)> {
    let (line, at) = value.rsplit_once(" posted=")?;
    Some((line, clock::epoch_secs(at)?))
}

fn run(ctx: &Context, tick: &Tick) -> Result<Produced> {
    let line = due(ctx, tick.wall, None)?;
    let prior = tick.baseline.get(DUE_ROW, FLEET);
    // A due no sent report answers is posted again each interval: a
    // controller that missed one post is told at the next.
    let every = Policy::of(&ctx.settings)?.minutes.saturating_mul(60);
    let standing = |line: &str| {
        prior.and_then(held).is_some_and(|(held, at)| {
            held == line && (every == 0 || tick.wall.saturating_sub(at) < every)
        })
    };
    let mut produced = Produced::default();
    match line {
        None => {
            if prior.is_some() {
                produced.changes.push(Change::Clear {
                    kind: DUE_ROW.to_owned(),
                    identity: FLEET.to_owned(),
                });
            }
        }
        Some(line) if standing(&line) => {}
        Some(line) => {
            produced
                .events
                .push(Event::ReportDue { line: line.clone() });
            let fleet = load_fleet(&ctx.fleet)?;
            for lane in fleet
                .get("lanes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                produced.events.push(Event::Body {
                    line: span_line(&ctx.github, lane, ctx.repos.first().map(String::as_str)),
                });
            }
            produced.changes.push(Change::Set {
                kind: DUE_ROW.to_owned(),
                identity: FLEET.to_owned(),
                value: format!("{line} posted={}", clock::iso_utc(tick.wall)),
            });
        }
    }
    Ok(produced)
}

pub fn row_kinds() -> [&'static str; 1] {
    [DUE_ROW]
}

mod escapes;
