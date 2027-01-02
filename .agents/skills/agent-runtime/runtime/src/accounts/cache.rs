//! The usage records under `usage/` beside the claim store, one per
//! account named by its harness and a checksum of its config dir, shared
//! with every other reader of the same state directory: a record holds a
//! usage figure, a refusal, or a refusal with the last figure kept beside
//! it, and a reader on another host of the same directory serves what this
//! one wrote. `fetched_at` is when the record's own answer arrived; a
//! figure kept beside a refusal keeps its stamp in `usage_fetched_at`, so
//! no reader takes a refused refresh for a fresh figure. The host-wide
//! refresh lock turns N callers times M accounts into one request per
//! account per window.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::usage::{ROUNDING_STEP, Rounding, parse_body, same_reset, utc_resets};
use super::{MODEL, PLAN_ENDED, SESSION, WINDOWS};
use crate::harness::Harness;

/// How long a refused endpoint is left alone when its answer named no
/// Retry-After: long enough that a fleet measuring every thirty seconds
/// stops feeding the limit it hit, short enough that an account comes back
/// inside one operator's attention.
pub const REFUSAL_WINDOW_S: u64 = 300;

/// How long a reader waits for the host-wide refresh lock: the holder
/// refreshes one account under a 10-second request bound, so this outlasts
/// an ordinary refresh.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// A recorded refusal of one endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub endpoint: String,
    pub status: String,
    #[serde(default)]
    pub code: Option<String>,
    pub detail: String,
    pub expires_at: u64,
}

/// A figure kept beside a refusal, or the rate's anchor a fresh figure
/// is measured from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prior {
    pub fetched_at: u64,
    pub usage: Value,
}

/// A fall of the account's weekly figure inside one weekly window: a reset
/// came before the window's end, which a wall recorded before the earlier
/// figure was read cannot have foreseen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fall {
    pub from_at: u64,
    pub from_pct: f64,
    pub at: u64,
    pub to_pct: f64,
}

/// One account's record as the file holds it. Fields other readers add
/// (a normalized block) are dropped on rewrite; they re-derive them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub harness: String,
    pub config_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credential: Option<[u8; 32]>,
    pub fetched_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_fetched_at: Option<u64>,
    /// Exact observation time of the figure or confirmed end this slot
    /// carries. Retry writes keep the figure's stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior: Option<Prior>,
    /// The anchor before `prior`, kept while `prior` rose past one rounding
    /// step from it in the same windows: the pair the last measured rate
    /// stands on, so a fetch within the step of `prior` reads that rate,
    /// never the set burn. A pair, not a rate, since the binding window is
    /// chosen after the write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rated_from: Option<Prior>,
    #[serde(default = "one")]
    pub sample_claims: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    #[serde(rename = "plan_end", default, skip_serializing)]
    legacy_plan_end: Option<String>,
    /// The latest fall, kept across later figures: `prior` shows a fall for
    /// one fetch only, and the wall it ends stands until it is read.
    #[serde(rename = "drop", default, skip_serializing_if = "Option::is_none")]
    pub fall: Option<Fall>,
}

fn one() -> u64 {
    1
}

impl Record {
    fn empty(key: Key<'_>, now: u64) -> Self {
        Self {
            harness: key.harness.to_owned(),
            config_dir: key.dir.to_owned(),
            credential: key.credential(),
            fetched_at: now,
            usage: None,
            usage_fetched_at: None,
            observation_at: None,
            prior: None,
            rated_from: None,
            sample_claims: 1,
            refusal: None,
            legacy_plan_end: None,
            fall: None,
        }
    }

    fn legacy_plan_end(&self) -> Option<&str> {
        self.refusal
            .as_ref()
            .filter(|refusal| refusal.status == PLAN_ENDED)
            .map(|refusal| refusal.detail.as_str())
            .or(self.legacy_plan_end.as_deref())
    }

    /// The stamp of the figure the record holds: its own where it stands
    /// alone, `usage_fetched_at` where a refusal was written over it.
    pub(super) fn figure_at(&self) -> Option<u64> {
        self.usage.as_ref()?;
        Some(self.usage_fetched_at.unwrap_or(self.fetched_at))
    }

    /// The fall the record holds: the one written, else the one between its
    /// displaced sample and its figure, for a record written without
    /// `drop`.
    fn held_fall(&self) -> Option<Fall> {
        self.fall.clone().or_else(|| {
            let prior = self.prior.as_ref()?;
            fall(
                &self.harness,
                (prior.fetched_at, &prior.usage),
                (self.figure_at()?, self.usage.as_ref()?),
            )
        })
    }
}

/// The fall from the `earlier` figure to the `later`, each with its stamp:
/// both weekly figures read, the later lower in the whole percents the
/// listing judges, and read before the earlier figure's weekly reset. A
/// lower figure past that reset is the next week's; a figure nobody could
/// read is never lower, and a record of no harness (a lane host's) holds
/// no figure of one.
fn fall(harness: &str, earlier: (u64, &Value), later: (u64, &Value)) -> Option<Fall> {
    let harness = Harness::parse(harness)?;
    let weekly = |usage: &Value| {
        let buckets = parse_body(harness, usage, Rounding::Rounded);
        let pct = buckets.get("weekly_pct").and_then(Value::as_f64);
        let reset = buckets
            .pointer("/resets/weekly")
            .and_then(Value::as_str)
            .and_then(|s| crate::clock::epoch_secs(&super::usage::utc_stamp(s)));
        (pct, reset)
    };
    let (from_at, from) = earlier;
    let (at, to) = later;
    let (Some(from_pct), Some(window_ends)) = weekly(from) else {
        return None;
    };
    let (Some(to_pct), _) = weekly(to) else {
        return None;
    };
    (to_pct < from_pct && at < window_ends).then_some(Fall {
        from_at,
        from_pct,
        at,
        to_pct,
    })
}

/// The record file for `config_dir` measured through `harness`: a
/// checksum of the whole directory path, so two accounts sharing a name
/// keep separate records and no name leaves the directory.
pub fn record_path(usage_dir: &Path, harness: &str, config_dir: &str) -> PathBuf {
    usage_dir.join(format!(
        "{harness}-{}-{}.json",
        crate::record::cksum(config_dir.as_bytes()),
        config_dir.len()
    ))
}

/// Confirmed subscription evidence belongs to the Claude account even
/// when the listing cannot read a credential. The two usage slots continue
/// to hold independently scoped figures and retry windows.
pub(super) struct LocalPlan<'a> {
    usage_dir: &'a Path,
    dir: &'a str,
    account: String,
    path: PathBuf,
}

#[derive(Deserialize)]
struct PlanObservation {
    account: String,
    observed_at: u64,
    ended: Option<String>,
}

impl PlanObservation {
    fn order(&self) -> (u64, bool) {
        (self.observed_at, self.ended.is_some())
    }
}

pub(super) fn claude_usage_measured(usage: &Value) -> bool {
    let buckets = parse_body(Harness::Claude, usage, Rounding::Unrounded);
    WINDOWS
        .iter()
        .chain([&SESSION])
        .any(|window| buckets[window.field].is_number())
}

impl<'a> LocalPlan<'a> {
    pub(super) fn new(usage_dir: &'a Path, dir: &'a str) -> Self {
        let account = super::wall::canon(dir);
        let path = record_path(&usage_dir.join("plans"), "claude", &account);
        Self {
            usage_dir,
            dir,
            account,
            path,
        }
    }

    pub(super) fn observed_at() -> u64 {
        crate::clock::Clock::wall(&crate::clock::SystemClock)
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| elapsed.as_nanos().try_into().ok())
            .unwrap_or(0)
    }

    fn read(&self) -> Result<Option<PlanObservation>, String> {
        let value = crate::record::read_value(&self.path).map_err(|e| e.to_string())?;
        let Some(value) = value else { return Ok(None) };
        let observation: PlanObservation =
            serde_json::from_value(value).map_err(|e| format!("{}: {e}", self.path.display()))?;
        if observation.account != self.account {
            return Err(format!(
                "{}: plan record names another account",
                self.path.display()
            ));
        }
        Ok(Some(observation))
    }

    fn credential_observation(&self) -> Option<PlanObservation> {
        let mut dirs = vec![self.dir];
        if self.dir != self.account {
            dirs.push(&self.account);
        }
        dirs.into_iter()
            .flat_map(|dir| {
                [
                    self.usage_dir.to_path_buf(),
                    self.usage_dir.join("declared"),
                ]
                .into_iter()
                .filter_map(move |slot| {
                    let record = read_record(&record_path(&slot, "claude", dir))?;
                    if record.harness != "claude" || record.config_dir != dir {
                        return None;
                    }
                    let ended = record.legacy_plan_end().map(str::to_owned);
                    let at = if ended.is_some() {
                        record.fetched_at
                    } else {
                        record
                            .usage
                            .as_ref()
                            .filter(|usage| claude_usage_measured(usage))?;
                        record.figure_at()?
                    };
                    Some(PlanObservation {
                        account: self.account.clone(),
                        observed_at: record
                            .observation_at
                            .unwrap_or_else(|| at.saturating_mul(1_000_000_000)),
                        ended,
                    })
                })
            })
            .max_by_key(PlanObservation::order)
    }

    /// A checkout may still write an older cache format. The producer's
    /// observation time decides precedence across both credential slots
    /// and the account record.
    pub(super) fn end(&self) -> Result<Option<String>, String> {
        let current = self.read()?;
        Ok(self
            .credential_observation()
            .into_iter()
            .chain(current)
            .max_by_key(PlanObservation::order)
            .and_then(|observation| observation.ended))
    }

    /// Preserve the winning credential observation before a refresh or
    /// renewal can overwrite its slot.
    pub(super) fn preserve(&self) -> Result<(), String> {
        let current = self.read()?;
        if let Some(other) = self.credential_observation()
            && current.is_none_or(|current| current.order() < other.order())
        {
            self.observe(other.observed_at, other.ended.as_deref())?;
        }
        Ok(())
    }

    /// Both kinds of observation take the account lock. The refresh lock
    /// can time out and allow overlapping requests, so an older response
    /// must not replace a newer observation.
    pub(super) fn observe(&self, observed_at: u64, ended: Option<&str>) -> Result<(), String> {
        make_folder(&self.path)?;
        let mut guard = crate::record::lock(&self.path).map_err(|e| e.to_string())?;
        guard
            .with_wait(&crate::record::Wait::DEFAULT.start(), || {
                Ok(self.update(observed_at, ended))
            })
            .map_err(|e| e.to_string())?
    }

    fn update(&self, observed_at: u64, ended: Option<&str>) -> Result<(), String> {
        if self
            .read()?
            .is_some_and(|current| current.order() > (observed_at, ended.is_some()))
        {
            return Ok(());
        }
        crate::record::replace_atomically(
            &self.path,
            &json!({"account": self.account, "observed_at": observed_at, "ended": ended}),
        )
        .map_err(|e| e.to_string())
    }
}

#[derive(Clone, Copy)]
enum CredentialBinding {
    Unbound,
    Declared([u8; 32]),
    Codex([u8; 32]),
}

/// Stored logins share one slot per directory, including across Codex
/// credential changes. A declared file uses a separate slot.
#[derive(Clone, Copy)]
pub(super) struct Key<'a> {
    pub(super) harness: &'a str,
    pub(super) dir: &'a str,
    binding: CredentialBinding,
}

impl<'a> Key<'a> {
    pub(super) fn stored(harness: &'a str, dir: &'a str) -> Self {
        Self {
            harness,
            dir,
            binding: CredentialBinding::Unbound,
        }
    }

    pub(super) fn declared(harness: &'a str, dir: &'a str, credential: [u8; 32]) -> Self {
        Self {
            binding: CredentialBinding::Declared(credential),
            ..Self::stored(harness, dir)
        }
    }

    pub(super) fn codex(dir: &'a str, credential: [u8; 32]) -> Self {
        Self {
            binding: CredentialBinding::Codex(credential),
            ..Self::stored("codex", dir)
        }
    }

    fn credential(self) -> Option<[u8; 32]> {
        match self.binding {
            CredentialBinding::Unbound => None,
            CredentialBinding::Declared(digest) | CredentialBinding::Codex(digest) => Some(digest),
        }
    }

    pub(super) fn is_declared(self) -> bool {
        matches!(self.binding, CredentialBinding::Declared(_))
    }

    pub(super) fn path(self, usage_dir: &Path) -> PathBuf {
        if self.is_declared() {
            record_path(&usage_dir.join("declared"), self.harness, self.dir)
        } else {
            record_path(usage_dir, self.harness, self.dir)
        }
    }

    /// Grants carry an independent refusal window and no rate samples.
    pub(super) fn grant_path(self, usage_dir: &Path) -> PathBuf {
        self.path(&usage_dir.join("grants"))
    }

    pub(super) fn read(self, path: &Path) -> Option<Record> {
        // Older Codex records carry nothing that ties the figures, refusal,
        // or rate history to the login that produced them.
        if self.harness == "codex" && !matches!(self.binding, CredentialBinding::Codex(_)) {
            return None;
        }
        let record = read_record(path)?;
        (record.harness == self.harness
            && record.config_dir == self.dir
            && record.credential == self.credential())
        .then_some(record)
    }
}

fn read_record(path: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The record at `path` naming `harness` and `config_dir`, or `None`: no
/// file, a file that does not parse, or one naming another account (a
/// checksum collision) is a miss.
pub fn read(path: &Path, harness: &str, config_dir: &str) -> Option<Record> {
    Key::stored(harness, config_dir).read(path)
}

/// The figure a record serves at `now` under `max_age`: its usage with the
/// figure's own age, and the displaced sample beside it, or `None` where
/// the record holds no figure, the figure is stamped in the future, is at
/// or past `max_age`, or a consumed bucket of it has reset.
pub struct Figure {
    pub usage: Value,
    pub fetched_at: u64,
    pub age: u64,
    pub prior: Option<Prior>,
    pub rated_from: Option<Prior>,
    pub fall: Option<Fall>,
}

/// What a read of the figure found: the figure, nothing, or a figure
/// whose consumed bucket reset (the stamp named), which no reader serves.
pub enum FigureRead {
    Served(Box<Figure>),
    Miss,
    Reset(String),
}

pub fn figure(record: &Record, harness: Harness, max_age: Option<u64>, now: u64) -> FigureRead {
    let (Some(usage), Some(at)) = (&record.usage, record.figure_at()) else {
        return FigureRead::Miss;
    };
    if !usage.is_object() || at > now {
        return FigureRead::Miss;
    }
    let age = now - at;
    if max_age.is_some_and(|max| age >= max) {
        return FigureRead::Miss;
    }
    let buckets = parse_body(harness, usage, Rounding::Unrounded);
    if let Some(reset) = consumed_reset(&buckets, now) {
        return FigureRead::Reset(reset);
    }
    FigureRead::Served(Box::new(Figure {
        usage: usage.clone(),
        fetched_at: at,
        age,
        prior: record.prior.clone(),
        rated_from: record.rated_from.clone(),
        fall: record.held_fall(),
    }))
}

/// The reset stamp of a consumed plan window, or 5-hour window, whose reset
/// has arrived at `now`: a figure past such a reset cannot show current
/// usage.
pub fn consumed_reset(buckets: &Value, now: u64) -> Option<String> {
    let resets = buckets.get("resets");
    let windows = WINDOWS.iter().filter(|w| w.bucket != MODEL);
    let shared = windows.chain([&SESSION]).map(|w| {
        (
            buckets.get(w.field).and_then(Value::as_f64),
            resets
                .and_then(|r| r.get(w.bucket))
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    });
    let scoped = buckets
        .get("model_buckets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|b| {
            (
                b.get("pct").and_then(Value::as_f64),
                b.get("resets_at")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
        });
    shared.chain(scoped).find_map(|(pct, reset)| {
        let reset = reset?;
        let epoch = crate::clock::epoch_secs(&super::usage::utc_stamp(&reset))?;
        (pct.is_some_and(|p| p > 0.0) && epoch <= now).then_some(reset)
    })
}

/// The live refusal of `endpoint` a record holds at `now`, with the
/// record's own age, or `None`.
pub fn refusal(record: &Record, endpoint: &str, now: u64) -> Option<(Refusal, u64)> {
    let refusal = record.refusal.as_ref()?;
    if refusal.endpoint != endpoint || refusal.expires_at <= now || record.fetched_at > now {
        return None;
    }
    Some((refusal.clone(), now - record.fetched_at))
}

/// Write `usage` as the record's figure at `now`, the fall from the figure
/// it displaces recorded, else the fall the record held kept. The prior
/// sample is the rate's anchor: the record's own prior while the displaced
/// figure stands within one rounding step of it ([`step`]), else the
/// displaced figure, the anchor it rose past the step from kept as
/// `rated_from`. Renamed into place whole, so a concurrent reader
/// never parses half a record. A record that cannot be written costs the
/// next run a fetch, never a wrong figure. The record as written.
#[allow(
    clippy::disallowed_methods,
    reason = "the usage record under the claim store's directory, the listing's own file, written whole and renamed into place as every reader of it expects"
)]
pub fn write_figure(
    path: &Path,
    harness: &str,
    config_dir: &str,
    usage: Value,
    now: u64,
) -> Record {
    write_figure_as(path, Key::stored(harness, config_dir), usage, now, None)
}

pub(super) fn write_figure_as(
    path: &Path,
    key: Key<'_>,
    usage: Value,
    now: u64,
    observation_at: Option<u64>,
) -> Record {
    let existing = key.read(path);
    let held = existing.as_ref().and_then(Record::held_fall);
    let (displaced, anchor, rated_from) = existing.map_or((None, None, None), |r| {
        let at = r.figure_at();
        let displaced = at
            .zip(r.usage)
            .map(|(fetched_at, usage)| Prior { fetched_at, usage });
        (displaced, r.prior, r.rated_from)
    });
    let fall = displaced
        .as_ref()
        .and_then(|p| fall(key.harness, (p.fetched_at, &p.usage), (now, &usage)))
        .or(held);
    let (prior, rated_from) = match (anchor, displaced) {
        (Some(anchor), Some(displaced)) => match step(key.harness, &anchor.usage, &displaced.usage)
        {
            Step::Within => (Some(anchor), rated_from),
            Step::Past => (Some(displaced), Some(anchor)),
            Step::Broken => (Some(displaced), None),
        },
        (_, displaced) => (displaced, None),
    };
    let record = Record {
        usage: Some(usage),
        observation_at,
        prior,
        rated_from,
        fall,
        ..Record::empty(key, now)
    };
    let _ = replace(path, &record);
    record
}

pub(super) fn write_grants(
    path: &Path,
    key: Key<'_>,
    usage: Value,
    now: u64,
) -> Result<(), String> {
    replace(
        path,
        &Record {
            usage: Some(usage),
            ..Record::empty(key, now)
        },
    )
}

/// How a later reading stands to the rate's anchor ([`step`]).
enum Step {
    /// No window rose past [`ROUNDING_STEP`]: the anchor stands.
    Within,
    /// A window rose past it: the later reading anchors what follows, the
    /// anchor it rose from kept as the measured pair's start.
    Past,
    /// A reset, a fall, a window or label change, an unlimited pool, or a
    /// record of no harness: both the anchor and the measured pair go.
    Broken,
}

/// [`Step`] of `later` from `anchor`, in the same windows with the same
/// resets, fallen in none: every window is judged since the binding one is
/// chosen after the write.
fn step(harness: &str, anchor: &Value, later: &Value) -> Step {
    let Some(harness) = Harness::parse(harness) else {
        return Step::Broken;
    };
    let windows = |usage: &Value| {
        let mut buckets = parse_body(harness, usage, Rounding::Rounded);
        utc_resets(&mut buckets);
        if buckets["unlimited"] == Value::Bool(true) {
            return None;
        }
        let shared = WINDOWS
            .iter()
            .filter(|w| w.bucket != MODEL)
            .filter_map(|w| {
                let pct = buckets.get(w.field)?.as_f64()?;
                Some((
                    w.bucket.to_owned(),
                    pct,
                    buckets["resets"][w.bucket].clone(),
                ))
            });
        let scoped = buckets["model_buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                let label = super::norm(b["label"].as_str().unwrap_or_default());
                Some((
                    format!("{MODEL}:{label}"),
                    b["pct"].as_f64()?,
                    b["resets_at"].clone(),
                ))
            });
        Some(shared.chain(scoped).collect::<Vec<_>>())
    };
    let (Some(from), Some(to)) = (windows(anchor), windows(later)) else {
        return Step::Broken;
    };
    let rises: Option<Vec<f64>> = (!to.is_empty() && from.len() == to.len())
        .then(|| {
            to.iter()
                .map(|(key, pct, reset)| {
                    from.iter()
                        .find(|(k, _, r)| k == key && same_reset(r, reset))
                        .map(|(_, p, _)| pct - p)
                        .filter(|rise| *rise >= 0.0)
                })
                .collect()
        })
        .flatten();
    match rises {
        None => Step::Broken,
        Some(rises) if rises.iter().all(|rise| *rise <= ROUNDING_STEP) => Step::Within,
        Some(_) => Step::Past,
    }
}

/// Write a refusal over the account's record at `now`, keeping the figure
/// the record held under its own stamp beside it, with its fall, so a
/// usage 429 is answered from it. A confirmed end discards that
/// credential's older figure and is recorded separately by the listing.
/// `Ok(())` where the record stands, else the cause: every caller on the
/// host then posts again each pass.
#[allow(
    clippy::disallowed_methods,
    reason = "the usage record under the claim store's directory, the listing's own file, written whole and renamed into place as every reader of it expects"
)]
pub fn write_refusal(
    path: &Path,
    harness: &str,
    config_dir: &str,
    refusal: Refusal,
    now: u64,
) -> Result<(), String> {
    write_refusal_keeping(
        path,
        Key::stored(harness, config_dir),
        refusal,
        now,
        true,
        None,
    )
}

pub(super) fn write_refusal_keeping(
    path: &Path,
    key: Key<'_>,
    refusal: Refusal,
    now: u64,
    keep: bool,
    end_observed_at: Option<u64>,
) -> Result<(), String> {
    let kept = (keep && refusal.status != PLAN_ENDED)
        .then(|| key.read(path))
        .flatten()
        .and_then(|r| {
            Some((
                r.figure_at()?,
                r.held_fall(),
                r.usage?,
                r.prior,
                r.rated_from,
                r.observation_at,
            ))
        });
    let (usage_fetched_at, fall, usage, prior, rated_from, observation_at) = match kept {
        Some((at, fall, usage, prior, rated_from, observation_at)) => (
            Some(at),
            fall,
            Some(usage),
            prior,
            rated_from,
            observation_at,
        ),
        None => (None, None, None, None, None, end_observed_at),
    };
    let record = Record {
        usage,
        usage_fetched_at,
        observation_at,
        prior,
        rated_from,
        refusal: Some(refusal),
        fall,
        ..Record::empty(key, now)
    };
    replace(path, &record)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the usage record under the claim store's directory, the listing's own file, written whole and renamed into place as every reader of it expects"
)]
fn replace(path: &Path, record: &Record) -> Result<(), String> {
    make_folder(path)?;
    let text = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    crate::record::replace_bytes(path, &text).map_err(|e| e.to_string())
}

/// Make the folder of the record `path`. Every worker writes the usage
/// folder, so no link below it is followed. The usage folder itself can be
/// the owner's link.
fn make_folder(path: &Path) -> Result<(), String> {
    let slots = ["declared", "grants", "plans", "token"].map(Some);
    let (mut usage, mut below) = (path.parent().unwrap_or(path), Vec::new());
    while slots.contains(&usage.file_name().and_then(OsStr::to_str)) {
        below.push(usage);
        usage = usage.parent().unwrap_or(usage);
    }
    std::fs::create_dir_all(usage).map_err(|e| format!("{}: {e}", usage.display()))?;
    let mut below = below.into_iter().rev();
    below
        .try_for_each(crate::record::real_folder)
        .map_err(|e| e.to_string())
}

/// The host-wide refresh lock, `.usage-refresh.lock` under the usage
/// directory, the file every reader of the directory takes its `flock` on.
/// Held while `f` runs, up to the wait; a lock that does not come free is
/// the returned notice and `f` runs without it: refusing an account on
/// contention would report it unmeasured, the wall on every launch that
/// serving a stale figure exists to prevent, while a doubled request is
/// one notice. Where `flock(1)` is absent the shell readers take a `mkdir`
/// mutex here instead, and this lock takes none: it is held across a
/// request by processes a caller's ceiling ends, and a mutex directory
/// outlives its killed holder, so every later refresh on the host would
/// wait out the bound; a refresh a shell reader makes at the same moment
/// costs one doubled request, which a timed-out wait already accepts.
#[allow(
    clippy::disallowed_methods,
    reason = "the listing's own host-wide refresh lock beside its records, taken through agent-runtime's record lock so a shell reader's flock on the same file excludes it"
)]
pub fn under_refresh_lock<R>(usage_dir: &Path, f: impl FnOnce() -> R) -> (R, Option<String>) {
    let lock = usage_dir.join(".usage-refresh.lock");
    if std::fs::create_dir_all(usage_dir).is_err() {
        return (
            f(),
            Some(format!(
                "usage-lock-unopenable lock-file={}",
                lock.display()
            )),
        );
    }
    let mut guard = match crate::record::lock(&usage_dir.join(".usage-refresh")) {
        Ok(guard) => guard,
        Err(_) => {
            return (
                f(),
                Some(format!(
                    "usage-lock-unopenable lock-file={}",
                    lock.display()
                )),
            );
        }
    };
    let wait = crate::record::Wait {
        limit: LOCK_WAIT,
        ..crate::record::Wait::DEFAULT
    };
    let mut f = Some(f);
    let held = guard.with_wait(&wait.start(), || Ok(f.take().map(|f| f())));
    match held {
        Ok(Some(result)) => (result, None),
        Ok(None) | Err(_) => (
            f.take().expect("the closure runs once")(),
            Some(format!(
                "usage-lock-timeout lock-file={} wait-s={}",
                lock.display(),
                LOCK_WAIT.as_secs()
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_observations_preserve_newer_evidence_when_writes_arrive_out_of_order() {
        let dir = tempfile::tempdir().unwrap();
        let plan = LocalPlan::new(dir.path(), "/h/.a");
        for (observed_at, ended, expected) in [
            (20, Some("confirmed"), Some("confirmed")),
            (19, None, Some("confirmed")),
            (20, None, Some("confirmed")),
            (21, None, None),
            (20, Some("confirmed"), None),
        ] {
            plan.observe(observed_at, ended).unwrap();
            assert_eq!(plan.end().unwrap().as_deref(), expected);
        }
    }

    #[test]
    fn a_plan_end_uses_the_newest_observation_across_mixed_version_writers() {
        let dir = tempfile::tempdir().unwrap();
        let plan = LocalPlan::new(dir.path(), "/h/.a");
        let declared = Key::declared("claude", "/h/.a", [1; 32]);
        let stored = Key::stored("claude", "/h/.a");
        let end = |stamp| {
            write_refusal_keeping(
                &declared.path(dir.path()),
                declared,
                Refusal {
                    endpoint: "usage".into(),
                    status: "plan_ended".into(),
                    code: Some("403".into()),
                    detail: "profile confirmed an end".into(),
                    expires_at: stamp + REFUSAL_WINDOW_S,
                },
                stamp,
                false,
                None,
            )
            .unwrap();
        };
        let measured = |stamp, body| {
            write_figure(
                &stored.path(dir.path()),
                stored.harness,
                stored.dir,
                body,
                stamp,
            );
        };
        let usage = || json!({"seven_day": {"utilization": 20}});

        end(20);
        measured(30, usage());
        assert_eq!(plan.end().unwrap(), None, "newer legacy figure");

        end(35);
        write_refusal(
            &stored.path(dir.path()),
            stored.harness,
            stored.dir,
            Refusal {
                endpoint: "usage".into(),
                status: "rate_limited".into(),
                code: Some("429".into()),
                detail: "backoff".into(),
                expires_at: 40 + REFUSAL_WINDOW_S,
            },
            40,
        )
        .unwrap();
        assert!(
            plan.end().unwrap().is_some(),
            "429 did not refresh its figure"
        );

        measured(50, json!({}));
        assert!(
            plan.end().unwrap().is_some(),
            "empty usage does not measure"
        );

        plan.observe(60_000_000_000, None).unwrap();
        assert_eq!(plan.end().unwrap(), None, "newer account observation");

        end(70);
        assert!(plan.end().unwrap().is_some(), "later legacy writer");
        plan.preserve().unwrap();
        std::fs::remove_file(declared.path(dir.path())).unwrap();
        assert!(
            plan.end().unwrap().is_some(),
            "persisted before slot overwrite"
        );
        measured(90, usage());
        assert_eq!(plan.end().unwrap(), None, "later mixed-version recovery");
    }

    #[test]
    fn a_kept_figure_keeps_its_own_stamp_and_a_consumed_reset_is_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let path = record_path(dir.path(), "claude", "/h/.a");
        let body = |weekly: u64, reset: &str| {
            json!({"five_hour": {"utilization": 10, "resets_at": "2099-01-01T05:00:00Z"},
                   "seven_day": {"utilization": weekly, "resets_at": reset}})
        };
        write_figure(
            &path,
            "claude",
            "/h/.a",
            body(20, "2099-01-01T00:00:00Z"),
            1000,
        );
        write_figure(
            &path,
            "claude",
            "/h/.a",
            body(40, "2099-01-01T00:00:00Z"),
            1600,
        );
        let record = read(&path, "claude", "/h/.a").unwrap();
        assert_eq!(record.prior.as_ref().map(|p| p.fetched_at), Some(1000));
        write_refusal(
            &path,
            "claude",
            "/h/.a",
            Refusal {
                endpoint: "usage".into(),
                status: "rate_limited".into(),
                code: Some("429".into()),
                detail: "HTTP 429".into(),
                expires_at: 1900,
            },
            1700,
        )
        .unwrap();
        let record = read(&path, "claude", "/h/.a").unwrap();
        assert_eq!(record.usage_fetched_at, Some(1600));
        let FigureRead::Served(served) = figure(&record, Harness::Claude, Some(300), 1800) else {
            panic!("served");
        };
        assert_eq!((served.fetched_at, served.age), (1600, 200));
        assert!(matches!(
            figure(&record, Harness::Claude, Some(100), 1800),
            FigureRead::Miss
        ));
        assert!(refusal(&record, "usage", 1800).is_some());
        assert!(refusal(&record, "usage", 1900).is_none());
        assert!(refusal(&record, "token", 1800).is_none());
        write_figure(
            &path,
            "claude",
            "/h/.a",
            body(40, "2000-01-01T00:00:00Z"),
            2000,
        );
        let record = read(&path, "claude", "/h/.a").unwrap();
        assert!(matches!(
            figure(&record, Harness::Claude, None, 1_800_000_000),
            FigureRead::Reset(_)
        ));
        assert!(read(&path, "claude", "/h/.b").is_none());
    }

    /// A worker writes the usage folder, so it can leave a link under the name
    /// of a temporary file or in place of a folder below. The owner's own link
    /// at the usage folder stays good.
    #[test]
    fn a_link_below_the_usage_folder_changes_and_makes_nothing_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (usage, real, person) = (root.join("usage"), root.join("real"), root.join("person"));
        let behind = root.join("behind");
        for folder in [&real, &behind] {
            std::fs::create_dir(folder).unwrap();
        }
        std::os::unix::fs::symlink(&real, &usage).unwrap();
        std::fs::write(&person, "person\n").unwrap();
        let (stored, declared) = (
            Key::stored("claude", "/h/.a"),
            Key::declared("claude", "/h/.a", [1; 32]),
        );
        let paths = [
            stored.path(&usage),
            declared.path(&usage),
            stored.grant_path(&usage),
            stored.path(&usage.join("token")),
        ];
        let pid = std::process::id();
        for path in &paths {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            for temp in [format!("{name}.{pid}.tmp"), format!(".{name}.{pid}.0.tmp")] {
                std::os::unix::fs::symlink(&person, path.with_file_name(temp)).unwrap();
            }
            write_grants(path, stored, json!({"fixture": 1}), 1000).unwrap();
            assert!(path.symlink_metadata().unwrap().is_file(), "{path:?}");
            assert_eq!(std::fs::read_to_string(&person).unwrap(), "person\n");
        }
        for (slot, write) in [
            ("declared", &paths[1]),
            ("grants", &paths[2]),
            ("token", &paths[3]),
        ] {
            let folder = usage.join(slot);
            std::fs::remove_dir_all(&folder).unwrap();
            std::os::unix::fs::symlink(&behind, &folder).unwrap();
            let cause = write_grants(write, stored, json!({}), 1000).unwrap_err();
            assert!(cause.contains(folder.to_str().unwrap()), "{cause}");
        }
        std::os::unix::fs::symlink(&behind, usage.join("plans")).unwrap();
        let cause = LocalPlan::new(&usage, "/h/.a")
            .observe(1, None)
            .unwrap_err();
        assert!(
            cause.contains(usage.join("plans").to_str().unwrap()),
            "{cause}"
        );
        assert_eq!(std::fs::read_dir(&behind).unwrap().count(), 0);
    }
}
