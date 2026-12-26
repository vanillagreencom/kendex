//! The accounts judge: one view of each account the listing lists,
//! [`AccountRow`], read per call and stored nowhere, and the two reads over
//! it, [`roster`] for the heartbeat and [`pick`] for every pick, handoff
//! mark and overseer mark: the launcher's, the succession walk's, the
//! turn-end hook's, the mark judge's and the close's. One judge and one
//! limit ([`judge`]) answer them all; no shell judges an account.
//!
//! The listing is this module's own ([`listing`]): every account the owner
//! configures on this machine and the accounts its caller names, nothing
//! found by looking, measured through its credential
//! at the usage endpoint behind the cache, and beside them the rows a
//! caller read from a provider ([`Provider`]). The listing applies no exclusion and no retirement: it lists every account
//! with those words as flags, and the judge refuses by them. What this
//! module owns beside the listing is the judgement over the rows: the
//! status words, the window a lane on a model is judged on, the projection
//! of the lanes already on an account with the candidate among them, the
//! seats, the grant tier and the choice.
//!
//! The status words, one per account: `pick`; `reserve`, never picked and
//! still measured, the provider's `reserved=1`; `retired <date>`, picked
//! until that UTC day and measured after it, from the provider's
//! `plan-ends` wherever its row states one, else from the machine's own
//! `AGENT_RUNTIME_ACCOUNT_RETIRE`. The roster reports a provider end
//! when the credential still answers on or after that day, or when the
//! provider's day overrides the machine's setting.
//! An account `AGENT_RUNTIME_ACCOUNT_EXCLUDE`
//! names is measured like any other and refused by that word for every
//! choice, a lane's or an overseer's, from this machine's listing, a
//! provider's rows or the owner's statement; what a read of a named
//! account answers for it is [`Naming`]'s.
//! Both kinds of account kept from workers read `reserve` to a reader.
//!
//! A listing that could not be read whole admits nothing: no pick, and a
//! roster line saying `unread`. A provider's `plan-ends` that names no
//! calendar day is an end nobody can read: the row keeps its figures, is
//! never picked, and is one `account-plan-end-invalid` line under the
//! roster. A launch projection charges every live lane and seated
//! controller on the account ([`FleetFacts`]), plus the candidate.
//!
//! A provider's rows carry its seats (`seat=1`) and its words (`reserved`,
//! `plan-ends`). The listing carries this machine's reading of an account
//! and the provider's beside it; a pick judges one reading per billed
//! account, the provider's eligible one over the discovered local copy
//! ([`resolve`]), while the roster keeps both. A pick on a grant pool, the
//! cloud credit of a `cloud-credit` host or a Pi `anthropic/` model's API
//! credit, is judged on the grant alone (tier 0: the allowance that expires
//! first is spent first), and where the caller names the accounts a host
//! admits ([`FleetFacts`]'s `cloud_repo`) no other is a candidate. A Pi
//! launch on a `github-copilot/` model spends a Copilot pool: the
//! provider's `harness=pi` rows and the owner's stated
//! `AGENT_RUNTIME_COPILOT_POOL` for a root no provider row reads are rows of
//! the listing like any other. A Pi launch on an `openai-codex/` model
//! spends its Codex account's plan, using the listing's Codex reading.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::clock;
use crate::harness::Harness;
use crate::settings::{self, AccountSettings};

pub mod batch;
pub mod cache;
pub mod here;
pub mod listing;
pub mod renewal;
pub mod usage;
pub mod walk;
pub mod wall;

pub use listing::{Listing, Provider, excluded};
pub use renewal::step as renewal_step;

/// The start-counter tag every read of this judge is counted under.
pub const TAG: &str = "accounts";

/// What the reading takes of the loaded settings: the account keys, the
/// account records' root, the homes an account directory is resolved under,
/// the controller's preference the walk reads and the token files a pick of
/// a session opening here reads sign-in by.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    pub accounts: &'a settings::Judged<AccountSettings>,
    pub account_state: &'a settings::Judged<PathBuf>,
    pub home: Option<&'a str>,
    pub copilot_home: Option<&'a str>,
    pub controller_preference: &'a str,
    pub account_tokens: &'a settings::Judged<Vec<(String, PathBuf)>>,
}

/// The host word of a read with no provider named.
pub const LOCAL: &str = "local";

/// Where a stated end came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EndSource {
    /// The machine's own `AGENT_RUNTIME_ACCOUNT_RETIRE`.
    Setting,
    /// The provider's account row.
    Provider,
}

impl EndSource {
    /// Who stated the end, as the roster's and the refusal's `source=` name
    /// it.
    pub fn stated_by(self) -> &'static str {
        match self {
            EndSource::Setting => "AGENT_RUNTIME_ACCOUNT_RETIRE",
            EndSource::Provider => "provider",
        }
    }
}

/// The status word of one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    Pick,
    /// Never picked, still measured.
    Reserve,
    /// Picked until `date`, measured after it.
    Retired {
        date: String,
        source: EndSource,
    },
    /// The provider's stated end is not a calendar day: never picked (the
    /// safe side of an end nobody can read), still measured.
    PlanEndInvalid {
        value: String,
    },
}

impl Word {
    /// The word as the roster prints it.
    pub fn text(&self) -> String {
        match self {
            Word::Pick => "pick".to_owned(),
            Word::Reserve => "reserve".to_owned(),
            Word::Retired { date, .. } => format!("retired:{date}"),
            Word::PlanEndInvalid { .. } => "plan-end-invalid".to_owned(),
        }
    }
}

/// What the word says of a pick today, read before any window: open to
/// the windows' judgement, or refused by the word alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Open,
    Reserved,
    /// The stated end has come.
    Retired {
        date: String,
        source: EndSource,
    },
    /// The provider's stated end reads as no calendar day.
    EndUnread {
        value: String,
    },
}

/// The provider's stated end as the row carries it, three-valued: none
/// stated, a calendar day, or a value that names no calendar day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanEnd {
    None,
    Day(String),
    Invalid(String),
}

/// One model-scoped window of an account.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelBucket {
    pub label: Option<String>,
    pub pct: f64,
    pub resets_at: Option<String>,
}

/// One account as the judge sees it: the listing's row, the provider's
/// words where the row carries them (`plan_ends`, `reserved`, `seat`),
/// and the machine's own statement matched onto it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRow {
    pub alias: String,
    pub harness: Harness,
    pub config_dir: String,
    /// One spelling per account: the resolved path where the directory
    /// stands.
    pub canon: String,
    pub measured_through: String,
    pub status: String,
    /// The endpoint whose refusal the status reports (`usage` or `token`),
    /// where the listing read one.
    pub refused_endpoint: Option<String>,
    pub detail: Option<String>,
    pub verdict: String,
    pub headroom_pct: Option<f64>,
    pub binding_bucket: Option<String>,
    pub binding_resets_at: Option<String>,
    pub model_buckets: Vec<ModelBucket>,
    /// Each labelled model window at or past the bound, with its
    /// percentage and reset, on a row whose windows decide its verdict
    /// (`listing::finish`); a grant, a credit balance or an ended plan
    /// carries none. Such a window walls a lane on a model its label names
    /// and a lane that names no model, until its reset, while the row's own
    /// reading can read room.
    pub walled_models: Vec<ModelBucket>,
    /// The rate the listing measured on its binding bucket, in points a
    /// minute, where its `usage_rate_state` is `measured`.
    pub usage_rate_pct_per_min: Option<f64>,
    pub usage_age_s: Option<f64>,
    /// The 5-hour window's reading age, which can come from the provider
    /// while the plan windows keep this machine's age.
    session_age_s: Option<f64>,
    pub credits: Option<Value>,
    /// The pool the row spends: `plan` where the listing named none,
    /// `copilot`, `gateway`, `api-credit` or `cloud-credit` for a grant.
    pub pool: String,
    pub plan_ends: PlanEnd,
    pub reserved: bool,
    pub seat: bool,
    /// Live lanes on the account across the provider's repositories.
    provider_lanes: Option<u32>,
    provider_diagnostic: Option<ProviderDiagnostic>,
    /// The provider supplied account facts without a usage outcome.
    provider_facts_only: bool,
    /// The provider states Anthropic refuses the account's requests
    /// (`unified-status=rejected`): walled whatever its figures read
    /// ([`Reads::of`]).
    pub rejected: bool,
    /// Claude's locally measured grants with their kind, or Codex's
    /// provider-stated count.
    pub limit_resets: Vec<LimitReset>,
    /// The machine's own stated end for this account.
    pub retire: Option<String>,
    /// Whether `AGENT_RUNTIME_ACCOUNT_EXCLUDE` names the account: every
    /// choice refuses it, and a named read as its [`Naming`] says.
    pub excluded: bool,
    /// Whether the owner configured the account (`AGENT_RUNTIME_ACCOUNT_DIRS`, a
    /// provider's row, a stated pool): the chooser picks among these alone,
    /// and a named pick judges any.
    pub configured: bool,
    /// The row as the listing built it, for the lines and records that
    /// carry it whole; a roster's and a judgement's rows carry the stated
    /// end in its retirement fields ([`AccountRow::end`]).
    pub raw: Value,
}

/// A field's text as jq's string interpolation printed it: a string as
/// is, any other value as its JSON, an absent one as `null`.
pub fn text(record: &Value, key: &str) -> String {
    match record.get(key) {
        None | Some(Value::Null) => "null".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// A field with jq's `// "-"` default.
pub fn text_or_dash(record: &Value, key: &str) -> String {
    match record.get(key) {
        None | Some(Value::Null) => "-".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn number(record: &Value, key: &str) -> Option<f64> {
    record.get(key).and_then(Value::as_f64)
}

fn string(record: &Value, key: &str) -> Option<String> {
    record.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// The provider's one-word flags as its row carries them (`reserved=1`,
/// `seat=1`): the number 1, the string `1` or `true`.
fn flag(record: &Value, key: &str) -> bool {
    match record.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        Some(Value::String(s)) => s == "1" || s == "true",
        None | Some(Value::Null | Value::Array(_) | Value::Object(_)) => false,
    }
}

/// The directory's own name.
fn base(config_dir: &str) -> String {
    Path::new(config_dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether a setting key names the directory by its name, with or without
/// the leading dot.
fn lane_named(config_dir: &str, name: &str) -> bool {
    let base = base(config_dir);
    name == base || Some(name) == base.strip_prefix('.')
}

/// Whether a stated name is the account's alias or names its directory.
pub fn names(alias: &str, config_dir: &str, name: &str) -> bool {
    name == alias || lane_named(config_dir, name)
}

impl AccountRow {
    fn bills(&self, harness: Harness, pool: &str) -> bool {
        self.harness == harness
            && match (self.pool.as_str(), pool) {
                ("api-credit" | "gateway", _) | (_, "api-credit" | "gateway") => self.pool == pool,
                _ => true,
            }
    }

    /// The number of lanes the provider reports across repositories.
    pub fn provider_lanes(&self) -> Option<u32> {
        self.provider_lanes
    }

    /// One listing row as the judge reads it, under `settings`' statement.
    /// `None` for a row with no `status` or `verdict`, or a harness none of
    /// the four: a row that failed to render, never a measured account.
    pub fn parse(raw: &Value, settings: &AccountSettings) -> Option<AccountRow> {
        if raw.get("status").is_none_or(Value::is_null)
            || raw.get("verdict").is_none_or(Value::is_null)
        {
            return None;
        }
        let harness = Harness::parse(raw.get("harness").and_then(Value::as_str)?)?;
        let alias = text(raw, "alias");
        let config_dir = text(raw, "config_dir");
        let buckets = |key: &str| -> Vec<ModelBucket> {
            raw.get(key)
                .and_then(Value::as_array)
                .map(|buckets| {
                    buckets
                        .iter()
                        .filter_map(|b| {
                            Some(ModelBucket {
                                label: string(b, "label"),
                                pct: number(b, "pct")?,
                                resets_at: string(b, "resets_at"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let model_buckets = buckets("model_buckets");
        let walled_models = buckets(WALLED_MODELS);
        let retire = listing::retire_date(settings, &alias, &config_dir);
        let excluded = listing::excluded(settings, &alias, &config_dir);
        let usage_age_s = number(raw, "usage_age_s");
        let provider_facts_only = raw.get(batch::FACTS_ONLY) == Some(&Value::Bool(true));
        Some(AccountRow {
            canon: wall::canon(&config_dir),
            harness,
            measured_through: text(raw, "measured_through"),
            status: text(raw, "status"),
            refused_endpoint: string(raw, "refused_endpoint"),
            detail: string(raw, "detail"),
            verdict: text(raw, "verdict"),
            headroom_pct: number(raw, "headroom_pct"),
            binding_bucket: string(raw, "binding_bucket"),
            binding_resets_at: string(raw, "binding_resets_at"),
            model_buckets,
            walled_models,
            usage_rate_pct_per_min: (string(raw, "usage_rate_state").as_deref()
                == Some("measured"))
            .then(|| number(raw, "usage_rate_pct_per_min"))
            .flatten(),
            usage_age_s,
            session_age_s: usage_age_s,
            credits: raw.get("credits").filter(|c| c.is_object()).cloned(),
            pool: string(raw, "pool").unwrap_or_else(|| "plan".to_owned()),
            plan_ends: match string(raw, "plan_ends").or_else(|| string(raw, "plan-ends")) {
                None => PlanEnd::None,
                Some(day) if crate::settings::calendar_date_valid(&day) => PlanEnd::Day(day),
                Some(value) => PlanEnd::Invalid(value),
            },
            reserved: flag(raw, "reserved"),
            seat: flag(raw, "seat"),
            provider_lanes: raw
                .get("lanes")
                .and_then(Value::as_u64)
                .and_then(|count| count.try_into().ok()),
            provider_diagnostic: None,
            provider_facts_only,
            rejected: string(raw, "unified_status").as_deref() == Some("rejected"),
            limit_resets: if harness == Harness::Claude {
                raw.get("limit_resets")
                    .and_then(|grants| serde_json::from_value(grants.clone()).ok())
                    .unwrap_or_default()
            } else {
                Vec::new()
            },
            retire,
            excluded,
            configured: raw.get("configured") != Some(&Value::Bool(false)),
            alias,
            config_dir,
            raw: {
                let mut record = raw.as_object()?.clone();
                record.remove(batch::FACTS_ONLY);
                Value::Object(record)
            },
        })
    }

    /// The word a reader is shown: an account kept from workers reads
    /// `reserve`, whether the provider reserved it or the owner's exclusion
    /// names it; any other its stated word.
    pub fn word(&self) -> Word {
        if self.excluded {
            return Word::Reserve;
        }
        self.stated(false)
    }

    /// The account's stated word, what a pick is refused by: the
    /// provider's reservation first, then a provider's end nobody can read,
    /// then the account's stated end ([`AccountRow::end`]).
    fn stated(&self, ignore_reservation: bool) -> Word {
        if self.reserved && !ignore_reservation {
            return Word::Reserve;
        }
        if let PlanEnd::Invalid(value) = &self.plan_ends {
            return Word::PlanEndInvalid {
                value: value.clone(),
            };
        }
        match self.end() {
            Some((date, source)) => Word::Retired {
                date: date.to_owned(),
                source,
            },
            None => Word::Pick,
        }
    }

    /// The account's stated end and who stated it, the one rule every
    /// reader of an end takes: the provider's day wherever its row states
    /// one, else the machine's own. The provider's record is the one source
    /// wherever it states an end, since a machine's copy goes stale when the
    /// record is corrected; a provider's value that names no day states no
    /// day, and the machine's is not read in its place.
    pub fn end(&self) -> Option<(&str, EndSource)> {
        match (&self.plan_ends, &self.retire) {
            (PlanEnd::Day(day), _) => Some((day, EndSource::Provider)),
            (PlanEnd::Invalid(_), _) | (PlanEnd::None, None) => None,
            (PlanEnd::None, Some(setting)) => Some((setting, EndSource::Setting)),
        }
    }

    /// The raw record's retirement fields, `retire_date` and `retired`,
    /// set to the account's stated end ([`AccountRow::end`]) and whether it
    /// has come by `today`: the listing writes the machine's statement
    /// there, and a provider's day replaces it.
    fn state_end(&mut self, today: &str) {
        let end = self.end().map(|(date, _)| date.to_owned());
        if let Value::Object(raw) = &mut self.raw {
            raw.insert(
                "retired".to_owned(),
                Value::from(end.as_deref().is_some_and(|date| date <= today)),
            );
            raw.insert(
                "retire_date".to_owned(),
                end.map_or(Value::Null, Value::from),
            );
        }
    }

    /// The machine's stated end the provider's stated day overrides, where
    /// the two name different days.
    fn ignored_setting(&self) -> Option<&str> {
        match (&self.plan_ends, &self.retire) {
            (PlanEnd::Day(day), Some(setting)) if setting != day => Some(setting),
            (PlanEnd::Day(_) | PlanEnd::None | PlanEnd::Invalid(_), _) => None,
        }
    }

    /// Whether the stated end has come: `today` is the UTC day.
    pub fn ended(&self, today: &str) -> bool {
        matches!(self.stated(false), Word::Retired { date, .. } if date.as_str() <= today)
    }

    /// The word a controller on the account leaves it by on `today`: the
    /// confirmed plan end, a stated end that has come, or the owner's
    /// exclusion, in that order. A reservation does not turn out a
    /// controller already on it.
    pub fn leaving(&self, today: &str) -> Option<&'static str> {
        if self.plan_ended() {
            Some(PLAN_ENDED)
        } else if matches!(self.stated(true), Word::Retired { date, .. } if date.as_str() <= today)
        {
            Some("retired")
        } else if self.excluded {
            Some("excluded")
        } else {
            None
        }
    }

    /// The word's own verdict on a pick today: the one
    /// rule the judge, a named pick's answer and the delegated pick's
    /// exclusions read.
    pub fn standing(&self, today: &str) -> Standing {
        self.standing_for(today, false)
    }

    /// The standing; a controller's question about its own account
    /// (`own`) reads neither the reservation nor a stated end, which keep
    /// an account from a new pick and say nothing of whether the account
    /// running a controller has room: its windows answer that, and an ended
    /// plan reads walled there ([`Reads::PlanEnded`]).
    fn standing_for(&self, today: &str, own: bool) -> Standing {
        match self.stated(own) {
            Word::Pick => Standing::Open,
            Word::Reserve => Standing::Reserved,
            Word::PlanEndInvalid { value } => Standing::EndUnread { value },
            Word::Retired { .. } if own => Standing::Open,
            Word::Retired { date, source } if date.as_str() <= today => {
                Standing::Retired { date, source }
            }
            Word::Retired { .. } => Standing::Open,
        }
    }

    /// Whether the row carries a usage reading (`lane_measured` with a
    /// figure).
    pub fn measured(&self) -> bool {
        (self.status == "ok" || self.status == "rate_limited") && self.headroom_pct.is_some()
    }

    /// `plan_ended`: a plan that admits no launch, a wall no reset lifts.
    pub fn plan_ended(&self) -> bool {
        self.status == PLAN_ENDED
    }

    fn state_plan_end(&mut self, detail: Option<String>) {
        self.status = PLAN_ENDED.to_owned();
        self.raw["status"] = json!(PLAN_ENDED);
        self.raw["detail"] = json!(detail);
        self.detail = detail;
    }

    /// Whether the credential answered and can contradict a provider end.
    pub fn answers(&self) -> bool {
        self.status == "ok" || self.usage_refused_429()
    }

    /// Distinguish usage backoff from token renewal backoff. Neither
    /// establishes whether the plan still serves.
    fn usage_refused_429(&self) -> bool {
        self.status == "rate_limited" && self.refused_endpoint.as_deref() == Some("usage")
    }

    /// The label of the window the row's `model_pct` reads, the last of its
    /// model windows at the greatest rounded percentage, never the
    /// listing's `model_label`, which is the greatest raw percentage and
    /// can name the other window of a tie.
    fn fullest_label(&self) -> Option<&str> {
        self.model_buckets
            .iter()
            .max_by(|a, b| a.pct.total_cmp(&b.pct))
            .and_then(|bucket| bucket.label.as_deref())
    }

    /// The labels of [`AccountRow::walled_models`] as the roster line
    /// prints them, comma-separated, each one token so the line keeps
    /// splitting on spaces (the judge's label match reads letters and
    /// digits alone, `norm`); `None` where no labelled window is walled.
    pub fn walled_labels(&self) -> Option<String> {
        let labels: Vec<String> = self
            .walled_models
            .iter()
            .filter_map(|window| window.label.as_deref())
            .map(|label| label.split_whitespace().collect::<Vec<_>>().join("_"))
            .collect();
        (!labels.is_empty()).then(|| labels.join(","))
    }

    /// The field text both the roster line and the `account` event print.
    pub fn fields(&self) -> String {
        let paced = self
            .raw
            .get("paced_headroom_pct")
            .map_or_else(String::new, |pct| format!(" paced_headroom_pct={pct}"));
        let walled = self
            .walled_labels()
            .map_or_else(String::new, |labels| format!(" {WALLED_MODELS}={labels}"));
        format!(
            "{} config_dir={} harness={} through={} status={} verdict={} headroom_pct={}{paced} binding_bucket={} binding_resets_at={}{walled}",
            self.alias,
            self.config_dir,
            self.harness,
            self.measured_through,
            self.status,
            self.verdict,
            text_or_dash(&self.raw, "headroom_pct"),
            text_or_dash(&self.raw, "binding_bucket"),
            text_or_dash(&self.raw, "binding_resets_at")
        )
    }

    /// The reset of the row's spent 5-hour window while it is ahead of
    /// `now`, the later where both hold: the listing's
    /// `session_spent_until`, which the harness's own session-limit report
    /// sets, or the reading's own 5-hour figure at or past 100 as the
    /// listing rounds it. The figure is read whether or not a plan window
    /// reads, so a 429 served from a figure that states the 5-hour window
    /// alone is no fallback while that window is spent.
    fn session_spent_until(&self, now: u64) -> Option<String> {
        if self.plan_ended() {
            return None;
        }
        let figure = number(&self.raw, SESSION.field)
            .filter(|pct| *pct >= 100.0)
            .and_then(|_| {
                self.raw
                    .get("resets")
                    .and_then(|r| string(r, SESSION.bucket))
            });
        [string(&self.raw, "session_spent_until"), figure]
            .into_iter()
            .flatten()
            .filter_map(|reset| Some((reset_epoch(Some(&reset))?, reset)))
            .filter(|(at, _)| *at > now)
            .max_by_key(|(at, _)| *at)
            .map(|(_, reset)| reset)
    }

    /// The row's identity:
    /// two accounts sharing an alias are told apart by `config_dir`.
    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.harness, self.measured_through, self.config_dir
        )
    }
}

/// The UTC day of `now_secs`, the form a stated end is compared with.
pub fn today(now_secs: u64) -> String {
    clock::iso_utc(now_secs)[..10].to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitResetKind {
    Full,
    Fable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitReset {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<LimitResetKind>,
    pub left: u64,
}

/// An account holding an unused limit reset ([`Roster::reset_holders`]).
/// The directory names the account, as a launch names it; the alias is a
/// label only, since `AGENT_RUNTIME_ACCOUNT_ALIASES` can give two
/// directories one alias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResetHolder {
    pub config_dir: String,
    pub alias: String,
    pub limit_resets: Vec<LimitReset>,
}

/// One listing under the judge's statement: its rows, the cause the
/// provider's read failed with, and the keyed lines the listing says
/// beside the rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Roster {
    pub rows: Vec<AccountRow>,
    pub provider_failure: Option<String>,
    pub notes: Vec<String>,
}

impl Roster {
    fn from_listing(listing: Listing, settings: &AccountSettings, today: &str) -> Option<Roster> {
        let mut rows = listing
            .rows
            .iter()
            .map(|raw| AccountRow::parse(raw, settings))
            .collect::<Option<Vec<AccountRow>>>()?;
        for row in &mut rows {
            row.state_end(today);
        }
        Some(Roster {
            rows,
            provider_failure: listing.provider_failure,
            notes: listing.notes,
        })
    }

    /// Report readings keep unmeasured accounts and retain measured local
    /// figures when the provider has none. They need no launch credentials
    /// or settings.
    pub fn report_readings(&self, harness: Harness, now: u64) -> impl Iterator<Item = AccountRow> {
        resolve(
            &self.rows,
            harness,
            ReadingSelection::Observed,
            &PickRequest::new(harness),
            &usage::TokenFiles::none(),
            now,
            &mut BTreeMap::new(),
        )
        .into_iter()
        .filter(move |row| row.harness == harness)
    }

    /// Apply a configured provider's occupancy and confirmed plan ends to
    /// matching accounts on a local roster.
    pub fn carry_provider_occupancy(&mut self, provider: &[Value], settings: &AccountSettings) {
        for occupancy in provider
            .iter()
            .filter_map(|raw| AccountRow::parse(raw, settings))
        {
            if let Some(row) = self
                .rows
                .iter_mut()
                .find(|row| row.harness == occupancy.harness && row.canon == occupancy.canon)
            {
                row.provider_lanes = occupancy.provider_lanes;
                row.seat |= occupancy.seat;
                if occupancy.plan_ended() && !row.plan_ended() {
                    row.state_plan_end(occupancy.detail);
                }
            }
        }
    }

    /// The `account <fields>` line of each record, with the word a reader
    /// is shown after the fields where it is not `pick`, and under the
    /// roster one `account-end-contradicted` line per account whose provider
    /// end has come while its credential still answers, or whose
    /// provider end overrides a day this machine states (named
    /// by `ignored=` and `ignored_ends=`), and one
    /// `account-plan-end-invalid` line per account whose provider end
    /// names no calendar day, and the listing's own keyed lines.
    pub fn lines(&self, today: &str) -> Vec<String> {
        let mut lines: Vec<String> = self
            .rows
            .iter()
            .map(|r| match r.word() {
                Word::Pick => format!("account {}", r.fields()),
                word => format!("account {} word={}", r.fields(), word.text()),
            })
            .collect();
        for row in &self.rows {
            let ignored = row.ignored_setting();
            match row.stated(false) {
                Word::Retired {
                    date,
                    source: source @ EndSource::Provider,
                } if ignored.is_some() || (row.ended(today) && row.answers()) => {
                    let mut line = format!(
                        "account-end-contradicted {} config_dir={} ends={date} source={} status={}",
                        row.alias,
                        row.config_dir,
                        source.stated_by(),
                        row.status
                    );
                    if let Some(setting) = ignored {
                        line.push_str(&format!(
                            " ignored={} ignored_ends={setting}",
                            EndSource::Setting.stated_by()
                        ));
                    }
                    lines.push(line);
                }
                Word::PlanEndInvalid { value } => lines.push(format!(
                    "account-plan-end-invalid alias={} value={value}",
                    row.alias
                )),
                Word::Pick | Word::Reserve | Word::Retired { .. } => {}
            }
        }
        lines.extend(self.notes.iter().cloned());
        lines
    }

    /// Carries onto each Codex reading, this machine's or the provider's,
    /// the count the provider's `accounts --json --headroom`
    /// document `doc` states for its account, matched on the harness and
    /// the directory name, never the local alias, since the document names
    /// the account by its directory's name; the cause where the document
    /// cannot be read, with no row changed. A Codex account reaches the
    /// roster as this machine's reading alone, since the provider's plain
    /// `accounts` answer lists no Codex row. The document states no full
    /// directory, so two directories of one name in different parents both
    /// carry the count.
    pub fn carry_limit_resets(&mut self, doc: &str) -> std::result::Result<(), String> {
        let stated = batch::limit_resets(doc)?;
        for row in self.rows.iter_mut().filter(|r| r.harness == Harness::Codex) {
            row.limit_resets = stated
                .iter()
                .find(|s| s.harness == row.harness && lane_named(&row.config_dir, &s.name))
                .map(|s| LimitReset {
                    kind: None,
                    left: s.count,
                })
                .into_iter()
                .collect();
        }
        Ok(())
    }

    /// Each account holding at least one unused limit reset that a choice
    /// among accounts for `req` could take, `req` being the question the
    /// stopped session's walk asks: the pick's own candidates
    /// ([`choosable`]) whose word stands open; none where the request's
    /// model bills no harness; the cause where the pick could not read the
    /// token files it signs in by. The stop decision's
    /// [`crate::stop::Ground::resets`].
    pub fn reset_holders(
        &self,
        req: &PickRequest,
        tokens: &settings::Judged<Vec<(String, PathBuf)>>,
        now: u64,
    ) -> std::result::Result<Vec<ResetHolder>, String> {
        let Some(Resolved { billed, rows, .. }) =
            resolved(&self.rows, req, tokens, now, &mut BTreeMap::new())?
        else {
            return Ok(Vec::new());
        };
        let today = today(now);
        Ok(choosable(&rows, billed, req)
            .filter(|r| {
                r.limit_resets.iter().any(|grant| grant.left > 0)
                    && standing_for(r, req, &today) == Standing::Open
            })
            .map(|r| ResetHolder {
                config_dir: r.config_dir.clone(),
                alias: r.alias.clone(),
                limit_resets: r.limit_resets.clone(),
            })
            .collect())
    }

    /// Whether an account bills the harness and pool a pick would judge
    /// (`owed_wall`'s roster check).
    pub fn bills(&self, billed: Harness, pool: &str) -> bool {
        self.rows.iter().any(|row| row.bills(billed, pool))
    }
}

/// The caller's judgment snapshot and the clock that observes new usage.
#[derive(Clone, Copy)]
pub struct ReadTime<'a> {
    pub snapshot: u64,
    pub clock: &'a dyn clock::Clock,
}

impl From<u64> for ReadTime<'_> {
    fn from(snapshot: u64) -> Self {
        Self {
            snapshot,
            clock: &clock::SystemClock,
        }
    }
}

/// The listing of this machine's accounts, with a provider's reading beside
/// them where the caller read one: the roster, or the cause where it could
/// not be read whole, for the caller to say in its place
/// (`account-unread`'s fields).
pub fn roster<'a>(
    settings: &Env,
    provider: Option<Provider>,
    time: impl Into<ReadTime<'a>>,
) -> std::result::Result<Roster, String> {
    roster_naming(settings, provider, None, time)
}

/// The local CLI roster reports observed quota. Codex can run out on
/// either of its windows, independently of what an account pick judges.
pub fn inventory(settings: &Env, now: u64) -> std::result::Result<Roster, String> {
    roster_with(settings, None, None, listing::View::Inventory, now.into())
}

/// [`roster`], with the account a named pick asks about, `(harness,
/// directory)`, measured beside the listing where the listing does not
/// list it: a named account that exists is judged on what it reads, never
/// taken for no account.
pub fn roster_naming<'a>(
    settings: &Env,
    provider: Option<Provider>,
    named: Option<(Harness, &str)>,
    time: impl Into<ReadTime<'a>>,
) -> std::result::Result<Roster, String> {
    roster_with(
        settings,
        provider,
        named,
        listing::View::Roster,
        time.into(),
    )
}

#[derive(Clone, Copy)]
pub enum LocalUsage {
    All,
    Named,
}

/// Measure the local accounts with the sign-in the pick's launch uses.
pub fn roster_for_pick(
    settings: &Env,
    provider: Option<Provider>,
    req: &PickRequest,
    now: u64,
) -> std::result::Result<Roster, String> {
    roster_for_pick_scoped(settings, provider, req, LocalUsage::All, now)
}

/// The watch's own-account judgement reads the named local account's
/// usage while retaining the provider facts used by the fleet pick.
pub fn roster_for_pick_scoped<'a>(
    settings: &Env,
    provider: Option<Provider>,
    req: &PickRequest,
    local_usage: LocalUsage,
    time: impl Into<ReadTime<'a>>,
) -> std::result::Result<Roster, String> {
    let model = req.model.as_deref().unwrap_or("");
    let billed = req.harness.billed(model);
    let named = billed.zip(req.lane.as_deref());
    let use_declared_tokens = billed.is_some_and(|billed| measures_declared_token(req, billed));
    roster_with(
        settings,
        provider,
        named,
        listing::View::Pick {
            local_usage,
            use_declared_tokens,
        },
        time.into(),
    )
}

fn roster_with(
    settings: &Env,
    provider: Option<Provider>,
    named: Option<(Harness, &str)>,
    view: listing::View,
    time: ReadTime<'_>,
) -> std::result::Result<Roster, String> {
    let accounts = settings.accounts.get().map_err(|e| e.to_string())?;
    let host_word = provider
        .as_ref()
        .map_or(LOCAL, |p| p.host.as_str())
        .to_owned();
    let listing = listing::list_with(settings, &accounts, provider, named, view, time)
        .map_err(|cause| format!("host={host_word} {cause}"))?;
    Roster::from_listing(listing, &accounts, &today(time.snapshot))
        .ok_or_else(|| format!("host={host_word} parse=failed"))
}

/// Whether a row is a provider's reading (`measured_through` `host`, or a
/// provider's name), as against this machine's own (`local`) or the
/// owner's stated one (`stated`).
fn provider_reading(row: &AccountRow) -> bool {
    !matches!(row.measured_through.as_str(), "local" | "stated")
}

enum ReadingSelection {
    Observed,
    Pick,
}

/// One reading per billed account. For a pick of `billed` on the requested model, the
/// listing carries this machine's reading of an account and the provider's
/// beside it, local first, and a pick judges one of them. The provider's
/// reading stands, except: an account-facts-only row leaves the local
/// outcome intact. A provider row that read nothing (`unreachable`,
/// or a holding with no figure and no refusal) leaves this machine's
/// measured reading in place; a Pi root's provider row stands only where it
/// read the pool, else this machine's reading stands where it holds a
/// figure, measured or stated. When a Claude pick specifies a model and
/// compares paired usage rows, a provider reading without that model's
/// window yields to an `ok` local figure with any model window. If the
/// measured provider's shared windows stand instead, the record carries
/// `scope: unread`. An account with one row keeps that reading.
/// For each paired account using a declared local token, the local usage
/// and refusals stand. For each remaining pair the provider's fuller
/// 5-hour window and its age apply while its reset is ahead.
/// The provider's words and Codex reset count still apply. A confirmed
/// plan end on either reading bars the account. A Claude account keeps
/// its local limit resets. The roster reports both readings.
///
/// A session that opens on this machine (`opens_here`) signs in as this
/// machine reads the home's sign-in ([`usage::sign_in`] over `files`),
/// never with the token a provider measured it through, read once per
/// account: a held stored login lets the provider's reading stand,
/// a sign-in nothing here reads leaves the account on this
/// machine's own row, and an account holding none is no candidate, its rows
/// dropped, as is a provider's row with no home listed here. A Claude
/// successor reports why each dropped local candidate could not sign in.
fn resolve(
    rows: &[AccountRow],
    billed: Harness,
    selection: ReadingSelection,
    req: &PickRequest,
    files: &usage::TokenFiles,
    now: u64,
    missing_sign_ins: &mut BTreeMap<String, String>,
) -> Vec<AccountRow> {
    let model = req.model.as_deref().unwrap_or("");
    let signs: Vec<(&str, usage::SignIn)> = if req.opens_here {
        rows.iter()
            .filter(|r| r.harness == billed && !provider_reading(r))
            .map(|r| {
                let answer = usage::sign_in(r.harness, &r.config_dir, files, now);
                (r.canon.as_str(), answer)
            })
            .collect()
    } else {
        Vec::new()
    };
    let sign = |row: &AccountRow| {
        signs
            .iter()
            .find(|(canon, _)| row.harness == billed && *canon == row.canon)
            .map(|(_, answer)| answer)
    };
    let mut out: Vec<AccountRow> = Vec::new();
    for row in rows {
        let other = out.iter().position(|r| {
            r.harness == row.harness
                && r.canon == row.canon
                && provider_reading(r) != provider_reading(row)
        });
        match other {
            Some(i) => {
                let (mut own, mut provider) = if provider_reading(row) {
                    (out[i].clone(), row.clone())
                } else {
                    (row.clone(), out[i].clone())
                };
                let signed_in = !req.opens_here
                    || matches!(
                        sign(&own),
                        Some(usage::SignIn::StoredLogin | usage::SignIn::TokenFile(_))
                    );
                let measures_declared =
                    own.harness == billed && files.declared(&own.config_dir).is_some();
                let (reserved, plan_ends, limit_resets, rejected) = (
                    provider.reserved,
                    provider.plan_ends.clone(),
                    if row.harness == Harness::Claude {
                        std::mem::take(&mut own.limit_resets)
                    } else {
                        std::mem::take(&mut provider.limit_resets)
                    },
                    provider.rejected,
                );
                let admission = provider.raw.get("unified_status").cloned();
                let provider_lanes = provider.provider_lanes;
                let session = (!measures_declared)
                    .then(|| session_window(&provider))
                    .flatten()
                    .filter(|w| reset_epoch(w.resets_at.as_deref()).is_some_and(|at| at > now));
                let session_age_s = provider.session_age_s;
                let ended = [&own, &provider]
                    .into_iter()
                    .find(|row| row.plan_ended())
                    .map(|row| row.detail.clone());
                let mut stands = if signed_in && !measures_declared && !provider.provider_facts_only
                {
                    match selection {
                        ReadingSelection::Observed if own.measured() && !provider.measured() => own,
                        ReadingSelection::Observed | ReadingSelection::Pick => {
                            prefer(own, provider, billed, model)
                        }
                    }
                } else {
                    own
                };
                if let Some(detail) = ended {
                    stands.state_plan_end(detail);
                }
                stands.reserved |= reserved;
                stands.rejected |= rejected;
                stands.provider_lanes = provider_lanes;
                if let (Some(word), Value::Object(raw)) = (admission, &mut stands.raw) {
                    raw.entry("unified_status").or_insert(word);
                }
                if stands.plan_ends == PlanEnd::None {
                    stands.plan_ends = plan_ends;
                }
                if row.harness == Harness::Claude || stands.limit_resets.is_empty() {
                    stands.limit_resets = limit_resets;
                }
                // Carry the provider's fuller 5-hour window for this pair.
                // The session lookup above skips a declared-token account.
                if let Some(window) = session
                    .filter(|w| number(&stands.raw, SESSION.field).is_none_or(|pct| w.pct > pct))
                    && let Value::Object(raw) = &mut stands.raw
                {
                    stands.session_age_s = session_age_s;
                    raw.insert(SESSION.field.to_owned(), figure(window.pct));
                    let resets = raw.entry("resets").or_insert_with(|| json!({}));
                    if !resets.is_object() {
                        *resets = json!({});
                    }
                    resets[SESSION.bucket] = window.resets_at.map_or(Value::Null, Value::from);
                }
                out[i] = stands;
            }
            None => out.push(row.clone()),
        }
    }
    if req.opens_here {
        out.retain(|r| match sign(r) {
            Some(usage::SignIn::Missing { cause }) => {
                if req.for_overseer
                    && billed == Harness::Claude
                    && r.configured
                    && candidate(r, billed, req)
                {
                    if left_out(r, req) {
                        return true;
                    }
                    let path = files.declared(&r.config_dir).map_or_else(
                        || usage::credential_path(billed, &r.config_dir),
                        |file| file.display().to_string(),
                    );
                    missing_sign_ins.insert(r.config_dir.clone(), format!("{cause} at {path}"));
                }
                false
            }
            Some(
                usage::SignIn::StoredLogin
                | usage::SignIn::TokenFile(_)
                | usage::SignIn::Unjudged { .. },
            ) => true,
            None => {
                !provider_reading(r)
                    || rows.iter().any(|own| {
                        !provider_reading(own) && own.harness == r.harness && own.canon == r.canon
                    })
            }
        });
    }
    out
}

/// The reading of one account's two that stands for a pick.
fn prefer(own: AccountRow, provider: AccountRow, billed: Harness, model: &str) -> AccountRow {
    let scoped = billed == Harness::Claude && !model.is_empty();
    let unread = provider.harness == Harness::Pi && provider.headroom_pct.is_none()
        || provider.status == "unreachable"
        || (provider.status == "no_usage_data" && provider.headroom_pct.is_none());
    let unscoped = scoped
        && (provider.measured() || provider.status == "no_usage_data")
        && model_buckets(&provider, Some(model)).is_empty();
    if !unread && !unscoped {
        return provider;
    }
    let own_figure = own.headroom_pct.is_some()
        && (own.harness == Harness::Pi || own.status == "ok")
        && !(scoped && own.model_buckets.is_empty());
    if own_figure {
        return own;
    }
    if !unscoped {
        return provider;
    }
    // The shared windows the provider measured judge the account, every
    // bucket as it was read, and the record says the model's own window
    // went unread.
    if provider.measured() {
        let mut admitted = provider;
        if let Value::Object(raw) = &mut admitted.raw {
            raw.insert("scope".to_owned(), Value::from("unread"));
        }
        return admitted;
    }
    // This machine's reading holds no measured model window, or its own
    // read failed: the account is unmeasured for it, with the
    // cause in its status and detail.
    let mut unmeasured = own;
    if unmeasured.measured() {
        unmeasured.status = "no_usage_data".to_owned();
    }
    unmeasured.headroom_pct = None;
    if unmeasured.detail.is_none() {
        unmeasured.detail = Some(format!("no fresh local model window for {model}"));
    }
    if let Value::Object(raw) = &mut unmeasured.raw {
        raw.insert("status".to_owned(), Value::from(unmeasured.status.as_str()));
        raw.insert("headroom_pct".to_owned(), Value::Null);
        raw.insert(
            "detail".to_owned(),
            unmeasured
                .detail
                .as_deref()
                .map_or(Value::Null, Value::from),
        );
    }
    unmeasured
}

/// The row a named Pi root on a grant pool that no reading covers is judged
/// on: nothing measured, so the judge answers `unmeasured`, exit 5, the
/// read to repair in `status` and `detail`, and for the API grant the
/// grant's own refusal (`refusal.cause=api-credit`), the record the
/// launcher's named arm reads. Never `no-record`: a Pi root is a directory
/// the listing holds only where a reading covers it, so no row is no
/// reading, not no account, and a launch onto a pool nobody measured is a
/// read to repair, never one made unjudged.
fn unmeasured_row(dir: &str, pool: &str, settings: &AccountSettings) -> AccountRow {
    let (through, detail) = match pool {
        "api-credit" => ("local", "no provider API-credit row"),
        "gateway" => (
            "local",
            "no provider row measures the vercel-ai-gateway budget",
        ),
        "copilot" => (
            "stated",
            "no lane host row and no AGENT_RUNTIME_COPILOT_POOL entry reads a Copilot pool for this account",
        ),
        // The plan pool of a Pi root admitted on Pi's read of its key
        // ([`PickRequest::provider_key`]).
        _ => ("local", "no reader measures this model's provider"),
    };
    let raw = json!({
        "alias": listing::alias(settings, dir),
        "harness": Harness::Pi,
        "config_dir": dir,
        "retire_date": Value::Null,
        "measured_through": through,
        "status": "no_usage_data",
        "refused_endpoint": Value::Null,
        "detail": detail,
        "refreshable": false,
        "plan": Value::Null,
        "weekly_pct": Value::Null,
        "model_pct": Value::Null,
        "model_label": Value::Null,
        "model_buckets": [],
        "monthly_pct": Value::Null,
        "credits": Value::Null,
        "unlimited": false,
        "claims": 0,
        "headroom_pct": Value::Null,
        "binding_bucket": Value::Null,
        "binding_resets_at": Value::Null,
        "usage_age_s": Value::Null,
        "resets": {"weekly": Value::Null, "model": Value::Null, "monthly": Value::Null},
        "wall": Value::Null,
        "usage_rate_state": "one-sample",
        "usage_rate_pct_per_min": Value::Null,
        "projected_wall_minutes": Value::Null,
        "pool": pool,
        "verdict": "unmeasured",
    });
    AccountRow::parse(&raw, settings).expect("a row with a status and a verdict parses")
}

// --- the pick ---------------------------------------------------------------------------------

/// A launch whose model's provider nothing bills ([`Harness::billed`]'s
/// `None`: a Pi model naming no provider, or one other than
/// `pi-claude/`, `openai-codex/`, `github-copilot/`, `anthropic/` and
/// `vercel-ai-gateway/`) is
/// refused at exit 5 in both forms before any row is read, since nothing
/// measures what it spends and an unmeasured pool is never room. The chooser's answer
/// carries the chooser's refusal; the named answer carries none
/// ([`PickAnswer::Unbilled`]). A named root whose request carries Pi's read
/// of the model's key ([`PickRequest::provider_key`]) is judged instead
/// ([`pick`]).
pub fn unbilled(req: &PickRequest) -> Option<PickAnswer> {
    let model = req.model.as_deref().unwrap_or("");
    let keyed = req.lane.is_some() && req.provider_key.is_some();
    (req.harness.billed(model).is_none() && !keyed).then(|| unbilled_answer(req))
}

fn unbilled_answer(req: &PickRequest) -> PickAnswer {
    let (harness, model) = (req.harness, req.model.clone().unwrap_or_default());
    if req.lane.is_some() {
        PickAnswer::Unbilled { harness, model }
    } else {
        PickAnswer::ProviderUnmeasured {
            harness,
            model,
            provider_diagnostic: None,
        }
    }
}

/// Pi's own answer for a model's credential under a root, as `pi auth
/// check --model M --json` prints it: `ready` at exit 0, else `not_ready`
/// at exit 1 or `invalid` at exit 2 with a `reason` (pi 1.6.0,
/// the package's `cli.md` § Credential commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderKey {
    Ready,
    Refused { status: String, reason: String },
}

/// Who names the account a `--lane` pick judges, and so what
/// `AGENT_RUNTIME_ACCOUNT_EXCLUDE` answers for it. The exclusion keeps work
/// from moving onto the owner's accounts unasked; the runtime's own read is
/// not asked for, and an account named at an entry point is. Under either,
/// the request's own exclusion ([`PickRequest::exclude`]) refuses the
/// account, `excluded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Naming {
    /// The runtime's own read of an account it places or resumes work on:
    /// the owner's exclusion refuses the account, `excluded`, whatever its
    /// room, except a controller's question about its own account
    /// ([`own_question`]: `for_overseer` with `lane`), which reads that
    /// account's figures.
    Judge,
    /// A read named at an entry point (`accounts pick --account` given,
    /// orch's `lane pick --lane` and a launch's `judge_account`), whoever
    /// runs it, the turn-end account mark among them: the owner's exclusion
    /// does not refuse it, so it is judged on its room.
    Person,
}

/// What a caller asks the judge: `agent-runtime accounts pick`'s own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickRequest {
    pub harness: Harness,
    /// The selector the harness runs (`--native-model`).
    pub model: Option<String>,
    /// Config dirs the pick omits before judging (`--exclude-account`;
    /// orch's `lane pick --exclude-lane`).
    pub exclude: Vec<String>,
    /// Judge seats as ordinary accounts (`--for-controller`).
    pub for_overseer: bool,
    /// Judge one named account (`--account DIR`; orch's `lane pick --lane
    /// DIR`) instead of choosing.
    pub lane: Option<String>,
    /// Judge the named account on the projection (`--projected`).
    pub projected: bool,
    /// The bound in percent used; the setting where unset (`--max-pct`).
    pub max_pct: Option<u32>,
    /// The headroom a caller's own judgement triggers at, the succession
    /// walk's and the turn-end hook's mark (`--min-headroom-pct T`): the
    /// same bound in the record's own unit, `100 - T` percent used. A
    /// running mark reads the actual monthly balance. A start may still
    /// use a paced account as a fallback.
    pub min_headroom_pct: Option<u32>,
    /// Hold the account's own binding bucket to the bound beside the
    /// model's window (`--binding-floor`): the overseer's next judgement
    /// reads that bucket, so a successor opened on an account whose
    /// binding bucket is a model it never launches would meet its mark at
    /// once.
    pub binding_floor: bool,
    /// Pi's read of the model's key under the named root (`--admit-unbilled`,
    /// [`Harness::checks_pi_root_key`]). A local task records that launch
    /// as unmeasured. An orch lane never asks it, since an unmeasured pool
    /// is never a lane's room.
    pub provider_key: Option<ProviderKey>,
    /// The session the pick places opens on this machine (an overseer, a
    /// lane in a local window), so it signs in with the local account's
    /// declared token file or stored login.
    pub opens_here: bool,
}

impl PickRequest {
    /// The chooser's plain question for `harness`: no model, no exclusion,
    /// no named account, the setting's bound.
    pub fn new(harness: Harness) -> PickRequest {
        PickRequest {
            harness,
            model: None,
            exclude: Vec::new(),
            for_overseer: false,
            lane: None,
            projected: false,
            max_pct: None,
            min_headroom_pct: None,
            binding_floor: false,
            provider_key: None,
            opens_here: false,
        }
    }

    /// The bound in percent used a request names, where it names one.
    pub fn bound(&self) -> Option<u32> {
        self.max_pct.or(self.min_headroom_pct.map(|t| 100 - t))
    }

    /// Whether the request is the launch question: the lane the caller is
    /// about to add is charged and the projected wall judged (the chooser,
    /// and a named account under `--projected`). The plain named reading is
    /// the question whether an account is out of room now: a running
    /// lane's own charge is among the live ones, so no candidate is added.
    pub fn launch(&self) -> bool {
        self.projected || self.lane.is_none()
    }
}

/// The window a lane is judged on: its bucket, its percentage used, its reset and, for a model-scoped window,
/// its label, the identity that tells two model windows at one reset
/// apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub bucket: String,
    pub pct: f64,
    pub resets_at: Option<String>,
    pub label: Option<String>,
}

/// `lane_norm`: case-folded, every character that is not a letter or a
/// digit dropped.
fn norm(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// One kind of plan window: its bucket, the reading's field and its length.
pub(crate) struct Window {
    pub bucket: &'static str,
    pub field: &'static str,
    pub hours: f64,
}

/// The plan windows the judge reads, longest first: the listing rates a
/// reading on them, the binding and the projection judge them, and the
/// cache misses on a consumed one's reset. Each provider's parser emits the
/// kinds that provider states; a provider with another window adds a row.
/// At one percentage the earlier row binds.
pub(crate) const WINDOWS: [Window; 3] = [
    Window {
        bucket: MONTHLY,
        field: "monthly_pct",
        hours: 720.0,
    },
    Window {
        bucket: "weekly",
        field: "weekly_pct",
        hours: 168.0,
    },
    Window {
        bucket: "model",
        field: "model_pct",
        hours: 168.0,
    },
];

const MONTHLY: &str = "monthly";
const PACED: &str = "paced";

#[derive(Clone, Copy)]
struct MonthlyRoom {
    used: f64,
    left: f64,
    paced: Option<f64>,
    whole_credits: Option<(u64, u64)>,
}

impl MonthlyRoom {
    fn read(row: &AccountRow, now: u64) -> Option<Self> {
        // A manually stated pool has no measured period.
        if !row.measured() || flag(&row.raw, "unlimited") || row.measured_through == "stated" {
            return None;
        }
        let used = number(&row.raw, "monthly_pct")?;
        let (left, whole_credits) = row
            .credits
            .as_ref()
            .and_then(|credits| {
                // The local reading keeps the counted quota. A hosted monthly row
                // reports only its whole-number percentage.
                let granted = credits.get("granted")?;
                let remaining = credits.get("remaining")?;
                let grant = granted.as_f64().filter(|g| *g > 0.0)?;
                let left = 100.0 * (remaining.as_f64()? / grant).clamp(0.0, 1.0);
                let whole = if row.measured_through == LOCAL {
                    whole_credit_count(remaining).zip(whole_credit_count(granted))
                } else {
                    None
                };
                Some((left, whole))
            })
            .unwrap_or((100.0 - used, None));
        Some(Self {
            used,
            left,
            paced: Self::period_left(row, now).map(|remaining| left - 100.0 * remaining),
            whole_credits,
        })
    }

    fn reaches_mark(self, mark: u32) -> bool {
        match self.whole_credits {
            Some((remaining, granted)) => {
                u128::from(remaining.min(granted)) * 100 <= u128::from(mark) * u128::from(granted)
            }
            None => self.left <= f64::from(mark),
        }
    }

    fn period_left(row: &AccountRow, now: u64) -> Option<f64> {
        let reset = row
            .raw
            .pointer("/resets/monthly")?
            .as_str()?
            .parse::<jiff::Timestamp>()
            .ok()?;
        let start = reset
            .to_zoned(jiff::tz::TimeZone::UTC)
            .checked_sub(jiff::Span::new().months(1))
            .ok()?
            .timestamp()
            .as_second();
        let reset = reset.as_second();
        let now = i64::try_from(now).ok()?;
        if !(start..reset).contains(&now) {
            return None;
        }
        Some((reset - now) as f64 / (reset - start) as f64)
    }

    fn verdict(self, max: f64) -> &'static str {
        if self.left <= 0.0 {
            "walled"
        } else if self
            .paced
            .map_or_else(|| self.used >= max, |paced| paced <= 100.0 - max)
        {
            PACED
        } else {
            "room"
        }
    }
}

/// The listing can retain a Copilot usage count as a floating-point JSON
/// number. Accept whole values only within the range that preserves adjacent
/// integers so the cast never truncates a fractional or unverified count.
fn whole_credit_count(value: &Value) -> Option<u64> {
    const MAX_SAFE_COUNT: f64 = ((1_u64 << f64::MANTISSA_DIGITS) - 1) as f64;
    value.as_u64().or_else(|| {
        let count = value.as_f64()?;
        if (0.0..=MAX_SAFE_COUNT).contains(&count) && count.fract() == 0.0 {
            Some(count as u64)
        } else {
            None
        }
    })
}

/// The bucket the model-scoped windows share; every other row of
/// [`WINDOWS`] is a window shared by every model.
pub(crate) const MODEL: &str = "model";

/// The row field holding [`AccountRow::walled_models`].
const WALLED_MODELS: &str = "walled_models";

/// Whether every model spends a model-scoped window: one with no label,
/// since a window nobody can name may wall any model. The listing binds an
/// account's own reading on these beside the shared windows.
fn every_model_spends(label: Option<&str>) -> bool {
    label.is_none()
}

/// The 5-hour window, which can stop a session hours before any plan
/// window. A launch projects it. A controller's own question and a supplied
/// Claude row in `accounts judge` read its current figure. The Codex
/// inventory compares it to the weekly window. A running lane's own pick
/// reads the plan windows. The usage cache asks again a figure past its
/// reset ([`cache::consumed_reset`]).
pub(crate) const SESSION: Window = Window {
    bucket: "session",
    field: "session_5h_pct",
    hours: 5.0,
};

/// `wall_rank`: the order two windows at one percentage are told apart by.
fn wall_rank(bucket: &str) -> usize {
    WINDOWS
        .iter()
        .position(|w| w.bucket == bucket)
        .map_or(0, |i| WINDOWS.len() - i)
}

/// `max_binding`: the window with the largest percentage, the higher rank
/// at a tie; `None` where none carries one.
fn max_binding(bindings: Vec<Binding>) -> Option<Binding> {
    bindings.into_iter().max_by(|a, b| {
        a.pct
            .total_cmp(&b.pct)
            .then(wall_rank(&a.bucket).cmp(&wall_rank(&b.bucket)))
    })
}

/// `lane_binding($model)`: an ended plan is a full wall; an unmeasured row
/// answers nothing; with a model the bucket with the largest usage among
/// the shared windows of [`WINDOWS`] and the model-scoped windows whose
/// label names the model (a trailing `[1m]` dropped, the normalized
/// spellings contained either way; a window with no label counts for every
/// model); with none, the fullest of the reader's own binding bucket and
/// every scoped window, since that lane may run on any model.
fn model_binding(row: &AccountRow, model: Option<&str>) -> Option<Binding> {
    if row.plan_ended() {
        return Some(Binding {
            bucket: "plan".to_owned(),
            pct: 100.0,
            resets_at: None,
            label: None,
        });
    }
    if !row.measured() {
        return None;
    }
    if model.is_none_or(str::is_empty) {
        // The reader binds on the windows every model spends, and no
        // labelled window binds it, so its own binding carries no label.
        let own = row
            .headroom_pct
            .zip(row.binding_bucket.clone())
            .map(|(headroom, bucket)| Binding {
                bucket,
                pct: 100.0 - headroom,
                resets_at: row.binding_resets_at.clone(),
                label: None,
            });
        // A grant's or a balance's credits bind the row whatever its
        // windows read (`listing::finish`), so no scoped window displaces
        // them.
        if own.as_ref().is_some_and(|own| wall_rank(&own.bucket) == 0) {
            return own;
        }
        return max_binding(own.into_iter().chain(model_buckets(row, None)).collect());
    }
    max_binding(plan_windows(row, model, false))
}

/// The plan windows of a measured row a lane on `model` spends, each of
/// which can stop it: the shared windows of [`WINDOWS`] and the model
/// windows [`model_buckets`] names. With no model, the launch checks every
/// scoped window and the aggregate, under its fullest window's label. A
/// named model under the floor ([`lane_binding`]) also checks the
/// aggregate.
fn plan_windows(row: &AccountRow, model: Option<&str>, floor: bool) -> Vec<Binding> {
    if !row.measured() {
        return Vec::new();
    }
    let model = model.filter(|m| !m.is_empty());
    let resets = |key: &str| row.raw.get("resets").and_then(|r| string(r, key));
    let mut windows: Vec<Binding> = WINDOWS
        .iter()
        .filter(|w| w.bucket != MODEL || model.is_none() || floor)
        .filter_map(|w| {
            Some(Binding {
                bucket: w.bucket.to_owned(),
                pct: number(&row.raw, w.field)?,
                resets_at: resets(w.bucket),
                label: (w.bucket == MODEL)
                    .then(|| row.fullest_label())
                    .flatten()
                    .map(str::to_owned),
            })
        })
        .collect();
    windows.extend(model_buckets(row, model));
    windows
}

/// `model_bindings($model)`: every scoped window when the model is absent;
/// otherwise the windows whose label names it (a trailing `[1m]` dropped,
/// the normalized spellings contained either way; a window with no label
/// counts for every model).
fn model_buckets(row: &AccountRow, model: Option<&str>) -> Vec<Binding> {
    let model = model.map(|name| {
        norm(
            name.strip_suffix("[1m]")
                .or_else(|| name.strip_suffix("[1M]"))
                .unwrap_or(name),
        )
    });
    row.model_buckets
        .iter()
        .filter(|bucket| {
            model.as_ref().is_none_or(|model| {
                every_model_spends(bucket.label.as_deref())
                    || bucket.label.as_deref().map(norm).is_some_and(|label| {
                        !label.is_empty()
                            && !model.is_empty()
                            && (label.contains(model) || model.contains(&label))
                    })
            })
        })
        .map(|bucket| Binding {
            bucket: MODEL.to_owned(),
            pct: bucket.pct,
            resets_at: bucket.resets_at.clone(),
            label: bucket.label.clone(),
        })
        .collect()
}

/// `lane_binding($model; $binding_floor)`: the model's window, and under
/// the floor the account's own binding bucket held to the same bound
/// beside it, the fuller of the two deciding; an unmeasured bucket on
/// either side is a window nobody read, never room.
fn lane_binding(row: &AccountRow, model: Option<&str>, floor: bool) -> Option<Binding> {
    let window = model_binding(row, model)?;
    if !floor || model.is_none_or(str::is_empty) {
        return Some(window);
    }
    let account = model_binding(row, None)?;
    max_binding(vec![window, account])
}

/// `reset_epoch`: a stamp as an epoch second, `None` where it is none.
fn reset_epoch(stamp: Option<&str>) -> Option<u64> {
    clock::epoch_secs(stamp?)
}

/// The length in hours of the window a bucket names, the most a charge to
/// its reset can run for.
fn window_hours(bucket: &str) -> f64 {
    WINDOWS
        .iter()
        .chain([&SESSION])
        .find(|w| w.bucket == bucket)
        .map_or(168.0, |w| w.hours)
}

/// The 5-hour window of a measured row, where its reading carries one: an
/// account whose provider states none is judged on its plan windows alone.
fn session_window(row: &AccountRow) -> Option<Binding> {
    if !row.measured() {
        return None;
    }
    Some(Binding {
        bucket: SESSION.bucket.to_owned(),
        pct: number(&row.raw, SESSION.field)?,
        resets_at: row
            .raw
            .get("resets")
            .and_then(|r| string(r, SESSION.bucket)),
        label: None,
    })
}

/// The projected room of one account on a window that can stop it: each
/// plan window it spends and, for a launch, the 5-hour window, charged
/// `S × burn`, one hour of burn per spender; the least room decides.
/// `S` counts live lanes, the controller seats that will remain and the
/// candidate for either kind of launch. Each is charged one hour, since a reading is retaken within
/// the hour and a session charged to a weekly reset would wall an account
/// with days of room; a controller hands over at its own mark, so it never
/// runs to a far reset on one account. `burn` is the window's burn
/// per lane hour: `AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR`, a lane's hourly
/// spend in points of five hours scaled to the window's length, except
/// where the reader measured a rate on that same window while lanes are
/// charged or on a seat. The measured rate is the whole account's delta shared among
/// the spenders at the sample (`sampled`, and on a seat its controllers; a
/// model window's rate is one lane's, since no lane on another model spends
/// it). It is a lane's rate only where a lane was live at the sample; where
/// none was, it is some other spender's, so a lane is charged no less than
/// the setting. The sample's occupancy is this repository's charged lanes
/// whose current session on the account began at or before the sample
/// (`session_since`, which every launch and relaunch rewrites), never the
/// lanes live now, so a lane launched or relaunched onto the account after
/// the sample, which spent none of it, cannot dilute the per-lane burn the
/// sample measured. The provider's lanes beyond the local count, the other
/// repositories' lanes, carry no start and count as spenders at the sample.
/// For one usage sample after another repository's burst of launches, the
/// repositories that did not launch read more room than the account has.
///
/// Each seated controller also shares the measured rate, except a pool's
/// seat counted only for a refused lane mark: it carries no start, so it
/// enters only the drain with no rate measured. A running session's mark
/// still uses the account's current reading.
///
/// `drain` is the account's whole spend an hour on the window now, which a
/// lane's running mark on a refused read charges against the kept figure:
/// the measured rate once for the spenders live at the sample, plus `burn`,
/// at least the setting, for each charged lane whose session began after
/// it. A lane or recorded worker with no start counts at the sample, so
/// its spend is in the rate. A model window's post-sample lane is charged
/// that model's whole rate, whatever model it runs. With no rate measured
/// on the window, every live lane and seat is charged `burn`.
///
/// The selection score (`with_lane_selection_score`, `agent-runtime
/// accounts pick`) is no charge: it is the least, over the projected
/// windows, of each window's room times its own reset bonus
/// (`reset_bonus`), one plus the share of that window already gone at its
/// reset, and it ranks the account. Room left at a reset is lost, so a
/// week 10 hours from its reset earns nearly twice its room and one 141
/// hours away little more than its room. A sooner reset is sure to win
/// only between windows of the same length: a 5-hour window four hours
/// from its reset earns 1.2 times its room, a week 24 hours from its reset
/// 1.86 times. The score lies between the `headroom` and twice it, so no
/// reset time buys a launch past the bound, and it never rises as any
/// window's usage does.
#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub headroom: f64,
    pub window: Binding,
    pub burn: f64,
    drain: f64,
}

impl Projection {
    /// A start on a spent 5-hour window
    /// ([`AccountRow::session_spent_until`]): that window full until
    /// `reset`, the wall and the retry time a refused start names.
    fn spent(reset: &str) -> Projection {
        Projection {
            headroom: 0.0,
            window: Binding {
                bucket: "session".to_owned(),
                pct: 100.0,
                resets_at: Some(reset.to_owned()),
                label: None,
            },
            burn: 0.0,
            drain: 0.0,
        }
    }
}

/// Whether the window a lane is judged on is the one the reader rated: the
/// reader's binding bucket, at its reset, with no label, since the reader
/// rates only windows every model spends ([`every_model_spends`]). Two
/// model windows at one reset are two windows, and a labelled one is
/// never the one the reader's measured rate is for.
fn same_window(row: &AccountRow, binding: &Binding) -> bool {
    row.binding_bucket.as_deref() == Some(binding.bucket.as_str())
        && row.binding_resets_at == binding.resets_at
        && binding.label.is_none()
}

/// Sessions charged by the projection, the occupancy at the sample and
/// the charged lanes whose session began after it.
#[derive(Clone, Copy)]
struct Spenders {
    spending: u64,
    lanes: u32,
    sampled: u32,
    seats: u32,
    /// The seats that share the measured rate.
    sharing: u32,
    after: u32,
}

/// [`Projection`] of `row` on `binding`.
fn projection(
    row: &AccountRow,
    binding: &Binding,
    spenders: &Spenders,
    burn_default: f64,
) -> Projection {
    let Spenders {
        spending,
        lanes,
        sampled,
        seats,
        sharing,
        after,
    } = *spenders;
    let seat = sharing > 0;
    let share = if binding.bucket == "model" {
        1.0
    } else {
        (u64::from(sampled) + u64::from(sharing)).max(1) as f64
    };
    let window = window_hours(&binding.bucket);
    let default = burn_default * 5.0 / window;
    let rate = row
        .usage_rate_pct_per_min
        .filter(|_| same_window(row, binding))
        .map(|rate| rate * 60.0);
    let burn = match rate.map(|rate| rate / share) {
        Some(share) if (lanes > 0 || seat) && sampled > 0 => share,
        Some(share) if lanes > 0 || seat => share.max(default),
        Some(_) | None => default,
    };
    let drain = match rate {
        Some(rate) => rate + burn.max(default) * f64::from(after),
        None => burn * (u64::from(lanes) + u64::from(seats)).max(1) as f64,
    };
    Projection {
        headroom: 100.0 - binding.pct - spending as f64 * burn,
        window: binding.clone(),
        burn,
        drain,
    }
}

/// `wall_verdict($max)` over one percentage: room, walled, or unmeasured.
pub fn wall_verdict(wall: Option<f64>, max: f64) -> &'static str {
    match wall {
        None => "unmeasured",
        Some(w) if w < max => "room",
        Some(_) => "walled",
    }
}

/// What a row's own reading answers before its word and its seat: an ended
/// plan a full wall, a grant pool its grant's verdict, a provider's stated
/// refusal ([`AccountRow::rejected`]) a wall, a Codex balance above the
/// floor lifting a window wall, else the wall against `max`. The roster
/// and named judge use the same measured monthly balance and bound.
/// A launch also checks the projected short windows and reading age.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Reads {
    PlanEnded,
    Grant(&'static str),
    Credits,
    Wall(WallRead),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WallRead {
    verdict: &'static str,
    judged_pct: Option<f64>,
}

impl Reads {
    fn of(
        row: &AccountRow,
        wall: Option<f64>,
        max: f64,
        grant: Option<&Grant>,
        codex_floor: f64,
        monthly: Option<&'static str>,
    ) -> Reads {
        let verdict = wall_verdict(wall, max);
        if row.plan_ended() {
            Reads::PlanEnded
        } else if let Some(grant) = grant {
            Reads::Grant(grant.verdict)
        } else if row.rejected {
            Reads::Wall(WallRead {
                verdict: "walled",
                judged_pct: None,
            })
        } else if verdict == "walled" && credit_room(row, codex_floor) {
            Reads::Credits
        } else if let Some(monthly) = monthly
            && verdict != "walled"
        {
            Reads::Wall(WallRead {
                verdict: monthly,
                judged_pct: None,
            })
        } else {
            Reads::Wall(WallRead {
                verdict,
                judged_pct: wall,
            })
        }
    }

    pub(crate) fn verdict(self) -> &'static str {
        match self {
            Reads::PlanEnded => "walled",
            Reads::Grant(verdict) | Reads::Wall(WallRead { verdict, .. }) => verdict,
            Reads::Credits => "room",
        }
    }
}

/// `credit_room($credit_floor)`: a Codex account whose credit balance
/// OpenAI spends once the plan windows are reached, strictly above the
/// floor, with the three flags as the reader printed them. The credits
/// count as room on a seat as on any account: they spend no
/// plan window the overseer needs.
pub fn credit_room(row: &AccountRow, floor: f64) -> bool {
    let Some(credits) = &row.credits else {
        return false;
    };
    row.harness == Harness::Codex
        && credits.get("has_credits") == Some(&Value::Bool(true))
        && credits.get("overage_limit_reached") == Some(&Value::Bool(false))
        && credits.get("spend_control_reached") == Some(&Value::Bool(false))
        && credits
            .get("balance")
            .and_then(Value::as_f64)
            .is_some_and(|b| b > floor)
}

/// The reset bonus (`with_lane_selection_score`): the share of a window of
/// `window` hours already gone at `hours` to its reset, plus one, so a
/// room about to be lost ranks ahead, at most twofold; an unknown reset
/// earns none.
fn reset_bonus(hours: Option<f64>, window: f64) -> f64 {
    hours.map_or(1.0, |h| 2.0 - (h / window).clamp(0.0, 1.0))
}

/// A grant judged (`with_lane_tier`, `agent-runtime accounts pick` tier 0): the
/// cloud credit of a `cloud-credit` host or a Pi `anthropic/` model's API
/// credit, an allowance that expires and does not refill. Read where the
/// row's `credits` carry a dollar limit and remainder and an end `E` (the
/// credit's own reset, for cloud credit the earlier of that and the
/// account's stated end, [`AccountRow::end`]); `room` while the remainder is above the
/// floor, the grant unlocked and `E` ahead; `walled` where the grant is
/// read and spent, locked or expired (an API grant whose row reads
/// `expired` too); `unmeasured` otherwise. Its share left is the
/// `headroom_pct` a caller reads and its score: grants rank by `E` before
/// the score, so a reset bonus could only scale equal ties alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub verdict: &'static str,
    pub expires: Option<u64>,
    pub share: Option<f64>,
    pub score: f64,
}

fn grant(row: &AccountRow, floor: f64, now: u64) -> Option<Grant> {
    let api = match row.pool.as_str() {
        "api-credit" => true,
        "cloud-credit" => false,
        _ => return None,
    };
    let credits = row.credits.clone().unwrap_or_default();
    let remaining = number(&credits, "remaining_dollars");
    let limit = number(&credits, "limit_dollars");
    let retire = (!api)
        .then(|| row.end())
        .flatten()
        .and_then(|(day, _)| clock::epoch_secs(&format!("{day}T00:00:00Z")));
    let expires = [
        reset_epoch(string(&credits, "resets_at").as_deref()),
        retire,
    ]
    .into_iter()
    .flatten()
    .min();
    let read = string(&credits, "unit").as_deref() == Some("usd")
        && remaining.is_some()
        && limit.is_some()
        && expires.is_some();
    let measured = !api || row.answers();
    let ahead = expires.is_some_and(|e| e > now);
    let share = match (read && measured, remaining, limit) {
        (true, Some(remaining), Some(limit)) if limit > 0.0 => Some(if ahead {
            (100.0 * remaining / limit).floor()
        } else {
            0.0
        }),
        _ => None,
    };
    let locked = credits.get("locked_reason").is_some_and(|l| !l.is_null());
    let verdict = if read
        && measured
        && remaining.is_some_and(|r| r > floor)
        && !locked
        && limit.is_some_and(|l| l > 0.0)
        && ahead
    {
        "room"
    } else if (api && row.status == "expired") || (read && measured) {
        "walled"
    } else {
        "unmeasured"
    };
    Some(Grant {
        verdict,
        expires,
        share,
        score: share.unwrap_or(0.0),
    })
}

/// One account judged for one launch.
#[derive(Debug, Clone, PartialEq)]
pub struct Judged {
    pub row: AccountRow,
    /// `room`, `paced`, `walled`, `unmeasured`, `cloud-repo-unset`,
    /// `reserved`, `retired` or `plan-end-invalid`.
    pub verdict: String,
    /// The reading's wall: the binding window's percentage used.
    pub wall: Option<f64>,
    pub binding: Option<Binding>,
    pub claims: u32,
    pub projection: Option<Projection>,
    pub seat: bool,
    pub credits: bool,
    pub grant: Option<Grant>,
    pub score: Option<f64>,
    /// On the chooser's answer, the room rows the choice was made among
    /// (`agent-runtime accounts pick`'s `qualifying_count`), the figure the succession
    /// walk's successor bound and the mark judge's capacity row read; a
    /// named account's judgement counts none.
    pub qualifying: Option<u32>,
    /// A launch, or a lane's running mark on a refused read, found the
    /// reading too old to vouch for the room it shows, or the mark found
    /// that room in a kept credit balance or grant ([`judge`]): nothing
    /// measured the account, whatever figure it kept.
    pub usage_stale: bool,
}

/// A figure as the record spells it: an integral value as an integer, a
/// fraction as it is. The shell callers read the record's `wall` and
/// `effective_headroom_pct` by the pattern `^[0-9]{1,3}$`, the spelling
/// `agent-runtime accounts pick` gives an integer percentage; `60.0` is unreadable
/// to them.
fn figure(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

impl Judged {
    /// The pace of a usable monthly account, even when its reset is unread.
    fn pace(&self) -> Option<Pace> {
        (self.verdict == PACED).then(|| Pace(number(&self.row.raw, "paced_headroom_pct")))
    }

    /// The record a caller reads: the reader's row with the judgement's
    /// fields over it, as `agent-runtime accounts pick` prints them, every integral
    /// figure spelled as an integer ([`figure`]); the rate fields of the
    /// window `wall` names, which are the reader's where that window is
    /// its binding and `one-sample` otherwise (the reader rated no other
    /// window).
    pub fn record(&self) -> Value {
        let mut record = match &self.row.raw {
            Value::Object(m) => m.clone(),
            _ => Map::new(),
        };
        let number = figure;
        record.insert("word".to_owned(), Value::from(self.row.word().text()));
        record.insert("claims".to_owned(), Value::from(self.claims));
        if let Some(count) = self.row.provider_lanes {
            record.insert("lanes".to_owned(), Value::from(count));
        } else {
            record.insert("cross_repo_lanes".to_owned(), Value::from("unread"));
        }
        record.insert("wall".to_owned(), self.wall.map_or(Value::Null, number));
        if let Some(binding) = &self.binding {
            record.insert(
                "binding_bucket".to_owned(),
                Value::from(binding.bucket.as_str()),
            );
            record.insert(
                "binding_resets_at".to_owned(),
                binding
                    .resets_at
                    .as_deref()
                    .map_or(Value::Null, Value::from),
            );
            record.insert("headroom_pct".to_owned(), number(100.0 - binding.pct));
            if !same_window(&self.row, binding) {
                record.insert("usage_rate_state".to_owned(), Value::from("one-sample"));
                record.insert("usage_rate_pct_per_min".to_owned(), Value::Null);
                record.insert("projected_wall_minutes".to_owned(), Value::Null);
            }
        }
        if self.credits {
            record.insert("binding_bucket".to_owned(), Value::from("credits"));
            record.insert("usage_rate_state".to_owned(), Value::from("credits"));
            record.insert("usage_rate_pct_per_min".to_owned(), Value::Null);
            record.insert("projected_wall_minutes".to_owned(), Value::Null);
        }
        if let Some(grant) = &self.grant {
            record.insert(
                "headroom_pct".to_owned(),
                grant.share.map_or(Value::Null, number),
            );
            record.insert("binding_bucket".to_owned(), Value::from("credits"));
            record.insert("binding_resets_at".to_owned(), Value::Null);
            if grant.verdict != "room" {
                record.insert(
                    "refusal".to_owned(),
                    json!({"cause": self.row.pool, "retry_at": Value::Null}),
                );
            }
        }
        match &self.projection {
            Some(p) => {
                record.insert("projected_headroom_pct".to_owned(), number(p.headroom));
                record.insert("burn_pct_per_lane_hour".to_owned(), number(p.burn));
                record.insert(
                    "projected_window".to_owned(),
                    json!({
                        "bucket": p.window.bucket,
                        "pct": number(p.window.pct),
                        "resets_at": p.window.resets_at,
                    }),
                );
            }
            None => {
                record.insert("projected_headroom_pct".to_owned(), Value::Null);
                record.insert("projected_window".to_owned(), Value::Null);
            }
        }
        record.insert(
            "selection_score".to_owned(),
            self.score.map_or(Value::Null, number),
        );
        record.insert("verdict".to_owned(), Value::from(self.verdict.as_str()));
        record.insert(
            "effective_headroom_pct".to_owned(),
            self.wall.map_or(Value::Null, |w| number(100.0 - w)),
        );
        if let Some(qualifying) = self.qualifying {
            record.insert("qualifying_count".to_owned(), Value::from(qualifying));
        }
        record.insert("seat".to_owned(), Value::from(self.seat));
        let mut record = Value::Object(record);
        if let Some(diagnostic) = &self.row.provider_diagnostic {
            diagnostic.record(&mut record);
        }
        record
    }

    /// The earliest moment this walled account could have room: a grant
    /// states none; the projected window's reset where one was projected,
    /// else the binding's.
    fn retry_at(&self) -> Option<String> {
        if self.grant.is_some() {
            return None;
        }
        match &self.projection {
            Some(p) => p.window.resets_at.clone(),
            None => self.binding.as_ref().and_then(|b| b.resets_at.clone()),
        }
    }

    /// The order key of a room row (`lane_selection`, `agent-runtime
    /// accounts pick`): the tier, a grant first, plan windows, Codex
    /// credits last.
    fn tier(&self) -> u8 {
        if self.grant.is_some() {
            0
        } else if self.credits {
            2
        } else {
            1
        }
    }

    fn room_expiry(&self) -> Option<u64> {
        if let Some(grant) = &self.grant {
            return grant.expires;
        }
        if self.credits || self.row.pool != "plan" {
            return None;
        }
        let (day, _) = self.row.end()?;
        let reset = reset_epoch(self.binding.as_ref()?.resets_at.as_deref())?;
        let end = clock::epoch_secs(&format!("{day}T00:00:00Z"))?;
        // Room lost before the binding window refills gets spent first.
        (end < reset).then_some(end)
    }
}

#[derive(Clone, Copy)]
struct Pace(Option<f64>);

impl Pace {
    /// Prefer a known figure and retain preference order at a tie.
    fn outranks(self, earlier: Self) -> bool {
        self.0
            .is_some_and(|pct| earlier.0.is_none_or(|earlier_pct| pct > earlier_pct))
    }
}

/// A provider read that failed without invalidating the judgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderDiagnostic {
    Occupancy(String),
    ReplacementStatus(String),
}

impl ProviderDiagnostic {
    fn record(&self, record: &mut Value) {
        let cause = match self {
            Self::Occupancy(cause) => {
                record["cross_repo_lanes"] = json!("unread");
                cause
            }
            Self::ReplacementStatus(cause) => cause,
        };
        record["cause"] = json!(cause);
    }
}

/// The judge's answer, `agent-runtime accounts pick`'s exits by name.
#[derive(Debug, Clone, PartialEq)]
pub enum PickAnswer {
    /// Exit 0: the account to spend.
    Lane(Judged),
    /// Exit 3: no account qualifies for immediate selection.
    None {
        walled: u32,
        unmeasured: u32,
        walled_resets_at: Option<String>,
        /// Each candidate a grant refused, its directory and the grant's
        /// refusal: the read a caller repairs before a retry.
        refusals: Vec<(String, Value)>,
        exclusions: Vec<(String, String)>,
        /// Details behind an overseer's account refusals or unread Claude accounts.
        diagnostics: BTreeMap<String, String>,
        provider_diagnostic: Option<ProviderDiagnostic>,
        /// An eligible unmeasured account an overseer can take as a fallback.
        fallback: Option<Box<Judged>>,
    },
    /// Exit 3 of `--lane`: the named account is walled.
    Walled(Judged),
    /// Exit 3 of `--lane`: the provider reserved the named account. Its
    /// word refuses it, whatever its room; a caller prints
    /// the word, never the wall's figures.
    Reserved(Judged),
    /// Exit 3 of `--lane`: the named account's stated end has come. The
    /// day and who stated it are the refusal's, never the wall's figures.
    Retired {
        judged: Judged,
        ends: String,
        source: EndSource,
    },
    /// Exit 3 of `--lane`: the request's exclusion
    /// ([`PickRequest::exclude`]) names the account, or
    /// `AGENT_RUNTIME_ACCOUNT_EXCLUDE` does and the read's [`Naming`] refuses
    /// it. Its word refuses it, whatever its room, as a retired one is
    /// refused; the record's `verdict` is `excluded`.
    Excluded(Judged),
    /// Exit 5 of `--lane`: nothing measured the named account, a grant pool
    /// no reading covers among them ([`unmeasured_row`]).
    Unmeasured(Judged),
    /// Exit 5 of the chooser on a grant pool: no grant row measured the
    /// launch (`pick-provider-unmeasured`), a read to repair, never a
    /// window to wait out; and the chooser's answer to a launch whose
    /// model's provider nothing bills ([`unbilled`]).
    ProviderUnmeasured {
        harness: Harness,
        model: String,
        provider_diagnostic: Option<ProviderDiagnostic>,
    },
    /// Exit 5 of `--lane`: the launch names a model whose provider nothing
    /// bills ([`unbilled`]), refused before any row is read. The record
    /// names the harness and the model and carries no `refusal`: the
    /// launcher's named arm reads a refusal it does not know as its judge
    /// failing, and a record with none as `lane-provider-unmeasured`.
    Unbilled { harness: Harness, model: String },
    /// Exit 4 of `--lane`: no row names the directory.
    NoRecord,
    /// Exit 7 of `--lane`: a `cloud-session` host's account that
    /// the caller's repository rule gives no access to this checkout's
    /// repository.
    CloudRepoUnset(Judged),
    /// The judge could not judge: the listing, the fleet or the host's
    /// capabilities unread. Never a verdict.
    Unjudged { cause: String },
}

impl PickAnswer {
    /// Attach an advisory provider failure without changing the verdict.
    pub fn with_provider_diagnostic(mut self, diagnostic: Option<ProviderDiagnostic>) -> Self {
        if let Some(diagnostic) = diagnostic {
            match &mut self {
                Self::Lane(judged)
                | Self::Walled(judged)
                | Self::Reserved(judged)
                | Self::Retired { judged, .. }
                | Self::Excluded(judged)
                | Self::Unmeasured(judged)
                | Self::CloudRepoUnset(judged) => judged.row.provider_diagnostic = Some(diagnostic),
                Self::None {
                    provider_diagnostic,
                    fallback,
                    ..
                } => {
                    if let Some(judged) = fallback {
                        judged.row.provider_diagnostic = Some(diagnostic.clone());
                    }
                    *provider_diagnostic = Some(diagnostic);
                }
                Self::ProviderUnmeasured {
                    provider_diagnostic,
                    ..
                } => {
                    *provider_diagnostic = Some(diagnostic);
                }
                Self::Unbilled { .. } | Self::NoRecord | Self::Unjudged { .. } => {}
            }
        }
        self
    }

    fn provider_diagnostic(&self) -> Option<&ProviderDiagnostic> {
        match self {
            Self::Lane(judged)
            | Self::Walled(judged)
            | Self::Reserved(judged)
            | Self::Retired { judged, .. }
            | Self::Excluded(judged)
            | Self::Unmeasured(judged)
            | Self::CloudRepoUnset(judged) => judged.row.provider_diagnostic.as_ref(),
            Self::None {
                provider_diagnostic,
                ..
            }
            | Self::ProviderUnmeasured {
                provider_diagnostic,
                ..
            } => provider_diagnostic.as_ref(),
            Self::Unbilled { .. } | Self::NoRecord | Self::Unjudged { .. } => None,
        }
    }

    /// `agent-runtime accounts pick`'s exit status for this answer.
    pub fn exit(&self) -> i32 {
        match self {
            PickAnswer::Lane(_) => 0,
            PickAnswer::None { .. }
            | PickAnswer::Walled(_)
            | PickAnswer::Reserved(_)
            | PickAnswer::Retired { .. }
            | PickAnswer::Excluded(_) => 3,
            PickAnswer::NoRecord => 4,
            PickAnswer::Unmeasured(_)
            | PickAnswer::ProviderUnmeasured { .. }
            | PickAnswer::Unbilled { .. } => 5,
            PickAnswer::CloudRepoUnset(_) => 7,
            PickAnswer::Unjudged { .. } => 1,
        }
    }

    /// Exit status for the second-opinion room check's `--env` form.
    pub fn env_exit(&self) -> i32 {
        if matches!(self, Self::Lane(judged) if judged.pace().is_some()) {
            6
        } else {
            self.exit()
        }
    }

    /// The reply a caller reads: the answer's word, the exit it maps to,
    /// and the record or the counts `agent-runtime accounts pick` prints.
    pub fn reply(&self) -> Value {
        let (answer, mut record) = match self {
            PickAnswer::Lane(j) => ("lane", j.record()),
            PickAnswer::None {
                walled,
                unmeasured,
                walled_resets_at,
                refusals,
                exclusions,
                diagnostics,
                ..
            } => (
                "none",
                json!({
                    "walled": walled,
                    "unmeasured": unmeasured,
                    "qualifying_count": 0,
                    "walled_resets_at": walled_resets_at,
                    "refusals": refusals.iter().map(|(d, r)| json!({"config_dir": d, "refusal": r})).collect::<Vec<Value>>(),
                    "exclusions": exclusions.iter().map(|(d, r)| json!({"config_dir": d, "reason": r})).collect::<Vec<Value>>(),
                    "diagnostics": diagnostics,
                }),
            ),
            PickAnswer::Walled(j) => ("walled", j.record()),
            PickAnswer::Reserved(j) => ("reserved", j.record()),
            PickAnswer::Retired { judged, .. } => ("retired", judged.record()),
            PickAnswer::Excluded(j) => ("excluded", j.record()),
            PickAnswer::Unmeasured(j) => ("unmeasured", j.record()),
            PickAnswer::ProviderUnmeasured { harness, model, .. } => {
                let mut record = json!({"harness": harness, "model": model, "refusal": {"cause": "provider-unmeasured", "retry_at": Value::Null}});
                if harness.pool(model) == "gateway"
                    && let Some((provider, _)) = model.split_once('/')
                {
                    record["provider"] = json!(provider);
                }
                ("unmeasured", record)
            }
            PickAnswer::Unbilled { harness, model } => {
                ("unmeasured", json!({"harness": harness, "model": model}))
            }
            PickAnswer::NoRecord => ("no-record", Value::Null),
            PickAnswer::CloudRepoUnset(j) => ("cloud-repo-unset", j.record()),
            PickAnswer::Unjudged { cause } => {
                let mut record = json!({"cause": cause});
                // Orch's single-pick host refusal is a failed accounts read.
                if cause.starts_with("account-unjudged step=host ") {
                    record["cross_repo_lanes"] = json!("unread");
                }
                ("unjudged", record)
            }
        };
        if matches!(self, Self::None { .. } | Self::ProviderUnmeasured { .. })
            && let Some(diagnostic) = self.provider_diagnostic()
        {
            diagnostic.record(&mut record);
        }
        json!({"answer": answer, "exit": self.exit(), "record": record})
    }
}

/// The seats from this machine's records and the provider's `seat=1`
/// rows, and local lane charges from the fleet and recorded workers.
/// Each launch charges the seats that will remain, the larger of the local
/// and provider lane counts, and the candidate. A `cloud-session` host also
/// supplies the accounts it may launch on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FleetFacts {
    /// The controllers seated per canonical config dir ([`FleetFacts::seat`]).
    pub seats: BTreeMap<String, u32>,
    /// The seats that remain for the caller's successor per canonical config dir.
    pub others: BTreeMap<String, u32>,
    pub charges: BTreeMap<String, u32>,
    /// The billed harness and canonical account of a replacement's
    /// predecessor proved present in the provider's lane total.
    pub replaced_provider_lane: Option<(Harness, String)>,
    /// The instant, as epoch seconds, each charged lane began spending on
    /// its account, per canonical config dir, where its record names one:
    /// this repository's lanes live at a usage sample are the charged lanes
    /// whose instant is at or before it.
    pub started: BTreeMap<String, Vec<u64>>,
    /// On a `cloud-session` host, the config dirs the caller's repository rule
    /// gives this checkout's repository; `None` for every other launch.
    pub cloud_repo: Option<Vec<String>>,
    /// The pick places a relaunch's successor (`--replaces`). A turn end
    /// holds on a usage reading its provider refuses, so a refused
    /// reading's kept figure is no room for the successor: it would land
    /// back on the account and hold again while the refusal stands.
    pub relaunch: bool,
}

impl FleetFacts {
    /// The seats from this machine's seat records, `local`, and the
    /// provider's `seat=1` rows among `rows`. An account counts each
    /// controller whose recorded harness holds it, and one where none is
    /// recorded here and the provider marks it. The mark names no
    /// controller. If the caller's own seat is proved live, the mark on
    /// that account is already covered by the local seats. A mark with no
    /// held local seat remains charged when the caller is replaced.
    pub fn seat(&mut self, rows: &[AccountRow], local: &crate::group::Seats) {
        let mut others = local.others.clone();
        let mut seats = others.clone();
        if let Some((account, true)) = &local.own {
            *seats.entry(account.clone()).or_insert(0) += 1;
        }
        for row in rows.iter().filter(|r| r.seat) {
            if !seats.contains_key(&row.canon) {
                seats.insert(row.canon.clone(), 1);
                others.insert(row.canon.clone(), 1);
            }
        }
        self.seats = seats;
        self.others = others;
    }
}

struct Judgment {
    measured: Judged,
    standing: Standing,
    cloud_repo_unset: bool,
    model_wall: Option<String>,
}

/// Judge one row for `req`: the one limit every pick, handoff mark and
/// overseer mark is held to. The bound is the request's, or the setting,
/// on every account. A lane or overseer launch charges the candidate plus
/// every live lane and seated controller that will remain after launch.
/// The local lane count covers the
/// fleet and recorded workers. The provider's count covers all its
/// repositories and can overlap the local count, so use the larger one.
fn judge(
    row: &AccountRow,
    req: &PickRequest,
    facts: &FleetFacts,
    settings: &AccountSettings,
    today: &str,
    now: u64,
) -> Judgment {
    let max_pct = req.bound().unwrap_or(settings.max_pct);
    let max = f64::from(max_pct);
    let launch = req.launch();
    let monthly = MonthlyRoom::read(row, now);
    let ordinary = |window: &Binding| monthly.is_none() || window.bucket != MONTHLY;
    let local_claims = facts.charges.get(&row.canon).copied().unwrap_or(0);
    let replaced = facts
        .replaced_provider_lane
        .as_ref()
        .is_some_and(|(harness, account)| *harness == row.harness && account == &row.canon);
    let provider_claims = row
        .provider_lanes
        .unwrap_or(0)
        .saturating_sub(u32::from(replaced));
    let claims = local_claims.max(provider_claims);
    // The lanes live at the reading's sample: the local charged lanes that
    // began spending on the account at or before it, plus the provider's
    // lanes beyond the local count. Those belong to other repositories and
    // carry no start, so they count at the sample (`projection` states the
    // limit this sets after another repository's burst). A reading with no
    // sample age uses one lane where any is charged. The local lanes that
    // began after the sample are the ones a refused mark charges beyond
    // the measured rate.
    let (sampled, after) = match row.usage_age_s {
        None => (u32::from(claims > 0), 0),
        Some(age) => {
            let sample_at = now as f64 - age;
            let starts = facts.started.get(&row.canon).map_or(&[][..], Vec::as_slice);
            let local = starts.iter().filter(|s| **s as f64 <= sample_at).count() as u32;
            (
                local + provider_claims.saturating_sub(local_claims),
                starts.len() as u32 - local,
            )
        }
    };
    let bind_session = own_question(req)
        || (!launch && row.harness == Harness::Claude && row.measured_through == batch::SUPPLIED);
    let plan = lane_binding(row, req.model.as_deref(), req.binding_floor);
    let session = plan
        .as_ref()
        .filter(|_| launch || bind_session)
        .and_then(|_| session_window(row));
    let binding = match (bind_session, &session) {
        (true, Some(session)) => plan.and_then(|b| max_binding(vec![b, session.clone()])),
        (true, None) | (false, _) => plan,
    };
    let wall = binding.as_ref().map(|b| b.pct);
    let pool = matches!(row.harness, Harness::Copilot | Harness::Pi);
    // A named overseer start can omit projection. Its local sign-in check
    // still identifies a start, where a paced account remains a fallback.
    let running_mark = !launch && !req.opens_here && req.min_headroom_pct.is_some();
    let refused_mark = running_mark && !req.for_overseer && row.status == "rate_limited";
    // A refused lane mark's drain charges every seat, a pool's included.
    let seated = if launch && req.for_overseer {
        facts.others.get(&row.canon)
    } else if launch || refused_mark || (!req.for_overseer && !pool) {
        facts.seats.get(&row.canon)
    } else {
        None
    };
    let seats = seated.copied().unwrap_or(0);
    let seat = seats > 0;
    let spending = u64::from(claims) + if launch { u64::from(seats) + 1 } else { 0 };
    let spenders = Spenders {
        spending,
        lanes: claims,
        sampled,
        seats,
        sharing: if pool && !launch { 0 } else { seats },
        after,
    };
    let burn = f64::from(settings.burn_pct_per_hour);
    let project = |b: &Binding| projection(row, b, &spenders, burn);
    // Each window that can stop the session is projected, the binding,
    // every plan window the lane spends beside it and the 5-hour window,
    // and the least projected room decides (the binding at a tie): a window
    // with less raw room can hold more once each is charged at its own
    // length's burn.
    let windows: Vec<Binding> = match &binding {
        Some(binding) => std::iter::once(binding.clone())
            .chain(plan_windows(row, req.model.as_deref(), req.binding_floor))
            .chain(session.clone())
            .collect(),
        None => Vec::new(),
    };
    let projections: Vec<Projection> = windows.iter().map(project).collect();
    let monthly_verdict = monthly.map(|monthly| {
        if !running_mark {
            monthly.verdict(max)
        } else if 100_u32
            .checked_sub(max_pct)
            .is_some_and(|mark| monthly.reaches_mark(mark))
        {
            "walled"
        } else {
            "room"
        }
    });
    // A reading older than one lane at a window's burn takes to spend the
    // room it shows on that window below the bound vouches for no room
    // there, on every window that can stop the start: each plan window the
    // lane spends beside the binding, a model window a measured weekly burn
    // leaves behind included, and the 5-hour window. A provider's row with
    // no `observed-age` states no reading time, and the provider protocol
    // serves a backed-off reading's figures only while that reading is
    // fresh (orch's lane-host schema, Accounts rows), so it is judged on its
    // figures alone.
    //
    // A lane's running mark on a read the provider refused with a 429 is
    // answered from the kept window figures, which the account drains
    // behind them ([`Projection`]'s `drain`): they vouch for room only
    // while that drain over their age leaves room above the mark on each
    // window, a monthly pool's balance included. No kept credit balance or
    // grant vouches there, since nothing measures how fast it drains. A
    // reading the provider served is judged on its figures, and a
    // controller's read of its own account keeps its figures for the marks
    // and the succession it feeds.
    let stale = if (launch || refused_mark) && binding.is_some() {
        plan_windows(row, req.model.as_deref(), req.binding_floor)
            .iter()
            .map(|window| (window, row.usage_age_s))
            .chain(session.as_ref().map(|window| (window, row.session_age_s)))
            .find_map(|(window, age)| {
                let age = age?;
                let room = match monthly.filter(|_| window.bucket == MONTHLY) {
                    Some(monthly) if refused_mark => monthly.left + max - 100.0,
                    Some(monthly) if monthly.paced.is_some() || window.pct >= max => monthly.left,
                    Some(_) | None => max - window.pct,
                };
                let projected = project(window);
                let spend = if launch {
                    projected.burn
                } else {
                    projected.drain
                };
                (age / 3600.0 * spend >= room).then(|| (age, window.bucket.clone()))
            })
    } else {
        None
    };
    let overseer_opening = launch && req.for_overseer && req.opens_here;
    // Labelled windows lack measured burn. Reserve room for the first turns,
    // up to half the usable range. Stale readings keep the ordinary bound for
    // unmeasured fallback.
    let model_opening_reserve = req
        .min_headroom_pct
        .filter(|_| overseer_opening && stale.is_none())
        .map_or(0.0, |mark| f64::from(mark).min(max / 2.0));
    let opening_room = |p: &Projection| match p.window.label {
        Some(_) => p.headroom - model_opening_reserve,
        None => p.headroom,
    };
    let least_opening_room =
        |a: &&Projection, b: &&Projection| opening_room(a).total_cmp(&opening_room(b));
    let projection = projections.iter().min_by(least_opening_room);
    // A spent 5-hour window admits no start until its reset, whatever the
    // other figures hold.
    let spent = launch.then(|| row.session_spent_until(now)).flatten();
    let ordinary_projection = if monthly.is_some() {
        projections
            .iter()
            .filter(|p| ordinary(&p.window))
            .min_by(least_opening_room)
    } else {
        projection
    };
    let projection = match &spent {
        Some(reset) => binding.as_ref().map(|_| Projection::spent(reset)),
        None => ordinary_projection
            .filter(|p| 100.0 - opening_room(p) >= max)
            .or(projection)
            .cloned(),
    };
    let judged_wall = if launch {
        if monthly.is_none() || spent.is_some() {
            projection.as_ref()
        } else {
            ordinary_projection
        }
        .map(|p| 100.0 - opening_room(p))
    } else if binding.as_ref().is_some_and(|window| !ordinary(window)) {
        windows
            .iter()
            .filter(|window| ordinary(window))
            .map(|window| window.pct)
            .max_by(f64::total_cmp)
    } else {
        wall
    };
    let grant = grant(row, settings.cloud_credit_floor as f64, now);
    let reads = Reads::of(
        row,
        judged_wall,
        max,
        grant.as_ref(),
        settings.codex_credit_floor as f64,
        monthly_verdict,
    );
    let standing = standing_for(row, req, today);
    let credits = reads == Reads::Credits && standing == Standing::Open;
    let verdict = match &standing {
        Standing::Reserved => "reserved",
        Standing::Retired { .. } => "retired",
        Standing::EndUnread { .. } => "plan-end-invalid",
        Standing::Open => reads.verdict(),
    };
    let cloud_repo_unset = facts
        .cloud_repo
        .as_ref()
        .is_some_and(|admitted| !admitted.contains(&row.config_dir));
    let verdict = if cloud_repo_unset {
        "cloud-repo-unset"
    } else {
        verdict
    };
    let refused_relaunch = facts.relaunch && row.status == "rate_limited";
    // Only a window wall's room is judged by its age. On a refused lane
    // mark a credit balance or a grant answers room from a kept figure no
    // drain bounds, so it vouches for none; a row that states no reading
    // age is judged on its figures, as above.
    let vouches = matches!(verdict, "room" | PACED);
    let stale = match reads {
        Reads::Wall(read) if vouches && read.verdict == verdict => stale,
        Reads::Credits | Reads::Grant(_) if vouches && refused_mark => row.usage_age_s.map(|age| {
            let bucket = binding.as_ref().map(|b| b.bucket.clone());
            (
                age,
                bucket
                    .or_else(|| row.binding_bucket.clone())
                    .unwrap_or_default(),
            )
        }),
        Reads::PlanEnded | Reads::Grant(_) | Reads::Credits | Reads::Wall(_) => None,
    };
    let verdict = match verdict {
        "room" | PACED if refused_relaunch || stale.is_some() => "unmeasured",
        verdict => verdict,
    };
    let score = if let Some(grant) = &grant {
        Some(grant.score)
    } else if credits {
        row.credits
            .as_ref()
            .and_then(|c| c.get("balance"))
            .and_then(Value::as_f64)
    } else {
        let weighted = |p: &Projection| {
            let hours = reset_epoch(p.window.resets_at.as_deref())
                .map(|reset| (reset as f64 - now as f64).max(0.0) / 3600.0);
            p.headroom * reset_bonus(hours, window_hours(&p.window.bucket))
        };
        // Each window's room weighted by its own reset, the least ranking
        // the account: weighting only the deciding window's room would let
        // more spending on a window with a larger reset bonus raise the score as
        // that window takes over the decision.
        match &spent {
            Some(_) => projection.as_ref().map(weighted),
            None => projections
                .iter()
                .map(weighted)
                .min_by(|a, b| a.total_cmp(b)),
        }
    };
    let mut row = row.clone();
    row.state_end(today);
    if let Some(raw) = row.raw.as_object_mut() {
        let judged_pct = match reads {
            Reads::Wall(read) => read.judged_pct,
            Reads::PlanEnded | Reads::Grant(_) | Reads::Credits => None,
        };
        raw.insert("max_pct".to_owned(), Value::from(max_pct));
        raw.insert(
            "judged_pct".to_owned(),
            judged_pct.map_or(Value::Null, figure),
        );
        raw.insert("spending_sessions".to_owned(), Value::from(spending));
        if let Some(paced) = monthly.and_then(|monthly| monthly.paced) {
            raw.insert("paced_headroom_pct".to_owned(), figure(paced));
        }
    }
    if let Some((age, bucket)) = stale.as_ref().filter(|_| !refused_relaunch) {
        // The stable key leads for the programs that read it; the reading's
        // own detail, such as a 429's refusal, follows.
        let detail = match row.detail.as_deref().filter(|d| !d.is_empty()) {
            Some(prior) => format!("usage-stale age_s={age} window={bucket}; {prior}"),
            None => format!("usage-stale age_s={age} window={bucket}"),
        };
        if let Some(raw) = row.raw.as_object_mut() {
            raw.insert("detail".to_owned(), Value::from(detail.as_str()));
        }
        row.detail = Some(detail);
    }
    let model_wall = projection.as_ref().and_then(|p| {
        let label = p.window.label.as_deref()?;
        (overseer_opening
            && verdict == "walled"
            && !row.rejected
            && matches!(reads, Reads::Wall(_))
            && judged_wall.is_some_and(|wall| wall >= max))
        .then(|| format!("model-window label={label} pct={}", p.window.pct))
    });
    let measured = Judged {
        row,
        verdict: verdict.to_owned(),
        wall,
        binding,
        claims,
        projection,
        seat,
        credits,
        grant,
        score,
        qualifying: None,
        usage_stale: stale.is_some(),
    };
    Judgment {
        measured,
        standing,
        cloud_repo_unset,
        model_wall,
    }
}

/// The verdict of an account a request's exclusion covers.
const EXCLUDED: &str = "excluded";
const NOT_SIGNED_IN: &str = "not-signed-in";
pub(super) const PLAN_ENDED: &str = "plan_ended";
/// The declared credential's usage 429 when the folder supplies the reading.
const DECLARED_USAGE_429: &str = "declared_usage_429";

/// Whether `req` is a controller's question about one account by name: the
/// read of its own account at its trigger (`Caller::own_account`) and the
/// walk's keep of the caller's own account. A controller already running
/// on an account kept from workers may stay on it, so that question reads
/// the account's figures; every choice among accounts refuses it.
fn own_question(req: &PickRequest) -> bool {
    req.for_overseer && req.lane.is_some()
}

/// Whether the pick measures the declared token of a configured Claude
/// home. Only a session opening here also checks launch sign-in.
fn measures_declared_token(req: &PickRequest, billed: Harness) -> bool {
    billed == Harness::Claude && (req.opens_here || own_question(req))
}

/// Whether `req.exclude`'s directories name the account: refused by every
/// pick, one named at an entry point included.
fn exclude_lane(row: &AccountRow, req: &PickRequest) -> bool {
    req.exclude.iter().any(|d| wall::canon(d) == row.canon)
}

/// Whether `req` leaves the account out by name: `req.exclude`'s
/// directories, and the owner's exclusion, which keeps an account from
/// every pick but a controller's question about its own account and a
/// read named at an entry point, which reads only the first ([`named`]).
fn left_out(row: &AccountRow, req: &PickRequest) -> bool {
    exclude_lane(row, req) || (row.excluded && !own_question(req))
}

struct Resolved {
    billed: Harness,
    rows: Vec<AccountRow>,
    files: usage::TokenFiles,
}

/// What a pick for `req` reads of `rows` before it judges any account: the
/// harness the request's model bills, and the rows resolved to the one
/// reading per account a pick judges ([`resolve`]). `None` where the model
/// bills no harness. Where the request measures declared token files, an
/// unreadable declaration refuses the whole pick, as the roster does.
fn resolved(
    rows: &[AccountRow],
    req: &PickRequest,
    tokens: &settings::Judged<Vec<(String, PathBuf)>>,
    now: u64,
    missing_sign_ins: &mut BTreeMap<String, String>,
) -> std::result::Result<Option<Resolved>, String> {
    let model = req.model.as_deref().unwrap_or("");
    let Some(billed) = req.harness.billed(model) else {
        return Ok(None);
    };
    let files = if measures_declared_token(req, billed) {
        usage::token_files(tokens).map_err(|e| e.to_string())?
    } else {
        usage::TokenFiles::none()
    };
    let rows = resolve(
        rows,
        billed,
        ReadingSelection::Pick,
        req,
        &files,
        now,
        missing_sign_ins,
    );
    Ok(Some(Resolved {
        billed,
        rows,
        files,
    }))
}

/// Whether a resolved row is billed under the launch's harness `billed`
/// and spends the request's pool.
fn candidate(row: &AccountRow, billed: Harness, req: &PickRequest) -> bool {
    row.bills(billed, req.harness.pool(req.model.as_deref().unwrap_or("")))
}

/// The resolved rows a choice among accounts for `req` judges: the
/// candidates the owner configured that the request leaves in by name. The
/// pick judges each, and the reset holders are drawn from the same set
/// ([`Roster::reset_holders`]).
fn choosable<'a>(
    rows: &'a [AccountRow],
    billed: Harness,
    req: &'a PickRequest,
) -> impl Iterator<Item = &'a AccountRow> + 'a {
    rows.iter()
        .filter(move |r| candidate(r, billed, req) && r.configured && !left_out(r, req))
}

/// The account's standing for `req`: its word's, except that a
/// controller's question about its own account reads a provider's
/// reservation and a stated end as no refusal, as it reads the owner's
/// exclusion.
fn standing_for(row: &AccountRow, req: &PickRequest, today: &str) -> Standing {
    row.standing_for(today, own_question(req))
}

/// One supplied account judged for `req`: the judgement, its verdict
/// `excluded` where the request leaves the account out ([`left_out`]),
/// whatever was read of it. The judgement a supplied batch reports per
/// row: no person named its rows for a start, so the owner's exclusion
/// refuses them as it refuses a choice.
pub fn judge_one(
    row: &AccountRow,
    req: &PickRequest,
    facts: &FleetFacts,
    settings: &AccountSettings,
    now: u64,
) -> Judged {
    let mut judged = judge(row, req, facts, settings, &today(now), now).measured;
    if left_out(row, req) {
        judged.verdict = EXCLUDED.to_owned();
    }
    judged
}

/// The pick over `rows`: the candidates are the configured rows billed
/// under the launch's harness and spending its pool, the directories
/// `req.exclude` names and the accounts `AGENT_RUNTIME_ACCOUNT_EXCLUDE` names left
/// out; each is judged on its projected wall; the room rows are ordered by
/// tier (a grant first, plan windows, Codex credits last), the room's expiry
/// (a grant's end or a stated plan end before the binding window's reset),
/// the score, fewer claims, more projected headroom and the lower wall, a
/// seat ranked as any account is; the first is the lane. With `lane` named,
/// that one row is judged alone: one `req.exclude` names is refused by
/// its word, `excluded`, as a retired one is, whatever was read of it, and
/// so is one `AGENT_RUNTIME_ACCOUNT_EXCLUDE` names where `naming` refuses it
/// ([`Naming`]); a Pi root on
/// a grant pool that no row holds is judged on the row nothing measured
/// ([`unmeasured_row`]), `unmeasured`. A request that carries Pi's read of
/// its root's key takes that root's answer ([`keyed`]) on the same row.
/// Any other directory no row holds is
/// no record: [`pick_fleet`] measures a named directory that exists, so it
/// is one that does not.
pub fn pick(
    rows: &[AccountRow],
    req: &PickRequest,
    naming: Naming,
    facts: &FleetFacts,
    settings: &AccountSettings,
    tokens: &settings::Judged<Vec<(String, PathBuf)>>,
    now: u64,
) -> PickAnswer {
    let today = today(now);
    let model = req.model.as_deref().unwrap_or("");
    if let (Some(lane), Some(key)) = (&req.lane, &req.provider_key)
        && req.harness.checks_pi_root_key(model)
    {
        return keyed(
            named(
                &unmeasured_row(lane, req.harness.pool(model), settings),
                req,
                naming,
                facts,
                settings,
                now,
            ),
            key,
        );
    }
    let mut diagnostics = BTreeMap::new();
    let Resolved {
        billed,
        rows,
        files,
    } = match resolved(rows, req, tokens, now, &mut diagnostics) {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return unbilled_answer(req),
        Err(cause) => return PickAnswer::Unjudged { cause },
    };
    let rows = &rows;
    let pool = req.harness.pool(model);
    // The named Pi pools need a reading specific to the model's provider.
    let provider_pool =
        req.harness == Harness::Pi && matches!(pool, "api-credit" | "copilot" | "gateway");
    if let Some(lane) = &req.lane {
        let canon = wall::canon(lane);
        return match rows
            .iter()
            .find(|r| r.canon == canon && candidate(r, billed, req))
        {
            Some(row) => named(row, req, naming, facts, settings, now),
            None if provider_pool => named(
                &unmeasured_row(lane, pool, settings),
                req,
                naming,
                facts,
                settings,
                now,
            ),
            None => PickAnswer::NoRecord,
        };
    }
    let candidates = rows.iter().filter(|r| candidate(r, billed, req)).count();
    let mut model_walls = BTreeMap::new();
    let judged: Vec<Judged> = choosable(rows, billed, req)
        .map(|row| {
            let judgment = judge(row, req, facts, settings, &today, now);
            if !judgment.cloud_repo_unset {
                retirement_notice(&judgment.measured.row, &judgment.standing);
            }
            if let Some(detail) = judgment.model_wall {
                model_walls.insert(row.config_dir.clone(), detail);
            }
            judgment.measured
        })
        .collect();
    let mut room: Vec<_> = judged
        .iter()
        .filter(|j| j.verdict == "room")
        .map(|j| (j.room_expiry().unwrap_or(u64::MAX), j))
        .collect();
    room.sort_by(|(a_expiry, a), (b_expiry, b)| {
        let neg = |v: Option<f64>| v.map(|n| -n);
        a.tier()
            .cmp(&b.tier())
            .then(a_expiry.cmp(b_expiry))
            .then(
                neg(a.score)
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(&neg(b.score).unwrap_or(f64::INFINITY)),
            )
            .then(a.claims.cmp(&b.claims))
            .then(
                neg(a.projection.as_ref().map(|p| p.headroom))
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(
                        &neg(b.projection.as_ref().map(|p| p.headroom)).unwrap_or(f64::INFINITY),
                    ),
            )
            .then(
                a.wall
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(&b.wall.unwrap_or(f64::INFINITY)),
            )
    });
    if let Some((_, chosen)) = room.first() {
        let mut chosen = (*chosen).clone();
        chosen.qualifying = Some(room.len() as u32);
        return PickAnswer::Lane(chosen);
    }
    if let Some((_, chosen)) = judged
        .iter()
        .filter_map(|judged| Some((judged.pace()?, judged)))
        .reduce(|earlier, candidate| {
            if candidate.0.outranks(earlier.0) {
                candidate
            } else {
                earlier
            }
        })
    {
        let mut chosen = chosen.clone();
        chosen.qualifying = Some(0);
        return PickAnswer::Lane(chosen);
    }
    let walled: Vec<&Judged> = judged.iter().filter(|j| j.verdict == "walled").collect();
    let unmeasured = judged.iter().filter(|j| j.verdict == "unmeasured").count() as u32;
    if provider_pool && walled.is_empty() && (candidates == 0 || unmeasured > 0) {
        return PickAnswer::ProviderUnmeasured {
            harness: req.harness,
            model: model.to_owned(),
            provider_diagnostic: None,
        };
    }
    let mut exclusions: Vec<_> = judged
        .iter()
        .filter(|j| j.verdict != "room")
        .map(|j| (j.row.config_dir.clone(), j.verdict.clone()))
        .collect();
    if req.for_overseer && billed == Harness::Claude {
        exclusions.extend(
            diagnostics
                .keys()
                .map(|dir| (dir.clone(), NOT_SIGNED_IN.to_owned())),
        );
        exclusions.extend(
            rows.iter()
                .filter(|r| candidate(r, billed, req) && r.configured && left_out(r, req))
                .map(|r| (r.config_dir.clone(), EXCLUDED.to_owned())),
        );
        for j in judged.iter().filter(|j| j.verdict == "unmeasured") {
            let detail = match (j.row.status.as_str(), j.binding.as_ref(), &j.row.detail) {
                ("ok", None, Some(detail)) => format!("no-eligible-usage-window; {detail}"),
                ("ok", None, None) => "no-eligible-usage-window".to_owned(),
                (_, _, Some(detail)) => detail.clone(),
                (status, _, None) => status.to_owned(),
            };
            diagnostics.insert(j.row.config_dir.clone(), detail);
        }
    }
    diagnostics.extend(model_walls);
    PickAnswer::None {
        walled: walled.len() as u32,
        unmeasured,
        walled_resets_at: walled.iter().filter_map(|j| j.retry_at()).min(),
        refusals: judged
            .iter()
            .filter_map(|j| {
                let refusal = j.record().get("refusal")?.clone();
                Some((j.row.config_dir.clone(), refusal))
            })
            .collect(),
        exclusions,
        diagnostics,
        provider_diagnostic: None,
        fallback: fallback(&judged, req, &files, now).map(Box::new),
    }
}

/// An overseer's choice with no measured account may use the account whose usage
/// query was refused with a 429 and kept no figure, or one the judge read
/// too old to vouch for room ([`Judged::usage_stale`]), with a held stored
/// login beside a declared token file, and whose 5-hour window neither a session-limit
/// report nor its kept figure holds spent
/// ([`AccountRow::session_spent_until`]), the fewest claims first,
/// then listing order. A usage 429 is eligible only where no reading
/// confirmed an ended plan. Only the launch credential's usage 429 qualifies,
/// even when another credential supplies the figure. A token renewal 429
/// posted no usage query.
/// Unreachable, unauthorized and empty readings provide no fallback. A spent window
/// admits no start until its reset, and with no plan window read the judge
/// reads it unmeasured rather than walled, so it is refused here. Nothing measured
/// the account taken, so the walk names it unmeasured.
fn fallback(
    judged: &[Judged],
    req: &PickRequest,
    files: &usage::TokenFiles,
    now: u64,
) -> Option<Judged> {
    if !req.for_overseer || req.lane.is_some() {
        return None;
    }
    judged
        .iter()
        .filter(|j| {
            if j.verdict != "unmeasured"
                || (j.row.headroom_pct.is_some() && !j.usage_stale)
                || j.row.session_spent_until(now).is_some()
            {
                return false;
            }
            if files.declared(&j.row.config_dir).is_none() {
                return j.row.usage_refused_429();
            }
            let launch_refused = j.row.raw[DECLARED_USAGE_429]
                .as_bool()
                .unwrap_or_else(|| j.row.usage_refused_429());
            launch_refused
                && usage::stored_login(j.row.harness, &j.row.config_dir, now)
                    == usage::StoredLogin::Held
        })
        .min_by_key(|j| j.claims)
        .cloned()
}

/// A `--lane` pick's answer for `row`: `excluded` where the request
/// leaves it out by name or `naming` refuses the owner's exclusion
/// ([`Naming`]), else [`named_answer`] on its one judgement.
fn named(
    row: &AccountRow,
    req: &PickRequest,
    naming: Naming,
    facts: &FleetFacts,
    settings: &AccountSettings,
    now: u64,
) -> PickAnswer {
    let refused = match naming {
        Naming::Judge => left_out(row, req),
        Naming::Person => exclude_lane(row, req),
    };
    let today = today(now);
    let Judgment {
        mut measured,
        standing,
        ..
    } = judge(row, req, facts, settings, &today, now);
    if refused {
        measured.verdict = EXCLUDED.to_owned();
        return PickAnswer::Excluded(measured);
    }
    retirement_notice(&measured.row, &standing);
    named_answer(measured, standing)
}

/// A named Pi root's answer from its unmeasured row and Pi's read of its key:
/// that row's `unmeasured` is the account to spend where Pi reads the key
/// ready, its record's `scope` `unmeasured` as the walk's kept account
/// carries it, and stays `unmeasured`, exit 5, where Pi does not, with
/// Pi's status and reason as the record's `refusal` (`cause=provider-key`).
/// Every other answer, an exclusion and a stated end among them, refuses
/// by its own word.
fn keyed(answer: PickAnswer, key: &ProviderKey) -> PickAnswer {
    let mut judged = match answer {
        PickAnswer::Unmeasured(judged) => judged,
        other @ (PickAnswer::Lane(_)
        | PickAnswer::None { .. }
        | PickAnswer::Walled(_)
        | PickAnswer::Reserved(_)
        | PickAnswer::Retired { .. }
        | PickAnswer::Excluded(_)
        | PickAnswer::ProviderUnmeasured { .. }
        | PickAnswer::Unbilled { .. }
        | PickAnswer::NoRecord
        | PickAnswer::CloudRepoUnset(_)
        | PickAnswer::Unjudged { .. }) => return other,
    };
    let (field, value) = match key {
        ProviderKey::Ready => ("scope", json!("unmeasured")),
        ProviderKey::Refused { status, reason } => (
            "refusal",
            json!({"cause": "provider-key", "status": status, "reason": reason, "retry_at": Value::Null}),
        ),
    };
    if let Value::Object(raw) = &mut judged.row.raw {
        raw.insert(field.to_owned(), value);
    }
    match key {
        ProviderKey::Ready => PickAnswer::Lane(judged),
        ProviderKey::Refused { .. } => PickAnswer::Unmeasured(judged),
    }
}

/// A `--lane` pick's answer from its one judgement: the word's refusal
/// where the word refused it (an end nobody can read is no verdict, so it
/// is unjudged with the cause), else the windows' answer by
/// `agent-runtime accounts pick --account`'s exits.
fn named_answer(judged: Judged, standing: Standing) -> PickAnswer {
    match standing {
        Standing::Reserved => PickAnswer::Reserved(judged),
        Standing::Retired { date, source } => PickAnswer::Retired {
            judged,
            ends: date,
            source,
        },
        Standing::EndUnread { value } => PickAnswer::Unjudged {
            cause: format!("plan-end-invalid alias={} value={value}", judged.row.alias),
        },
        Standing::Open => match judged.verdict.as_str() {
            "room" | PACED => PickAnswer::Lane(judged),
            "unmeasured" => PickAnswer::Unmeasured(judged),
            "cloud-repo-unset" => PickAnswer::CloudRepoUnset(judged),
            _ => PickAnswer::Walled(judged),
        },
    }
}

fn retirement_notice(row: &AccountRow, standing: &Standing) {
    use std::io::Write as _;
    let Standing::Retired { date, source } = standing else {
        return;
    };
    let _ = writeln!(
        std::io::stderr().lock(),
        "agent-runtime: account-retired account={} ends={date} source={}",
        row.alias,
        source.stated_by()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Retirement;

    pub(super) fn settings() -> AccountSettings {
        AccountSettings {
            retire: vec![Retirement {
                name: "oldclaude".to_owned(),
                date: "2026-10-20".to_owned(),
            }],
            max_pct: 95,
            burn_pct_per_hour: 5,
            controller_headroom_pct: 5,
            codex_credit_floor: 5000,
            cloud_credit_floor: 10,
            copilot_pool: Vec::new(),
            exclude: Vec::new(),
            aliases: Vec::new(),
            account_dirs: Vec::new(),
            codex_home: None,
            usage_ttl: 300,
            usage_max_age: 0,
            claude_usage_url: String::new(),
            codex_usage_url: String::new(),
            claude_token_url: String::new(),
            claude_client_id: None,
        }
    }

    fn row(json: Value) -> AccountRow {
        AccountRow::parse(&json, &settings()).expect("a row")
    }

    #[test]
    fn an_independent_wall_carries_no_judged_window_percentage() {
        let cases = [
            json!({"unified_status": "rejected"}),
            json!({"monthly_pct": 100}),
        ];
        let req = PickRequest {
            projected: true,
            max_pct: Some(90),
            ..PickRequest::new(Harness::Claude)
        };
        for case in cases {
            let mut raw = json!({
                "config_dir": "/h/.claude", "harness": "claude",
                "measured_through": "host", "status": "ok", "verdict": "walled", "pool": "plan",
                "weekly_pct": 20, "headroom_pct": 80, "binding_bucket": "weekly",
            });
            raw.as_object_mut()
                .unwrap()
                .extend(case.as_object().unwrap().clone());
            let judged = judge_one(&row(raw), &req, &FleetFacts::default(), &settings(), 0);
            assert_eq!(judged.verdict, "walled", "{case}");
            let record = judged.record();
            assert_eq!(record["max_pct"], 90, "{case}");
            assert_eq!(record.get("judged_pct"), Some(&Value::Null), "{case}");
        }
    }

    #[test]
    fn the_billed_harness_and_pool_follow_the_launchers_tables() {
        use Harness::{Claude, Codex, Copilot, Pi};
        let rows = [
            (Claude, "claude-sonnet-5", Some(Claude), "plan"),
            (Codex, "-", Some(Codex), "plan"),
            (Copilot, "-", Some(Copilot), "copilot"),
            (Pi, "pi-claude/opus", Some(Claude), "plan"),
            (Pi, "openai-codex/gpt-5.5", Some(Codex), "plan"),
            (Pi, "github-copilot/gpt", Some(Pi), "copilot"),
            (Pi, "anthropic/claude", Some(Pi), "api-credit"),
            (Pi, "other/model", None, "plan"),
        ];
        for (harness, model, billed, pool) in rows {
            assert_eq!(harness.billed(model), billed, "{harness} {model}");
            assert_eq!(harness.pool(model), pool, "{harness} {model}");
        }
    }

    #[test]
    fn named_pi_codex_picks_judge_each_accounts_own_reading() {
        let now = clock::epoch_secs("2026-12-05T08:00:00Z").unwrap();
        let cases = [
            ("/h/.1codex", 10, "room", "lane", 0),
            ("/h/.3codex", 100, "walled", "walled", 3),
        ];
        let rows = cases.map(|(dir, used, verdict, _, _)| {
            row(json!({
                "config_dir": dir, "harness": "codex", "measured_through": LOCAL,
                "status": "ok", "verdict": verdict, "headroom_pct": 100 - used,
                "weekly_pct": used, "binding_bucket": "weekly",
                "binding_resets_at": "2026-12-08T08:00:00Z",
                "resets": {"weekly": "2026-12-08T08:00:00Z"}
            }))
        });
        let tokens = settings::Judged::of(settings::ACCOUNT_TOKEN_FILES_KEY, Ok(Vec::new()));
        for (dir, used, _, expected, exit) in cases {
            let req = PickRequest {
                model: Some("openai-codex/gpt-6-astra".to_owned()),
                lane: Some(dir.to_owned()),
                projected: true,
                ..PickRequest::new(Harness::Pi)
            };
            let answer = pick(
                &rows,
                &req,
                Naming::Judge,
                &FleetFacts::default(),
                &settings(),
                &tokens,
                now,
            );
            let reply = answer.reply();
            assert_eq!(reply["answer"], expected, "{dir}: {reply}");
            assert_eq!(answer.exit(), exit, "{dir}: {reply}");
            assert_eq!(reply["record"]["harness"], "codex", "{dir}: {reply}");
            assert_eq!(reply["record"]["config_dir"], dir, "{dir}: {reply}");
            assert_eq!(reply["record"]["weekly_pct"], used, "{dir}: {reply}");
        }
    }

    #[test]
    fn named_pi_unbilled_picks_refuse_before_reading_account_rows() {
        let project = tempfile::tempdir().unwrap();
        let settings = Env {
            accounts: &settings::Judged::of(settings::ACCOUNT_MAX_PCT_KEY, Err("unread")),
            account_state: &settings::Judged::of(settings::ACCOUNT_STATE_DIR_KEY, Err("unread")),
            home: None,
            copilot_home: None,
            controller_preference: "",
            account_tokens: &settings::Judged::of(
                settings::ACCOUNT_TOKEN_FILES_KEY,
                Ok(Vec::new()),
            ),
        };
        let req = PickRequest {
            model: Some("other/model".to_owned()),
            lane: Some("/h/.pi".to_owned()),
            ..PickRequest::new(Harness::Pi)
        };
        let answer = here::pick(
            &settings,
            project.path(),
            None,
            &req,
            Naming::Judge,
            None,
            0,
        )
        .unwrap();
        assert!(matches!(answer, PickAnswer::Unbilled { .. }));
        assert_eq!(answer.exit(), 5);
        assert_eq!(answer.reply()["answer"], "unmeasured");
    }

    /// Fleet's `accounts --json --headroom` answer as recorded on its control
    /// VM (2026-11-26, trimmed to its Codex accounts and one Claude account):
    /// `meters.limit_resets` on 1codex (1) and 3codex (0), none on 2codex
    /// (an expired sign-in) nor on a Claude account.
    const HEADROOM: &str = r#"{"accounts":[
        {"name":"2claude","harness":"claude","meters":{"windows":[{"wall":"weekly","used_pct":69,"resets":"2026-12-01T23:00:00Z"}]}},
        {"name":"1codex","harness":"codex","meters":{"windows":[{"wall":"weekly","used_pct":2,"resets":"2026-12-03T02:15:29Z"}],"credits":0.0,"credit_flags":{"has_credits":false,"overage_limit_reached":false,"spend_control_reached":false},"limit_resets":1}},
        {"name":"2codex","harness":"codex","meters":{"windows":[]}},
        {"name":"3codex","harness":"codex","meters":{"windows":[{"wall":"weekly","used_pct":0,"resets":"2026-12-03T07:24:18Z"}],"credits":0.0,"credit_flags":{"has_credits":false,"overage_limit_reached":false,"spend_control_reached":false},"limit_resets":0}}
    ],"notes":[]}"#;

    /// Each provider's reading carries the count the provider states for
    /// its account's directory, on its harness alone, whatever alias the
    /// machine gives it, and none where the provider states none. A
    /// provider that answers its rows in place of the document changes no
    /// row.
    #[test]
    fn each_row_carries_the_limit_resets_the_provider_states_for_its_account() {
        let codex = |dir: &str, alias: &str| {
            row(
                json!({"alias":alias,"harness":"codex","config_dir":dir,"measured_through":"host","status":"ok","verdict":"room","headroom_pct":50,"binding_bucket":"weekly","binding_resets_at":null}),
            )
        };
        let claude = row(
            json!({"alias":"1codex","harness":"claude","config_dir":"/h/.c","measured_through":"local","status":"ok","verdict":"room","headroom_pct":50,"binding_bucket":"weekly","binding_resets_at":null}),
        );
        let mut roster = Roster {
            rows: vec![
                codex("/h/.1codex", "x"),
                codex("/h/.2codex", "y"),
                // `AGENT_RUNTIME_ACCOUNT_ALIASES="3codex=1codex"`.
                codex("/h/.3codex", "1codex"),
                claude,
            ],
            provider_failure: None,
            notes: Vec::new(),
        };
        let counts = |roster: &Roster| -> Vec<Option<u64>> {
            roster
                .rows
                .iter()
                .map(|r| r.limit_resets.first().map(|grant| grant.left))
                .collect()
        };
        roster.carry_limit_resets(HEADROOM).unwrap();
        assert_eq!(counts(&roster), vec![Some(1), None, Some(0), None]);
        assert_eq!(json!(roster.rows[0].limit_resets), json!([{"left": 1}]));
        assert!(
            roster
                .carry_limit_resets("account=/h/.1codex\tharness=codex\n")
                .is_err()
        );
        assert_eq!(counts(&roster), vec![Some(1), None, Some(0), None]);
    }

    /// A reset holder is an account the stopped session's pick could take,
    /// read through the pick's own candidate step, that lists at least one
    /// unused reset, named by its directory. Each row is one case:
    /// - the provider's later end overrides a past retirement this machine
    ///   states;
    /// - a question of another harness takes no holder;
    /// - an account is configured on the reading the pick takes;
    /// - a Codex account this machine alone reads carries the provider's
    ///   count;
    /// - the provider's count reaches the reading of this machine that
    ///   stands where the provider read nothing.
    #[test]
    fn the_reset_holders_are_the_pick_candidates_that_list_a_reset() {
        let settings = AccountSettings {
            retire: vec![Retirement {
                name: "5codex".to_owned(),
                date: "2026-10-20".to_owned(),
            }],
            ..settings()
        };
        let reading = |dir: &str, through: &str, extra: Value| {
            let alias = base(dir).trim_start_matches('.').to_owned();
            let mut raw = json!({"alias":alias,"harness":"codex","config_dir":dir,"measured_through":through,"status":"ok","verdict":"room","headroom_pct":50,"binding_bucket":"weekly","binding_resets_at":null});
            if let (Value::Object(raw), Value::Object(extra)) = (&mut raw, extra) {
                raw.extend(extra);
            }
            AccountRow::parse(&raw, &settings).expect("a row")
        };
        let doc = r#"{"accounts":[
            {"name":"1codex","harness":"codex","meters":{"limit_resets":1}},
            {"name":"5codex","harness":"codex","meters":{"limit_resets":1}},
            {"name":"6codex","harness":"codex","meters":{"limit_resets":1}},
            {"name":"7codex","harness":"codex","meters":{"limit_resets":1}}
        ]}"#;
        let tokens = settings::Judged::of(settings::ACCOUNT_TOKEN_FILES_KEY, Ok(Vec::new()));
        // 2026-11-26T12:00:00Z.
        let now = 1_795_694_400;
        let codex = PickRequest::new(Harness::Codex);
        let claude = PickRequest::new(Harness::Claude);
        let cases = [
            (
                "a past machine retirement under a later provider end",
                vec![
                    reading("/h/.5codex", "local", json!({})),
                    reading("/h/.5codex", "host", json!({"plan_ends":"2026-12-31"})),
                ],
                &codex,
                vec!["/h/.5codex"],
            ),
            (
                "a Codex holder under a Claude question",
                vec![reading("/h/.1codex", "host", json!({}))],
                &claude,
                vec![],
            ),
            (
                "an account configured on its provider's reading alone",
                vec![
                    reading("/h/.7codex", "local", json!({"configured":false})),
                    reading("/h/.7codex", "host", json!({})),
                ],
                &codex,
                vec!["/h/.7codex"],
            ),
            (
                "a Codex account this machine alone reads",
                vec![reading("/h/.1codex", "local", json!({}))],
                &codex,
                vec!["/h/.1codex"],
            ),
            (
                "a provider reading that read nothing beside this machine's measured one",
                vec![
                    reading("/h/.6codex", "local", json!({})),
                    reading(
                        "/h/.6codex",
                        "host",
                        json!({"status":"unreachable","headroom_pct":null}),
                    ),
                ],
                &codex,
                vec!["/h/.6codex"],
            ),
        ];
        let wrong: Vec<String> = cases
            .into_iter()
            .filter_map(|(case, rows, req, want)| {
                let mut roster = Roster {
                    rows,
                    provider_failure: None,
                    notes: Vec::new(),
                };
                roster.carry_limit_resets(doc).unwrap();
                let got: Vec<String> = roster
                    .reset_holders(req, &tokens, now)
                    .unwrap()
                    .into_iter()
                    .map(|h| h.config_dir)
                    .collect();
                (got != want).then(|| format!("{case}: {got:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The machine's stated end is matched on the alias, the directory name
    /// or that name without its dot, and the provider's words are read from
    /// the row.
    #[test]
    fn the_words_are_matched_onto_the_rows_and_said_on_the_roster_lines() {
        let roster = Roster {
            rows: [
                json!({"alias":"a","harness":"claude","config_dir":"/h/.a","measured_through":"local","status":"ok","verdict":"room","headroom_pct":0,"binding_bucket":"weekly","binding_resets_at":"2026-10-01T00:00:00Z"}),
                json!({"alias":"oldclaude","harness":"claude","config_dir":"/h/.oldclaude","measured_through":"local","status":"ok","verdict":"room","headroom_pct":40,"binding_bucket":"weekly","binding_resets_at":null}),
                json!({"alias":"r","harness":"claude","config_dir":"/h/.r","measured_through":"host","status":"ok","verdict":"room","headroom_pct":90,"binding_bucket":"weekly","binding_resets_at":null,"reserved":1,"seat":"1","plan-ends":"2026-12-01"}),
            ]
            .into_iter()
            .map(row)
            .collect(),
            provider_failure: None,
            notes: Vec::new(),
        };
        let expected = [
            "account a config_dir=/h/.a harness=claude through=local status=ok verdict=room headroom_pct=0 binding_bucket=weekly binding_resets_at=2026-10-01T00:00:00Z",
            "account oldclaude config_dir=/h/.oldclaude harness=claude through=local status=ok verdict=room headroom_pct=40 binding_bucket=weekly binding_resets_at=- word=retired:2026-10-20",
            "account r config_dir=/h/.r harness=claude through=host status=ok verdict=room headroom_pct=90 binding_bucket=weekly binding_resets_at=- word=reserve",
        ];
        for today in ["2026-10-19", "2026-10-20", "2026-10-21"] {
            assert_eq!(roster.lines(today), expected, "{today}");
        }
        assert_eq!(roster.rows[0].word(), Word::Pick);
        assert_eq!(
            roster.rows[1].word(),
            Word::Retired {
                date: "2026-10-20".to_owned(),
                source: EndSource::Setting
            }
        );
        assert!(!roster.rows[1].ended("2026-10-19"));
        assert!(roster.rows[1].ended("2026-10-20"));
        assert_eq!(roster.rows[2].word(), Word::Reserve);
        assert!(roster.rows[2].seat);
        assert_eq!(
            roster.rows[2].plan_ends,
            PlanEnd::Day("2026-12-01".to_owned())
        );
        assert!(roster.bills(Harness::Claude, "plan"));
        assert!(!roster.bills(Harness::Codex, "plan"));
        assert!(!roster.bills(Harness::Claude, "api-credit"));
        assert!(names("x", "/h/.oldclaude", "oldclaude"));
        assert!(names("x", "/h/.oldclaude", ".oldclaude"));
        assert!(names("oldclaude", "/h/.y", "oldclaude"));
        assert!(!names("x", "/h/.y", "oldclaude"));
    }

    /// The provider's stated end is the account's wherever its row states
    /// one, later or earlier than this machine's, and the machine's
    /// `AGENT_RUNTIME_ACCOUNT_RETIRE` (here 2026-10-20, come by the day
    /// judged) stands only where the row states none. A machine's day the
    /// provider's overrides is named on the contradiction line.
    #[test]
    fn the_providers_stated_end_overrides_the_machines_and_the_override_is_said() {
        let today = "2026-10-25";
        let retired = |date: &str, source| Word::Retired {
            date: date.to_owned(),
            source,
        };
        let ended = |date: &str, source| Standing::Retired {
            date: date.to_owned(),
            source,
        };
        let said = |ends: &str, ignored: bool| {
            let ignored = if ignored {
                " ignored=AGENT_RUNTIME_ACCOUNT_RETIRE ignored_ends=2026-10-20"
            } else {
                ""
            };
            format!(
                "account-end-contradicted oldclaude config_dir=/h/.oldclaude ends={ends} source=provider status=ok{ignored}"
            )
        };
        // provider's plan-ends, credential status, word, standing today, roster notices
        let table = [
            (
                Some("2026-12-01"),
                "ok",
                retired("2026-12-01", EndSource::Provider),
                Standing::Open,
                vec![said("2026-12-01", true)],
            ),
            (
                Some("2026-10-15"),
                "ok",
                retired("2026-10-15", EndSource::Provider),
                ended("2026-10-15", EndSource::Provider),
                vec![said("2026-10-15", true)],
            ),
            (
                Some("2026-10-20"),
                "ok",
                retired("2026-10-20", EndSource::Provider),
                ended("2026-10-20", EndSource::Provider),
                vec![said("2026-10-20", false)],
            ),
            (
                None,
                "ok",
                retired("2026-10-20", EndSource::Setting),
                ended("2026-10-20", EndSource::Setting),
                vec![],
            ),
            (
                None,
                "rate_limited",
                retired("2026-10-20", EndSource::Setting),
                ended("2026-10-20", EndSource::Setting),
                vec![],
            ),
            (
                Some("someday"),
                "ok",
                Word::PlanEndInvalid {
                    value: "someday".to_owned(),
                },
                Standing::EndUnread {
                    value: "someday".to_owned(),
                },
                vec!["account-plan-end-invalid alias=oldclaude value=someday".to_owned()],
            ),
        ];
        for (provider, status, word, standing, said) in table {
            let mut raw = json!({"alias":"oldclaude","harness":"claude","config_dir":"/h/.oldclaude","measured_through":"host","status":status,"verdict":"room","headroom_pct":40,"binding_bucket":"weekly","binding_resets_at":null});
            if status == "rate_limited" {
                raw["refused_endpoint"] = json!("usage");
            }
            if let Some(day) = provider {
                raw["plan-ends"] = json!(day);
            }
            let roster = Roster {
                rows: vec![row(raw)],
                provider_failure: None,
                notes: Vec::new(),
            };
            let account = &roster.rows[0];
            assert_eq!(account.word(), word, "provider={provider:?}");
            assert_eq!(account.standing(today), standing, "provider={provider:?}");
            assert_eq!(
                roster.lines(today)[1..],
                said,
                "provider={provider:?} {status}"
            );
        }
    }

    /// A cloud credit's end is the earlier of its own reset and the
    /// account's stated end, the provider's wherever its row states one: a
    /// provider's later day keeps a credit live past the machine's past
    /// setting (2026-10-20), and a provider's day before the credit's
    /// reset ends the grant on that day.
    #[test]
    fn a_cloud_credit_ends_on_the_accounts_stated_end_the_providers_first() {
        let at = |day: &str| clock::epoch_secs(&format!("{day}T00:00:00Z")).unwrap();
        let now = at("2026-10-25");
        // provider's plan-ends, verdict, the grant's end
        let table = [
            (Some("2026-12-01"), "room", at("2026-11-30")),
            (Some("2026-11-10"), "room", at("2026-11-10")),
            (None, "walled", at("2026-10-20")),
        ];
        for (provider, verdict, expires) in table {
            let mut raw = json!({"alias":"oldclaude","harness":"claude","config_dir":"/h/.oldclaude","measured_through":"host","status":"ok","verdict":"room","headroom_pct":90,"binding_bucket":"credits","binding_resets_at":null,"pool":"cloud-credit",
                "credits":{"unit":"usd","limit_dollars":100,"used_dollars":10,"remaining_dollars":90,"resets_at":"2026-11-30T00:00:00Z","locked_reason":null}});
            if let Some(day) = provider {
                raw["plan-ends"] = json!(day);
            }
            let judged = grant(&row(raw), 10.0, now).expect("a cloud-credit row is a grant");
            assert_eq!(judged.verdict, verdict, "provider={provider:?}");
            assert_eq!(judged.expires, Some(expires), "provider={provider:?}");
        }
    }

    #[test]
    fn the_pick_spends_plan_room_that_expires_before_the_binding_reset_first() {
        let now = clock::epoch_secs("2026-11-30T12:00:00Z").unwrap();
        let before_reset = Some("2026-12-01");
        let weekly = (Some("2026-12-03T00:00:00Z"), None);
        let sonnet = (weekly.0, Some("2026-11-30T23:00:00Z"));
        let settings = AccountSettings {
            retire: vec![Retirement {
                name: "scheduled".to_owned(),
                date: "2026-12-01".to_owned(),
            }],
            ..settings()
        };
        let plan = |alias: &str, headroom, end, reset, model_reset: Option<&str>| {
            AccountRow::parse(
                &json!({
                    "alias": alias, "harness": "claude", "config_dir": format!("/h/.{alias}"),
                    "measured_through": "host", "status": "ok", "verdict": "room",
                    "headroom_pct": headroom,
                    "binding_bucket": if model_reset.is_some() { "model" } else { "weekly" },
                    "binding_resets_at": reset, "plan-ends": end,
                    "model_label": model_reset.map(|_| "Opus"),
                    "model_pct": model_reset.map(|_| 100 - headroom),
                    "model_buckets": model_reset.map(|model_reset| json!([
                        {"label": "Opus", "pct": 100 - headroom, "resets_at": reset},
                        {"label": "Sonnet", "pct": 90 - headroom, "resets_at": model_reset},
                    ])),
                }),
                &settings,
            )
            .unwrap()
        };
        let facts = FleetFacts::default();
        let tokens = settings::Judged::of(settings::ACCOUNT_TOKEN_FILES_KEY, Ok(Vec::new()));
        for (alias, end, (reset, model_reset), other_end, expected, qualifying) in [
            ("small", before_reset, weekly, None, "small", 2),
            ("scheduled", None, weekly, None, "scheduled", 2),
            (
                "small",
                before_reset,
                weekly,
                Some("2026-12-02"),
                "small",
                2,
            ),
            ("small", Some("2026-12-03"), weekly, None, "large", 2),
            ("small", Some("2026-12-04"), weekly, None, "large", 2),
            ("small", before_reset, (None, None), None, "large", 2),
            ("small", Some("2026-11-29"), weekly, None, "large", 1),
            ("small", Some("2026-11-30"), weekly, None, "large", 1),
            ("small", None, weekly, None, "large", 2),
            ("small", before_reset, sonnet, None, "large", 2),
        ] {
            let rows = [
                plan(alias, 33, end, reset, model_reset),
                plan("large", 80, other_end, weekly.0, model_reset),
            ];
            let req = PickRequest {
                model: model_reset.map(|_| "claude-sonnet-5-5".to_owned()),
                ..PickRequest::new(Harness::Claude)
            };
            let answer = pick(&rows, &req, Naming::Judge, &facts, &settings, &tokens, now);
            let PickAnswer::Lane(chosen) = answer else {
                panic!("expected a pick, got {}", answer.reply());
            };
            assert_eq!(
                chosen.row.alias, expected,
                "end={end:?}, roster reset={reset:?}, model reset={model_reset:?}"
            );
            assert_eq!(chosen.qualifying, Some(qualifying), "end={end:?}");
        }
    }

    /// `model_binding`'s cases: the scoped window
    /// whose label names the model, in either direction over the
    /// normalized spellings, a trailing `[1m]` dropped, an unlabeled
    /// window for every model, and the fullest shared window otherwise.
    #[test]
    fn the_model_binding_is_the_fullest_window_that_walls_the_model() {
        let r = row(json!({
            "alias": "a", "harness": "claude", "config_dir": "/h/.a", "measured_through": "local",
            "status": "ok", "verdict": "room", "headroom_pct": 10, "binding_bucket": "model",
            "binding_resets_at": null, "session_5h_pct": 20, "weekly_pct": 30, "monthly_pct": null,
            "resets": {"session": "2026-10-01T05:00:00Z", "weekly": "2026-10-03T00:00:00Z"},
            "model_buckets": [
                {"label": "Opus 5", "pct": 90, "resets_at": "2026-10-04T00:00:00Z"},
                {"label": "Fable 5.1", "pct": 60, "resets_at": null},
                {"label": null, "pct": 35, "resets_at": null}
            ]
        }));
        let binding =
            |model: Option<&str>| lane_binding(&r, model, false).map(|b| (b.bucket, b.pct));
        assert_eq!(
            binding(Some("claude-sonnet-5-5")),
            Some(("model".to_owned(), 35.0))
        );
        assert_eq!(
            binding(Some("claude-fable-5-1[1m]")),
            Some(("model".to_owned(), 60.0))
        );
        assert_eq!(binding(Some("opus")), Some(("model".to_owned(), 90.0)));
        assert_eq!(binding(None), Some(("model".to_owned(), 90.0)));
        assert_eq!(binding(Some("")), Some(("model".to_owned(), 90.0)));
        let shared_only = row(json!({
            "alias": "b", "harness": "claude", "config_dir": "/h/.b", "measured_through": "local",
            "status": "ok", "verdict": "room", "headroom_pct": 70, "binding_bucket": "weekly",
            "session_5h_pct": 20, "weekly_pct": 30, "model_buckets": [], "resets": {}
        }));
        assert_eq!(
            lane_binding(&shared_only, Some("sonnet"), false).map(|b| (b.bucket, b.pct)),
            Some(("weekly".to_owned(), 30.0))
        );
        let unmeasured = row(json!({
            "alias": "c", "harness": "claude", "config_dir": "/h/.c", "measured_through": "local",
            "status": "unreachable", "verdict": "unmeasured", "headroom_pct": null
        }));
        assert_eq!(lane_binding(&unmeasured, Some("sonnet"), false), None);
        let ended = row(json!({
            "alias": "d", "harness": "claude", "config_dir": "/h/.d", "measured_through": "local",
            "status": "plan_ended", "verdict": "walled", "headroom_pct": 0
        }));
        assert_eq!(
            lane_binding(&ended, Some("sonnet"), false).map(|b| (b.bucket, b.pct)),
            Some(("plan".to_owned(), 100.0))
        );
    }

    /// A launch is judged on its least projected room over every window
    /// that can stop it, and ranked by the least of each window's room
    /// weighted by its own reset. Each row: the
    /// case, the rows, the request, the lanes charged per account, every
    /// one of them live at the reading, and the account the pick lands on,
    /// none where nothing qualifies.
    /// - The weekly window binds at 80 and burns 0.01 points an hour
    ///   measured; the Opus window at 79 burns the set 5 × 5/168 for each of
    ///   15 sessions and leaves less room under a bound of 81.
    /// - Account a's 5-hour window decides its room and resets in half an
    ///   hour, and its weighted room there, 35 at 1.9 times, ranks a at
    ///   66.5 below its week's 70.0; account b's week decides with more
    ///   room, a hundred hours to its reset, and its weighted 77.05
    ///   outweighs a's 5-hour room.
    /// - Account p's 5-hour window resets in half an hour, so its smaller
    ///   room there, 40 at 1.9 times, outweighs account q's 45 at 1.02
    ///   times, whose 5-hour window resets in nearly five hours: each
    ///   account ranks by its 5-hour window, p at 76 over q at 45.9.
    /// - Account s reads 60 points of room with its week 10 hours from its
    ///   reset, and its one lane's measured burn with the candidate's hour
    ///   projects that room to 44; account l reads 61 with its week 141
    ///   hours away and projects 60.85. The room s would lose at its reset,
    ///   85.38 weighted, outweighs l's more room at 70.63.
    #[test]
    fn the_least_projected_room_decides_and_the_least_weighted_room_ranks_the_account() {
        let now = 1_800_000_000;
        let at = |hours: f64| clock::iso_utc(now + (hours * 3600.0) as u64);
        let measured = row(json!({
            "alias": "m", "harness": "claude", "config_dir": "/h/.m", "measured_through": "local",
            "status": "ok", "verdict": "room", "headroom_pct": 20, "binding_bucket": "weekly",
            "binding_resets_at": at(100.0), "weekly_pct": 80, "usage_age_s": 0,
            "usage_rate_state": "measured", "usage_rate_pct_per_min": 0.01 / 60.0,
            "resets": {"weekly": at(100.0)},
            "model_buckets": [{"label": "Opus", "pct": 79, "resets_at": at(100.0)}]
        }));
        let host = |dir: &str, weekly: u64, session: u64, session_reset: f64| {
            row(json!({
                "alias": dir, "harness": "claude", "config_dir": dir, "measured_through": "host",
                "status": "ok", "verdict": "room", "headroom_pct": 100 - weekly,
                "binding_bucket": "weekly", "binding_resets_at": at(100.0), "weekly_pct": weekly,
                "session_5h_pct": session, "model_buckets": [],
                "resets": {"weekly": at(100.0), "session": at(session_reset)}
            }))
        };
        let week = |dir: &str, weekly: u64, reset: f64, burn: f64| {
            row(json!({
                "alias": dir, "harness": "claude", "config_dir": dir, "measured_through": "local",
                "status": "ok", "verdict": "room", "headroom_pct": 100 - weekly,
                "binding_bucket": "weekly", "binding_resets_at": at(reset), "weekly_pct": weekly,
                "usage_age_s": 0, "usage_rate_state": "measured",
                "usage_rate_pct_per_min": burn / 60.0, "resets": {"weekly": at(reset)},
                "model_buckets": []
            }))
        };
        let opus = |lane: Option<&str>, max_pct: Option<u32>| PickRequest {
            model: Some("claude-opus-5-5".to_owned()),
            lane: lane.map(str::to_owned),
            projected: lane.is_some(),
            max_pct,
            ..PickRequest::new(Harness::Claude)
        };
        let cases = [
            (
                "a model window under the binding week",
                vec![measured],
                opus(Some("/h/.m"), Some(81)),
                vec![("/h/.m", 14)],
                None,
            ),
            (
                "a sooner reset on the deciding 5-hour window",
                vec![host("/h/.a", 50, 60, 0.5), host("/h/.b", 45, 10, 3.0)],
                opus(None, None),
                vec![],
                Some("/h/.b"),
            ),
            (
                "the 5-hour window weighted by its own reset",
                vec![host("/h/.q", 30, 50, 4.9), host("/h/.p", 40, 55, 0.5)],
                opus(None, None),
                vec![],
                Some("/h/.p"),
            ),
            (
                "the week about to reset over a point more room",
                vec![week("/h/.l", 39, 141.0, 0.0), week("/h/.s", 40, 10.0, 8.0)],
                opus(None, None),
                vec![("/h/.s", 1)],
                Some("/h/.s"),
            ),
        ];
        let tokens = settings::Judged::of(settings::ACCOUNT_TOKEN_FILES_KEY, Ok(Vec::new()));
        let mut wrong = Vec::new();
        for (case, rows, req, charges, want) in cases {
            let facts = FleetFacts {
                charges: charges
                    .iter()
                    .map(|(dir, n)| (wall::canon(dir), *n))
                    .collect(),
                started: charges
                    .iter()
                    .map(|(dir, n)| (wall::canon(dir), vec![now - 3600; *n as usize]))
                    .collect(),
                ..FleetFacts::default()
            };
            let answer = pick(
                &rows,
                &req,
                Naming::Judge,
                &facts,
                &settings(),
                &tokens,
                now,
            );
            let got = match &answer {
                PickAnswer::Lane(judged) => Some(judged.row.config_dir.as_str()),
                _ => None,
            };
            if got != want {
                wrong.push(format!("{case}: {}", answer.reply()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The grammar every stated date is held to.
    #[test]
    fn a_stated_end_names_a_real_calendar_day() {
        for ok in ["2026-10-20", "2024-02-29", "2026-12-31"] {
            assert!(crate::settings::calendar_date_valid(ok), "{ok}");
        }
        for bad in [
            "2026-13-01",
            "2026-02-30",
            "2025-02-29",
            "26-10-20",
            "2026-10-2",
            "x",
        ] {
            assert!(!crate::settings::calendar_date_valid(bad), "{bad}");
        }
    }
}
