//! orch's part of the account reading, which is agent-runtime's
//! (`agent_runtime::accounts`): what only a fleet holds, passed to the one
//! judge as arguments. Under a provider, the provider's rows, its seats
//! (`seat=1`), lane counts and words (`reserved`, `plan-ends`) are read
//! through its `accounts` verb beside this machine's listing; fleet lanes charge
//! the accounts they run on, through the occupancy reader's identities,
//! never a claim count, a relaunch naming the lane it replaces, whose
//! charge is left out; a `cloud-session` host admits an account only where
//! `ORCH_LANE_CLOUD_REPOS` gives it this checkout's repository; and a walk
//! reads each provider it asks once, its capability line and its accounts,
//! and reports a provider it cannot read to the walk, which passes that
//! provider's entries over.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::accounts::listing::{Ctx, Provider, alias};
use agent_runtime::accounts::walk::{self, Ground, Hosted, Scope, WalkRequest, Walked};
use agent_runtime::accounts::{
    self, AccountRow, Env, FleetFacts, LOCAL, LaneSpend, LocalUsage, Naming, PickAnswer,
    PickRequest, ProviderDiagnostic, ReadTime, Roster, TAG, names, wall,
};
use agent_runtime::accounts::{batch, cache};
use agent_runtime::clock;
use agent_runtime::harness::Harness;
use agent_runtime::host;
use agent_runtime::intent::EffectOp;
use agent_runtime::protocol::Outcome;
use agent_runtime::record;
use agent_runtime::settings::{AccountSettings, Judged};
use serde_json::{Value, json};

use super::occupancy::{self, ChargeReason, ChargeSource, Host};
use crate::settings::{ProviderSettings, Settings};
use crate::state::{CloseGround, FleetState, Lane, LaneMembers, LaneStatus, Record};
use crate::watch::hosted::{self, Capabilities, HostStatus, Launch, PassReads, Status};

/// A request's own bound; the runner's covers the start.
pub(crate) const REQUEST_BOUND: Duration = Duration::from_secs(15);

/// The reading's view of the loaded settings, with `accounts` the account
/// settings this reading judges by ([`Settings::accounts_now`]). Only the
/// watch's renewal schedule reads the load's copy, which carries no
/// retirement statement: a renewal judges by none.
pub fn env<'a>(settings: &'a Settings, accounts: &'a Judged<AccountSettings>) -> Env<'a> {
    Env {
        accounts,
        account_state: &settings.account_state,
        home: settings.home.as_deref(),
        copilot_home: settings.copilot_home.as_deref(),
        controller_preference: &settings.controller.preference,
        account_tokens: &settings.controller.account_tokens,
    }
}

/// The listing under `host` where one is named (`local` this machine's
/// own reading, whatever provider is configured), else under the
/// configured provider: the roster, or the cause where it could not be
/// read whole, for the caller to say in its place (`account-unread`'s
/// fields).
pub fn roster<'a>(
    settings: &Settings,
    host: Option<&str>,
    time: impl Into<ReadTime<'a>>,
) -> std::result::Result<Roster, String> {
    roster_in_fleet(
        settings,
        host,
        time,
        &record::fleet_path(&settings.state_dir),
    )
}

pub(crate) fn roster_in_fleet<'a>(
    settings: &Settings,
    host: Option<&str>,
    time: impl Into<ReadTime<'a>>,
    path: &Path,
) -> std::result::Result<Roster, String> {
    roster_with_reads(settings, host, time, path, None)
}

pub(crate) fn roster_with_reads<'a>(
    settings: &Settings,
    host: Option<&str>,
    time: impl Into<ReadTime<'a>>,
    path: &Path,
    pass: Option<&PassReads>,
) -> Result<Roster, String> {
    let restated = settings.accounts_now().map_err(|e| e.to_string())?;
    let accounts = Judged {
        read: Ok(restated.accounts),
    };
    let provider = settings.provider.get().map_err(|e| e.to_string())?;
    let source = provider_source(host, provider.host.as_deref(), None);
    let (mut roster, _) = roster_naming(
        &env(settings, &accounts),
        &provider,
        source,
        None,
        time.into(),
        &mut Reads {
            pass,
            ..Reads::default()
        },
    )?;
    roster.notes.extend(restated.skipped);
    if let Err(cause) = claude_seat_notes(
        path,
        &accounts.get().map_err(|e| e.to_string())?,
        settings.home.as_deref(),
        &mut roster.notes,
    ) {
        roster
            .notes
            .push(format!("claude-seat-audit-unread cause={cause}"));
    }
    Ok(roster)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the host roster inspects one local fleet snapshot for its confirmed seat views"
)]
fn claude_seat_notes(
    path: &Path,
    accounts: &AccountSettings,
    home: Option<&str>,
    notes: &mut Vec<String>,
) -> crate::error::Result<()> {
    let Some(snapshot) = crate::state::load(path)? else {
        return Ok(());
    };
    let fleet = FleetState::view(path, &snapshot.doc)?;
    let configured =
        agent_runtime::accounts::listing::configured(&accounts.account_dirs, home, &mut Vec::new())
            .map_err(|cause| {
                agent_runtime::Error::refused("grant-seats-unread", &[("cause", &cause)])
            })?;
    let claude_seats = configured
        .iter()
        .filter_map(|(harness, dir)| (*harness == Harness::Claude).then_some(dir.as_str()));
    for lane in &fleet.lanes {
        if lane.status != LaneStatus::Running
            || lane.mail_host().is_some()
            || lane.session_channel()
            || lane.viewer()
            || lane.launch.is_none()
            || lane.session_since.is_none()
        {
            continue;
        }
        // The lane and intent agree on the launch that owns this view. In
        // particular, no path from a provider's roster enters the probe.
        let Some(launch) = fleet
            .intents
            .iter()
            .rev()
            .find(|intent| intent.op == EffectOp::LaunchSession && intent.target == lane.item)
        else {
            continue;
        };
        let Some(view) = launch.seat_view.as_deref().filter(|_| {
            launch.outcome == Outcome::Confirmed
                && launch.reconciled.is_none()
                && lane
                    .launch_attempt()
                    .is_none_or(|attempt| attempt == launch.id)
        }) else {
            continue;
        };
        if LaneMembers::of(path, launch)?.lane_since != lane.session_since {
            continue;
        }
        let primary = lane
            .home
            .as_deref()
            .or(lane.account.as_deref())
            .filter(|_| lane.harness.as_deref() == Some(Harness::Claude.name()));
        // The launch gives only its configured review seats a backing;
        // the credential marker identifies which of these were granted.
        let candidates = primary
            .into_iter()
            .map(|dir| (dir, lane.account.as_deref().unwrap_or(dir)))
            .chain(
                claude_seats
                    .clone()
                    .filter(|dir| Some(*dir) != primary)
                    .map(|dir| (dir, dir)),
            );
        let mut checked = BTreeSet::new();
        let worker = &lane.item;
        for (dir, name) in candidates {
            let account = alias(accounts, name);
            let forked = std::fs::canonicalize(dir)
                .map_err(|e| agent_runtime::Error::io("resolve Claude seat home", dir, e))
                .and_then(|seat| {
                    if !checked.insert(seat.clone()) {
                        return Ok(false);
                    }
                    crate::effects::claude_credential_forked(view, &seat)
                });
            match forked {
                Ok(true) => notes.push(format!(
                    "claude-seat-credential-fork worker={worker} account={account}"
                )),
                Ok(false) => (),
                Err(cause) => notes.push(format!(
                    "claude-seat-audit-unread worker={worker} account={account} cause={cause}"
                )),
            }
        }
    }
    Ok(())
}

/// Each provider's capability line and `accounts` answer for one reading,
/// including failures. A placement asks for current occupancy once per
/// provider, even when it judges several entries under that provider.
#[derive(Default)]
struct Reads<'a> {
    pass: Option<&'a PassReads>,
    live_occupancy: bool,
    lines: BTreeMap<PathBuf, Result<Capabilities, String>>,
    answers: BTreeMap<PathBuf, Result<AccountsAnswer, String>>,
    /// Proof for the one predecessor a walk can replace.
    predecessor_status: Option<Result<HostStatus, String>>,
}

#[derive(Clone)]
struct AccountsAnswer {
    status: u64,
    rows: String,
    /// A cached count cannot prove that the incumbent stood in its sample.
    fresh_at: Option<u64>,
}

/// The dispatch runs a provider at its absolute executable path. Share
/// that path's answer within a walk while preserving the caller's
/// spelling for dispatch and the persistent usage cache.
fn read_key(host: &str) -> PathBuf {
    if matches!(host, "" | LOCAL | super::CLOUD_KIND) {
        return PathBuf::from(host);
    }
    std::path::absolute(host).unwrap_or_else(|_| PathBuf::from(host))
}

impl Reads<'_> {
    fn line(&mut self, host: &str) -> Result<Capabilities, String> {
        self.lines
            .entry(read_key(host))
            .or_insert_with(|| {
                self.pass
                    .and_then(|pass| pass.account_capabilities(host))
                    .unwrap_or_else(|| {
                        crate::provider::capabilities(host, REQUEST_BOUND, TAG).map_err(|cause| {
                            format!("host-capabilities-unread host={host} cause={cause}")
                        })
                    })
            })
            .clone()
    }

    fn answer(
        &mut self,
        ctx: &mut Ctx,
        provider: &ProviderSettings,
        host: &str,
    ) -> Result<AccountsAnswer, String> {
        self.answers
            .entry(read_key(host))
            .or_insert_with(|| accounts_answer(ctx, provider, host, self.live_occupancy))
            .clone()
    }
}

/// Which facts the route needs from the provider. A local lane uses its
/// own usage. A provider read also supplies any confirmed plan end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderRead {
    Usage,
    Admission,
    Occupancy,
}

fn provider_source<'a>(
    host: Option<&'a str>,
    configured: Option<&'a str>,
    req: Option<&PickRequest>,
) -> Option<(&'a str, ProviderRead)> {
    if let Some(host) = judged_host(host, configured) {
        return Some((host, ProviderRead::Usage));
    }
    let host = judged_host(None, configured)?;
    let req = req?;
    if req.for_overseer {
        Some((host, ProviderRead::Admission))
    } else if req.launch() {
        Some((host, ProviderRead::Occupancy))
    } else {
        None
    }
}

/// An overseer's local-usage pick needs the provider's admission facts.
/// Local lane placements also read its occupancy and confirmed plan ends.
fn roster_naming(
    env: &Env,
    provider: &ProviderSettings,
    source: Option<(&str, ProviderRead)>,
    pick: Option<(&PickRequest, LocalUsage)>,
    time: ReadTime<'_>,
    reads: &mut Reads<'_>,
) -> std::result::Result<(Roster, Option<ProviderDiagnostic>), String> {
    let mut reading = None;
    let mut occupancy = None;
    let mut occupancy_failure = None;
    if let Some((host, mode)) = source {
        match provider_reading(env, provider, host, mode, time.snapshot, reads) {
            Ok(provider) => {
                if mode == ProviderRead::Occupancy {
                    occupancy_failure =
                        provider.failure.map(|cause| format!("host={host} {cause}"));
                    occupancy = Some(provider.rows);
                } else {
                    reading = Some(provider);
                }
            }
            Err(cause) if mode == ProviderRead::Occupancy => {
                occupancy_failure = Some(format!("host={host} {cause}"));
            }
            Err(cause) => return Err(format!("host={host} {cause}")),
        }
    }
    let mut roster = match pick {
        Some((req, local_usage)) => {
            accounts::roster_for_pick_scoped(env, reading, req, local_usage, time)
        }
        None => accounts::roster(env, reading, time),
    }?;
    if let Some(occupancy) = occupancy {
        let settings = env.accounts.get().map_err(|e| e.to_string())?;
        roster.carry_provider_occupancy(&occupancy, &settings);
    }
    Ok((roster, occupancy_failure.map(ProviderDiagnostic::Occupancy)))
}

/// The provider's reading under `host`: the pool its kind declares, then
/// its rows through its `accounts` verb, read by `parse`; the cause where
/// its capability line cannot be read.
fn provider_reading(
    env: &Env,
    provider: &ProviderSettings,
    host: &str,
    mode: ProviderRead,
    now: u64,
    reads: &mut Reads<'_>,
) -> std::result::Result<Provider, String> {
    let caps = match reads.line(host) {
        Err(cause) if mode != ProviderRead::Occupancy => return Err(cause),
        result => result,
    };
    let read = env.accounts.get().map_err(|e| e.to_string())?;
    let pool = caps.as_ref().map_or("plan", |caps| caps.pool.word());
    let mut ctx = Ctx::new(env, &read, now)?;
    let (rows, failure) = if mode == ProviderRead::Occupancy
        && caps.as_ref().is_ok_and(|caps| {
            !matches!(
                caps.launch,
                Some(Launch::Window | Launch::Ssh | Launch::CloudSession)
            )
        }) {
        (cached_plan_ends(&mut ctx, host, pool), None)
    } else {
        let answer = caps.and_then(|_| reads.answer(&mut ctx, provider, host));
        provider_rows(&mut ctx, answer, host, pool, mode)
    };
    Ok(Provider {
        host: host.to_owned(),
        pool: pool.to_owned(),
        rows,
        failure,
        notes: ctx.notes,
    })
}

// --- the provider's rows ----------------------------------------------------------------------

fn provider_cache_path(ctx: &Ctx, host: &str) -> PathBuf {
    cache::record_path(&ctx.usage_dir, "lane-host", host)
}

fn cached_provider_rows(record: &cache::Record) -> Option<&str> {
    record.usage.as_ref()?.get("rows")?.as_str()
}

fn cached_plan_ends(ctx: &mut Ctx, host: &str, pool: &str) -> Vec<Value> {
    let record = cache::read(&provider_cache_path(ctx, host), "lane-host", host);
    let Some(rows) = record.as_ref().and_then(cached_provider_rows) else {
        return Vec::new();
    };
    let ends = batch::retain_plan_ends(rows, String::new());
    batch::host_words(ctx, &ends, pool)
}

/// The provider's `accounts` answer, its exit and one tab-separated
/// `key=value` line per account it holds a credential for, read through
/// the dispatch under the host. A placement always calls the provider.
/// Usage-only reads can reuse a cached answer, including an absent verb
/// (exit 2). The read is bounded by
/// `ORCH_LANE_HOST_ACCOUNTS_TIMEOUT_S`, the slot wait held under it. A call
/// refused at the bound (`host-busy`) is told apart from a verb that failed
/// (`host-accounts-unreadable`).
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's read of the provider's accounts through the dispatch, bounded, and its cached figure; it acts on nothing"
)]
fn accounts_answer(
    ctx: &mut Ctx,
    provider: &ProviderSettings,
    host: &str,
    live_occupancy: bool,
) -> Result<AccountsAnswer, String> {
    let path = provider_cache_path(ctx, host);
    let cached = |ctx: &mut Ctx| -> Option<AccountsAnswer> {
        let record = cache::read(&path, "lane-host", host)?;
        let usage = record.usage.as_ref()?;
        let status = usage.get("status")?.as_u64()?;
        let rows = cached_provider_rows(&record)?.to_owned();
        let fresh = record.fetched_at <= ctx.now && ctx.now - record.fetched_at < ctx.serve_max_age;
        if !fresh {
            return None;
        }
        if let Some(reset) = batch::consumed_reset(&rows, ctx.now) {
            ctx.notes.push(format!(
                "usage-cache-reset account={host} resets-at={reset}"
            ));
            return None;
        }
        Some(AccountsAnswer {
            status,
            rows,
            fresh_at: None,
        })
    };
    if !live_occupancy && let Some(answer) = cached(ctx) {
        return Ok(answer);
    }
    let usage_dir = ctx.usage_dir.clone();
    let (answer, notice) = cache::under_refresh_lock(&usage_dir, || {
        if !live_occupancy && let Some(answer) = cached(ctx) {
            return Ok(answer);
        }
        let bound = match provider.accounts_timeout {
            0 => Duration::from_secs(u64::from(u32::MAX)),
            secs => Duration::from_secs(secs),
        };
        let answer = match crate::provider::call(host, &["accounts"], None, bound, TAG) {
            Ok(out) if out.status.success() => {
                let rows = String::from_utf8_lossy(&out.stdout).into_owned();
                Ok((0, rows))
            }
            Ok(out) if out.status.code() == Some(2) => Ok((2, String::new())),
            Err(crate::provider::Failure::Refused {
                key: "host-kind-verb",
                exit: 2,
                ..
            }) => Ok((2, String::new())),
            Ok(out) => Err(format!(
                "host-accounts-unreadable host={host} exit={} {}",
                out.status.code().unwrap_or(-1),
                host::stderr_text(&out)
            )),
            Err(busy @ crate::provider::Failure::Busy { .. }) => {
                Err(format!("{busy} step=accounts"))
            }
            Err(e) => Err(format!("host-accounts-unreadable host={host} cause={e}")),
        };
        answer.map(|(status, rows)| {
            let previous = cache::read(&path, "lane-host", host);
            let prior_rows = previous
                .as_ref()
                .and_then(cached_provider_rows)
                .unwrap_or("");
            let rows = batch::retain_plan_ends(prior_rows, rows);
            cache::write_figure(
                &path,
                "lane-host",
                host,
                json!({"status": status, "rows": rows}),
                ctx.now,
            );
            AccountsAnswer {
                status,
                rows,
                fresh_at: (status == 0).then_some(ctx.now),
            }
        })
    });
    if let Some(notice) = notice {
        ctx.notes.push(notice);
    }
    answer
}

/// The provider's rows with only the facts the route reads, or none with
/// the cause the answer failed with.
fn provider_rows(
    ctx: &mut Ctx,
    answer: Result<AccountsAnswer, String>,
    host: &str,
    host_pool: &str,
    mode: ProviderRead,
) -> (Vec<Value>, Option<String>) {
    match answer {
        // The provider's exit 2: it holds no accounts, said beside the
        // rows so an empty listing is never read as an unread one.
        Ok(AccountsAnswer {
            status: 2, rows, ..
        }) => {
            ctx.notes.push(format!("host-accounts-absent host={host}"));
            (batch::host_words(ctx, &rows, host_pool), None)
        }
        Ok(answer) => {
            let rows = match mode {
                ProviderRead::Usage => batch::host_rows(ctx, &answer.rows, host_pool),
                ProviderRead::Admission | ProviderRead::Occupancy => {
                    batch::host_words(ctx, &answer.rows, host_pool)
                }
            };
            (rows, None)
        }
        Err(cause) => {
            ctx.notes.push(cause.clone());
            let rows = if mode == ProviderRead::Occupancy {
                cached_plan_ends(ctx, host, host_pool)
            } else {
                Vec::new()
            };
            (rows, Some(cause))
        }
    }
}

/// The walk's view of the providers its entries are judged under, read
/// through the walk's one [`Reads`], shared with its picks.
struct Hosts<'a> {
    settings: &'a Settings,
    provider: &'a ProviderSettings,
    reads: &'a RefCell<Reads<'a>>,
    now: u64,
}

impl Hosts<'_> {
    fn capabilities(&self, host: &str) -> Result<Capabilities, String> {
        self.reads.borrow_mut().line(host)
    }

    /// The cause `host`'s provider cannot be read with for a pick, where it
    /// cannot: its line whole with the pool it declares, then its
    /// `accounts` answer, the slot refusal included.
    fn unread(&self, host: &str) -> agent_runtime::Result<Option<String>> {
        if let Err(cause) = self.capabilities(host) {
            return Ok(Some(cause));
        }
        let accounts = Judged {
            read: Ok(self.settings.accounts_now()?.accounts),
        };
        let env = env(self.settings, &accounts);
        let read = env.accounts.get()?;
        let mut ctx = Ctx::new(&env, &read, self.now).map_err(|cause| {
            agent_runtime::Error::refused(
                "account-unjudged",
                &[("step", "host"), ("cause", &cause)],
            )
        })?;
        let mut reads = self.reads.borrow_mut();
        let answered = reads
            .line(host)
            .and_then(|_| reads.answer(&mut ctx, self.provider, host));
        Ok(answered
            .err()
            .map(|cause| format!("{cause} cross_repo_lanes=unread")))
    }

    /// Where a walk's entry is judged: the host [`judged_host`] names,
    /// whose launch kind may take no lane of the entry (a cloud task; a
    /// cloud session for any harness but Claude, or for a relaunch, which
    /// the cloud cannot resume); an overseer runs here, so only a provider
    /// sharing the Claude plan's pool over ssh reads its figures for it (its
    /// words are read for every overseer's pick, [`pick_fleet`]). An entry
    /// whose provider cannot be read is unread with the cause, never judged
    /// on this machine's listing alone: every entry of an overseer's walk
    /// under a remote provider, whose words each pick reads.
    fn hosted(
        &self,
        fleet_host: Option<&str>,
        replaces: bool,
        scope: Scope,
        entry_host: Option<&str>,
        harness: Harness,
    ) -> agent_runtime::Result<Hosted> {
        let unread = |host: &str, cause: String| Hosted::Unread {
            host: host.to_owned(),
            cause,
        };
        match scope {
            Scope::Lane => {
                let host = judged_host(entry_host, fleet_host);
                let launch = match host {
                    Some(h) => match self.capabilities(h) {
                        Ok(line) => line.launch,
                        Err(cause) => return Ok(unread(h, cause)),
                    },
                    None => Capabilities::local().launch,
                };
                let Some(launch) = launch else {
                    let h = host.unwrap_or(LOCAL);
                    return Ok(unread(
                        h,
                        format!("host-capabilities-unread host={h} cause=launch-missing"),
                    ));
                };
                let word = match launch {
                    Launch::Window => "window",
                    Launch::Ssh => "ssh",
                    Launch::CloudSession => "cloud-session",
                    Launch::CloudTask => "cloud-task",
                };
                let skipped = match launch {
                    Launch::Window | Launch::Ssh => false,
                    Launch::CloudSession => harness != Harness::Claude || replaces,
                    Launch::CloudTask => true,
                };
                if skipped {
                    return Ok(Hosted::Skip {
                        host: host.unwrap_or(LOCAL).to_owned(),
                        launch: word,
                    });
                }
                if let Some(h) = host
                    && let Some(cause) = self.unread(h)?
                {
                    return Ok(unread(h, cause));
                }
                Ok(Hosted::Judge {
                    host: host.map(str::to_owned),
                    launch: Some(word),
                })
            }
            Scope::Overseer => {
                let Some(h) = judged_host(None, fleet_host) else {
                    return Ok(Hosted::Judge {
                        host: None,
                        launch: None,
                    });
                };
                if let Some(cause) = self.unread(h)? {
                    return Ok(unread(h, cause));
                }
                let ssh = harness == Harness::Claude
                    && self
                        .capabilities(h)
                        .is_ok_and(|line| line.launch == Some(Launch::Ssh));
                Ok(Hosted::Judge {
                    host: ssh.then(|| h.to_owned()),
                    launch: None,
                })
            }
        }
    }
}

/// The host a walk's entry is judged under: the entry's own, else the
/// fleet's `ORCH_LANE_HOST` `fleet`, `None` this machine. An empty name at
/// either source is no name and falls through to the next, as the settings
/// reader drops an empty value and the preference grammar refuses an empty
/// `@host`; an entry naming `local` stays on this machine whatever host the
/// fleet names.
pub(crate) fn judged_host<'a>(entry: Option<&'a str>, fleet: Option<&'a str>) -> Option<&'a str> {
    let named = |host: &&str| !host.is_empty();
    entry
        .filter(named)
        .or(fleet.filter(named))
        .filter(|host| *host != LOCAL)
}

/// The walk under the fleet's provider: the lane preference where the
/// request names none, each entry's host read through its capability line,
/// each provider asked once for the walk, and every pick judged with the
/// fleet's seats and live charges, the lane `replaces` names left out.
pub fn walk<'a>(
    settings: &Settings,
    fleet_path: &Path,
    kernel: &Host,
    replaces: Option<&str>,
    req: &WalkRequest,
    time: impl Into<ReadTime<'a>>,
) -> crate::error::Result<Walked> {
    walk_with_reads(settings, fleet_path, kernel, replaces, req, time, None)
}

pub(crate) fn walk_with_reads<'a>(
    settings: &Settings,
    fleet_path: &Path,
    kernel: &Host,
    replaces: Option<&str>,
    req: &WalkRequest,
    time: impl Into<ReadTime<'a>>,
    pass: Option<&PassReads>,
) -> crate::error::Result<Walked> {
    let time = time.into();
    let now = time.snapshot;
    let provider = settings.provider.get()?;
    let reads = RefCell::new(Reads {
        pass,
        live_occupancy: true,
        ..Reads::default()
    });
    let hosts = Hosts {
        settings,
        provider: &provider,
        reads: &reads,
        now,
    };
    let fleet_host = provider.host.as_deref();
    let mut host = |scope: Scope, entry_host: Option<&str>, harness: Harness| {
        hosts.hosted(fleet_host, replaces.is_some(), scope, entry_host, harness)
    };
    let fleet = Fleet {
        settings,
        path: fleet_path,
        host: kernel,
        replaces,
        time,
        local_usage: LocalUsage::All,
    };
    let mut pick = |request: &PickRequest, judge_host: Option<&str>| {
        pick_read(
            &fleet,
            judge_host,
            request,
            Naming::Judge,
            &mut reads.borrow_mut(),
        )
    };
    let req = WalkRequest {
        preference: req.preference.clone().or_else(|| match req.scope {
            Scope::Lane => settings.lane_preference.clone(),
            Scope::Overseer => None,
        }),
        ..req.clone()
    };
    let ground = Ground {
        host: &mut host,
        pick: &mut pick,
        controller_launch: Some(&settings.launch),
    };
    let accounts = Judged {
        read: Ok(settings.accounts_now()?.accounts),
    };
    Ok(walk::walk(&env(settings, &accounts), ground, &req, now)?)
}

/// The seats per account come from this machine's seat records and the
/// provider's `seat=1` rows. Local lane charges come from this fleet's
/// state and recorded workers. The judge charges either candidate
/// alongside the seats that will remain and the larger of the local and
/// provider lane counts. A missing provider count leaves the local
/// charges in place.
pub fn fleet_facts(
    path: &Path,
    account_state: &Path,
    rows: &[AccountRow],
    replaces: Option<&str>,
    host: &Host,
    now: u64,
) -> std::result::Result<FleetFacts, String> {
    fleet_ground(path, account_state, rows, replaces, host, now).map(|(facts, _)| facts)
}

/// Every lane record
/// charges its account while the occupancy reader proves its identity
/// live, protects it unknown, or holds it preparing or reserved (a
/// preparing launch the account its open selection names, none where it
/// names none), and
/// names the instant it began spending on that account. A relaunch on
/// the same account keeps that instant. A preparing switch spends on its
/// selected account from the attempt's start, and a resumed lane's pauses
/// and current session timing bound the windows it could have spent in.
/// The lane `replaces`
/// names is left out. The provider's `seat=1` rows are the listing's, read
/// before the readings are resolved, so a seat the provider holds is a seat
/// whichever reading is judged. A worker
/// outside the fleet that a lead recorded on an account under
/// `account_state` charges it while it runs, with its recorded start where
/// one is available.
#[allow(
    clippy::disallowed_methods,
    reason = "the accounts judge's one read of the fleet state, a snapshot it judges room on; it acts on nothing"
)]
fn fleet_ground(
    path: &Path,
    account_state: &Path,
    rows: &[AccountRow],
    replaces: Option<&str>,
    host: &Host,
    now: u64,
) -> std::result::Result<(FleetFacts, Option<Lane>), String> {
    let mut facts = FleetFacts {
        relaunch: replaces.is_some(),
        ..FleetFacts::default()
    };
    let seats = agent_runtime::group::seats(account_state, Some(path), host.still_runs)
        .map_err(|e| e.to_string())?;
    facts.seat(rows, &seats);
    facts.workers = agent_runtime::group::worker_spend(
        &agent_runtime::group::workers_dir(account_state),
        host.still_runs,
    )
    .map_err(|e| e.to_string())?;
    facts.charges = facts
        .workers
        .iter()
        .map(|(account, workers)| (account.clone(), workers.len() as u32))
        .collect();
    let Some(snapshot) = crate::state::load(path).map_err(|e| e.to_string())? else {
        return Ok((facts, None));
    };
    let fleet = FleetState::view(path, &snapshot.doc).map_err(|e| e.to_string())?;
    let charges = occupancy::lane_charges(&fleet.lanes, &fleet.intents, now, host);
    for charge in charges {
        let ChargeSource::Lane { item } = charge.source;
        if replaces == Some(item.as_str()) {
            continue;
        }
        let Some(lane) = fleet.lanes.iter().find(|l| l.item == item) else {
            continue;
        };
        // A preparing launch spends on the account its open selection
        // confirms, which a replacement changing account has not yet
        // written on the row; an intent with no selection leaves the row's.
        let selected = if charge.reason == ChargeReason::Preparing {
            occupancy::open_launch(&fleet.intents, &item)
                .map(|intent| LaneMembers::of(path, intent))
                .transpose()
                .map_err(|e| e.to_string())?
                .and_then(|members| members.selection)
        } else {
            None
        };
        let account = match &selected {
            Some(selection) => selection.account.as_deref(),
            None => lane.account.as_deref(),
        };
        let Some(account) = account.filter(|a| !a.is_empty()) else {
            continue;
        };
        let canon = wall::canon(account);
        *facts.charges.entry(canon.clone()).or_insert(0) += 1;
        let Some(session_since) = lane.session_start().and_then(clock::epoch_secs) else {
            continue;
        };
        let account_since = if matches!(
            charge.reason,
            ChargeReason::Live | ChargeReason::Wake | ChargeReason::Session
        ) {
            lane.account_spend_start()
                .and_then(clock::epoch_secs)
                .unwrap_or(session_since)
        } else {
            session_since
        };
        // The flat `lane charges` reply carries no account gap or window
        // information. Its independent callers use current session dates.
        facts
            .started
            .entry(canon.clone())
            .or_default()
            .push(session_since);
        let gaps = if account_since < session_since {
            spend_gaps(path, &fleet, lane, account_since, session_since)
        } else {
            Vec::new()
        };
        facts.lane_timing.entry(canon).or_default().push(LaneSpend {
            account_since,
            session_since,
            gaps,
        });
    }
    let predecessor =
        replaces.and_then(|item| fleet.lanes.into_iter().find(|lane| lane.item == item));
    Ok((facts, predecessor))
}

/// Periods when a predecessor's spend is absent or unproved. A
/// restart-recovery close establishes that the process was already gone,
/// so its receipt cannot establish when spending stopped. A later
/// launch's confirmation is new evidence that the lane can spend.
fn spend_gaps(
    path: &Path,
    fleet: &FleetState,
    lane: &Lane,
    account_since: u64,
    session_since: u64,
) -> Vec<std::ops::Range<u64>> {
    let confirmed = |intent: &&agent_runtime::intent::Intent| {
        intent.target == lane.item
            && intent.outcome == Outcome::Confirmed
            && intent.reconciled.is_none()
    };
    let launches: Vec<(u64, u64)> = fleet
        .intents
        .iter()
        .filter(confirmed)
        .filter(|intent| intent.op == EffectOp::LaunchSession)
        .filter_map(|intent| {
            let start = clock::epoch_secs(&intent.created_at)?;
            let done = clock::epoch_secs(intent.completed_at.as_deref()?)?;
            (account_since <= start && start <= done && done <= session_since)
                .then_some((start, done))
        })
        .collect();
    let current_confirmation = lane
        .running_at
        .as_deref()
        .and_then(clock::epoch_secs)
        .filter(|confirmed| *confirmed >= session_since)
        .unwrap_or(session_since);
    let unproved = |reason: Option<&str>| {
        reason
            .filter(|reason| !reason.is_empty())
            .is_none_or(|reason| {
                matches!(
                    super::lane::RecoveryReason::read(reason),
                    Some(
                        super::lane::RecoveryReason::RestartRecovery
                            | super::lane::RecoveryReason::ProviderStop
                    )
                )
            })
    };
    let close_gap = |at: Option<u64>, uncertain: bool, predecessor: Option<u64>| {
        let closed = at.unwrap_or(session_since);
        if closed < account_since || closed > session_since {
            return None;
        }
        let start = if uncertain || at.is_none() {
            predecessor
                .filter(|start| account_since <= *start && *start <= closed)
                .or_else(|| {
                    at.and_then(|closed| {
                        launches
                            .iter()
                            .filter(|(_, done)| *done < closed)
                            .max_by_key(|(_, done)| *done)
                            .map(|(start, _)| *start)
                    })
                })
                .unwrap_or(account_since)
        } else {
            closed
        };
        let restart = launches
            .iter()
            .filter(|(start, done)| closed <= *start && closed < *done)
            .map(|(_, done)| *done)
            .min()
            .unwrap_or(current_confirmation);
        Some(start..restart)
    };
    let parked = lane
        .extra
        .get("pauses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|pause| pause["cause"] == "parked")
        .map(|pause| {
            let from = pause["from"].as_str().and_then(clock::epoch_secs);
            let to = pause["to"].as_str().and_then(clock::epoch_secs);
            from.unwrap_or(account_since)..to.unwrap_or(session_since)
        });
    let log = fleet
        .fleet_log
        .iter()
        .filter(|row| {
            row["kind"] == "close"
                && row["disposition"] == "no-landing"
                && row["item"].as_str() == Some(lane.item.as_str())
        })
        .filter_map(|row| {
            close_gap(
                row["at"].as_str().and_then(clock::epoch_secs),
                unproved(row["reason"].as_str()),
                None,
            )
        });
    // The log's older close notes can be retired while the live lane's
    // intents remain. Read the confirmed close from either source.
    let close_intents = fleet
        .intents
        .iter()
        .filter(confirmed)
        .filter(|intent| intent.op == EffectOp::CloseResources)
        .filter_map(|intent| {
            let members = LaneMembers::of(path, intent).ok();
            let uncertain = match members.as_ref().and_then(|members| members.close.as_ref()) {
                Some(CloseGround::NoLanding { reason, .. }) => unproved(Some(reason)),
                Some(
                    CloseGround::Terminal { .. }
                    | CloseGround::Ended { .. }
                    | CloseGround::DoneCleanup { .. },
                ) => false,
                Some(CloseGround::Exited) | None => true,
            };
            close_gap(
                intent.completed_at.as_deref().and_then(clock::epoch_secs),
                uncertain,
                members
                    .as_ref()
                    .and_then(|members| members.lane_since.as_deref())
                    .and_then(clock::epoch_secs),
            )
        });
    parked
        .chain(log)
        .chain(close_intents)
        .map(|gap| gap.start.max(account_since)..gap.end.min(current_confirmation))
        .filter(|gap| !gap.is_empty())
        .collect()
}

/// A hosted predecessor can reduce the provider total only when a fresh
/// answer for its account can include it. The record must bind the same
/// host and credential before the read, and the host must confirm its
/// harness still runs. A cached total has no such ownership evidence.
fn replaced_provider_lane(
    settings: &Settings,
    lane: &Lane,
    source: &str,
    rows: &[AccountRow],
    reads: &mut Reads<'_>,
    diagnostic: &mut Option<ProviderDiagnostic>,
) -> Option<(Harness, String)> {
    let source_key = read_key(source);
    if lane.status != LaneStatus::Running || read_key(hosted::host_of(lane)) != source_key {
        return None;
    }
    let fresh_at = reads.answers.get(&source_key)?.as_ref().ok()?.fresh_at?;
    let started = lane
        .session_since
        .as_deref()
        .or(lane.running_at.as_deref())
        .and_then(clock::epoch_secs)?;
    if started >= fresh_at {
        return None;
    }
    let harness = Harness::parse(lane.harness.as_deref()?)?;
    let billed = harness.billed(lane.model.as_deref().unwrap_or_default())?;
    let account = wall::canon(lane.account.as_deref()?);
    if !rows.iter().any(|row| {
        row.harness == billed && row.canon == account && row.provider_lanes().is_some_and(|n| n > 0)
    }) || reads.line(source).ok()?.status != Status::Verb
    {
        return None;
    }
    let scripts = crate::watch::overseer::scripts_dir(&settings.roots.project);
    match reads
        .predecessor_status
        .get_or_insert_with(|| hosted::status(&scripts, source, &lane.item, harness.name()))
    {
        Ok(HostStatus::Running) => Some((billed, account)),
        Ok(HostStatus::Exited) => None,
        Err(cause) => {
            *diagnostic = Some(ProviderDiagnostic::ReplacementStatus(format!(
                "host={source} step=status {cause}"
            )));
            None
        }
    }
}

/// The accounts a `cloud-session` host may launch on: where `host`'s capability line declares
/// `launch=cloud-session`, the rows whose `ORCH_LANE_CLOUD_REPOS` entry
/// names the `owner/repo` of this checkout's github.com origin
/// ([`crate::repo::origin`]), compared as GitHub reads names, without case;
/// an origin nobody can read admits none. `None` for any other host: the
/// rule does not apply. A capability line that cannot be read is the cause,
/// never a judgement off the local kind.
fn cloud_repo(
    settings: &Settings,
    provider: &ProviderSettings,
    host: &str,
    rows: &[AccountRow],
    reads: &mut Reads<'_>,
) -> std::result::Result<Option<Vec<String>>, String> {
    let launch = reads.line(host)?.launch;
    if launch != Some(Launch::CloudSession) {
        return Ok(None);
    }
    let project = &settings.roots.project;
    let Ok(origin) = crate::repo::origin(&crate::repo::resolver(project), project) else {
        return Ok(Some(Vec::new()));
    };
    let admitted = rows
        .iter()
        .filter(|row| {
            provider.cloud_repos.iter().any(|entry| {
                names(&row.alias, &row.config_dir, &entry.name)
                    && entry.repo.eq_ignore_ascii_case(&origin)
            })
        })
        .map(|row| row.config_dir.clone())
        .collect();
    Ok(Some(admitted))
}

/// The pick a caller receives: a launch whose model's provider nothing
/// bills refused before any read (`accounts::unbilled`); else the listing
/// under `lane_host` (`None` the fleet's configured provider), its
/// provider occupancy where available, and the fleet's seats and charges
/// read from its state with the lane `replaces` names left out, the host's
/// repository rule where one applies, and the judgement over them. An
/// unread required reading is unjudged with the cause. A local lane
/// can be placed on its local usage and charges when provider occupancy
/// goes unread. `naming` says who named the account a `--lane` request
/// judges ([`Naming`]).
#[allow(
    clippy::too_many_arguments,
    reason = "one pick's inputs: the fleet's settings, record and host, the lane's host and the lane it replaces, the request, who named its account and the moment"
)]
pub fn pick_fleet<'a>(
    settings: &Settings,
    fleet_path: &Path,
    host: &Host,
    lane_host: Option<&str>,
    replaces: Option<&str>,
    req: &PickRequest,
    naming: Naming,
    time: impl Into<ReadTime<'a>>,
) -> PickAnswer {
    pick_fleet_with_reads(
        settings, fleet_path, host, lane_host, replaces, req, naming, time, None,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "the fleet pick's inputs and the watch pass that owns its capability reading"
)]
pub(crate) fn pick_fleet_with_reads<'a>(
    settings: &Settings,
    fleet_path: &Path,
    host: &Host,
    lane_host: Option<&str>,
    replaces: Option<&str>,
    req: &PickRequest,
    naming: Naming,
    time: impl Into<ReadTime<'a>>,
    pass: Option<&PassReads>,
) -> PickAnswer {
    let fleet = Fleet {
        settings,
        path: fleet_path,
        host,
        replaces,
        time: time.into(),
        local_usage: LocalUsage::All,
    };
    let mut reads = Reads {
        pass,
        live_occupancy: req.launch(),
        ..Reads::default()
    };
    pick_read(&fleet, lane_host, req, naming, &mut reads)
}

pub(crate) fn pick_account_for_marks(
    settings: &Settings,
    fleet_path: &Path,
    host: &Host,
    req: &PickRequest,
    time: ReadTime<'_>,
    pass: Option<&PassReads>,
) -> PickAnswer {
    let fleet = Fleet {
        settings,
        path: fleet_path,
        host,
        replaces: None,
        time,
        local_usage: LocalUsage::Named,
    };
    let mut reads = Reads {
        pass,
        ..Reads::default()
    };
    pick_read(&fleet, None, req, Naming::Judge, &mut reads)
}

/// The fleet a pick is judged for: its settings, its record, the
/// occupancy reader, the lane a relaunch replaces, and the instant.
struct Fleet<'a> {
    settings: &'a Settings,
    path: &'a Path,
    host: &'a Host<'a>,
    replaces: Option<&'a str>,
    time: ReadTime<'a>,
    local_usage: LocalUsage,
}

/// [`pick_fleet`] over the providers `reads` holds, a walk's own, for the
/// caller `naming` says named the account.
fn pick_read(
    fleet: &Fleet,
    lane_host: Option<&str>,
    req: &PickRequest,
    naming: Naming,
    reads: &mut Reads<'_>,
) -> PickAnswer {
    let &Fleet {
        settings,
        path: fleet_path,
        host,
        replaces,
        time,
        local_usage,
    } = fleet;
    let now = time.snapshot;
    if let Some(answer) = accounts::unbilled(req) {
        return answer;
    }
    let (accounts, provider) = match (settings.accounts_now(), settings.provider.get()) {
        (Ok(restated), Ok(provider)) => (restated.accounts, provider),
        (Err(e), _) | (_, Err(e)) => {
            return PickAnswer::Unjudged {
                cause: e.to_string(),
            };
        }
    };
    let source = provider_source(lane_host, provider.host.as_deref(), Some(req));
    let judged = Judged {
        read: Ok(accounts.clone()),
    };
    let (roster, mut diagnostic) = match roster_naming(
        &env(settings, &judged),
        &provider,
        source,
        Some((req, local_usage)),
        time,
        reads,
    ) {
        Ok(roster) => roster,
        Err(cause) => {
            return PickAnswer::Unjudged {
                cause: format!("listing-unread {cause}"),
            };
        }
    };
    if let Some((host, ProviderRead::Usage | ProviderRead::Admission)) = source
        && let Some(cause) = roster.provider_failure
    {
        return PickAnswer::Unjudged {
            cause: format!("account-unjudged step=host host={host} cause={cause}"),
        };
    }
    let rows = roster.rows;
    let account_state = match settings.account_state.get() {
        Ok(dir) => dir,
        Err(e) => {
            return PickAnswer::Unjudged {
                cause: e.to_string(),
            };
        }
    };
    let (mut facts, predecessor) =
        match fleet_ground(fleet_path, &account_state, &rows, replaces, host, now) {
            Ok(ground) => ground,
            Err(cause) => {
                return PickAnswer::Unjudged {
                    cause: format!("fleet-unread {cause}"),
                };
            }
        };
    if let Some((source, _)) = source
        && let Some(predecessor) = predecessor
    {
        facts.replaced_provider_lane = replaced_provider_lane(
            settings,
            &predecessor,
            source,
            &rows,
            reads,
            &mut diagnostic,
        );
    }
    if let Some((lane_host, ProviderRead::Usage)) = source {
        facts.cloud_repo = match cloud_repo(settings, &provider, lane_host, &rows, reads) {
            Ok(admitted) => admitted,
            Err(cause) => return PickAnswer::Unjudged { cause },
        };
    }
    accounts::pick(
        &rows,
        req,
        naming,
        &facts,
        &accounts,
        &settings.controller.account_tokens,
        now,
    )
    .with_provider_diagnostic(diagnostic)
}

#[cfg(test)]
mod tests {
    use super::judged_host;

    #[test]
    fn a_walk_entry_is_judged_on_its_own_host_else_the_fleet_s_else_here() {
        // (entry host, ORCH_LANE_HOST, judged host)
        let rows = [
            (None, None, None),
            (None, Some("/opt/box"), Some("/opt/box")),
            (Some("/opt/a"), None, Some("/opt/a")),
            (Some("/opt/a"), Some("/opt/b"), Some("/opt/a")),
            (Some("local"), Some("/opt/box"), None),
            (None, Some("local"), None),
            (Some(""), Some("/opt/box"), Some("/opt/box")),
            (Some(""), None, None),
            (None, Some(""), None),
            (Some(""), Some(""), None),
        ];
        for (entry, fleet, judged) in rows {
            assert_eq!(judged_host(entry, fleet), judged, "{entry:?} {fleet:?}");
        }
    }
}
