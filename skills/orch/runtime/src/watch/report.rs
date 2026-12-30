//! The report cadence and owner report share one snapshot window. Files
//! advance cadence; only mailbox attachment receipts advance the owner window.

use agent_runtime::{
    accounts::Roster, harness::Harness, record::Document, settings::SETTINGS_FILES,
};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use agent_runtime::{clock, host};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::mailbox::Mailbox;
use crate::settings::Settings;
use crate::state::{self, Lane};
use crate::watch::tracker::{Quota, QuotaLimit};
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
pub const QUIET_HOURS_KEY: &str = "ORCH_REPORT_QUIET_HOURS";
pub const ZONE_KEY: &str = "ORCH_OWNER_TIME_ZONE";
const REPEAT_MISSES_KEY: &str = "ORCH_REPORT_REPEAT_MISSES";
const TECHNICAL_KEY: &str = "COMMUNICATION_TECHNICAL";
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
    QUIET_HOURS_KEY,
    ZONE_KEY,
    REPEAT_MISSES_KEY,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub minutes: u64,
    pub issues: u64,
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

    /// The next start or end of the quiet hours after `now`. Zone offsets are
    /// multiples of 15 minutes, so each one falls on such a mark, and two
    /// days of marks hold one even where a clock change skips an hour.
    fn quiet_edge(&self, now: u64) -> Result<Option<u64>> {
        let quiet = self.quiet_at(now)?;
        for mark in (now / 900 + 1..=now / 900 + 192).map(|quarter| quarter * 900) {
            if self.quiet_at(mark)? != quiet {
                return Ok(Some(mark));
            }
        }
        Ok(None)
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

struct Window {
    inputs: Vec<PathBuf>,
    latest: Option<u64>,
    owner: Option<u64>,
}

#[allow(
    clippy::disallowed_methods,
    reason = "report windows compare report file times with actual mailbox attachment receipts"
)]
fn window(ctx: &Context, doc: &Document, session_start: Option<u64>) -> Result<Window> {
    let reach = crate::effects::fleet_reach(&ctx.settings)?;
    let mailbox = crate::marker::mailbox_path(&reach.mail_root, "overseer");
    let mut inputs = vec![
        mailbox.join("to-overseer.jsonl"),
        mailbox.join("to-lane.jsonl"),
        reach.mail_program.clone(),
        ctx.settings.store.progress_report_dir.clone(),
    ];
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
        inputs.push(entry.path());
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
        inputs,
        latest: latest.or(start),
        owner: owner.or(start),
    })
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct LandedItem {
    item: String,
    issue_repo: Option<String>,
}

impl LandedItem {
    fn new(item: &str, repo: Option<&str>) -> Self {
        Self {
            item: item.to_owned(),
            issue_repo: repo
                .filter(|_| item.starts_with("issue-"))
                .map(str::to_ascii_lowercase),
        }
    }
}

fn delivery_repositories(ctx: &Context, doc: &Document) -> Result<(Vec<Lane>, Vec<String>)> {
    let lanes = lanes(doc)?;
    let repos = super::github::repositories(&ctx.repos, &lanes, &ctx.settings);
    Ok((lanes, repos))
}

fn landed_count(
    ctx: &Context,
    doc: &Document,
    since: u64,
    now: u64,
    lanes: &[Lane],
    repos: &[String],
) -> Result<u64> {
    let mut rows: BTreeSet<_> = BTreeSet::new();
    if !lanes.is_empty() && !repos.is_empty() {
        let gh = super::github::handle(&ctx.gh);
        rows.extend(
            super::github::report_merges(
                &gh,
                repos,
                lanes,
                since,
                now,
                &mut super::github::ClosedPulls::default(),
            )?
            .into_iter()
            .map(|row| {
                (
                    LandedItem::new(&row.item, Some(&row.repo)),
                    Some(state::DeliveryKey::pull(&row.repo, row.number)),
                )
            }),
        );
    }
    for row in doc
        .get("fleet_log")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if field(row, "kind") != Some("cycle") {
            continue;
        }
        let Some(at) = field(row, "at").and_then(clock::epoch_secs) else {
            return Err(unjudged(&[("cause", "cycle-time")]));
        };
        if let Some(saved) = row.get("delivery") {
            let saved: state::LoggedDelivery = serde_json::from_value(saved.clone())?;
            if !(since..now).contains(&saved.merged_at) {
                continue;
            }
            let Some(item) = field(row, "item") else {
                return Err(unjudged(&[("cause", "cycle-item")]));
            };
            for item in std::iter::once(item).chain(saved.carried_items.iter().map(String::as_str))
            {
                let issue_repo = saved.issue_repos.get(item).map(String::as_str);
                rows.insert((LandedItem::new(item, issue_repo), Some(saved.key.clone())));
            }
            continue;
        }
        let Some(text) = field(row, "text") else {
            continue;
        };
        if at >= since && at < now && text.starts_with("cycle item=") && text.contains(" commit=") {
            let item = field(row, "item").unwrap_or("-");
            let mut repos = lanes
                .iter()
                .filter(|lane| lane.item == item)
                .map(|lane| lane.repo.as_deref());
            let repo = repos.next().flatten().filter(|repo| {
                repos.all(|other| other.is_some_and(|other| repo.eq_ignore_ascii_case(other)))
            });
            rows.insert((LandedItem::new(item, repo), None));
        }
    }
    Ok(rows
        .into_iter()
        .map(|(item, _)| item)
        .collect::<BTreeSet<_>>()
        .len() as u64)
}

fn lookback_floor(since: u64, now: u64) -> u64 {
    since.max(now.saturating_sub(LOOKBACK))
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

/// What a due answer stands on, for a caller that holds it: each path read,
/// an absent one included, and the next time the clock alone can change it,
/// `None` where it names none. A landing on GitHub is neither.
#[derive(Default)]
pub struct Basis {
    pub inputs: Vec<PathBuf>,
    pub next: Option<u64>,
}

pub fn due(ctx: &Context, now: u64, session: Option<&Session>) -> Result<Option<String>> {
    match cadence(ctx, now, session, &mut Basis::default())? {
        Cadence::Answered(line) => Ok(line),
        Cadence::Count(owed) => landed(ctx, now, owed),
    }
}

/// Every due answer that reads no GitHub: off, no marker, the session's
/// quiet hours, the morning catch-up, minutes, no issue trigger.
pub fn cadence(
    ctx: &Context,
    now: u64,
    session: Option<&Session>,
    basis: &mut Basis,
) -> Result<Cadence> {
    let answered = |line: Option<String>| Ok(Cadence::Answered(line));
    let project = &ctx.settings.roots.project;
    basis.inputs = SETTINGS_FILES.map(|name| project.join(name)).into();
    basis.inputs.extend(ctx.settings.private_env_file.clone());
    basis.inputs.extend(ctx.settings.user_settings_file());
    let policy = Policy::of(&ctx.settings)?;
    if !policy.enabled {
        return answered(None);
    }
    let session_start = session.map(|s| s.start);
    basis.inputs.extend(match session {
        Some(session) => session.fleet.clone(),
        None => Some(ctx.fleet.clone()),
    });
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
    basis.inputs.extend(window.inputs);
    let Some(marker) = (if session_start.is_some() {
        window.owner
    } else {
        window.latest
    }) else {
        return answered(None);
    };
    let quiet = policy.quiet_at(now)?;
    let active = policy.minutes > 0 || policy.issues > 0;
    let period = policy.minutes.saturating_mul(60);
    basis.next = [
        (period > 0).then(|| marker.saturating_add(period)),
        // From here one landing makes an issue report due.
        (policy.issues > 0 && !doc.is_empty()).then(|| marker.saturating_add(LOOKBACK + 1)),
        active
            .then(|| policy.quiet_edge(now))
            .transpose()?
            .flatten(),
    ]
    .into_iter()
    .flatten()
    .filter(|at| *at > now)
    .min();
    if session_start.is_some() && quiet {
        return answered(None);
    }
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
    if period > 0 && now.saturating_sub(marker) >= period {
        return answered(Some(format!(
            "report-due reason=minutes since={}",
            clock::iso_utc(marker)
        )));
    }
    if policy.issues == 0 || (session_start.is_some() && doc.is_empty()) {
        return answered(None);
    }
    Ok(Cadence::Count(Count {
        floor: lookback_floor(marker, now),
        policy,
        doc,
        marker,
    }))
}

/// Count distinct items that landed in the window, including each saved
/// delivery's admitted joins. One recent item suffices when the lookback
/// cuts an older window.
pub fn landed(ctx: &Context, now: u64, owed: Count) -> Result<Option<String>> {
    let Count {
        policy,
        doc,
        marker,
        floor,
    } = owed;
    let (lanes, repos) = delivery_repositories(ctx, &doc)?;
    let count = landed_count(ctx, &doc, floor, now, &lanes, &repos)?;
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

#[derive(serde::Deserialize)]
struct IssueDates {
    created_at: Option<String>,
    completed_at: Option<String>,
    canceled_at: Option<String>,
}

/// Each filter explicitly selects the whole dated list across all teams.
/// The reader only counts after every returned date has decoded.
#[allow(
    clippy::disallowed_methods,
    reason = "this bounded Linear read supplies the dated source rows, with its own cause on failure"
)]
fn count_issues(
    ctx: &Context,
    (figure, floor, selection): (&str, &str, &str),
    stamp: fn(&IssueDates) -> Option<&str>,
    since: u64,
    now: u64,
) -> std::result::Result<usize, &'static str> {
    let from = clock::iso_utc(since);
    let read = host::run_tagged_in(
        TAG,
        "report-source",
        &ctx.settings.reads.tracker_cli,
        "read",
        &[
            "issues",
            "list",
            floor,
            &from,
            "--select",
            selection,
            "--max",
            "--format=safe",
        ],
        host::Place {
            cwd: Some(&ctx.settings.roots.project),
            env: &[],
        },
        Duration::from_secs(120),
    );
    let answer = match read {
        Err(agent_runtime::Error::NotStarted { .. }) => Err((
            "no-linear-cli".to_owned(),
            "The report could not start the tool that reads Linear.",
        )),
        Err(error) if host::reached_deadline(&error) => Err((
            "linear-timed-out".to_owned(),
            "The Linear read took too long.",
        )),
        Err(_) => Err((
            "linear-failed".to_owned(),
            "The tool that reads Linear stopped with an error.",
        )),
        Ok(out) if !out.status.success() => match Quota::of_stderr(&host::stderr_text(&out)) {
            Some(quota) => Err((
                quota.line(now),
                match quota.limit {
                    QuotaLimit::Requests => {
                        "Linear refused the read because its request limit was reached."
                    }
                    QuotaLimit::Complexity => {
                        "Linear refused the read because the limit on how much work queries can do was reached."
                    }
                    QuotaLimit::Endpoint => {
                        "Linear refused the read because the limit for this type of request was reached."
                    }
                    QuotaLimit::Unknown => {
                        "Linear refused the read because a usage limit was reached."
                    }
                },
            )),
            None => Err((
                "linear-failed".to_owned(),
                "The tool that reads Linear stopped with an error.",
            )),
        },
        Ok(out) => (|| {
            let rows: Vec<IssueDates> = serde_json::from_slice(&out.stdout).ok()?;
            rows.iter().try_fold(0, |count, row| {
                // Linear dates include fractional seconds.
                let date: jiff::Timestamp = stamp(row)?.parse().ok()?;
                let at = u64::try_from(date.as_second()).ok()?;
                Some(count + usize::from(at >= since && at < now))
            })
        })()
        .ok_or_else(|| {
            (
                "unparsed".to_owned(),
                "The report could not read the dated records from Linear.",
            )
        }),
    };
    answer.map_err(|(key, cause)| {
        let _ = writeln!(std::io::stderr(), "report-{figure}-unread cause={key}");
        cause
    })
}

pub fn render(
    ctx: &Context,
    now: u64,
    authorize_github: impl FnOnce() -> Result<()>,
) -> Result<String> {
    Policy::of(&ctx.settings)?;
    let doc = load_fleet(&ctx.fleet)?;
    let since = window(ctx, &doc, None)?.owner.unwrap_or(now);
    let floor = lookback_floor(since, now);
    let unread = |cause: Error| {
        (
            "The saved fleet or GitHub deliveries could not be read.".to_owned(),
            cause.key(),
        )
    };
    let landed = if floor >= now {
        Ok(0)
    } else {
        delivery_repositories(ctx, &doc)
            .map_err(unread)
            .and_then(|(lanes, repos)| {
                if !lanes.is_empty() && !repos.is_empty() {
                    authorize_github().map_err(|cause| {
                        let message = match &cause {
                            Error::Runtime(agent_runtime::Error::NotStarted {
                                program,
                                operation,
                                ..
                            }) => format!("Could not start {program} for {operation}."),
                            _ if cause.key() == "auth-failed" => {
                                "GitHub authentication failed.".to_owned()
                            }
                            _ => "The report could not prepare its GitHub reads.".to_owned(),
                        };
                        (message, cause.key())
                    })?;
                }
                landed_count(ctx, &doc, floor, now, &lanes, &repos).map_err(unread)
            })
    };
    let mut out = format!(
        "## Numbers\n\nLinear counts these issues across all teams from {} to {}.\n\n",
        clock::iso_utc(since),
        clock::iso_utc(now)
    );
    let created = count_issues(
        ctx,
        ("created", "--created-since", "full"),
        |row| row.created_at.as_deref(),
        since,
        now,
    );
    let done = count_issues(
        ctx,
        ("verified", "--completed-since", "triage"),
        |row| row.completed_at.as_deref(),
        since,
        now,
    );
    let cancelled = count_issues(
        ctx,
        ("cancelled", "--canceled-since", "triage"),
        |row| row.canceled_at.as_deref(),
        since,
        now,
    );
    for (name, count) in [
        ("Issues opened", created),
        ("Issues marked done", done),
        ("Issues cancelled", cancelled),
    ] {
        match count {
            Ok(n) => writeln!(out, "- {name}: {n}"),
            Err(cause) => writeln!(out, "- {name}: {cause}"),
        }
        .expect("writing to a String");
    }
    writeln!(
        out,
        "\nFleet deliveries from {} to {}.\n",
        clock::iso_utc(floor),
        clock::iso_utc(now)
    )
    .expect("writing to a String");
    match landed {
        Ok(count) => writeln!(out, "- Fleet items landed: {count}"),
        Err((message, key)) => {
            let _ = writeln!(std::io::stderr(), "report-landed-unread cause={key}");
            writeln!(out, "- Fleet items landed: {message}")
        }
    }
    .expect("writing to a String");
    out.push_str("\n## Headroom remaining\n\n");
    match crate::ops::accounts::roster(&ctx.settings, None, now) {
        Ok(roster) => render_headroom(&mut out, &roster, now),
        Err(_) => out.push_str(
            "- Account usage is unavailable because the account list could not be read.\n",
        ),
    }
    Ok(out)
}

fn render_headroom(out: &mut String, roster: &Roster, now: u64) {
    if roster.provider_failure.is_some() {
        out.push_str("- The account provider could not complete its read.\n");
    } else if roster.rows.is_empty() {
        out.push_str("- No accounts were found.\n");
    }

    for (harness, label) in [
        (Harness::Claude, "Claude"),
        (Harness::Codex, "Codex"),
        (Harness::Copilot, "Copilot"),
        (Harness::Pi, "Pi"),
    ] {
        let mut count = 0;
        let mut read = 0;
        let mut unread = Vec::new();
        let mut total = 0.0;
        let mut rate_limited = false;
        for account in roster.report_readings(harness, now) {
            count += 1;
            if let Some(room) = account.headroom_pct.filter(|_| account.measured()) {
                read += 1;
                total += room;
                rate_limited |= account.status == "rate_limited";
            } else {
                let cause = if account.plan_ended() {
                    "plan ended"
                } else {
                    match account.status.as_str() {
                        "expired" => "sign-in needed",
                        "no_credentials" => "credentials unavailable",
                        "no_usage_data" => "no usable usage figures",
                        "rate_limited" => "rate limited",
                        _ => "reading failed",
                    }
                };
                let alias = account.alias.replace(['\r', '\n'], " ");
                unread.push(format!("{alias} ({cause})"));
            }
        }
        if count == 0 {
            continue;
        }
        if roster.provider_failure.is_some() {
            let accounts = if count == 1 { "account" } else { "accounts" };
            writeln!(
                out,
                "- {label}: remaining usage is unavailable after an incomplete provider read ({count} known {accounts})."
            )
            .expect("writing to a String");
        } else if read == 0 {
            writeln!(
                out,
                "- {label}: no usage readings for {}.",
                unread.join(", ")
            )
            .expect("writing to a String");
        } else {
            let average = total / f64::from(read);
            let accounts = if read == 1 { "account" } else { "accounts" };
            let qualification = if rate_limited {
                ", using saved readings where refreshes were rate limited"
            } else {
                ""
            };
            write!(
                out,
                "- {label}: {average:.0}% remaining on average ({read} {accounts} read){qualification}."
            )
            .expect("writing to a String");
            if !unread.is_empty() {
                write!(out, " No reading for {}.", unread.join(", ")).expect("writing to a String");
            }
            out.push('\n');
        }
    }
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

fn report_caption(at: u64, zone: &str, succession: bool) -> Result<String> {
    // The mailbox suppresses repeated notice text even for a new attachment.
    let stamp = clock::iso_utc(at)
        .parse::<jiff::Timestamp>()
        .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
    let zone = jiff::tz::TimeZone::get(zone).map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
    let local = stamp.to_zoned(zone);
    let at = local.strftime("%b %-d, %Y at %-I:%M %P %Z");
    let kind = if succession { "handover" } else { "progress" };
    Ok(format!("The {kind} report for {at} is attached.\n"))
}

#[allow(
    clippy::disallowed_methods,
    reason = "report bytes and the delivery attempt are durable before the mailbox start; only its attachment confirms delivery"
)]
pub fn write(
    ctx: &Context,
    now: u64,
    summary: &Path,
    succession: bool,
    authorize_github: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let summary_text = std::fs::read_to_string(summary).map_err(|e| {
        unjudged(&[
            ("summary", &summary.display().to_string()),
            ("cause", &e.to_string()),
        ])
    })?;
    let summary_body = summary_text.trim_end();
    if summary_body.is_empty() {
        return Err(unjudged(&[("cause", "summary-empty")]));
    }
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
    let policy = Policy::of(&ctx.settings)?;
    let quiet = policy.quiet_at(now)?;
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
    let (body, caption, cutoff) = match stored {
        Some((record, cutoff)) => {
            // A pre-upgrade attempt stored only the generated sections
            // in the attachment. Its old file and receipt can still stand.
            let caption = record
                .get("caption")
                .and_then(Value::as_str)
                .ok_or_else(|| unjudged(&[("cause", "legacy-report-attempt")]))?;
            if record.get("summary").and_then(Value::as_str) != Some(&summary_text) {
                return Err(unjudged(&[("cause", "report-exists")]));
            }
            (
                record
                    .get("body")
                    .and_then(Value::as_str)
                    .ok_or_else(|| unjudged(&[("cause", "attempt-unread")]))?
                    .to_owned(),
                caption.to_owned(),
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
            let body = format!("{summary_body}\n\n{}", render(ctx, now, authorize_github)?);
            let caption = report_caption(now, &policy.zone, succession)?;
            let mut record = std::fs::File::create_new(&attempt)
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            record
                .write_all(
                    json!({"summary":summary_text,"body":body,"caption":caption,"state":"attempted","at":now})
                        .to_string()
                        .as_bytes(),
                )
                .and_then(|()| record.sync_all())
                .map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
            (body, caption, now)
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
        let text = target.with_extension("notice.txt");
        std::fs::write(&text, caption).map_err(|e| unjudged(&[("cause", &e.to_string())]))?;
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
