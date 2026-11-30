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
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use agent_runtime::accounts::listing::{Ctx, Provider};
use agent_runtime::accounts::walk::{self, Ground, Hosted, Scope, WalkRequest, Walked};
use agent_runtime::accounts::{
    self, AccountRow, Env, FleetFacts, LOCAL, PickAnswer, PickRequest, Roster, TAG, names, wall,
};
use agent_runtime::accounts::{batch, cache};
use agent_runtime::clock;
use agent_runtime::harness::Harness;
use agent_runtime::host;
use agent_runtime::settings::{AccountSettings, Judged};
use serde_json::{Value, json};

use super::occupancy::{self, ChargeReason, ChargeSource, Host};
use crate::settings::{ProviderSettings, Settings};
use crate::state::{FleetState, LaneMembers, Record};
use crate::watch::hosted::{Capabilities, Launch};

/// A request's own bound; the runner's covers the start.
const REQUEST_BOUND: Duration = Duration::from_secs(15);

/// The reading's view of the loaded settings, with `accounts` the account
/// settings this reading judges by ([`Settings::accounts_now`]): no view
/// reads the load's copy, which carries no retirement statement.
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
pub fn roster(
    settings: &Settings,
    host: Option<&str>,
    now: u64,
) -> std::result::Result<Roster, String> {
    let restated = settings.accounts_now().map_err(|e| e.to_string())?;
    let mut roster = roster_naming(
        settings,
        &Judged {
            read: Ok(restated.accounts),
        },
        host,
        None,
        now,
        &mut Reads::default(),
    )?;
    roster.notes.extend(restated.skipped);
    Ok(roster)
}

/// What one reading asked of each provider, its capability line and its
/// `accounts` answer, a failure kept with its cause: a walk asks each
/// provider once, and nothing here outlives the reading, so a provider that
/// answers a minute later is asked again by the next.
#[derive(Default)]
struct Reads {
    lines: BTreeMap<String, Result<Capabilities, String>>,
    answers: BTreeMap<String, Result<(u64, String), String>>,
}

impl Reads {
    fn line(&mut self, host: &str) -> Result<Capabilities, String> {
        self.lines
            .entry(host.to_owned())
            .or_insert_with(|| {
                crate::provider::capabilities(host, REQUEST_BOUND, TAG)
                    .map_err(|cause| format!("host-capabilities-unread host={host} cause={cause}"))
            })
            .clone()
    }

    fn answer(
        &mut self,
        ctx: &mut Ctx,
        provider: &ProviderSettings,
        host: &str,
    ) -> Result<(u64, String), String> {
        self.answers
            .entry(host.to_owned())
            .or_insert_with(|| accounts_answer(ctx, provider, host))
            .clone()
    }
}

/// The parse of a provider's `accounts` answer a listing reads it through:
/// its rows whole, or its account facts without usage.
type Parse = fn(&mut Ctx, &str, &str) -> Vec<Value>;

/// [`roster`] for a pick: an overseer's pick judged on this
/// machine's listing (`host` local) still reads the configured
/// provider's account facts, since a provider's reservation keeps an account from
/// every placement whoever's figures judge it. `accounts` is the account
/// settings as [`Settings::accounts_now`] read them for this reading.
fn roster_naming(
    settings: &Settings,
    accounts: &Judged<AccountSettings>,
    host: Option<&str>,
    req: Option<&PickRequest>,
    now: u64,
    reads: &mut Reads,
) -> std::result::Result<Roster, String> {
    let env = env(settings, accounts);
    let provider = settings.provider.get().map_err(|e| e.to_string())?;
    let remote = |h: &&str| *h != LOCAL && !h.is_empty();
    let read: Option<(&str, Parse)> = match host.or(provider.host.as_deref()).filter(remote) {
        Some(host) => Some((host, batch::host_rows as Parse)),
        None => provider
            .host
            .as_deref()
            .filter(|h| req.is_some_and(|req| req.for_overseer) && remote(h))
            .map(|host| (host, batch::host_words as Parse)),
    };
    let reading = match read {
        Some((host, parse)) => Some(
            provider_reading(&env, &provider, host, parse, now, reads)
                .map_err(|cause| format!("host={host} {cause}"))?,
        ),
        None => None,
    };
    match req {
        Some(req) => accounts::roster_for_pick(&env, reading, req, now),
        None => accounts::roster(&env, reading, now),
    }
}

/// The provider's reading under `host`: the pool its kind declares, then
/// its rows through its `accounts` verb, read by `parse`; the cause where
/// its capability line cannot be read.
fn provider_reading(
    env: &Env,
    provider: &ProviderSettings,
    host: &str,
    parse: Parse,
    now: u64,
    reads: &mut Reads,
) -> std::result::Result<Provider, String> {
    let read = env.accounts.get().map_err(|e| e.to_string())?;
    let pool = reads.line(host)?.pool.word().to_owned();
    let mut ctx = Ctx::new(env, &read, now)?;
    let answer = reads.answer(&mut ctx, provider, host);
    let (rows, failure) = provider_rows(&mut ctx, answer, host, &pool, parse);
    Ok(Provider {
        host: host.to_owned(),
        pool,
        rows,
        failure,
        notes: ctx.notes,
    })
}

// --- the provider's rows ----------------------------------------------------------------------

/// The provider's `accounts` answer, its exit and one tab-separated
/// `key=value` line per account it holds a credential for, read through
/// the dispatch under the host and cached under the same window every
/// figure here is; an absent verb (exit 2) is cached as well, a failed one
/// never, since the failure is the transient answer and must not be
/// replayed for the rest of the window. The read is bounded by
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
) -> Result<(u64, String), String> {
    let path = cache::record_path(&ctx.usage_dir, "lane-host", host);
    let cached = |ctx: &mut Ctx| -> Option<(u64, String)> {
        let record = cache::read(&path, "lane-host", host)?;
        let usage = record.usage.as_ref()?;
        let status = usage.get("status")?.as_u64()?;
        let rows = usage.get("rows")?.as_str()?.to_owned();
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
        Some((status, rows))
    };
    match cached(ctx) {
        Some(answer) => Ok(answer),
        None => {
            let usage_dir = ctx.usage_dir.clone();
            let (answer, notice) = cache::under_refresh_lock(&usage_dir, || {
                if let Some(answer) = cached(ctx) {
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
                if let Ok((status, rows)) = &answer {
                    cache::write_figure(
                        &path,
                        "lane-host",
                        host,
                        json!({"status": status, "rows": rows}),
                        ctx.now,
                    );
                }
                answer
            });
            if let Some(notice) = notice {
                ctx.notes.push(notice);
            }
            answer
        }
    }
}

/// The provider's rows from its `accounts` answer, read by `parse`, or none
/// with the cause the answer failed with.
fn provider_rows(
    ctx: &mut Ctx,
    answer: Result<(u64, String), String>,
    host: &str,
    host_pool: &str,
    parse: Parse,
) -> (Vec<Value>, Option<String>) {
    match answer {
        // The provider's exit 2: it holds no accounts, said beside the
        // rows so an empty listing is never read as an unread one.
        Ok((2, _)) => {
            ctx.notes.push(format!("host-accounts-absent host={host}"));
            (Vec::new(), None)
        }
        Ok((_, rows)) => (parse(ctx, &rows, host_pool), None),
        Err(cause) => {
            ctx.notes.push(cause.clone());
            (Vec::new(), Some(cause))
        }
    }
}

/// The walk's view of the providers its entries are judged under, read
/// through the walk's one [`Reads`], shared with its picks.
struct Hosts<'a> {
    settings: &'a Settings,
    provider: &'a ProviderSettings,
    reads: &'a RefCell<Reads>,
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
        Ok(answered.err())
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
pub fn walk(
    settings: &Settings,
    fleet_path: &Path,
    kernel: &Host,
    replaces: Option<&str>,
    req: &WalkRequest,
    now: u64,
) -> crate::error::Result<Walked> {
    let provider = settings.provider.get()?;
    let reads = RefCell::new(Reads::default());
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
        now,
    };
    let mut pick = |request: &PickRequest, judge_host: Option<&str>| {
        pick_read(&fleet, judge_host, request, &mut reads.borrow_mut())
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
/// state and recorded workers. The judge charges either launch candidate
/// alongside the seats that will remain and the larger of the local and provider lane
/// counts. A missing provider count leaves the local charges in place.
/// Every lane record
/// charges its account while the occupancy reader proves its identity
/// live, protects it unknown, or holds it preparing or reserved (a
/// preparing launch the account its open selection names, none where it
/// names none), and
/// names the instant it began spending on that account where its record
/// carries one: `session_since`, which every launch and relaunch rewrites
/// and a wake keeps, else `running_at`, else `launched_at`, which a
/// relaunch keeps from the first launch, so a lane relaunched onto the
/// account after a usage sample is counted after it; the lane `replaces`
/// names is left out. The provider's `seat=1` rows are the listing's, read
/// before the readings are resolved, so a seat the provider holds is a seat
/// whichever reading is judged. A worker
/// outside the fleet that a lead recorded on an account under
/// `account_state` charges it while it runs, fleet record or none, with no
/// instant: its spend is projected as begun after any sample.
#[allow(
    clippy::disallowed_methods,
    reason = "the accounts judge's one read of the fleet state, a snapshot it judges room on; it acts on nothing"
)]
pub fn fleet_facts(
    path: &Path,
    account_state: &Path,
    rows: &[AccountRow],
    replaces: Option<&str>,
    host: &Host,
    now: u64,
) -> std::result::Result<FleetFacts, String> {
    let mut facts = FleetFacts {
        relaunch: replaces.is_some(),
        ..FleetFacts::default()
    };
    let seats = agent_runtime::group::seats(account_state, Some(path), host.still_runs)
        .map_err(|e| e.to_string())?;
    facts.seat(rows, &seats);
    facts.charges = agent_runtime::group::charges(
        &agent_runtime::group::workers_dir(account_state),
        host.still_runs,
    )
    .map_err(|e| e.to_string())?;
    let Some(snapshot) = crate::state::load(path).map_err(|e| e.to_string())? else {
        return Ok(facts);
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
        if let Some(start) = lane
            .session_since
            .as_deref()
            .or(lane.running_at.as_deref())
            .or(lane.launched_at.as_deref())
            .and_then(clock::epoch_secs)
        {
            facts.started.entry(canon).or_default().push(start);
        }
    }
    Ok(facts)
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
    reads: &mut Reads,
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
/// under `lane_host` (the provider, `local` this machine's own reading with
/// the configured provider's words for an overseer's pick, `None` the
/// fleet's configured provider), the fleet's seats and charges
/// read from its state with the lane `replaces` names left out, the host's
/// repository rule where one applies, and the judgement over them. An
/// unread listing, fleet or capability line is unjudged, never a verdict;
/// so is a pick whose provider's `accounts` read failed or answered busy,
/// refused with the walk's key, the host and the cause: no pick is judged
/// on this machine's listing alone, and a failed read is never cached, so
/// the caller's next pass asks again.
pub fn pick_fleet(
    settings: &Settings,
    fleet_path: &Path,
    host: &Host,
    lane_host: Option<&str>,
    replaces: Option<&str>,
    req: &PickRequest,
    now: u64,
) -> PickAnswer {
    let fleet = Fleet {
        settings,
        path: fleet_path,
        host,
        replaces,
        now,
    };
    let mut reads = Reads::default();
    let answer = pick_read(&fleet, lane_host, req, &mut reads);
    match reads
        .answers
        .iter()
        .find_map(|(host, read)| Some((host, read.as_ref().err()?)))
    {
        Some((host, cause)) => PickAnswer::Unjudged {
            cause: format!("account-unjudged step=host host={host} cause={cause}"),
        },
        None => answer,
    }
}

/// The fleet a pick is judged for: its settings, its record, the
/// occupancy reader, the lane a relaunch replaces, and the instant.
struct Fleet<'a> {
    settings: &'a Settings,
    path: &'a Path,
    host: &'a Host<'a>,
    replaces: Option<&'a str>,
    now: u64,
}

/// [`pick_fleet`] over the providers `reads` holds, a walk's own.
fn pick_read(
    fleet: &Fleet,
    lane_host: Option<&str>,
    req: &PickRequest,
    reads: &mut Reads,
) -> PickAnswer {
    let &Fleet {
        settings,
        path: fleet_path,
        host,
        replaces,
        now,
    } = fleet;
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
    let asked = lane_host.or(provider.host.as_deref());
    let lane_host = asked.filter(|h| *h != LOCAL && !h.is_empty());
    let roster = match roster_naming(
        settings,
        &Judged {
            read: Ok(accounts.clone()),
        },
        asked,
        Some(req),
        now,
        reads,
    ) {
        Ok(roster) => roster,
        Err(cause) => {
            return PickAnswer::Unjudged {
                cause: format!("listing-unread {cause}"),
            };
        }
    };
    let rows = roster.rows;
    let account_state = match settings.account_state.get() {
        Ok(dir) => dir,
        Err(e) => {
            return PickAnswer::Unjudged {
                cause: e.to_string(),
            };
        }
    };
    let mut facts = match fleet_facts(fleet_path, &account_state, &rows, replaces, host, now) {
        Ok(facts) => facts,
        Err(cause) => {
            return PickAnswer::Unjudged {
                cause: format!("fleet-unread {cause}"),
            };
        }
    };
    if let Some(lane_host) = lane_host {
        facts.cloud_repo = match cloud_repo(settings, &provider, lane_host, &rows, reads) {
            Ok(admitted) => admitted,
            Err(cause) => return PickAnswer::Unjudged { cause },
        };
    }
    accounts::pick(
        &rows,
        req,
        &facts,
        &accounts,
        &settings.controller.account_tokens,
        now,
    )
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
