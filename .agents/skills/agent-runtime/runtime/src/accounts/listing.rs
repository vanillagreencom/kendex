//! The account listing: every account the owner configures on this
//! machine and the accounts its caller names, each measured through its own
//! credential at the usage endpoint behind the cache, and under a provider
//! every account the provider holds a credential for, read through its
//! `accounts` verb. A listing measures an account the owner excluded or
//! retired like any other, with that word as a flag on its row, and judges
//! nothing: the judge refuses by the words.
//!
//! The network layer is the one impure part: `curl` as `PATH` finds it,
//! the bearer handed over on its stdin and never on its argument vector,
//! which is world-readable on Linux. A request that could not be run reads
//! `unreachable`; one an endpoint refused is recorded in the account's
//! usage record until its window passes, so no caller on the host posts
//! the refused request again, and a usage 429 is answered from the last
//! figure the record holds while that figure is younger than five hours.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::clock;
use crate::harness::Harness;
use crate::host::{self, Place};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::cache::{self, FigureRead, REFUSAL_WINDOW_S, Refusal};
use super::renewal;
use super::usage::{
    self, CopilotLogin, Credential, FIVE_HOURS_S, ROUNDING_STEP, Rounding, same_reset,
};
use super::{AccountRow, LocalUsage, MONTHLY, MonthlyRoom, PLAN_ENDED, Reads, TAG, WINDOWS, grant};
use super::{Env, ReadTime, wall};
use crate::settings::{AccountSettings, CopilotPool};

const COPILOT_CREDITS_URL: &str = "https://api.github.com/copilot_internal/user";
pub(super) const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";
const CLAUDE_GRANTS_ENDPOINT: &str = "usage-grants";
/// A request's own bound is curl's `--max-time 10`; the runner's covers
/// the start.
const REQUEST_BOUND: Duration = Duration::from_secs(15);
const RETRY_WAIT_MAX_S: u64 = 5;
/// One `secret-tool search` before the Secret Service reads absent.
const KEYRING_BOUND: Duration = Duration::from_secs(5);

/// The listing: one row per account in the record shape the judge reads,
/// and the lines a reader prints beside the rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub rows: Vec<Value>,
    /// The cause the provider's `accounts` verb failed with, or could not
    /// be run with: the listing is this machine's reading, and a pool only
    /// the provider measures is unjudged.
    pub provider_failure: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) enum View {
    Roster,
    Inventory,
    Pick {
        local_usage: LocalUsage,
        use_declared_tokens: bool,
    },
}

/// One listing's reading state: the settings, the cache's place, the clock
/// and the lines said beside the rows. A provider's reader measures its
/// rows through it as this machine's are measured.
pub struct Ctx<'a> {
    settings: &'a Env<'a>,
    pub accounts: &'a AccountSettings,
    /// The account records' root; the usage cache is `usage/` under it.
    account_state: PathBuf,
    pub usage_dir: PathBuf,
    /// The age a cached figure is served within: the TTL, or the caller's
    /// own pass interval where that is longer; 0 declines every cached
    /// figure.
    pub serve_max_age: u64,
    pub now: u64,
    clock: &'a dyn clock::Clock,
    started: Instant,
    codex_started_at: Duration,
    today: String,
    pub notes: Vec<String>,
    retry_spent: bool,
    view: View,
    pub(super) confined: bool,
    #[cfg(test)]
    pub(super) renew: &'a TestRenewal<'a>,
}

#[cfg(test)]
pub(super) type TestRenewal<'a> = dyn Fn(&AccountSettings, &Path, Harness, &str, u64) -> Result<renewal::Live, renewal::Refused>
    + 'a;

impl<'a> Ctx<'a> {
    /// The state of one listing at `now`, or the cause the account records'
    /// root could not be resolved with.
    pub fn new(
        settings: &'a Env<'a>,
        accounts: &'a AccountSettings,
        now: u64,
    ) -> Result<Ctx<'a>, String> {
        Self::with_time(settings, accounts, now.into())
    }

    pub(super) fn with_time(
        settings: &'a Env<'a>,
        accounts: &'a AccountSettings,
        time: ReadTime<'a>,
    ) -> Result<Ctx<'a>, String> {
        let account_state = settings.account_state.get().map_err(|e| e.to_string())?;
        let usage_dir = account_state.join("usage");
        let serve_max_age = if accounts.usage_ttl == 0 {
            0
        } else {
            accounts.usage_ttl.max(accounts.usage_max_age)
        };
        Ok(Ctx {
            settings,
            accounts,
            account_state,
            usage_dir,
            serve_max_age,
            now: time.snapshot,
            clock: time.clock,
            started: time.clock.now(),
            // The caller may have sampled `now` before reading lane charges or a provider.
            codex_started_at: time
                .clock
                .wall()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default(),
            today: super::today(time.snapshot),
            notes: Vec::new(),
            retry_spent: false,
            view: View::Roster,
            confined: crate::confine::confined(),
            #[cfg(test)]
            renew: &renewal::renew,
        })
    }

    fn usage_now(&self, harness: Harness) -> u64 {
        let elapsed = self.clock.now().saturating_duration_since(self.started);
        if harness == Harness::Codex {
            self.codex_started_at.saturating_add(elapsed).as_secs()
        } else {
            self.now.saturating_add(elapsed.as_secs())
        }
    }

    fn cache_snapshot(&self, fetched_at: u64) -> u64 {
        if fetched_at <= self.now {
            return self.now;
        }
        // Another reader may have published since this listing started.
        let wall = self
            .clock
            .wall()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.now.max(fetched_at.min(wall))
    }

    fn renewal_now(&self, harness: Harness) -> u64 {
        if harness == Harness::Claude {
            self.clock
                .wall()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        } else {
            self.now
        }
    }

    fn codex_inventory(&self, harness: Harness) -> bool {
        matches!(self.view, View::Inventory) && harness == Harness::Codex
    }
}

/// A provider's reading, read by its caller before the listing: the
/// provider's name, the pool its kind declares, its finished rows, the
/// cause its read failed with, and the lines said beside them.
#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub host: String,
    pub pool: String,
    pub rows: Vec<Value>,
    pub failure: Option<String>,
    pub notes: Vec<String>,
}

/// The listing at `now`, with a provider's reading beside this machine's
/// where the caller read one, and `named`, a pick's `(harness, directory)`,
/// measured as that harness's account where the directory stands and
/// nothing else lists it; or the cause where it could not be read whole: a
/// home that cannot be listed.
pub fn list(
    settings: &Env,
    accounts: &AccountSettings,
    provider: Option<Provider>,
    named: Option<(Harness, &str)>,
    now: u64,
) -> Result<Listing, String> {
    list_with(
        settings,
        accounts,
        provider,
        named,
        View::Roster,
        now.into(),
    )
}

pub(super) fn list_with(
    settings: &Env,
    accounts: &AccountSettings,
    provider: Option<Provider>,
    named: Option<(Harness, &str)>,
    view: View,
    time: ReadTime<'_>,
) -> Result<Listing, String> {
    let mut ctx = Ctx::with_time(settings, accounts, time)?;
    ctx.view = view;
    let (local_usage, use_declared_tokens) = match view {
        View::Roster | View::Inventory => (LocalUsage::All, false),
        View::Pick {
            local_usage,
            use_declared_tokens,
        } => (local_usage, use_declared_tokens),
    };
    let tokens = if use_declared_tokens {
        usage::token_files(settings.account_tokens).map_err(|e| e.to_string())?
    } else {
        usage::TokenFiles::none()
    };
    let host_pool = provider.as_ref().map_or("plan", |p| p.pool.as_str());
    let target = match local_usage {
        LocalUsage::All => None,
        LocalUsage::Named => named.map(|(_, dir)| wall::canon(dir)),
    };
    let measures = |dir: &str| match local_usage {
        LocalUsage::All => true,
        LocalUsage::Named => target
            .as_ref()
            .is_some_and(|target| *target == wall::canon(dir)),
    };
    let mut rows = Vec::new();
    let found = discover(&mut ctx, named)?;
    for account in found.iter().filter(|account| measures(&account.dir)) {
        let pool = local_pool(account.harness, host_pool);
        let declared = (account.harness == Harness::Claude)
            .then(|| tokens.declared(&account.dir))
            .flatten();
        let mut row = measure(&mut ctx, account, declared);
        row["configured"] = json!(account.configured);
        finish(&ctx, &mut row, &pool);
        rows.push(row);
    }
    let provider_failure = match provider {
        Some(provider) => {
            rows.extend(provider.rows);
            ctx.notes.extend(provider.notes);
            provider.failure
        }
        None => None,
    };
    // A stated entry for a Copilot CLI home, this machine's or a
    // provider's, states that home's fallback reading and names no Pi root.
    let copilot_homes: Vec<String> = rows
        .iter()
        .filter(|r| r["harness"] == json!(Harness::Copilot))
        .filter_map(|r| r["config_dir"].as_str().map(wall::canon))
        .collect();
    for entry in accounts
        .copilot_pool
        .iter()
        .filter(|entry| measures(&entry.dir))
    {
        if copilot_homes.contains(&wall::canon(&entry.dir)) {
            continue;
        }
        let root = Found {
            harness: Harness::Pi,
            dir: entry.dir.clone(),
            configured: true,
        };
        let mut row = measure(&mut ctx, &root, None);
        finish(&ctx, &mut row, "copilot");
        rows.push(row);
    }
    Ok(Listing {
        rows,
        provider_failure,
        notes: ctx.notes,
    })
}

/// Whether `AGENT_RUNTIME_ACCOUNT_EXCLUDE` names the account: by its alias, or by its
/// directory name with or without the leading dot. The one rule; the
/// judge refuses by it.
pub fn excluded(settings: &AccountSettings, alias: &str, config_dir: &str) -> bool {
    settings
        .exclude
        .iter()
        .any(|name| super::names(alias, config_dir, name))
}

/// The `AGENT_RUNTIME_ACCOUNT_RETIRE` date the account is stated to end on, matched
/// as the exclusion is.
pub fn retire_date(settings: &AccountSettings, alias: &str, config_dir: &str) -> Option<String> {
    settings
        .retire
        .iter()
        .find(|r| super::names(alias, config_dir, &r.name))
        .map(|r| r.date.clone())
}

/// The directory's own name without its leading dot, overlaid by the
/// owner's `AGENT_RUNTIME_ACCOUNT_ALIASES` entry whose key names the directory. A
/// label only: launching names the directory, never the alias.
pub fn alias(settings: &AccountSettings, config_dir: &str) -> String {
    settings
        .aliases
        .iter()
        .find(|a| super::lane_named(config_dir, &a.name))
        .map(|a| a.alias.clone())
        .unwrap_or_else(|| super::base(config_dir).trim_start_matches('.').to_owned())
}

// --- the accounts this machine lists ----------------------------------------------------------

struct Found {
    harness: Harness,
    dir: String,
    /// Whether the owner configured the account: the chooser picks among
    /// configured accounts alone.
    configured: bool,
}

const HARNESSES: [Harness; 3] = [Harness::Claude, Harness::Codex, Harness::Copilot];

/// The accounts this machine lists, the owner's statement and nothing
/// found by looking: each `AGENT_RUNTIME_ACCOUNT_DIRS` entry, absolute or relative to
/// `HOME` (so one tracked line names the same accounts on every machine),
/// an account of the harness its files name; beside them, measured but no
/// candidate, the account a set `CODEX_HOME` names, a set `COPILOT_HOME`,
/// and `named`, the directory a pick names where it stands and nothing
/// else lists it. With the setting unset no account is configured, and the
/// listing says so.
fn discover(ctx: &mut Ctx, named: Option<(Harness, &str)>) -> Result<Vec<Found>, String> {
    let accounts = ctx.accounts;
    if accounts.account_dirs.is_empty() {
        ctx.notes.push(format!(
            "accounts-unconfigured key={}",
            crate::settings::ACCOUNT_DIRS_KEY
        ));
    }
    let mut configured: Vec<Found> =
        configured(&accounts.account_dirs, ctx.settings.home, &mut ctx.notes)?
            .into_iter()
            .map(|(harness, dir)| Found {
                harness,
                dir,
                configured: true,
            })
            .collect();
    let mut found: Vec<Found> = Vec::new();
    for harness in HARNESSES {
        found.extend(configured.extract_if(.., |f| f.harness == harness));
    }
    let homes = [
        accounts
            .codex_home
            .as_deref()
            .map(|h| (Harness::Codex, usage::home_account(h))),
        ctx.settings
            .copilot_home
            .map(|h| (Harness::Copilot, h.to_owned())),
    ];
    for (harness, dir) in homes.into_iter().flatten() {
        if !found.iter().any(|f| f.dir == dir) {
            found.push(Found {
                harness,
                dir,
                configured: false,
            });
        }
    }
    let named = named.and_then(|(harness, dir)| {
        (HARNESSES.contains(&harness)
            && !found
                .iter()
                .any(|f| wall::canon(&f.dir) == wall::canon(dir)))
        .then_some((harness, dir))
    });
    if let Some((harness, dir)) = named
        && usage::is_dir(Path::new(dir))?
    {
        found.push(Found {
            harness,
            dir: dir.to_owned(),
            configured: false,
        });
    }
    Ok(found)
}

/// The accounts the owner configured, `account_dirs` as the setting lists
/// them, each with the harness its files name: an entry absolute or under
/// `home`, one under no home said in `notes` and left out, each directory
/// once. The chooser picks among these alone. A directory whose files
/// cannot be read refuses.
pub fn configured(
    account_dirs: &[String],
    home: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Vec<(Harness, String)>, String> {
    let mut configured: Vec<(Harness, String)> = Vec::new();
    for entry in account_dirs {
        let dir = match entry_dir(entry, home) {
            Ok(dir) => dir,
            Err(note) => {
                notes.push(note);
                continue;
            }
        };
        if configured.iter().any(|(_, d)| *d == dir) {
            continue;
        }
        let harness = kind_of(&dir)
            .map_err(|cause| format!("account-dir-unreadable path={dir} cause={cause}"))?;
        configured.push((harness, dir));
    }
    Ok(configured)
}

/// The folder one `account_dirs` entry names: the entry where absolute,
/// else the entry, `~/` off, under `home`; the note saying why where it
/// is under no home.
pub(super) fn entry_dir(entry: &str, home: Option<&str>) -> Result<String, String> {
    let relative = entry.strip_prefix("~/").unwrap_or(entry);
    match (entry.starts_with('/'), home) {
        (true, _) => Ok(entry.to_owned()),
        (false, Some(home)) => Ok(Path::new(home).join(relative).display().to_string()),
        (false, None) => Err(format!(
            "account-dir-unresolved entry={entry} cause=home-unset"
        )),
    }
}

/// The harness whose account a configured directory holds, by its files:
/// Copilot's `config.json`, or Codex's `auth.json` or its `config.toml`
/// (a signed-out Codex home keeps its config), with no Claude
/// `.credentials.json` beside it, else Claude.
fn kind_of(dir: &str) -> Result<Harness, String> {
    let holds = |name: &str| usage::exists(&Path::new(dir).join(name));
    let credentials = holds(".credentials.json")?;
    Ok(if holds("config.json")? && !credentials {
        Harness::Copilot
    } else if (holds("auth.json")? || holds("config.toml")?) && !credentials {
        Harness::Codex
    } else {
        Harness::Claude
    })
}

fn local_pool(harness: Harness, host_pool: &str) -> String {
    match harness {
        Harness::Claude if host_pool == "cloud-credit" => "cloud-credit".to_owned(),
        Harness::Copilot => "copilot".to_owned(),
        Harness::Claude | Harness::Codex | Harness::Pi => "plan".to_owned(),
    }
}

// --- one account measured ---------------------------------------------------------------------

pub enum Usage {
    /// An endpoint body and the usage cache timestamp shared by fresh and retained reads.
    Body { body: Value, fetched_at: u64 },
    /// The provider's row, its windows as it stated them.
    Provider(Value),
    /// The owner's stated Copilot pool.
    Stated { used: u64, granted: u64 },
}

pub struct Reading {
    pub status: String,
    pub detail: String,
    pub plan: String,
    pub usage: Option<Usage>,
    pub age: Option<u64>,
    /// The rate's anchor and the seconds from it to the figure.
    pub prior: Option<(Value, u64)>,
    /// The anchor before `prior` and the seconds from it to `prior`: the
    /// pair the last measured rate stands on, its age that of `prior`.
    pub rated_from: Option<(Value, u64)>,
    /// The fall of the weekly figure the account's record holds.
    pub fall: Option<cache::Fall>,
    /// The endpoint whose refusal the reading reports, `usage` or `token`:
    /// a 429 can come from either endpoint.
    pub refused_endpoint: Option<&'static str>,
}

impl Reading {
    fn refused(status: &str, detail: String) -> Reading {
        Reading {
            status: status.to_owned(),
            detail,
            plan: String::new(),
            usage: None,
            age: None,
            prior: None,
            rated_from: None,
            fall: None,
            refused_endpoint: None,
        }
    }

    fn with_plan_end(self, ended: Option<&str>) -> Reading {
        match ended {
            Some(detail) if self.status != PLAN_ENDED => Reading {
                plan: self.plan,
                age: self.age,
                refused_endpoint: self.refused_endpoint,
                ..Reading::refused(PLAN_ENDED, detail.to_owned())
            },
            Some(_) | None => self,
        }
    }

    /// The owner's stated pool: the share used rounded up, so a pool one
    /// credit short of its grant never reads as having more, and 100 at or
    /// past the grant.
    fn stated(entry: &CopilotPool, why: &str) -> Reading {
        Reading {
            status: "ok".to_owned(),
            detail: format!(
                "Copilot pool: {} of {} credits used, as AGENT_RUNTIME_COPILOT_POOL states; {why}",
                entry.used, entry.granted
            ),
            plan: String::new(),
            usage: Some(Usage::Stated {
                used: entry.used,
                granted: entry.granted,
            }),
            age: None,
            prior: None,
            rated_from: None,
            fall: None,
            refused_endpoint: None,
        }
    }
}

impl AccountRow {
    /// Whether the row's status is a read that failed, which this listing
    /// writes where the usage query or the keyring read could not run,
    /// outlasted its bound or answered a 5xx (`unreachable`), an answer, a
    /// credential or a record beside it did not read (`error`), or the
    /// endpoint refused it with a 429 (`rate_limited`) or another code
    /// (`refused`). Such a read with no figure kept beside it leaves the
    /// account unread, where `no_usage_data`, `no_credentials` or an ended
    /// sign-in say nothing measures it.
    pub fn usage_read_failed(&self) -> bool {
        matches!(
            self.status.as_str(),
            "unreachable" | "error" | "rate_limited" | "refused"
        )
    }
}

/// One account's row. An accepted declared credential with no usage
/// figure can use the folder login's figure or confirmed plan end.
fn measure(ctx: &mut Ctx, account: &Found, declared: Option<&Path>) -> Value {
    let (mut chosen, refusal) = measure_login(ctx, account, declared);
    if declared.is_none() {
        return chosen.row;
    }
    chosen.row["usage_source"] = json!("declared-token");
    if !refusal.allows_folder() || chosen.has_figure || chosen.row["status"] == PLAN_ENDED {
        return chosen.row;
    }

    let (mut folder, _) = measure_login(ctx, account, None);
    let cause = |row: &Value| match row["detail"].as_str() {
        Some(detail) => detail.to_owned(),
        None => row["status"]
            .as_str()
            .unwrap_or("no usage figure")
            .to_owned(),
    };
    let causes = format!(
        "declared-token: {}; folder-login: {}",
        cause(&chosen.row),
        cause(&folder.row)
    );
    if folder.has_figure || folder.row["status"] == PLAN_ENDED {
        // Succession can use only the credential the launch signs in with.
        // The chosen figure still reports its own reading status and endpoint.
        folder.row[super::DECLARED_USAGE_429] = json!(refusal == UsageRefusal::RateLimited);
        folder.row["usage_source"] = json!("folder-login");
        chosen = folder;
    }
    chosen.row["detail"] = json!(causes);
    chosen.row
}

/// The emitted row and the presence of a provider figure before overlays.
struct RenderedRead {
    row: Value,
    has_figure: bool,
}

/// The credential's reading with its usage refusal evidence kept separately
/// from the row's verdict and figures.
fn measure_login(
    ctx: &mut Ctx,
    account: &Found,
    declared: Option<&Path>,
) -> (RenderedRead, UsageRefusal) {
    let dir = account.dir.as_str();
    let harness = account.harness;
    let alias = alias(ctx.accounts, dir);
    let usage_dir = ctx.usage_dir.clone();
    let local_plan = (harness == Harness::Claude).then(|| cache::LocalPlan::new(&usage_dir, dir));
    let row = |ctx: &Ctx, reading: Reading| {
        let reading = match local_plan.as_ref().map(cache::LocalPlan::end).transpose() {
            Ok(ended) => reading.with_plan_end(ended.flatten().as_deref()),
            Err(_) if reading.status == PLAN_ENDED => reading,
            Err(cause) => Reading::refused("error", format!("plan evidence unreadable: {cause}")),
        };
        render(
            ctx,
            &Emit {
                alias: &alias,
                harness,
                dir,
                through: "local",
                reading,
                words: None,
            },
        )
    };
    if let Some(plan) = &local_plan
        && let Err(cause) = plan.preserve()
    {
        ctx.notes.push(format!(
            "plan-evidence-unrecorded account={dir} cause={cause}"
        ));
        return (
            row(
                ctx,
                Reading::refused("error", format!("plan evidence unreadable: {cause}")),
            ),
            UsageRefusal::None,
        );
    }
    // A Copilot account whose own login yields no reading: the owner's
    // stated pool where one is stated, else the read's own `status`.
    let unread = |ctx: &Ctx, status: &str, why: &str| {
        let canon = wall::canon(dir);
        let stated = ctx
            .accounts
            .copilot_pool
            .iter()
            .find(|e| wall::canon(&e.dir) == canon);
        let reading = match stated {
            Some(entry) => Reading::stated(entry, &format!("copilot login unread: {why}")),
            None => Reading::refused(
                status,
                format!(
                    "copilot login unread: {why}, and AGENT_RUNTIME_COPILOT_POOL states no reading for this account"
                ),
            ),
        };
        let through = if stated.is_some() { "stated" } else { "local" };
        render(
            ctx,
            &Emit {
                alias: &alias,
                harness,
                dir,
                through,
                reading,
                words: None,
            },
        )
    };
    let mut renewed = false;
    let (token, account_id, plan, codex_fingerprint) = match (harness, declared) {
        (_, Some(file)) => match declared_bearer(file) {
            Ok(token) => (token, String::new(), String::new(), None),
            Err(cause) => {
                let status = if cause == "declared-token-absent" {
                    "no_credentials"
                } else {
                    "error"
                };
                return (
                    row(
                        ctx,
                        Reading::refused(status, format!("{cause} at {}", file.display())),
                    ),
                    UsageRefusal::None,
                );
            }
        },
        (Harness::Copilot | Harness::Pi, None) => match copilot_token(harness, dir) {
            Ok(token) => (token, String::new(), String::new(), None),
            Err(LoginUnread { status, why }) => {
                return (unread(ctx, status, &why), UsageRefusal::None);
            }
        },
        (Harness::Claude | Harness::Codex, None) => match usage::credential(harness, dir) {
            Credential::Missing(path) => {
                return (
                    row(
                        ctx,
                        Reading::refused("no_credentials", format!("no credential file at {path}")),
                    ),
                    UsageRefusal::None,
                );
            }
            Credential::Invalid(path) => {
                return (
                    row(
                        ctx,
                        Reading::refused(
                            "error",
                            format!("credential file unreadable or invalid at {path}"),
                        ),
                    ),
                    UsageRefusal::None,
                );
            }
            Credential::NoToken { path, plan } => {
                let mut reading =
                    Reading::refused("no_credentials", format!("no access token in {path}"));
                reading.plan = plan;
                return (row(ctx, reading), UsageRefusal::None);
            }
            Credential::Token {
                token,
                expires_ms,
                refresh_expires_ms,
                plan,
                account_id,
                codex_fingerprint,
            } => {
                let key = usage_key(harness, dir, None, &token, codex_fingerprint);
                match renew_login(
                    ctx,
                    harness,
                    key,
                    expires_ms,
                    refresh_expires_ms,
                    renewal::By::Listing,
                ) {
                    Renewing::NotDue { .. } => (token, account_id, plan, codex_fingerprint),
                    Renewing::RefreshExpired => {
                        let mut reading = Reading::refused(
                            "expired",
                            "refresh token expired; sign in again".to_owned(),
                        );
                        reading.plan = plan;
                        return (row(ctx, reading), UsageRefusal::None);
                    }
                    Renewing::Asked {
                        answer: Ok(token), ..
                    } => {
                        renewed = true;
                        if harness != Harness::Codex {
                            (token, account_id, plan, None)
                        } else if let Credential::Token {
                            token: current,
                            account_id,
                            codex_fingerprint,
                            ..
                        } = usage::credential(harness, dir)
                            && current == token
                        {
                            (current, account_id, plan, codex_fingerprint)
                        } else {
                            let reading = Reading::refused(
                                "error",
                                "Codex credential changed after renewal".to_owned(),
                            );
                            return (row(ctx, reading), UsageRefusal::None);
                        }
                    }
                    Renewing::Recorded { early, reading }
                    | Renewing::Asked {
                        early,
                        answer: Err(reading),
                    } if early && !usage::expired(expires_ms, ctx.renewal_now(harness)) => {
                        ctx.notes.push(format!(
                            "account-renewal-deferred account={alias} refusal={} cause={}",
                            reading.status, reading.detail
                        ));
                        (token, account_id, plan, codex_fingerprint)
                    }
                    Renewing::Recorded { reading, .. }
                    | Renewing::Asked {
                        answer: Err(reading),
                        ..
                    } => {
                        let mut reading = *reading;
                        reading.plan = plan;
                        return (row(ctx, reading), UsageRefusal::None);
                    }
                }
            }
        },
    };
    let query = UsageQuery {
        harness,
        key: usage_key(harness, dir, declared, &token, codex_fingerprint),
        token: &token,
        account_id: &account_id,
        renewed,
        plan: local_plan.as_ref(),
    };
    let UsageRead {
        mut reading,
        grants,
        refusal,
    } = usage_reading(ctx, &query);
    reading.plan = match (harness, &reading.usage) {
        (Harness::Copilot | Harness::Pi, Some(Usage::Body { body, .. })) => body
            .get("copilot_plan")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        (Harness::Copilot | Harness::Pi, _) => String::new(),
        _ => plan,
    };
    // A confirmed ended plan or a refusal without a current usage figure
    // cannot make an older grant a reset candidate.
    let has_usage = reading.usage.is_some();
    let mut rendered = row(ctx, reading);
    let row = &mut rendered.row;
    if has_usage && row["status"] != PLAN_ENDED {
        attach_grants(row, grants);
    }
    // A Pi root's statement is the reading its owner relies on until its own
    // login measures the pool: a refused, unanswered or empty answer keeps
    // it, where a Copilot CLI home reads the error.
    if harness == Harness::Pi && row["headroom_pct"].is_null() {
        let status = row["status"].as_str().unwrap_or("error").to_owned();
        let why = match row["detail"].as_str() {
            Some(detail) => format!("{status}: {detail}"),
            None => status.clone(),
        };
        return (unread(ctx, &status, &why), UsageRefusal::None);
    }
    if renewed {
        row["refreshable"] = json!(true);
    }
    (rendered, refusal)
}

/// A Copilot account's token from its stored login: a Pi root's
/// `auth.json` entry; for a Copilot CLI home `config.json`'s own, or the
/// Secret Service item Copilot CLI keeps a keyring login in, read through
/// `secret-tool search` under the item's `:github` username and then the
/// older one, without unlocking anything. `Err` is why no token was read.
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's read of a Copilot keyring login, `secret-tool search`, through the one runner under its tag, bounded; it acts on nothing"
)]
pub fn copilot_token(harness: Harness, dir: &str) -> Result<String, LoginUnread> {
    let stored = if harness == Harness::Pi {
        usage::pi_copilot_login(dir)
    } else {
        usage::copilot_login(dir)
    };
    let login = match stored {
        CopilotLogin::Token(token) => return Ok(token),
        CopilotLogin::Unread { reason, place } => {
            // A login file that did not read is a failed read, as a Claude or
            // Codex credential file that is not JSON is; every other reason
            // says the login holds no token.
            let status = match reason {
                "config-unreadable" | "auth-unreadable" => "error",
                _ => "no_credentials",
            };
            return Err(LoginUnread::new(status, format!("{reason} in {place}")));
        }
        CopilotLogin::Keyring(login) => login,
    };
    let users = [
        format!("https://github.com:{login}:github"),
        format!("https://github.com:{login}"),
    ];
    for user in &users {
        let out = host::run_tagged_in(
            TAG,
            "secret-tool",
            Path::new("secret-tool"),
            "keyring",
            &["search", "service", "copilot-cli", "username", user],
            Place::default(),
            KEYRING_BOUND,
        );
        let out = match out {
            Ok(out) => out,
            Err(e) => {
                let cause = e.to_string();
                // A host with no secret-tool has no keyring reader, so
                // nothing here measures the login; a search that outlasted
                // its bound or failed to run is a read that failed.
                let (status, place) = if cause.contains("os error 2") {
                    (
                        "no_credentials",
                        "the Secret Service: no secret-tool on PATH".to_owned(),
                    )
                } else if cause.contains("no answer within") {
                    (
                        "unreachable",
                        format!(
                            "the Secret Service: secret-tool search outlasted {}s for username={user}",
                            KEYRING_BOUND.as_secs()
                        ),
                    )
                } else {
                    (
                        "error",
                        format!(
                            "the Secret Service: secret-tool search failed for username={user}: {cause}"
                        ),
                    )
                };
                return Err(LoginUnread::new(
                    status,
                    format!("keyring-absent in {place}"),
                ));
            }
        };
        let err_line = host::stderr_text(&out)
            .lines()
            .find(|l| l.starts_with("secret-tool: "))
            .map(str::to_owned);
        if !out.status.success() {
            return Err(LoginUnread::new(
                "error",
                format!(
                    "keyring-absent in the Secret Service: secret-tool search exited {} for username={user}{}",
                    out.status.code().unwrap_or(-1),
                    err_line.map(|e| format!(": {e}")).unwrap_or_default()
                ),
            ));
        }
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if let Some(secret) = stdout.lines().find_map(|l| l.strip_prefix("secret = ")) {
            if !secret.is_empty() {
                return Ok(secret.to_owned());
            }
        } else if stdout.lines().any(|l| l.starts_with("label = ")) {
            let place = format!("the Secret Service item service=copilot-cli username={user}");
            return Err(LoginUnread::new(
                "no_credentials",
                if err_line.as_deref() == Some("secret-tool: Cannot get secret of a locked object")
                {
                    format!("keyring-locked in {place}")
                } else {
                    format!(
                        "keyring-refused in {place}: {}",
                        err_line.unwrap_or_else(|| {
                            "secret withheld with no secret-tool error line".to_owned()
                        })
                    )
                },
            ));
        }
    }
    Err(LoginUnread::new(
        "no_credentials",
        format!(
            "keyring-empty in the Secret Service items service=copilot-cli username={} and {}",
            users[0], users[1]
        ),
    ))
}

/// Why a Copilot login yielded no token: the status its row reads as,
/// `no_credentials` where the login holds none to read and a failed read's
/// own status otherwise ([`AccountRow::usage_read_failed`]), and the keyed
/// reason with where the login was sought.
pub struct LoginUnread {
    pub status: &'static str,
    pub why: String,
}

impl LoginUnread {
    fn new(status: &'static str, why: String) -> LoginUnread {
        LoginUnread { status, why }
    }
}

/// Where a login's token stands at a renewal check: the one judgement an
/// account read and the schedule share, each keeping only what it does
/// with the answer.
enum Renewing {
    /// Outside its renewal window: the token stands as read.
    NotDue { expires_ms: u64 },
    /// The Claude refresh token is past its expiry at the read's time:
    /// only a fresh sign-in recovers the login, so nothing is asked.
    RefreshExpired,
    /// Inside its window, held by the refusal its record keeps for the
    /// token endpoint: nothing was posted. `early` where the access token
    /// is still live.
    Recorded { early: bool, reading: Box<Reading> },
    /// Inside its window and asked of the renewal now, the attempt one
    /// line in the renewal log: the live token, or why none was renewed.
    Asked {
        early: bool,
        answer: Result<String, Box<Reading>>,
    },
}

/// The renewal check of the login `key` names, whose access token expires
/// at `expires_ms` and refresh token at `refresh_expires_ms`, run by `by`.
fn renew_login(
    ctx: &mut Ctx,
    harness: Harness,
    key: cache::Key<'_>,
    expires_ms: u64,
    refresh_expires_ms: u64,
    by: renewal::By,
) -> Renewing {
    if harness == Harness::Claude && usage::expired(refresh_expires_ms, ctx.now) {
        return Renewing::RefreshExpired;
    }
    let now = ctx.renewal_now(harness);
    if !usage::access_renewal_due(harness, expires_ms, now, ctx.confined) {
        return Renewing::NotDue { expires_ms };
    }
    let early = !usage::expired(expires_ms, now);
    match recorded_refusal(ctx, harness, key) {
        Some(reading) => Renewing::Recorded { early, reading },
        None => Renewing::Asked {
            early,
            answer: renewed_token(ctx, harness, key, early, by),
        },
    }
}

/// The schedule's renewal of the Claude account at `dir`
/// ([`renewal::renew_ahead`]). A home holding a token gets one line in the
/// renewal log whatever it came to: renewed or refused, not yet due, or
/// skipped where nothing could be asked. A home with no stored token, as
/// one signed in through a token file, writes none: it is left to the
/// account read that reports it.
pub(super) fn renew_scheduled(ctx: &mut Ctx, dir: &str) {
    let harness = Harness::Claude;
    let Credential::Token {
        token,
        expires_ms,
        refresh_expires_ms,
        ..
    } = usage::credential(harness, dir)
    else {
        // No token to renew: the account read reports the home's state.
        return;
    };
    let key = usage_key(harness, dir, None, &token, None);
    let attempt = match renew_login(
        ctx,
        harness,
        key,
        expires_ms,
        refresh_expires_ms,
        renewal::By::Schedule,
    ) {
        Renewing::NotDue { expires_ms } => renewal::Attempt::NotDue { expires_ms },
        Renewing::RefreshExpired => renewal::Attempt::Skipped(renewal::Skip::RefreshExpired),
        Renewing::Recorded { .. } => renewal::Attempt::Skipped(renewal::Skip::RefusalRecorded),
        // The attempt's line and its refusal record carry the outcome.
        Renewing::Asked { .. } => return,
    };
    let now = ctx.renewal_now(harness);
    log_attempt(ctx, dir, renewal::By::Schedule, attempt, now);
}

fn log_attempt(ctx: &mut Ctx, dir: &str, by: renewal::By, attempt: renewal::Attempt, now: u64) {
    if let Err(cause) =
        renewal::log_attempt(&ctx.account_state, ctx.accounts, dir, by, attempt, now)
    {
        ctx.notes
            .push(format!("account-renewal-unlogged cause={cause}"));
    }
}

/// The refusal the login's record holds for the token endpoint, while its
/// window runs: a refusal the endpoint answered is recorded so no caller
/// on the host posts the refused grant again.
fn recorded_refusal(ctx: &Ctx, harness: Harness, key: cache::Key<'_>) -> Option<Box<Reading>> {
    let dir = key.dir;
    let path = key.path(&ctx.usage_dir);
    // An early refusal can coexist with a fresh usage response. Keep its
    // backoff separately so a usage write cannot erase it before expiry.
    let early_path = key.path(&ctx.usage_dir.join("token"));
    let now = ctx.renewal_now(harness);
    let refusal_at = |path: &Path| {
        if harness != Harness::Codex && credential_newer(harness, dir, path) {
            return None;
        }
        cache::refusal(&key.read(path)?, "token", now)
    };
    let early_refusal = (harness == Harness::Claude)
        .then(|| refusal_at(&early_path))
        .flatten();
    let (refusal, age) = early_refusal.or_else(|| refusal_at(&path))?;
    let mut reading = Reading::refused(&refusal.status, refusal.detail.clone());
    reading.age = Some(age);
    reading.refused_endpoint = Some("token");
    Some(Box::new(reading))
}

/// The live token of an account due for renewal, by the renewal under the
/// credentials lock, its outcome one line in the renewal log. A refusal
/// the endpoint answered is recorded for its window ([`recorded_refusal`]);
/// one this machine raised on its own posted nothing, and nothing stops
/// the next listing from posting.
fn renewed_token(
    ctx: &mut Ctx,
    harness: Harness,
    key: cache::Key<'_>,
    early: bool,
    by: renewal::By,
) -> Result<String, Box<Reading>> {
    let dir = key.dir;
    let path = key.path(&ctx.usage_dir);
    let early_path = key.path(&ctx.usage_dir.join("token"));
    let now = ctx.renewal_now(harness);
    #[cfg(not(test))]
    let renew = renewal::renew;
    #[cfg(test)]
    let renew = ctx.renew;
    let answer = renew(ctx.accounts, &ctx.account_state, harness, dir, now);
    log_attempt(ctx, dir, by, renewal::Attempt::of(&answer), now);
    let refused = match answer {
        Ok(live) => return Ok(live.token),
        Err(refused) => refused,
    };
    let token = if early {
        "access token"
    } else {
        "access token expired and"
    };
    let detail = format!("{token} could not be renewed: {}", refused.cause);
    let mut reading = Reading::refused(&refused.status, detail.clone());
    if let Some(code) = refused.code {
        let answered_at = ctx.renewal_now(harness);
        reading.refused_endpoint = Some("token");
        let refusal = Refusal {
            endpoint: "token".to_owned(),
            status: refused.status.clone(),
            code: Some(code.to_string()),
            detail,
            expires_at: answered_at.saturating_add(refusal_window(refused.retry_after.as_deref())),
        };
        let path = if early { &early_path } else { &path };
        if let Err(cause) =
            cache::write_refusal_keeping(path, key, refusal, answered_at, !early, None)
        {
            ctx.notes.push(format!(
                "refusal-unrecorded dir={} cause={cause}",
                ctx.usage_dir.display()
            ));
        }
    }
    Err(Box::new(reading))
}

/// A refusal's window: the answer's own Retry-After where it named
/// seconds, else the default. A Retry-After written as an HTTP date names
/// no seconds to wait out, and a window nobody can read is never zero.
fn refusal_window(retry_after: Option<&str>) -> u64 {
    retry_after
        .and_then(|r| r.parse::<u64>().ok())
        .filter(|w| *w > 0)
        .unwrap_or(REFUSAL_WINDOW_S)
}

struct UsageQuery<'a> {
    harness: Harness,
    key: cache::Key<'a>,
    token: &'a str,
    account_id: &'a str,
    renewed: bool,
    plan: Option<&'a cache::LocalPlan<'a>>,
}

fn usage_key<'a>(
    harness: Harness,
    dir: &'a str,
    declared: Option<&Path>,
    token: &str,
    codex_fingerprint: Option<[u8; 32]>,
) -> cache::Key<'a> {
    if let Some(fingerprint) = codex_fingerprint {
        cache::Key::codex(dir, fingerprint)
    } else if let Some(file) = declared {
        let mut digest = Sha256::new();
        digest.update(file.as_os_str().as_encoded_bytes());
        digest.update([0]);
        digest.update(token.as_bytes());
        cache::Key::declared(harness.name(), dir, digest.finalize().into())
    } else {
        cache::Key::stored(harness.name(), dir)
    }
}

impl UsageQuery<'_> {
    fn credential_newer(&self, record: &Path) -> bool {
        // The declared credential is checked by its fingerprint in Key::read.
        !self.key.is_declared() && credential_newer(self.harness, self.key.dir, record)
    }

    fn usage_login_unchanged(&self, record: &Path) -> bool {
        self.harness == Harness::Codex || self.renewed || !self.credential_newer(record)
    }
}

/// Evidence a usage refusal gives about the credential it answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UsageRefusal {
    None,
    Accepted,
    RateLimited,
}

impl UsageRefusal {
    fn allows_folder(self) -> bool {
        match self {
            Self::None => false,
            Self::Accepted | Self::RateLimited => true,
        }
    }
}

/// A credential's usage reading and the grant read beside it.
struct UsageRead {
    reading: Reading,
    grants: GrantRead,
    refusal: UsageRefusal,
}

impl UsageRead {
    /// A reading this listing fetched no fresh figure for, with the grants
    /// its record holds.
    fn of(ctx: &mut Ctx, query: &UsageQuery<'_>, reading: Reading, refusal: UsageRefusal) -> Self {
        Self {
            reading,
            grants: claude_grants(ctx, query, None),
            refusal,
        }
    }
}

/// The account's usage: its fresh figure or live refusal, else a request
/// under the host-wide lock. A waiter can use the holder's result if it
/// belongs to the same credential. For Codex, the cache key proves that
/// association across renewal. Other stored logins use the file timestamp.
fn usage_reading(ctx: &mut Ctx, query: &UsageQuery<'_>) -> UsageRead {
    let path = query.key.path(&ctx.usage_dir);
    let harness = query.harness;
    let dir = query.key.dir;
    let record = |ctx: &mut Ctx| -> Option<(Reading, UsageRefusal)> {
        if !query.usage_login_unchanged(&path) {
            return None;
        }
        let record = query.key.read(&path)?;
        // Earlier accounts and the refresh lock can delay this read.
        let now = ctx.usage_now(harness);
        let figure_now = if harness == Harness::Codex {
            now
        } else {
            ctx.cache_snapshot(record.figure_at().unwrap_or(ctx.now))
        };
        match cache::figure(&record, harness, Some(ctx.serve_max_age), figure_now) {
            FigureRead::Served(figure) => {
                return Some((served(figure, "ok", String::new()), UsageRefusal::None));
            }
            FigureRead::Reset(reset) => ctx
                .notes
                .push(format!("usage-cache-reset account={dir} resets-at={reset}")),
            FigureRead::Miss => {}
        }
        let (refusal, age) = cache::refusal(&record, "usage", now)?;
        let evidence = refusal_evidence(&refusal);
        Some((
            refused_reading(ctx, &record, harness, &refusal, age, now),
            evidence,
        ))
    };
    if let Some((reading, refusal)) = record(ctx) {
        return UsageRead::of(ctx, query, reading, refusal);
    }
    let url = match harness {
        Harness::Claude => ctx.accounts.claude_usage_url.clone(),
        Harness::Copilot | Harness::Pi => COPILOT_CREDITS_URL.to_owned(),
        Harness::Codex => ctx.accounts.codex_usage_url.clone(),
    };
    let usage_dir = ctx.usage_dir.clone();
    let (read, notice) = cache::under_refresh_lock(&usage_dir, || {
        if let Some((reading, refusal)) = record(ctx) {
            return UsageRead::of(ctx, query, reading, refusal);
        }
        fetch(ctx, query, &url)
    });
    if let Some(notice) = notice {
        ctx.notes.push(notice);
    }
    read
}

/// Whether the credential file is newer than the record: a renewed login
/// makes the figure another login's.
fn credential_newer(harness: Harness, dir: &str, record: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let credential = modified(Path::new(&usage::credential_path(harness, dir)));
    match (credential, modified(record)) {
        (Some(credential), Some(record)) => credential > record,
        (_, _) => false,
    }
}

/// The epoch second of a controller-side sign-in renewal that can replace
/// a worker's expired copy. Codex ships its own `auth.json` to the worker.
/// Hosted Claude uses a separate setup token, Pi's store covers several
/// providers, and Copilot's config includes unrelated settings.
pub fn sign_in_renewed_at(harness: Harness, dir: &str) -> Option<u64> {
    if harness != Harness::Codex {
        return None;
    }
    // Codex App Server `account/read` gives current auth state without renewal history: https://learn.chatgpt.com/docs/app-server#authentication
    // Codex stamps the active login's `last_refresh` on sign-in and refresh: https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/login/src/auth/manager.rs#L1838-L1914
    #[derive(serde::Deserialize)]
    struct Refresh {
        last_refresh: String,
    }

    let auth = std::fs::read(usage::credential_path(harness, dir)).ok()?;
    if !auth.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let refresh: Refresh = serde_json::from_slice(&auth).ok()?;
    let stamp = refresh.last_refresh.parse::<jiff::Timestamp>().ok()?;
    u64::try_from(stamp.as_second()).ok()
}

fn declared_bearer(file: &Path) -> Result<String, &'static str> {
    // curl reads the bearer inside a quoted config value.
    String::from_utf8(usage::declared_token(file)?)
        .ok()
        .filter(|s| {
            s.bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
        })
        .ok_or("declared-token-invalid")
}

fn served(figure: Box<cache::Figure>, status: &str, detail: String) -> Reading {
    let figure = *figure;
    let (prior, rated_from) = spans(figure.prior, figure.rated_from, figure.fetched_at);
    Reading {
        status: status.to_owned(),
        detail,
        plan: String::new(),
        usage: Some(Usage::Body {
            body: figure.usage,
            fetched_at: figure.fetched_at,
        }),
        age: Some(figure.age),
        prior,
        rated_from,
        fall: figure.fall,
        refused_endpoint: None,
    }
}

/// A sample and the seconds from it to the sample after it.
type Span = Option<(Value, u64)>;

/// The record's anchor and the anchor before it as [`Reading`] carries
/// them, the figure stamped `figure_at`.
fn spans(
    prior: Option<cache::Prior>,
    rated_from: Option<cache::Prior>,
    figure_at: u64,
) -> (Span, Span) {
    let rated_from = rated_from
        .zip(prior.as_ref())
        .map(|(from, to)| (from.usage, to.fetched_at.saturating_sub(from.fetched_at)));
    let prior = prior.map(|p| (p.usage, figure_at.saturating_sub(p.fetched_at)));
    (prior, rated_from)
}

/// A recorded refusal can carry a retained figure or its age.
fn refused_reading(
    ctx: &Ctx,
    record: &cache::Record,
    harness: Harness,
    refusal: &Refusal,
    age: u64,
    now: u64,
) -> Reading {
    if refusal.status == "rate_limited"
        && let Some(figure) = backoff_figure(ctx, record, harness, now)
    {
        let mut reading = figure.reading(&refusal.detail);
        reading.refused_endpoint = Some("usage");
        return reading;
    }
    let status = if refusal.status == PLAN_ENDED {
        "refused"
    } else {
        &refusal.status
    };
    let mut reading = Reading::refused(status, refusal.detail.clone());
    reading.age = Some(age);
    reading.refused_endpoint = Some("usage");
    reading
}

enum BackoffFigure {
    Current(Box<cache::Figure>),
    Expired(u64),
}

impl BackoffFigure {
    fn reading(self, detail: &str) -> Reading {
        match self {
            Self::Current(figure) => served(
                figure,
                "rate_limited",
                format!("{detail}; these are the last figures it gave"),
            ),
            Self::Expired(age) => {
                let mut reading =
                    Reading::refused("rate_limited", format!("{detail}; usage figure expired"));
                reading.age = Some(age);
                reading
            }
        }
    }
}

fn backoff_figure(
    ctx: &Ctx,
    record: &cache::Record,
    harness: Harness,
    now: u64,
) -> Option<BackoffFigure> {
    let max_age = if ctx.codex_inventory(harness) {
        ctx.serve_max_age.min(FIVE_HOURS_S)
    } else {
        FIVE_HOURS_S
    };
    match cache::figure(record, harness, Some(max_age), now) {
        FigureRead::Served(figure) => Some(BackoffFigure::Current(figure)),
        // A figure retained by the operational backoff still avoids
        // immediately retrying the refused request.
        FigureRead::Miss if max_age < FIVE_HOURS_S => {
            match cache::figure(record, harness, Some(FIVE_HOURS_S), now) {
                FigureRead::Served(figure) => Some(BackoffFigure::Expired(figure.age)),
                FigureRead::Miss | FigureRead::Reset(_) => None,
            }
        }
        FigureRead::Miss | FigureRead::Reset(_) => None,
    }
}

/// A usage 429 can authorize succession. A 403 without a confirmed plan
/// end or a failed retry after a cold 429 only allows a folder lookup.
fn refusal_evidence(refusal: &Refusal) -> UsageRefusal {
    match (refusal.code.as_deref(), refusal.status.as_str()) {
        (Some("429"), "rate_limited") => UsageRefusal::RateLimited,
        (Some("403"), "refused") | (None, "unreachable" | "error") => UsageRefusal::Accepted,
        _ => UsageRefusal::None,
    }
}

/// Refresh the usage endpoint. The first 429 with no usable figure gets
/// one retry after at most five seconds. Publish only the terminal result:
/// a concurrent reader can serve the cache without taking the refresh lock.
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's one bounded wait before its one retry of a refused cold account, on the refusal's own window"
)]
fn fetch(ctx: &mut Ctx, query: &UsageQuery<'_>, url: &str) -> UsageRead {
    let request = || request(query.harness, url, query.token, query.account_id, false);
    let mut answer = request();
    let mut kept = None;
    let mut retry_until = None;
    if let Some(limited) = answer.as_ref().filter(|answer| answer.code == Some(429)) {
        kept = kept_429_figure(ctx, query);
        if kept.is_none() && !ctx.retry_spent {
            ctx.retry_spent = true;
            let window = refusal_window(limited.retry_after.as_deref());
            retry_until = Some(ctx.usage_now(query.harness).saturating_add(window));
            std::thread::sleep(Duration::from_secs(window.min(RETRY_WAIT_MAX_S)));
            answer = request();
        }
    }
    let unread = |ctx: &mut Ctx, status: &str, detail: String| {
        let mut reading = Reading::refused(status, detail);
        let mut evidence = UsageRefusal::None;
        if let Some(expires_at) = retry_until {
            let refusal = Refusal {
                endpoint: "usage".to_owned(),
                status: reading.status.clone(),
                code: None,
                detail: reading.detail.clone(),
                expires_at,
            };
            evidence = refusal_evidence(&refusal);
            remember_usage_refusal(ctx, query, refusal, true, None);
            reading.refused_endpoint = Some("usage");
        }
        UsageRead::of(ctx, query, reading, evidence)
    };
    let Some(answer) = answer else {
        let detail = if retry_until.is_some() {
            "usage query retry could not be run"
        } else {
            "usage query could not be run"
        };
        return unread(ctx, "unreachable", detail.to_owned());
    };
    if answer.code.is_some_and(|c| !(200..300).contains(&c)) {
        let (reading, evidence) =
            refused_answer(ctx, query, url, &answer, kept, retry_until.is_some());
        return UsageRead::of(ctx, query, reading, evidence);
    }
    if answer.body.is_empty() {
        return unread(
            ctx,
            "unreachable",
            format!(
                "usage query answered HTTP {} with no body",
                answer.code.unwrap_or(0)
            ),
        );
    }
    let Ok(usage @ Value::Object(_)) = serde_json::from_str::<Value>(&answer.body) else {
        return unread(
            ctx,
            "error",
            "usage response was not a JSON object".to_owned(),
        );
    };
    // Only the plain GET is known to carry the usage windows. Publish that
    // figure after saving the grant result so a waiter can see both.
    let observed_at = cache::LocalPlan::observed_at();
    let grants = claude_grants(ctx, query, Some(url));
    let written = remember_usage(ctx, query, usage.clone(), observed_at);
    let (prior, rated_from) = spans(written.prior, written.rated_from, written.fetched_at);
    let reading = Reading {
        status: "ok".to_owned(),
        detail: String::new(),
        plan: String::new(),
        usage: Some(Usage::Body {
            body: usage,
            fetched_at: written.fetched_at,
        }),
        age: Some(0),
        prior,
        rated_from,
        fall: written.fall,
        refused_endpoint: None,
    };
    UsageRead {
        reading,
        grants,
        refusal: UsageRefusal::None,
    }
}

fn remember_usage(
    ctx: &mut Ctx,
    query: &UsageQuery<'_>,
    usage: Value,
    observed_at: u64,
) -> cache::Record {
    let stamp =
        (query.plan.is_some() && cache::claude_usage_measured(&usage)).then_some(observed_at);
    if let Some(at) = stamp {
        observe_plan(ctx, query, at, None);
    }
    let fetched_at = if query.harness == Harness::Codex {
        ctx.usage_now(query.harness)
    } else {
        ctx.now
    };
    cache::write_figure_as(
        &query.key.path(&ctx.usage_dir),
        query.key,
        usage,
        fetched_at,
        stamp,
    )
}

fn observe_plan(ctx: &mut Ctx, query: &UsageQuery<'_>, at: u64, ended: Option<&str>) -> bool {
    if let Some(plan) = query.plan
        && let Err(cause) = plan.observe(at, ended)
    {
        ctx.notes.push(format!(
            "plan-evidence-unrecorded account={} cause={cause}",
            query.key.dir
        ));
        return false;
    }
    true
}

type GrantRead = Result<Vec<super::LimitReset>, String>;

fn claude_grants(ctx: &mut Ctx, query: &UsageQuery<'_>, refresh: Option<&str>) -> GrantRead {
    let harness = query.harness;
    let dir = query.key.dir;
    if harness != Harness::Claude {
        return Ok(Vec::new());
    }
    let path = query.key.grant_path(&ctx.usage_dir);
    // An ordinary usage refusal can rewrite its own record. The grant
    // record must still be checked against the credential independently.
    let record = (!query.credential_newer(&path))
        .then(|| query.key.read(&path))
        .flatten();
    let now = record
        .as_ref()
        .map_or(ctx.now, |record| ctx.cache_snapshot(record.fetched_at));
    if let Some((refusal, _)) = record
        .as_ref()
        .and_then(|record| cache::refusal(record, CLAUDE_GRANTS_ENDPOINT, now))
    {
        return Err(refusal.detail);
    }
    let Some(url) = refresh else {
        let record = record.ok_or_else(|| "no cached grant response for this login".to_owned())?;
        if let Some(refusal) = record
            .refusal
            .as_ref()
            .filter(|r| r.endpoint == CLAUDE_GRANTS_ENDPOINT)
        {
            return Err(format!("last grant read: {}", refusal.detail));
        }
        return match cache::figure(&record, harness, Some(ctx.serve_max_age), now) {
            FigureRead::Served(figure) => Ok(usage::claude_limit_resets(&figure.usage, now)),
            FigureRead::Miss | FigureRead::Reset(_) => {
                Err("cached grant response is stale".to_owned())
            }
        };
    };
    let (grants, written) = match grant_answer(url, query.token, ctx.now) {
        Ok(body) => (
            Ok(usage::claude_limit_resets(&body, ctx.now)),
            cache::write_grants(&path, query.key, body, ctx.now),
        ),
        Err(refusal) => (
            Err(refusal.detail.clone()),
            cache::write_refusal_keeping(&path, query.key, refusal, ctx.now, false, None),
        ),
    };
    if let Err(cause) = written {
        ctx.notes
            .push(format!("grant-cache-unwritten account={dir} cause={cause}"));
    }
    grants
}

fn grant_answer(url: &str, token: &str, now: u64) -> Result<Value, Refusal> {
    let failure = |status, code: Option<u16>, detail, retry_after| Refusal {
        endpoint: CLAUDE_GRANTS_ENDPOINT.to_owned(),
        status,
        code: code.map(|code| code.to_string()),
        detail,
        expires_at: now.saturating_add(refusal_window(retry_after)),
    };
    let Some(answer) = request(Harness::Claude, url, token, "", true) else {
        return Err(failure(
            "unreachable".to_owned(),
            None,
            "grant query could not be run".to_owned(),
            None,
        ));
    };
    if let Some(code) = answer.code.filter(|code| !(200..300).contains(code)) {
        return Err(failure(
            usage::refusal_status(code, "refused"),
            Some(code),
            format!("grant query refused with HTTP {code}"),
            answer.retry_after.as_deref(),
        ));
    }
    if let Ok(body) = serde_json::from_str::<Value>(&answer.body)
        && let program = &body["cedar_ember"]
        && (program["eligible"].as_bool() == Some(false)
            || (program["eligible"].as_bool() == Some(true) && program["grants"].is_array()))
        && program["ineligible_reason"].as_str() != Some("surface")
    {
        return Ok(json!({"cedar_ember": program}));
    }
    Err(failure(
        "error".to_owned(),
        answer.code,
        "grant query returned no readable grant program".to_owned(),
        None,
    ))
}

fn attach_grants(row: &mut Value, grants: GrantRead) {
    match grants {
        Ok(grants) if !grants.is_empty() => row["limit_resets"] = json!(grants),
        Err(cause) => {
            let detail = row["detail"].as_str().unwrap_or_default();
            row["detail"] = if detail.is_empty() {
                json!(cause)
            } else {
                json!(format!("{detail}; {cause}"))
            };
        }
        Ok(_) => {}
    }
}

/// The usage endpoint's answer for one account's credential, or `None`
/// where the request could not be run.
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's requests to the usage endpoint use the one runner under its tag, with the bearer on stdin"
)]
fn request(
    harness: Harness,
    url: &str,
    token: &str,
    account_id: &str,
    grants: bool,
) -> Option<usage::Answer> {
    let mut args: Vec<&str> = vec![
        "-s",
        "--max-time",
        "10",
        "-D",
        "-",
        "-w",
        "\n%{http_code}",
        url,
    ];
    let beta = format!("anthropic-beta: {CLAUDE_OAUTH_BETA}");
    let account = format!("chatgpt-account-id: {account_id}");
    let config = match harness {
        Harness::Claude => {
            args.extend(["-H", &beta]);
            if grants {
                args.extend([
                    "--get",
                    "--data",
                    "cedar_ember=1",
                    "--data",
                    "skip_spend=1",
                    "-H",
                    "x-app: cli",
                    "-A",
                    renewal::CLAUDE_TOKEN_UA,
                ]);
            }
            format!("header = \"Authorization: Bearer {token}\"\n")
        }
        Harness::Copilot | Harness::Pi => {
            args.extend(["-H", "Accept: application/json"]);
            format!("header = \"Authorization: token {token}\"\n")
        }
        Harness::Codex => {
            if !account_id.is_empty() {
                args.extend(["-H", &account]);
            }
            format!("header = \"Authorization: Bearer {token}\"\n")
        }
    };
    args.extend(["-K", "-"]);
    let out = host::run_tagged_fed(
        TAG,
        "curl",
        Path::new("curl"),
        "usage",
        &args,
        Place::default(),
        config.as_bytes(),
        REQUEST_BOUND,
    )
    .ok()
    .filter(|out| out.status.success())?;
    Some(usage::answer(&String::from_utf8_lossy(&out.stdout)))
}

/// An endpoint's refusal as the account's reading, recorded for its
/// window: a 401 or 403 the profile confirms as an ended plan reads
/// `plan_ended`, and a 429 is answered from the figure kept beside the
/// record while that figure is younger than five hours; with it, the
/// refusal evidence carried to credential selection.
fn refused_answer(
    ctx: &mut Ctx,
    query: &UsageQuery<'_>,
    url: &str,
    answer: &usage::Answer,
    kept: Option<BackoffFigure>,
    retried: bool,
) -> (Reading, UsageRefusal) {
    let harness = query.harness;
    let code = answer.code.unwrap_or(0);
    let mut status = usage::refusal_status(code, "refused");
    let mut detail = format!("usage query refused with HTTP {code}");
    let mut end_stamp = None;
    if harness == Harness::Claude
        && matches!(code, 401 | 403)
        && let Some(ended) = plan_ended(url, query.token)
    {
        status = PLAN_ENDED.to_owned();
        detail = ended;
        let at = cache::LocalPlan::observed_at();
        if !observe_plan(ctx, query, at, Some(&detail)) {
            end_stamp = Some(at);
        }
    }
    // For a declared token, a retry's server error leaves the initial 429
    // as evidence of acceptance, just as an unread retry does.
    let accepted_before_error = retried && query.key.is_declared() && status == "unreachable";
    let refusal = Refusal {
        endpoint: "usage".to_owned(),
        status: if status == PLAN_ENDED && end_stamp.is_none() {
            "refused".to_owned()
        } else {
            status.clone()
        },
        code: (!accepted_before_error).then(|| code.to_string()),
        detail: detail.clone(),
        expires_at: ctx
            .usage_now(harness)
            .saturating_add(refusal_window(answer.retry_after.as_deref())),
    };
    let evidence = if status == PLAN_ENDED {
        UsageRefusal::None
    } else {
        refusal_evidence(&refusal)
    };
    remember_usage_refusal(ctx, query, refusal, status != PLAN_ENDED, end_stamp);
    let mut reading = match kept {
        Some(figure) => figure.reading(&detail),
        None => Reading::refused(&status, detail),
    };
    reading.refused_endpoint = Some("usage");
    (reading, evidence)
}

fn keep_usage(query: &UsageQuery<'_>, path: &Path) -> bool {
    query.harness != Harness::Claude || query.usage_login_unchanged(path)
}

fn kept_429_figure(ctx: &Ctx, query: &UsageQuery<'_>) -> Option<BackoffFigure> {
    let path = query.key.path(&ctx.usage_dir);
    if !keep_usage(query, &path) {
        return None;
    }
    let record = query.key.read(&path)?;
    backoff_figure(ctx, &record, query.harness, ctx.usage_now(query.harness))
}

fn remember_usage_refusal(
    ctx: &mut Ctx,
    query: &UsageQuery<'_>,
    refusal: Refusal,
    keep: bool,
    end_stamp: Option<u64>,
) {
    let path = query.key.path(&ctx.usage_dir);
    let keep = keep && keep_usage(query, &path);
    if let Err(cause) =
        cache::write_refusal_keeping(&path, query.key, refusal, ctx.now, keep, end_stamp)
    {
        ctx.notes.push(format!(
            "refusal-unrecorded dir={} cause={cause}",
            ctx.usage_dir.display()
        ));
    }
}

/// Whether Claude's profile confirms an ended plan behind a usage 401 or
/// 403: a free organization whose subscription is canceled and no Max
/// account. The stored `subscriptionType` can survive cancellation and
/// auth status does not expose the subscription, so the profile is asked.
/// An unread or contradictory profile proves no cause.
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's one request to the Claude profile endpoint behind a usage refusal, `curl` as PATH finds it, through the one runner under its tag, the bearer on its stdin; it acts on nothing"
)]
fn plan_ended(usage_url: &str, token: &str) -> Option<String> {
    let base = usage_url.rsplit_once('/').map_or("", |(base, _)| base);
    let url = format!("{base}/profile");
    let beta = format!("anthropic-beta: {CLAUDE_OAUTH_BETA}");
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    let out = host::run_tagged_fed(
        TAG,
        "curl",
        Path::new("curl"),
        "profile",
        &[
            "-s",
            "--max-time",
            "10",
            "-D",
            "-",
            "-w",
            "\n%{http_code}",
            &url,
            "-H",
            &beta,
            "-K",
            "-",
        ],
        Place::default(),
        config.as_bytes(),
        REQUEST_BOUND,
    )
    .ok()
    .filter(|out| out.status.success())?;
    let answer = usage::answer(&String::from_utf8_lossy(&out.stdout));
    if !answer.code.is_some_and(|c| (200..300).contains(&c)) {
        return None;
    }
    let profile: Value = serde_json::from_str(&answer.body).ok()?;
    let org = profile.get("organization")?;
    let kind = org.get("organization_type")?.as_str()?;
    let status = org.get("subscription_status")?.as_str()?;
    let max = profile.pointer("/account/has_claude_max")?;
    (kind == "claude_free" && status == "canceled" && *max == Value::Bool(false))
        .then(|| format!("plan ended: {kind}, subscription {status}"))
}

// --- the row ----------------------------------------------------------------------------------

pub struct Emit<'a> {
    pub alias: &'a str,
    pub harness: Harness,
    pub dir: &'a str,
    pub through: &'a str,
    pub reading: Reading,
    pub words: Option<Map<String, Value>>,
}

fn buckets_of(harness: Harness, usage: &Usage, rounding: Rounding) -> Value {
    match usage {
        Usage::Body { body, .. } => usage::parse_body(harness, body, rounding),
        Usage::Provider(buckets) => buckets.clone(),
        Usage::Stated { used, granted } => {
            let pct = if used >= granted {
                100
            } else {
                (used * 100).div_ceil(*granted)
            };
            json!({
                "monthly_pct": pct,
                "credits": {"unit": "AIC", "unlimited": false, "used": used, "granted": granted,
                            "remaining": granted.saturating_sub(*used)},
                "unlimited": false,
                "resets": {"monthly": Value::Null},
            })
        }
    }
}

/// One account's record: the reading's windows, the binding window and
/// its rate against the record's anchor, the weekly wall a harness banner
/// stated held at 100 until its reset or a fall after it, and the owner's
/// words as flags.
pub fn emit(ctx: &Ctx, e: &Emit) -> Value {
    render(ctx, e).row
}

fn render(ctx: &Ctx, e: &Emit) -> RenderedRead {
    let Reading {
        status,
        detail,
        plan,
        usage,
        age,
        prior,
        rated_from,
        fall,
        refused_endpoint,
    } = &e.reading;
    let mut status = status.clone();
    let mut detail = detail.clone();
    let codex_inventory = ctx.codex_inventory(e.harness);
    let rounding = if codex_inventory {
        Rounding::Unrounded
    } else {
        Rounding::Rounded
    };
    let mut buckets = usage
        .as_ref()
        .map(|u| buckets_of(e.harness, u, rounding))
        .unwrap_or_else(|| json!({}));
    if codex_inventory && cache::consumed_reset(&buckets, ctx.usage_now(e.harness)).is_some() {
        buckets = json!({});
        detail = "usage figure crossed a limit reset".to_owned();
    }
    let mut has_figure = WINDOWS
        .iter()
        .chain([&super::SESSION])
        .any(|window| buckets[window.field].is_number());
    usage::utc_resets(&mut buckets);
    if status != PLAN_ENDED
        && (!codex_inventory || has_figure)
        && wall_overlay(ctx, e.dir, fall.as_ref(), &mut buckets)
            .and_then(|()| session_overlay(ctx, e.dir, &mut buckets))
            .is_err()
    {
        buckets = json!({});
        has_figure = false;
        status = "error".to_owned();
        detail = "wall record unreadable".to_owned();
    }
    let num = |key: &str| buckets.get(key).and_then(Value::as_f64);
    let windows = || {
        WINDOWS
            .iter()
            .chain(codex_inventory.then_some(&super::SESSION))
    };
    let known: Vec<f64> = windows().filter_map(|w| num(w.field)).collect();
    let credit_unit = buckets.pointer("/credits/unit").and_then(Value::as_str);
    if status == "ok" && known.is_empty() && credit_unit != Some("usd") {
        status = "no_usage_data".to_owned();
    }
    let measured = status == "ok" || status == "rate_limited";
    // The account's own reading binds on the windows every model spends:
    // the shared windows and the fullest model window with no label. A
    // labelled window stays in `model_buckets` for a judgement naming its
    // model, and `finish` names it where it walls that model.
    let shared_model = buckets
        .get("model_buckets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|b| super::every_model_spends(b["label"].as_str()))
        .filter_map(|b| Some((b["pct"].as_f64()?, b["resets_at"].clone())))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let binds = |w: &super::Window| {
        if w.bucket == super::MODEL {
            shared_model.as_ref().map(|(pct, _)| *pct)
        } else {
            num(w.field)
        }
    };
    let bound: Vec<f64> = windows().filter_map(binds).collect();
    let largest = bound.iter().cloned().fold(f64::MIN, f64::max);
    // A tie binds the longer window: the first at the largest figure.
    let bind = windows()
        .find(|w| binds(w) == Some(largest))
        .map(|w| w.bucket);
    let headroom = (measured && !bound.is_empty()).then_some(100.0 - largest);
    let resets = buckets.get("resets").cloned().unwrap_or_else(|| json!({}));
    let reset_of = |key: &str| resets.get(key).cloned().unwrap_or(Value::Null);
    let binding_bucket = if measured { bind } else { None };
    let binding_resets_at = match binding_bucket {
        Some(super::MODEL) => shared_model.map_or(Value::Null, |(_, reset)| reset),
        Some(bucket) => reset_of(bucket),
        None => Value::Null,
    };
    let retire_date = retire_date(ctx.accounts, e.alias, e.dir);
    let retired = retire_date
        .as_deref()
        .is_some_and(|d| d <= ctx.today.as_str());
    let codex_fetched_at = match usage {
        Some(Usage::Body { fetched_at, .. }) if e.harness == Harness::Codex => Some(*fetched_at),
        _ => None,
    };
    let age = if codex_inventory {
        *age
    } else {
        // The chooser reconstructs the sample time from the caller's snapshot.
        codex_fetched_at
            .map(|at| ctx.now.saturating_sub(at))
            .or(*age)
    };
    let credits = buckets.get("credits").filter(|c| !c.is_null()).map(|c| {
        let mut c = c.clone();
        let measured_at =
            codex_fetched_at.unwrap_or_else(|| ctx.now.saturating_sub(age.unwrap_or(0)));
        c["measured_at"] = json!(clock::iso_utc(measured_at));
        c
    });
    if status == "no_usage_data" && detail.is_empty() {
        detail = if codex_inventory {
            "authenticated, but the usage response carried no weekly or five-hour window"
        } else {
            "authenticated, but the usage response carried no weekly, monthly or model window"
        }
        .to_owned();
    }
    if e.harness == Harness::Codex
        && matches!(usage, Some(Usage::Body { .. }))
        && credits
            .as_ref()
            .is_some_and(|c| c["spend_control_reached"].is_null())
    {
        if !detail.is_empty() {
            detail.push_str("; ");
        }
        detail.push_str("spend_control unread");
    }
    let mut row = json!({
        "alias": e.alias,
        "harness": e.harness,
        "config_dir": e.dir,
        "retire_date": retire_date,
        "measured_through": e.through,
        "status": status,
        "refused_endpoint": refused_endpoint,
        "refreshable": false,
        "plan": if plan.is_empty() { Value::Null } else { Value::from(plan.as_str()) },
        "weekly_pct": num("weekly_pct"),
        "model_pct": num("model_pct"),
        "model_label": buckets.get("model_label").cloned().unwrap_or(Value::Null),
        "model_buckets": buckets.get("model_buckets").cloned().unwrap_or_else(|| json!([])),
        "monthly_pct": num("monthly_pct"),
        "session_5h_pct": num(super::SESSION.field),
        "credits": credits,
        "unlimited": buckets.get("unlimited") == Some(&Value::Bool(true)),
        "headroom_pct": headroom,
        "binding_bucket": binding_bucket,
        "binding_resets_at": binding_resets_at,
        "usage_age_s": age,
        "resets": {"weekly": reset_of("weekly"), "model": reset_of("model"),
                   "monthly": reset_of("monthly"), "session": reset_of(super::SESSION.bucket)},
        "detail": if detail.is_empty() { Value::Null } else { Value::from(detail.as_str()) },
        "excluded": excluded(ctx.accounts, e.alias, e.dir),
        "retired": retired,
    });
    if codex_inventory {
        row["plan"] = buckets["plan"].clone();
        row["available_full_resets"] = buckets["available_full_resets"].clone();
    }
    if matches!(ctx.view, View::Inventory) && e.harness == Harness::Claude {
        row["extra_usage"] = buckets["extra_usage"].clone();
    }
    if matches!(e.harness, Harness::Copilot | Harness::Pi) {
        row["credits_used"] = buckets.get("credits_used").cloned().unwrap_or(Value::Null);
    }
    if let Some(words) = &e.words {
        for (key, value) in words {
            row[key] = value.clone();
        }
    }
    binding_and_rate(&mut row, e.harness, prior.as_ref(), rated_from.as_ref());
    // Carried only while ahead, so a row with no spent window keeps the
    // shape every reader of it parses.
    if let Some(until) = buckets
        .get("session_spent_until")
        .and_then(Value::as_str)
        .filter(|s| clock::epoch_secs(s).is_some_and(|at| at > ctx.now))
    {
        row["session_spent_until"] = json!(until);
    }
    integral(&mut row);
    RenderedRead { row, has_figure }
}

/// The 5-hour window the harness's own session-limit report spent
/// ([`wall::session_wall_path`]), held as `session_spent_until` while its
/// reset is ahead; an unreadable record is the error, as
/// [`wall_overlay`]'s is.
fn session_overlay(ctx: &Ctx, dir: &str, buckets: &mut Value) -> Result<(), String> {
    let path = wall::session_wall_path(&ctx.account_state, dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let record: wall::AccountWall = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if record.config_dir != wall::canon(dir) || record.resets_at <= ctx.now {
        return Ok(());
    }
    if !buckets.is_object() {
        *buckets = json!({});
    }
    buckets["session_spent_until"] = json!(clock::iso_utc(record.resets_at));
    Ok(())
}

/// Every integral figure spelled as an integer, the form the record's
/// shell readers parse (`^[0-9]{1,3}$`) and the roster line prints.
fn integral(value: &mut Value) {
    match value {
        Value::Number(n) => {
            if let Some(f) = n.as_f64()
                && n.as_i64().is_none()
                && f.fract() == 0.0
                && f.abs() < 9.0e15
            {
                *value = Value::from(f as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(integral),
        Value::Object(map) => map.values_mut().for_each(integral),
        Value::Null | Value::Bool(_) | Value::String(_) => {}
    }
}

/// The weekly wall a harness banner stated for the account, held at 100
/// and resetting at the recorded reset while that reset is ahead: with no
/// record, a record naming another account or a reset already passed the
/// reading stands. A reading that shows room while the wall stands is no
/// evidence the wall is gone, since the record exists for the usage
/// endpoint that does not report it; a fall from a figure read at or after
/// the wall's sighting is, since only a reset lowers a weekly figure inside
/// its window. A record nobody can read is the error: a wall nobody can
/// read is no evidence the account has room.
fn wall_overlay(
    ctx: &Ctx,
    dir: &str,
    fall: Option<&cache::Fall>,
    buckets: &mut Value,
) -> Result<(), String> {
    let path = wall::account_wall_path(&ctx.account_state, dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let record: wall::AccountWall = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if record.config_dir != wall::canon(dir) || record.resets_at <= ctx.now {
        return Ok(());
    }
    // A record naming no sighting cannot order a fall after it.
    if let Some(seen) = record.seen_at
        && fall.is_some_and(|f| f.from_at >= seen)
    {
        return Ok(());
    }
    if !buckets.is_object() {
        *buckets = json!({});
    }
    buckets["weekly_pct"] = json!(100);
    if !buckets.get("resets").is_some_and(Value::is_object) {
        buckets["resets"] = json!({});
    }
    buckets["resets"]["weekly"] = json!(clock::iso_utc(record.resets_at));
    Ok(())
}

/// The binding window (`wall`) and the rate the record's anchor exposes.
/// The five-hour window has no rate because anchors advance on plan windows.
/// A plan rate needs two samples of a limited pool at least a minute apart
/// with a rise greater than [`ROUNDING_STEP`]. The prior's window must match
/// the current bucket, carry no label as the rated one does ([`render`]),
/// and reset within five minutes. A
/// figure within that step of the anchor reads the rate the record last
/// measured on the same window, `rated_from` to the anchor, its age the
/// anchor's, where that pair measures one and its own prediction stands: a
/// held rate whose span since the anchor predicts a rise of more than two
/// steps, where none past one came, is a stopped burn, and reads none.
fn binding_and_rate(
    row: &mut Value,
    harness: Harness,
    prior: Option<&(Value, u64)>,
    rated_from: Option<&(Value, u64)>,
) {
    row["usage_rate_state"] = json!("one-sample");
    row["usage_rate_pct_per_min"] = Value::Null;
    row["projected_wall_minutes"] = Value::Null;
    let ended = row["status"] == json!(PLAN_ENDED);
    let measured = matches!(row["status"].as_str(), Some("ok" | "rate_limited"));
    let headroom = row["headroom_pct"].as_f64();
    let bucket = row["binding_bucket"].as_str().map(str::to_owned);
    let binding: Option<(String, f64, Value)> = match (ended, headroom, bucket) {
        (true, _, _) => Some(("plan".to_owned(), 100.0, Value::Null)),
        (false, Some(headroom), Some(bucket)) if measured => {
            Some((bucket, 100.0 - headroom, row["binding_resets_at"].clone()))
        }
        (false, _, _) => None,
    };
    let Some((bucket, pct, resets_at)) = binding else {
        row["wall"] = Value::Null;
        return;
    };
    row["wall"] = json!(pct);
    row["binding_bucket"] = json!(bucket);
    row["binding_resets_at"] = resets_at.clone();
    if bucket == super::SESSION.bucket {
        return;
    }
    // The judged window's figure in an earlier sample, and whether that
    // sample is an unlimited pool.
    let figure_in = |sample: &Value| -> (Option<f64>, bool) {
        let mut prior_buckets = usage::parse_body(harness, sample, Rounding::Rounded);
        usage::utc_resets(&mut prior_buckets);
        let candidates: Vec<(Option<f64>, Value)> = if bucket == super::MODEL {
            prior_buckets["model_buckets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| super::every_model_spends(b["label"].as_str()))
                .map(|b| (b["pct"].as_f64(), b["resets_at"].clone()))
                .collect()
        } else {
            let key = WINDOWS
                .iter()
                .find(|w| w.bucket == bucket)
                .map_or("", |w| w.field);
            vec![(
                prior_buckets[key].as_f64(),
                prior_buckets["resets"][bucket.as_str()].clone(),
            )]
        };
        let pct = candidates
            .iter()
            .find(|(_, reset)| same_reset(reset, &resets_at))
            .and_then(|(p, _)| *p);
        (pct, prior_buckets["unlimited"] == json!(true))
    };
    // An unlimited pool reads 0 percent used, so a pair with an unlimited
    // side measures the switch, not a spend.
    let unlimited_now = row["unlimited"] == json!(true);
    let ((prior_pct, unlimited), elapsed) =
        prior.map_or(((None, unlimited_now), 0), |(s, secs)| {
            let (pct, unlimited) = figure_in(s);
            ((pct, unlimited || unlimited_now), *secs)
        });
    // Compare on the scale the cache uses to displace a plan anchor.
    let rated_pct = if harness == Harness::Codex {
        usage::codex_rounded_pct(pct)
    } else {
        pct
    };
    let delta = prior_pct.map(|p| rated_pct - p);
    let mut state = rate_state(delta, elapsed, unlimited);
    let mut rated = delta.filter(|_| state == "measured").map(|d| (d, elapsed));
    // Within one step of the anchor the figure measures nothing new, so the
    // rate last measured on this window stands rather than the set burn.
    if !unlimited
        && delta.is_some_and(|d| (0.0..=ROUNDING_STEP).contains(&d))
        && let Some((from, span)) = rated_from
    {
        let (from_pct, from_unlimited) = figure_in(from);
        let kept = from_pct.zip(prior_pct).map(|(from, to)| to - from);
        let unrefuted =
            kept.is_some_and(|k| k * elapsed as f64 <= 2.0 * ROUNDING_STEP * *span as f64);
        if rate_state(kept, *span, from_unlimited) == "measured" && unrefuted {
            state = "measured";
            rated = kept.map(|d| (d, *span));
        }
    }
    row["usage_rate_state"] = json!(state);
    if let Some((d, elapsed)) = rated {
        row["usage_rate_pct_per_min"] = json!(d * 60.0 / elapsed as f64);
        row["projected_wall_minutes"] = json!(((100.0 - pct) * elapsed as f64 / (d * 60.0)).ceil());
    }
}

/// The rate state of a rise `delta` over `elapsed` seconds.
fn rate_state(delta: Option<f64>, elapsed: u64, unlimited: bool) -> &'static str {
    match delta {
        _ if unlimited => "unlimited",
        None => "one-sample",
        Some(_) if elapsed < 60 => "samples-too-close",
        Some(d) if d <= 0.0 => "not-increasing",
        Some(d) if d <= ROUNDING_STEP => "within-rounding",
        Some(_) => "measured",
    }
}

/// The row's verdict and pool: its own reading judged against
/// `AGENT_RUNTIME_ACCOUNT_MAX_PCT` by the judge's rule ([`Reads`]), its
/// figures restated where a grant or a Codex balance is what it spends,
/// and, where its windows decide the verdict, each labelled model window
/// at or past that bound ([`super::AccountRow::walled_models`]).
pub fn finish(ctx: &Ctx, row: &mut Value, pool: &str) {
    row["pool"] = json!(pool);
    row["verdict"] = json!("unmeasured");
    let Some(parsed) = AccountRow::parse(row, ctx.accounts) else {
        return;
    };
    let monthly = MonthlyRoom::read(&parsed, ctx.now);
    if let Some(paced) = monthly.and_then(|monthly| monthly.paced) {
        row["paced_headroom_pct"] = super::figure(paced);
    }
    let wall = if monthly.is_some() && parsed.binding_bucket.as_deref() == Some(MONTHLY) {
        super::plan_windows(&parsed, None, false)
            .into_iter()
            .filter(|window| window.bucket != MONTHLY)
            .map(|window| window.pct)
            .max_by(f64::total_cmp)
    } else {
        row["wall"].as_f64()
    };
    let grant = grant(&parsed, ctx.accounts.cloud_credit_floor as f64, ctx.now);
    let max = f64::from(ctx.accounts.max_pct);
    let reads = Reads::of(
        &parsed,
        wall,
        max,
        grant.as_ref(),
        ctx.accounts.codex_credit_floor as f64,
        monthly.map(|monthly| monthly.verdict(max)),
    );
    row["verdict"] = json!(reads.verdict());
    // Carried only while the windows decide the verdict and one is walled:
    // the judge answers a grant, a credit balance or an ended plan on that
    // alone, whatever a model window reads, and a row with none keeps the
    // shape every reader of it parses. Each window keeps its reset, which
    // the watch schedules a reading at.
    let walled: Vec<Value> = parsed
        .model_buckets
        .iter()
        .filter(|_| matches!(reads, Reads::Wall(_)))
        .filter(|bucket| bucket.pct >= max)
        .filter(|bucket| !super::every_model_spends(bucket.label.as_deref()))
        .map(|bucket| {
            json!({"label": bucket.label, "pct": super::figure(bucket.pct),
                   "resets_at": bucket.resets_at})
        })
        .collect();
    if parsed.measured() && !walled.is_empty() {
        row[super::WALLED_MODELS] = json!(walled);
    }
    match (reads, grant) {
        (Reads::Grant(verdict), Some(grant)) => {
            if let Some(share) = grant.share {
                row["headroom_pct"] = json!(share);
                integral(&mut row["headroom_pct"]);
                row["binding_bucket"] = json!("credits");
                row["binding_resets_at"] = Value::Null;
            }
            if verdict != "room" {
                row["refusal"] = json!({"cause": pool, "retry_at": Value::Null});
            }
        }
        (Reads::Credits, _) if !ctx.codex_inventory(parsed.harness) => {
            row["binding_bucket"] = json!("credits");
            row["usage_rate_state"] = json!("credits");
            row["usage_rate_pct_per_min"] = Value::Null;
            row["projected_wall_minutes"] = Value::Null;
        }
        (Reads::PlanEnded | Reads::Grant(_) | Reads::Credits | Reads::Wall(_), _) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{FleetFacts, Naming, PickAnswer, PickRequest, pick};
    use crate::controller::views::{Caller, Seat};
    use crate::settings::Judged;

    #[test]
    fn a_file_outside_the_copied_sign_in_proves_no_renewal() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().to_str().unwrap();
        for harness in [Harness::Claude, Harness::Copilot, Harness::Pi] {
            std::fs::write(usage::credential_path(harness, dir), "{}").unwrap();
            assert_eq!(sign_in_renewed_at(harness, dir), None, "{harness:?}");
        }
    }

    #[test]
    fn claude_renews_before_expiry_even_with_cached_usage_and_keeps_backoff() {
        struct TestClock(Instant, std::sync::Mutex<u64>);
        impl clock::Clock for TestClock {
            fn now(&self) -> Instant {
                self.0
            }

            fn wall(&self) -> std::time::SystemTime {
                UNIX_EPOCH + Duration::from_secs(*self.1.lock().unwrap())
            }

            fn sleep(&self, _: Duration) {
                panic!("fixture must not sleep")
            }
        }
        let now = 1_800_000_000;
        let timer = TestClock(clock::Clock::now(&clock::SystemClock), now.into());
        let set_wall = |offset| *timer.1.lock().unwrap() = now + offset;
        let refuse = |_: &AccountSettings, _: &Path, harness, _: &str, requested_at| {
            assert_eq!(harness, Harness::Claude);
            match requested_at - now {
                20 => set_wall(40),
                590 => set_wall(610),
                offset => panic!("unexpected renewal at +{offset}s"),
            }
            Err(renewal::Refused {
                status: "expired".to_owned(),
                code: Some(400),
                retry_after: Some("550".to_owned()),
                cause: "synthetic token refusal".to_owned(),
            })
        };
        let mut settings = super::super::tests::settings();
        settings.usage_ttl = 300;
        settings.claude_usage_url = "invalid://fixture".to_owned();
        let accounts = Judged::of("accounts", Ok(settings));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = Judged::of("state", Ok(root.clone()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let settings = accounts.get().unwrap();
        let mut ctx = Ctx::with_time(
            &env,
            &settings,
            ReadTime {
                snapshot: now,
                clock: &timer,
            },
        )
        .unwrap();
        let account = Found {
            harness: Harness::Claude,
            dir: root.to_str().unwrap().to_owned(),
            configured: true,
        };
        let dir = &account.dir;
        std::fs::write(
            usage::credential_path(Harness::Claude, dir),
            json!({"claudeAiOauth": {
                "accessToken": "fixture-access", "refreshToken": "fixture-refresh",
                "expiresAt": (now + 610) * 1000,
            }})
            .to_string(),
        )
        .unwrap();
        let key = cache::Key::stored("claude", dir);
        let path = key.path(&ctx.usage_dir);
        std::fs::create_dir_all(&ctx.usage_dir).unwrap();
        let figure = json!({"seven_day": {"utilization": 42}});
        cache::write_figure_as(&path, key, figure.clone(), now, None);

        set_wall(20);
        ctx.confined = true;
        ctx.renew = &|_, _, _, _, _| panic!("confined tool tried an early renewal");
        assert_eq!(measure(&mut ctx, &account, None)["status"], "ok");

        ctx.confined = false;
        ctx.renew = &refuse;
        let row = measure(&mut ctx, &account, None);
        assert_eq!(
            (row["status"].as_str(), &row["weekly_pct"]),
            (Some("ok"), &json!(42))
        );
        assert!(
            ctx.notes
                .iter()
                .any(|n| n.contains("synthetic token refusal"))
        );
        let log = std::fs::read_to_string(root.join("renewal.log")).unwrap();
        assert!(
            log.lines().any(|line| line.contains(&format!(
                " account={dir} by=listing outcome=refused status=expired code=400 "
            ))),
            "{log}"
        );

        ctx.now = now + 580;
        cache::write_figure_as(&path, key, figure, ctx.now, None);
        set_wall(589);
        ctx.renew =
            &|_, _, _, _, _| panic!("token backoff ended before the reply's window elapsed");
        assert_eq!(measure(&mut ctx, &account, None)["status"], "ok");

        set_wall(590);
        ctx.renew = &refuse;
        let expired = measure(&mut ctx, &account, None);
        assert_eq!(ctx.renewal_now(Harness::Claude), now + 610);
        assert_eq!(ctx.usage_now(Harness::Claude), now + 580);
        assert_eq!(expired["status"], "expired");
        assert_eq!(expired["refused_endpoint"], "token");
        assert!(expired["weekly_pct"].is_null());
    }

    #[test]
    fn codex_inventory_checks_cache_age_when_the_account_is_read() {
        let now = 1_800_000_000;
        let mut accounts = super::super::tests::settings();
        accounts.usage_ttl = 300;
        accounts.usage_max_age = 0;
        accounts.codex_usage_url = ":".to_owned();
        let accounts = Judged::of("accounts", Ok(accounts));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = Judged::of("state", Ok(root.clone()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let settings = accounts.get().unwrap();
        let mut ctx = Ctx::new(&env, &settings, now).unwrap();
        ctx.view = View::Inventory;
        ctx.codex_started_at = Duration::from_secs(now);
        ctx.started -= Duration::from_secs(10);
        let account = root.join(".codex");
        let dir = account.to_str().unwrap();
        let query = UsageQuery {
            harness: Harness::Codex,
            key: cache::Key::codex(dir, [1; 32]),
            token: "fixture",
            account_id: "",
            renewed: false,
            plan: None,
        };
        let path = query.key.path(&ctx.usage_dir);
        let body = json!({
            "rate_limit": {"primary_window": {
                "used_percent": 42, "limit_window_seconds": 604_800, "reset_at": now + 86_400
            }},
            "credits": {"has_credits": true, "balance": "6000"},
        });
        cache::write_figure_as(&path, query.key, body.clone(), now - 295, None);
        cache::write_refusal_keeping(
            &path,
            query.key,
            Refusal {
                endpoint: "usage".to_owned(),
                status: "refused".to_owned(),
                code: Some("403".to_owned()),
                detail: String::new(),
                expires_at: now + 120,
            },
            now,
            true,
            None,
        )
        .unwrap();
        let read = usage_reading(&mut ctx, &query);
        assert!(read.reading.usage.is_none());
        assert_eq!(read.refusal, UsageRefusal::Accepted);

        let fetched_at = now - 100;
        cache::write_figure_as(&path, query.key, body.clone(), fetched_at, None);
        let read_row = |ctx: &mut Ctx, view| {
            ctx.view = view;
            let read = usage_reading(ctx, &query);
            emit(
                ctx,
                &Emit {
                    alias: "codex",
                    harness: Harness::Codex,
                    dir,
                    through: "local",
                    reading: read.reading,
                    words: None,
                },
            )
        };
        let inventory = read_row(&mut ctx, View::Inventory);
        assert!(
            inventory["usage_age_s"]
                .as_u64()
                .is_some_and(|age| age >= 110)
        );
        assert_eq!(
            inventory["credits"]["measured_at"],
            json!(clock::iso_utc(fetched_at))
        );
        let pick = View::Pick {
            local_usage: LocalUsage::All,
            use_declared_tokens: false,
        };
        for view in [View::Roster, pick] {
            let row = read_row(&mut ctx, view);
            assert_eq!(row["usage_age_s"], 100);
        }

        ctx.codex_started_at += Duration::from_secs(30);
        ctx.started -= Duration::from_secs(300);
        remember_usage(&mut ctx, &query, body, 0);
        let observed_at = query.key.read(&path).unwrap().fetched_at;
        assert!(observed_at >= now + 340);
        for view in [View::Inventory, View::Roster, pick] {
            let row = read_row(&mut ctx, view);
            assert_eq!(row["status"], "ok");
            assert_eq!(
                row["credits"]["measured_at"],
                json!(clock::iso_utc(observed_at))
            );
        }
    }

    #[test]
    fn a_confirmed_plan_end_survives_credential_changes_and_backoff_until_measured_recovery() {
        #[derive(Clone, Copy)]
        enum CredentialCase {
            Declared(&'static str),
            Stored(&'static str),
            MissingDeclared,
            MissingStored,
            UnreadableStored,
        }
        use CredentialCase::*;

        let now = 1_800_000_000;
        let harness = Harness::Claude;
        let settings = super::super::tests::settings();
        let accounts = Judged::of("accounts", Ok(settings.clone()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        for (case, before, after, expires_at) in [
            (
                "unchanged, expired backoff",
                Declared("first"),
                Declared("first"),
                now,
            ),
            (
                "rotated, live backoff",
                Declared("first"),
                Declared("next"),
                now + REFUSAL_WINDOW_S,
            ),
            (
                "declared to stored",
                Declared("first"),
                Stored("first"),
                now + REFUSAL_WINDOW_S,
            ),
            (
                "stored to declared",
                Stored("first"),
                Declared("first"),
                now + REFUSAL_WINDOW_S,
            ),
            (
                "empty declared token",
                Declared("first"),
                Declared(""),
                now + REFUSAL_WINDOW_S,
            ),
            (
                "missing declared token",
                Stored("first"),
                MissingDeclared,
                now + REFUSAL_WINDOW_S,
            ),
            (
                "missing stored login",
                Stored("first"),
                MissingStored,
                now + REFUSAL_WINDOW_S,
            ),
            (
                "unreadable stored login",
                Declared("first"),
                UnreadableStored,
                now + REFUSAL_WINDOW_S,
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let account = root.join(".4claude");
            std::fs::create_dir(&account).unwrap();
            let token_file = root.join("declared-token");
            let login_file = account.join(".credentials.json");
            let dir = account.to_str().unwrap();
            let select = |credential| match credential {
                Declared(_) | MissingDeclared => Some(token_file.as_path()),
                Stored(_) | MissingStored | UnreadableStored => None,
            };
            let remove_if_present = |file: &Path| match std::fs::remove_file(file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("{file:?}: {error}"),
            };
            let plant = |credential| match credential {
                Declared(token) => std::fs::write(&token_file, token).unwrap(),
                Stored(token) => std::fs::write(
                    &login_file,
                    json!({"claudeAiOauth":{"accessToken":token}}).to_string(),
                )
                .unwrap(),
                MissingDeclared => remove_if_present(&token_file),
                MissingStored => remove_if_present(&login_file),
                UnreadableStored => std::fs::write(&login_file, "{").unwrap(),
            };
            plant(before);
            let state = Judged::of("state", Ok(root.clone()));
            let env = Env {
                accounts: &accounts,
                account_state: &state,
                home: None,
                copilot_home: None,
                controller_preference: "",
                account_tokens: &tokens,
            };
            let mut ctx = Ctx::new(&env, &settings, now).unwrap();
            let usage_dir = ctx.usage_dir.clone();
            let local_plan = cache::LocalPlan::new(&usage_dir, dir);
            let query = |credential| {
                let token = match credential {
                    Declared(token) | Stored(token) => token,
                    MissingDeclared | MissingStored | UnreadableStored => {
                        panic!("{case}: no token")
                    }
                };
                UsageQuery {
                    harness,
                    key: usage_key(harness, dir, select(credential), token, None),
                    token,
                    account_id: "",
                    renewed: false,
                    plan: Some(&local_plan),
                }
            };
            let prior = query(before);
            let prior_path = prior.key.path(&usage_dir);
            cache::write_refusal_keeping(
                &prior_path,
                prior.key,
                Refusal {
                    endpoint: "usage".to_owned(),
                    status: "plan_ended".to_owned(),
                    code: Some("403".to_owned()),
                    detail: "profile confirmed the subscription was canceled".to_owned(),
                    expires_at,
                },
                now - 1,
                true,
                None,
            )
            .unwrap();

            let found = Found {
                harness,
                dir: dir.to_owned(),
                configured: true,
            };
            let caller = Caller {
                account: Some(dir.to_owned()),
                ..Caller::default()
            };
            let check = |ctx: &mut Ctx, credential, ended| {
                let mut raw = measure(ctx, &found, select(credential));
                finish(ctx, &mut raw, "plan");
                let row = AccountRow::parse(&raw, &settings).unwrap();
                let mut choose = |req: &PickRequest| {
                    pick(
                        std::slice::from_ref(&row),
                        req,
                        Naming::Judge,
                        &FleetFacts::default(),
                        &settings,
                        &tokens,
                        ctx.now,
                    )
                };
                let named = PickRequest {
                    lane: Some(dir.to_owned()),
                    projected: true,
                    ..PickRequest::new(harness)
                };
                let account = caller.own_account(harness, &mut choose, 5, ctx.now);
                assert_eq!(row.plan_ended(), ended, "{case}: {raw}");
                if ended {
                    assert!(
                        matches!(choose(&named), PickAnswer::Walled(_)),
                        "{case}: {raw}"
                    );
                    assert!(
                        matches!(
                            choose(&PickRequest {
                                for_overseer: true,
                                ..PickRequest::new(harness)
                            }),
                            PickAnswer::None { fallback: None, .. }
                        ),
                        "{case}: {raw}"
                    );
                    assert_eq!(
                        row.leaving(&super::super::today(ctx.now)),
                        Some("plan_ended"),
                        "{case}"
                    );
                    assert_eq!(account.seat, Seat::Leaving("plan_ended"), "{case}");
                } else {
                    assert!(
                        matches!(choose(&named), PickAnswer::Lane(_)),
                        "{case}: {raw}"
                    );
                    assert_eq!(account.seat, Seat::Room, "{case}");
                }
            };

            match after {
                Declared(token) | Stored(token) if !token.is_empty() => {
                    let mut first_ctx = Ctx::new(&env, &settings, now - 1).unwrap();
                    check(&mut first_ctx, before, true);
                    plant(after);
                    let renewed = query(after);
                    let record = renewed.key.read(&renewed.key.path(&usage_dir));
                    assert!(
                        record
                            .as_ref()
                            .is_none_or(|r| cache::refusal(r, "usage", now).is_none()),
                        "{case}"
                    );
                    refused_answer(
                        &mut ctx,
                        &renewed,
                        "",
                        &usage::Answer {
                            code: Some(429),
                            retry_after: None,
                            body: String::new(),
                        },
                        None,
                        false,
                    );
                }
                _ => plant(after),
            }
            check(&mut ctx, after, true);

            let restored = if select(after).is_some() {
                Declared("restored")
            } else {
                Stored("restored")
            };
            plant(restored);
            let restored_query = query(restored);
            remember_usage(&mut ctx, &restored_query, json!({}), now * 1_000_000_000);
            check(&mut ctx, restored, true);
            remember_usage(
                &mut ctx,
                &restored_query,
                json!({"seven_day": {"utilization": 20}}),
                now * 1_000_000_000 + 1,
            );
            check(&mut ctx, restored, false);
        }
    }

    #[test]
    fn controller_walk_uses_folder_login_when_declared_usage_is_refused() {
        use super::super::{self as accounts, PickRequest, walk};

        /// The folder login's usage record.
        #[derive(Clone, Copy, Debug)]
        enum Folder {
            Fresh,
            Stale,
            Kept {
                age: u64,
            },
            Wall {
                fell: bool,
            },
            /// A live 429 and no figure.
            Refused,
            /// A 403 the profile confirmed as an ended plan.
            Ended,
        }
        /// The walk's answer for the account; `causes`: its skipped
        /// detail names each reading's own refusal.
        #[derive(Clone, Copy)]
        enum Expect {
            Room,
            KeptUnmeasured,
            None { reason: &'static str, causes: bool },
        }
        #[derive(Clone, Copy, Debug)]
        enum Declared {
            Cached(Option<u16>, &'static str),
            Http503 { retried: bool },
        }
        let declared_403 = Declared::Cached(Some(403), "refused");
        let declared_429 = Declared::Cached(Some(429), "rate_limited");
        let declared_401 = Declared::Cached(Some(401), "refused");
        let retry_failed = Declared::Cached(None, "unreachable");
        let stale_age = 4 * 3600;
        let stale_successor = if cfg!(target_os = "linux") {
            Expect::KeptUnmeasured
        } else {
            Expect::None {
                reason: "unmeasured",
                causes: false,
            }
        };
        let cases = [
            (declared_403, Folder::Fresh, Expect::Room),
            (declared_429, Folder::Fresh, Expect::Room),
            (retry_failed, Folder::Fresh, Expect::Room),
            (
                Declared::Http503 { retried: true },
                Folder::Fresh,
                Expect::Room,
            ),
            (
                Declared::Http503 { retried: false },
                Folder::Fresh,
                Expect::None {
                    reason: "unmeasured",
                    causes: false,
                },
            ),
            (
                declared_401,
                Folder::Fresh,
                Expect::None {
                    reason: "unmeasured",
                    causes: false,
                },
            ),
            (
                declared_403,
                Folder::Refused,
                Expect::None {
                    reason: "unmeasured",
                    causes: true,
                },
            ),
            (
                retry_failed,
                Folder::Refused,
                Expect::None {
                    reason: "unmeasured",
                    causes: true,
                },
            ),
            (
                declared_403,
                Folder::Kept { age: stale_age },
                Expect::None {
                    reason: "unmeasured",
                    causes: true,
                },
            ),
            (declared_429, Folder::Stale, stale_successor),
            (declared_429, Folder::Kept { age: 360 }, Expect::Room),
            (
                Declared::Http503 { retried: true },
                Folder::Stale,
                Expect::None {
                    reason: "unmeasured",
                    causes: false,
                },
            ),
            (declared_429, Folder::Wall { fell: true }, Expect::Room),
            (
                declared_429,
                Folder::Wall { fell: false },
                Expect::None {
                    reason: "walled",
                    causes: false,
                },
            ),
            (
                declared_429,
                Folder::Ended,
                Expect::None {
                    reason: "walled",
                    causes: false,
                },
            ),
        ];
        let now = clock::epoch_secs("2026-11-29T23:00:00Z").unwrap();
        for (declared, folder_state, expect) in cases {
            let root = tempfile::tempdir().unwrap();
            let project = root.path().canonicalize().unwrap();
            let home = project.join(".claude");
            std::fs::create_dir(&home).unwrap();
            std::fs::write(
                home.join(".credentials.json"),
                r#"{"claudeAiOauth":{"accessToken":"folder","subscriptionType":"max"}}"#,
            )
            .unwrap();
            let file = project.join("declared.token");
            std::fs::write(&file, "declared\n").unwrap();
            let dir = home.to_str().unwrap();
            let state_dir = project.join("state");
            let state = Judged::of("state", Ok(state_dir.clone()));
            let tokens = Judged::of("tokens", Ok(vec![(dir.to_owned(), file.clone())]));
            let mut settings = accounts::tests::settings();
            settings.account_dirs.push(dir.to_owned());
            if matches!(folder_state, Folder::Stale) {
                settings.usage_max_age = FIVE_HOURS_S;
            }
            let settings = Judged::of("accounts", Ok(settings));
            let env = Env {
                accounts: &settings,
                account_state: &state,
                home: None,
                copilot_home: None,
                controller_preference: "",
                account_tokens: &tokens,
            };
            // These are the records left by the two usage requests. The
            // declared credential has a live refusal and no kept figure.
            let usage_dir = state_dir.join("usage");
            let folder_key = usage_key(Harness::Claude, dir, None, "folder", None);
            let declared_key = usage_key(Harness::Claude, dir, Some(&file), "declared", None);
            let refuse = |key: cache::Key, code: Option<u16>, status: &str, detail: &str| {
                let refusal = Refusal {
                    endpoint: "usage".to_owned(),
                    status: status.to_owned(),
                    code: code.map(|code| code.to_string()),
                    detail: detail.to_owned(),
                    expires_at: now + REFUSAL_WINDOW_S,
                };
                cache::write_refusal_keeping(&key.path(&usage_dir), key, refusal, now, true, None)
                    .unwrap();
            };
            let figure = |at: u64, weekly: u64| {
                cache::write_figure_as(
                    &folder_key.path(&usage_dir),
                    folder_key,
                    json!({
                        "seven_day": {"utilization": weekly, "resets_at": "2026-12-02T00:00:00Z"},
                        "five_hour": {"utilization": 80, "resets_at": "2026-11-30T00:00:00Z"},
                    }),
                    at,
                    None,
                );
            };
            match declared {
                Declared::Cached(code, status) => {
                    refuse(declared_key, code, status, "declared-refusal");
                }
                Declared::Http503 { retried } => {
                    let accounts = settings.get().unwrap();
                    let mut ctx = Ctx::new(&env, &accounts, now).unwrap();
                    let local_plan = cache::LocalPlan::new(&usage_dir, dir);
                    let query = UsageQuery {
                        harness: Harness::Claude,
                        key: declared_key,
                        token: "declared",
                        account_id: "",
                        renewed: false,
                        plan: Some(&local_plan),
                    };
                    let answer = usage::answer("HTTP/1.1 503 Service Unavailable\r\n\r\n{}\n503");
                    let (reading, evidence) = refused_answer(
                        &mut ctx,
                        &query,
                        &accounts.claude_usage_url,
                        &answer,
                        None,
                        retried,
                    );
                    assert_eq!(reading.status, "unreachable", "{declared:?}");
                    assert_eq!(
                        evidence,
                        if retried {
                            UsageRefusal::Accepted
                        } else {
                            UsageRefusal::None
                        },
                        "{declared:?}"
                    );
                }
            }
            match folder_state {
                Folder::Fresh => figure(now, 20),
                Folder::Stale => figure(now - stale_age, 20),
                Folder::Kept { age } => {
                    figure(now - age, 20);
                    refuse(folder_key, Some(429), "rate_limited", "folder-refusal");
                }
                Folder::Wall { fell } => {
                    wall::record_account_wall(
                        &state_dir,
                        &wall::AccountWallWrite {
                            config_dir: dir.to_owned(),
                            reset: clock::epoch_secs("2026-12-02T00:00:00Z"),
                            now,
                            first_seen: now - 60,
                            banner: "429 You've hit your weekly limit · resets Dec 2, 12am (UTC)"
                                .to_owned(),
                            channel: wall::WallChannel::Row,
                        },
                    )
                    .unwrap()
                    .expect("the weekly wall was recorded");
                    if fell {
                        figure(now - 30, 100);
                    }
                    figure(now, 20);
                }
                Folder::Refused => refuse(folder_key, Some(429), "rate_limited", "folder-refusal"),
                Folder::Ended => refuse(folder_key, Some(403), "plan_ended", "folder-ended"),
            }
            let walked = walk::walk(
                &env,
                walk::Ground {
                    host: &mut |_, _, _| {
                        Ok(walk::Hosted::Judge {
                            host: None,
                            launch: None,
                        })
                    },
                    pick: &mut |req: &PickRequest, _| {
                        accounts::here::pick(&env, &project, None, req, Naming::Judge, None, now)
                            .unwrap()
                    },
                    controller_launch: None,
                },
                &walk::WalkRequest {
                    scope: walk::Scope::Overseer,
                    preference: None,
                    lane: None,
                    exclude: Vec::new(),
                    max_pct: None,
                    min_headroom_pct: None,
                    source: None,
                    caller: Some(walk::Caller {
                        harness: Harness::Claude,
                        lane: None,
                        model: None,
                        effort: None,
                        pick_model: None,
                        keep: false,
                    }),
                    keep_unmeasured: true,
                },
                now,
            )
            .unwrap()
            .reply();
            let case = format!("declared {declared:?}, folder {folder_state:?}: {walked}");
            let request = PickRequest {
                opens_here: true,
                ..PickRequest::new(Harness::Claude)
            };
            let row = &accounts::roster_for_pick(&env, None, &request, now)
                .unwrap()
                .rows[0]
                .raw;
            if matches!(
                folder_state,
                Folder::Stale | Folder::Kept { .. } | Folder::Wall { .. }
            ) {
                let (status, endpoint, age, weekly) = match folder_state {
                    Folder::Stale => ("ok", Value::Null, stale_age, 20),
                    Folder::Kept { age } => ("rate_limited", json!("usage"), age, 20),
                    Folder::Wall { fell } => ("ok", Value::Null, 0, if fell { 20 } else { 100 }),
                    Folder::Fresh | Folder::Refused | Folder::Ended => unreachable!(),
                };
                assert_eq!(row["usage_source"], "folder-login", "{case}");
                assert_eq!(row["status"], status, "{case}");
                assert_eq!(row["refused_endpoint"], endpoint, "{case}");
                assert_eq!(row["usage_age_s"], age, "{case}");
                assert_eq!(row["weekly_pct"], weekly, "{case}");
                assert_eq!(row["session_5h_pct"], 80, "{case}");
            }
            match expect {
                Expect::Room => {
                    assert_eq!(walked["answer"], "lane", "{case}");
                    assert_eq!(walked["chosen"]["account"], dir, "{case}");
                    assert_eq!(walked["chosen"]["kept_unmeasured"], false, "{case}");
                    let record = &walked["chosen"]["record"];
                    assert_eq!(record["headroom_pct"], 80, "{case}");
                    assert_eq!(record["usage_source"], "folder-login", "{case}");
                }
                Expect::KeptUnmeasured => {
                    assert_eq!(walked["answer"], "lane", "{case}");
                    assert_eq!(walked["chosen"]["kept_unmeasured"], true, "{case}");
                    let record = &walked["chosen"]["record"];
                    assert_eq!(record["scope"], "unmeasured", "{case}");
                    assert_eq!(record["usage_source"], "folder-login", "{case}");
                    assert_eq!(record["usage_age_s"], stale_age, "{case}");
                    assert_eq!(record["status"], "ok", "{case}");
                }
                Expect::None { reason, causes } => {
                    assert_eq!(walked["answer"], "none", "{case}");
                    let skipped = &walked["skipped"][0];
                    assert_eq!(skipped["reason"], reason, "{case}");
                    let detail = skipped["detail"].as_str().unwrap_or_default();
                    assert_eq!(
                        detail.contains(
                            "declared-token: declared-refusal; folder-login: folder-refusal"
                        ),
                        causes,
                        "{case}"
                    );
                }
            }

            // A local lane replacement opens here with the fleet's relaunch
            // flag. It must still reject a figure kept after its own 429.
            let settings = settings.get().unwrap();
            let relaunched = walk::walk(
                &env,
                walk::Ground {
                    host: &mut |_, _, _| {
                        Ok(walk::Hosted::Judge {
                            host: None,
                            launch: Some("window"),
                        })
                    },
                    pick: &mut |req, _| {
                        assert!(req.opens_here);
                        let roster = accounts::roster_for_pick(&env, None, req, now).unwrap();
                        pick(
                            &roster.rows,
                            req,
                            Naming::Judge,
                            &FleetFacts {
                                relaunch: true,
                                ..FleetFacts::default()
                            },
                            &settings,
                            &tokens,
                            now,
                        )
                    },
                    controller_launch: None,
                },
                &walk::WalkRequest {
                    scope: walk::Scope::Lane,
                    preference: Some("claude:standard:high".to_owned()),
                    lane: None,
                    exclude: Vec::new(),
                    max_pct: None,
                    min_headroom_pct: None,
                    source: None,
                    caller: None,
                    keep_unmeasured: false,
                },
                now,
            )
            .unwrap()
            .reply();
            match (expect, folder_state) {
                (Expect::Room, Folder::Fresh | Folder::Wall { .. }) => {
                    assert_eq!(relaunched["answer"], "lane", "{case}: {relaunched}");
                    let record = &relaunched["chosen"]["record"];
                    assert_eq!(
                        record["usage_source"], "folder-login",
                        "{case}: {relaunched}"
                    );
                    assert_eq!(record["status"], "ok", "{case}: {relaunched}");
                }
                (
                    Expect::None {
                        reason: "walled", ..
                    },
                    _,
                ) => {
                    assert_eq!(relaunched["answer"], "none", "{case}: {relaunched}");
                    assert_eq!(
                        relaunched["skipped"][0]["reason"], "walled",
                        "{case}: {relaunched}"
                    );
                }
                _ => {
                    assert_eq!(relaunched["answer"], "none", "{case}: {relaunched}");
                    assert_eq!(
                        relaunched["skipped"][0]["reason"], "unmeasured",
                        "{case}: {relaunched}"
                    );
                }
            }
        }
    }

    #[test]
    fn claude_rows_carry_only_unused_unexpired_grants() {
        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let state = Judged::of("state", Ok(PathBuf::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &Judged::of("tokens", Ok(Vec::new())),
        };
        let settings = accounts.get().unwrap();
        let now = clock::epoch_secs("2026-11-26T00:00:00Z").unwrap();
        let ctx = Ctx::new(&env, &settings, now).unwrap();
        // KEN-5781 comment 3940d9cc records the full grant and describes
        // the Fable, spent, ended and ineligible cases.
        let full = json!({
            "id": "full-reset-2611", "label": "One full limit reset (November 2026)",
            "resets_total": 1, "resets_left": 1, "starts_at": "2026-11-10T21:30:00+00:00",
            "ends_at": "2026-12-10T22:00:00+00:00",
            "clears": ["five_hour", "seven_day", "seven_day_overage_included"],
            "paused": false, "usable_now": true, "use_requires_limit": false,
            "type": "full", "unavailable_reason": null, "gives_back_weekly": false
        });
        let mut fable = full.clone();
        fable["gives_back_weekly"] = json!(true);
        let mut spent = full.clone();
        spent["resets_left"] = json!(0);
        let mut ended = full.clone();
        ended["ends_at"] = json!("2026-11-25T00:00:00+00:00");
        let program = |grant| json!({"eligible": true, "grants": [grant]});
        for (case, program, expected) in [
            ("Fable", program(fable), json!([{"kind":"fable","left":1}])),
            ("full", program(full), json!([{"kind":"full","left":1}])),
            ("spent", program(spent), Value::Null),
            ("ended", program(ended), Value::Null),
            ("no program", json!({"eligible": false}), Value::Null),
        ] {
            let mut reading = Reading::refused("ok", String::new());
            reading.usage = Some(Usage::Body {
                body: json!({
                    "seven_day": {"utilization": 20, "resets_at": "2026-11-29T00:00:00Z"},
                }),
                fetched_at: ctx.now,
            });
            let mut row = emit(
                &ctx,
                &Emit {
                    alias: "a",
                    harness: Harness::Claude,
                    dir: "/h/.a",
                    through: "local",
                    reading,
                    words: None,
                },
            );
            let grants = usage::claude_limit_resets(&json!({"cedar_ember": program}), now);
            attach_grants(&mut row, Ok(grants));
            assert_eq!(row["limit_resets"], expected, "{case}");
        }
    }

    #[test]
    fn a_tie_binds_the_longer_window_and_the_rate_reads_the_same_window_alone() {
        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let state = Judged::of("state", Ok(PathBuf::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &crate::settings::Judged::of("tokens", Ok(Vec::new())),
        };
        let read = accounts.get().unwrap();
        let ctx = Ctx::new(&env, &read, 1_800_000_000).unwrap();
        let body = |session: u64, weekly: u64| {
            json!({"five_hour": {"utilization": session, "resets_at": "2027-01-15T05:00:00Z"},
                   "seven_day": {"utilization": weekly, "resets_at": "2027-01-20T00:00:00Z"}})
        };
        let emit_with = |prior: Option<(Value, u64)>| {
            emit(
                &ctx,
                &Emit {
                    alias: "a",
                    harness: Harness::Claude,
                    dir: "/h/.a",
                    through: "local",
                    reading: Reading {
                        status: "ok".to_owned(),
                        detail: String::new(),
                        plan: "max".to_owned(),
                        usage: Some(Usage::Body {
                            body: body(40, 40),
                            fetched_at: ctx.now,
                        }),
                        age: Some(0),
                        prior,
                        rated_from: None,
                        fall: None,
                        refused_endpoint: None,
                    },
                    words: None,
                },
            )
        };
        let row = emit_with(None);
        assert_eq!(row["binding_bucket"], json!("weekly"));
        assert_eq!(row["wall"], json!(40));
        assert_eq!(row["usage_rate_state"], json!("one-sample"));
        let row = emit_with(Some((body(10, 20), 600)));
        assert_eq!(row["usage_rate_state"], json!("measured"));
        assert_eq!(row["usage_rate_pct_per_min"], json!(2));
        assert_eq!(row["projected_wall_minutes"], json!(30));
        let row = emit_with(Some((body(10, 40), 600)));
        assert_eq!(row["usage_rate_state"], json!("not-increasing"));
        let row = emit_with(Some((body(10, 20), 30)));
        assert_eq!(row["usage_rate_state"], json!("samples-too-close"));
    }

    /// An account's own row binds on the windows every model spends: a
    /// labelled model window at or past the bound walls a lane on its
    /// model and is named on the roster line, a model window with no
    /// label walls the row, and a judgement naming no model still checks
    /// every model window. A cloud-credit grant the judge spends first
    /// answers on the grant alone, so its row names no walled window. The
    /// row rates the window it binds on: the week rose 6 points and the
    /// model window 3 in the ten minutes since the prior sample. Each row:
    /// the case, the pool, the model window's label, the
    /// roster line's fields, the resets of the walled windows the row
    /// carries for the watch, the row's rate in points a minute, and the
    /// named judge's answer with its headroom and binding bucket for a lane
    /// on Fable, on Opus and on no model.
    #[test]
    fn only_a_window_every_model_spends_binds_the_account_row() {
        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let settings = accounts.get().unwrap();
        assert_eq!(settings.max_pct, 95);
        let state = Judged::of("state", Ok(PathBuf::new()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let now = clock::epoch_secs("2026-12-14T17:05:00Z").unwrap();
        let ctx = Ctx::new(&env, &settings, now).unwrap();
        let weekly = "2026-12-17T00:00:00Z";
        let scoped = "2026-12-20T00:00:00Z";
        let fields = |verdict: &str, headroom: u32, bucket: &str, reset: &str, walled: &str| {
            format!(
                "a config_dir=/h/.a harness=claude through=local status=ok verdict={verdict} headroom_pct={headroom} binding_bucket={bucket} binding_resets_at={reset}{walled}"
            )
        };
        let body = |week: u32, model: u32, label: &Value| {
            json!({
                "five_hour": {"utilization": 40, "resets_at": "2026-12-14T20:00:00Z"},
                "seven_day": {"utilization": week, "resets_at": weekly},
                "limits": [{"kind": "weekly_scoped", "percent": model, "resets_at": scoped,
                            "scope": {"model": {"display_name": label}}}],
            })
        };
        for (case, pool, label, line, walled_resets, rate, picks) in [
            (
                "a spent Fable window",
                "plan",
                json!("Fable"),
                fields("room", 29, "weekly", weekly, " walled_models=Fable"),
                vec![Some(scoped)],
                0.6,
                [
                    ("fable", "walled", 4, "model"),
                    ("opus", "lane", 29, "weekly"),
                    ("", "walled", 4, "model"),
                ],
            ),
            (
                "a spent window no label names",
                "plan",
                Value::Null,
                fields("walled", 4, "model", scoped, ""),
                vec![],
                0.3,
                [
                    ("fable", "walled", 4, "model"),
                    ("opus", "walled", 4, "model"),
                    ("", "walled", 4, "model"),
                ],
            ),
            (
                "a spent Fable window beside a usable cloud-credit grant",
                "cloud-credit",
                json!("Fable"),
                fields("room", 90, "credits", "-", ""),
                vec![],
                0.6,
                [
                    ("fable", "lane", 90, "credits"),
                    ("opus", "lane", 90, "credits"),
                    ("", "lane", 90, "credits"),
                ],
            ),
        ] {
            let mut usage = body(71, 96, &label);
            if pool == "cloud-credit" {
                usage["iguana_necktie"] = json!({
                    "limit_dollars": 100, "used_dollars": 10, "remaining_dollars": 90,
                    "resets_at": "2026-12-31T00:00:00Z", "locked_reason": null,
                });
            }
            let mut raw = emit(
                &ctx,
                &Emit {
                    alias: "a",
                    harness: Harness::Claude,
                    dir: "/h/.a",
                    through: "local",
                    reading: Reading {
                        status: "ok".to_owned(),
                        detail: String::new(),
                        plan: "max".to_owned(),
                        usage: Some(Usage::Body {
                            body: usage,
                            fetched_at: now,
                        }),
                        age: Some(0),
                        prior: Some((body(65, 93, &label), 600)),
                        rated_from: None,
                        fall: None,
                        refused_endpoint: None,
                    },
                    words: None,
                },
            );
            finish(&ctx, &mut raw, pool);
            assert_eq!(raw["usage_rate_pct_per_min"], json!(rate), "{case}");
            let row = AccountRow::parse(&raw, &settings).unwrap();
            assert_eq!(row.fields(), line, "{case}");
            assert_eq!(
                row.walled_models
                    .iter()
                    .map(|window| window.resets_at.as_deref())
                    .collect::<Vec<_>>(),
                walled_resets,
                "{case}"
            );
            let roster = [row];
            for (model, answer, headroom, bucket) in picks {
                let request = PickRequest {
                    model: Some(model.to_owned()).filter(|m| !m.is_empty()),
                    lane: Some("/h/.a".to_owned()),
                    ..PickRequest::new(Harness::Claude)
                };
                let reply = pick(
                    &roster,
                    &request,
                    Naming::Judge,
                    &FleetFacts::default(),
                    &settings,
                    &tokens,
                    now,
                )
                .reply();
                assert_eq!(
                    (
                        &reply["answer"],
                        &reply["record"]["headroom_pct"],
                        &reply["record"]["binding_bucket"]
                    ),
                    (&json!(answer), &json!(headroom), &json!(bucket)),
                    "{case}, model {model:?}: {reply}"
                );
            }
        }
    }

    /// A Copilot pool answered unlimited reads 0 percent used, so a pair
    /// with an unlimited side would rate the switch itself: an unlimited
    /// sample then an 85 percent one, a minute apart, would project a wall
    /// within minutes. Each pair with an unlimited side leaves the rate
    /// unread; two counted samples are still measured.
    #[test]
    fn a_copilot_pair_with_an_unlimited_side_leaves_the_rate_unread() {
        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let state = Judged::of("state", Ok(PathBuf::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &crate::settings::Judged::of("tokens", Ok(Vec::new())),
        };
        let read = accounts.get().unwrap();
        let ctx = Ctx::new(&env, &read, 1_800_000_000).unwrap();
        let counted = |used: u64| {
            json!({"copilot_plan": "business", "quota_reset_date_utc": "2027-02-01",
                   "quota_snapshots": {"premium_interactions":
                       {"unlimited": false, "entitlement": 100, "remaining": 100 - used}}})
        };
        let unlimited = json!({"copilot_plan": "business", "quota_reset_date_utc": "2027-02-01",
            "quota_snapshots": {"premium_interactions": {"unlimited": true, "entitlement": 100}}});
        let emit_with = |now: &Value, prior: &Value| {
            emit(
                &ctx,
                &Emit {
                    alias: "c",
                    harness: Harness::Copilot,
                    dir: "/h/.c",
                    through: "local",
                    reading: Reading {
                        status: "ok".to_owned(),
                        detail: String::new(),
                        plan: "business".to_owned(),
                        usage: Some(Usage::Body {
                            body: now.clone(),
                            fetched_at: ctx.now,
                        }),
                        age: Some(0),
                        prior: Some((prior.clone(), 60)),
                        rated_from: None,
                        fall: None,
                        refused_endpoint: None,
                    },
                    words: None,
                },
            )
        };
        let rows: [(&str, &Value, &Value); 3] = [
            ("unlimited, then 85 percent", &counted(85), &unlimited),
            ("85 percent, then unlimited", &unlimited, &counted(85)),
            ("unlimited twice", &unlimited, &unlimited),
        ];
        for (name, now, prior) in rows {
            let row = emit_with(now, prior);
            assert_eq!(row["usage_rate_state"], json!("unlimited"), "{name}: {row}");
            assert_eq!(row["usage_rate_pct_per_min"], Value::Null, "{name}: {row}");
            assert_eq!(row["projected_wall_minutes"], Value::Null, "{name}: {row}");
        }
        let row = emit_with(&counted(85), &counted(70));
        assert_eq!(row["usage_rate_state"], json!("measured"), "{row}");
        assert_eq!(row["usage_rate_pct_per_min"], json!(15), "{row}");
    }

    #[test]
    fn the_walk_takes_a_paced_hosted_pool_only_after_other_entries_refuse() {
        use crate::accounts::{self, batch, walk};

        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let settings = accounts.get().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let copilot = root.join(".copilot");
        std::fs::create_dir(&copilot).unwrap();
        let copilot = copilot.to_str().unwrap();
        let codex = root.join(".codex");
        let codex = codex.to_str().unwrap();
        let state = Judged::of("state", Ok(root.clone()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let early = "2026-12-05T00:00:00Z";
        let late = "2026-12-19T14:24:00Z";
        let reset = "2027-01-01T00:00:00Z";
        let weekly_wall = "\tweekly-pct=96";
        for (case, stamp, reset, monthly, extra, competing, verdict, paced, chosen) in [
            (
                "another entry has room",
                early,
                reset,
                46,
                "",
                20,
                "paced",
                -33.096774,
                Some(codex),
            ),
            (
                "every other entry refuses",
                early,
                reset,
                46,
                "",
                100,
                "paced",
                -33.096774,
                Some(copilot),
            ),
            (
                "40 percent of the month remains",
                late,
                reset,
                46,
                "",
                20,
                "room",
                14.0,
                Some(copilot),
            ),
            (
                "headroom equals the start bound",
                late,
                reset,
                55,
                "",
                20,
                "paced",
                5.0,
                Some(codex),
            ),
            (
                "the pool is empty",
                early,
                reset,
                100,
                "",
                100,
                "walled",
                -87.096774,
                None,
            ),
            (
                "an independent plan window is walled",
                early,
                reset,
                98,
                weekly_wall,
                100,
                "walled",
                -85.096774,
                None,
            ),
            (
                "14 of February's 28 days remain",
                "2026-02-15T00:00:00Z",
                "2026-03-01T00:00:00Z",
                46,
                "",
                20,
                "paced",
                4.0,
                Some(codex),
            ),
        ] {
            let now = clock::epoch_secs(stamp).unwrap();
            let mut ctx = Ctx::new(&env, &settings, now).unwrap();
            let raw = batch::host_rows(
                &mut ctx,
                &format!(
                    "account={copilot}\tharness=copilot\tmonthly-pct={monthly}\tmonthly-resets={reset}{extra}\naccount={codex}\tharness=codex\tweekly-pct={competing}"
                ),
                "plan",
            );
            let roster = accounts::Roster {
                rows: raw
                    .iter()
                    .map(|r| AccountRow::parse(r, &settings).unwrap())
                    .collect(),
                provider_failure: None,
                notes: ctx.notes,
            };
            // An overseer opens here and cannot launch a hosted-only account.
            let mut local = raw[0].clone();
            local["measured_through"] = json!("local");
            let local = [AccountRow::parse(&local, &settings).unwrap()];
            let judge = |request: &PickRequest| {
                pick(
                    if request.opens_here {
                        &local
                    } else {
                        &roster.rows
                    },
                    request,
                    Naming::Judge,
                    &FleetFacts::default(),
                    &settings,
                    &tokens,
                    now,
                )
            };
            let mut request = walk::WalkRequest {
                scope: walk::Scope::Lane,
                preference: Some("copilot::high,codex::high".to_owned()),
                lane: None,
                exclude: Vec::new(),
                max_pct: None,
                min_headroom_pct: None,
                source: None,
                caller: None,
                keep_unmeasured: false,
            };
            let walk = |request: &walk::WalkRequest| {
                walk::walk(
                    &env,
                    walk::Ground {
                        host: &mut |_, _, _| {
                            Ok(walk::Hosted::Judge {
                                host: None,
                                launch: None,
                            })
                        },
                        pick: &mut |req, _| judge(req),
                        controller_launch: None,
                    },
                    request,
                    now,
                )
                .unwrap()
                .reply()
            };
            let outcome = walk(&request);
            assert_eq!(
                outcome["chosen"]["account"].as_str(),
                chosen,
                "{case}: {outcome}"
            );
            if chosen == Some(copilot) {
                assert_eq!(outcome["chosen"]["record"]["verdict"], verdict, "{case}");
                assert_eq!(outcome["chosen"]["kept_unmeasured"], false, "{case}");
            }
            assert_eq!(raw[0]["verdict"], verdict, "{case}");
            assert_eq!(raw[0]["headroom_pct"], 100 - monthly, "{case}");
            let reported = raw[0]["paced_headroom_pct"].as_f64().unwrap();
            assert!((reported - paced).abs() < 0.000_001, "{case}: {reported}");
            assert!(
                roster.lines("2026-12-05")[0].contains(&format!(
                    "headroom_pct={} paced_headroom_pct={}",
                    100 - monthly,
                    raw[0]["paced_headroom_pct"]
                )),
                "{case}"
            );
            assert!(raw[1].get("paced_headroom_pct").is_none(), "{case}");

            for for_overseer in [false, true] {
                let current = judge(&PickRequest {
                    lane: Some(copilot.to_owned()),
                    for_overseer,
                    ..PickRequest::new(Harness::Copilot)
                })
                .reply();
                assert_eq!(current["record"]["verdict"], raw[0]["verdict"], "{case}");
                assert_eq!(
                    current["record"]["paced_headroom_pct"], raw[0]["paced_headroom_pct"],
                    "{case}"
                );
            }
            if verdict == "paced" {
                let direct = judge(&PickRequest {
                    lane: Some(copilot.to_owned()),
                    projected: true,
                    ..PickRequest::new(Harness::Copilot)
                })
                .reply();
                assert_eq!(direct["answer"], "lane", "{case}");
                assert_eq!(direct["exit"], 0, "{case}");
                assert_eq!(direct["record"]["verdict"], "paced", "{case}");
                request.lane = Some(copilot.to_owned());
                for scope in [walk::Scope::Lane, walk::Scope::Overseer] {
                    request.scope = scope;
                    let named = walk(&request);
                    assert_eq!(named["chosen"]["record"]["verdict"], "paced", "{case}");
                }
            }
        }
    }

    #[test]
    fn a_counted_pool_with_one_credit_left_is_paced_even_when_rounded_to_100_used() {
        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let settings = accounts.get().unwrap();
        let state = Judged::of("state", Ok(PathBuf::new()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let now = clock::epoch_secs("2026-12-05T00:00:00Z").unwrap();
        let ctx = Ctx::new(&env, &settings, now).unwrap();
        for (remaining, reset, used, verdict, has_pace) in [
            (1, Some("2027-01-01"), 100, "paced", true),
            (0, Some("2027-01-01"), 100, "walled", true),
            (1, None, 100, "paced", false),
            (1, Some("2099-01-01"), 100, "paced", false),
            (540_000, None, 46, "room", false),
        ] {
            let mut raw = emit(
                &ctx,
                &Emit {
                    alias: "copilot",
                    harness: Harness::Copilot,
                    dir: "/accounts/.copilot",
                    through: "local",
                    reading: Reading {
                        status: "ok".to_owned(),
                        detail: String::new(),
                        plan: "business".to_owned(),
                        usage: Some(Usage::Body {
                            body: json!({
                                "quota_reset_date_utc": reset,
                                "quota_snapshots": {"premium_interactions":
                                    {"entitlement": 1_000_000, "remaining": remaining}},
                            }),
                            fetched_at: now,
                        }),
                        age: Some(0),
                        prior: None,
                        rated_from: None,
                        fall: None,
                        refused_endpoint: None,
                    },
                    words: None,
                },
            );
            finish(&ctx, &mut raw, "copilot");
            assert_eq!(raw["monthly_pct"], used);
            assert_eq!(raw["verdict"], verdict);
            assert_eq!(raw.get("paced_headroom_pct").is_some(), has_pace);
            let roster = [AccountRow::parse(&raw, &settings).unwrap()];
            let request = PickRequest::new(Harness::Copilot);
            let reply = pick(
                &roster,
                &request,
                Naming::Judge,
                &FleetFacts::default(),
                &settings,
                &tokens,
                now,
            )
            .reply();
            if verdict == "walled" {
                assert_eq!(reply["exit"], 3);
                assert_eq!(reply["record"]["exclusions"][0]["reason"], verdict);
            } else {
                assert_eq!(reply["answer"], "lane");
                assert_eq!(reply["exit"], 0);
                assert_eq!(reply["record"]["verdict"], verdict);
                assert_eq!(
                    reply["record"].get("paced_headroom_pct").is_some(),
                    has_pace
                );
            }
        }
    }

    #[test]
    fn hosted_walk_chooses_best_measured_pace_before_eligible_unmeasured() {
        use crate::accounts::{batch, walk};

        let accounts = Judged::of("accounts", Ok(super::super::tests::settings()));
        let settings = accounts.get().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = Judged::of("state", Ok(root.clone()));
        let tokens = Judged::of("tokens", Ok(Vec::new()));
        let env = Env {
            accounts: &accounts,
            account_state: &state,
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &tokens,
        };
        let codex = root.join(".codex");
        std::fs::create_dir(&codex).unwrap();
        std::fs::write(
            codex.join("auth.json"),
            r#"{"tokens":{"access_token":"fixture","account_id":"fixture"}}"#,
        )
        .unwrap();
        let codex = codex.to_str().unwrap();
        let resets = "\tmonthly-resets=2026-03-01T00:00:00Z";
        let pools = [
            (".pi", "pi", 48, resets),
            (".copilot-unknown", "copilot", 96, ""),
            (".copilot-less", "copilot", 49, resets),
            (".copilot-first", "copilot", 46, resets),
            (".copilot-tied", "copilot", 46, resets),
        ];
        let mut provider = format!("account={codex}\tharness=codex\tstatus=rate_limited\n");
        let mut pool_dirs = Vec::new();
        for (dir, harness, used, reset) in pools {
            let dir = root.join(dir).into_os_string().into_string().unwrap();
            provider.push_str(&format!(
                "account={dir}\tharness={harness}\tmonthly-pct={used}{reset}\n"
            ));
            pool_dirs.push(dir);
        }
        let now = clock::epoch_secs("2026-02-15T00:00:00Z").unwrap();
        let mut ctx = Ctx::new(&env, &settings, now).unwrap();
        let rows: Vec<_> = batch::host_rows(&mut ctx, &provider, "plan")
            .into_iter()
            .flat_map(|hosted| {
                // The hosted readings accompany the account folders that
                // this overseer can actually open.
                let mut local = hosted.clone();
                local["measured_through"] = json!("local");
                [hosted, local]
            })
            .map(|raw| AccountRow::parse(&raw, &settings).unwrap())
            .collect();
        let choose = |exclude| {
            walk::walk(
                &env,
                walk::Ground {
                    host: &mut |_, _, _| {
                        Ok(walk::Hosted::Judge {
                            host: None,
                            launch: None,
                        })
                    },
                    pick: &mut |req, _| {
                        pick(
                            &rows,
                            req,
                            Naming::Judge,
                            &FleetFacts::default(),
                            &settings,
                            &tokens,
                            now,
                        )
                    },
                    controller_launch: None,
                },
                &walk::WalkRequest {
                    scope: walk::Scope::Overseer,
                    preference: Some(
                        "codex::high,pi:github-copilot/gpt-5.2:high,copilot::high".to_owned(),
                    ),
                    lane: None,
                    exclude,
                    max_pct: None,
                    min_headroom_pct: None,
                    source: None,
                    caller: None,
                    keep_unmeasured: true,
                },
                now,
            )
            .unwrap()
            .reply()
        };
        let paced = choose(Vec::new());
        assert_eq!(paced["chosen"]["account"], pool_dirs[3], "{paced}");
        assert_eq!(
            paced["chosen"]["record"]["paced_headroom_pct"], 4,
            "{paced}"
        );
        assert_eq!(paced["chosen"]["kept_unmeasured"], false, "{paced}");

        let unmeasured = choose(pool_dirs);
        assert_eq!(unmeasured["chosen"]["account"], codex, "{unmeasured}");
        assert_eq!(
            unmeasured["chosen"]["kept_unmeasured"], true,
            "{unmeasured}"
        );
        assert_eq!(
            unmeasured["chosen"]["record"]["measured_through"], "host",
            "{unmeasured}"
        );
    }
}
