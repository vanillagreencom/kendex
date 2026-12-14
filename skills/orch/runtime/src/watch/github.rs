//! The GitHub read duty, one
//! body on `Duty::GitHub` on the long cadence after the tracker: the
//! merged index of every lane item and Verifying item, the parked
//! dependency's state, the
//! refresh workflow's last runs, the main branch's push and nightly runs
//! and their budget warnings, the reducer pass (`pr_watch`), the outside
//! contributions (`outside`), the security alerts (`security`) and the
//! GitHub items the verification judges (`issue_items`), each
//! read through `gh api` via the one runner, decoded at the
//! boundary in the verify module's wire forms (`T`, `Optional<T>`,
//! `Nullable<T>`), and paginated with the page set's
//! total checked where the response supplies one. If a closed list stops
//! early, its decoded merges still count and only lookups that need the
//! unread range remain unresolved. The duty reports the cause as
//! `watch-step-failed step=github`. A refused sign-in is
//! renewed for every duty's reads (§ the sign-in); one that cannot be
//! renewed is also the owner's turn, `github-auth-failed`.
//!
//! The tracker's terminal verdicts the parked-merged hand consults come
//! through the slot the tracker duty writes (`tracker::Shared`), which
//! this duty's inventory joins: both bodies run on the shared thread, the
//! tracker first in the tie order, each writing its own member.
//!
//! The reads name an object by its own identity, a repository and a
//! number, a workflow file, a run or job id, or a head by owner and
//! branch. The GitHub duty shares closed pull pages within one pass. Each
//! completion report starts its own read through the same list reader. The
//! tracker duty's separate terminal close can search
//! for a single item's mention, with a refusal holding only that close.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use agent_runtime::clock;
use agent_runtime::journal::Env;
use agent_runtime::record::Locking;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::ops::cycle::PhaseWindow;
use crate::ops::store::{self, LanePendingPr, Write as StoreWrite};
use crate::settings::Settings;
use crate::state::{self, Lane, LaneStatus};
use crate::verify::wire::{
    Issue, IssueText, Job, Nullable, Optional, Pull, RunStatus, RunsPage, WorkflowRun,
    WorkflowsPage,
};
use crate::verify::{
    self, ACTIONS_SEARCH_CAP, Answer, Budget, Failed, Gh, MAX_PAGES, PER_PAGE, Page, Unrun,
};
use crate::watch::{Baseline, Body, Change, Event, Produced, Tick};

use super::owner_alert::{self, Word};
use super::tracker::{Shared, TerminalState, VerifyingItem};
use super::{outside, pr_watch, security};

/// The start-counter tag every GitHub call is counted under.
const TAG: &str = "github";

/// The search endpoint's documented cap on results: a search reaching it
/// is refused, never read as the whole set.
const SEARCH_CAP: usize = 1000;

/// The default-branch workflows a red main is read from, beside the
/// declared ones.
const MAIN_WORKFLOWS: [&str; 2] = ["skill-tests.yml", "ci.yml"];

/// The refresh workflow the consumer-refresh incident reads.
const REFRESH_WORKFLOW: &str = "kendex-refresh.yml";

/// Baseline row kinds this module owns.
pub const MERGED_ROW: &str = "merged";
// The dated keys still prove observations. An incomplete history cannot
// decide which one delivers the lane.
const MERGE_HISTORY_UNREAD: &str = "history-unread";
pub const PARKED_UNTIL_ROW: &str = "parked-until";
pub const REFRESH_ROW: &str = "refresh-failing";
/// The push read's mark of its last pass (`PushMark`), red or clear.
pub const MAIN_PUSH_ROW: &str = "main-push-failing";
pub const MAIN_SCHEDULE_ROW: &str = "main-schedule-failing";
pub const MAIN_ABSENT_ROW: &str = "main-workflow-absent";

/// The repository the refresh pull request's merged line names; its row
/// is kept through the prune.
pub(super) const REFRESH_ITEM: &str = "kendex/refresh";

/// The workflow whose completed runs carry the budget annotations.
const BUDGET_WORKFLOW: &str = "skill-tests.yml";

/// Baseline row kind of the budget scan's state.
pub const MAIN_BUDGET_ROW: &str = "main-push-budget";

/// The prefix of a budget warning's message.
const BUDGET_WARNING: &str = "run-all-budget ";

/// Baseline row kind of the owner's turn for a sign-in that cannot be
/// renewed: one row, under the one key, holding the turn's word.
pub const SIGN_IN_ROW: &str = "github-auth";
const SIGN_IN_KEY: &str = "github";
const SIGN_IN_STATE: &str = "unrenewed";

/// The owner's notice of that sign-in, under the state directory.
const SIGN_IN_ALERT_FILE: &str = "github-auth-failed.txt";

// --- what a pass hands over -----------------------------------------------------

/// What the GitHub reads of one pass settled, for the heartbeat.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Inventory {
    /// The merged keys (`<repo>#<n>`) of each item that has any.
    pub merged: BTreeMap<String, Vec<String>>,
    /// The exact park records whose wait target released on this pass.
    #[serde(skip)]
    pub released_parks: BTreeMap<String, Value>,
    /// Items whose latest merge is unproved. Confirmed keys can coexist
    /// with this marker, and verification waits for the whole answer.
    pub merge_unread: BTreeSet<String>,
    /// The Tracker pass already published when this GitHub pass read its items.
    #[serde(skip)]
    pub tracker_pass: Option<u64>,
    /// The repositories whose refresh workflow stands red, with the cause.
    pub refresh_failing: BTreeMap<String, String>,
    /// The `<repo>:<workflow>` rows standing red on main, with the failing
    /// jobs.
    pub main_failing: BTreeMap<String, String>,
    /// The reducer pass's standing attention (`pr_watch_context`), `None`
    /// where every repository's reducer exited zero.
    pub pr_watch: Option<pr_watch::Context>,
    /// Each open Dependabot pull request an alert links, `<repo>#<pr>`, to
    /// its open alerts or `none` (the `bot-fix` rows the heartbeat marks
    /// its open list with).
    pub bot_fix: BTreeMap<String, String>,
    /// The GitHub-tracked items the verification judges ([`issue_items`]).
    pub verifying: Vec<IssueItem>,
}

impl Inventory {
    fn release_park(&mut self, lane: &Lane) {
        if lane.status == LaneStatus::Parked
            && let Some(park) = lane.extra.get("parked")
        {
            self.released_parks.insert(lane.item.clone(), park.clone());
        }
    }

    pub(super) fn park_released(&self, lane: &Lane) -> bool {
        lane.extra.get("parked").is_some_and(|park| {
            park.get("hold").and_then(Value::as_bool) != Some(true)
                && park.get("ask").is_none()
                && self.released_parks.get(&lane.item) == Some(park)
        })
    }
}

/// An open GitHub issue its own merged pull request left open with a
/// post-merge box in its body: the item the verification judges, `item.id`
/// `<repo>#<n>`, its key in [`Inventory::merged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IssueItem {
    pub repo: String,
    pub number: u64,
    pub item: VerifyingItem,
}

/// What the reads of one pass produced.
#[derive(Default)]
struct Read {
    produced: Produced,
    inventory: Inventory,
    closed: ClosedPulls,
    open: OpenPulls,
}

/// What the reads run on.
pub struct Inputs<'a> {
    pub repos: &'a [String],
    pub settings: &'a Settings,
    pub lanes: &'a [Lane],
    /// The tracker's terminal state of each lane item it answered for on
    /// its last pass, which the parked-merged hand consults.
    pub terminal: &'a BTreeMap<String, TerminalState>,
    /// The tracker's Verifying items of its last pass: the merged index
    /// also holds the landing of each one no live lane carries.
    pub verifying: &'a [VerifyingItem],
    /// The merged inventory's floor as an epoch second.
    pub since: Option<u64>,
    pub now: u64,
}

// --- the transport ----------------------------------------------------------------

pub(super) fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// The refusal of a read `gh` gave no answer to.
pub(super) fn unrun(read: &'static str, unrun: &Unrun) -> Error {
    refused(
        "github-read-failed",
        &[("read", read), ("cause", &unrun.detail())],
    )
}

// --- the sign-in ------------------------------------------------------------------
//
// `watch run` selects its credential through the github skill's ladder before
// its claim and starts itself again in place under the selection, so a watch
// that cannot read GitHub never claims, and every program the watch starts
// outside the handle inherits a validated pair. The process lives for hours
// and across hand-overs, so a credential that expires later is renewed here,
// by running the ladder again: the renewal rides each handle's own pairs,
// since a process running threads cannot reset its own environment safely,
// and a second start in place would end the duties in flight, drop the
// runner's state and lose the read that met the refusal.

/// The github skill's credential ladder under the project's install.
const GH_AUTH_LADDER: &str = ".agents/skills/github/scripts/gh-auth-ladder";

/// How long the ladder's bounded probes may take together.
const GH_AUTH_LADDER_TIMEOUT: Duration = Duration::from_secs(120);

/// The ladder returns GH_TOKEN and GITHUB_TOKEN without a host. For a named
/// host it also returns GH_ENTERPRISE_TOKEN and GITHUB_ENTERPRISE_TOKEN.
/// An empty value masks an inherited token (gh 2.103.3 reads it as unset).
pub type Credential = Vec<(String, OsString)>;

/// `credential` as the runner's environment pairs.
pub(crate) fn credential_env(credential: &[(String, OsString)]) -> Vec<(&str, &OsStr)> {
    credential
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_os_str()))
        .collect()
}

/// Run the ladder over the project at `project`, its environment this
/// process's with `current` over it: the two variables it prints, or
/// `auth-failed service=github` with its last line where no candidate
/// works, the ladder's refusal naming each source it tried and why that
/// failed, after any warning the ladder printed first; a ladder that never
/// started or gave no answer is the runner's error.
pub fn select_sign_in(project: &Path, current: &[(String, OsString)]) -> Result<Credential> {
    select_sign_in_bounded(project, current, GH_AUTH_LADDER_TIMEOUT)
}

pub(crate) fn select_sign_in_for_host(
    project: &Path,
    current: &[(String, OsString)],
    hostname: &str,
) -> Result<Credential> {
    run_sign_in_ladder(project, current, GH_AUTH_LADDER_TIMEOUT, Some(hostname))
}

fn select_sign_in_bounded(
    project: &Path,
    current: &[(String, OsString)],
    bound: Duration,
) -> Result<Credential> {
    run_sign_in_ladder(project, current, bound, None)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the watch's run of the github skill's credential ladder through the one runner, at its start and on a refused sign-in"
)]
fn run_sign_in_ladder(
    project: &Path,
    current: &[(String, OsString)],
    bound: Duration,
    hostname: Option<&str>,
) -> Result<Credential> {
    let env = credential_env(current);
    let project_root = project.display().to_string();
    let mut args = vec!["--project", project_root.as_str()];
    if let Some(hostname) = hostname {
        args.extend(["--hostname", hostname]);
    }
    let out = agent_runtime::host::run_tagged_in(
        "watch",
        "gh-auth-ladder",
        &project.join(GH_AUTH_LADDER),
        "select",
        &args,
        agent_runtime::host::Place {
            cwd: None,
            env: &env,
        },
        bound,
    )?;
    if !out.status.success() {
        let stderr = agent_runtime::host::stderr_text(&out);
        let line = stderr.lines().last().unwrap_or_default();
        let mut fields = vec![("service", "github"), ("detail", line)];
        if hostname.is_some()
            && let Some(cause) =
                line.strip_prefix("gh-auth-ladder: auth-failed ")
                    .and_then(|record| {
                        record
                            .split_ascii_whitespace()
                            .find_map(|field| field.strip_prefix("auth-cause="))
                    })
        {
            fields.push(("auth-cause", cause));
        }
        return Err(refused("auth-failed", &fields));
    }
    Ok(agent_runtime::host::stdout_text(&out)
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| {
            matches!(*name, "GH_TOKEN" | "GITHUB_TOKEN")
                || (hostname.is_some()
                    && matches!(*name, "GH_ENTERPRISE_TOKEN" | "GITHUB_ENTERPRISE_TOKEN"))
        })
        .map(|(name, value)| (name.to_owned(), value.into()))
        .collect())
}

/// The watch's sign-in after its start: the project the ladder runs over
/// and where the renewals stand. Installed by `watch run` alone, so every
/// other command's reads keep their own environment's credential.
struct SignIn {
    project: PathBuf,
    standing: Mutex<Renewals>,
}

#[derive(Default)]
struct Renewals {
    /// The pair the last renewal selected; empty until one has run, the
    /// start's selection standing in this process's environment.
    pairs: Credential,
    /// How many renewals have selected.
    generation: u64,
    /// A renewal that selected nothing, its cause word and its words,
    /// standing until the GitHub duty's next pass, so a refused sign-in
    /// runs the ladder at most once per long cadence.
    failed: Option<(String, String)>,
}

static SIGN_IN: OnceLock<SignIn> = OnceLock::new();

/// The sign-in of this `watch run`, renewed over `project`.
pub fn install_sign_in(project: &Path) {
    let _ = SIGN_IN.set(SignIn {
        project: project.to_path_buf(),
        standing: Mutex::new(Renewals::default()),
    });
}

fn renewals_of(sign_in: &SignIn) -> std::sync::MutexGuard<'_, Renewals> {
    sign_in.standing.lock().unwrap_or_else(|p| p.into_inner())
}

/// Give a short-deadline duty the same sign-in and renewal path as ordinary
/// watch reads, including time spent waiting on an in-progress renewal.
#[derive(Clone, Copy)]
struct ReadDeadline<'a> {
    clock: &'a dyn clock::Clock,
    deadline: Instant,
}

#[allow(
    clippy::disallowed_methods,
    reason = "the hosted evidence deadline uses the watch clock for renewal and lock waits"
)]
impl ReadDeadline<'_> {
    fn remaining(self) -> Result<Duration> {
        let left = self.deadline.saturating_duration_since(self.clock.now());
        if left.is_zero() {
            return Err(refused("github-read-deadline", &[]));
        }
        Ok(left)
    }

    fn standing(self, sign_in: &SignIn) -> Result<std::sync::MutexGuard<'_, Renewals>> {
        use std::sync::TryLockError;
        loop {
            let left = self.remaining()?;
            match sign_in.standing.try_lock() {
                Ok(standing) => return Ok(standing),
                Err(TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    self.clock.sleep(left.min(Duration::from_millis(20)))
                }
            }
        }
    }
}

fn read_standing<'a>(
    sign_in: &'a SignIn,
    budget: Option<ReadDeadline<'_>>,
) -> Result<std::sync::MutexGuard<'a, Renewals>> {
    match budget {
        Some(budget) => budget.standing(sign_in),
        None => Ok(renewals_of(sign_in)),
    }
}

/// The pair a child that reads GitHub takes over this process's
/// environment, and the renewal it was selected by.
fn sign_in_now(budget: Option<ReadDeadline<'_>>) -> Result<(Credential, u64)> {
    match SIGN_IN.get() {
        None => Ok((Credential::new(), 0)),
        Some(sign_in) => {
            let standing = read_standing(sign_in, budget)?;
            Ok((standing.pairs.clone(), standing.generation))
        }
    }
}

/// The renewed pair for a child the watch starts outside the handle.
pub(crate) fn renewed_credential() -> Credential {
    match SIGN_IN.get() {
        None => Credential::new(),
        Some(sign_in) => renewals_of(sign_in).pairs.clone(),
    }
}

/// The refusal of a sign-in that could not be renewed: `cause` one word,
/// `detail` what said so.
fn sign_in_failed(cause: &str, detail: &str) -> Error {
    refused(
        "github-auth-failed",
        &[("cause", cause), ("detail", detail)],
    )
}

/// What a read whose sign-in was refused does next.
enum Renewal {
    /// No `watch run` installed a sign-in: the refusal stands as the read's.
    Unowned,
    /// Read again under this pair.
    Selected(Credential),
}

/// Renew the sign-in a read under renewal `seen` met refused: a newer
/// renewal is taken as it stands, a failed one standing refuses at once,
/// else the ladder runs. The lock is held while it runs, so the reads of
/// other duties wait for its pair rather than run it again.
fn renew_sign_in(seen: u64, budget: Option<ReadDeadline<'_>>) -> Result<Renewal> {
    let Some(sign_in) = SIGN_IN.get() else {
        return Ok(Renewal::Unowned);
    };
    let mut standing = read_standing(sign_in, budget)?;
    if let Some((cause, detail)) = &standing.failed {
        return Err(sign_in_failed(cause, detail));
    }
    if standing.generation == seen {
        let bound = match budget {
            Some(budget) => budget.remaining()?.min(GH_AUTH_LADDER_TIMEOUT),
            None => GH_AUTH_LADDER_TIMEOUT,
        };
        let selected = select_sign_in_bounded(&sign_in.project, &standing.pairs, bound);
        if let Some(budget) = budget {
            budget.remaining()?;
        }
        match selected {
            Ok(pairs) => {
                standing.pairs = pairs;
                standing.generation += 1;
                let _ = writeln!(
                    std::io::stderr(),
                    "github-sign-in-renewed generation={}",
                    standing.generation
                );
            }
            Err(e) => {
                let failed = (e.key().to_owned(), e.to_string());
                let refusal = sign_in_failed(&failed.0, &failed.1);
                standing.failed = Some(failed);
                return Err(refusal);
            }
        }
    }
    Ok(Renewal::Selected(standing.pairs.clone()))
}

/// A read under a renewed pair refused again: the refusal stands until the
/// GitHub duty's next pass, as a failed renewal does.
fn refused_again(failed: &Failed, budget: Option<ReadDeadline<'_>>) -> Result<Error> {
    let cause = if failed.exit == Some(4) {
        "exit-4"
    } else {
        "http-401"
    };
    let detail = failed.detail();
    if let Some(sign_in) = SIGN_IN.get() {
        read_standing(sign_in, budget)?.failed = Some((cause.to_owned(), detail.clone()));
    }
    Ok(sign_in_failed(cause, &detail))
}

/// The GitHub duty's pass may run the ladder again.
fn retry_renewal() {
    if let Some(sign_in) = SIGN_IN.get() {
        renewals_of(sign_in).failed = None;
    }
}

/// The watch's `gh` handle: `cli` resolved as the caller named it
/// (production: on `PATH`), its starts counted under the GitHub tag, under
/// the renewed sign-in where one stands.
pub(crate) fn handle(cli: &Path) -> Gh<'static> {
    Gh::with_env(cli, renewed_credential()).tagged(TAG)
}

/// The exact App identity from the installed GitHub package, shared with
/// its refresh review route. Read the literal assignment without sourcing it.
pub(super) fn fleet_app_login(project: &Path) -> std::result::Result<String, String> {
    const KEY: &str = "FLEET_APP_LOGIN";
    let path = project.join(".agents/skills/github/scripts/lib/refresh-identity.sh");
    let keys = agent_runtime::settings::Keys {
        read: &[],
        load: &[KEY],
    };
    let data = agent_runtime::settings::private_env_file(&path, None, &keys)
        .map_err(|error| format!("fleet-app-identity-unreadable: {error}"))?;
    let mut values = data.values.into_iter();
    match (values.next(), values.next()) {
        (Some((_, login)), None)
            if login
                .strip_suffix("[bot]")
                .is_some_and(|slug| !slug.is_empty()) =>
        {
            Ok(login)
        }
        _ => Err(format!(
            "fleet-app-identity-unconfigured path={}",
            path.display()
        )),
    }
}

/// GitHub reads for a public repository whose evidence expires this turn.
pub(super) struct BudgetedReader<'a> {
    gh: Gh<'a>,
    budget: ReadDeadline<'a>,
}

impl<'a> BudgetedReader<'a> {
    pub(super) fn public(
        program: &Path,
        clock: &'a dyn clock::Clock,
        deadline: Instant,
        tag: &'static str,
    ) -> Self {
        Self {
            gh: Gh::within(program, Budget::until(clock, deadline))
                .tagged(tag)
                .adding_env(vec![("GH_HOST".into(), "github.com".into())]),
            budget: ReadDeadline { clock, deadline },
        }
    }

    pub(super) fn object<T: DeserializeOwned>(
        &self,
        read: &'static str,
        path: &str,
    ) -> Result<Option<T>> {
        self.gh.object_with_deadline(read, path, Some(self.budget))
    }
}

/// The watch's reads over the one handle: GitHub's 404 is the answer
/// `None`, every other failure the read's refusal under the duty's keys.
impl Gh<'_> {
    /// What one `gh api` read answered: the bytes of a call that exited
    /// zero, or `None` where the last status gh wrote is 404. A refused
    /// sign-in is renewed and the read asked once more; one that cannot be
    /// renewed refuses `github-auth-failed`. `flags` follow the path.
    fn answer(&self, read: &'static str, path: &str, flags: &[&str]) -> Result<Option<Vec<u8>>> {
        self.answer_with_deadline(read, path, flags, None)
    }

    fn answer_with_deadline(
        &self,
        read: &'static str,
        path: &str,
        flags: &[&str],
        budget: Option<ReadDeadline<'_>>,
    ) -> Result<Option<Vec<u8>>> {
        let args: Vec<&str> = ["api", path].iter().chain(flags).copied().collect();
        let (pairs, seen) = sign_in_now(budget)?;
        let answer = match self.adding_env(pairs).run(read, &args, None) {
            Ok(Answer::Failed(failed)) if failed.sign_in_refused() => {
                match renew_sign_in(seen, budget)? {
                    Renewal::Unowned => Ok(Answer::Failed(failed)),
                    Renewal::Selected(pairs) => match self.adding_env(pairs).run(read, &args, None)
                    {
                        Ok(Answer::Failed(again)) if again.sign_in_refused() => {
                            return Err(refused_again(&again, budget)?);
                        }
                        other => other,
                    },
                }
            }
            other => other,
        };
        match answer {
            Err(e) => Err(unrun(read, &e)),
            Ok(Answer::Printed { stdout, .. }) => Ok(Some(stdout)),
            Ok(Answer::Failed(failed)) if failed.http() == Some(404) => Ok(None),
            Ok(Answer::Failed(failed)) => Err(refused(
                "github-read-failed",
                &[("read", read), ("path", path), ("cause", &failed.detail())],
            )),
        }
    }

    /// One object, decoded; a 404 is `None`.
    pub(crate) fn object<T: DeserializeOwned>(
        &self,
        read: &'static str,
        path: &str,
    ) -> Result<Option<T>> {
        self.object_with_deadline(read, path, None)
    }

    fn object_with_deadline<T: DeserializeOwned>(
        &self,
        read: &'static str,
        path: &str,
        budget: Option<ReadDeadline<'_>>,
    ) -> Result<Option<T>> {
        match self.answer_with_deadline(read, path, &[], budget)? {
            None => Ok(None),
            Some(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
                refused(
                    "github-response-invalid",
                    &[("read", read), ("path", path), ("cause", &e.to_string())],
                )
            }),
        }
    }

    /// The text an endpoint printed (a job's log) with no terminal control
    /// left in it; a 404 is `None`. gh refuses a non-JSON body holding an
    /// ESC byte unless asked to print it raw (v2.104.0
    /// `pkg/cmd/api/api.go` `processResponse`), and Actions logs carry
    /// their producers' colour sequences, so the raw body is asked for and
    /// its controls dropped here.
    fn text(&self, read: &'static str, path: &str) -> Result<Option<String>> {
        Ok(self
            .answer(read, path, &["--allow-escape-sequences"])?
            .map(|bytes| printable(&String::from_utf8_lossy(&bytes))))
    }

    /// Every member of a collection whose pages carry a total
    /// (`verify::collection`); a 404 on any page is `None`.
    fn collection<P: Page>(
        &self,
        read: &'static str,
        path: &str,
    ) -> Result<Option<Vec<P::Member>>> {
        let read_all = verify::collection(
            path,
            |page| match self.object::<P>(read, page) {
                Ok(Some(decoded)) => Ok(decoded),
                Ok(None) => Err(None),
                Err(e) => Err(Some(e)),
            },
            || {
                Some(refused(
                    "github-total-mismatch",
                    &[("read", read), ("path", path)],
                ))
            },
        );
        match read_all {
            Ok(members) => Ok(Some(members)),
            Err(None) => Ok(None),
            Err(Some(e)) => Err(e),
        }
    }

    /// Read a cursor page through the same authenticated REST path as an
    /// object. GitHub's activity endpoint uses the Link header's `after`
    /// cursor and returns the same rows when only `page` changes.
    pub(crate) fn cursor_page<T: DeserializeOwned>(
        &self,
        read: &'static str,
        path: &str,
    ) -> Result<Option<CursorPage<T>>> {
        let Some(bytes) = self.answer(read, path, &["--include"])? else {
            return Ok(None);
        };
        let invalid = || refused("github-response-invalid", &[("read", read), ("path", path)]);
        let response = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        let (headers, body) = response
            .split_once("\r\n\r\n")
            .or_else(|| response.split_once("\n\n"))
            .filter(|(headers, _)| headers.starts_with("HTTP/"))
            .ok_or_else(invalid)?;
        let links = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case("link"))
            .flat_map(|(_, value)| value.split(','));
        let next = links
            .filter_map(|link| link.rsplit_once(';'))
            .find(|(_, rel)| rel.trim() == "rel=\"next\"")
            .map(|(link, _)| {
                // Reuse the original path and filters. Only the opaque cursor
                // crosses from the Link header into the next request.
                link.trim()
                    .strip_prefix('<')
                    .and_then(|link| link.strip_suffix('>'))
                    .and_then(|link| link.split_once('?'))
                    .and_then(|(_, query)| {
                        query
                            .split('&')
                            .find_map(|part| part.strip_prefix("after="))
                    })
                    .filter(|cursor| {
                        !cursor.is_empty()
                            && !cursor.contains(['#', '<', '>'])
                            && !cursor.contains(char::is_whitespace)
                    })
                    .map(str::to_owned)
                    .ok_or_else(invalid)
            })
            .transpose()?;
        let members = serde_json::from_str(body).map_err(|_| invalid())?;
        Ok(Some(CursorPage { members, next }))
    }

    /// Every member of a list endpoint with no total (`verify::list`),
    /// past whose last page it is refused; a 404 on any page is `None`.
    pub(crate) fn list<T: DeserializeOwned>(
        &self,
        read: &'static str,
        path: &str,
    ) -> Result<Option<Vec<T>>> {
        let read_all = verify::list(
            path,
            |page| match self.object::<Vec<T>>(read, page) {
                Ok(Some(decoded)) => Ok(decoded),
                Ok(None) => Err(None),
                Err(e) => Err(Some(e)),
            },
            || Some(refused("github-capped", &[("read", read), ("path", path)])),
        );
        match read_all {
            Ok(members) => Ok(Some(members)),
            Err(None) => Ok(None),
            Err(Some(e)) => Err(e),
        }
    }
}

// --- the wire shapes ------------------------------------------------------------------

pub(crate) struct CursorPage<T> {
    pub(crate) members: Vec<T>,
    pub(crate) next: Option<String>,
}

/// `GET /search/issues`: the items' numbers; `pull_request` is present on
/// a pull request alone.
#[derive(Debug, serde::Deserialize)]
struct SearchPage {
    total_count: usize,
    incomplete_results: bool,
    items: Vec<SearchItem>,
}

#[derive(Debug, serde::Deserialize)]
struct SearchItem {
    number: u64,
    #[serde(default)]
    pull_request: Optional<Value>,
}

impl Page for SearchPage {
    type Member = SearchItem;
    fn total(&self) -> usize {
        self.total_count
    }
    fn members(self) -> Vec<SearchItem> {
        self.items
    }
}

/// `GET /repos/{owner}/{repo}/actions/runs/{id}/jobs`.
#[derive(Debug, serde::Deserialize)]
struct JobsPage {
    total_count: usize,
    jobs: Vec<Job>,
}

/// `GET /repos/{owner}/{repo}/check-runs/{id}/annotations` (no total).
#[derive(Debug, serde::Deserialize)]
struct Annotation {
    message: String,
    annotation_level: String,
}

/// The budget scan's row, `{watermark,seen,pending}` as raw compact JSON,
/// in the field order a released watch's row holds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, serde::Deserialize)]
struct BudgetState {
    watermark: String,
    seen: Vec<u64>,
    pending: Vec<u64>,
}

impl Page for JobsPage {
    type Member = Job;
    fn total(&self) -> usize {
        self.total_count
    }
    fn members(self) -> Vec<Job> {
        self.jobs
    }
}

// --- the lane-own rule ------------------------------------------------------------------

/// Whether a pull request is the lane's own: its head owner is the
/// repository's, and its
/// number is the recorded one, its head branch the key, the key in the
/// conventional-commit scope that opens the title, or the first word
/// after `Closes` on a body line.
pub(super) fn lane_own(pull: &Pull, item: &str, owner: &str, pr: Option<u64>) -> bool {
    let key = item.to_ascii_lowercase();
    lane_own_with_mentions(pull, &key, owner, pr, || {
        scope_names(&pull.title.to_ascii_lowercase(), &key) || body_closes(&pull.body, &key)
    })
}

fn lane_own_with_mentions(
    pull: &Pull,
    key: &str,
    owner: &str,
    pr: Option<u64>,
    mentions: impl FnOnce() -> bool,
) -> bool {
    owned_head(pull, owner)
        && (pr == Some(pull.number) || pull.head.branch.eq_ignore_ascii_case(key) || mentions())
}

fn owned_head(pull: &Pull, owner: &str) -> bool {
    matches!(&pull.head.repo, Nullable::Present(repo) if repo.owner.login.eq_ignore_ascii_case(owner))
}

/// Whether a body line says `Closes KEY`, case-insensitively.
fn body_closes(body: &Nullable<String>, key: &str) -> bool {
    body_names(body, key, closes_target)
}

/// Launch admission treats a partial pull request as its item's own work.
pub(crate) fn body_names_for_admission(body: &Nullable<String>, key: &str) -> bool {
    body_names(body, key, |line| {
        closes_target(line).or_else(|| reference_target(line, "refs"))
    })
}

fn body_names(
    body: &Nullable<String>,
    key: &str,
    target_on_line: impl Fn(&str) -> Option<&str>,
) -> bool {
    let Nullable::Present(body) = body else {
        return false;
    };
    let key = key.to_ascii_lowercase();
    body.to_ascii_lowercase()
        .lines()
        .filter_map(target_on_line)
        .any(|target| names_key(target, &key))
}

/// `^[a-z]+\(([^)]*[ ,])?KEY([ ,][^)]*)?\)!?:` on a lowercased title.
pub(crate) fn scope_names(title: &str, key: &str) -> bool {
    title_scope(title).any(|word| word == key)
}

fn title_scope(title: &str) -> impl Iterator<Item = &str> {
    let scope = title
        .split_once('(')
        .filter(|(prefix, _)| !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_lowercase()))
        .and_then(|(_, rest)| rest.split_once(')'))
        .filter(|(_, after)| after.starts_with(':') || after.starts_with("!:"))
        .map(|(scope, _)| scope);
    scope.into_iter().flat_map(|scope| scope.split([' ', ',']))
}

/// `^\s*([-*+]\s+)?closes\s+KEY($|[^a-z0-9])` on a lowercased line.
fn closes_target(line: &str) -> Option<&str> {
    reference_target(line, "closes")
}

fn reference_target<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let mut rest = line.trim_start();
    if let Some(stripped) = rest.strip_prefix(['-', '*', '+']) {
        let trimmed = stripped.trim_start();
        if trimmed.len() < stripped.len() {
            rest = trimmed;
        }
    }
    let after = rest.strip_prefix(keyword)?;
    let trimmed = after.trim_start();
    (trimmed.len() < after.len()).then_some(trimmed)
}

fn names_key(target: &str, key: &str) -> bool {
    target
        .strip_prefix(key)
        .is_some_and(|tail| !tail.starts_with(|c: char| c.is_ascii_alphanumeric()))
}

/// The merge epoch of a lane's own merged pull request at or after
/// `since`.
fn merged_at(pull: &Pull, since: Option<u64>) -> Option<u64> {
    let stamp = match &pull.merged_at {
        Nullable::Present(stamp) => stamp,
        Nullable::Absent | Nullable::Null => return None,
    };
    let at = super::tracker::stamp_epoch(stamp)?;
    since.is_none_or(|floor| at >= floor).then_some(at)
}

// --- the reads ------------------------------------------------------------------------------

/// A lane's part in the merged index: its own recorded pull request where
/// one stands, and the dependency it is parked until.
struct MergeItem<'a> {
    lane: &'a Lane,
    item: String,
    parked: bool,
    /// `<repo>#<n>` of the item's own parked pull request.
    parked_key: Option<String>,
    /// The dependency's `(repo, number)` the record is parked until.
    until: Option<(String, u64)>,
    /// A record carrying a dependency: its own repository and any
    /// recorded pull request number.
    own: Option<(String, Option<u64>)>,
    /// The current session's lower bound when binding a replacement pull.
    resumed_at: Option<u64>,
}

fn merge_items(lanes: &[Lane]) -> Vec<MergeItem<'_>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for lane in lanes.iter().filter(|l| l.status != LaneStatus::Done) {
        if !seen.insert(lane.item.clone()) {
            continue;
        }
        let parked = lane
            .extra
            .get("parked")
            .filter(|_| lane.status == LaneStatus::Parked);
        let record = parked.or_else(|| lane.extra.get("pending_pr"));
        let repo_of = |v: &Value| {
            v.get("repo")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
        };
        let parked_key =
            parked.and_then(|p| Some(format!("{}#{}", repo_of(p)?, p.get("pr")?.as_u64()?)));
        let until = record.and_then(|p| {
            let until_pr = p.get("until_pr")?.as_u64()?;
            let repo = p
                .get("until_repo")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .or_else(|| repo_of(p))?;
            Some((repo, until_pr))
        });
        let own = until.as_ref().and_then(|_| {
            let record = record?;
            Some((repo_of(record)?, record.get("pr").and_then(Value::as_u64)))
        });
        out.push(MergeItem {
            lane,
            item: lane.item.clone(),
            parked: parked.is_some(),
            parked_key,
            until,
            own,
            resumed_at: lane
                .session_since
                .as_deref()
                .filter(|_| parked.is_none())
                .and_then(clock::epoch_secs),
        });
    }
    out
}

/// A lane's recorded pull request as `(repo, number)`: its park, else its
/// pending pull request, else its cycle's, the first record naming both.
pub(crate) fn recorded(lane: &Lane) -> Option<(String, u64)> {
    ["parked", "pending_pr", "cycle"].iter().find_map(|key| {
        let record = lane.extra.get(*key)?;
        let repo = record.get("repo")?.as_str()?;
        Some((repo.to_ascii_lowercase(), record.get("pr")?.as_u64()?))
    })
}

/// An item whose landing [`landings`] reads: the floor its merges are
/// judged at (its creation; `None` is unbounded) and the pull request a
/// lane record names for it.
pub(crate) struct Landing<'a> {
    pub item: &'a str,
    pub floor: Option<u64>,
    pub recorded: Option<(String, u64)>,
}

#[derive(serde::Deserialize)]
struct ClosedPull {
    updated_at: Option<String>,
    created_at: Option<String>,
    #[serde(flatten)]
    pull: Pull,
}

struct MergedPull {
    pull: Pull,
    at: u64,
    created_at: Option<u64>,
    scopes: Vec<String>,
    closes: Vec<String>,
}

impl MergedPull {
    fn new(row: ClosedPull) -> Option<Self> {
        let at = merged_at(&row.pull, None)?;
        let title = row.pull.title.to_ascii_lowercase();
        let scopes = title_scope(&title).map(str::to_owned).collect();
        let closes = match &row.pull.body {
            Nullable::Present(body) => body
                .to_ascii_lowercase()
                .lines()
                .filter_map(closes_target)
                .map(str::to_owned)
                .collect(),
            Nullable::Absent | Nullable::Null => Vec::new(),
        };
        Some(Self {
            pull: row.pull,
            at,
            created_at: row
                .created_at
                .as_deref()
                .and_then(super::tracker::stamp_epoch),
            scopes,
            closes,
        })
    }

    fn owns(&self, key: &str, owner: &str, pr: Option<u64>) -> bool {
        lane_own_with_mentions(&self.pull, key, owner, pr, || {
            self.scopes.iter().any(|scope| scope == key)
                || self.closes.iter().any(|target| names_key(target, key))
        })
    }
}

#[derive(Default)]
struct ClosedPages {
    pulls: Vec<MergedPull>,
    numbers: BTreeMap<u64, Option<usize>>,
    numbered: BTreeMap<u64, Pull>,
    pages: usize,
    complete: bool,
    oldest: Option<u64>,
    failure: Option<Error>,
}

enum ListedPull<'a> {
    Merged(&'a MergedPull),
    Unmerged,
    Unread,
}

impl ClosedPages {
    fn remember(&mut self, row: ClosedPull) {
        let number = row.pull.number;
        if let std::collections::btree_map::Entry::Vacant(entry) = self.numbers.entry(number) {
            if row.pull.state == "closed" && matches!(row.pull.merged_at, Nullable::Null) {
                entry.insert(None);
            } else if let Some(pull) = MergedPull::new(row) {
                entry.insert(Some(self.pulls.len()));
                self.pulls.push(pull);
            }
        }
    }

    fn lookup(&self, number: u64) -> ListedPull<'_> {
        match self.numbers.get(&number) {
            Some(Some(index)) => ListedPull::Merged(&self.pulls[*index]),
            Some(None) => ListedPull::Unmerged,
            None => ListedPull::Unread,
        }
    }

    fn covers(&self, floor: Option<u64>) -> bool {
        self.complete
            || self
                .oldest
                .zip(floor)
                .is_some_and(|(oldest, floor)| oldest < floor)
    }
}

/// One paged closed list per repository per pass. An older floor can
/// extend a proved prefix. A stopped read retains its pages and cause.
#[derive(Default)]
pub(crate) struct ClosedPulls(BTreeMap<String, ClosedPages>);

impl ClosedPulls {
    fn get(&mut self, gh: &Gh, repo: &str, floor: Option<u64>) -> Result<&mut ClosedPages> {
        self.read_until(gh, repo, |listed| listed.covers(floor))
    }

    /// A closed-unmerged entry is already conclusive. Open pulls retain their
    /// state, whether a cached list or the exact lookup answered.
    fn numbered(&mut self, gh: &Gh, open: &OpenPulls, repo: &str, pr: u64) -> Result<Option<Pull>> {
        let pages = self.read_until(gh, repo, |pages| pages.pages > 0)?;
        match pages.lookup(pr) {
            ListedPull::Merged(found) => return Ok(Some(found.pull.clone())),
            ListedPull::Unmerged => return Ok(None),
            ListedPull::Unread => {}
        }
        if let Some(pull) = pages.numbered.get(&pr) {
            return Ok(Some(pull.clone()));
        }
        if let Some(Ok(pulls)) = open.0.get(repo)
            && let Some(pull) = pulls.iter().find(|pull| pull.number == pr)
        {
            return Ok(Some(pull.clone()));
        }
        let pull = pull_by_number(gh, repo, pr)?;
        pages.numbered.insert(pr, pull.clone());
        Ok(Some(pull))
    }

    fn read_until(
        &mut self,
        gh: &Gh,
        repo: &str,
        enough: impl Fn(&ClosedPages) -> bool,
    ) -> Result<&mut ClosedPages> {
        let listed = self.0.entry(repo.to_owned()).or_default();
        if enough(listed) || listed.failure.is_some() {
            return Ok(listed);
        }
        let path = format!("repos/{repo}/pulls?state=closed&sort=updated&direction=desc");
        // A merge updates the pull. GitHub's descending update order bounds
        // the unseen pages when a page ends before the merge floor.
        // https://docs.github.com/en/rest/pulls/pulls#list-pull-requests
        while !enough(listed) {
            if listed.pages == MAX_PAGES {
                listed.failure = Some(refused(
                    "github-capped",
                    &[("read", "merged"), ("path", &path)],
                ));
                break;
            }
            let page = verify::paged(&path, listed.pages + 1);
            let pulls = match gh.object::<Vec<ClosedPull>>("merged", &page) {
                Ok(Some(pulls)) => pulls,
                Ok(None) => {
                    listed.failure = Some(refused(
                        "github-read-failed",
                        &[("read", "merged"), ("path", &page)],
                    ));
                    break;
                }
                Err(error) if sign_in_cause(&error).is_some() => return Err(error),
                Err(error) => {
                    listed.failure = Some(error);
                    break;
                }
            };
            listed.pages += 1;
            listed.complete = pulls.len() < PER_PAGE;
            listed.oldest = pulls
                .last()
                .and_then(|p| p.updated_at.as_deref())
                .and_then(super::tracker::stamp_epoch);
            for pull in pulls {
                listed.remember(pull);
            }
        }
        Ok(listed)
    }
}

#[derive(Default)]
pub(crate) struct OpenPulls(BTreeMap<String, Result<Vec<Pull>>>);

impl OpenPulls {
    pub(super) fn previously_failed(&self, repo: &str) -> bool {
        self.0.get(repo).is_some_and(std::result::Result::is_err)
    }

    pub(super) fn get(&mut self, gh: &Gh, repo: &str) -> Result<&Result<Vec<Pull>>> {
        use std::collections::btree_map::Entry;
        match self.0.entry(repo.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let path = format!("repos/{repo}/pulls?state=open");
                let pulls = gh.list("open-pulls", &path).and_then(|pulls| {
                    pulls.ok_or_else(|| {
                        refused(
                            "github-read-failed",
                            &[
                                ("read", "open-pulls"),
                                ("path", &path),
                                ("cause", "HTTP 404"),
                            ],
                        )
                    })
                });
                match pulls {
                    Err(error) if sign_in_cause(&error).is_some() => Err(error),
                    result => Ok(entry.insert(result)),
                }
            }
        }
    }
}

fn note_merge_failure(produced: &mut Produced, cause: &Error) {
    note_merge_failure_text(produced, &cause.to_string());
}

fn note_merge_failure_text(produced: &mut Produced, cause: &str) {
    let failed = produced.failed.get_or_insert_default();
    if !failed.lines().any(|line| line == cause) {
        if !failed.is_empty() {
            failed.push('\n');
        }
        failed.push_str(cause);
    }
}

fn pull_by_number(gh: &Gh, repo: &str, pr: u64) -> Result<Pull> {
    let path = format!("repos/{repo}/pulls/{pr}");
    gh.object("merged", &path)?
        .ok_or_else(|| refused("github-read-failed", &[("read", "merged"), ("path", &path)]))
}

/// A close-out's explicit repository and pull request.
pub fn parse_close_out_delivery(value: &str) -> Result<state::BoxDelivery> {
    let (repo, pr) = value
        .rsplit_once('#')
        .and_then(|(repo, n)| Some((repo, n.parse::<u64>().ok()?)))
        .filter(|(_, pr)| *pr > 0)
        .ok_or_else(|| refused("close-out-delivery-invalid", &[("delivery", value)]))?;
    verify::validate_repo(repo)?;
    Ok(state::BoxDelivery {
        repo: repo.to_ascii_lowercase(),
        pr,
    })
}

fn project_reader(project: &Path, host: Option<&str>) -> Result<Gh<'static>> {
    let host = host.map(|host| ("GH_HOST".to_owned(), OsString::from(host)));
    let mut current = renewed_credential();
    current.extend(host.iter().cloned());
    let mut credential = select_sign_in(project, &current)?;
    credential.extend(host);
    Ok(Gh::with_env(Path::new("gh"), credential)
        .tagged(TAG)
        .in_dir(project))
}

/// Read every candidate the handoff names. A missing or failed lookup
/// leaves the selection unread; two merged PRs on the branch are ambiguous.
pub fn close_out_delivery(
    project: &Path,
    repo: &str,
    branch: &str,
    pulls: &[u64],
) -> Result<Value> {
    verify::validate_repo(repo)?;
    let gh = project_reader(project, None)?;
    let mut found = Vec::new();
    for pr in pulls.iter().copied().collect::<BTreeSet<_>>() {
        let pull = pull_by_number(&gh, repo, pr)?;
        if pull.number != pr {
            return Err(refused(
                "close-out-delivery-unread",
                &[("repo", repo), ("pr", &pr.to_string())],
            ));
        }
        if pull.state == "closed" && merged_at(&pull, None).is_some() && pull.head.branch == branch
        {
            found.push(pull);
        }
    }
    match found.as_slice() {
        [pull] => Ok(serde_json::json!({
            "repo": repo, "pr": pull.number, "branch": pull.head.branch, "title": pull.title,
        })),
        [] => Err(refused(
            "close-out-delivery-missing",
            &[("repo", repo), ("branch", branch)],
        )),
        _ => Err(refused(
            "close-out-delivery-ambiguous",
            &[("repo", repo), ("branch", branch)],
        )),
    }
}

pub(crate) fn recovery_recorded(
    lane: &Lane,
    phase: Option<crate::ops::cycle::PhaseWindow>,
) -> Option<(String, u64)> {
    let records = [
        lane.extra.get("parked"),
        lane.extra.get("pending_pr"),
        crate::ops::cycle::current_cycle(lane, phase),
    ];
    let find = |fallback| {
        records.into_iter().flatten().find_map(|record| {
            let repo = record["repo"].as_str().or(fallback)?;
            Some((repo.to_ascii_lowercase(), record["pr"].as_u64()?))
        })
    };
    find(None).or_else(|| find(lane.repo.as_deref()))
}

fn recovery_delivery_matches(
    lane: &Lane,
    recorded: Option<&(String, u64)>,
    repo: &str,
    pr: u64,
) -> bool {
    let matches_recorded =
        recorded.is_none_or(|(own, number)| *number == pr && own.eq_ignore_ascii_case(repo));
    let requires_lane_repo = recorded.is_none() || lane.tracker.as_deref() == Some("github");
    matches_recorded
        && (!requires_lane_repo
            || lane
                .repo
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(repo)))
}

/// Authenticate the selected PR through the project's GitHub reader. A
/// recorded delivery binds its identity. A directive or handoff can supply
/// an unrecorded delivery only when the lane owns that PR in its own repo.
pub(crate) fn recovered_merge_at(
    project: &Path,
    lane: &Lane,
    phase: Option<crate::ops::cycle::PhaseWindow>,
    delivery: &state::BoxDelivery,
) -> Result<Option<u64>> {
    read_recovered_merge_at(project, lane, phase, delivery, false)
}

pub(crate) fn recovered_origin_merge_at(
    project: &Path,
    lane: &Lane,
    phase: Option<crate::ops::cycle::PhaseWindow>,
    delivery: &state::BoxDelivery,
) -> Result<Option<u64>> {
    read_recovered_merge_at(project, lane, phase, delivery, true)
}

fn read_recovered_merge_at(
    project: &Path,
    lane: &Lane,
    phase: Option<crate::ops::cycle::PhaseWindow>,
    delivery: &state::BoxDelivery,
    require_origin: bool,
) -> Result<Option<u64>> {
    let state::BoxDelivery { repo, pr } = delivery;
    verify::validate_repo(repo)?;
    let original = recovery_recorded(lane, phase);
    if !recovery_delivery_matches(lane, original.as_ref(), repo, *pr) {
        return Ok(None);
    }
    let gh = project_reader(project, require_origin.then_some("github.com"))?;
    let pull = pull_by_number(&gh, repo, *pr)?;
    let (owner, _) = repo.split_once('/').expect("validated repo");
    if pull.number == *pr
        && pull.state == "closed"
        && (original.is_some() || lane_own(&pull, &lane.item, owner, None))
        && (!require_origin
            || matches!(&pull.head.repo, Nullable::Present(head) if head.full_name.eq_ignore_ascii_case(repo)))
    {
        Ok(merged_at(&pull, None))
    } else {
        Ok(None)
    }
}

/// Each item's merged pull requests at or after its floor as `<repo>#<n>`
/// keys. Reconciliation requires a complete answer before it writes.
pub(crate) fn landings(
    gh: &Gh,
    repos: &[String],
    items: &[Landing],
) -> Result<BTreeMap<String, Vec<String>>> {
    Ok(indexed_landings(gh, repos, items, &mut ClosedPulls::default(), true)?.hits)
}

#[derive(Default)]
struct LandingRead {
    hits: BTreeMap<String, Vec<String>>,
    unread: BTreeMap<String, String>,
    failures: Vec<String>,
}

impl LandingRead {
    fn add(&mut self, item: &str, repo: &str, number: u64) {
        let key = format!("{repo}#{number}");
        let hits = self.hits.entry(item.to_owned()).or_default();
        if !hits.contains(&key) {
            hits.push(key);
        }
    }

    fn note_failures(&self, produced: &mut Produced) {
        for cause in &self.failures {
            note_merge_failure_text(produced, cause);
        }
    }
}

fn indexed_landings(
    gh: &Gh,
    repos: &[String],
    items: &[Landing],
    closed: &mut ClosedPulls,
    require_complete: bool,
) -> Result<LandingRead> {
    let mut out = LandingRead::default();
    let unrecorded: Vec<_> = items
        .iter()
        .filter(|l| l.recorded.is_none())
        .map(|landing| (landing, landing.item.to_ascii_lowercase()))
        .collect();
    if let Some(floor) = unrecorded.iter().map(|(l, _)| l.floor).min() {
        for repo in repos {
            let owner = repo.split('/').next().unwrap_or(repo);
            let pages = closed.get(gh, repo, floor)?;
            if !pages.covers(floor) {
                if require_complete {
                    return Err(pages.failure.take().expect("uncovered read has a cause"));
                }
                let cause = pages
                    .failure
                    .as_ref()
                    .expect("uncovered read has a cause")
                    .to_string();
                for (landing, _) in &unrecorded {
                    if !pages.covers(landing.floor) {
                        out.unread
                            .entry(landing.item.to_owned())
                            .or_insert_with(|| cause.clone());
                    }
                }
                out.failures.push(cause);
            }
            for (landing, key) in &unrecorded {
                for pull in &pages.pulls {
                    if landing.floor.is_none_or(|floor| pull.at >= floor)
                        && pull.owns(key, owner, None)
                    {
                        out.add(landing.item, repo, pull.pull.number);
                    }
                }
            }
        }
    }
    let mut recorded: BTreeMap<&str, Vec<(&Landing<'_>, u64)>> = BTreeMap::new();
    for landing in items {
        if let Some((repo, pr)) = &landing.recorded {
            recorded.entry(repo).or_default().push((landing, *pr));
        }
    }
    for (repo, candidates) in recorded {
        // Exact numbers do not need the history down to a floor. Use any
        // shared prefix, or seed one page before falling back by number.
        let pages = closed.read_until(gh, repo, |pages| pages.pages > 0)?;
        let owner = repo.split('/').next().unwrap_or(repo);
        for (landing, pr) in candidates {
            match pages.lookup(pr) {
                ListedPull::Merged(found) => {
                    if landing.floor.is_none_or(|floor| found.at >= floor)
                        && owned_head(&found.pull, owner)
                    {
                        out.add(landing.item, repo, pr);
                    }
                    continue;
                }
                ListedPull::Unmerged => continue,
                ListedPull::Unread => {}
            }
            match pull_by_number(gh, repo, pr) {
                Ok(pull) => {
                    if merged_at(&pull, landing.floor).is_some()
                        && lane_own(&pull, landing.item, owner, Some(pr))
                    {
                        out.add(landing.item, repo, pull.number);
                    }
                }
                Err(error) => {
                    if require_complete || sign_in_cause(&error).is_some() {
                        return Err(error);
                    }
                    let cause = error.to_string();
                    out.unread
                        .entry(landing.item.to_owned())
                        .or_insert_with(|| cause.clone());
                    out.failures.push(cause);
                }
            }
        }
    }
    Ok(out)
}

/// The repositories the lane inventories, the report's pull-request read
/// and the security-alert pass read:
/// the caller's, the lanes' and the connected ones, lowercased, in that
/// order, once each.
pub(super) fn repositories(repos: &[String], lanes: &[Lane], settings: &Settings) -> Vec<String> {
    let named = repos
        .iter()
        .map(String::as_str)
        .chain(lanes.iter().filter_map(|l| l.repo.as_deref()));
    let mut out = settings.reads.watched(named);
    out.retain(|repo| repo.contains('/'));
    out
}

/// The repositories the audits read: the `--repo` names, then the
/// connected ones, lowercased, once each; the first `--repo` is the first
/// repository, whose issues the outside check reads and whose reducer line
/// the pass opens with.
pub(super) fn audit_repositories(repos: &[String], settings: &Settings) -> Vec<String> {
    settings.reads.watched(repos.iter().map(String::as_str))
}

/// The reducer's repositories: the first `--repo` and every connected
/// repository, once each.
pub(super) fn reducer_repositories(repos: &[String], settings: &Settings) -> Vec<String> {
    settings
        .reads
        .watched(repos.iter().take(1).map(String::as_str))
}

// --- the duty ----------------------------------------------------------------------------

/// What the duty runs with, fixed at registration.
pub struct Context {
    /// The fleet state file.
    pub fleet: PathBuf,
    pub settings: Settings,
    pub locking: Locking,
    pub env: Env,
    /// The merged inventory's floor (`--since`) as an epoch second and
    /// its original ISO form.
    pub since: Option<u64>,
    pub since_iso: Option<String>,
    /// The `--repo` names.
    pub repos: Vec<String>,
    /// The `gh` program; `gh` on `PATH` in production.
    pub gh: PathBuf,
    /// The reducer the pass runs per repository (`OVERSEE_WATCH_PR_WATCH`).
    pub pr_watch: PathBuf,
    /// The slot shared with the tracker duty: the tracker's verdicts are
    /// read from it, this duty's inventory written to it.
    pub shared: Shared,
}

/// The duty's body: the pass count is this run's, so a repository's
/// standing attention on the first
/// pass of a run with no row is its baseline, never an event.
pub fn body<'a>(ctx: Context) -> Body<'a> {
    let mut passes: u32 = 0;
    Box::new(move |tick: &Tick| {
        passes += 1;
        run(&ctx, passes, tick)
    })
}

/// Register the duty on `runner` for the fleet at `path`:
/// `--since` is one UTC stamp (`since-invalid`), `repos` the
/// `--repo` names, `shared` the tracker duty's slot.
pub fn register(
    runner: &mut crate::watch::Runner<'_>,
    path: &Path,
    settings: &Settings,
    since: Option<String>,
    repos: Vec<String>,
    shared: Shared,
    store: (Locking, &Env),
) -> Result<()> {
    let since_epoch = match since.as_deref() {
        None => None,
        Some(stamp) => Some(
            clock::epoch_secs(stamp)
                .ok_or_else(|| refused("since-invalid", &[("value", stamp)]))?,
        ),
    };
    runner.register(
        crate::schedule::Duty::GitHub,
        body(Context {
            fleet: path.to_path_buf(),
            settings: settings.clone(),
            locking: store.0,
            env: store.1.clone(),
            since: since_epoch,
            since_iso: since,
            repos,
            gh: PathBuf::from("gh"),
            pr_watch: settings.reads.pr_watch_cli.clone(),
            shared,
        }),
    );
    Ok(())
}

/// The lanes and alert verdicts from one fleet snapshot.
#[allow(
    clippy::disallowed_methods,
    reason = "one fleet snapshot supplies the GitHub inventories and alert verdicts. A lane's pending pull request is written through the guarded store transition"
)]
fn load_fleet(path: &Path) -> Result<(Vec<Lane>, Vec<Value>)> {
    let snapshot = state::load(path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing {
            path: path.to_path_buf(),
        })
    })?;
    let fleet = snapshot.into_fleet_matching(path, |_| false)?;
    Ok((fleet.lanes, fleet.alert_verdicts))
}

/// The pass: the reads, under a sign-in this pass may renew once. A sign-in
/// that could not be renewed is the owner's turn ([`sign_in_turn`]) and the
/// pass's failure; a pass whose reads answered clears the turn.
fn run(ctx: &Context, passes: u32, tick: &Tick) -> Result<Produced> {
    if let Some(inventory) = &mut ctx.shared.lock().unwrap_or_else(|p| p.into_inner()).github {
        inventory.released_parks.clear();
    }
    retry_renewal();
    match pass_reads(ctx, passes, tick) {
        Ok(mut produced) => {
            if tick.baseline.get(SIGN_IN_ROW, SIGN_IN_KEY).is_some() {
                produced.changes.push(Change::Clear {
                    kind: SIGN_IN_ROW.to_owned(),
                    identity: SIGN_IN_KEY.to_owned(),
                });
            }
            Ok(produced)
        }
        Err(e) => match sign_in_cause(&e) {
            Some(cause) => Ok(sign_in_turn(ctx, tick.baseline, &cause, &e.to_string())),
            None => Err(e),
        },
    }
}

/// The cause word of a `github-auth-failed` refusal.
fn sign_in_cause(e: &Error) -> Option<String> {
    let Error::Runtime(agent_runtime::Error::Refused {
        key: "github-auth-failed",
        fields,
    }) = e
    else {
        return None;
    };
    fields
        .iter()
        .find(|(name, _)| name == "cause")
        .map(|(_, value)| value.clone())
}

/// The owner's turn for a sign-in that cannot be renewed, as the owner
/// alert runs it: the line and the told row on the pass that reads it, the
/// owner's notice on the next, nothing while it stands. The cause stays
/// the pass's failure under the runner's one rule.
fn sign_in_turn(ctx: &Context, baseline: &Baseline, cause: &str, words: &str) -> Produced {
    let mut produced = Produced {
        failed: Some(words.to_owned()),
        ..Produced::default()
    };
    let prior = baseline.get(SIGN_IN_ROW, SIGN_IN_KEY).unwrap_or("");
    match Word::of_row(prior, SIGN_IN_STATE) {
        Some(Word::Alerted) => {}
        Some(Word::Told) => {
            match owner_alert::send(&ctx.settings, SIGN_IN_ALERT_FILE, &sign_in_text(words)) {
                Ok(()) => produced.changes.push(Change::Set {
                    kind: SIGN_IN_ROW.to_owned(),
                    identity: SIGN_IN_KEY.to_owned(),
                    value: Word::Alerted.row(SIGN_IN_STATE),
                }),
                Err(cause) => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "github-auth-notice-failed channel=owner cause={cause}"
                    );
                }
            }
        }
        None => {
            produced.events.push(Event::GitHubAuthFailed {
                cause: cause.to_owned(),
            });
            produced.changes.push(Change::Set {
                kind: SIGN_IN_ROW.to_owned(),
                identity: SIGN_IN_KEY.to_owned(),
                value: Word::Told.row(SIGN_IN_STATE),
            });
        }
    }
    produced
}

fn sign_in_text(words: &str) -> String {
    format!(
        "github-auth-failed: the orch watch cannot sign in to GitHub and the github skill's credential ladder selected no working credential, so every GitHub read of the fleet fails until one works: {words}. Sign gh in again, or renew the token the ladder reads (the caller's GH_TOKEN, the keyring, the project's GH_BOT_TOKEN); the watch runs the ladder again on its next GitHub pass.\n"
    )
}

fn pass_reads(ctx: &Context, passes: u32, tick: &Tick) -> Result<Produced> {
    let (lanes, verdicts) = load_fleet(&ctx.fleet)?;
    let (terminal, verifying) = {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        let verifying = latest
            .tracker
            .as_ref()
            .map(|t| t.verifying.clone())
            .unwrap_or_default();
        (latest.terminal.clone(), verifying)
    };
    let gh = handle(&ctx.gh);
    let inputs = Inputs {
        repos: &ctx.repos,
        settings: &ctx.settings,
        lanes: &lanes,
        terminal: &terminal,
        verifying: &verifying,
        since: ctx.since,
        now: tick.wall,
    };
    let mut read = read(&gh, &inputs, tick.baseline, ctx)?;
    let audits = audit_repositories(&ctx.repos, &ctx.settings);
    let pr_watch::Reduction {
        context,
        resume_prs,
    } = pr_watch::pass(
        &gh,
        &ctx.pr_watch,
        &reducer_repositories(&ctx.repos, &ctx.settings),
        passes == 1,
        tick.baseline,
        &mut read.produced,
    )?;
    read.inventory.pr_watch = context;
    if !resume_prs.is_empty() {
        for entry in merge_items(&lanes) {
            if entry
                .parked_key
                .is_some_and(|key| resume_prs.contains(&key))
            {
                read.inventory.release_park(entry.lane);
            }
        }
    }
    outside::pass(
        &gh,
        &ctx.settings,
        &audits,
        tick.baseline,
        &mut read.open,
        &mut read.produced,
    )?;
    // The alert pass reads every repository the inventories read, each
    // lane's own included, so a watch started with no `--repo` still reads
    // the alerts of the repositories its lanes work in.
    read.inventory.bot_fix = security::pass(
        &gh,
        &ctx.settings,
        &repositories(&ctx.repos, &lanes, &ctx.settings),
        &verdicts,
        tick.baseline,
        &mut read.produced,
    )?;
    issue_items(
        &gh,
        &audits,
        &mut read.inventory,
        &mut read.closed,
        (tick.baseline, &mut read.produced),
    )?;
    read.inventory.tracker_pass = tick
        .baseline
        .passes
        .get(&crate::schedule::Duty::Tracker)
        .copied();
    ctx.shared.lock().unwrap_or_else(|p| p.into_inner()).github = Some(read.inventory);
    Ok(read.produced)
}

/// The lane inventories: the merged index, the refresh incident, the
/// main-branch incident and its budget scan.
fn read(gh: &Gh, inputs: &Inputs, baseline: &Baseline, ctx: &Context) -> Result<Read> {
    let mut read = Read::default();
    let repos = repositories(inputs.repos, inputs.lanes, inputs.settings);
    merged(gh, inputs, &repos, baseline, &mut read, ctx)?;
    let (produced, inventory) = (&mut read.produced, &mut read.inventory);
    refresh(gh, inputs, &repos, baseline, produced, inventory)?;
    let budget_absent = main_push(gh, inputs, &repos, baseline, produced, inventory)?;
    budget(gh, &repos, &budget_absent, baseline, produced)?;
    Ok(read)
}

/// The end of every GitHub-tracked parked or stopped lane item, one read
/// per item: a closed issue whose reason is
/// `completed` ended completed, closed otherwise canceled, open is open.
/// The tracker duty's read: the item's tracker is GitHub. Each item's read
/// stands or falls alone: a refused read is that item's `Err`, the
/// other items' verdicts are read.
pub(super) fn terminal_github(gh: &Gh, lanes: &[Lane]) -> BTreeMap<String, Result<TerminalState>> {
    let mut out = BTreeMap::new();
    for lane in lanes
        .iter()
        .filter(|l| matches!(l.status, LaneStatus::Parked | LaneStatus::Stopped))
        .filter(|l| l.tracker.as_deref() == Some("github"))
    {
        out.entry(lane.item.clone())
            .or_insert_with(|| terminal_of(gh, lane));
    }
    out
}

pub(super) fn terminal_of(gh: &Gh, lane: &Lane) -> Result<TerminalState> {
    let (Some(number), Some(repo)) = (lane.item.strip_prefix("issue-"), lane.repo.as_deref())
    else {
        return Err(refused("tracker-item-unread", &[("item", &lane.item)]));
    };
    let path = format!("repos/{}/issues/{number}", repo.to_ascii_lowercase());
    let Some(issue) = gh.object::<Issue>("terminal", &path)? else {
        return Err(refused("tracker-item-unread", &[("item", &lane.item)]));
    };
    match issue.state.as_str() {
        "open" => Ok(TerminalState::Open),
        "closed" => Ok(match &issue.state_reason {
            Nullable::Present(reason) if reason == "completed" => TerminalState::Completed,
            Nullable::Present(_) | Nullable::Absent | Nullable::Null => TerminalState::Canceled,
        }),
        other => Err(refused(
            "github-response-invalid",
            &[("read", "terminal"), ("field", "state"), ("value", other)],
        )),
    }
}

fn merge_row(value: &str) -> impl Iterator<Item = (&str, Option<u64>)> {
    value
        .split_whitespace()
        .filter(|entry| *entry != MERGE_HISTORY_UNREAD)
        .map(|entry| {
            entry
                .split_once('@')
                .map_or((entry, None), |(key, at)| (key, at.parse().ok()))
        })
}

/// An auth refusal earns a duty stamp for its alert, while keeping the old inventory.
pub(super) fn sign_in_unread(baseline: &Baseline) -> bool {
    baseline.get(SIGN_IN_ROW, SIGN_IN_KEY).is_some()
}

/// Select the repository, PR and epoch from one recent baseline entry for
/// verification. A partial read cannot establish an exact receipt key.
pub(crate) fn recent_close_out_merge(
    row: &str,
    bound: Option<&state::BoxDelivery>,
    began: u64,
    now: u64,
    window: u64,
) -> std::result::Result<Option<(state::BoxDelivery, u64)>, &'static str> {
    if row
        .split_whitespace()
        .any(|word| word == MERGE_HISTORY_UNREAD)
    {
        return Err("merge-history-unread");
    }
    let mut eligible = BTreeMap::<(String, u64), u64>::new();
    for (key, stamp) in merge_row(row) {
        let Some(stamp) = stamp else {
            return Err("merge-time-unread");
        };
        if stamp < began || stamp > now || now - stamp >= window {
            continue;
        }
        let Ok(delivery) = parse_close_out_delivery(key) else {
            return Err("merge-key-unread");
        };
        eligible
            .entry((delivery.repo, delivery.pr))
            .and_modify(|at| *at = (*at).max(stamp))
            .or_insert(stamp);
    }
    if let Some(bound) = bound
        && !eligible.is_empty()
    {
        return eligible
            .get(&(bound.repo.to_ascii_lowercase(), bound.pr))
            .map(|at| Some((bound.clone(), *at)))
            .ok_or("bound-merge-unread");
    }
    if eligible.len() > 1 {
        return Err("merge-key-ambiguous");
    }
    Ok(eligible
        .into_iter()
        .next()
        .map(|((repo, pr), at)| (state::BoxDelivery { repo, pr }, at)))
}

#[derive(Clone, Copy)]
pub(super) struct FinishedDelivery<'a> {
    pub repo: &'a str,
    pub pr: u64,
    pub recover_close_out: bool,
}

pub(super) enum FinishedMerge<'a> {
    Eligible(FinishedDelivery<'a>),
    Undated,
    None,
}

struct MergeWindow {
    floor: Option<u64>,
    recovery: Option<Range<u64>>,
}

/// A full close cannot distinguish a fresh legacy launch from Recovery.
/// Only a recorded phase and session can identify a pre-session delivery.
fn lane_merge_window(lane: &Lane) -> Result<MergeWindow> {
    let unread = || refused("merge-launch-unread", &[("item", &lane.item)]);
    let parse = |stamp| clock::epoch_secs(stamp).ok_or_else(unread);
    let phase = lane
        .extra
        .get(state::PHASE_SINCE)
        .map(|stamp| parse(stamp.as_str().ok_or_else(unread)?))
        .transpose()?;
    let session = lane
        .session_since
        .as_deref()
        .or(lane.launched_at.as_deref())
        .map(parse)
        .transpose()?;
    let recovery = phase
        .zip(session)
        .filter(|_| lane.session_since.is_some())
        .map(|(phase, session)| phase..session);
    let floor = recovery
        .as_ref()
        .map(|window| window.start)
        .or(session)
        .or(phase);
    Ok(MergeWindow { floor, recovery })
}

/// A lane can see a baseline written before its launch. An undated or
/// incomplete row can qualify once the GitHub duty refreshes it. The latest
/// eligible hosted merge is the delivery even when GitHub returns it out
/// of order.
pub(super) fn finished_merge<'a>(baseline: &'a Baseline, lane: &Lane) -> FinishedMerge<'a> {
    let Some(row) = baseline.get(MERGED_ROW, &lane.item) else {
        return FinishedMerge::None;
    };
    if row
        .split_whitespace()
        .any(|word| word == MERGE_HISTORY_UNREAD)
    {
        return FinishedMerge::Undated;
    }
    let hosted = super::hosted::host_of(lane) != "local";
    let Ok(MergeWindow { floor, recovery }) = lane_merge_window(lane) else {
        return FinishedMerge::None;
    };
    let bound_recovery = recovery
        .as_ref()
        .filter(|window| !window.is_empty())
        .and_then(|window| recovery_recorded(lane, Some(PhaseWindow::Phase(window.start))));
    let mut undated = false;
    let latest = merge_row(row)
        .filter_map(|(key, at)| {
            let (repo, pr) = key.rsplit_once('#')?;
            let pr = pr.parse().ok()?;
            if let Some(floor) = floor {
                let Some(at) = at else {
                    undated = true;
                    return None;
                };
                if at < floor {
                    return None;
                }
            }
            let recover_close_out = at
                .zip(recovery.as_ref())
                .is_some_and(|(at, window)| window.contains(&at));
            if recover_close_out
                && !recovery_delivery_matches(lane, bound_recovery.as_ref(), repo, pr)
            {
                return None;
            }
            Some((
                FinishedDelivery {
                    repo,
                    pr,
                    recover_close_out,
                },
                at,
            ))
        })
        .max_by_key(|(delivery, at)| {
            (!delivery.recover_close_out, if hosted { *at } else { None })
        });
    match latest {
        Some((delivery, _)) => FinishedMerge::Eligible(delivery),
        None if undated => FinishedMerge::Undated,
        None => FinishedMerge::None,
    }
}

#[derive(Default)]
struct OwnMerges {
    hits: Vec<(u64, String, u64)>,
    exact: Option<Completion>,
    pending: Option<Pull>,
    replacement: bool,
    competing: bool,
    unread: BTreeSet<String>,
}

impl OwnMerges {
    fn hit(&mut self, item: &str, repo: &str, pull: &Pull, at: u64, query: MergeQuery<'_>) {
        if query.exact.is_some_and(|(wanted_repo, wanted_pr)| {
            wanted_pr == pull.number && wanted_repo.eq_ignore_ascii_case(repo)
        }) {
            self.exact = Some(Completion {
                item: item.to_owned(),
                repo: repo.to_owned(),
                number: pull.number,
                at,
                title: pull.title.clone(),
            });
        }
        self.hits.push((pull.number, repo.to_owned(), at));
    }
}

#[derive(Clone, Copy, Default)]
struct MergeQuery<'a> {
    since: Option<u64>,
    before: Option<u64>,
    exact: Option<(&'a str, u64)>,
}

fn merge_read_failure(
    result: &mut OwnMerges,
    produced: Option<&mut Produced>,
    repo: &str,
    cause: &Error,
) -> Result<()> {
    if let Some(produced) = produced {
        note_merge_failure(produced, cause);
        result.unread.insert(repo.to_owned());
        return Ok(());
    }
    // The cache keeps the original refusal for later consumers of this pass.
    Err(match cause {
        Error::Runtime(agent_runtime::Error::Refused { key, fields }) => {
            agent_runtime::Error::Refused {
                key,
                fields: fields.clone(),
            }
            .into()
        }
        other => Error::Artifact {
            key: other.key(),
            cause: other.to_string(),
        },
    })
}

/// A dependency keeps the lookup in the lane's repository. Once its own
/// pull request is known, only an unmerged close releases that binding.
fn dependency_merges(
    gh: &Gh,
    entry: &MergeItem<'_>,
    repo: &str,
    pr: Option<u64>,
    query: MergeQuery<'_>,
    mut reads: MergeReads<'_>,
) -> Result<OwnMerges> {
    let owner = repo.split('/').next().unwrap_or(repo);
    let parked_terminal = entry.parked && reads.terminal();
    if let Some(pr) = pr {
        let pull = reads.numbered(gh, repo, pr)?;
        let replaceable = (matches!(entry.lane.status, LaneStatus::Running | LaneStatus::Stopped)
            || parked_terminal)
            && pull.as_ref().is_none_or(|pull| {
                pull.state == "closed" && matches!(pull.merged_at, Nullable::Null)
            });
        if !replaceable {
            let mut result = OwnMerges::default();
            if let Some(pull) = &pull
                && let Some(at) = merged_at(pull, query.since)
                && query.before.is_none_or(|before| at < before)
                && lane_own(pull, &entry.item, owner, Some(pr))
            {
                result.hit(&entry.item, repo, pull, at, query);
            }
            return Ok(result);
        }
    }

    let running = entry.lane.status == LaneStatus::Running;
    let floor = match (entry.resumed_at, parked_terminal) {
        (_, true) => query.since,
        (Some(resumed_at), false) => query.since.max(Some(resumed_at)),
        (None, false) => return Ok(OwnMerges::default()),
    };
    // Reaching the branch with a recorded number means its unmerged close
    // released the binding. Judge its replacement even after keep-sandbox.
    let choose_replacement = running || pr.is_some() || parked_terminal;
    let mut result = OwnMerges {
        replacement: pr.is_some(),
        ..OwnMerges::default()
    };
    let mut open_candidates = Vec::new();
    let mut landed = Vec::new();
    let mut seen = BTreeSet::new();
    let mut consider = |result: &mut OwnMerges, pull: &Pull, at: Option<u64>| {
        if Some(pull.number) == pr
            || entry
                .until
                .as_ref()
                .is_some_and(|(until_repo, until)| until_repo == repo && *until == pull.number)
            || !pull.head.branch.eq_ignore_ascii_case(&entry.item)
            || !matches!(&pull.head.repo, Nullable::Present(head) if head.full_name.eq_ignore_ascii_case(repo))
            || !owned_head(pull, owner)
            || !seen.insert(pull.number)
        {
            return;
        }
        if pull.state == "open" && choose_replacement {
            open_candidates.push(pull.clone());
        } else if let Some(at) = at.filter(|&at| {
            floor.is_none_or(|floor| at >= floor) && query.before.is_none_or(|before| at < before)
        }) {
            result.hit(&entry.item, repo, pull, at, query);
            if choose_replacement {
                landed.push(pull.clone());
            }
        }
    };
    match reads {
        MergeReads::Indexed {
            closed,
            open,
            produced,
        } => {
            if choose_replacement {
                match open.get(gh, repo)? {
                    Ok(pulls) => {
                        for pull in pulls {
                            consider(&mut result, pull, None);
                        }
                    }
                    Err(cause) => {
                        merge_read_failure(&mut result, produced, repo, cause)?;
                        return Ok(result);
                    }
                }
            }
            let pages = closed.get(gh, repo, floor)?;
            if !pages.covers(floor) {
                merge_read_failure(
                    &mut result,
                    produced,
                    repo,
                    pages.failure.as_ref().expect("uncovered read has a cause"),
                )?;
                // A replacement cannot be chosen from an incomplete candidate list.
                if choose_replacement {
                    return Ok(result);
                }
            }
            for pull in &pages.pulls {
                consider(&mut result, &pull.pull, Some(pull.at));
            }
        }
        MergeReads::TerminalClose(_) => {
            let state = if choose_replacement { "all" } else { "closed" };
            for pull in branch_pulls(gh, repo, &entry.item, state, "merged")? {
                consider(&mut result, &pull, merged_at(&pull, floor));
            }
        }
    }
    // An open candidate can still deliver the lane. A merge can deliver it
    // when it is the only candidate left on the branch after the relaunch.
    let pending = match (open_candidates.len(), landed.len()) {
        (0, 0) => None,
        (0, 1) => landed.pop(),
        (1, _) => {
            result.competing = true;
            result.hits.clear();
            open_candidates.pop()
        }
        _ => {
            result.competing = true;
            result.hits.clear();
            None
        }
    };
    result.pending = pending.filter(|_| running);
    Ok(result)
}

enum MergeReads<'a> {
    Indexed {
        closed: &'a mut ClosedPulls,
        open: &'a mut OpenPulls,
        produced: Option<&'a mut Produced>,
    },
    TerminalClose(Option<&'a str>),
}

impl MergeReads<'_> {
    fn terminal(&self) -> bool {
        matches!(
            self,
            Self::TerminalClose(_) | Self::Indexed { produced: None, .. }
        )
    }

    fn numbered(&mut self, gh: &Gh, repo: &str, pr: u64) -> Result<Option<Pull>> {
        match self {
            Self::Indexed {
                closed,
                open,
                produced: None,
            } => closed.numbered(gh, open, repo, pr),
            _ => pull_by_number(gh, repo, pr).map(Some),
        }
    }
}

/// One lane item's own merged pull requests at or after the floor, per
/// repository, as `(number, repository, merge epoch)`.
fn own_merges(
    gh: &Gh,
    entry: &MergeItem<'_>,
    repos: &[String],
    query: MergeQuery<'_>,
    mut reads: MergeReads<'_>,
) -> Result<OwnMerges> {
    if let Some((repo, pr)) = &entry.own {
        return if repos.contains(repo) {
            dependency_merges(gh, entry, repo, *pr, query, reads)
        } else {
            Ok(OwnMerges::default())
        };
    }
    let mut found = OwnMerges::default();
    let key = entry.item.to_ascii_lowercase();
    for repo in repos {
        let owner = repo.split('/').next().unwrap_or(repo);
        let recorded_pr = entry
            .parked_key
            .as_deref()
            .and_then(|k| k.strip_prefix(&format!("{repo}#")))
            .and_then(|n| n.parse::<u64>().ok());
        match &mut reads {
            MergeReads::Indexed {
                closed, produced, ..
            } => {
                let pages = closed.get(gh, repo, query.since)?;
                if !pages.covers(query.since) {
                    merge_read_failure(
                        &mut found,
                        produced.as_deref_mut(),
                        repo,
                        pages.failure.as_ref().expect("uncovered read has a cause"),
                    )?;
                }
                let (mut heads, mentions): (Vec<_>, Vec<_>) = pages
                    .pulls
                    .iter()
                    .filter(|pull| {
                        query.since.is_none_or(|floor| pull.at >= floor)
                            && query.before.is_none_or(|before| pull.at < before)
                            && pull.owns(&key, owner, recorded_pr)
                    })
                    .partition(|pull| pull.pull.head.branch.eq_ignore_ascii_case(&key));
                // The old head listing used creation-descending order. Local
                // delivery uses the last match in that order.
                heads.sort_by_key(|pull| std::cmp::Reverse((pull.created_at, pull.pull.number)));
                for pull in heads.into_iter().chain(mentions) {
                    found.hit(&entry.item, repo, &pull.pull, pull.at, query);
                }
            }
            MergeReads::TerminalClose(since_iso) => {
                let mut seen = BTreeSet::new();
                for pull in own_pulls(gh, repo, &entry.item, *since_iso)? {
                    if lane_own(&pull, &entry.item, owner, recorded_pr)
                        && let Some(at) = merged_at(&pull, query.since)
                        && query.before.is_none_or(|before| at < before)
                        && seen.insert(pull.number)
                    {
                        found.hit(&entry.item, repo, &pull, at, query);
                    }
                }
            }
        }
    }
    Ok(found)
}

/// GitHub reads for an already scoped terminal merge lookup.
pub(crate) enum TerminalMergeSource<'a> {
    Live,
    Indexed {
        closed: &'a mut ClosedPulls,
        open: &'a mut OpenPulls,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum TerminalReplacement {
    #[default]
    None,
    Released,
    Unresolved,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TerminalMergeEvidence {
    /// Repository, PR number, merge epoch, in the source's selection order.
    pub(crate) rows: Vec<(String, u64, u64)>,
    pub(crate) replacement: TerminalReplacement,
    /// The exact eligible hit, including its title from the same GitHub read.
    pub(crate) exact: Option<Completion>,
}

impl TerminalMergeEvidence {
    fn from_merges(found: OwnMerges, exact: Option<(&str, u64)>) -> Self {
        Self {
            rows: found
                .hits
                .into_iter()
                .filter(|(pr, repo, _)| {
                    exact.is_none_or(|(wanted_repo, wanted_pr)| {
                        wanted_pr == *pr && wanted_repo.eq_ignore_ascii_case(repo)
                    })
                })
                .map(|(pr, repo, at)| (repo, pr, at))
                .collect(),
            exact: found.exact,
            replacement: if found.competing {
                TerminalReplacement::Unresolved
            } else if found.replacement {
                TerminalReplacement::Released
            } else {
                TerminalReplacement::None
            },
        }
    }
}

/// Read a lane's terminal merge evidence inside `[since, before)` using
/// only the caller's repositories. An exact key narrows the result after
/// the dependency replacement rule has judged its competing candidates.
pub(crate) fn terminal_merge_evidence(
    gh: &Gh,
    lane: &Lane,
    repos: &[String],
    since: Option<u64>,
    before: Option<u64>,
    exact: Option<(&str, u64)>,
    source: TerminalMergeSource<'_>,
) -> Result<TerminalMergeEvidence> {
    let Some(mut entry) = merge_items(std::slice::from_ref(lane)).pop() else {
        return Ok(TerminalMergeEvidence::default());
    };
    if entry.own.is_none() {
        entry.own = terminal_wait(lane).and_then(|wait| {
            let pr = wait["pr"].as_u64()?;
            let repo = wait["repo"].as_str().or(lane.repo.as_deref())?;
            Some((repo.to_ascii_lowercase(), Some(pr)))
        });
    }
    let since = if lane.status == LaneStatus::Running {
        since.max(entry.resumed_at)
    } else {
        since
    };
    let since_iso = since.map(clock::iso_utc);
    let query = MergeQuery {
        since,
        before,
        exact,
    };
    let mut reads = match source {
        TerminalMergeSource::Live => MergeReads::TerminalClose(since_iso.as_deref()),
        TerminalMergeSource::Indexed { closed, open } => MergeReads::Indexed {
            closed,
            open,
            produced: None,
        },
    };
    if let Some((repo, pr)) = exact {
        let Some(repo) = repos.iter().find(|scope| scope.eq_ignore_ascii_case(repo)) else {
            return Ok(TerminalMergeEvidence::default());
        };
        match &entry.own {
            Some((own_repo, _)) if !own_repo.eq_ignore_ascii_case(repo) => {
                return Ok(TerminalMergeEvidence::default());
            }
            None => {
                let owner = repo.split('/').next().unwrap_or(repo);
                let mut result = OwnMerges::default();
                if let Some(pull) = reads.numbered(gh, repo, pr)?
                    && pull.number == pr
                    && lane_own(&pull, &entry.item, owner, Some(pr))
                    && let Some(at) = merged_at(&pull, since)
                    && before.is_none_or(|before| at < before)
                {
                    result.hit(&entry.item, repo, &pull, at, query);
                }
                return Ok(TerminalMergeEvidence::from_merges(result, exact));
            }
            Some(_) => {}
        }
    }
    Ok(TerminalMergeEvidence::from_merges(
        own_merges(gh, &entry, repos, query, reads)?,
        exact,
    ))
}

pub(crate) fn terminal_wait(lane: &Lane) -> Option<&Value> {
    let parked = (lane.status == LaneStatus::Parked)
        .then(|| lane.extra.get("parked"))
        .flatten();
    parked.or_else(|| lane.extra.get("pending_pr"))
}

/// The merged index: for every
/// lane item and repository, the item's own merged pull requests at or
/// after the floor, by head branch and by mention; a key not in the
/// item's row is a `merged` line, the row then holds every key and merge epoch; a parked
/// item's dependency is read by number and its state change is the
/// parked-merged or parked-closed line. The parked-merged line repeats
/// on every pass while the lane stays parked, since the overseer may be
/// unable to act on it until a tracker hold clears. A fleet with a
/// Linear team defers it while the tracker's verdict is unknown.
fn merged(
    gh: &Gh,
    inputs: &Inputs,
    repos: &[String],
    baseline: &Baseline,
    read: &mut Read,
    ctx: &Context,
) -> Result<()> {
    let Read {
        produced,
        inventory,
        closed,
        open,
    } = read;
    let items = merge_items(inputs.lanes);
    let parked_merged = |entry: &MergeItem,
                         key: &str,
                         produced: &mut Produced,
                         inventory: &mut Inventory|
     -> bool {
        let allow_unread = entry.parked && inputs.settings.linear_team.is_none();
        // A park can advance from the GitHub read when the fleet publishes
        // no tracker verdict. An explicit terminal verdict owns the close.
        match (inputs.terminal.get(&entry.item), allow_unread) {
            (None, false) => false,
            (Some(TerminalState::Completed | TerminalState::Canceled), _) => true,
            (Some(TerminalState::Open), _) | (None, true) => {
                inventory.release_park(entry.lane);
                let (repo, pr) = key.rsplit_once('#').unwrap_or((key, ""));
                produced.events.push(Event::ParkedMerged {
                    item: entry.item.clone(),
                    pr: pr.to_owned(),
                    repo: repo.to_owned(),
                });
                true
            }
        }
    };
    let mut parked_items = BTreeSet::new();
    for entry in &items {
        // A close or a relaunch ends the park and with it the report.
        let repeat_parked = entry.parked;
        let mut deferred = false;
        if let Some((repo, until)) = &entry.until {
            parked_items.insert(entry.item.clone());
            let path = format!("repos/{repo}/pulls/{until}");
            let Some(pull) = gh.object::<Pull>("parked-until", &path)? else {
                return Err(refused(
                    "github-read-failed",
                    &[("read", "parked-until"), ("path", &path)],
                ));
            };
            let state = match (pull.state.as_str(), &pull.merged_at) {
                ("open", _) => "OPEN",
                ("closed", Nullable::Present(_)) => "MERGED",
                ("closed", Nullable::Absent | Nullable::Null) => "CLOSED",
                (other, _) => {
                    return Err(refused(
                        "github-response-invalid",
                        &[
                            ("read", "parked-until"),
                            ("field", "state"),
                            ("value", other),
                        ],
                    ));
                }
            };
            if state == "CLOSED" {
                inventory.release_park(entry.lane);
            }
            let target = format!("{repo}#{until}");
            let key = format!("{target} {state}");
            if baseline.get(PARKED_UNTIL_ROW, &entry.item) != Some(key.as_str())
                || (repeat_parked && state == "MERGED")
            {
                match state {
                    "MERGED" => {
                        deferred = !parked_merged(entry, &target, produced, inventory);
                    }
                    "CLOSED" => produced.events.push(Event::ParkedClosed {
                        item: entry.item.clone(),
                        pr: until.to_string(),
                        repo: repo.clone(),
                    }),
                    _ => {}
                }
            }
            if !deferred {
                produced.changes.push(Change::Set {
                    kind: PARKED_UNTIL_ROW.to_owned(),
                    identity: entry.item.clone(),
                    value: key,
                });
            }
        }
        let floor = match lane_merge_window(entry.lane) {
            Ok(window) => window.floor,
            Err(cause) => {
                note_merge_failure(produced, &cause);
                inventory.merge_unread.insert(entry.item.clone());
                continue;
            }
        };
        let reads = MergeReads::Indexed {
            closed,
            open,
            produced: Some(produced),
        };
        let OwnMerges {
            hits,
            pending,
            unread,
            ..
        } = own_merges(
            gh,
            entry,
            repos,
            MergeQuery {
                since: inputs.since.max(floor),
                ..MergeQuery::default()
            },
            reads,
        )?;
        if let Some(pull) = pending {
            let saved = store::run_write(
                &ctx.fleet,
                ctx.locking,
                &ctx.settings.store,
                &ctx.env,
                &StoreWrite::LanePendingPr(Box::new(LanePendingPr {
                    observed: entry.lane.clone(),
                    pr: pull.number,
                    head: pull.head.sha,
                })),
            )?;
            if saved["recorded"] == false {
                continue;
            }
        }
        let prior = baseline.get(MERGED_ROW, &entry.item).unwrap_or_default();
        let mut keys = Vec::new();
        let mut dated = Vec::new();
        for (number, repo, at) in &hits {
            let key = format!("{repo}#{number}");
            if !merge_row(prior).any(|(known, _)| known == key) {
                produced.events.push(Event::Merged {
                    line: format!("{number} {} {repo}", entry.item.to_ascii_lowercase()),
                });
            }
            dated.push(format!("{key}@{at}"));
            keys.push(key);
        }
        if entry.until.is_none()
            && let Some(parked_key) = entry.parked_key.as_deref()
            && keys.iter().any(|key| key == parked_key)
            && (repeat_parked || !merge_row(prior).any(|(known, _)| known == parked_key))
        {
            parked_merged(entry, parked_key, produced, inventory);
        }
        // A failed prefix cannot clear earlier proof from that repository.
        for (key, at) in merge_row(prior) {
            if key
                .rsplit_once('#')
                .is_some_and(|(repo, _)| unread.contains(repo))
                && floor.is_none_or(|floor| at.is_none_or(|at| at >= floor))
                && !keys.iter().any(|known| known == key)
            {
                dated.push(at.map_or_else(|| key.to_owned(), |at| format!("{key}@{at}")));
            }
        }
        if !unread.is_empty() {
            dated.push(MERGE_HISTORY_UNREAD.to_owned());
            inventory.merge_unread.insert(entry.item.clone());
        }
        if !keys.is_empty() {
            inventory.merged.insert(entry.item.clone(), keys);
        }
        produced.changes.push(if dated.is_empty() {
            Change::Clear {
                kind: MERGED_ROW.to_owned(),
                identity: entry.item.clone(),
            }
        } else {
            Change::Set {
                kind: MERGED_ROW.to_owned(),
                identity: entry.item.clone(),
                value: dated.join(" "),
            }
        });
    }
    // A Verifying item no live lane carries as its own has its landing in the
    // index the verification pass reads, with no line and no row: no lane
    // waits on it. An item joined to a lane lands with that lane's pull
    // request, which its record names.
    let carried: BTreeSet<&str> = items.iter().map(|e| e.item.as_str()).collect();
    let uncarried: Vec<Landing> = inputs
        .verifying
        .iter()
        .filter(|v| !carried.contains(v.id.as_str()))
        .map(|v| Landing {
            item: &v.id,
            floor: super::tracker::stamp_epoch(&v.created_at),
            recorded: inputs
                .lanes
                .iter()
                .rfind(|l| l.carries(&v.id))
                .and_then(recorded),
        })
        .collect();
    let landed = indexed_landings(gh, repos, &uncarried, closed, false)?;
    landed.note_failures(produced);
    inventory.merged.extend(landed.hits);
    inventory.merge_unread.extend(landed.unread.into_keys());
    // The rows pruned to the items carried and the refresh row.
    for identity in baseline.identities(MERGED_ROW) {
        if !carried.contains(identity.as_str()) && identity != REFRESH_ITEM {
            produced.changes.push(Change::Clear {
                kind: MERGED_ROW.to_owned(),
                identity,
            });
        }
    }
    for identity in baseline.identities(PARKED_UNTIL_ROW) {
        if !parked_items.contains(&identity) {
            produced.changes.push(Change::Clear {
                kind: PARKED_UNTIL_ROW.to_owned(),
                identity,
            });
        }
    }
    Ok(())
}

/// The text every post-merge box opens with (the linear package's
/// `done_when_parse`).
const POST_MERGE: &str = "Post-merge:";

pub(super) fn has_post_merge_box(body: &str) -> bool {
    body.contains(POST_MERGE)
}

/// Baseline row kind of each GitHub item an outside author wrote, reported
/// once while it stays open ([`issue_items`]).
pub const UNJUDGED_ROW: &str = "verifying-unjudged";

/// The GitHub-tracked items of the repositories the audits read: each open
/// issue the fleet wrote whose body names a post-merge box and whose own
/// merged pull request ([`landings`] of `issue-<n>`, its branch) landed
/// since it was opened. A merge with `Refs` leaves such an issue open (orch
/// `SKILL.md` § Tracker Resolution). The body steers the reads the watch
/// makes under its own credential and the writes it publishes there, so
/// an issue an outside author can rewrite is no item, by the fleet test
/// the outside-contribution pass applies: one its merge left open is
/// reported once, `verifying-unjudged`, for the overseer to read by hand.
/// The body text only narrows the issues the box parser reads: it is in
/// every box, and the parser judges what it opens.
fn issue_items(
    gh: &Gh,
    repos: &[String],
    inventory: &mut Inventory,
    closed: &mut ClosedPulls,
    (baseline, produced): (&Baseline, &mut Produced),
) -> Result<()> {
    let mut verdicts = BTreeMap::new();
    let mut unjudged = BTreeSet::new();
    for repo in repos {
        let path = format!("repos/{repo}/issues?state=open");
        let Some(issues) = gh.list::<IssueText>("verifying-issues", &path)? else {
            return Err(refused(
                "github-read-failed",
                &[
                    ("read", "verifying-issues"),
                    ("path", &path),
                    ("cause", "HTTP 404"),
                ],
            ));
        };
        let mut open: Vec<(String, bool, IssueText)> = Vec::new();
        for issue in issues {
            if issue.pull_request.present().is_some()
                || !matches!(&issue.body, Nullable::Present(body) if has_post_merge_box(body))
            {
                continue;
            }
            let fleet = outside::author_fleet(&issue.user, Some(&issue.author_association))
                || outside::fleet_by_permission(
                    gh,
                    repo,
                    &outside::login_of(&issue.user),
                    &mut verdicts,
                )?;
            open.push((format!("issue-{}", issue.number), fleet, issue));
        }
        let candidates: Vec<Landing> = open
            .iter()
            .map(|(key, _, issue)| Landing {
                item: key,
                floor: super::tracker::stamp_epoch(&issue.created_at),
                recorded: None,
            })
            .collect();
        let mut landed =
            indexed_landings(gh, std::slice::from_ref(repo), &candidates, closed, false)?;
        landed.note_failures(produced);
        for (key, fleet, issue) in open {
            let id = format!("{repo}#{}", issue.number);
            let cause = landed.unread.remove(&key);
            if fleet && cause.is_some() {
                inventory.merge_unread.insert(id.clone());
            }
            let (Some(merged), Nullable::Present(description)) =
                (landed.hits.remove(&key), issue.body)
            else {
                // Keep the standing notice when the history could not settle it.
                if !fleet && cause.is_some() {
                    unjudged.insert(id);
                }
                continue;
            };
            if !fleet {
                if baseline.get(UNJUDGED_ROW, &id).is_none() {
                    produced
                        .events
                        .push(Event::VerifyingUnjudged { id: id.clone() });
                    produced.changes.push(Change::Set {
                        kind: UNJUDGED_ROW.to_owned(),
                        identity: id.clone(),
                        value: "outside".to_owned(),
                    });
                }
                unjudged.insert(id);
                continue;
            }
            inventory.merged.insert(id.clone(), merged);
            inventory.verifying.push(IssueItem {
                repo: repo.clone(),
                number: issue.number,
                item: VerifyingItem {
                    id,
                    created_at: issue.created_at,
                    description,
                    priority: "-".to_owned(),
                    container: false,
                    blocked_by_open: Vec::new(),
                },
            });
        }
    }
    for identity in baseline.identities(UNJUDGED_ROW) {
        if !unjudged.contains(&identity) {
            produced.changes.push(Change::Clear {
                kind: UNJUDGED_ROW.to_owned(),
                identity,
            });
        }
    }
    Ok(())
}

/// The search endpoint read whole: the first page judged against the
/// documented cap and `incomplete_results`, every page's total equal and
/// the items adding up to it, else refused.
fn search(gh: &Gh, path: &str, repo: &str, item: &str) -> Result<Vec<SearchItem>> {
    verify::collection(
        path,
        |page| {
            let Some(reply) = gh.object::<SearchPage>("merged-search", page)? else {
                return Err(refused(
                    "github-read-failed",
                    &[("read", "merged-search"), ("path", path)],
                ));
            };
            if reply.incomplete_results || reply.total_count >= SEARCH_CAP {
                return Err(refused(
                    "github-capped",
                    &[("read", "merged-search"), ("repo", repo), ("item", item)],
                ));
            }
            Ok(reply)
        },
        || {
            refused(
                "github-total-mismatch",
                &[("read", "merged-search"), ("path", path)],
            )
        },
    )
}

/// The closed pull requests of `repo` that may be `item`'s own: those on
/// the item's branch, read to the last page, and those mentioning the key
/// in title or body since the floor, through the search endpoint with its
/// total checked and each hit not already in hand read by number.
fn own_pulls(gh: &Gh, repo: &str, item: &str, since_iso: Option<&str>) -> Result<Vec<Pull>> {
    let mut pulls = branch_pulls(gh, repo, item, "closed", "merged")?;
    let floor = since_iso
        .map(|s| format!(" merged:>={s}"))
        .unwrap_or_default();
    let query = format!("repo:{repo} is:pr is:merged \"{item}\" in:title,body{floor}");
    let search_path = format!("search/issues?q={}", verify::segment(&query));
    let hits = search(gh, &search_path, repo, item)?;
    for hit in hits {
        if hit.pull_request.present().is_none() || pulls.iter().any(|p| p.number == hit.number) {
            continue;
        }
        let path = format!("repos/{repo}/pulls/{}", hit.number);
        let Some(pull) = gh.object::<Pull>("merged", &path)? else {
            return Err(refused(
                "github-read-failed",
                &[("read", "merged"), ("path", &path)],
            ));
        };
        pulls.push(pull);
    }
    Ok(pulls)
}

/// The pull requests on the item's branch through GitHub's [owner-qualified
/// head filter](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests).
fn branch_pulls(
    gh: &Gh,
    repo: &str,
    item: &str,
    state: &str,
    read: &'static str,
) -> Result<Vec<Pull>> {
    let owner = repo.split('/').next().unwrap_or(repo);
    let branch = item.to_ascii_lowercase();
    let path = format!(
        "repos/{repo}/pulls?state={state}&head={}",
        verify::segment(&format!("{owner}:{branch}"))
    );
    gh.list::<Pull>(read, &path)?
        .ok_or_else(|| refused("github-read-failed", &[("read", read), ("path", &path)]))
}

/// A lane item's own pull request merged inside a report's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completion {
    pub item: String,
    pub repo: String,
    pub number: u64,
    pub at: u64,
    pub title: String,
}

/// GitHub issue numbers are scoped to the lane's repository. Linear issue
/// keys can name pull requests across repositories.
fn report_lane_in_repo(lane: &Lane, recorded_pr: Option<&(String, u64)>, repo: &str) -> bool {
    (super::tracker::tracker_of(lane.tracker.as_deref(), &lane.item) != "github"
        && !(lane.tracker.is_none() && lane.item.starts_with("issue-")))
        || lane
            .repo
            .as_deref()
            .filter(|repo| !repo.is_empty())
            .or_else(|| recorded_pr.map(|(repo, _)| repo.as_str()))
            .is_some_and(|lane_repo| lane_repo.eq_ignore_ascii_case(repo))
}

/// The lane items' own pull requests merged at or after `since` and before
/// `until`, oldest first: the closed inventory supplies merges since the
/// floor, judged by the lane-own rule for every item, the lane's recorded pull
/// request ([`recorded`]) counted where its record names this repository.
pub(super) fn report_merges(
    gh: &Gh,
    repos: &[String],
    lanes: &[Lane],
    since: u64,
    until: u64,
    closed: &mut ClosedPulls,
) -> Result<Vec<Completion>> {
    let mut rows = Vec::new();
    for repo in repos {
        let owner = repo.split('/').next().unwrap_or(repo);
        let pages = closed.get(gh, repo, Some(since))?;
        if !pages.covers(Some(since)) {
            return Err(pages.failure.take().expect("uncovered read has a cause"));
        }
        let eligible: Vec<_> = lanes
            .iter()
            .filter_map(|lane| {
                let recorded_pr = recorded(lane);
                if !report_lane_in_repo(lane, recorded_pr.as_ref(), repo) {
                    return None;
                }
                let pr = recorded_pr
                    .filter(|(r, _)| r.eq_ignore_ascii_case(repo))
                    .map(|(_, number)| number);
                Some((&lane.item, lane.item.to_ascii_lowercase(), pr))
            })
            .collect();
        for pull in &pages.pulls {
            let at = pull.at;
            if at < since || at >= until {
                continue;
            }
            for (item, key, pr) in &eligible {
                if pull.owns(key, owner, *pr) {
                    let row = Completion {
                        item: (*item).clone(),
                        repo: repo.clone(),
                        number: pull.pull.number,
                        at,
                        title: pull.pull.title.clone(),
                    };
                    if !rows.contains(&row) {
                        rows.push(row);
                    }
                }
            }
        }
    }
    rows.sort_by_key(|row| row.at);
    Ok(rows)
}

/// Whether `workflow` is absent from `repo`, proved by a complete,
/// successful workflow list alone.
fn workflow_absent(gh: &Gh, repo: &str, workflow: &str) -> Result<bool> {
    let path = format!("repos/{repo}/actions/workflows");
    let Some(workflows) = gh.collection::<WorkflowsPage>("workflows", &path)? else {
        return Err(refused(
            "github-read-failed",
            &[("read", "workflows"), ("path", &path)],
        ));
    };
    let wanted = format!(".github/workflows/{workflow}");
    Ok(!workflows.iter().any(|w| w.path == wanted))
}

/// A run's identity in the refresh row, `[created_at, id, attempt]`,
/// in the order a released watch's row holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RunKey {
    created_at: String,
    id: u64,
    attempt: u64,
}

/// A run's `created_at`, held to GitHub's second-granular UTC form, whose
/// text orders runs as their times do and bounds a push read's search.
fn created_at<'r>(run: &'r WorkflowRun, read: &str) -> Result<&'r str> {
    let valid = run.created_at.len() == 20 && clock::epoch_secs(&run.created_at).is_some();
    if !valid {
        return Err(refused(
            "github-response-invalid",
            &[
                ("read", read),
                ("field", "created_at"),
                ("value", &run.created_at),
            ],
        ));
    }
    Ok(&run.created_at)
}

impl RunKey {
    fn of(run: &WorkflowRun) -> Result<RunKey> {
        Ok(RunKey {
            created_at: created_at(run, "refresh")?.to_owned(),
            id: run.id,
            attempt: run.run_attempt.present().copied().unwrap_or(1),
        })
    }

    fn render(&self) -> String {
        format!("[\"{}\",{},{}]", self.created_at, self.id, self.attempt)
    }

    fn parse(text: &str) -> Option<RunKey> {
        let inner = text.strip_prefix("[\"")?.strip_suffix(']')?;
        let (created_at, rest) = inner.split_once("\",")?;
        let (id, attempt) = rest.split_once(',')?;
        Some(RunKey {
            created_at: created_at.to_owned(),
            id: id.parse().ok()?,
            attempt: attempt.parse().ok()?,
        })
    }
}

/// The refresh row's standing: the recorded run and what was judged of it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    /// Judged with no incident, or no judgement needed yet.
    Clear,
    /// Judged red: the passes since the report and the cause.
    Failing { passes: u32, cause: String },
    /// The record was moved by a stale read and is not yet judged.
    Unjudged,
}

/// The row `<run json>|<standing>`.
fn refresh_row(value: &str) -> Result<(RunKey, Standing)> {
    let invalid = || {
        refused(
            "github-row-invalid",
            &[("row", REFRESH_ROW), ("value", value)],
        )
    };
    let (record, standing) = value.split_once("]|").ok_or_else(invalid)?;
    let key = RunKey::parse(&format!("{record}]")).ok_or_else(invalid)?;
    let standing = match standing {
        "" => Standing::Clear,
        "unjudged" => Standing::Unjudged,
        rest => parse_failing(rest).ok_or_else(invalid)?,
    };
    Ok((key, standing))
}

fn parse_failing(text: &str) -> Option<Standing> {
    let (passes, cause) = text.split_once('|')?;
    Some(Standing::Failing {
        passes: passes.parse().ok()?,
        cause: cause.to_owned(),
    })
}

/// The cause line of a failed run's job logs: the last line of the highest
/// rank among `failed:`, `FAIL check=`, `Error:`, `refresh-error=` and a
/// `kendex-hook-` mention; `unread` with none, or with a log unread.
fn refresh_cause(logs: Option<&[String]>) -> String {
    let mut best = 0;
    let mut cause = String::new();
    for line in logs.unwrap_or_default().iter().flat_map(|log| log.lines()) {
        let text = strip_log_prefix(line);
        let (rank, found) = if text.starts_with("failed: ") {
            (5, text.to_owned())
        } else if text.starts_with("FAIL check=") {
            (4, text.to_owned())
        } else if text.starts_with("Error: ") {
            (3, text.to_owned())
        } else if text.starts_with("refresh-error=") {
            (2, text.to_owned())
        } else if let Some(at) = text.find("kendex-hook-") {
            (1, text[at..].to_owned())
        } else {
            continue;
        };
        if rank >= best {
            best = rank;
            cause = found.replace('\t', " ");
        }
    }
    if cause.is_empty() {
        "unread".to_owned()
    } else {
        cause
    }
}

/// `raw` with no terminal control left: each ECMA-48 control sequence
/// (`ESC [` parameters, intermediates and its final byte), control string
/// (`ESC ]`, `P`, `X`, `^` or `_`, to its BEL or string terminator, never
/// past the line) and other escape dropped whole, so a coloured line reads
/// as its words, then every control character but a line feed and a tab.
/// The last step alone holds the guarantee; the first keeps the words.
fn printable(raw: &str) -> String {
    let parameter = |n: &char| ('\u{20}'..='\u{3f}').contains(n);
    let intermediate = |n: &char| ('\u{20}'..='\u{2f}').contains(n);
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    while chars.next_if(parameter).is_some() {}
                    chars.next_if(|n| ('\u{40}'..='\u{7e}').contains(n));
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    chars.next();
                    while let Some(n) = chars.next_if(|n| *n != '\n') {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                _ => {
                    while chars.next_if(intermediate).is_some() {}
                    chars.next_if(|n| ('\u{30}'..='\u{7e}').contains(n));
                }
            }
        } else if !c.is_control() || c == '\n' || c == '\t' {
            out.push(c);
        }
    }
    out
}

/// A job log line without its leading timestamp, as `gh api` prints the
/// log (`<stamp> <text>`), and without a trailing carriage return.
fn strip_log_prefix(line: &str) -> &str {
    let text = line.split_once(' ').map_or(line, |(_, rest)| rest);
    text.strip_suffix('\r').unwrap_or(text)
}

/// The names of a run's failed jobs and their logs, one text per job, or
/// `None` for the logs where any one could not be read: that log is one
/// unread item of `incident`, named on stderr with its cause, and the
/// pass goes on.
fn failed_job_logs(
    gh: &Gh,
    (incident, workflow): (&str, &str),
    repo: &str,
    run: u64,
    failing: &[&str],
) -> Result<(Vec<String>, Option<Vec<String>>)> {
    let path = format!("repos/{repo}/actions/runs/{run}/jobs");
    let Some(jobs) = gh.collection::<JobsPage>("jobs", &path)? else {
        return Err(refused(
            "github-read-failed",
            &[("read", "jobs"), ("path", &path)],
        ));
    };
    let mut names = BTreeSet::new();
    let mut logs = Some(Vec::new());
    for job in jobs {
        let conclusion = match &job.conclusion {
            Nullable::Present(c) => c.word(),
            Nullable::Absent | Nullable::Null => continue,
        };
        if !failing.contains(&conclusion) {
            continue;
        }
        names.insert(job.name.clone());
        let log_path = format!("repos/{repo}/actions/jobs/{}/logs", job.id);
        match gh.text("job-log", &log_path) {
            Ok(Some(text)) => {
                if let Some(logs) = &mut logs {
                    logs.push(text);
                }
            }
            Ok(None) => {
                let cause = refused(
                    "github-read-failed",
                    &[
                        ("read", "job-log"),
                        ("path", &log_path),
                        ("cause", "http-404"),
                    ],
                );
                unread_note(incident, repo, workflow, "job-log", Some(run), &cause);
                logs = None;
            }
            Err(cause) => {
                unread_note(incident, repo, workflow, "job-log", Some(run), &cause);
                logs = None;
            }
        }
    }
    Ok((names.into_iter().collect(), logs))
}

/// The refresh incident: the two
/// newest completed runs of the refresh workflow; both failed opens or
/// repeats an incident whose cause is read from the failed jobs' logs,
/// repeated every `mark_repeat` passes while it stands; a newest run that
/// is older than the recorded one is stale and judges nothing; a pair
/// that would open an incident is confirmed against the unfiltered
/// recent list first; an absent workflow clears silently.
fn refresh(
    gh: &Gh,
    inputs: &Inputs,
    repos: &[String],
    baseline: &Baseline,
    produced: &mut Produced,
    inventory: &mut Inventory,
) -> Result<()> {
    let mark_repeat = inputs.settings.watch.get()?.mark_repeat;
    for repo in repos {
        let path = format!(
            "repos/{repo}/actions/workflows/{REFRESH_WORKFLOW}/runs?status=completed&per_page=2"
        );
        let page: Option<RunsPage> = gh.object("refresh", &path)?;
        let Some(page) = page else {
            if workflow_absent(gh, repo, REFRESH_WORKFLOW)? {
                produced.changes.push(Change::Clear {
                    kind: REFRESH_ROW.to_owned(),
                    identity: repo.clone(),
                });
                continue;
            }
            return Err(refused(
                "github-read-failed",
                &[("read", "refresh"), ("path", &path)],
            ));
        };
        let runs: Vec<&WorkflowRun> = page.workflow_runs.iter().take(2).collect();
        for run in &runs {
            if conclusion(run).is_none() {
                return Err(refused(
                    "github-response-invalid",
                    &[
                        ("read", "refresh"),
                        ("field", "conclusion"),
                        ("value", &run.id.to_string()),
                    ],
                ));
            }
        }
        let (recorded, mut standing) = match baseline.get(REFRESH_ROW, repo) {
            Some(value) => {
                let (key, standing) = refresh_row(value)?;
                (Some(key), standing)
            }
            None => (None, Standing::Clear),
        };
        let newest = runs.first().map(|r| RunKey::of(r)).transpose()?;
        // `order`: the page's newest run against the record.
        let order = match (&recorded, &newest) {
            (None, _) => "unrecorded",
            (Some(_), None) => "older",
            (Some(rec), Some(new)) if new > rec => "newer",
            (Some(rec), Some(new)) if new == rec => "same",
            (Some(_), Some(_)) => "older",
        };
        let since = if runs.len() == 2 && runs.iter().all(|r| conclusion(r) == Some("failure")) {
            Some(runs[1].created_at.clone())
        } else {
            None
        };
        let order = if standing == Standing::Unjudged {
            standing = Standing::Clear;
            if order == "same" { "unjudged" } else { order }
        } else {
            order
        };
        let run = match (order, &newest) {
            ("older", _) => continue,
            ("unrecorded", None) => {
                produced.changes.push(Change::Clear {
                    kind: REFRESH_ROW.to_owned(),
                    identity: repo.clone(),
                });
                continue;
            }
            (_, Some(run)) => run.clone(),
            (_, None) => continue,
        };
        let Some(since) = since else {
            produced.changes.push(Change::Set {
                kind: REFRESH_ROW.to_owned(),
                identity: repo.clone(),
                value: format!("{}|", run.render()),
            });
            continue;
        };
        if order == "same" && standing == Standing::Clear {
            continue;
        }
        if order == "unrecorded" || standing == Standing::Clear {
            // Confirmation from the unfiltered recent list: a completed run
            // newer than the pair's newest makes this read stale.
            let recent_path =
                format!("repos/{repo}/actions/workflows/{REFRESH_WORKFLOW}/runs?per_page=20");
            let Some(recent) = gh.object::<RunsPage>("refresh-all", &recent_path)? else {
                return Err(refused(
                    "github-read-failed",
                    &[("read", "refresh-all"), ("path", &recent_path)],
                ));
            };
            let completed = recent
                .workflow_runs
                .iter()
                .find(|r| r.status == Nullable::Present(RunStatus::Completed));
            let stale = match completed {
                None => Some(run.clone()),
                Some(found) => {
                    let key = RunKey::of(found)?;
                    if key == run {
                        None
                    } else {
                        Some(key.max(run.clone()))
                    }
                }
            };
            if let Some(newest_known) = stale {
                let standing_word = match &standing {
                    Standing::Failing { passes, cause } => format!("{passes}|{cause}"),
                    Standing::Clear | Standing::Unjudged => "unjudged".to_owned(),
                };
                produced.changes.push(Change::Set {
                    kind: REFRESH_ROW.to_owned(),
                    identity: repo.clone(),
                    value: format!("{}|{standing_word}", newest_known.render()),
                });
                continue;
            }
        }
        let (_, logs) = failed_job_logs(
            gh,
            ("refresh", REFRESH_WORKFLOW),
            repo,
            run.id,
            &["failure"],
        )?;
        let cause = refresh_cause(logs.as_deref());
        let mut passes = 0;
        if let Standing::Failing {
            passes: prior,
            cause: prior_cause,
        } = &standing
            && *prior_cause == cause
        {
            passes = prior + 1;
            if passes >= mark_repeat {
                passes = 0;
            }
        }
        if passes == 0 {
            let report = match standing {
                Standing::Clear | Standing::Unjudged => "initial",
                Standing::Failing { .. } => "repeat",
            };
            produced.events.push(Event::RefreshFailing {
                repo: repo.clone(),
                last: run.id.to_string(),
                since: since.clone(),
                report: report.to_owned(),
                cause: cause.clone(),
            });
        }
        inventory
            .refresh_failing
            .insert(repo.clone(), cause.clone());
        produced.changes.push(Change::Set {
            kind: REFRESH_ROW.to_owned(),
            identity: repo.clone(),
            value: format!("{}|{passes}|{cause}", run.render()),
        });
    }
    Ok(())
}

/// A run's conclusion as its word, `None` before it concluded.
fn conclusion(run: &WorkflowRun) -> Option<&'static str> {
    match run.conclusion {
        Nullable::Present(conclusion) => Some(conclusion.word()),
        Nullable::Absent | Nullable::Null => None,
    }
}

impl Nullable<String> {
    fn present_str(&self) -> Option<&str> {
        match self {
            Nullable::Present(s) => Some(s.as_str()),
            Nullable::Absent | Nullable::Null => None,
        }
    }
}

/// The failing conclusions per event: a scheduled
/// run cut short or never started reports too.
fn failing_conclusions(event: &str) -> &'static [&'static str] {
    if event == "push" {
        &["failure", "timed_out"]
    } else {
        &["failure", "timed_out", "cancelled", "startup_failure"]
    }
}

/// The suites a failed log names: the producer
/// summary lines, `suite=… fail=N`, `FAILED: …`, `FAIL …` and the
/// runner's own timeouts; the cause is the first, the failures the suite
/// names, unique; with a log unread, `unread` and no failures known.
fn main_push_failures(logs: Option<&[String]>) -> (String, Option<Vec<String>>) {
    let Some(logs) = logs else {
        return ("unread".to_owned(), None);
    };
    let mut cause = None;
    let mut failures = BTreeSet::new();
    for line in logs.iter().flat_map(|log| log.lines()) {
        let text = strip_log_prefix(line);
        let suite = text.starts_with("suite=")
            && text.split(' ').any(|w| {
                w.strip_prefix("fail=")
                    .is_some_and(|n| n.parse::<u64>().is_ok_and(|n| n > 0))
            });
        let named = suite
            || text.starts_with("FAILED: ")
            || text.starts_with("FAIL ")
            || text.starts_with("FAIL:")
            || text.starts_with("run-all.sh: suite-timeout ")
            || text.starts_with("run-all.sh: run-deadline ");
        if !named {
            continue;
        }
        let text = text.replace('\t', " ");
        if cause.is_none() {
            cause = Some(text.clone());
        }
        if suite {
            failures.insert(text.split(' ').next().unwrap_or("").to_owned());
        } else if let Some(name) = text.strip_prefix("FAILED: ") {
            failures.insert(name.to_owned());
        }
    }
    (
        cause.unwrap_or_else(|| "unread".to_owned()),
        Some(failures.into_iter().collect()),
    )
}

/// The main-branch incident, per repository and workflow: the push runs
/// on main as `judge_push` reads them, and the last completed scheduled
/// run, whose failing conclusion reads the run's failed jobs and their
/// logs, the row holding `[jobs, failures]` and a line printing when the
/// jobs or the known failures change; an absent workflow, proved by the
/// workflow list, clears its rows and, where declared, prints
/// `main-workflow-absent` once per cause. The repositories whose budget
/// workflow read absent are handed back, so the budget scan skips them.
fn main_push(
    gh: &Gh,
    inputs: &Inputs,
    repos: &[String],
    baseline: &Baseline,
    produced: &mut Produced,
    inventory: &mut Inventory,
) -> Result<BTreeSet<String>> {
    let mut budget_absent = BTreeSet::new();
    let watch = inputs.settings.watch.get()?;
    let declared = &watch.main_workflows;
    let absent_line = |repo: &str, workflow: &str, cause: &str, produced: &mut Produced| {
        let key = format!("{repo}:{workflow}");
        if baseline.get(MAIN_ABSENT_ROW, &key) != Some(cause) {
            produced.events.push(Event::MainWorkflowAbsent {
                repo: repo.to_owned(),
                workflow: workflow.to_owned(),
                cause: cause.to_owned(),
            });
            produced.changes.push(Change::Set {
                kind: MAIN_ABSENT_ROW.to_owned(),
                identity: key,
                value: cause.to_owned(),
            });
        }
    };
    // A row for an entry the setting no longer names is dropped, so a
    // returning entry reports again.
    for key in baseline.identities(MAIN_ABSENT_ROW) {
        if !declared.contains(&key) {
            produced.changes.push(Change::Clear {
                kind: MAIN_ABSENT_ROW.to_owned(),
                identity: key,
            });
        }
    }
    for entry in declared {
        let (repo, workflow) = entry.split_once(':').unwrap_or((entry, ""));
        if !repos.iter().any(|r| r == repo) {
            absent_line(repo, workflow, "unwatched", produced);
        }
    }
    for repo in repos {
        let mut workflows: Vec<String> = MAIN_WORKFLOWS.iter().map(|w| (*w).to_owned()).collect();
        for entry in declared {
            if let Some(workflow) = entry.strip_prefix(&format!("{repo}:"))
                && !workflows.iter().any(|w| w == workflow)
            {
                workflows.push(workflow.to_owned());
            }
        }
        for workflow in &workflows {
            let row_key = format!("{repo}:{workflow}");
            let is_declared = declared.contains(&row_key);
            let mark = match baseline.get(MAIN_PUSH_ROW, &row_key) {
                None => None,
                Some(value) => Some(serde_json::from_str::<PushMark>(value).map_err(|_| {
                    refused(
                        "github-row-invalid",
                        &[("row", MAIN_PUSH_ROW), ("value", value)],
                    )
                })?),
            };
            for event in ["push", "schedule"] {
                let row = if event == "push" {
                    MAIN_PUSH_ROW
                } else {
                    MAIN_SCHEDULE_ROW
                };
                let runs_path = format!(
                    "repos/{repo}/actions/workflows/{workflow}/runs?branch=main&event={event}"
                );
                let (path, runs) = if event == "push" {
                    push_runs(gh, &runs_path, mark.as_ref())?
                } else {
                    let path = format!("{runs_path}&status=completed&per_page=1");
                    let page: Option<RunsPage> = gh.object("main-push", &path)?;
                    (path, page.map(|p| p.workflow_runs))
                };
                let Some(runs) = runs else {
                    if workflow_absent(gh, repo, workflow)? {
                        if workflow == BUDGET_WORKFLOW {
                            budget_absent.insert(repo.clone());
                        }
                        produced.changes.push(Change::Clear {
                            kind: row.to_owned(),
                            identity: row_key.clone(),
                        });
                        if is_declared {
                            absent_line(repo, workflow, "branch", produced);
                        }
                        continue;
                    }
                    return Err(refused(
                        "github-read-failed",
                        &[("read", "main-push"), ("path", &path)],
                    ));
                };
                if is_declared {
                    produced.changes.push(Change::Clear {
                        kind: MAIN_ABSENT_ROW.to_owned(),
                        identity: row_key.clone(),
                    });
                }
                if event == "push" {
                    judge_push(
                        gh,
                        repo,
                        workflow,
                        &runs,
                        mark.as_ref(),
                        produced,
                        inventory,
                    )?;
                    continue;
                }
                let Some(run) = runs.first() else {
                    continue;
                };
                let Some(conclusion) = conclusion(run) else {
                    return Err(refused(
                        "github-response-invalid",
                        &[
                            ("read", "main-push"),
                            ("field", "conclusion"),
                            ("value", &run.id.to_string()),
                        ],
                    ));
                };
                let failing = failing_conclusions(event);
                if !failing.contains(&conclusion) {
                    produced.changes.push(Change::Clear {
                        kind: row.to_owned(),
                        identity: row_key.clone(),
                    });
                    continue;
                }
                let (jobs, logs) =
                    failed_job_logs(gh, ("main-push", workflow), repo, run.id, failing)?;
                let (cause, failures) = main_push_failures(logs.as_deref());
                let jobs_json = serde_json::to_string(&jobs).unwrap_or_default();
                let prior: Option<(String, Option<Vec<String>>)> = baseline
                    .get(row, &row_key)
                    .and_then(|v| {
                        serde_json::from_str::<(Vec<String>, Option<Vec<String>>)>(v).ok()
                    })
                    .map(|(j, f)| (serde_json::to_string(&j).unwrap_or_default(), f));
                let known = match (&failures, &prior) {
                    (None, Some((prior_jobs, prior_failures))) if *prior_jobs == jobs_json => {
                        prior_failures.clone()
                    }
                    _ => failures,
                };
                let changed = match &prior {
                    None => true,
                    Some((prior_jobs, prior_failures)) => {
                        *prior_jobs != jobs_json
                            || (prior_failures.is_some() && known != *prior_failures)
                    }
                };
                if changed {
                    produced.events.push(Event::MainPushFailing {
                        repo: repo.clone(),
                        workflow: workflow.clone(),
                        event: event.to_owned(),
                        run: run.id.to_string(),
                        range: None,
                        jobs: jobs_json.clone(),
                        cause: cause.clone(),
                    });
                }
                inventory
                    .main_failing
                    .insert(row_key.clone(), jobs_json.clone());
                let value = serde_json::to_string(&(jobs, known)).unwrap_or_default();
                produced.changes.push(Change::Set {
                    kind: row.to_owned(),
                    identity: row_key.clone(),
                    value,
                });
            }
        }
    }
    Ok(budget_absent)
}

/// The push read's mark of its last pass: `floor`, the creation time its
/// next search starts at (the oldest run that pass found unfinished, else
/// the newest run it read), so a run that finishes after a newer one is
/// still read; `judged`, the runs created at or after the floor that pass
/// had judged, by id and attempt, so each is reported once; `red`, the run
/// standing red with its failed jobs, `None` while main stands clear;
/// `green`, the head of the last run created before the floor that ended
/// green, where a red run's range starts when no green run is read after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PushMark {
    floor: String,
    judged: Vec<(u64, u64)>,
    red: Option<RedRun>,
    green: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RedRun {
    run: u64,
    attempt: u64,
    jobs: Vec<String>,
}

/// The push runs on main a pass judges, every status, with the path read:
/// under a mark every run created at or after its floor (`created=>=`,
/// GitHub's search date syntax; docs.github.com, actions/workflow-runs),
/// every page read and its total checked, a set at GitHub's search bound
/// refused (`github-capped`); with no mark the newest page alone, since
/// nothing was read before it. `None` where GitHub answers 404.
fn push_runs(
    gh: &Gh,
    runs_path: &str,
    mark: Option<&PushMark>,
) -> Result<(String, Option<Vec<WorkflowRun>>)> {
    let Some(mark) = mark else {
        let path = verify::paged(runs_path, 1);
        let page: Option<RunsPage> = gh.object("main-push", &path)?;
        return Ok((path, page.map(|p| p.workflow_runs)));
    };
    let path = format!("{runs_path}&created=%3E%3D{}", mark.floor);
    let runs = gh.collection::<RunsPage>("main-push", &path)?;
    if runs.as_ref().is_some_and(|r| r.len() >= ACTIONS_SEARCH_CAP) {
        return Err(refused(
            "github-capped",
            &[("read", "main-push"), ("path", &path)],
        ));
    }
    Ok((path, runs))
}

/// The push incident: each completed run the mark has not judged, oldest
/// first, prints `main-push-failing` once where it ended red, with its head
/// and the head of the last green run before it, so a later
/// green run hides no red one (with no mark only the standing run is
/// judged); the standing is the newest completed run not cancelled (a
/// cancelled run decides nothing), red with its failed jobs or clear, and
/// a read with no such run keeps the mark's; the row then holds the next
/// mark. A read with no run and no mark writes none.
fn judge_push(
    gh: &Gh,
    repo: &str,
    workflow: &str,
    runs: &[WorkflowRun],
    mark: Option<&PushMark>,
    produced: &mut Produced,
    inventory: &mut Inventory,
) -> Result<()> {
    let row_key = format!("{repo}:{workflow}");
    let failing = failing_conclusions("push");
    let attempt = |run: &WorkflowRun| run.run_attempt.present().copied().unwrap_or(1);
    let mut done: Vec<(&WorkflowRun, &'static str)> = Vec::new();
    let mut unfinished: Option<&str> = None;
    let mut newest: Option<&str> = None;
    for run in runs {
        let created = created_at(run, "main-push")?;
        newest = newest.max(Some(created));
        if run.status != Nullable::Present(RunStatus::Completed) {
            unfinished = Some(unfinished.map_or(created, |u| u.min(created)));
            continue;
        }
        let Some(conclusion) = conclusion(run) else {
            return Err(refused(
                "github-response-invalid",
                &[
                    ("read", "main-push"),
                    ("field", "conclusion"),
                    ("value", &run.id.to_string()),
                ],
            ));
        };
        done.push((run, conclusion));
    }
    done.sort_by(|(a, _), (b, _)| (&a.created_at, a.id).cmp(&(&b.created_at, b.id)));
    let standing = done.iter().rev().find(|(_, c)| *c != "cancelled");
    // Each run's range start, the head of the last green run before it, read
    // oldest first from the mark's green head, which precedes every run read.
    let mut green = mark.and_then(|m| m.green.clone());
    let mut since: BTreeMap<u64, String> = BTreeMap::new();
    for (run, c) in &done {
        since.insert(run.id, green.clone().unwrap_or_else(|| "none".to_owned()));
        if *c == "success" {
            green = Some(run.head_sha.clone());
        }
    }
    let judged: BTreeSet<(u64, u64)> = mark
        .map(|m| m.judged.iter().copied().collect())
        .unwrap_or_default();
    let reported: Vec<&WorkflowRun> = match mark {
        Some(_) => done
            .iter()
            .filter(|(run, c)| failing.contains(c) && !judged.contains(&(run.id, attempt(run))))
            .map(|(run, _)| *run)
            .collect(),
        None => standing
            .filter(|(_, c)| failing.contains(c))
            .map(|(run, _)| *run)
            .into_iter()
            .collect(),
    };
    let mut jobs_of: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for run in reported {
        let (jobs, logs) = failed_job_logs(gh, ("main-push", workflow), repo, run.id, failing)?;
        let (cause, _) = main_push_failures(logs.as_deref());
        produced.events.push(Event::MainPushFailing {
            repo: repo.to_owned(),
            workflow: workflow.to_owned(),
            event: "push".to_owned(),
            run: run.id.to_string(),
            range: Some((
                run.head_sha.clone(),
                since.get(&run.id).cloned().unwrap_or_default(),
            )),
            jobs: serde_json::to_string(&jobs).unwrap_or_default(),
            cause,
        });
        jobs_of.insert(run.id, jobs);
    }
    let red = match standing {
        None => mark.and_then(|m| m.red.clone()),
        Some((run, c)) if failing.contains(c) => {
            let known = mark
                .and_then(|m| m.red.as_ref())
                .filter(|red| (red.run, red.attempt) == (run.id, attempt(run)));
            let jobs = match (jobs_of.remove(&run.id), known) {
                (Some(jobs), _) => jobs,
                (None, Some(red)) => red.jobs.clone(),
                (None, None) => {
                    failed_job_logs(gh, ("main-push", workflow), repo, run.id, failing)?.0
                }
            };
            Some(RedRun {
                run: run.id,
                attempt: attempt(run),
                jobs,
            })
        }
        Some(_) => None,
    };
    let floor = match (unfinished.or(newest), mark) {
        (Some(floor), _) => floor.to_owned(),
        (None, Some(mark)) => mark.floor.clone(),
        (None, None) => return Ok(()),
    };
    let judged: BTreeSet<(u64, u64)> = done
        .iter()
        .filter(|(run, _)| run.created_at >= floor)
        .map(|(run, _)| (run.id, attempt(run)))
        .collect();
    if let Some(red) = &red {
        inventory.main_failing.insert(
            row_key.clone(),
            serde_json::to_string(&red.jobs).unwrap_or_default(),
        );
    }
    // The next pass reads from the floor on, so its range starts at the last
    // green run before the floor.
    let green = done
        .iter()
        .rev()
        .find(|(run, c)| *c == "success" && run.created_at < floor)
        .map(|(run, _)| run.head_sha.clone())
        .or_else(|| mark.and_then(|m| m.green.clone()));
    let next = PushMark {
        floor,
        judged: judged.into_iter().collect(),
        red,
        green,
    };
    if mark != Some(&next) {
        produced.changes.push(Change::Set {
            kind: MAIN_PUSH_ROW.to_owned(),
            identity: row_key,
            value: serde_json::to_string(&next).unwrap_or_default(),
        });
    }
    Ok(())
}

// --- the budget scan ----------------------------------------------------------------------

/// Whether a run is a budget producer: a merge-group run for main, or a
/// push, schedule
/// or manual run on main.
fn budget_producer(run: &WorkflowRun) -> bool {
    let branch = run.head_branch.present_str().unwrap_or("");
    if run.event == "merge_group" {
        branch.starts_with("gh-readonly-queue/main/")
    } else {
        branch == "main"
            && matches!(
                run.event.as_str(),
                "push" | "schedule" | "workflow_dispatch"
            )
    }
}

/// A read of `incident`'s that could not be judged: named on stderr in the
/// released watch's words (`refresh-unread`, `main-push-unread`), the
/// rest of the pass going on.
fn unread_note(
    incident: &str,
    repo: &str,
    workflow: &str,
    read: &str,
    run: Option<u64>,
    cause: &Error,
) {
    let run = run.map(|r| format!(" run={r}")).unwrap_or_default();
    let _ = std::io::Write::write_all(
        &mut std::io::stderr(),
        format!(
            "{incident}-unread repo={repo} workflow={workflow} read={read}{run} cause={cause}\n"
        )
        .as_bytes(),
    );
}

/// A budget read that could not be judged, the run left pending for the
/// next pass.
fn budget_unread(repo: &str, read: &str, run: Option<u64>, cause: &Error) {
    unread_note("main-push", repo, BUDGET_WORKFLOW, read, run, cause);
}

/// The budget warnings of a completed run:
/// every job's check run's annotations, the warnings whose message opens
/// with the budget prefix, unique and sorted; `None` where a page could
/// not be read, so the whole run stays pending.
fn budget_warnings(gh: &Gh, repo: &str, run: u64) -> Result<Option<Vec<String>>> {
    let path = format!("repos/{repo}/actions/runs/{run}/jobs");
    let jobs = match gh.collection::<JobsPage>("budget-jobs", &path) {
        Ok(Some(jobs)) => jobs,
        Ok(None) => {
            budget_unread(
                repo,
                "budget-annotations",
                Some(run),
                &refused(
                    "github-read-failed",
                    &[("read", "budget-jobs"), ("path", &path)],
                ),
            );
            return Ok(None);
        }
        Err(cause) => {
            budget_unread(repo, "budget-annotations", Some(run), &cause);
            return Ok(None);
        }
    };
    let mut warnings = BTreeSet::new();
    for job in jobs {
        let Some(check) = job.check_run_url.strip_prefix("https://api.github.com/") else {
            budget_unread(
                repo,
                "budget-annotations",
                Some(run),
                &refused(
                    "github-response-invalid",
                    &[
                        ("read", "budget-jobs"),
                        ("field", "check_run_url"),
                        ("value", &job.check_run_url),
                    ],
                ),
            );
            return Ok(None);
        };
        let path = format!("{check}/annotations");
        let annotations = match gh.list::<Annotation>("budget-annotations", &path) {
            Ok(Some(annotations)) => annotations,
            Ok(None) => {
                budget_unread(
                    repo,
                    "budget-annotations",
                    Some(run),
                    &refused(
                        "github-read-failed",
                        &[("read", "budget-annotations"), ("path", &path)],
                    ),
                );
                return Ok(None);
            }
            Err(cause) => {
                budget_unread(repo, "budget-annotations", Some(run), &cause);
                return Ok(None);
            }
        };
        for annotation in annotations {
            if annotation.annotation_level == "warning"
                && annotation.message.starts_with(BUDGET_WARNING)
            {
                warnings.insert(annotation.message);
            }
        }
    }
    Ok(Some(warnings.into_iter().collect()))
}

/// The budget scan: per repository whose
/// budget workflow stands, the run history read newest first to the
/// creation watermark (the first page alone on a fresh row), the producer
/// runs past the watermark and the runs still pending judged by status, a
/// completed run's annotations read and its warnings printed once as
/// `main-push-budget`, the row then advanced: the watermark to the newest
/// creation, `seen` the runs at that boundary, `pending` the discovered
/// runs not yet consumed. A read that fails is named on stderr and leaves
/// its run pending; it is never an empty reading.
fn budget(
    gh: &Gh,
    repos: &[String],
    budget_absent: &BTreeSet<String>,
    baseline: &Baseline,
    produced: &mut Produced,
) -> Result<()> {
    for repo in repos {
        if budget_absent.contains(repo) {
            continue;
        }
        let row_key = format!("{repo}:{BUDGET_WORKFLOW}");
        let state: BudgetState = match baseline.get(MAIN_BUDGET_ROW, &row_key) {
            None => BudgetState::default(),
            Some(value) => serde_json::from_str(value).map_err(|_| {
                refused(
                    "github-row-invalid",
                    &[("row", MAIN_BUDGET_ROW), ("value", value)],
                )
            })?,
        };
        let fresh_row = state == BudgetState::default();
        let mut discovered: Vec<(u64, Nullable<RunStatus>)> = Vec::new();
        let mut next_watermark = String::new();
        let mut next_boundary: Vec<u64> = Vec::new();
        let mut unread = false;
        for page in 1..=MAX_PAGES {
            let path = format!(
                "repos/{repo}/actions/workflows/{BUDGET_WORKFLOW}/runs?per_page={PER_PAGE}&page={page}"
            );
            let reply = match gh.object::<RunsPage>("budget-runs", &path) {
                Ok(reply) => reply,
                Err(cause) => {
                    budget_unread(repo, "budget-runs", None, &cause);
                    unread = true;
                    break;
                }
            };
            let Some(reply) = reply else {
                budget_unread(
                    repo,
                    "budget-runs",
                    None,
                    &refused(
                        "github-read-failed",
                        &[("read", "budget-runs"), ("path", &path)],
                    ),
                );
                unread = true;
                break;
            };
            if reply.workflow_runs.is_empty() {
                break;
            }
            let runs = &reply.workflow_runs;
            let newest = runs
                .iter()
                .map(|r| r.created_at.as_str())
                .max()
                .unwrap_or("")
                .to_owned();
            let boundary: BTreeSet<u64> = runs
                .iter()
                .filter(|r| r.created_at == newest)
                .map(|r| r.id)
                .collect();
            for run in runs {
                let producer = budget_producer(run)
                    && run.created_at >= state.watermark
                    && (run.created_at > state.watermark || !state.seen.contains(&run.id));
                if producer || state.pending.contains(&run.id) {
                    discovered.push((run.id, run.status));
                }
            }
            if page == 1 {
                next_watermark = newest.clone();
                next_boundary = boundary.into_iter().collect();
            } else if newest == next_watermark {
                next_boundary.extend(boundary);
            }
            let more = runs.len() == PER_PAGE
                && !state.watermark.is_empty()
                && runs.iter().all(|r| r.created_at >= state.watermark);
            if !more {
                break;
            }
        }
        if unread {
            continue;
        }
        if next_watermark.is_empty() && fresh_row {
            continue;
        }
        let statuses: BTreeMap<u64, Nullable<RunStatus>> = discovered.iter().copied().collect();
        let candidates: BTreeSet<u64> = state
            .pending
            .iter()
            .copied()
            .chain(discovered.iter().map(|(id, _)| *id))
            .collect();
        let mut consumed: BTreeSet<u64> = BTreeSet::new();
        for run in &candidates {
            let status = match statuses.get(run) {
                Some(status) => *status,
                None => {
                    let path = format!("repos/{repo}/actions/runs/{run}");
                    match gh.object::<WorkflowRun>("budget-status", &path) {
                        Ok(Some(read)) => read.status,
                        Ok(None) => {
                            budget_unread(
                                repo,
                                "budget-status",
                                Some(*run),
                                &refused(
                                    "github-read-failed",
                                    &[("read", "budget-status"), ("path", &path)],
                                ),
                            );
                            continue;
                        }
                        Err(cause) => {
                            budget_unread(repo, "budget-status", Some(*run), &cause);
                            continue;
                        }
                    }
                }
            };
            if status != Nullable::Present(RunStatus::Completed) {
                continue;
            }
            let Some(warnings) = budget_warnings(gh, repo, *run)? else {
                continue;
            };
            if !warnings.is_empty() {
                produced.events.push(Event::MainPushBudget {
                    repo: repo.clone(),
                    run: run.to_string(),
                    warnings: serde_json::to_string(&warnings).unwrap_or_default(),
                });
            }
            consumed.insert(*run);
        }
        let seen: BTreeSet<u64> = if next_watermark > state.watermark {
            next_boundary.iter().copied().collect()
        } else if next_watermark == state.watermark {
            state
                .seen
                .iter()
                .copied()
                .chain(next_boundary.iter().copied())
                .collect()
        } else {
            state.seen.iter().copied().collect()
        };
        let next = BudgetState {
            watermark: if next_watermark > state.watermark {
                next_watermark
            } else {
                state.watermark.clone()
            },
            seen: seen.into_iter().collect(),
            pending: candidates
                .into_iter()
                .filter(|run| !consumed.contains(run))
                .collect(),
        };
        produced.changes.push(Change::Set {
            kind: MAIN_BUDGET_ROW.to_owned(),
            identity: row_key,
            value: serde_json::to_string(&next).unwrap_or_default(),
        });
    }
    Ok(())
}

/// The reducer context's value, for a reader comparing the slot.
pub fn pr_watch_context(rc: i32, out: &str, err: &str) -> pr_watch::Context {
    pr_watch::Context {
        rc,
        out: out.to_owned(),
        err: err.to_owned(),
    }
}

pub fn row_kinds() -> [&'static str; 13] {
    [
        MERGED_ROW,
        PARKED_UNTIL_ROW,
        REFRESH_ROW,
        MAIN_PUSH_ROW,
        MAIN_SCHEDULE_ROW,
        MAIN_ABSENT_ROW,
        MAIN_BUDGET_ROW,
        pr_watch::ROW,
        outside::ROW,
        security::ALERT_ROW,
        security::BOT_FIX_ROW,
        SIGN_IN_ROW,
        UNJUDGED_ROW,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_matches_only_the_observed_park_attempt() {
        let mut lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-1", "status": "parked",
            "parked": {"repo": "owner/repo", "pr": 7, "at": "2026-10-01T00:00:00Z"}
        }))
        .unwrap();
        let mut inventory = Inventory::default();
        inventory.release_park(&lane);
        assert!(inventory.park_released(&lane));

        lane.extra.get_mut("parked").unwrap()["at"] = "2026-10-01T01:00:00Z".into();
        assert!(!inventory.park_released(&lane));
    }

    #[test]
    fn a_partial_merge_row_defers_local_delivery_until_precedence_is_known() {
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-1", "status": "stopped", "repo": "owner/repo"
        }))
        .unwrap();
        let mut baseline = Baseline::default();
        for (value, incomplete) in [
            ("owner/repo#9@1790812800 history-unread", true),
            ("owner/repo#9@1790812800 owner/repo#7@1790812800", false),
        ] {
            baseline.apply(Change::Set {
                kind: MERGED_ROW.to_owned(),
                identity: lane.item.clone(),
                value: value.to_owned(),
            });
            assert!(matches!(
                (finished_merge(&baseline, &lane), incomplete),
                (FinishedMerge::Undated, true)
                    | (
                        FinishedMerge::Eligible(FinishedDelivery {
                            repo: "owner/repo",
                            pr: 7,
                            recover_close_out: false
                        }),
                        false
                    )
            ));
        }
    }

    fn pull(number: u64, branch: &str, owner: Option<&str>, title: &str, body: &str) -> Pull {
        use crate::verify::wire::{HeadRepo, PullBase, PullHead, User};
        Pull {
            number,
            state: "closed".into(),
            title: title.into(),
            body: Nullable::Present(body.into()),
            draft: Optional::Absent,
            created_at: Nullable::Absent,
            merged_at: Nullable::Present("2026-10-01T00:00:00Z".into()),
            merge_commit_sha: Nullable::Null,
            changed_files: Optional::Absent,
            author_association: "NONE".into(),
            head: PullHead {
                sha: "0".repeat(40),
                branch: branch.into(),
                repo: match owner {
                    Some(login) => Nullable::Present(HeadRepo {
                        full_name: format!("{login}/repo"),
                        owner: User {
                            login: login.into(),
                            kind: "User".into(),
                        },
                    }),
                    None => Nullable::Null,
                },
            },
            base: PullBase {
                branch: "main".into(),
                sha: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            user: Nullable::Null,
        }
    }

    #[test]
    fn an_exact_terminal_merge_keeps_its_title_without_a_second_read() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("gh");
        crate::write_executable(
            &cli,
            r#"#!/bin/sh
set -eu
[ "$2" = repos/owner/repo/pulls/42 ]
marker="$(dirname "$0")/read"
[ ! -e "$marker" ]
: > "$marker"
cat <<'JSON'
{"number":42,"state":"closed","title":"Historical delivery","body":null,"merged_at":"2026-10-01T00:00:00Z","merge_commit_sha":null,"author_association":"NONE","head":{"sha":"head","ref":"older-branch","repo":{"full_name":"owner/repo","owner":{"login":"owner","type":"User"}}},"base":{"ref":"main","sha":"base"},"user":null}
JSON
"#,
        );
        let gh = handle(&cli);
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-100", "status": "stopped", "repo": "owner/repo"
        }))
        .unwrap();
        let mut closed = ClosedPulls::default();
        let mut open = OpenPulls::default();
        let repos = ["owner/repo".to_owned()];
        closed.0.insert(
            repos[0].clone(),
            ClosedPages {
                pages: 1,
                complete: true,
                ..ClosedPages::default()
            },
        );
        let at = clock::epoch_secs("2026-10-01T00:00:00Z").unwrap();
        let mut read = |repo, before| {
            terminal_merge_evidence(
                &gh,
                &lane,
                &repos,
                Some(at),
                Some(before),
                Some((repo, 42)),
                TerminalMergeSource::Indexed {
                    closed: &mut closed,
                    open: &mut open,
                },
            )
            .unwrap()
        };
        assert_eq!(
            read("outside/repo", at + 1),
            TerminalMergeEvidence::default()
        );
        assert_eq!(
            std::fs::metadata(dir.path().join("read"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
        for _ in 0..2 {
            let found = read("OWNER/repo", at + 1);
            assert_eq!(found.rows, [(repos[0].clone(), 42, at)]);
            assert_eq!(found.exact.unwrap().title, "Historical delivery");
        }
        assert_eq!(read("owner/repo", at), TerminalMergeEvidence::default());
    }

    #[test]
    fn terminal_merge_evidence_distinguishes_an_open_binding_and_a_competing_replacement() {
        let gh = handle(Path::new("unused-terminal-merge-gh"));
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-100", "status": "stopped", "repo": "owner/repo",
            "session_since": "2026-09-30T00:00:00Z",
            "pending_pr": {"repo": "owner/repo", "pr": 1, "until_pr": 99}
        }))
        .unwrap();
        let repo = "owner/repo";
        let repos = [repo.to_owned()];
        let mut original = pull(1, "ken-100", Some("owner"), "Original", "");
        original.merged_at = Nullable::Null;
        let mut pages = ClosedPages {
            pages: 1,
            complete: true,
            ..ClosedPages::default()
        };
        pages.remember(ClosedPull {
            updated_at: None,
            created_at: None,
            pull: original.clone(),
        });
        pages.remember(ClosedPull {
            updated_at: None,
            created_at: None,
            pull: pull(2, "ken-100", Some("owner"), "Replacement", ""),
        });
        let mut competing = pull(3, "ken-100", Some("owner"), "In flight", "");
        competing.state = "open".to_owned();
        competing.merged_at = Nullable::Null;
        let mut closed = ClosedPulls(BTreeMap::from([(repo.to_owned(), pages)]));
        let mut open = OpenPulls(BTreeMap::from([(repo.to_owned(), Ok(vec![competing]))]));
        let read = |closed: &mut ClosedPulls, open: &mut OpenPulls| {
            terminal_merge_evidence(
                &gh,
                &lane,
                &repos,
                None,
                None,
                Some((repo, 2)),
                TerminalMergeSource::Indexed { closed, open },
            )
            .unwrap()
        };
        let competing = read(&mut closed, &mut open);
        assert_eq!(competing.replacement, TerminalReplacement::Unresolved);
        assert!(competing.rows.is_empty());
        assert_eq!(competing.exact.unwrap().title, "Replacement");
        open.0.insert(repo.to_owned(), Ok(Vec::new()));
        let chosen = read(&mut closed, &mut open);
        assert_eq!(chosen.replacement, TerminalReplacement::Released);
        assert_eq!(chosen.exact.unwrap().title, "Replacement");
        closed.0.get_mut(repo).unwrap().numbers.remove(&1);
        original.state = "open".to_owned();
        open.0.insert(repo.to_owned(), Ok(vec![original]));
        assert_eq!(
            read(&mut closed, &mut open),
            TerminalMergeEvidence::default()
        );
    }

    #[test]
    fn terminal_merge_evidence_keeps_a_cached_repository_refusal() {
        let gh = handle(Path::new("unused-terminal-merge-gh"));
        let lane: Lane = serde_json::from_value(serde_json::json!({
            "item": "KEN-100", "status": "stopped", "repo": "owner/repo"
        }))
        .unwrap();
        let repo = "owner/repo";
        let failure = refused(
            "github-read-failed",
            &[
                ("path", "repos/owner/repo/pulls"),
                ("cause", "network interrupted"),
            ],
        );
        let mut closed = ClosedPulls(BTreeMap::from([(
            repo.to_owned(),
            ClosedPages {
                failure: Some(failure),
                ..ClosedPages::default()
            },
        )]));
        let mut open = OpenPulls::default();
        for _ in 0..2 {
            let error = terminal_merge_evidence(
                &gh,
                &lane,
                &[repo.to_owned()],
                None,
                None,
                None,
                TerminalMergeSource::Indexed {
                    closed: &mut closed,
                    open: &mut open,
                },
            )
            .unwrap_err();
            let cached = closed.0[repo].failure.as_ref().unwrap();
            assert_eq!(error.key(), cached.key());
            assert_eq!(error.fields(), cached.fields());
        }
    }

    /// The lane-own rule on the merged index's shapes: the branch, the
    /// title scope, the
    /// `Closes` line and the recorded number each own; a fork's head, a
    /// mention elsewhere in the title and a `Closes` of another key do not.
    #[test]
    fn a_pull_request_is_the_lanes_own_by_its_branch_title_or_closes_line() {
        let rows = [
            (pull(1, "ken-100", Some("owner"), "repair", ""), true),
            (
                pull(2, "cloud-branch", Some("owner"), "fix(KEN-100): repair", ""),
                true,
            ),
            (
                pull(
                    3,
                    "cloud-branch",
                    Some("owner"),
                    "fix(a, KEN-100)!: repair",
                    "",
                ),
                true,
            ),
            (
                pull(
                    4,
                    "cloud-branch",
                    Some("owner"),
                    "repair",
                    "Context\n- Closes KEN-100\n",
                ),
                true,
            ),
            (
                pull(
                    5,
                    "cloud-branch",
                    Some("owner"),
                    "repair",
                    "Closes KEN-1000",
                ),
                false,
            ),
            (
                pull(9999, "ken-100", Some("fork"), "fix(KEN-100): fork", ""),
                false,
            ),
            (
                pull(7, "cloud-branch", Some("owner"), "revert KEN-100", ""),
                false,
            ),
            (pull(8, "cloud-branch", None, "fix(KEN-100): x", ""), false),
            (
                pull(9, "cloud-branch", Some("owner"), "repair", "Refs KEN-100"),
                false,
            ),
        ];
        for (pull, own) in &rows {
            assert_eq!(
                lane_own(pull, "KEN-100", "Owner", None),
                *own,
                "#{}",
                pull.number
            );
        }
        assert!(
            lane_own(&rows[6].0, "KEN-100", "owner", Some(7)),
            "the recorded number owns"
        );
    }

    /// The refresh row round-trips its run and standing, and a value in no
    /// other layout is refused.
    #[test]
    fn the_refresh_row_reads_its_run_and_standing_and_refuses_another_layout() {
        let key = RunKey {
            created_at: "2026-01-01T00:00:00Z".into(),
            id: 1234,
            attempt: 1,
        };
        assert_eq!(key.render(), "[\"2026-01-01T00:00:00Z\",1234,1]");
        assert_eq!(RunKey::parse(&key.render()), Some(key.clone()));
        let rows = [
            (format!("{}|", key.render()), Standing::Clear),
            (format!("{}|unjudged", key.render()), Standing::Unjudged),
            (
                format!("{}|2|failed: x", key.render()),
                Standing::Failing {
                    passes: 2,
                    cause: "failed: x".into(),
                },
            ),
        ];
        for (value, standing) in rows {
            assert_eq!(
                refresh_row(&value).unwrap(),
                (key.clone(), standing),
                "{value}"
            );
        }
        for value in ["garbage", "3|Error: y"] {
            assert_eq!(
                refresh_row(value).unwrap_err().key(),
                "github-row-invalid",
                "{value}"
            );
        }
    }

    /// The cause ranking over job logs with their timestamp prefixes.
    #[test]
    fn the_cause_is_the_last_line_of_the_highest_rank() {
        let log = "2026-01-01T00:00:00.0000000Z Error: first\n2026-01-01T00:00:01.0000000Z failed: suite\tx\r\n2026-01-01T00:00:02.0000000Z Error: later\n".to_owned();
        assert_eq!(refresh_cause(Some(&[log][..])), "failed: suite x");
        assert_eq!(
            refresh_cause(Some(&["2026-01-01T00:00:00Z fine\n".to_owned()][..])),
            "unread"
        );
        assert_eq!(refresh_cause(None), "unread");
        let (cause, failures) = main_push_failures(Some(&[
            "2026-01-01T00:00:00Z suite=a fail=2 pass=1\n2026-01-01T00:00:00Z FAILED: b\n2026-01-01T00:00:00Z suite=c fail=0\n".to_owned(),
        ][..]));
        assert_eq!(cause, "suite=a fail=2 pass=1");
        assert_eq!(failures, Some(vec!["b".to_owned(), "suite=a".to_owned()]));
        assert_eq!(main_push_failures(None), ("unread".to_owned(), None));
    }

    /// A job log's terminal controls: every sequence form drops whole, an
    /// unterminated control string stops at its line's end, and no control
    /// but a line feed or a tab survives any input, a lone or trailing ESC,
    /// a C1 control and a bare carriage return included.
    #[test]
    fn a_job_logs_controls_drop_and_its_words_stay() {
        let rows = [
            ("\u{1b}[31;1mError:\u{1b}[0m x", "Error: x"),
            ("\u{1b}]0;title\u{7}a", "a"),
            ("\u{1b}]8;;https://x\u{1b}\\link", "link"),
            ("\u{1b}Pq#0\u{1b}\\b", "b"),
            ("\u{1b}(Bc\u{1b}7d", "cd"),
            ("\u{1b}]open\nnext", "\nnext"),
            ("\u{9b}31mx\u{7}\u{8}y\rz\u{7f}", "31mxyz"),
            ("a\tb\n", "a\tb\n"),
            ("tail\u{1b}", "tail"),
            ("tail\u{1b}[", "tail"),
            ("", ""),
        ];
        for (raw, want) in rows {
            let got = printable(raw);
            assert_eq!(got, want, "{raw:?}");
            assert!(
                !got.chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t'),
                "{raw:?}"
            );
        }
    }
}
