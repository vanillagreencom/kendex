//! The admission judgement a lane launch runs before the cap, and a
//! lane runs for a path it adds: the item's eligibility from its
//! body, its touched set as the
//! union of the item's Location paths, the brief's edit paths, the change-scope
//! paths over the range the request names and the paths the request adds,
//! and every holder of a shared path judged by its lane's liveness through
//! the occupancy identity reads, never by its status word.
//! A first writing launch also admits Rust test companions that fit its
//! tier and overlap neither another lane's hold nor a path in scope.
//! A joined item takes its carrier's tier and can share its companions.
//! A stopped or parked lane that yields can record additions before its
//! relaunch, whose holder check then uses the updated set.
//!
//! A Location or brief can refer to named skills' renders in prose. A
//! standalone render-root path claims the whole catalog tree.
//!
//! | Holder's lane reads (`occupancy::lane_charge`) | Judgement |
//! |---|---|
//! | Local `live`, `wake` or `preparing`, before its review | A shared path alone gives `launch-overlap holder=<item>`. A first launch can join the sole carrier of its launch blockers where [`join_checkout`] allows, including on the carrier's own hold. |
//! | `live`, `wake` or `preparing`, in its review | blocks: `launch-overlap holder=<item>`; under `ORCH_DELIVERY=push-base` a first launch, or a relaunch beside a holder on this host, passes, nothing recorded: the publication takes the order |
//! | `unknown`: an unreadable identity, or an in-flight record with none | blocks: `holder-unreadable read=identity` |
//! | `reservation`, or no charge: a stopped, parked or gone holder | yields: nothing is recorded |
//! | a hosted lane (`host` recorded): no identity this host reads | `running` or `preparing` blocks, else yields (its host's); a first launch reads its branch ([`branch_judged`]) |
//! | `done` | no holder |
//!
//! A holder is a record of the item's repository: a path is relative to
//! its own repository, so a lane of another holds nothing here. A holder's
//! touched set is its record's, else its item's Location paths read now;
//! a holder whose set cannot be read blocks `holder-unreadable
//! read=touched`. `changelog.d/` paths never count, and a path the request
//! names in scope is left out of the comparison. A relaunch also uses the
//! scope each holder recorded for itself. A `read_only` lane, which
//! changes no repository file, takes no join on either side: it is no
//! holder, by a shared path or by the blockers it carries, and its first
//! launch touches none of its sources' paths, so it meets no holder and
//! records none while the tier still classifies them. Its item's launch
//! blockers are not read: they hold the item's writing launch alone.
//!
//! A holder a first launch would join is in its review where it owns an
//! open pull request of the item's repository: one its record names by its
//! `pending_pr` or `parked` number, or by its head branch (the lane's
//! recorded branch, or its item key); the join then refuses by its tie.
//! An open pull request owned by neither the candidate (its branch, key,
//! issue number, a body line `Closes` or `Refs` naming it, or a recorded
//! Dependabot security fix assigned to it) nor a fleet lane holds
//! its changed paths against a first launch: `launch-overlap holder=#N`.
//! Once a lane's publication narrowed its set, its open pull request also
//! holds any changed path outside that set against other admissions.
//! The open pull requests are read after the lanes through `verify::Gh`
//! where a join stands, a first launch names touched paths, or an admission
//! meets a repository where another lane narrowed its hold. Closed, merged
//! and forked pull requests hold nothing. An unread or incomplete inventory
//! blocks `holders-unreadable`. They are read of the repository the request
//! names, else of the checkout it names (`repo_dir`). A required check for
//! a narrowed lane's PR uses the fleet's checkout when the request names
//! neither. The checkout must name a GitHub repository or the check blocks
//! `holders-unreadable read=repo`.
//!
//! The item's body is read only where the request names its tracker: a
//! launch that names none is judged on the sources it does name. A writing
//! `linear` item's launch blockers are read with it, and every container
//! ancestor's up its `parent_id` chain: an open blocker anywhere on the
//! chain refuses `launch-blocked` naming the blockers, and a node the
//! tracker could not read whole, or whose answer carries no launch-blocker
//! field, refuses `launch-blocked-unread`, before any path holder is judged
//! or any record is written. A first launch can ship with the sole lane
//! carrying every blocker if that lane is still before its review.
//!
//! A launch is bound before its item is read: its checkout (`mail_root`)
//! is of the fleet's repository, the one the fleet file sits in, by git
//! common directory or by the `owner/name` both origins name, or of one
//! the fleet's `ORCH_CONNECTED_REPOS` lists; any other refuses
//! `overseer-foreign`, and a binding that cannot be read `overseer-unjudged`.
//! For a local launch the executor's checkout names the fleet repository
//! even when the fleet file is elsewhere. A retained local checkout must
//! belong to the phase's independent Git registration. The relaunch keeps
//! its recorded tracker and repository where the request names none. Its
//! touched set and Ancestor gate stand from its first
//! admission. Its recorded append-only scope can grow with the request
//! when its touched set meets current holders ([`relaunch_held`]).
//! A `github` item of another repository than the checkout's,
//! or a `linear` item of another team than the fleet's `LINEAR_TEAM` on
//! the fleet's own repository, refuses `item-foreign`, and a repository or
//! team that cannot be resolved `item-repo-unresolved`.

use agent_runtime::confine::{self, Answer as Confinement};
use agent_runtime::harness::Harness;
use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::record::{self, Document, Locking};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use agent_runtime::host;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::occupancy::{self, ChargeReason, Host};
use super::{lane_at, lane_doc_mut, lanes};
use crate::error::{Error, Result};
use crate::marker::{self, Checkout};
use crate::settings::{Delivery, Settings};
use crate::state::{
    self, Carried, CheckoutProjection, Lane, LaneMembers, LanePaths, LaneStatus, NarrowedPaths,
    PATHS_ADMITTED_AT, PathInput, Record, StageKind,
};
use crate::verify::wire::{Nullable, Pull, PullFile};
use crate::verify::{Answer, Gh};
use crate::watch::security;
use agent_runtime::journal::{Env, intents};

const NARROWED_PUBLICATION: &str = "paths_narrowed_publication";

/// The item as its tracker reports it: the body the Location paths are
/// read from, and what eligibility is judged on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemRead {
    pub body: String,
    pub labels: Vec<String>,
    pub children: usize,
    pub uuid: Option<String>,
    /// The review audit's in-PR bundle root, the one container launched
    /// (`skill-rules.md` § Containers; the linear package's `in_pr_bundle`).
    pub in_pr_bundle: bool,
    /// Linear identified this issue as the projection of an owner ask.
    pub owner_ask: bool,
    /// The container the item sits under, where the tracker reports one.
    pub parent_id: Option<String>,
    /// The items that block this one's launch as the tracker judges them
    /// (the linear package's `blocked_by_launch`, read under the safe bundle
    /// format this runtime asks for by name); `None` where the answer
    /// carries no such field, which is no judgement: the gate refuses on it
    /// rather than reading no blocker.
    pub blocked_by_launch: Option<Vec<String>>,
}

struct TrackerItem {
    item: ItemRead,
    state: Option<TrackerState>,
}

enum TrackerState {
    Linear {
        name: String,
        kind: String,
        policy: Nullable<LinearLaunchPolicy>,
    },
    Github(String),
}

/// A diff range the change-scope paths are read over,
/// each end a revision the checkout resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeRange {
    pub base: String,
    pub head: String,
}

/// The programs the admission reads through, from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clis {
    /// The linear package's CLI.
    pub tracker: PathBuf,
    /// GitHub's CLI, for an `issue-N` item.
    pub gh: PathBuf,
    /// The change-scope package's path reader, `harness-only`.
    pub scope_paths: PathBuf,
    /// The github package's repository resolver ([`crate::repo::resolver`]).
    pub resolver: PathBuf,
    /// The orch package's scripts directory, which a provider read carries
    /// ([`crate::watch::overseer::scripts_dir`]).
    pub scripts: PathBuf,
}

/// Why a read answered nothing: the cause the refusal carries.
pub type ReadFailure = String;

/// One open same-repository pull request: what names it a lane's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenPull {
    pub number: u64,
    /// Its head branch, `head.ref`.
    pub branch: String,
    pub body: Nullable<String>,
    dependabot: bool,
    /// The detail's count, used to check the completeness of its files list.
    changed_files: Option<u64>,
}

/// The open pull requests of one repository, with the `owner/name` they
/// were read from.
pub(super) struct OpenPulls {
    pub repo: String,
    pub pulls: Vec<OpenPull>,
}

/// Why the pull requests could not be read: which read (`repo`, `pulls`,
/// `pull`), the repository as named (the slug, or the checkout it
/// was to be read from) and the cause.
#[derive(Clone)]
pub(super) struct PullsFailure {
    pub read: &'static str,
    pub repo: String,
    pub cause: String,
}

impl PullsFailure {
    fn for_item(self, item: &str) -> Error {
        Error::HoldersUnreadable {
            item: item.to_owned(),
            repo: self.repo,
            read: self.read,
            cause: self.cause,
        }
    }
}

/// The open list the heartbeat displays and hands to launch admission.
#[derive(Deserialize)]
pub(crate) struct ListedPull {
    pub(crate) updated_at: Option<String>,
    #[serde(flatten)]
    pub(crate) pull: Pull,
}

type Observed<T, E = ReadFailure> = std::result::Result<Rc<T>, E>;
type Cache<K, T, E = ReadFailure> = RefCell<BTreeMap<K, Observed<T, E>>>;

type TrackerItemKey = (String, String, Option<String>);
type HostedBranchKey = (String, Option<String>, Option<String>, Option<String>);

fn observe<K: Ord, T, E: Clone>(
    cache: Option<&Cache<K, T, E>>,
    key: impl FnOnce() -> K,
    read: impl FnOnce() -> std::result::Result<T, E>,
) -> Observed<T, E> {
    match cache {
        Some(cache) => cache
            .borrow_mut()
            .entry(key())
            .or_insert_with(|| read().map(Rc::new))
            .clone(),
        None => read().map(Rc::new),
    }
}

/// Shared admission observations from one heartbeat. The current tracker
/// facts are read once per key. The locked launch reads anew.
#[derive(Default)]
pub(crate) struct HeartbeatReads {
    linear_quota_held: bool,
    listings: Cache<String, Vec<ListedPull>>,
    pulls: Cache<String, OpenPulls, PullsFailure>,
    files: Cache<(String, u64), Vec<String>>,
    checkouts: Cache<PathBuf, Option<Repository>>,
    repos: Cache<PathBuf, String>,
    teams: Cache<String, String>,
    legacy_roles: Cache<(), crate::watch::tracker::WorkflowRoles>,
    asks: Cache<(), Vec<crate::mailbox::Envelope>>,
    items: Cache<TrackerItemKey, TrackerItem>,
    triage_decisions: Cache<PathBuf, Option<Value>>,
    branches: Cache<HostedBranchKey, BranchChange, BranchUnread>,
    security_fixes: Cache<String, security::LiveFixes, &'static str>,
}

impl HeartbeatReads {
    pub(crate) fn new(linear_quota_held: bool) -> Self {
        Self {
            linear_quota_held,
            ..Self::default()
        }
    }

    pub(crate) fn listing(&self, gh: &Path, repo: &str) -> Observed<Vec<ListedPull>> {
        observe(
            Some(&self.listings),
            || repo.to_ascii_lowercase(),
            || {
                crate::watch::github::handle(gh)
                    .list("open-pulls", &format!("repos/{repo}/pulls?state=open"))
                    .map_err(|error| format!("{} {error}", error.key()))?
                    .ok_or_else(|| "not-found".to_owned())
            },
        )
    }

    fn open_pulls(&self, clis: &Clis, repo: &str) -> Observed<OpenPulls, PullsFailure> {
        observe(
            Some(&self.pulls),
            || repo.to_ascii_lowercase(),
            || {
                let listed = self.listing(&clis.gh, repo).map_err(|cause| PullsFailure {
                    read: "pulls",
                    repo: repo.to_owned(),
                    cause,
                })?;
                read_open_details(
                    clis,
                    repo,
                    listed.iter().map(|entry| entry.pull.number),
                    OpenPullScope::All,
                )
            },
        )
    }
}

fn require_tracker_read(
    heartbeat: Option<&HeartbeatReads>,
    tracker: &str,
    read: &str,
) -> Result<()> {
    if tracker == "linear" && heartbeat.is_some_and(|reads| reads.linear_quota_held) {
        return Err(agent_runtime::Error::refused("tracker-quota-held", &[("read", read)]).into());
    }
    Ok(())
}

fn item_observation(
    reads: &AdmissionReads,
    heartbeat: Option<&HeartbeatReads>,
    tracker: &str,
    item: &str,
    repo: Option<&str>,
) -> Observed<TrackerItem> {
    let Some(heartbeat) = heartbeat else {
        return (reads.item)(&reads.clis, tracker, item, repo)
            .map(|item| Rc::new(TrackerItem { item, state: None }));
    };
    observe(
        Some(&heartbeat.items),
        || {
            (
                tracker.to_owned(),
                item.to_owned(),
                repo.map(str::to_ascii_lowercase),
            )
        },
        || read_tracker_item(&reads.clis, tracker, item, repo, true),
    )
}

/// The item read, by tracker (`linear` or `github`), item and repository.
pub(super) type ItemReader<'a> =
    Box<dyn Fn(&Clis, &str, &str, Option<&str>) -> std::result::Result<ItemRead, ReadFailure> + 'a>;

/// The changed paths of a range, read in the checkout at the path.
pub(super) type RangeReader<'a> =
    Box<dyn Fn(&Clis, &Path, &ScopeRange) -> std::result::Result<Vec<String>, ReadFailure> + 'a>;

/// The open pull requests of the repository the request names, else of
/// the checkout it names; `None` where it names neither.
pub(super) type PullsReader<'a> = Box<
    dyn Fn(
            &Clis,
            Option<&str>,
            Option<&Path>,
        ) -> std::result::Result<Option<OpenPulls>, PullsFailure>
        + 'a,
>;

/// Why a hosted holder's branch could not be judged: the branch, where the
/// read reached it, and the cause, a stable key first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchUnread {
    pub branch: Option<String>,
    pub cause: String,
}

/// A hosted holder's head as its host reads it, and the paths that commit
/// changes that the repository's default branch does not hold: its
/// unmerged change, both sides of a rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchChange {
    pub branch: String,
    pub head: String,
    pub files: Vec<String>,
}

/// The hosted holder's unmerged change ([`BranchChange`]).
pub(super) type BranchReader<'a> =
    Box<dyn Fn(&Clis, &Lane) -> std::result::Result<BranchChange, BranchUnread> + 'a>;

/// The repository a directory sits in, as git names it: its common
/// directory, resolved, and the `owner/name` its `origin` names on
/// github.com, where it names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Repository {
    pub root: PathBuf,
    pub slug: Option<String>,
}

/// The repository of a directory, `None` for one in no checkout.
pub(super) type CheckoutReader<'a> =
    Box<dyn Fn(&Clis, &Path) -> std::result::Result<Option<Repository>, ReadFailure> + 'a>;

/// The key of the Linear team a key or name names, through the tracker.
pub(super) type TeamReader<'a> =
    Box<dyn Fn(&Clis, &str) -> std::result::Result<String, ReadFailure> + 'a>;

/// The cycle change-scope's launch arm answers, in the checkout, for a
/// requested cycle taken as a floor over the touched paths.
pub(super) type TierReader<'a> = Box<
    dyn Fn(
            &Clis,
            &str,
            &[String],
            &Path,
        ) -> std::result::Result<super::tier::Classified, super::tier::Refused>
        + 'a,
>;

/// The admission's reads a host carries: the programs and the readers
/// over them. A host built without them (the effect and duty
/// entries, which launch no lane) judges a launch that names a source as
/// `touched-unreadable`.
pub(super) struct AdmissionReads<'a> {
    pub clis: Clis,
    pub item: ItemReader<'a>,
    pub range_paths: RangeReader<'a>,
    pub pulls: PullsReader<'a>,
    pub branch: BranchReader<'a>,
    pub checkout: CheckoutReader<'a>,
    pub team_key: TeamReader<'a>,
    pub tier: TierReader<'a>,
}

impl AdmissionReads<'static> {
    /// The production reads through the named programs.
    pub(super) fn through(clis: Clis) -> AdmissionReads<'static> {
        AdmissionReads {
            clis,
            item: Box::new(read_item),
            range_paths: Box::new(|clis: &Clis, dir: &Path, range: &ScopeRange| {
                read_range_paths(&clis.scope_paths, dir, range)
            }),
            pulls: Box::new(read_open_pulls),
            branch: Box::new(read_branch_change),
            checkout: Box::new(read_checkout),
            team_key: Box::new(read_team_key),
            tier: Box::new(read_tier),
        }
    }
}

fn read_tier(
    clis: &Clis,
    requested: &str,
    paths: &[String],
    dir: &Path,
) -> std::result::Result<super::tier::Classified, super::tier::Refused> {
    super::tier::classify(
        &super::tier::arm_cli(&clis.scope_paths),
        &super::tier::ArmInput {
            floors: &[requested],
            paths,
            repo: Some(dir),
            ..super::tier::ArmInput::default()
        },
    )
}

/// Check the cycle a first launch requests against the paths its sources
/// supply, including for a read-only launch. Admit optional companions
/// only where they fit the requested cycle.
pub(super) fn tier_judged(
    item: &str,
    requested: Option<&str>,
    admission: &mut Judged,
    dir: &Path,
    host: &Host,
) -> Result<()> {
    if let Some(requested) = requested
        && let Some(judged) = wider_cycle(item, requested, &admission.classified, dir, host)?
    {
        let cause = judged.cause.split(' ').next().unwrap_or_default();
        return Err(Error::from(agent_runtime::Error::refused(
            "tier-narrower",
            &[
                ("item", item),
                ("requested", requested),
                ("judged", judged.cycle.word()),
                ("cause", cause),
            ],
        )));
    }
    admission.admit_companions(item, requested, dir, host);
    Ok(())
}

/// The cycle the tier arm judges over `touched` where it is wider than
/// `requested`, `None` where `requested` stands; an arm that could not
/// answer refuses `tier-unjudged`.
fn wider_cycle(
    item: &str,
    requested: &str,
    touched: &[String],
    dir: &Path,
    host: &Host,
) -> Result<Option<super::tier::Classified>> {
    if touched.is_empty() || requested == super::tier::Cycle::Standard.word() {
        return Ok(None);
    }
    let unjudged = |cause: &str| {
        Error::from(agent_runtime::Error::refused(
            "tier-unjudged",
            &[("item", item), ("requested", requested), ("cause", cause)],
        ))
    };
    let reads = host
        .admission
        .as_ref()
        .ok_or_else(|| unjudged("admission-reads-unavailable"))?;
    let judged =
        (reads.tier)(&reads.clis, requested, touched, dir).map_err(|r| unjudged(&r.cause))?;
    Ok((judged.cycle.word() != requested).then_some(judged))
}

/// Record the paths a lane adds, release paths from its admission, or hand
/// an item the lane carries back to the launch queue. Without
/// `remove_paths` or `unjoin`, the request reads the union of its sources
/// and `paths`. A stopped or parked lane that yields meets the holders of
/// that set at relaunch. Other additions meet them before recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdmitPaths {
    pub item: String,
    #[serde(default)]
    pub tracker: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    /// The paths added, judged as touched.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Release these repository-relative names from a lane's admission.
    /// This request takes no paths or sources to add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_paths: Option<Vec<String>>,
    /// Hand this item, which the lane carries and has confirmed it never
    /// started, back to the launch queue. This request takes nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unjoin: Option<String>,
    #[serde(default)]
    pub brief_file: Option<PathBuf>,
    /// The checkout the change-scope paths are read in.
    #[serde(default)]
    pub repo_dir: Option<PathBuf>,
    #[serde(default)]
    pub scope_range: Option<ScopeRange>,
    #[serde(default)]
    pub in_scope: Vec<String>,
}

/// What one `admit-paths` request asks, decided once from the fields it
/// names: a hand-back (`unjoin`), a release (`remove_paths`), else an
/// addition.
enum AdmitMode<'r> {
    Add,
    Narrow(&'r [String]),
    Unjoin(&'r str),
}

impl AdmitPaths {
    /// The request's mode. A release or a hand-back names nothing beside
    /// its own field, `item` and `repo`; any other field refuses its mode's
    /// key with `mixed-request`. A request naming both takes the hand-back.
    fn mode(&self) -> Result<AdmitMode<'_>> {
        let named = [
            ("paths", !self.paths.is_empty()),
            ("remove_paths", self.remove_paths.is_some()),
            ("unjoin", self.unjoin.is_some()),
            ("tracker", self.tracker.is_some()),
            ("brief_file", self.brief_file.is_some()),
            ("repo_dir", self.repo_dir.is_some()),
            ("scope_range", self.scope_range.is_some()),
            ("in_scope", !self.in_scope.is_empty()),
        ];
        let (mode, own, refusal) = match (&self.unjoin, &self.remove_paths) {
            (Some(carried), _) => (
                AdmitMode::Unjoin(carried),
                "unjoin",
                agent_runtime::Error::refused(
                    "admit-unjoin",
                    &[
                        ("item", &self.item),
                        ("carried", carried),
                        ("cause", "mixed-request"),
                    ],
                ),
            ),
            (None, Some(removed)) => (
                AdmitMode::Narrow(removed),
                "remove_paths",
                agent_runtime::Error::refused(
                    "admit-narrow",
                    &[("item", &self.item), ("cause", "mixed-request")],
                ),
            ),
            (None, None) => return Ok(AdmitMode::Add),
        };
        if named.iter().any(|(field, set)| *set && *field != own) {
            return Err(Error::from(refusal));
        }
        Ok(mode)
    }
}

/// The judgement, and the lane record as written where one stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathsAdmitted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Box<Lane>>,
    /// Checkout includes retained for callers that read the older reply.
    pub touched: Vec<String>,
    /// The complete checkout edit bound to forward to a bounded lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_paths: Option<NarrowedPaths>,
    pub in_scope: Vec<String>,
    /// Whether the resulting set was recorded on the lane.
    pub recorded: bool,
}

/// What one judgement reads: the launch's or the added paths' inputs.
#[derive(Clone, Copy)]
pub(super) struct Admission<'r> {
    pub item: &'r str,
    pub tracker: Option<&'r str>,
    pub repo: Option<&'r str>,
    pub brief_file: Option<&'r Path>,
    pub repo_dir: Option<&'r Path>,
    pub scope_range: Option<&'r ScopeRange>,
    pub in_scope: &'r [String],
    /// The paths the request adds to the touched set.
    pub paths: &'r [String],
    pub launch: Launch<'r>,
    /// A local launch and, if it retains an active phase, that phase's row.
    pub local: Option<LocalLaunch<'r>>,
    /// The lane changes no repository file, as its launch enforces: it
    /// touches no path and is not held on its item's launch blockers.
    pub read_only: bool,
    /// The read-only inputs shared by this heartbeat, where it is the caller.
    pub heartbeat: Option<&'r HeartbeatReads>,
    pub alert_verdicts: &'r [Value],
    pub triage_decisions: Option<&'r Value>,
}

#[derive(Clone, Copy)]
pub(super) enum LocalLaunch<'r> {
    First,
    Retained(&'r Lane),
}

/// What the judged set is to the fleet, which decides what a live holder
/// of a shared path does to it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Launch<'r> {
    /// A first launch, from the checkout it runs in, bound to the fleet's
    /// repository before anything is read: it may join its blockers' carrier.
    First(&'r Path),
    /// A recorded lane's relaunch, bound on its own ([`bound`]): it carries
    /// its own record's work, so it never joins another lane.
    Relaunch(PathSet<'r>),
    /// Paths a running lane adds, bound when it was admitted.
    Added,
    /// The heartbeat rechecks normalized paths as an addition.
    RefusedPaths,
    /// Paths recorded for a stopped or parked lane while it yields.
    BeforeRelaunch,
}

impl<'r> Admission<'r> {
    /// The checkout a first launch runs in; none for any other judgement.
    fn checkout(&self) -> Option<&'r Path> {
        match self.launch {
            Launch::First(checkout) => Some(checkout),
            Launch::Relaunch(_) | Launch::Added | Launch::RefusedPaths | Launch::BeforeRelaunch => {
                None
            }
        }
    }

    fn requested_scope(&self) -> Result<Vec<String>> {
        LanePaths::read(self.in_scope, self.checkout(), PathInput::Request).map_err(|cause| {
            Error::TouchedUnreadable {
                item: self.item.to_owned(),
                read: "in-scope",
                cause,
            }
        })
    }
}

/// What the judge answers when it admits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Judged {
    /// The paths the lane holds, including available test companions on a
    /// first writing launch. A read-only lane holds none.
    pub touched: Vec<String>,
    checkout_paths: Vec<String>,
    /// The sources' paths the tier classifies, whatever the lane writes.
    classified: Vec<String>,
    /// Available test companions awaiting the first launch's or carrier's tier.
    companions: Vec<String>,
    pub in_scope: Vec<String>,
    /// The running lane a first launch joins in place of opening its own.
    pub join: Option<Join>,
    /// The launch checkout's canonical common git folder, as the binding
    /// read it; `None` where no checkout was read.
    pub checkout_common: Option<PathBuf>,
}

impl Judged {
    fn admit_companions(&mut self, item: &str, tier: Option<&str>, dir: &Path, host: &Host) {
        if self.companions.is_empty() {
            return;
        }
        if let Some(tier) = tier {
            // The launch arm takes the widest class of its path inputs.
            // If the batch is too wide, retain the paths that fit on their own.
            match wider_cycle(
                item,
                tier,
                &LanePaths::identities(&self.companions),
                dir,
                host,
            ) {
                Ok(None) => {}
                Ok(Some(_)) if self.companions.len() > 1 => {
                    self.companions.retain(|path| {
                        matches!(
                            wider_cycle(item, tier, &[LanePaths::canonical(path)], dir, host),
                            Ok(None)
                        )
                    });
                }
                Ok(Some(_)) | Err(_) => self.companions.clear(),
            }
        }
        if !self.companions.is_empty() {
            self.checkout_paths = union(&self.checkout_paths, &self.companions);
            self.touched = LanePaths::identities(&self.checkout_paths);
            self.companions.clear();
        }
    }
}

/// A live lane before its review that a first launch ships with, at its
/// index among the judged lanes, and the launch blockers it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Join {
    pub holder: usize,
    blockers: Vec<String>,
}

enum Tie<'a> {
    File(&'a str),
    Blockers(&'a [String]),
}

impl Tie<'_> {
    /// The field a refusal names the tie by, so the overseer sees what
    /// holds the launch without searching the fleet for it.
    fn field(&self) -> (&'static str, String) {
        match self {
            Tie::File(file) => ("file", (*file).to_owned()),
            Tie::Blockers(blockers) => ("blockers", blockers.join(",")),
        }
    }
}

/// The `join-unreachable` refusal of `item` by a holder whose stage and
/// mailbox are on its host (`route`): the tie, the holder and the route,
/// then whatever the head verdict adds.
fn join_unreachable(
    item: &str,
    tie: &Tie<'_>,
    holder: &str,
    route: &str,
    verdict: &[(&str, &str)],
) -> Error {
    let (key, value) = tie.field();
    let mut fields = vec![
        ("item", item),
        (key, value.as_str()),
        ("holder", holder),
        ("route", route),
    ];
    fields.extend_from_slice(verdict);
    Error::from(agent_runtime::Error::refused("join-unreachable", &fields))
}

impl Join {
    fn refusal(&self, item: &str) -> Error {
        Error::LaunchBlocked {
            item: item.to_owned(),
            blockers: self.blockers.clone(),
        }
    }
}

/// Paths the overlap never counts: the changelog fragments every lane
/// adds beside its own.
const UNCOUNTED_PREFIX: &str = "changelog.d/";

/// One node of a `parent_id` chain as a walk reads it: its launch
/// blockers (`None` where its read carries no such field) and its parent.
pub(crate) struct ChainNode {
    pub blocked_by_launch: Option<Vec<String>>,
    pub parent_id: Option<String>,
}

/// A chain read to its end: the launch blockers of the item and every
/// ancestor reached, and those ancestors, nearest first.
pub(crate) struct Chain {
    pub blockers: BTreeSet<String>,
    pub ancestors: Vec<String>,
}

/// The chain above `item`, whose own node is `first`, each ancestor read
/// through `read`. `Ok(None)` from `read` ends the chain at a node its
/// reader does not hold. A node with no launch-blocker field, a parent the
/// walk already read, or a failed read refuses `(node, cause)`.
pub(crate) fn chain(
    item: &str,
    first: ChainNode,
    mut read: impl FnMut(&str) -> std::result::Result<Option<ChainNode>, ReadFailure>,
) -> std::result::Result<Chain, (String, String)> {
    let mut blockers: BTreeSet<String> = BTreeSet::new();
    let mut ancestors = Vec::new();
    let mut seen: BTreeSet<String> = [item.to_owned()].into();
    let mut current = first;
    let mut current_id = item.to_owned();
    loop {
        match current.blocked_by_launch {
            Some(judged) => blockers.extend(judged),
            None => return Err((current_id, "blocked-by-launch-missing".to_owned())),
        }
        let Some(parent) = current.parent_id.filter(|p| !p.is_empty()) else {
            break;
        };
        if !seen.insert(parent.clone()) {
            return Err((parent, "chain-repeats".to_owned()));
        }
        current = match read(&parent).map_err(|cause| (parent.clone(), cause))? {
            Some(node) => node,
            None => break,
        };
        ancestors.push(parent.clone());
        current_id = parent;
    }
    Ok(Chain {
        blockers,
        ancestors,
    })
}

fn node_of(read: &ItemRead) -> ChainNode {
    ChainNode {
        blocked_by_launch: read.blocked_by_launch.clone(),
        parent_id: read.parent_id.clone(),
    }
}

/// The launch blockers of `item` and of every container ancestor up its
/// `parent_id` chain, each ancestor read through `reader`: a chain read
/// whole with none passes; a blocker on it refuses `launch-blocked` with
/// the blockers sorted, once each; a node whose read fails, whose answer
/// names no launch blockers (a formatter without the field), or whose
/// parent is an item already read refuses `launch-blocked-unread` naming
/// it.
fn launch_blockers(
    item: &str,
    read: &ItemRead,
    mut reader: impl FnMut(&str) -> Observed<TrackerItem>,
) -> Result<()> {
    let chain = chain(item, node_of(read), |parent| {
        reader(parent).map(|r| Some(node_of(&r.item)))
    })
    .map_err(|(read, cause)| Error::LaunchBlockedUnread {
        item: item.to_owned(),
        read,
        cause,
    })?;
    if chain.blockers.is_empty() {
        return Ok(());
    }
    Err(Error::LaunchBlocked {
        item: item.to_owned(),
        blockers: chain.blockers.into_iter().collect(),
    })
}

/// A human can move a projected issue to Done before its mailbox answer
/// settles. A confirmed relation still holds while the origin's ask is open.
fn owner_ask_blockers(
    settings: Option<&Settings>,
    item: &str,
    read: &ItemRead,
    ancestors: &[(String, Option<String>)],
    heartbeat: Option<&HeartbeatReads>,
) -> Result<()> {
    let Some(settings) = settings.filter(|s| s.reads.owner_asks.selected()) else {
        return Ok(());
    };
    let unread = |read: &str, cause: String| Error::LaunchBlockedUnread {
        item: item.to_owned(),
        read: read.to_owned(),
        cause,
    };
    let uuids = std::iter::once((item, read.uuid.as_deref()))
        .chain(
            ancestors
                .iter()
                .map(|(id, uuid)| (id.as_str(), uuid.as_deref())),
        )
        .map(|(id, uuid)| {
            uuid.filter(|uuid| !uuid.is_empty())
                .ok_or_else(|| unread(id, "issue-uuid-missing".to_owned()))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let asks = observe(
        heartbeat.map(|pass| &pass.asks),
        || (),
        || {
            let reach = crate::effects::fleet_mailbox(settings);
            crate::mailbox::Mailbox::new(reach.mail_program)
                .pending_owner_asks(&reach.mail_root)
                .map_err(|cause| cause.to_string())
        },
    )
    .map_err(|cause| unread("owner-mailbox", cause))?;
    let blockers: BTreeSet<_> = asks
        .iter()
        .filter_map(|ask| ask.owner_projection_binding())
        .filter(|binding| {
            binding
                .relations
                .iter()
                .any(|r| uuids.contains(r.issue_id.as_str()))
        })
        .map(|binding| binding.identifier.clone())
        .collect();
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(Error::LaunchBlocked {
            item: item.to_owned(),
            blockers: blockers.into_iter().collect(),
        })
    }
}

/// The label that makes an item a container whatever its children.
pub(crate) const MULTI_LABEL: &str = "agent:multi";

/// The cause word of a container the launch refuses, or none: an in-PR
/// bundle root is the one container launched (`skill-rules.md` §
/// Containers).
pub(crate) fn container_cause(
    in_pr_bundle: bool,
    has_children: bool,
    labels: &[String],
) -> std::result::Result<(), &'static str> {
    if in_pr_bundle {
        return Ok(());
    }
    if has_children {
        return Err("parent-with-children");
    }
    if labels.iter().any(|l| l == MULTI_LABEL) {
        return Err("agent-multi");
    }
    Ok(())
}

fn refuse_owner_ask(item: &str, read: &ItemRead) -> Result<()> {
    if read.owner_ask {
        return Err(Error::ItemIneligible {
            item: item.to_owned(),
            cause: "owner-ask",
        });
    }
    Ok(())
}

/// The cause word a container refusal carries.
fn eligibility(item: &ItemRead) -> std::result::Result<(), &'static str> {
    container_cause(item.in_pr_bundle, item.children > 0, &item.labels)
}

/// The GitHub label both admission and the owner report recognize as a hold.
pub(crate) fn is_github_blocked_label(label: &str) -> bool {
    label == "blocked"
}

/// The queue's live tracker eligibility, shared by its first-launch and
/// relaunch reads. Full requests retain their callers' selection contract.
fn queued_eligibility(
    key: &str,
    item: &TrackerItem,
    reads: &AdmissionReads,
    heartbeat: Option<&HeartbeatReads>,
) -> Result<()> {
    let Some(heartbeat) = heartbeat else {
        return Ok(());
    };
    let unread = |read, cause| Error::TouchedUnreadable {
        item: key.to_owned(),
        read,
        cause,
    };
    let labels = &item.item.labels;
    let reason = match &item.state {
        Some(TrackerState::Linear { name, kind, policy })
            if !name.is_empty() && !kind.is_empty() =>
        {
            if crate::watch::tracker::finished(kind) {
                Some("selection-terminal")
            } else if kind == "triage" {
                Some("selection-triage")
            } else {
                let legacy_roles;
                let (blocked_label, verifying) = match policy {
                    Nullable::Present(policy) => (policy.blocked_label.as_str(), policy.verifying),
                    Nullable::Null => {
                        return Err(unread("item", "linear-launch-policy-unread".to_owned()));
                    }
                    Nullable::Absent => {
                        // Keep providers that omit launch_policy working until the next kendex major.
                        static WARN: std::sync::Once = std::sync::Once::new();
                        WARN.call_once(|| {
                            let _ = std::io::Write::write_all(
                                &mut std::io::stderr(),
                                b"orch-runtime: legacy-linear-launch-policy: update the Linear CLI used by OVERSEE_WATCH_TRACKER to one that reports launch_policy\n",
                            );
                        });
                        legacy_roles = observe(
                            Some(&heartbeat.legacy_roles),
                            || (),
                            || {
                                let bytes = read_stdout(
                                    "linear",
                                    &reads.clis.tracker,
                                    "workflow-roles",
                                    &crate::watch::tracker::WORKFLOW_ROLES,
                                )?;
                                serde_json::from_slice(&bytes)
                                    .map_err(|error| format!("workflow-roles: {error}"))
                            },
                        )
                        .map_err(|cause| unread("workflow-roles", cause))?;
                        (
                            legacy_roles.labels.blocked.as_str(),
                            kind == "started" && *name == legacy_roles.states.verifying,
                        )
                    }
                };
                if verifying {
                    Some("selection-verifying")
                } else if item
                    .item
                    .blocked_by_launch
                    .as_ref()
                    .is_some_and(Vec::is_empty)
                    && labels.iter().any(|label| label == blocked_label)
                {
                    Some("selection-blocked")
                } else {
                    None
                }
            }
        }
        Some(TrackerState::Github(state)) if matches!(state.as_str(), "CLOSED" | "MERGED") => {
            Some("selection-terminal")
        }
        Some(TrackerState::Github(state)) if state == "OPEN" => labels
            .iter()
            .any(|label| is_github_blocked_label(label))
            .then_some("selection-blocked"),
        _ => return Err(unread("item", "tracker-state-unread".to_owned())),
    };
    match reason {
        Some(cause) => Err(Error::ItemIneligible {
            item: key.to_owned(),
            cause,
        }),
        None => Ok(()),
    }
}

/// Whether `line` is a Location header:
/// optional bullet, optional emphasis marks, `Location`, emphasis marks, a
/// colon.
pub(super) fn is_location_line(line: &str) -> bool {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix(['-', '*', '+'])
        && after.starts_with(char::is_whitespace)
    {
        rest = after.trim_start();
    }
    let rest = rest.trim_start_matches(['*', '_']);
    let Some(rest) = rest.strip_prefix("Location") else {
        return false;
    };
    rest.trim_start_matches(['*', '_'])
        .trim_start()
        .starts_with(':')
}

#[derive(Clone, Copy)]
enum PathSource {
    Location,
    Brief,
}

/// A brief can name a path for reference. Read the direct instruction
/// and KEN-5910's reported wording, "holds PATH; ..., do not edit it",
/// within the prose next to that mention.
fn do_not_edit(before: &str, after: &str) -> bool {
    let before = before.to_ascii_lowercase();
    if before
        .split_whitespace()
        .rev()
        .take(3)
        .eq(["edit", "not", "do"])
    {
        return true;
    }
    before.split_whitespace().next_back() == Some("holds")
        && after
            .split(['`', '\n', '.', '!', '?'])
            .next()
            .and_then(|sentence| sentence.rsplit([';', ',']).next())
            .is_some_and(|clause| clause.trim().eq_ignore_ascii_case("do not edit it"))
}

/// Backticked path tokens less any line suffix. Location lists with
/// whitespace reach the path reader for a pattern diagnostic.
fn ticks(text: &str, source: PathSource) -> Vec<(&str, bool)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let before = &rest[..open];
        let after = &rest[open + 1..];
        let Some(close) = after.find('`') else {
            break;
        };
        let token = &after[..close];
        rest = &after[close + 1..];
        let location_list = matches!(source, PathSource::Location)
            && token.split_once('{').is_some_and(|(prefix, rest)| {
                rest.contains(',')
                    && prefix.chars().all(|ch| {
                        ch.is_ascii_alphanumeric()
                            || matches!(ch, '/' | '.' | '_' | '-' | '[' | ']')
                    })
            });
        if token.is_empty()
            || (token.chars().any(char::is_whitespace) && !location_list)
            || (matches!(source, PathSource::Brief) && do_not_edit(before, rest))
        {
            continue;
        }
        let introducer = before
            .split_whitespace()
            .next_back()
            .map(|word| word.trim_start_matches('('));
        let reference = matches!(
            introducer,
            Some("its" | "their" | "the" | "and" | "with" | "plus")
        ) && rest
            .trim_start()
            .split(|ch: char| !ch.is_ascii_alphabetic() && ch != '-')
            .next()
            .is_some_and(|word| matches!(word, "render" | "renders"));
        found.push((without_line_suffix(token), reference));
    }
    found
}

/// `token` less a trailing `:N` or `:N-M`.
fn without_line_suffix(token: &str) -> &str {
    let Some((head, tail)) = token.rsplit_once(':') else {
        return token;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_lines = match tail.split_once('-') {
        Some((from, to)) => digits(from) && digits(to),
        None => digits(tail),
    };
    if is_lines && !head.is_empty() {
        head
    } else {
        token
    }
}

/// The paths the body's Location lines name, each line read by
/// [`named_paths`]. A Location line naming no path is unread (`location`).
fn location_checkout(body: &str, root: Option<&Path>) -> std::result::Result<Vec<String>, String> {
    let mut located = false;
    let mut paths = Vec::new();
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if is_location_line(line) {
            located = true;
            paths.extend(named_paths(line, PathSource::Location, root)?);
        }
    }
    if located && paths.is_empty() {
        return Err("location".to_owned());
    }
    Ok(LanePaths::combine(paths))
}

fn location_paths(body: &str, root: Option<&Path>) -> std::result::Result<Vec<String>, String> {
    Ok(LanePaths::identities(&location_checkout(body, root)?))
}

/// The paths `text` names: its backticked tokens that read as a path
/// ([`is_path`]). Item text names files in prose beside flags and function
/// names, so the form is the rule; the touched set reaches change-scope
/// as `--path` values, which refuses one that reads as an option.
fn named_paths(
    text: &str,
    source: PathSource,
    root: Option<&Path>,
) -> std::result::Result<Vec<String>, String> {
    let mut paths = Vec::new();
    let mut render_reference = false;
    for (token, reference) in ticks(text, source) {
        if !is_path(token) {
            continue;
        }
        let parts = token.split('/').filter(|part| !matches!(*part, "" | "."));
        let input = match source {
            PathSource::Brief
                if parts
                    .clone()
                    .next()
                    .is_some_and(|part| part.contains(['*', '?'])) =>
            {
                continue;
            }
            PathSource::Brief => PathInput::Brief,
            PathSource::Location => PathInput::Location,
        };
        let path = LanePaths::read_checkout_one(token, root, input)?;
        let render_root = parts.clone().eq([".agents", "skills"]);
        let bare_agents = parts.eq([".agents"]);
        if reference && (render_root || bare_agents) {
            render_reference = true;
        } else if bare_agents {
            paths.push(format!("{}/", LanePaths::RENDERS));
        } else {
            paths.extend(path);
        }
    }
    if render_reference {
        let renders: Vec<_> = paths
            .iter()
            .filter_map(|path| LanePaths::render(path))
            .collect();
        if renders.is_empty()
            && !paths
                .iter()
                .any(|path| LanePaths::physical_covers(LanePaths::RENDERS, path))
        {
            paths.push(format!("{}/", LanePaths::RENDERS));
        } else {
            paths.extend(renders);
        }
    }
    Ok(paths)
}

/// Whether a backticked token reads as a path: one holding a `/`, less a
/// URL, or a file name with an extension (`Cargo.lock`, `.gitignore`), and
/// never an option word.
fn is_path(token: &str) -> bool {
    if token.starts_with('-') || token.contains("://") {
        return false;
    }
    if token.contains('/') {
        return true;
    }
    let name_chars = token.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@' | '{' | '}' | ',')
    });
    let extension = token.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.starts_with(|c: char| c.is_ascii_alphabetic())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    name_chars && extension
}

/// The touched set: the body's Location paths, the brief's edit paths, the
/// range's changed paths and the paths added, `changelog.d/` left out in
/// either spelling, read in `root`, the checkout it is recorded for
/// ([`LanePaths::read`]). The admission judges holders over it and the tier
/// classifies it, so both read one set from the same inputs. A Location
/// line naming no path is unread (`location`).
pub(super) fn touched(
    root: Option<&Path>,
    body: Option<&str>,
    brief: Option<&str>,
    range: &[String],
    added: &[String],
) -> std::result::Result<Vec<String>, String> {
    Ok(LanePaths::identities(&checkout_touched(
        root, body, brief, range, added,
    )?))
}

fn checkout_touched(
    root: Option<&Path>,
    body: Option<&str>,
    brief: Option<&str>,
    range: &[String],
    added: &[String],
) -> std::result::Result<Vec<String>, String> {
    let mut touched = Vec::new();
    if let Some(body) = body {
        touched.extend(location_checkout(body, root)?);
    }
    if let Some(brief) = brief {
        touched.extend(named_paths(brief, PathSource::Brief, root)?);
    }
    touched.extend(LanePaths::read_checkout(range, root, PathInput::Request)?);
    touched.extend(LanePaths::read_checkout(added, root, PathInput::Request)?);
    touched.retain(|p| !covers(UNCOUNTED_PREFIX, p));
    Ok(LanePaths::combine(touched))
}

/// Whether `a` and `b` name one file: the same path, or one a path under
/// the other. The rule reads the strings alone, a trailing `/` aside, so a
/// folder entry with or without its `/` holds the files under it wherever
/// the folder stands: on a lane's host only, as a submodule's gitlink, or
/// replacing a file another holder names.
fn meets(a: &str, b: &str) -> bool {
    covers(a, b) || covers(b, a)
}

/// Whether an in-scope entry `scope` covers `file`: the same path, or
/// `file` under it, by [`meets`]'s string rule.
///
/// The lane applies this rule to tracked repository files and new files it
/// plans to commit. Git-ignored scratch writes such as the close-out copy to
/// `tmp/cycle-state/` need no admission. Close-out also needs no admission to
/// archive the worktree's `tmp/` to the configured archive root.
fn covers(scope: &str, file: &str) -> bool {
    LanePaths::covers(scope, file)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PathSet<'a> {
    include: &'a [String],
    exclude: &'a [String],
    unresolved: &'a [String],
}

impl<'a> PathSet<'a> {
    fn included(include: &'a [String]) -> Self {
        Self {
            include,
            exclude: &[],
            unresolved: &[],
        }
    }

    fn exclusions(self) -> impl Iterator<Item = &'a str> {
        self.exclude.iter().map(String::as_str)
    }

    // A separately admitted descendant can restore part of a release.
    fn excludes(self, entry: &str, file: &str) -> bool {
        LanePaths::excluded(entry, file, self.exclude, covers)
    }

    fn covers(self, file: &str) -> bool {
        self.entries().any(|(entry, unresolved)| {
            covers(entry, file) && (unresolved || !self.excludes(entry, file))
        })
    }

    fn entries(self) -> impl Iterator<Item = (&'a str, bool)> {
        self.include
            .iter()
            .map(|entry| (entry.as_str(), false))
            .chain(self.unresolved.iter().map(|entry| (entry.as_str(), true)))
    }
}

impl<'a> From<&'a Lane> for PathSet<'a> {
    fn from(lane: &'a Lane) -> Self {
        Self {
            include: lane.touched_paths().unwrap_or_default(),
            exclude: lane.touched_excluded().unwrap_or_default(),
            unresolved: &[],
        }
    }
}

impl<'a> PathSet<'a> {
    fn overlap(lane: &'a Lane) -> Self {
        Self {
            unresolved: lane.unresolved_paths(),
            ..Self::from(lane)
        }
    }
}

fn shared_name<'a>(a: &'a str, b: &'a str) -> Option<&'a str> {
    match (covers(a, b), covers(b, a)) {
        (true, false) => Some(b),
        (false, true) => Some(a),
        (true, true) => Some(if b.ends_with('/') { b } else { a }),
        (false, false) => None,
    }
}

/// The paths `a` and `b` share outside the scope and any prior hold, each
/// the longer of its pair, sorted and unique. A released name uses the
/// same coverage rule as an included name, so both lanes cannot claim any
/// descendants should the name later become a directory.
fn shared(a: PathSet, b: PathSet, scope: &[String], prior: Option<PathSet>) -> Vec<String> {
    let mut files = BTreeSet::new();
    for (x, unresolved_x) in a.entries() {
        for (y, unresolved_y) in b.entries() {
            if !covers(UNCOUNTED_PREFIX, y)
                && let Some(file) = shared_name(x, y)
                && (unresolved_x || !a.excludes(x, file))
                && (unresolved_y || !b.excludes(y, file))
                && !scope.iter().any(|s| covers(s, file))
                && !prior.is_some_and(|held| held.covers(file))
            {
                files.insert(file.to_owned());
            }
        }
    }
    LanePaths::combine(files)
}

fn rust_test_companions(paths: &[String], scope: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| path.strip_suffix(".rs"))
        .filter(|stem| !stem.ends_with("_tests"))
        .flat_map(|stem| [format!("{stem}_tests.rs"), format!("{stem}_tests/")])
        .filter(|test| {
            !paths.iter().any(|path| covers(path, test))
                && !scope
                    .iter()
                    .any(|entry| meets(entry, &LanePaths::canonical(test)))
        })
        .collect()
}

fn omit_held_companions(companions: &mut Vec<String>, held: PathSet, prior: Option<PathSet>) {
    companions.retain(|path| {
        shared(
            PathSet::included(&[LanePaths::canonical(path)]),
            held,
            &[],
            prior,
        )
        .is_empty()
    });
}

/// Whether a holder record belongs to the request's repository: both name
/// the same one, case apart, or neither names one, the fleet's own.
fn same_repo(lane: &Lane, repo: Option<&str>) -> bool {
    match (lane.repo.as_deref(), repo) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, Some(_)) | (Some(_), None) => false,
    }
}

/// How a holder stands: live blocks, unknown blocks as unreadable,
/// anything else yields.
enum Holding {
    Live,
    Unknown(String),
    Yields,
}

fn holding(lane: &Lane, intents: &[Intent], env: &Env, host: &Host) -> Holding {
    if lane.host.is_some() {
        return if lane.status.in_flight() {
            Holding::Live
        } else {
            Holding::Yields
        };
    }
    let ids = occupancy::read_identities(lane, host);
    let charge = occupancy::lane_charge(
        lane,
        occupancy::launch_open(intents, &lane.item),
        env.now_secs,
        &ids,
    );
    match charge.map(|c| (c.reason, c.cause)) {
        Some((
            ChargeReason::Live
            | ChargeReason::Wake
            | ChargeReason::Preparing
            | ChargeReason::Session,
            _,
        )) => Holding::Live,
        Some((ChargeReason::Unknown, cause)) => Holding::Unknown(cause.unwrap_or_default()),
        Some((ChargeReason::Reservation | ChargeReason::Sandbox, _)) | None => Holding::Yields,
    }
}

/// The branch the holder's item state records, read beside the fleet
/// record: `None` where no item state stands or it names none.
#[allow(
    clippy::disallowed_methods,
    reason = "the admission's one read of a holder's item state, for the branch its obligation names; nothing is written"
)]
pub(crate) fn holder_branch(fleet: &Path, holder: &str) -> Result<Option<String>> {
    let dir = fleet.parent().unwrap_or(Path::new(""));
    let Some(snapshot) = state::load(&state::item_path(dir, holder))? else {
        return Ok(None);
    };
    Ok(snapshot
        .doc
        .get("branch")
        .and_then(Value::as_str)
        .filter(|b| !b.is_empty())
        .map(str::to_owned))
}

/// Whether a lane can hold a path or take a joined item: one of the
/// request's repository, not `done`, and not `read_only`, which ships
/// neither its own change nor a joined one's.
fn holds(lane: &Lane, repo: Option<&str>) -> bool {
    lane.status != LaneStatus::Done && !lane.read_only && same_repo(lane, repo)
}

/// Admission evidence that can travel to a hosted publisher without Git objects.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct SharedPublicationEvidence {
    pub(crate) scope: Vec<String>,
    pub(crate) paths: Option<NarrowedPaths>,
    pub(crate) holders: Vec<SharedPublicationHolder>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SharedPublicationHolder {
    pub(crate) item: String,
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) head: String,
    pub(crate) scope: Vec<String>,
    pub(crate) paths: NarrowedPaths,
}

impl SharedPublicationEvidence {
    /// Decide on the path inside Git's conflict record, retaining the physical
    /// spelling in the refusal and using admission's identity for coverage.
    pub(crate) fn includes(&self, holder: &SharedPublicationHolder, file: &str) -> bool {
        let file = LanePaths::canonical(file);
        let holds = |paths: &NarrowedPaths| {
            PathSet {
                include: &paths.include,
                exclude: &paths.exclude,
                unresolved: &[],
            }
            .covers(&file)
        };
        !covers(UNCOUNTED_PREFIX, &file)
            && holder.scope.iter().any(|scope| covers(scope, &file))
            && self.paths.as_ref().is_some_and(holds)
            && holds(&holder.paths)
    }
}

fn publication_path_set(lane: &Lane) -> Option<NarrowedPaths> {
    Some(NarrowedPaths {
        include: lane.touched_paths()?.to_vec(),
        exclude: lane.touched_excluded().unwrap_or_default().to_vec(),
    })
}

/// Read the live holders sharing scope with the publisher in either direction.
#[allow(
    clippy::disallowed_methods,
    reason = "publication uses the current fleet snapshot and admission's local liveness reader"
)]
pub(crate) fn shared_publication_evidence(
    fleet: &Path,
    item: &str,
    env: &Env,
    verify_publisher: impl FnOnce(&Lane, bool, &[Intent]) -> Result<()>,
    mut read_tip: impl FnMut(
        &Lane,
        &str,
        &[Intent],
    ) -> std::result::Result<Option<(String, String)>, String>,
) -> Result<Option<SharedPublicationEvidence>> {
    let Some(snapshot) = state::load(fleet)? else {
        return Ok(None);
    };
    let lanes = lanes(fleet, &snapshot.doc)?;
    let Some(publisher) = lanes.iter().find(|lane| lane.item == item) else {
        return Ok(None);
    };
    let own_scope = publisher.in_scope.as_deref().unwrap_or_default();
    let publisher_holds = PathSet::overlap(publisher);
    let mut scope = shared(PathSet::included(own_scope), publisher_holds, &[], None);
    let peers = lanes
        .iter()
        .filter(|lane| lane.item != item && holds(lane, publisher.repo.as_deref()));
    let intents = intents(fleet, &snapshot.doc)?;
    let host = Host::kernel();
    let mut candidates = Vec::new();
    for lane in peers {
        let pair = publication_pair_scope(publisher, lane, own_scope);
        if pair.is_empty() {
            continue;
        }
        let live = holding(lane, &intents, env, &host);
        if matches!(live, Holding::Yields) {
            continue;
        }
        scope.extend(pair.iter().cloned());
        candidates.push((lane, pair, live));
    }
    scope.sort_unstable();
    scope.dedup();
    let unread = |holder: &str, cause: &str| {
        Error::from(agent_runtime::Error::refused(
            "push-shared-evidence-unread",
            &[("item", item), ("holder", holder), ("cause", cause)],
        ))
    };
    let unresolved = unresolved_publication_overlap(own_scope, publisher_holds, publisher);
    let scoped = !scope.is_empty()
        || unresolved
        || (!own_scope.is_empty() && publisher.touched_paths().is_none());
    verify_publisher(publisher, scoped, &intents)?;
    if !scoped {
        return Ok(Some(SharedPublicationEvidence::default()));
    }
    let paths =
        publication_path_set(publisher).ok_or_else(|| unread(item, "touched-unrecorded"))?;
    if unresolved || unresolved_publication_overlap(&scope, publisher_holds, publisher) {
        return Err(unread(item, "unresolved-scoped-hold"));
    }
    let mut holders = Vec::new();
    for (lane, pair, live) in candidates {
        let held =
            publication_path_set(lane).ok_or_else(|| unread(&lane.item, "touched-unrecorded"))?;
        if let Holding::Unknown(cause) = live {
            return Err(unread(&lane.item, &cause));
        }
        // A cloud launch claims the lowercase item branch on each fresh launch.
        let branch = if lane.session_channel() {
            lane.item.to_ascii_lowercase()
        } else {
            holder_branch(fleet, &lane.item)?.unwrap_or_else(|| lane.item.to_ascii_lowercase())
        };
        let reference = format!("refs/heads/{branch}");
        if let Some((reference, head)) =
            read_tip(lane, &reference, &intents).map_err(|cause| unread(&lane.item, &cause))?
        {
            if unresolved_publication_overlap(&pair, publisher_holds, lane) {
                return Err(unread(&lane.item, "unresolved-scoped-hold"));
            }
            holders.push(SharedPublicationHolder {
                item: lane.item.clone(),
                reference,
                head,
                scope: pair,
                paths: held,
            });
        }
    }
    Ok(Some(SharedPublicationEvidence {
        scope,
        paths: Some(paths),
        holders,
    }))
}

fn publication_pair_scope(publisher: &Lane, holder: &Lane, own_scope: &[String]) -> Vec<String> {
    let scope: Vec<_> = own_scope
        .iter()
        .chain(holder.in_scope.as_deref().unwrap_or_default())
        .cloned()
        .collect();
    if scope.is_empty() {
        return scope;
    }
    // A missing hold cannot prove disjointness. Select the potential
    // overlap and report the unreadable hold before trying its tip.
    let held = |lane| match Lane::touched_paths(lane) {
        Some(_) => PathSet::overlap(lane),
        None => PathSet::included(&scope),
    };
    publication_scope(&scope, held(publisher), held(holder))
}

fn publication_scope(scope: &[String], publisher: PathSet<'_>, holder: PathSet<'_>) -> Vec<String> {
    // Keep both sets for exclusions and narrower re-admissions when scope
    // names a descendant of the overlap.
    let mut paths = BTreeSet::new();
    for candidate in shared(publisher, holder, &[], None) {
        for scope in scope {
            if let Some(path) = shared_name(&candidate, scope)
                && !covers(UNCOUNTED_PREFIX, path)
                && publisher.covers(path)
                && holder.covers(path)
            {
                paths.insert(path.to_owned());
            }
        }
    }
    paths.into_iter().collect()
}

fn unresolved_publication_overlap(scope: &[String], publisher: PathSet<'_>, lane: &Lane) -> bool {
    !publication_scope(scope, publisher, PathSet::included(lane.unresolved_paths())).is_empty()
}

/// The one lane that [`holds`] and carries every launch blocker, as its
/// item or a joined one: the lane a blocked candidate ships with. None, or
/// two, is no such lane.
fn carrier(lanes: &[Lane], blockers: &[String], repo: Option<&str>) -> Option<usize> {
    let mut found = lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| holds(lane, repo) && blockers.iter().all(|b| lane.carries(b)));
    match (found.next(), found.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    }
}

/// Whether a live holder is before its review, the one state a launch joins:
/// no pull request its record names (`pending_pr`, `parked`) and no `review`
/// stage, open or ended, in its current session, read from its item state on
/// this disk (`watch::lanes::local_held`): a lane fixing after its review
/// would take work no review round read. A state that cannot be read refuses
/// `holder-unreadable read=stage`. A hosted or cloud holder refuses
/// `join-unreachable` naming the `tie`: its stage and its mailbox are on
/// its host, and a join tells its lane itself.
fn before_review(path: &Path, lane: &Lane, item: &str, tie: &Tie<'_>) -> Result<bool> {
    if let Some(route) = unreachable(lane) {
        return Err(join_unreachable(item, tie, &lane.item, route, &[]));
    }
    if ["pending_pr", "parked"]
        .iter()
        .any(|key| lane.extra.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Ok(false);
    }
    match crate::watch::lanes::local_held(
        lane,
        path.parent().unwrap_or(Path::new("")),
        StageKind::Review.word(),
    ) {
        Ok(reviewed) => Ok(!reviewed),
        Err(cause) => Err(Error::HolderUnreadable {
            item: item.to_owned(),
            holder: lane.item.clone(),
            read: "stage",
            cause,
        }),
    }
}

/// The route that keeps a holder's stage and mailbox off this host: `session`
/// for a cloud session, `hosted` for a lane on a provider, `None` for a lane
/// here.
fn unreachable(lane: &Lane) -> Option<&'static str> {
    if lane.session_channel() {
        Some("session")
    } else if lane.host.is_some() {
        Some("hosted")
    } else {
        None
    }
}

/// An unreachable holder judged by its head commit's unmerged change. A
/// lane whose stage and mailbox are on its host takes no join, and edits it
/// has not committed are on its host alone, so it holds every path it names
/// whatever its branch shows. Where its head changes a path of `touched`
/// that the scope leaves in, it is judged on as any live holder. Otherwise
/// it refuses `join-unreachable` naming the held `tie`, the branch and the
/// cause: a head that changes none of them is `worktree-unproved`, and a
/// read that failed names its own cause. A cloud session's head is on its
/// cloud, which no verb reads.
fn branch_judged(
    lane: &Lane,
    route: &str,
    tie: &Tie<'_>,
    touched: PathSet,
    in_scope: &[String],
    a: &Admission,
    host: &Host,
) -> Result<()> {
    let refused = |unread: BranchUnread| {
        join_unreachable(
            a.item,
            tie,
            &lane.item,
            route,
            &[
                ("branch", unread.branch.as_deref().unwrap_or("unknown")),
                ("cause", &unread.cause),
            ],
        )
    };
    let unread = |cause: &str| BranchUnread {
        branch: None,
        cause: cause.to_owned(),
    };
    if route == "session" {
        return Err(refused(unread("session-head-unread")));
    }
    let reads = host
        .admission
        .as_ref()
        .ok_or_else(|| refused(unread("admission-reads-unavailable")))?;
    let change = observe(
        a.heartbeat.map(|pass| &pass.branches),
        || {
            (
                lane.item.clone(),
                lane.host.clone(),
                lane.mail_root.clone(),
                lane.repo.clone(),
            )
        },
        || (reads.branch)(&reads.clis, lane),
    )
    .map_err(refused)?;
    let files = LanePaths::read(&change.files, None, PathInput::Git).map_err(|cause| {
        refused(BranchUnread {
            cause,
            branch: Some(change.branch.clone()),
        })
    })?;
    if shared(touched, PathSet::included(&files), in_scope, None).is_empty() {
        return Err(refused(BranchUnread {
            cause: format!("worktree-unproved head={}", change.head),
            branch: Some(change.branch.clone()),
        }));
    }
    Ok(())
}

/// Whether the fleet delivers straight onto its base (`ORCH_DELIVERY`), the
/// publication then taking the landing order; a host with no settings is
/// judged as a pull-request fleet, whose order the refusal keeps.
fn direct(host: &Host) -> Result<bool> {
    match host.accounts {
        Some(settings) => Ok(settings.validate.delivery()? == Delivery::PushBase),
        None => Ok(false),
    }
}

/// How a launch's checkout stands to the fleet's repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    /// The fleet's own repository, or any, where the fleet names none.
    Own,
    /// A repository the fleet's `ORCH_CONNECTED_REPOS` lists.
    Connected,
}

/// The binding refusal for an unread input, naming the cause and where.
fn unjudged(cause: &str, at: &Path, detail: Option<&str>) -> Error {
    binding_refused(
        "overseer-unjudged",
        &[("cause", cause), ("path", &at.display().to_string())],
        detail,
    )
}

fn binding_refused(key: &'static str, fields: &[(&str, &str)], detail: Option<&str>) -> Error {
    let mut fields = fields.to_vec();
    fields.extend(detail.map(|detail| ("detail", detail)));
    agent_runtime::Error::refused(key, &fields).into()
}

fn item_foreign(repo: &str) -> Error {
    Error::from(agent_runtime::Error::refused(
        "item-foreign",
        &[("repo", repo), ("route", "peer-mail")],
    ))
}

/// A first launch can use Git's native checkout layout without making it an
/// authority for a future relaunch. A retained checkout must corroborate the
/// saved anchor or the controller's own registration before any effects.
pub(crate) fn local_checkout(
    settings: &Settings,
    worktree: &Path,
    lane: Option<&Lane>,
    retained: bool,
) -> Result<Checkout> {
    let root = crate::archive::resolve(worktree);
    let path = record::fleet_path(&settings.state_dir);
    let controller_cwd = match agent_runtime::effects::read_overseer(&path) {
        Ok(overseer) => record::field::<PathBuf>(&path, &overseer.extra, "cwd")?,
        Err(
            agent_runtime::Error::RecordMissing { .. }
            | agent_runtime::Error::OverseerMissing { .. },
        ) => None,
        Err(error) => return Err(error.into()),
    };
    let controller_root = match controller_cwd {
        Some(cwd) => match cwd.canonicalize() {
            Ok(canonical) => Some(agent_runtime::settings::roots(&canonical)?.project),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(agent_runtime::Error::io("resolve", cwd, error).into()),
        },
        None => None,
    };
    if controller_root.as_ref() == Some(&root) {
        return Err(binding_refused(
            "checkout-registration",
            &[
                ("cause", "controller-checkout"),
                ("path", &root.display().to_string()),
                ("recovery", "Create a worktree or use another checkout."),
            ],
            None,
        ));
    }
    let controller = settings.roots.common.join(".git");
    if !retained {
        let checkout = marker::checkout(worktree)?;
        if checkout.root != root {
            return Err(binding_refused(
                "checkout-registration",
                &[
                    ("cause", "checkout-root"),
                    ("path", &worktree.display().to_string()),
                ],
                None,
            ));
        }
        if checkout.common != checkout.git_dir {
            marker::verify_linked_registration(&checkout)?;
            if checkout.common != controller
                && !super::lane::checkout_common_independent(
                    settings,
                    &checkout.root,
                    &checkout.common,
                    false,
                )
            {
                return Err(binding_refused(
                    "checkout-registration",
                    &[
                        ("cause", "writable-common"),
                        ("path", &worktree.display().to_string()),
                    ],
                    None,
                ));
            }
        }
        return Ok(checkout);
    }
    let saved = lane
        .map(|lane| record::field::<PathBuf>(worktree, &lane.extra, super::lane::CHECKOUT_COMMON))
        .transpose()?
        .flatten();
    let expected = saved.as_deref().unwrap_or(&controller);
    let checkout = marker::registered(worktree, Some(expected)).map_err(|mut error| {
        if saved.is_none()
            && let Error::Runtime(agent_runtime::Error::Refused { fields, .. }) = &mut error
        {
            let configured_grant = marker::registered(worktree, None).is_ok_and(|candidate| {
                super::lane::checkout_common_independent(
                    settings,
                    &candidate.root,
                    &candidate.common,
                    false,
                ) && !super::lane::checkout_common_trusted(settings, &candidate.root, &candidate.common)
            });
            let recovery = if configured_grant {
                "Have the overseer clear the stopped lane record and launch the item as a fresh lane. To allow later relaunches, remove the grant covering this Git directory from ORCH_LANE_WRITABLE."
            } else {
                "Have the overseer clear the stopped lane record and launch the item as a fresh lane."
            };
            let anchor = if configured_grant { "writable-common" } else { "missing" };
            fields.push(("anchor".to_owned(), anchor.to_owned()));
            fields.push(("recovery".to_owned(), recovery.to_owned()));
        }
        error
    })?;
    if checkout.common == checkout.git_dir && checkout.common != controller {
        return Err(binding_refused(
            "checkout-registration",
            &[
                ("cause", "retained-direct"),
                ("path", &worktree.display().to_string()),
            ],
            None,
        ));
    }
    if checkout.common != controller
        && checkout.common != checkout.git_dir
        && !super::lane::checkout_common_trusted(settings, &checkout.root, &checkout.common)
    {
        return Err(binding_refused(
            "checkout-registration",
            &[
                ("cause", "writable-common"),
                ("path", &worktree.display().to_string()),
            ],
            None,
        ));
    }
    standard_main(&checkout)?;
    Ok(checkout)
}

/// A standard registration also names a main checkout the controller can
/// open. The close and map readers require this same layout.
pub(super) fn standard_main(checkout: &Checkout) -> Result<&Path> {
    let main = checkout.common.parent().expect("a registration names .git");
    let base = marker::checkout(main)?;
    if base.root != main || base.common != checkout.common || base.git_dir != checkout.common {
        return Err(binding_refused(
            "checkout-registration",
            &[
                ("cause", "base-mismatch"),
                ("path", &checkout.root.display().to_string()),
            ],
            None,
        ));
    }
    Ok(main)
}

/// The launch bound to the fleet's repository and its item to the
/// checkout's (the module's binding paragraph). `settings` are the
/// fleet's, which name its connected repositories and its team; a host
/// built without them reads none, so a checkout of another repository
/// is unjudged and a `linear` item is judged on no team. On a connected
/// binding a `linear` item's team is the connected checkout's setting,
/// which the fleet's settings do not carry: the binding is the gate there.
/// Answers the checkout's canonical common git folder where it was read: a
/// fleet in no checkout reads none.
fn bind(
    path: &Path,
    a: &Admission,
    checkout: &Path,
    reads: &AdmissionReads,
    settings: Option<&Settings>,
) -> Result<Option<PathBuf>> {
    let fleet_dir = match (a.local, settings) {
        (Some(_), Some(settings)) => settings.roots.common.as_path(),
        _ => path.parent().unwrap_or(Path::new("/")),
    };
    // State-only admission accepts first launches with no checkout yet.
    // A retained launch must identify its checkout before recording intent.
    let local = match (a.local, settings) {
        (Some(LocalLaunch::Retained(lane)), Some(settings)) => {
            Some(local_checkout(settings, checkout, Some(lane), true)?)
        }
        (Some(LocalLaunch::Retained(_)), None) => {
            return Err(unjudged("setting", fleet_dir, None));
        }
        (Some(LocalLaunch::First), Some(settings))
            if !std::fs::symlink_metadata(checkout.join(".git"))
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
        {
            Some(local_checkout(settings, checkout, None, false)?)
        }
        _ => None,
    };
    let launch_dir = local.as_ref().map_or(checkout, |located| {
        if matches!(a.local, Some(LocalLaunch::Retained(_))) {
            located.common.parent().expect("a registration names .git")
        } else if marker::registered(checkout, Some(&located.common))
            .is_ok_and(|git| git == *located)
        {
            standard_main(located).unwrap_or(checkout)
        } else {
            checkout
        }
    });
    let read_checkout = |dir: &Path| {
        observe(
            a.heartbeat.map(|pass| &pass.checkouts),
            || dir.to_owned(),
            || (reads.checkout)(&reads.clis, dir),
        )
    };
    let fleet = read_checkout(fleet_dir).map_err(|detail| {
        unjudged(
            "overseer-root",
            fleet_dir,
            a.heartbeat.map(|_| detail.as_str()),
        )
    })?;
    let mut common = None;
    let binding = match fleet.as_ref() {
        None => Binding::Own,
        Some(fleet) => {
            let launch = read_checkout(launch_dir).map_err(|detail| {
                unjudged(
                    "checkout-root",
                    checkout,
                    a.heartbeat.map(|_| detail.as_str()),
                )
            })?;
            let launch = launch.as_ref().as_ref().ok_or_else(|| {
                unjudged(
                    "checkout-root",
                    checkout,
                    a.heartbeat.map(|_| "not-a-checkout"),
                )
            })?;
            let same_slug = match (&launch.slug, &fleet.slug) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            };
            common = Some(launch.root.clone());
            if launch.root == fleet.root || same_slug {
                Binding::Own
            } else {
                let connected = &settings
                    .ok_or_else(|| unjudged("setting", fleet_dir, None))?
                    .reads
                    .connected_repos;
                match &launch.slug {
                    Some(slug) if connected.contains(&slug.to_ascii_lowercase()) => {
                        Binding::Connected
                    }
                    None if !connected.is_empty() => {
                        return Err(unjudged("origin", checkout, None));
                    }
                    Some(_) | None => {
                        let named = |repo: &Repository| {
                            repo.slug
                                .clone()
                                .unwrap_or_else(|| repo.root.display().to_string())
                        };
                        return Err(Error::from(agent_runtime::Error::refused(
                            "overseer-foreign",
                            &[
                                ("item", a.item),
                                ("repo", &named(launch)),
                                ("overseer", &named(fleet)),
                                ("route", "connected-repos,peer-mail"),
                            ],
                        )));
                    }
                }
            }
        }
    };
    match (a.tracker, a.repo) {
        (Some("github"), Some(repo)) => {
            let own = observe(
                a.heartbeat.map(|pass| &pass.repos),
                || launch_dir.to_owned(),
                || {
                    crate::repo::of(&reads.clis.resolver, launch_dir)
                        .map_err(|error| error.to_string())
                },
            )
            .map_err(|detail| {
                let detail = a
                    .heartbeat
                    .map(|_| format!("checkout {}: {detail}", checkout.display()));
                binding_refused(
                    "item-repo-unresolved",
                    &[("tracker", "github")],
                    detail.as_deref(),
                )
            })?;
            if !own.eq_ignore_ascii_case(repo) {
                return Err(item_foreign(repo));
            }
        }
        (Some("linear"), _) if binding == Binding::Own => {
            let Some(team) = settings.and_then(|s| s.linear_team.as_deref()) else {
                return Ok(common);
            };
            require_tracker_read(a.heartbeat, "linear", "team")?;
            let key = observe(
                a.heartbeat.map(|pass| &pass.teams),
                || team.to_owned(),
                || (reads.team_key)(&reads.clis, team),
            )
            .map_err(|detail| {
                binding_refused(
                    "item-repo-unresolved",
                    &[("tracker", "linear"), ("team", team)],
                    a.heartbeat.map(|_| detail.as_str()),
                )
            })?;
            let prefix = a.item.rsplit_once('-').map_or(a.item, |(prefix, _)| prefix);
            if !prefix.eq_ignore_ascii_case(&key) {
                return Err(item_foreign(prefix));
            }
        }
        _ => {}
    }
    Ok(common)
}

/// The binding alone (the module's binding paragraph): a first launch's,
/// inside the judgement, and a relaunch's, whose touched set and Ancestor
/// gate were judged when it was first admitted but whose checkout, tracker
/// and repository the request may change. Answers the checkout's common
/// git folder as [`bind`] read it.
fn bound(path: &Path, a: &Admission, checkout: &Path, host: &Host) -> Result<Option<PathBuf>> {
    let reads = host
        .admission
        .as_ref()
        .ok_or_else(|| unjudged("admission-reads-unavailable", checkout, None))?;
    bind(path, a, checkout, reads, host.accounts)
}

/// A recovery close has only the standing scope to judge.
#[allow(
    clippy::too_many_arguments,
    reason = "the recovery close and launch compare the fleet with the same holder judgement"
)]
pub(super) fn relaunch_held(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    record: &Lane,
    tracker: Option<&str>,
    repo: Option<&str>,
    heartbeat: Option<&HeartbeatReads>,
    env: &Env,
    host: &Host,
) -> Result<()> {
    judge_relaunch_holds(
        path,
        lanes,
        intents,
        record,
        tracker,
        repo,
        record.in_scope.as_deref().unwrap_or_default(),
        heartbeat,
        env,
        host,
    )
}

/// A stopped or parked record yields while it stands, so its relaunch
/// must respect any hold another lane acquired in the meantime.
/// `tracker` and `repo` are the relaunch's effective ones, the request's
/// else the record's. A record no judgement wrote, a surface lane's, holds
/// no set: its item's Location paths are its set, read as a first launch
/// reads them, and refused where the item names no Location path, since
/// a surface lane's item can keep its paths outside its description. A
/// record naming no tracker is judged on no item, as a first launch naming
/// none is.
#[allow(
    clippy::too_many_arguments,
    reason = "the relaunch's one holder judgement uses the locked fleet, effective tracker, repository and scope, and the host"
)]
fn judge_relaunch_holds(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    record: &Lane,
    tracker: Option<&str>,
    repo: Option<&str>,
    in_scope: &[String],
    heartbeat: Option<&HeartbeatReads>,
    env: &Env,
    host: &Host,
) -> Result<()> {
    let unreadable = |read: &'static str, cause: String| Error::TouchedUnreadable {
        item: record.item.clone(),
        read,
        cause,
    };
    let item = match tracker {
        Some(tracker)
            if heartbeat.is_some()
                || tracker == "linear"
                || (record.touched_paths().is_none() && !record.read_only) =>
        {
            require_tracker_read(heartbeat, tracker, "item")?;
            let reads = host
                .admission
                .as_ref()
                .ok_or_else(|| unreadable("item", "admission-reads-unavailable".to_owned()))?;
            let observed = item_observation(reads, heartbeat, tracker, &record.item, repo)
                .map_err(|c| unreadable("item", c))?;
            // A tracker issue may have become an owner ask since admission.
            refuse_owner_ask(&record.item, &observed.item)?;
            queued_eligibility(&record.item, &observed, reads, heartbeat)?;
            let mut ancestors = Vec::new();
            // Select Work ranks resumes only after the live ancestor gate.
            if tracker == "linear" && heartbeat.is_some() {
                launch_blockers(&record.item, &observed.item, |parent| {
                    let read = item_observation(reads, heartbeat, tracker, parent, repo)?;
                    ancestors.push((parent.to_owned(), read.item.uuid.clone()));
                    Ok(read)
                })?;
            }
            if tracker == "linear" && !record.read_only {
                owner_ask_blockers(
                    host.accounts,
                    &record.item,
                    &observed.item,
                    &ancestors,
                    heartbeat,
                )?;
            }
            Some(observed)
        }
        _ => None,
    };
    let read;
    let paths = match (record.touched_paths(), item.as_ref()) {
        (Some(_), _) => PathSet::overlap(record),
        (None, Some(item)) if !record.read_only => {
            read = location_paths(&item.item.body, None).map_err(|c| unreadable("location", c))?;
            if read.is_empty() {
                return Err(unreadable("location", "location-unnamed".to_owned()));
            }
            PathSet::included(&read)
        }
        (None, _) => PathSet::included(&[]),
    };
    let a = Admission {
        item: &record.item,
        tracker,
        repo,
        brief_file: None,
        repo_dir: None,
        scope_range: None,
        in_scope,
        paths: paths.include,
        launch: Launch::Relaunch(paths),
        local: None,
        read_only: record.read_only,
        heartbeat,
        alert_verdicts: &[],
        triage_decisions: None,
    };
    if heartbeat.is_some()
        && let Some(ask) = record.refused_path_ask()
    {
        let scope = union(in_scope, &ask.in_scope);
        let refused = Admission {
            in_scope: &scope,
            paths: &ask.paths,
            launch: Launch::RefusedPaths,
            ..a
        };
        judge(path, lanes, intents, &refused, env, host)?;
    }
    judge(path, lanes, intents, &a, env, host).map(drop)
}

/// The judgement (the module's table). `lanes` and `intents` are the
/// fleet's as the transition read them under the launch lock.
pub(super) fn judge(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    a: &Admission,
    env: &Env,
    host: &Host,
) -> Result<Judged> {
    judge_with_scope(path, lanes, intents, a, None, env, host, drop)
}

#[allow(
    clippy::too_many_arguments,
    reason = "path admission remembers the adjudicated candidate when the shared holder judgement refuses it"
)]
fn judge_with_scope(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    a: &Admission,
    in_scope: Option<Vec<String>>,
    env: &Env,
    host: &Host,
    on_overlap: impl FnOnce(Vec<String>),
) -> Result<Judged> {
    let unreadable = |read: &'static str, cause: String| Error::TouchedUnreadable {
        item: a.item.to_owned(),
        read,
        cause,
    };
    let reads = |read: &'static str| {
        host.admission
            .as_ref()
            .ok_or_else(|| unreadable(read, "admission-reads-unavailable".to_owned()))
    };
    let checkout_common = match a.checkout() {
        Some(checkout) => bound(path, a, checkout, host)?,
        None => None,
    };
    let mut body = None;
    let mut blocked = None;
    let mut approved = None;
    // `relaunch_held` owns the tracker reads for relaunch.
    let recorded = matches!(a.launch, Launch::Relaunch(_) | Launch::RefusedPaths);
    if let Some(tracker) = a.tracker
        && !recorded
    {
        require_tracker_read(a.heartbeat, tracker, "item")?;
        let reads = reads("item")?;
        let observed = item_observation(reads, a.heartbeat, tracker, a.item, a.repo)
            .map_err(|c| unreadable("item", c))?;
        let item = &observed.item;
        refuse_owner_ask(a.item, item)?;
        if let Err(cause) = eligibility(item) {
            return Err(Error::ItemIneligible {
                item: a.item.to_owned(),
                cause,
            });
        }
        queued_eligibility(a.item, &observed, reads, a.heartbeat)?;
        // A read-only lane, a plan or a tracker-comment lane, ships nothing
        // the blockers' work must precede, so it starts beside them and
        // never joins their carrier, which would run its brief outside the
        // confinement it asked for.
        if tracker == "linear" && !a.read_only {
            let mut ancestors = Vec::new();
            // A first launch whose every blocker one lane carries ships
            // with that lane where it stands live before its review.
            match launch_blockers(a.item, item, |parent| {
                let read = item_observation(reads, a.heartbeat, tracker, parent, a.repo)?;
                ancestors.push((parent.to_owned(), read.item.uuid.clone()));
                Ok(read)
            }) {
                Err(Error::LaunchBlocked { item, blockers }) if a.checkout().is_some() => {
                    match carrier(lanes, &blockers, a.repo) {
                        Some(index) => blocked = Some((index, blockers)),
                        None => return Err(Error::LaunchBlocked { item, blockers }),
                    }
                }
                other => other?,
            }
            if a.checkout().is_some() {
                owner_ask_blockers(host.accounts, a.item, item, &ancestors, a.heartbeat)?;
            }
        }
        let mut description = item.body.clone();
        if tracker == "linear" {
            let queued = a
                .heartbeat
                .map(|heartbeat| {
                    observe(
                        Some(&heartbeat.triage_decisions),
                        || path.to_owned(),
                        || read_triage_decisions(path),
                    )
                })
                .transpose()
                .map_err(|cause| unreadable("triage-decision", cause))?;
            let decisions = a
                .triage_decisions
                .or_else(|| queued.as_deref().and_then(Option::as_ref));
            match triage_launch(decisions, a.item, item.uuid.as_deref(), a.repo)
                .map_err(|cause| unreadable("triage-decision", cause))?
            {
                Some(TriageLaunch::Approved {
                    ask, answer, body, ..
                }) => {
                    approved = Some(ApprovedBrief {
                        uuid: item
                            .uuid
                            .clone()
                            .expect("the decision matched the live UUID"),
                        ask,
                        answer,
                        body: body.clone(),
                    });
                    description = body;
                }
                Some(TriageLaunch::Location { line, .. }) => {
                    if !description.lines().any(is_location_line) {
                        description.push('\n');
                        description.push_str(&line);
                    }
                }
                None if a.heartbeat.is_some()
                    && !a.read_only
                    && !description.lines().any(is_location_line) =>
                {
                    let location = read_triage_location(&reads.clis, a.item)
                        .map_err(|cause| unreadable("triage-location", cause))?
                        .ok_or_else(|| unreadable("location", "location-unnamed".to_owned()))?;
                    description.push('\n');
                    description.push_str(&location);
                }
                None => {}
            }
        }
        body = Some(description);
    }
    let brief = a
        .brief_file
        .map(|brief| std::fs::read_to_string(brief).map_err(|e| unreadable("brief", e.to_string())))
        .transpose()?;
    if let Some(approved) = approved
        && a.heartbeat.is_none()
        && matches!(a.launch, Launch::First(_))
        && !brief
            .as_deref()
            .is_some_and(|brief| approved.in_brief(brief))
    {
        return Err(unreadable(
            "brief",
            "approved-triage-scope-missing-or-changed".to_owned(),
        ));
    }
    let mut range_paths = Vec::new();
    if let Some(range) = a.scope_range {
        let reads = reads("classification")?;
        let dir = a
            .repo_dir
            .ok_or_else(|| unreadable("classification", "repo-dir-unnamed".to_owned()))?;
        range_paths = (reads.range_paths)(&reads.clis, dir, range)
            .map_err(|c| unreadable("classification", c))?;
    }
    let checkout_paths = if recorded {
        a.paths.to_vec()
    } else {
        checkout_touched(
            a.checkout().or(a.repo_dir),
            body.as_deref(),
            brief.as_deref(),
            &range_paths,
            a.paths,
        )
        .map_err(|cause| unreadable("location", cause))?
    };
    let classified = LanePaths::identities(&checkout_paths);
    let touched = if a.read_only {
        Vec::new()
    } else {
        classified.clone()
    };
    let checkout_paths = if a.read_only {
        Vec::new()
    } else {
        checkout_paths
    };
    let in_scope = match in_scope {
        Some(scope) => scope,
        None if matches!(a.launch, Launch::First(_)) => a.requested_scope()?,
        None => a.in_scope.to_vec(),
    };
    let candidate = match a.launch {
        Launch::Relaunch(paths) => paths,
        Launch::First(_) | Launch::Added | Launch::RefusedPaths => PathSet::included(&touched),
        Launch::BeforeRelaunch => {
            return Ok(Judged {
                touched,
                checkout_paths,
                classified,
                companions: Vec::new(),
                in_scope,
                join: None,
                checkout_common,
            });
        }
    };
    // An inferred path may be held without changing the launch's explicit
    // overlap judgement. Keep it out of the candidate's required set.
    let mut companions = if matches!(a.launch, Launch::First(_)) {
        rust_test_companions(&checkout_paths, &in_scope)
    } else {
        Vec::new()
    };
    let join = if let Some((index, blockers)) = blocked {
        let holder = &lanes[index];
        let tied = Join {
            holder: index,
            blockers,
        };
        let joins = matches!(holding(holder, intents, env, host), Holding::Live)
            && before_review(path, holder, a.item, &Tie::Blockers(&tied.blockers))?;
        if !joins {
            return Err(tied.refusal(a.item));
        }
        Some(tied)
    } else {
        None
    };
    let holder_unreadable =
        |holder: &str, read: &'static str, cause: String| Error::HolderUnreadable {
            item: a.item.to_owned(),
            holder: holder.to_owned(),
            read,
            cause,
        };
    let mut overlaps = Vec::new();
    let mut live_narrowed_holders = BTreeSet::new();
    for (index, lane) in lanes.iter().enumerate().filter(|_| !touched.is_empty()) {
        if lane.item == a.item || !holds(lane, a.repo) {
            continue;
        }
        // A holder that yields holds nothing, so its set is never read: an
        // item that cannot be read refuses only beside a lane holding paths.
        let live = match holding(lane, intents, env, host) {
            Holding::Yields => continue,
            Holding::Live => {
                if lane.extra.contains_key(NARROWED_PUBLICATION) {
                    live_narrowed_holders.insert(index);
                }
                Ok(())
            }
            Holding::Unknown(cause) => Err(cause),
        };
        let read;
        let held = match lane.touched_paths() {
            Some(_) => PathSet::overlap(lane),
            None => {
                let tracker = lane.tracker.as_deref().ok_or_else(|| {
                    holder_unreadable(&lane.item, "touched", "tracker-unnamed".to_owned())
                })?;
                require_tracker_read(a.heartbeat, tracker, "holder")?;
                let reads = host.admission.as_ref().ok_or_else(|| {
                    holder_unreadable(
                        &lane.item,
                        "touched",
                        "admission-reads-unavailable".to_owned(),
                    )
                })?;
                let item = item_observation(
                    reads,
                    a.heartbeat,
                    tracker,
                    &lane.item,
                    lane.repo.as_deref(),
                )
                .map_err(|c| holder_unreadable(&lane.item, "touched", c))?;
                read = location_paths(&item.item.body, None)
                    .map_err(|c| holder_unreadable(&lane.item, "touched", c))?;
                PathSet::included(&read)
            }
        };
        let mut paths = shared(candidate, held, &in_scope, None);
        if matches!(a.launch, Launch::Relaunch(_)) {
            let holder_scope = lane.in_scope.as_deref().unwrap_or_default();
            let shared_scope = &lane.shared_paths().in_scope;
            // A grant owned only by joined items can disappear on unjoin.
            paths.retain(|file| {
                !holder_scope.iter().any(|scope| {
                    covers(scope, file)
                        && (LanePaths::contains(shared_scope, scope)
                            || !lane
                                .carried
                                .iter()
                                .any(|row| LanePaths::contains(&row.in_scope, scope)))
                })
            });
        }
        let Some(file) = paths.first() else {
            // A blocker tie can already select this carrier. Its shared
            // companions still take the ordinary carried-item attribution.
            if join.as_ref().is_none_or(|join| join.holder != index) {
                omit_held_companions(&mut companions, held, None);
            }
            continue;
        };
        if let Err(cause) = live {
            return Err(holder_unreadable(&lane.item, "identity", cause));
        }
        if join.as_ref().is_some_and(|join| join.holder == index) {
            // A shared-path join still requires a valid delivery route.
            direct(host)?;
            continue;
        }
        let tie = Tie::File(file);
        let route = unreachable(lane);
        if a.checkout().is_some()
            && let Some(route) = route
        {
            branch_judged(lane, route, &tie, candidate, &in_scope, a, host)?;
            return Err(join_unreachable(a.item, &tie, &lane.item, route, &[]));
        }
        // Direct delivery orders publication after a local holder in review.
        if matches!(a.launch, Launch::First(_) | Launch::Relaunch(_))
            && route.is_none()
            && direct(host)?
            && !before_review(path, lane, a.item, &tie)?
        {
            omit_held_companions(&mut companions, held, None);
            continue;
        }
        overlaps.extend(paths.into_iter().map(|file| (file, lane.item.clone())));
    }
    let check_unowned = a.checkout().is_some() && !touched.is_empty();
    let check_narrowed = !touched.is_empty()
        && lanes
            .iter()
            .any(|lane| pr_owner_in_repo(lane, a.repo) && owns_narrowed_hold(lane, a.item));
    // Use the fleet project for an implicit lane's PR read. Its state may
    // be stored outside the project. Keep the lane's implicit identity for
    // holder attribution.
    let repo_dir = match (a.repo, a.repo_dir) {
        (None, None) if check_narrowed => Some(
            host.accounts
                .map(|settings| settings.roots.project.as_path())
                .ok_or_else(|| Error::HoldersUnreadable {
                    item: a.item.to_owned(),
                    repo: String::new(),
                    read: "repo",
                    cause: "fleet-project-unavailable".to_owned(),
                })?,
        ),
        (_, dir) => dir,
    };
    if (join.is_some() || check_unowned || check_narrowed)
        && (a.repo.is_some() || repo_dir.is_some())
    {
        let reads = host
            .admission
            .as_ref()
            .ok_or_else(|| Error::HoldersUnreadable {
                item: a.item.to_owned(),
                repo: a
                    .repo
                    .map(str::to_owned)
                    .or_else(|| repo_dir.map(|dir| dir.display().to_string()))
                    .unwrap_or_default(),
                read: "pulls",
                cause: "admission-reads-unavailable".to_owned(),
            })?;
        let (read, owners) = if check_narrowed && !check_unowned {
            let (pulls, owners) = read_narrowed_pulls(&reads.clis, a, repo_dir, path, lanes)?;
            (pulls.map(Rc::new), owners)
        } else {
            let pulls = match (a.heartbeat, a.repo) {
                (Some(pass), Some(repo)) => pass.open_pulls(&reads.clis, repo).map(Some),
                _ => (reads.pulls)(&reads.clis, a.repo, repo_dir).map(|pulls| pulls.map(Rc::new)),
            }
            .map_err(|failure| failure.for_item(a.item))?;
            (pulls, Vec::new())
        };
        if let Some(read) = read {
            let OpenPulls { repo, pulls } = read.as_ref();
            // A holder that owns an open pull request is in its review.
            if let Some(join) = &join {
                let holder = &lanes[join.holder];
                let branch = holder_branch(path, &holder.item)?;
                if pulls.iter().any(|pull| {
                    names_pull(holder, branch.as_deref(), pull.number, &pull.branch, repo)
                }) {
                    return Err(join.refusal(a.item));
                }
            }
            if (check_unowned || check_narrowed) && !pulls.is_empty() {
                let own_branch = holder_branch(path, a.item)?;
                let issue_number = if a.tracker == Some("github") {
                    super::accept::issue_number(a.item)
                } else {
                    None
                };
                let reference = issue_number.map_or_else(|| a.item.to_owned(), |n| format!("#{n}"));
                let owners = if check_unowned {
                    read_pr_owners(path, lanes, a.repo)?
                } else {
                    owners
                };
                let mut owned_fixes = None;
                for pull in pulls {
                    if own_branch.as_deref() == Some(pull.branch.as_str())
                        || pull.branch.eq_ignore_ascii_case(a.item)
                        || issue_number == Some(pull.number)
                        || crate::watch::github::body_names_for_admission(&pull.body, &reference)
                    {
                        continue;
                    }
                    let owner = pull_owner(&owners, pull.number, &pull.branch, repo);
                    // A different PR base can bring a released path back
                    // into the diff. The PR holds the uncovered overlaps
                    // through this same overlap judge, without widening
                    // the lane's admission or taking a current lane's grant.
                    let covered = match owner {
                        Some(owner) if owns_narrowed_hold(owner.lane, a.item) => {
                            // An edit before relaunch changes the record's set
                            // while the pull remains the holder of its files.
                            live_narrowed_holders
                                .contains(&owner.index)
                                .then(|| PathSet::from(owner.lane))
                        }
                        None if check_unowned => None,
                        _ => continue,
                    };
                    if owner.is_none()
                        && pull.dependabot
                        && !a.alert_verdicts.is_empty()
                        && owned_fixes
                            .get_or_insert_with(|| {
                                let filed = security::filed_dependabot_alerts(
                                    a.alert_verdicts,
                                    repo,
                                    a.item,
                                );
                                if filed.is_empty() {
                                    return BTreeSet::new();
                                }
                                observe(
                                    a.heartbeat.map(|pass| &pass.security_fixes),
                                    || repo.to_ascii_lowercase(),
                                    || {
                                        let settings =
                                            host.accounts.ok_or("settings-unavailable")?;
                                        let gh = crate::watch::github::handle(&reads.clis.gh);
                                        security::live_fixes(&gh, settings, repo)
                                            .ok_or("security-ownership-unavailable")
                                    },
                                )
                                .map(|fixes| {
                                    fixes
                                        .iter()
                                        .filter(|(_, alerts)| alerts.is_subset(&filed))
                                        .map(|(&pr, _)| pr)
                                        .collect()
                                })
                                .unwrap_or_default()
                            })
                            .contains(&pull.number)
                    {
                        continue;
                    }
                    let files = observe(
                        a.heartbeat.map(|pass| &pass.files),
                        || (repo.to_ascii_lowercase(), pull.number),
                        || read_pull_files(&reads.clis, repo, pull),
                    )
                    .map_err(|cause| Error::HoldersUnreadable {
                        item: a.item.to_owned(),
                        repo: repo.clone(),
                        read: "files",
                        cause,
                    })?;
                    let files = LanePaths::read(&files, None, PathInput::Git).map_err(|cause| {
                        Error::HoldersUnreadable {
                            item: a.item.to_owned(),
                            repo: repo.clone(),
                            read: "files",
                            cause,
                        }
                    })?;
                    let held = PathSet::included(&files);
                    omit_held_companions(&mut companions, held, covered);
                    let holder = format!("#{}", pull.number);
                    overlaps.extend(
                        shared(candidate, held, &in_scope, covered)
                            .into_iter()
                            .map(|file| (file, holder.clone())),
                    );
                }
            }
        }
    }
    if let Some((file, holder)) = overlaps.first() {
        on_overlap(touched);
        return Err(Error::LaunchOverlap {
            item: a.item.to_owned(),
            file: file.clone(),
            holder: holder.clone(),
            overlaps,
        });
    }
    if let (Some(join), Some(checkout)) = (&join, a.checkout()) {
        join_checkout(path, a.item, checkout, &lanes[join.holder], intents)?;
    }
    Ok(Judged {
        touched,
        checkout_paths,
        classified,
        companions,
        in_scope,
        join,
        checkout_common,
    })
}

/// A holder may carry work in its own checkout or outside it when its
/// launch ran unconfined. The launch effect reports its actual confinement
/// on the intent, including the linked-seat exception. The latest launch
/// alone can authorize the join: a relaunch can change the confinement,
/// and a still-opening or recovered launch may have no observation yet.
fn join_checkout(
    path: &Path,
    item: &str,
    checkout: &Path,
    holder: &Lane,
    intents: &[Intent],
) -> Result<()> {
    let launch = intents
        .iter()
        .rfind(|i| i.op == EffectOp::LaunchSession && i.target == holder.item);
    let host = confine::Host::this();
    let confinement = match launch {
        Some(intent)
            if intent.reconciled.is_none()
                && LaneMembers::of(path, intent)?.lane_since == holder.session_since =>
        {
            intent
                .observation
                .as_ref()
                .and_then(|o| o.get("confinement"))
                .and_then(|value| serde_json::from_value::<Confinement>(value.clone()).ok())
        }
        // Before the fleet recorded launch intents, the platform can still
        // prove a harness whose launcher never confines it here. On Linux,
        // Copilot's confinement depends on the CLI the launch selected.
        None if holder.status != LaneStatus::Preparing => holder
            .harness
            .as_deref()
            .and_then(|name| Harness::named(name).ok())
            .filter(|harness| host != confine::Host::Linux || *harness != Harness::Copilot)
            .map(|harness| confine::answer(host, harness))
            .filter(|answer| matches!(answer, Confinement::Unconfined { .. })),
        _ => None,
    };
    if matches!(confinement, Some(Confinement::Unconfined { .. })) {
        return Ok(());
    }
    if let Some(root) = holder.mail_root.as_deref()
        && let (Ok(held), Ok(candidate)) =
            (std::fs::canonicalize(root), std::fs::canonicalize(checkout))
        && held == candidate
    {
        return Ok(());
    }
    let cause = match confinement {
        Some(Confinement::Confined) => "worktree-outside-holder",
        _ => "confinement-unproved",
    };
    Err(Error::from(agent_runtime::Error::refused(
        "join-confined",
        &[("item", item), ("holder", &holder.item), ("cause", cause)],
    )))
}

/// Whether a lane record names the pull request as its own work: its
/// `pending_pr` or `parked` record carries the number, for this repository
/// where it names one, or the pull request's head branch is the lane's, the
/// branch its item state records or its item key. A record's own facts,
/// not the merged index's mention rule: a stranger's pull request that
/// cites an item in its title is exactly the holder kept.
fn names_pull(lane: &Lane, branch: Option<&str>, number: u64, head: &str, repo: &str) -> bool {
    let numbered = ["pending_pr", "parked"]
        .iter()
        .filter_map(|key| lane.extra.get(*key))
        .any(|record| {
            let here = record
                .get("repo")
                .and_then(Value::as_str)
                .is_none_or(|r| r.eq_ignore_ascii_case(repo));
            here && record.get("pr").and_then(Value::as_u64) == Some(number)
        });
    numbered || branch == Some(head) || head.eq_ignore_ascii_case(&lane.item)
}

struct PullOwner<'a> {
    index: usize,
    lane: &'a Lane,
    branch: Option<String>,
}

fn pr_owner_in_repo(lane: &Lane, repo: Option<&str>) -> bool {
    lane.status != LaneStatus::Done && same_repo(lane, repo)
}

fn owns_narrowed_hold(lane: &Lane, item: &str) -> bool {
    !lane.carries(item) && lane.extra.contains_key(NARROWED_PUBLICATION)
}

fn read_pr_owners<'a>(
    fleet: &Path,
    lanes: &'a [Lane],
    repo: Option<&str>,
) -> Result<Vec<PullOwner<'a>>> {
    lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| pr_owner_in_repo(lane, repo))
        .map(|(index, lane)| {
            Ok(PullOwner {
                index,
                lane,
                branch: holder_branch(fleet, &lane.item)?,
            })
        })
        .collect()
}

fn pull_owner<'a, 'l>(
    owners: &'a [PullOwner<'l>],
    number: u64,
    head: &str,
    repo: &str,
) -> Option<&'a PullOwner<'l>> {
    owners
        .iter()
        .find(|owner| names_pull(owner.lane, owner.branch.as_deref(), number, head, repo))
}

/// `a` and `b` as one sorted set.
fn union(a: &[String], b: &[String]) -> Vec<String> {
    LanePaths::combine(a.iter().chain(b).cloned())
}

/// Write a launch's judgement onto the lane record at `index`: the set it
/// opens with replaces whatever an earlier opening left,
/// [`state::UNBOUNDED`] included.
pub(super) fn record(path: &Path, doc: &mut Document, index: usize, judged: &Judged) -> Result<()> {
    let lane = lane_doc_mut(path, doc, index)?;
    set_paths(
        lane,
        &judged.touched,
        None,
        NarrowedPaths {
            include: judged.checkout_paths.clone(),
            exclude: Vec::new(),
        },
    )?;
    record::set(lane, "in_scope", serde_json::to_value(&judged.in_scope)?);
    record::delete(lane, state::UNBOUNDED);
    record::delete(lane, PATHS_ADMITTED_AT);
    record::delete(lane, state::REFUSED_PATH_ASK);
    Lane::write_shared_paths(lane, &Default::default())?;
    Ok(())
}

/// A lane whose record renders no admitted line runs unbounded. An
/// addition preserves that fact since the added paths alone would bound
/// its own item's work by paths no judge read for it.
fn update_paths(
    lane: &mut Document,
    standing: &Lane,
    touched: &[String],
    excluded: Option<&[String]>,
    in_scope: &[String],
    checkout: NarrowedPaths,
) -> Result<()> {
    standing.migrate_paths(lane)?;
    set_paths(lane, touched, excluded, checkout)?;
    record::set(lane, "in_scope", serde_json::to_value(in_scope)?);
    if standing.admitted_paths().is_none() {
        record::set(lane, state::UNBOUNDED, true);
    }
    Ok(())
}

fn set_paths(
    lane: &mut Document,
    touched: &[String],
    excluded: Option<&[String]>,
    checkout: NarrowedPaths,
) -> Result<()> {
    record::set(lane, "touched", serde_json::to_value(touched)?);
    if let Some(excluded) = excluded {
        record::set(
            lane,
            state::TOUCHED_EXCLUDED,
            serde_json::to_value(excluded)?,
        );
    } else {
        record::delete(lane, state::TOUCHED_EXCLUDED);
    }
    Lane::write_checkout_paths(lane, touched, excluded.unwrap_or_default(), checkout)
}

fn write_carried(
    doc: &mut Document,
    mut rows: Vec<Carried>,
    include: &[String],
    in_scope: &[String],
) -> Result<()> {
    if rows.is_empty() {
        record::delete(doc, "carried");
    } else {
        for row in &mut rows {
            let checkout = NarrowedPaths {
                include: row.checkout_paths().to_vec(),
                exclude: row.checkout_exclusions(),
            };
            row.align_paths(include, in_scope, checkout);
        }
        record::set(doc, "carried", serde_json::to_value(rows)?);
    }
    Ok(())
}

/// Restore released paths covered by an addition.
fn widened(standing: &Lane, added: &[String]) -> (Vec<String>, Option<Vec<String>>) {
    let set = PathSet::from(standing);
    let include = union(set.include, added);
    let exclude = standing.touched_excluded().map(|_| {
        set.exclusions()
            .filter(|file| !added.iter().any(|entry| covers(entry, file)))
            .map(str::to_owned)
            .collect()
    });
    (include, exclude)
}

fn widened_checkout(standing: &Lane, added: &[String]) -> NarrowedPaths {
    let mut checkout = standing.checkout_bound();
    checkout.include = union(&checkout.include, added);
    checkout.exclude.retain(|file| {
        !added
            .iter()
            .any(|entry| LanePaths::physical_covers(entry, file))
    });
    checkout
}

/// The widened paths that a join may record at the holder's current tier.
pub(super) struct CheckedJoin<'a> {
    index: usize,
    holder: &'a Lane,
    touched: Vec<String>,
    excluded: Option<Vec<String>>,
    in_scope: Vec<String>,
    /// The candidate's own judged entries, which its carried row names
    /// where the holder's own item does not hold them.
    candidate: Vec<String>,
    candidate_checkout: Vec<String>,
    /// The candidate's own `in_scope` entries.
    candidate_scope: Vec<String>,
}

pub(super) enum LaunchJudgement<'a> {
    First(Judged),
    Relaunch {
        checkout_common: Option<PathBuf>,
        scope: Option<RelaunchScope>,
    },
    Join(CheckedJoin<'a>),
}

pub(super) struct RelaunchScope {
    requested: Vec<String>,
    effective: Vec<String>,
}

impl RelaunchScope {
    fn of(a: &Admission, standing: &[String]) -> Result<Option<Self>> {
        if a.in_scope.is_empty() {
            return Ok(None);
        }
        let requested = a.requested_scope()?;
        let effective = union(standing, &requested);
        Ok(Some(Self {
            requested,
            effective,
        }))
    }

    pub(super) fn record(self, doc: &mut Document, lane: &Lane) -> Result<()> {
        record::set(doc, "in_scope", serde_json::to_value(self.effective)?);
        let mut shared = lane.shared_paths().clone();
        shared.in_scope = shared_carrier_scope(lane, &self.requested);
        Lane::write_shared_paths(doc, &shared)
    }
}

/// The launch admission used by the overseer's queue read and the locked
/// transition. A relaunch binds its effective tracker and checkout, then
/// checks the record's paths against the current holders.
pub(super) fn judge_launch<'a>(
    path: &Path,
    lanes: &'a [Lane],
    intents: &[Intent],
    a: &Admission,
    relaunch: Option<&Lane>,
    env: &Env,
    host: &Host,
) -> Result<LaunchJudgement<'a>> {
    if let Some(record) = relaunch {
        let tracker = a.tracker.or(record.tracker.as_deref());
        let repo = a.repo.or(record.repo.as_deref());
        let checkout = a.checkout().expect("a launch has a checkout");
        let a = Admission {
            tracker,
            repo,
            ..*a
        };
        let common = bound(path, &a, checkout, host)?;
        if tracker == Some("linear") && a.heartbeat.is_none() {
            let unreadable = |cause| Error::TouchedUnreadable {
                item: a.item.to_owned(),
                read: "triage-decision",
                cause,
            };
            if let Some(approved) =
                approved_relaunch_scope(a.triage_decisions, a.item, a.repo).map_err(unreadable)?
            {
                let brief = a
                    .brief_file
                    .map(std::fs::read_to_string)
                    .transpose()
                    .map_err(|error| unreadable(error.to_string()))?;
                if !brief
                    .as_deref()
                    .is_some_and(|brief| approved.in_brief(brief))
                {
                    return Err(unreadable(
                        "approved-triage-scope-missing-or-changed".to_owned(),
                    ));
                }
            }
        }
        let standing = record.in_scope.as_deref().unwrap_or_default();
        let scope = RelaunchScope::of(&a, standing)?;
        judge_relaunch_holds(
            path,
            lanes,
            intents,
            record,
            tracker,
            repo,
            scope.as_ref().map_or(standing, |scope| &scope.effective),
            a.heartbeat,
            env,
            host,
        )?;
        return Ok(LaunchJudgement::Relaunch {
            checkout_common: common,
            scope,
        });
    }
    let judged = judge(path, lanes, intents, a, env, host)?;
    match judged.join.as_ref().map(|join| join.holder) {
        Some(index) => check_join(a, judged, index, &lanes[index], host).map(LaunchJudgement::Join),
        None => Ok(LaunchJudgement::First(judged)),
    }
}

pub(super) fn judge_writing_relaunch<'a>(
    path: &Path,
    lanes: &'a [Lane],
    intents: &[Intent],
    a: &Admission,
    previous: &Lane,
    env: &Env,
    host: &Host,
) -> Result<LaunchJudgement<'a>> {
    let standing = previous.in_scope.as_deref().unwrap_or_default();
    let scope =
        RelaunchScope::of(a, standing)?.map_or_else(|| standing.to_vec(), |scope| scope.effective);
    let judged = judge_with_scope(path, lanes, intents, a, Some(scope), env, host, drop)?;
    if let Some(join) = &judged.join {
        // A carrier cannot take the commits already in this worktree.
        return Err(join.refusal(a.item));
    }
    Ok(LaunchJudgement::First(judged))
}

/// Judge the widened set at the holder's recorded tier before either
/// caller can admit the join.
fn check_join<'a>(
    a: &Admission,
    mut judged: Judged,
    index: usize,
    holder: &'a Lane,
    host: &Host,
) -> Result<CheckedJoin<'a>> {
    let tier = holder.extra.get("tier").and_then(Value::as_str);
    let dir = a.checkout().unwrap_or(Path::new(""));
    if let Some(tier) = tier.filter(|tier| *tier != super::tier::Cycle::Standard.word()) {
        let required = union(holder.touched_paths().unwrap_or_default(), &judged.touched);
        if let Some(needs) = wider_cycle(a.item, tier, &required, dir, host)? {
            return Err(Error::from(agent_runtime::Error::refused(
                "join-tier-narrower",
                &[
                    ("item", a.item),
                    ("holder", &holder.item),
                    ("tier", tier),
                    ("needs", needs.cycle.word()),
                ],
            )));
        }
    }
    judged.admit_companions(a.item, tier, dir, host);
    let (touched, excluded) = widened(holder, &judged.touched);
    let in_scope = union(
        holder.in_scope.as_deref().unwrap_or_default(),
        &judged.in_scope,
    );
    Ok(CheckedJoin {
        index,
        holder,
        touched,
        excluded,
        in_scope,
        candidate: judged.touched,
        candidate_checkout: judged.checkout_paths,
        candidate_scope: judged.in_scope,
    })
}

/// Record the checked join under the launch lock and tell the holder once
/// through its own mailbox. Answers the holder's record as written.
pub(super) fn join(
    path: &Path,
    doc: &mut Document,
    a: &Admission,
    checked: CheckedJoin,
    env: &Env,
    host: &Host,
) -> Result<Lane> {
    let CheckedJoin {
        index,
        holder,
        touched,
        excluded,
        in_scope,
        candidate,
        candidate_checkout,
        candidate_scope,
    } = checked;
    let rows = &holder.carried;
    // The holder's own entries are those no row names. A holder whose record
    // keeps no set was judged on its item's Location, which the record does
    // not keep, and a row with no `paths` hides which entries are its own:
    // either way no entry can be told the holder's, so the row names none.
    let brought = match holder.touched_paths() {
        Some(held) if rows.iter().all(|c| c.paths.is_some()) => Some(
            candidate
                .iter()
                .filter(|entry| {
                    !LanePaths::contains(held, entry)
                        || rows.iter().any(|c| c.holds(entry) == Some(true))
                        || candidate_checkout.iter().any(|name| {
                            LanePaths::name(&LanePaths::canonical(name)) == LanePaths::name(entry)
                                && !LanePaths::contains(holder.checkout_paths(), name)
                        })
                })
                .cloned()
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    // The releases the candidate's entries cover: the holder's own, which
    // the widening lifts, and those another row already holds lifted.
    let lifted: Vec<String> = holder
        .touched_excluded()
        .unwrap_or_default()
        .iter()
        .chain(rows.iter().flat_map(|c| &c.exclusions))
        .filter(|file| candidate.iter().any(|entry| covers(entry, file)))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let lifted_checkout = LanePaths::combine(
        holder
            .checkout_bound()
            .exclude
            .into_iter()
            .chain(rows.iter().flat_map(Carried::checkout_exclusions))
            .filter(|file| {
                candidate_checkout
                    .iter()
                    .any(|entry| LanePaths::physical_covers(entry, file))
            }),
    );
    let own_scope = holder.in_scope.as_deref().unwrap_or_default();
    let scope: Vec<String> = candidate_scope
        .iter()
        .filter(|entry| {
            !LanePaths::contains(own_scope, entry)
                || rows.iter().any(|c| LanePaths::contains(&c.in_scope, entry))
        })
        .cloned()
        .collect();
    let mut carried = rows.clone();
    let brought_checkout = candidate_checkout
        .iter()
        .filter(|name| {
            brought
                .as_ref()
                .is_some_and(|paths| LanePaths::contains(paths, &LanePaths::canonical(name)))
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut shared = holder.shared_paths().clone();
    if let (Some(held), Some(brought)) = (holder.touched_paths(), &brought) {
        shared.touched = LanePaths::combine(
            shared.touched.into_iter().chain(
                brought
                    .iter()
                    .filter(|entry| LanePaths::contains(held, entry) && holder.own_path(entry))
                    .cloned(),
            ),
        );
        let checkout = brought_checkout.iter().filter(|name| {
            LanePaths::contains(holder.checkout_paths(), name)
                && rows
                    .iter()
                    .all(|row| !LanePaths::contains(row.checkout_paths(), name))
        });
        shared.checkout = LanePaths::combine(shared.checkout.into_iter().chain(checkout.cloned()));
    }
    let log = doc
        .get("fleet_log")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let later_phase = match super::cycle::phase_window(holder, log) {
        phase @ Some(
            super::cycle::PhaseWindow::AfterClose(_)
            | super::cycle::PhaseWindow::AfterPriorLanding(_),
        ) => phase,
        phase @ Some(super::cycle::PhaseWindow::Phase(start))
            if holder.extra.contains_key(crate::state::PHASE_SINCE)
                && holder
                    .launched_at
                    .as_deref()
                    .and_then(agent_runtime::clock::epoch_secs)
                    .is_none_or(|launched| start > launched) =>
        {
            phase
        }
        Some(super::cycle::PhaseWindow::Phase(_) | super::cycle::PhaseWindow::Unread) | None => {
            None
        }
    };
    let at = match carried.iter_mut().find(|c| c.item == a.item) {
        Some(row) => {
            row.checkout_paths = Some(CheckoutProjection::Bound(NarrowedPaths {
                include: union(row.checkout_paths(), &brought_checkout),
                exclude: union(&row.checkout_exclusions(), &lifted_checkout),
            }));
            if let (Some(paths), Some(brought)) = (row.paths.as_mut(), brought) {
                *paths = union(paths, &brought);
            }
            row.exclusions = union(&row.exclusions, &lifted);
            row.in_scope = union(&row.in_scope, &scope);
            if later_phase.is_some_and(|phase| {
                phase.contains(env.now_secs)
                    && agent_runtime::clock::epoch_secs(&row.at)
                        .is_some_and(|at| !phase.contains(at))
            }) {
                row.at = env.iso();
            }
            row.at.clone()
        }
        None => {
            let at = env.iso();
            carried.push(Carried {
                item: a.item.to_owned(),
                tracker: a.tracker.map(str::to_owned),
                repo: a.repo.map(str::to_owned),
                at: at.clone(),
                paths: brought,
                checkout_paths: Some(CheckoutProjection::Bound(NarrowedPaths {
                    include: brought_checkout,
                    exclude: lifted_checkout,
                })),
                exclusions: lifted,
                in_scope: scope,
            });
            at
        }
    };
    let lane = lane_doc_mut(path, doc, index)?;
    let checkout = widened_checkout(holder, &candidate_checkout);
    update_paths(
        lane,
        holder,
        &touched,
        excluded.as_deref(),
        &in_scope,
        checkout,
    )?;
    stamp_admitted_paths(lane, &candidate, env)?;
    Lane::write_shared_paths(lane, &shared)?;
    write_carried(lane, carried, &touched, &in_scope)?;
    let widened = lane_at(path, doc, index)?;
    tell(
        path,
        &widened,
        &Notice {
            kind: NoticeKind::Joined,
            item: a.item,
            brief: a.brief_file,
            at: &at,
        },
        env,
        host,
    )?;
    Ok(widened)
}

/// Hand the carried `item` back to the launch queue, once its lane has
/// confirmed it never started the item. The row leaves the record, and so
/// does what its join added that no other row and not the lane's own item
/// still needs: its entries, its `in_scope` entries, and the lane's
/// releases its join lifted, restored where an entry left covers them.
/// The queue's read skips an item an in-flight lane carries, so the item is
/// a launch candidate again. A row with no `paths`, the unjoined one or one
/// staying, leaves the attribution unknown and refuses `paths-unattributed`;
/// an item staying on the lane whose launch blockers name the unjoined item
/// refuses `blocks-carried`, since it joined, or would join, only through
/// that item. A send to the lane that does not land writes nothing.
fn unjoin(
    path: &Path,
    doc: &mut Document,
    standing: Option<(usize, &Lane)>,
    request: &AdmitPaths,
    item: &str,
    env: &Env,
    host: &Host,
) -> Result<PathsAdmitted> {
    let refused = |cause: &str, extra: &[(&str, &str)]| {
        let mut fields = vec![("item", request.item.as_str()), ("carried", item)];
        fields.push(("cause", cause));
        fields.extend_from_slice(extra);
        Error::from(agent_runtime::Error::refused("admit-unjoin", &fields))
    };
    let (index, lane) = standing.ok_or_else(|| refused("lane-missing", &[]))?;
    let row = lane
        .carried
        .iter()
        .find(|c| c.item == item)
        .ok_or_else(|| refused("not-carried", &[]))?;
    let rest: Vec<Carried> = lane
        .carried
        .iter()
        .filter(|c| c.item != item)
        .cloned()
        .collect();
    if let Some(unknown) = lane.carried.iter().find(|c| c.paths.is_none()) {
        return Err(refused("paths-unattributed", &[("row", &unknown.item)]));
    }
    let staying = std::iter::once((&lane.item, lane.tracker.as_deref(), lane.repo.as_deref()))
        .chain(
            rest.iter()
                .map(|c| (&c.item, c.tracker.as_deref(), c.repo.as_deref())),
        );
    for (staying, tracker, repo) in staying {
        if blocked_by(staying, tracker, repo, item, host)? {
            return Err(refused("blocks-carried", &[("blocked", staying)]));
        }
    }
    let keeps =
        |entry: &str| lane.own_path(entry) || rest.iter().any(|c| c.holds(entry) == Some(true));
    let set = PathSet::from(lane);
    let include: Vec<String> = set
        .include
        .iter()
        .filter(|entry| row.holds(entry) != Some(true) || keeps(entry))
        .cloned()
        .collect();
    let in_scope: Vec<String> = lane
        .in_scope
        .iter()
        .flatten()
        .filter(|entry| {
            !LanePaths::contains(&row.in_scope, entry)
                || LanePaths::contains(&lane.shared_paths().in_scope, entry)
                || rest.iter().any(|c| LanePaths::contains(&c.in_scope, entry))
        })
        .cloned()
        .collect();
    let lane_doc = lane_doc_mut(path, doc, index)?;
    lane.migrate_paths(lane_doc)?;
    if lane.touched_paths().is_some() {
        let checkout_include = lane
            .checkout_paths()
            .iter()
            .filter(|entry| {
                LanePaths::contains(&include, &LanePaths::canonical(entry))
                    && (!LanePaths::contains(row.checkout_paths(), entry)
                        || LanePaths::contains(&lane.shared_paths().checkout, entry)
                        || rest
                            .iter()
                            .any(|c| LanePaths::contains(c.checkout_paths(), entry)))
            })
            .cloned()
            .collect::<Vec<_>>();
        let remaining_lifts =
            LanePaths::combine(rest.iter().flat_map(Carried::checkout_exclusions));
        let checkout_exclude = LanePaths::combine(
            lane.checkout_bound()
                .exclude
                .into_iter()
                .chain(
                    row.checkout_exclusions()
                        .into_iter()
                        .filter(|file| !LanePaths::contains(&remaining_lifts, file)),
                )
                .filter(|file| {
                    checkout_include
                        .iter()
                        .any(|entry| LanePaths::physical_covers(entry, file))
                }),
        );
        let checkout = NarrowedPaths {
            include: checkout_include,
            exclude: checkout_exclude,
        };
        let exclude = lane
            .touched_excluded()
            .map(|_| LanePaths::canonical_exclusions(&include, &checkout));
        set_paths(lane_doc, &include, exclude.as_deref(), checkout)?;
    }
    if lane.in_scope.is_some() {
        record::set(lane_doc, "in_scope", serde_json::to_value(&in_scope)?);
    }
    retain_admission_stamps(lane_doc, &include);
    let mut shared = lane.shared_paths().clone();
    shared
        .touched
        .retain(|entry| rest.iter().any(|c| c.holds(entry) == Some(true)));
    shared
        .in_scope
        .retain(|entry| rest.iter().any(|c| LanePaths::contains(&c.in_scope, entry)));
    shared.checkout.retain(|entry| {
        rest.iter()
            .any(|c| LanePaths::contains(c.checkout_paths(), entry))
    });
    Lane::write_shared_paths(lane_doc, &shared)?;
    write_carried(lane_doc, rest, &include, &in_scope)?;
    let narrowed = lane_at(path, doc, index)?;
    tell(
        path,
        &narrowed,
        &Notice {
            kind: NoticeKind::Unjoined,
            item,
            brief: None,
            at: &row.at,
        },
        env,
        host,
    )?;
    recorded_paths(path, doc, index)
}

/// Whether `staying`'s launch blockers, read whole up its container chain
/// as a launch reads them, name `item`. Only a `linear` item has launch
/// blockers; a read that cannot finish refuses as the launch does.
fn blocked_by(
    staying: &str,
    tracker: Option<&str>,
    repo: Option<&str>,
    item: &str,
    host: &Host,
) -> Result<bool> {
    let Some(tracker @ "linear") = tracker else {
        return Ok(false);
    };
    let unread = |cause: String| Error::LaunchBlockedUnread {
        item: staying.to_owned(),
        read: staying.to_owned(),
        cause,
    };
    let reads = host
        .admission
        .as_ref()
        .ok_or_else(|| unread("admission-reads-unavailable".to_owned()))?;
    let read = item_observation(reads, None, tracker, staying, repo).map_err(unread)?;
    match launch_blockers(staying, &read.item, |parent| {
        item_observation(reads, None, tracker, parent, repo)
    }) {
        Ok(()) => Ok(false),
        Err(Error::LaunchBlocked { blockers, .. }) => Ok(blockers.iter().any(|b| b == item)),
        Err(other) => Err(other),
    }
}

#[derive(Clone, Copy)]
enum NoticeKind {
    Joined,
    Unjoined,
}

/// What a holder is told of one carried item: its join, with the
/// candidate's brief, or its return to the launch queue.
struct Notice<'a> {
    kind: NoticeKind,
    item: &'a str,
    brief: Option<&'a Path>,
    /// The carried row's join stamp.
    at: &'a str,
}

impl NoticeKind {
    /// The directive's first word, the delivery's prefix and the refusal
    /// of a send that does not land.
    fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            NoticeKind::Joined => ("joined", "join", "join-unsent"),
            NoticeKind::Unjoined => ("unjoined", "unjoin", "unjoin-unsent"),
        }
    }
}

/// The notice written to the holder's own inbox through the mailbox
/// program its turn end reads, `lane-mail send --directive` on the
/// holder's recorded root, under the delivery
/// `<join|unjoin>-<item>@<launched_at>/<at>`, `at` being the carried row's
/// join stamp. The key lives as long as one join on the record that carries
/// the candidate: a relaunch keeps the record's `launched_at` and its
/// `carried`, so a repeated join lands once, while the mailbox at the root
/// outlives a record retention drops, so a fresh record's join is a new
/// delivery, and a join after an unjoin writes a new row and stamp. An
/// unjoin waits on its lane's confirmation, so a join and the next one of
/// the same item never share a second. The directive opens with
/// `joined item=<item> holder=<holder>` or `unjoined ...`, then the
/// holder's changed `Admitted paths:` line where it renders one, which
/// replaces the set its next dev round is delegated, so that round asks
/// for none of the paths the join already admitted and holds none the
/// unjoin released; a join's brief follows. A send that does not answer
/// delivered refuses `join-unsent` or `unjoin-unsent` with its cause, and
/// the launch lock's transition then writes nothing.
#[allow(
    clippy::disallowed_methods,
    reason = "the notice's directive file, created exclusively under the fleet's state directory for the mailbox program to read and removed after its send"
)]
fn tell(path: &Path, holder: &Lane, notice: &Notice, env: &Env, host: &Host) -> Result<()> {
    use std::io::Write;
    let (word, prefix, key) = notice.kind.words();
    let unsent = |cause: String| {
        Error::from(agent_runtime::Error::refused(
            key,
            &[
                ("item", notice.item),
                ("holder", &holder.item),
                ("cause", &cause),
            ],
        ))
    };
    let settings = host
        .accounts
        .ok_or_else(|| unsent("settings-unavailable".to_owned()))?;
    let root = holder
        .mail_root
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| unsent("mail-root-unrecorded".to_owned()))?;
    let brief = match notice.brief {
        Some(file) => std::fs::read_to_string(file)
            .map_err(|e| unsent(format!("brief-unreadable:{:?}", e.kind())))?,
        None => String::new(),
    };
    let dir = path.parent().unwrap_or(Path::new("")).join("join");
    std::fs::create_dir_all(&dir).map_err(|e| unsent(format!("dir:{:?}", e.kind())))?;
    let file = dir.join(format!(
        "{}.{prefix}.{}.directive",
        notice.item,
        env.round_id()
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .and_then(|mut f| {
            writeln!(f, "{word} item={} holder={}", notice.item, holder.item)?;
            if let Some(line) = holder.admitted_line() {
                writeln!(f, "{line}")?;
            }
            writeln!(f, "\n{brief}")
        })
        .map_err(|e| unsent(format!("write:{:?}", e.kind())))?;
    // The launch writes `launched_at` on every record it creates, so only a
    // hand-written row lacks one, and its key names the join alone.
    let delivery = match &holder.launched_at {
        Some(launched) => format!("{prefix}-{}@{launched}/{}", notice.item, notice.at),
        None => format!("{prefix}-{}@{}", notice.item, notice.at),
    };
    let sent = crate::mailbox::Mailbox::new(crate::effects::fleet_mailbox(settings).mail_program)
        .bounded(crate::mailbox::BOUND)
        .send_directive(
            &holder.item,
            crate::mailbox::Route::Local { root: Some(root) },
            &file,
            Some(&delivery),
            Some(root),
        );
    let _ = std::fs::remove_file(&file);
    sent.map(drop)
        .map_err(|refusal| unsent(refusal.to_string()))
}

enum Narrowing<'a> {
    /// A manual release leaves coverage beneath remaining entries intact.
    Remove {
        paths: &'a [String],
        before_relaunch: bool,
    },
    /// A publication replaces folder entries with changed files and
    /// keeps paths the lane is still entitled to work on.
    Published(&'a PublishedPaths),
}

fn can_narrow(lane: &Lane) -> bool {
    let cycle = lane
        .extra
        .get("tier")
        .and_then(Value::as_str)
        .and_then(super::tier::Cycle::parse);
    !lane.session_channel()
        && lane.surface.as_deref() == Some("tmux")
        && matches!(
            cycle,
            Some(super::tier::Cycle::Small | super::tier::Cycle::Standard)
        )
}

fn admitted_at(extra: &Document) -> Result<BTreeMap<String, u64>> {
    extra
        .get(PATHS_ADMITTED_AT)
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(Error::from)
}

fn stamp_admitted_paths(lane: &mut Document, added: &[String], env: &Env) -> Result<()> {
    if !added.is_empty() {
        let mut at = admitted_at(lane)?;
        for path in added {
            let stamp = at.entry(LanePaths::name(path).to_owned()).or_default();
            *stamp = (*stamp).max(env.now_secs);
        }
        record::set(lane, PATHS_ADMITTED_AT, serde_json::to_value(at)?);
    }
    Ok(())
}

fn retain_admission_stamps(lane: &mut Document, include: &[String]) {
    if let Some(stamps) = lane
        .get_mut(PATHS_ADMITTED_AT)
        .and_then(Value::as_object_mut)
    {
        stamps.retain(|entry, _| LanePaths::contains(include, entry));
    }
}

#[derive(Deserialize, PartialEq, Eq)]
struct BranchPublication {
    id: String,
    head: String,
    #[serde(flatten)]
    proof: PublicationProof,
    send: PublishedRef,
    at: u64,
    branch_pull: Option<PublishedPull>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct PublishedPull {
    worktree: Option<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum PublicationProof {
    Unavailable { hold_evidence_unread: String },
    Clean { hold_base: String },
}

#[derive(Deserialize, PartialEq, Eq)]
struct PublishedRef {
    version: u32,
    repositories: Vec<String>,
    #[serde(rename = "ref")]
    reference: String,
    head: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct HoldComparison {
    attempt: String,
    head: String,
    base: String,
}

struct HoldUnread {
    head: Option<String>,
    read: &'static str,
    cause: String,
}

impl HoldUnread {
    fn new(head: Option<&str>, read: &'static str, cause: impl ToString) -> Self {
        Self {
            head: head.map(str::to_owned),
            read,
            cause: cause.to_string(),
        }
    }

    fn line(&self, lane: &Lane) -> String {
        format!(
            "launch-hold-narrow-unread item={} head={} read={} cause={}",
            lane.item.escape_debug(),
            self.head.as_deref().unwrap_or("-").escape_debug(),
            self.read,
            self.cause.escape_debug(),
        )
    }
}

type HoldRead<T> = std::result::Result<T, HoldUnread>;

/// Read the publication and leave decoding the stages to the comparison
/// that needs them. A missing workflow or legacy proof leaves the hold.
#[allow(
    clippy::disallowed_methods,
    reason = "reads the lane's publication and dev stage from its local or hosted item state"
)]
fn clean_branch_push(
    path: &Path,
    clis: &Clis,
    lane: &Lane,
    head: Option<&str>,
) -> HoldRead<Option<(BranchPublication, Document)>> {
    use crate::watch::hosted::{self, Answer};
    let unread = |cause| HoldUnread::new(head, "workflow-state", cause);
    let local = hosted::host_of(lane) == "local";
    let doc = if local {
        state::load(path)
            .map_err(|error| unread(error.to_string()))?
            .map(|snapshot| snapshot.doc)
    } else {
        match hosted::item_document(&clis.scripts, lane) {
            Answer::Live(doc) => Some(doc),
            Answer::Gone => None,
            Answer::Unreadable { cause } => return Err(unread(cause)),
        }
    };
    let Some(doc) = doc else { return Ok(None) };
    let Some(attempt) = doc.get("push_attempt").filter(|attempt| {
        attempt["state"] == "confirmed"
            && matches!(attempt["mode"].as_str(), Some("branch" | "checkpoint"))
            && attempt.get("round").is_none()
            && attempt["preserve"] != true
            && (attempt["clean_worktree"] == true || !attempt["hold_evidence_unread"].is_null())
    }) else {
        return Ok(None);
    };
    let push_unread = |error| HoldUnread::new(attempt["head"].as_str(), "push-attempt", error);
    let push: BranchPublication = serde_json::from_value(attempt.clone()).map_err(push_unread)?;
    if push.send.version != 1
        || push.send.repositories.is_empty()
        || push.send.repositories.iter().any(String::is_empty)
    {
        return Ok(None);
    }
    let Some(session_since) = lane.session_since.as_deref().and_then(hosted::epoch_of) else {
        return Ok(None);
    };
    let Some(branch) = push.send.reference.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    let owns_branch = doc
        .get("branch")
        .and_then(Value::as_str)
        .filter(|recorded| !recorded.is_empty())
        .map_or_else(
            || branch.eq_ignore_ascii_case(&lane.item),
            |recorded| recorded == branch,
        );
    Ok((push.at > session_since
        && owns_branch
        && super::artifact::sha(&push.head)
        && push.send.head == push.head)
        .then_some((push, doc)))
}

fn closed_edit_round(path: &Path, doc: &Document, push: &BranchPublication) -> HoldRead<bool> {
    let item = state::ItemState::view(path, doc)
        .map_err(|error| HoldUnread::new(Some(&push.head), "dev-round", error))?;
    Ok(item
        .accepted_dev()
        .and_then(|(_, stage)| stage.end)
        .is_some_and(|end| end <= push.at)
        && !item.stages.iter().any(|stage| {
            matches!(
                stage.kind,
                StageKind::Dev | StageKind::Implement | StageKind::Fix
            ) && stage.superseded != Some(true)
                && stage.end.is_none()
        }))
}

struct PublishedPaths {
    include: Vec<String>,
    materialized: Vec<String>,
    own: Vec<String>,
    own_checkout: Vec<String>,
}

struct PublishedHold<'a> {
    lane: &'a Lane,
    item_path: PathBuf,
    push: BranchPublication,
    comparison: HoldComparison,
    paths: PublishedPaths,
}

fn current_published_tip(
    clis: &Clis,
    settings: &Settings,
    lane: &Lane,
    push: &BranchPublication,
) -> HoldRead<bool> {
    use crate::watch::hosted;
    let unread = |cause| HoldUnread::new(Some(&push.head), "worktree-head", cause);
    let root = hosted::mail_root(lane).map_err(|cause| unread(cause.to_owned()))?;
    let branch = push.send.reference.trim_start_matches("refs/heads/");
    let host = hosted::host_of(lane);
    if host == "local" {
        let root = Path::new(root);
        if let Some(recorded) = push
            .branch_pull
            .as_ref()
            .and_then(|pull| pull.worktree.as_deref())
        {
            let resolve = |path: &Path| {
                path.canonicalize()
                    .map_err(|cause| unread(format!("{}: {cause}", path.display())))
            };
            if resolve(Path::new(recorded))? != resolve(root)? {
                return Ok(false);
            }
        }
        if !super::push::matches_branch_tip(root, &push.send.reference, &push.head)
            .map_err(unread)?
            || !publication_checkout_clean(root, settings)
                .map_err(|cause| HoldUnread::new(Some(&push.head), "worktree-status", cause))?
        {
            return Ok(false);
        }
    } else {
        let head = hosted::worktree_head_evidence(&clis.scripts, host, &lane.item, root, false)
            .map_err(unread)?;
        if !head.is_some_and(|head| head.branch == branch && head.head == push.head) {
            return Ok(false);
        }
    }
    hosted_publication_ref(&clis.gh, &clis.resolver, branch, &push.send)
        .map_err(|cause| HoldUnread::new(Some(&push.head), "push-destination", cause))
}

pub(crate) const WORKTREE_INDEX_ARGS: &[&str] = &["ls-files", "--stage", "-v", "-z"];

pub(crate) struct WorktreeIndexEntry<'a> {
    pub(crate) path: &'a Path,
    pub(crate) gitlink: bool,
    hidden_from_status: bool,
}

pub(crate) fn worktree_index_entries(
    index: &[u8],
) -> impl Iterator<Item = std::result::Result<WorktreeIndexEntry<'_>, &'static str>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    index.split_inclusive(|byte| *byte == 0).map(|entry| {
        // `-v --stage -z`: `<tag> <mode> <oid> <stage>\t<path>\0`.
        // Lowercase tags and S mean Git may skip checking the file.
        let [tag, b' ', rest @ ..] = entry else {
            return Err("ls-files: missing index tag");
        };
        let Some(tab) = rest.iter().position(|byte| *byte == b'\t') else {
            return Err("ls-files: index entry names no path");
        };
        let name = rest[tab + 1..]
            .strip_suffix(b"\0")
            .filter(|name| !name.is_empty())
            .ok_or("ls-files: incomplete index entry")?;
        Ok(WorktreeIndexEntry {
            path: Path::new(OsStr::from_bytes(name)),
            gitlink: rest[..tab].starts_with(b"160000 "),
            hidden_from_status: tag.is_ascii_lowercase() || *tag == b'S',
        })
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "reads the registered checkout before taking the fleet launch lock"
)]
fn publication_checkout_clean(
    root: &Path,
    settings: &Settings,
) -> std::result::Result<bool, String> {
    use std::ffi::OsStr;
    use std::io::ErrorKind;

    let git = |root: &Path, operation, args: &[&str]| {
        let mut argv = vec![
            "--no-optional-locks",
            "--git-dir=.git",
            "--work-tree=.",
            "-c",
            "core.fsmonitor=false",
        ];
        argv.extend_from_slice(args);
        let output = host::run_tagged_in(
            TAG,
            "git",
            Path::new("git"),
            operation,
            &argv,
            host::Place {
                cwd: Some(root),
                env: &[("GIT_NO_LAZY_FETCH", OsStr::new("1"))],
            },
            READ_TIMEOUT,
        )
        .map_err(|error| format!("{operation}: {error}"))?;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err(format!(
                "{operation} {}: {}",
                root.display(),
                crate::provider::cause_line(&host::stderr_text(&output))
            ));
        }
        Ok(output.stdout)
    };
    let managed_link = |path: &Path| {
        // Resolve the helper from the watch's install, never from a lane's
        // checkout. The lane's common checkout supplies only settings.
        let error = |what: &str, cause: &dyn std::fmt::Display| format!("{what}: {cause}");
        let cli = &settings.worktree_cli;
        let cli = if cli.is_absolute() {
            cli.clone()
        } else {
            cli.to_str()
                .and_then(crate::ready::on_path)
                .ok_or("worktree-helper: executable unavailable")?
        };
        let lib = cli
            .canonicalize()
            .map_err(|e| error("worktree-helper-executable", &e))?
            .with_file_name("lib");
        let main = agent_runtime::settings::roots(root)
            .map_err(|e| error("worktree-link-roots", &e))?
            .common;
        let bash = crate::ready::on_path("bash").ok_or("worktree-link: bash unavailable")?;
        let output = host::run_tagged_in(
            TAG,
            "bash",
            &bash,
            "publication-managed-link",
            &[
                "-c",
                r#"
. "$WORKTREE_SUPPORT/messages.sh" || exit 2
. "$WORKTREE_SUPPORT/kendex-env.sh" || exit 2
. "$WORKTREE_SUPPORT/links.sh" || exit 2
declare -F is_managed_symlink_path >/dev/null || exit 2
kendex_load_project_env "$PROJECT_ROOT" -- WORKTREE_SYMLINKS || exit 2
is_managed_symlink_path "$CHECKOUT" "$ENTRY"
"#,
            ],
            host::Place {
                cwd: Some(&settings.roots.project),
                env: &[
                    ("BASH_ENV", OsStr::new("")),
                    ("WORKTREE_SUPPORT", lib.as_os_str()),
                    ("PROJECT_ROOT", main.as_os_str()),
                    ("CHECKOUT", root.as_os_str()),
                    ("ENTRY", path.as_os_str()),
                ],
            },
            READ_TIMEOUT,
        )
        .map_err(|e| error("publication-managed-link", &e))?;
        match output.status.code() {
            Some(code @ (0 | 1)) if output.stderr.is_empty() => Ok(code == 0),
            _ => Err(format!(
                "publication-managed-link {}: {}",
                path.display(),
                crate::provider::cause_line(&host::stderr_text(&output))
            )),
        }
    };
    let mut checkouts = vec![root.to_path_buf()];
    while let Some(checkout) = checkouts.pop() {
        // Require the tracked symlink type but honor the checkout's
        // executable-bit setting. Git checks gitlink commit IDs here;
        // each child gets its own status, regardless of submodule ignore config.
        if !git(
            &checkout,
            "publication-status",
            &[
                "-c",
                "core.symlinks=true",
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=dirty",
            ],
        )?
        .is_empty()
        {
            return Ok(false);
        }
        let index = git(&checkout, "publication-index", WORKTREE_INDEX_ARGS)?;
        // The shared parser supplies the path and flags. This check also
        // needs the mode and object ID, which worktree close does not use.
        let records = index.split_inclusive(|byte| *byte == 0);
        for (record, entry) in records.zip(worktree_index_entries(&index)) {
            let entry = entry?;
            if !entry.hidden_from_status && !entry.gitlink {
                continue;
            }
            let path = checkout.join(entry.path);
            let mut fields = record.splitn(4, |byte| *byte == b' ').skip(1);
            let mode = fields.next().ok_or("publication-index: missing mode")?;
            let oid = fields
                .next()
                .ok_or("publication-index: missing object id")?;
            let oid =
                std::str::from_utf8(oid).map_err(|_| "publication-index: non-text object id")?;
            if !super::artifact::sha(oid) {
                return Err("publication-index: invalid object id".to_owned());
            }
            let unread =
                |error: std::io::Error| format!("index path {}: {}", path.display(), error.kind());
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    if entry.hidden_from_status {
                        return Ok(false);
                    }
                    continue;
                }
                Err(error) => return Err(unread(error)),
            };
            if entry.hidden_from_status {
                if checkout != root || entry.gitlink || !metadata.is_symlink() {
                    return Ok(false);
                }
                if mode == b"120000" {
                    let target = std::fs::read_link(&path).map_err(unread)?;
                    if git(
                        &checkout,
                        "publication-link-blob",
                        &["cat-file", "blob", oid],
                    )? == target.as_os_str().as_encoded_bytes()
                    {
                        continue;
                    }
                }
                if managed_link(entry.path)? {
                    continue;
                }
                return Ok(false);
            }
            if !metadata.is_dir() {
                return Ok(false);
            }
            match std::fs::symlink_metadata(path.join(".git")) {
                Ok(_) => {
                    if git(
                        &path,
                        "publication-submodule-head",
                        &["rev-parse", "--verify", "HEAD"],
                    )?
                    .strip_suffix(b"\n")
                        != Some(oid.as_bytes())
                    {
                        return Ok(false);
                    }
                    checkouts.push(path);
                    continue;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(unread(error)),
            }
            // Git status leaves a deinitialized gitlink directory unscanned.
            if std::fs::read_dir(&path)
                .and_then(|mut entries| entries.next().transpose())
                .map_err(unread)?
                .is_some()
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// An attached head, a tracking ref or a pull request does not prove the
/// send reached every recorded destination. A lane record does not grant
/// the watch access to a different transport.
fn hosted_publication_ref(
    gh: &Path,
    resolver: &Path,
    branch: &str,
    send: &PublishedRef,
) -> std::result::Result<bool, ReadFailure> {
    #[derive(Deserialize)]
    struct GitReference {
        #[serde(rename = "ref")]
        reference: String,
        object: GitObject,
    }

    #[derive(Deserialize)]
    struct GitObject {
        sha: String,
    }

    let gh =
        crate::watch::github::handle(gh).adding_env(vec![("GH_HOST".into(), "github.com".into())]);
    let branch = crate::verify::segment(branch);
    for destination in &send.repositories {
        let repo =
            crate::repo::public_endpoint(resolver, destination, crate::repo::EndpointHost::Remote)
                .map_err(|cause| format!("hosted push destination: {cause}"))?;
        let path = format!("repos/{repo}/git/ref/heads/{branch}");
        let remote: GitReference = gh
            .object("publication-ref", &path)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                format!(
                    "remote-ref-unavailable repo={repo} ref={} status=404",
                    send.reference
                )
            })?;
        if remote.reference != send.reference || remote.object.sha != send.head {
            return Ok(false);
        }
    }
    Ok(true)
}

fn publication_paths(lane: &Lane, at: u64, files: Vec<String>) -> Result<Option<PublishedPaths>> {
    let set = PathSet::from(lane);
    let admitted_at = admitted_at(&lane.extra)?;
    let mut keep = Vec::new();
    let mut materialized = Vec::new();
    let mut own = lane.shared_paths().touched.clone();
    let mut own_checkout = lane.shared_paths().checkout.clone();
    let checkout = lane.checkout_bound();
    let carrier_checkout: Vec<_> = lane
        .checkout_paths()
        .iter()
        .filter(|entry| {
            LanePaths::contains(&lane.shared_paths().checkout, entry)
                || lane
                    .carried
                    .iter()
                    .all(|row| !LanePaths::contains(row.checkout_paths(), entry))
        })
        .cloned()
        .collect();
    // An unattributed legacy row leaves the standing hold intact.
    for carried in &lane.carried {
        let Some(paths) = &carried.paths else {
            return Ok(None);
        };
        keep.extend(paths.iter().cloned());
    }
    keep.extend(
        set.include
            .iter()
            .filter(|path| {
                LanePaths::is_legacy_list(path) || {
                    admitted_at
                        .get(LanePaths::name(path))
                        .is_some_and(|stamp| *stamp >= at)
                }
            })
            .cloned(),
    );
    let files = LanePaths::read(&files, None, PathInput::Git).map_err(|cause| {
        Error::from(agent_runtime::Error::refused(
            "publication-path",
            &[("cause", &cause)],
        ))
    })?;
    for file in files {
        let mut covering = set
            .include
            .iter()
            .filter(|entry| covers(entry, &file) && !set.excludes(entry, &file));
        if let Some(first) = covering.next() {
            // Materializing the lane's own folder must preserve its claim
            // if a joined item happened to hold the exact file as well.
            // An already recorded literal is safe to attribute without
            // interpreting the braces or introducing a new spelling.
            if !LanePaths::contains(set.include, &file) {
                LanePaths::read_one(&file, None, PathInput::Request).map_err(|cause| {
                    Error::from(agent_runtime::Error::refused(
                        "publication-path",
                        &[("cause", &cause)],
                    ))
                })?;
            }
            if std::iter::once(first)
                .chain(covering)
                .any(|entry| lane.own_path(entry))
            {
                own.push(file.clone());
                own_checkout.extend(LanePaths::project(
                    &file,
                    &carrier_checkout,
                    &checkout.exclude,
                ));
            }
            materialized.push(file.clone());
            keep.push(file);
        }
    }
    Ok(Some(PublishedPaths {
        include: LanePaths::combine(keep),
        materialized: LanePaths::combine(materialized),
        own: LanePaths::combine(own),
        own_checkout: LanePaths::combine(own_checkout),
    }))
}

fn published_hold<'a>(
    fleet: &Path,
    settings: &Settings,
    clis: &Clis,
    lane: &'a Lane,
    default_repo: Option<&str>,
    reads: &HeartbeatReads,
) -> HoldRead<Option<PublishedHold<'a>>> {
    if lane.status != LaneStatus::Running
        || !can_narrow(lane)
        || lane.admitted_paths().is_none_or(<[_]>::is_empty)
    {
        return Ok(None);
    }
    let fleet_dir = fleet.parent().unwrap_or(Path::new(""));
    let local_dir;
    let dir = if crate::watch::hosted::host_of(lane) == "local" {
        let Ok(root) = crate::watch::hosted::mail_root(lane) else {
            return Ok(None);
        };
        local_dir = crate::watch::lanes::local_state_dir(
            Path::new(root),
            &settings.roots.project,
            fleet_dir,
        )
        .map_err(|cause| HoldUnread::new(None, "workflow-state", cause))?;
        local_dir.as_path()
    } else {
        fleet_dir
    };
    let path = state::item_path(dir, &lane.item);
    let Some((push, doc)) = clean_branch_push(&path, clis, lane, None)? else {
        return Ok(None);
    };
    let unread = |read, cause| HoldUnread::new(Some(&push.head), read, cause);
    let Some(repo) = lane.repo.as_deref().or(default_repo) else {
        return Err(unread("repo", "repository unrecorded".to_owned()));
    };
    let repo = repo.to_ascii_lowercase();
    let branch = push.send.reference.trim_start_matches("refs/heads/");
    let pulls = reads
        .listing(&clis.gh, &repo)
        .map_err(|cause| unread("open-pulls", cause))?;
    let mut targets = pulls.iter().filter(|row| {
        row.pull.state == "open"
            && row.pull.head.branch == branch
            && row.pull.head.sha == push.head
            && head_repo_matches(&row.pull, &repo) == Some(true)
    });
    let target = targets.next();
    if targets.next().is_some() {
        return Ok(None);
    }
    let recorded_base = match &push.proof {
        PublicationProof::Clean { hold_base } => hold_base.as_str(),
        PublicationProof::Unavailable {
            hold_evidence_unread,
        } => {
            if closed_edit_round(&path, &doc, &push)?
                && current_published_tip(clis, settings, lane, &push)?
            {
                return Err(unread("publisher-proof", hold_evidence_unread.clone()));
            }
            return Ok(None);
        }
    };
    let base = target.map_or(recorded_base, |row| row.pull.base.sha.as_str());
    if !super::artifact::sha(base) {
        return Err(unread("comparison-base", "invalid commit".to_owned()));
    }
    let comparison = HoldComparison {
        attempt: push.id.clone(),
        head: push.head.clone(),
        base: base.to_owned(),
    };
    let narrowed: Option<HoldComparison> = record::field(fleet, &lane.extra, NARROWED_PUBLICATION)
        .map_err(|error| unread("narrowed-publication", error.to_string()))?;
    if narrowed.as_ref() == Some(&comparison) || !closed_edit_round(&path, &doc, &push)? {
        return Ok(None);
    }
    let gh = crate::watch::github::handle(&clis.gh);
    let files = compare_branch_files(&gh, &repo, base, &push.head);
    if !current_published_tip(clis, settings, lane, &push)? {
        return Ok(None);
    }
    let files = files.map_err(|cause| unread("comparison", cause))?;
    // Check hosted state again after the comparison, outside the launch lock.
    if crate::watch::hosted::host_of(lane) != "local" {
        let Some((latest, doc)) = clean_branch_push(&path, clis, lane, Some(&push.head))? else {
            return Ok(None);
        };
        if latest != push || !closed_edit_round(&path, &doc, &latest)? {
            return Ok(None);
        }
    }
    let paths = publication_paths(lane, push.at, files)
        .map_err(|error| unread("admitted-paths", error.to_string()))?;
    Ok(paths.map(|paths| PublishedHold {
        lane,
        item_path: path,
        push,
        comparison,
        paths,
    }))
}

/// Read GitHub and the provider before taking the launch lock. A change
/// to the observed lane, including another admission, keeps its hold for
/// the next pass. The writer uses the same lock as widening and launch.
#[allow(
    clippy::disallowed_methods,
    reason = "the fleet path narrowing transition shares the launch lock and the journal write check"
)]
pub(crate) fn narrow_published_holds(
    path: &Path,
    fleet: &state::FleetState,
    default_repo: Option<&str>,
    host: &Host,
    reads: &HeartbeatReads,
    locking: Locking,
    unread: &mut impl FnMut(String),
) -> Result<Vec<String>> {
    let (Some(admission), Some(settings)) = (&host.admission, host.accounts) else {
        return Ok(Vec::new());
    };
    let clis = &admission.clis;
    let holds: Vec<_> = fleet
        .lanes
        .iter()
        .filter_map(
            |lane| match published_hold(path, settings, clis, lane, default_repo, reads) {
                Ok(hold) => hold,
                Err(error) => {
                    unread(error.line(lane));
                    None
                }
            },
        )
        .collect();
    if holds.is_empty() {
        return Ok(Vec::new());
    }
    let recheck_unread = RefCell::new(Vec::new());
    let result = record::locked(&occupancy::launch_lock_base(path), locking, || {
        agent_runtime::journal::commit(path, locking, &|| {}, |doc| {
            let current = lanes(path, doc)?;
            let mut lines = Vec::new();
            for hold in &holds {
                let Some((index, lane)) = current
                    .iter()
                    .enumerate()
                    .find(|(_, lane)| *lane == hold.lane)
                else {
                    continue;
                };
                if crate::watch::hosted::host_of(lane) == "local" {
                    match local_hold_is_current(&hold.item_path, clis, lane, &hold.push) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(error) => {
                            recheck_unread.borrow_mut().push(error.line(lane));
                            continue;
                        }
                    }
                }
                let admitted = narrow(
                    path,
                    doc,
                    Some((index, lane)),
                    &lane.item,
                    Narrowing::Published(&hold.paths),
                )?;
                record::set(
                    lane_doc_mut(path, doc, index)?,
                    NARROWED_PUBLICATION,
                    serde_json::to_value(&hold.comparison)?,
                );
                if lane.narrowed_paths().as_ref() != Some(&admitted) {
                    lines.push(format!(
                        "launch-hold-narrowed item={} head={} admitted={}",
                        lane.item,
                        hold.push.head,
                        serde_json::to_string(&admitted)?,
                    ));
                }
            }
            Ok(lines)
        })
    });
    for line in recheck_unread.into_inner() {
        unread(line);
    }
    result
}

fn local_hold_is_current(
    item_path: &Path,
    clis: &Clis,
    lane: &Lane,
    push: &BranchPublication,
) -> HoldRead<bool> {
    let root = crate::watch::hosted::mail_root(lane)
        .map_err(|cause| HoldUnread::new(Some(&push.head), "worktree-head", cause))?;
    if !super::push::matches_branch_tip(Path::new(root), &push.send.reference, &push.head)
        .map_err(|error| HoldUnread::new(Some(&push.head), "worktree-head", error))?
    {
        return Ok(false);
    }
    let Some((latest, doc)) = clean_branch_push(item_path, clis, lane, Some(&push.head))? else {
        return Ok(false);
    };
    Ok(latest == *push && closed_edit_round(item_path, &doc, &latest)?)
}

fn narrow(
    path: &Path,
    doc: &mut Document,
    standing: Option<(usize, &Lane)>,
    item: &str,
    narrowing: Narrowing<'_>,
) -> Result<NarrowedPaths> {
    let refused = |cause: &str| {
        Error::from(agent_runtime::Error::refused(
            "admit-narrow",
            &[("item", item), ("cause", cause)],
        ))
    };
    let removed = match &narrowing {
        Narrowing::Remove { paths: removed, .. } => {
            if removed.is_empty() {
                return Err(refused("paths-empty"));
            }
            let include = standing
                .and_then(|(_, lane)| lane.touched_paths())
                .unwrap_or_default();
            let mut paths = Vec::new();
            for path in *removed {
                let literal = LanePaths::read_one(path, None, PathInput::Stored)
                    .map_err(|cause| refused(&cause))?;
                if literal
                    .iter()
                    .all(|path| LanePaths::contains(include, path))
                {
                    paths.extend(literal);
                } else {
                    paths.extend(
                        LanePaths::read_one(path, None, PathInput::Release)
                            .map_err(|cause| refused(&cause))?,
                    );
                }
            }
            LanePaths::combine(paths)
        }
        Narrowing::Published(_) => Vec::new(),
    };
    let (index, lane) = standing.ok_or_else(|| refused("lane-missing"))?;
    if lane.status != LaneStatus::Running
        && !matches!(
            narrowing,
            Narrowing::Remove {
                before_relaunch: true,
                ..
            }
        )
    {
        return Err(refused("lane-not-running"));
    }
    // Micro work and cloud sessions edit directly, and surface records
    // outside tmux do not launch with the delegated path bound.
    if !can_narrow(lane) {
        return Err(refused("lane-workflow-unsupported"));
    }
    let include = lane
        .admitted_paths()
        .ok_or_else(|| refused("lane-unbounded"))?;
    let set = PathSet::from(lane);
    // Every entry one released name changes is held by one and the same
    // carried item, or the release could take a path the lane's own item
    // or another carried item still needs: entries nest, so two rows can
    // admit one file through different entries.
    if !lane.carried.is_empty() {
        for name in &removed {
            let mut sole = None;
            let changed = include.iter().filter(|entry| {
                shared_name(entry, name).is_some_and(|file| !set.excludes(entry, file))
            });
            for entry in changed {
                let alone = match (holder(lane, entry), sole) {
                    (Holder::Row(row), None) => {
                        sole = Some(row);
                        true
                    }
                    (Holder::Row(row), Some(first)) => row == first,
                    (Holder::Own | Holder::Unclear, _) => false,
                };
                if !alone {
                    return Err(Error::from(agent_runtime::Error::refused(
                        "admit-narrow-joined-paths",
                        &[("item", item), ("file", entry)],
                    )));
                }
            }
        }
    }
    let (include, published) = match narrowing {
        Narrowing::Published(paths) => (paths.include.clone(), Some(paths)),
        Narrowing::Remove { .. } => (
            include
                .iter()
                .filter(|entry| !removed.iter().any(|name| covers(name, entry)))
                .cloned()
                .collect(),
            None,
        ),
    };
    let lane_doc = lane_doc_mut(path, doc, index)?;
    lane.migrate_paths(lane_doc)?;
    let previous_checkout = lane.checkout_bound();
    let checkout = NarrowedPaths {
        include: LanePaths::combine(
            previous_checkout
                .include
                .iter()
                .filter(|path| LanePaths::contains(&include, &LanePaths::canonical(path)))
                .cloned()
                .chain(
                    published
                        .into_iter()
                        .flat_map(|paths| &paths.materialized)
                        .flat_map(|path| {
                            LanePaths::project(
                                path,
                                &previous_checkout.include,
                                &previous_checkout.exclude,
                            )
                        }),
                ),
        ),
        exclude: LanePaths::combine(
            previous_checkout
                .exclude
                .iter()
                .cloned()
                .chain(LanePaths::checkout_exclusions(&removed))
                .filter(|file| {
                    include
                        .iter()
                        .any(|entry| covers(entry, &LanePaths::canonical(file)))
                }),
        ),
    };
    let exclude = LanePaths::canonical_exclusions(&include, &checkout);
    set_paths(lane_doc, &include, Some(&exclude), checkout.clone())?;
    retain_admission_stamps(lane_doc, &include);
    // A released entry leaves its row, and a release the narrowing makes
    // again is no longer one the row's join holds lifted.
    if !lane.carried.is_empty() {
        let mut carried = lane.carried.clone();
        for row in &mut carried {
            let prior_row_checkout = row.checkout_paths().to_vec();
            let materialized: Vec<_> = published
                .into_iter()
                .flat_map(|paths| &paths.materialized)
                .filter(|path| {
                    row.paths
                        .iter()
                        .flatten()
                        .any(|entry| covers(entry, path) && !set.excludes(entry, path))
                })
                .cloned()
                .collect();
            let row_checkout = LanePaths::combine(
                prior_row_checkout
                    .iter()
                    .filter(|path| LanePaths::contains(&include, &LanePaths::canonical(path)))
                    .cloned()
                    .chain(materialized.iter().flat_map(|path| {
                        LanePaths::project(path, &prior_row_checkout, &previous_checkout.exclude)
                    })),
            );
            let mut row_exclude = row.checkout_exclusions();
            row_exclude.retain(|file| {
                !LanePaths::contains(&checkout.exclude, file)
                    && !published.is_some_and(|paths| {
                        LanePaths::contains(&paths.materialized, &LanePaths::canonical(file))
                            && LanePaths::contains(&paths.own_checkout, file)
                    })
                    && include
                        .iter()
                        .any(|entry| covers(entry, &LanePaths::canonical(file)))
            });
            row.checkout_paths = Some(CheckoutProjection::Bound(NarrowedPaths {
                include: row_checkout,
                exclude: row_exclude,
            }));
            if let Some(paths) = row.paths.as_mut() {
                paths.retain(|entry| LanePaths::contains(&include, entry));
                *paths = union(paths, &materialized);
            }
            row.exclusions.retain(|file| {
                !LanePaths::contains(&exclude, file)
                    && !published.is_some_and(|paths| {
                        LanePaths::contains(&paths.materialized, file)
                            && LanePaths::contains(&paths.own, file)
                    })
                    && include.iter().any(|entry| covers(entry, file))
            });
        }
        let mut shared = lane.shared_paths().clone();
        if let Some(paths) = published {
            shared.touched = union(&shared.touched, &paths.own);
            shared.checkout = union(&shared.checkout, &paths.own_checkout);
        }
        shared
            .touched
            .retain(|entry| carried.iter().any(|row| row.holds(entry) == Some(true)));
        shared.checkout.retain(|entry| {
            carried
                .iter()
                .any(|row| LanePaths::contains(row.checkout_paths(), entry))
        });
        Lane::write_shared_paths(lane_doc, &shared)?;
        write_carried(
            lane_doc,
            carried,
            &include,
            lane.in_scope.as_deref().unwrap_or_default(),
        )?;
    }
    Ok(checkout)
}

/// Who holds one entry of a lane's set: its own item where no carried row
/// names it, the one row naming it, or no single holder where two rows
/// name it or a row's holdings are unknown.
#[derive(Clone, Copy)]
enum Holder {
    Own,
    Row(usize),
    Unclear,
}

fn holder(lane: &Lane, entry: &str) -> Holder {
    if LanePaths::contains(&lane.shared_paths().touched, entry) {
        return Holder::Unclear;
    }
    let mut held = None;
    for (index, row) in lane.carried.iter().enumerate() {
        match (row.holds(entry), held) {
            (None, _) | (Some(true), Some(_)) => return Holder::Unclear,
            (Some(true), None) => held = Some(index),
            (Some(false), _) => {}
        }
    }
    held.map_or(Holder::Own, Holder::Row)
}

fn recorded_paths(path: &Path, doc: &Document, index: usize) -> Result<PathsAdmitted> {
    let lane = lane_at(path, doc, index)?;
    Ok(PathsAdmitted {
        touched: lane.checkout_paths().to_vec(),
        admitted_paths: lane.admitted_paths().map(|_| lane.checkout_bound()),
        in_scope: lane.in_scope.clone().unwrap_or_default(),
        lane: Some(Box::new(lane)),
        recorded: true,
    })
}

// An explicit grant to the carrier outlasts unjoin of a row also holding it.
fn shared_carrier_scope(lane: &Lane, requested: &[String]) -> Vec<String> {
    LanePaths::combine(
        lane.shared_paths()
            .in_scope
            .iter()
            .chain(requested.iter().filter(|entry| {
                lane.carried
                    .iter()
                    .any(|row| LanePaths::contains(&row.in_scope, entry))
            }))
            .cloned(),
    )
}

/// The `admit-paths` transition runs under the launch lock. A narrowing
/// releases paths. A stopped or parked lane that yields can record
/// additions before its relaunch judges them against the current holders.
pub(super) fn admit_paths(
    path: &Path,
    doc: &mut Document,
    r: &AdmitPaths,
    env: &Env,
    host: &Host,
) -> Result<PathsAdmitted> {
    let lanes = lanes(path, doc)?;
    let position = lanes.iter().position(|l| l.item == r.item);
    if let Some(index) = position
        && lanes[index].status == LaneStatus::Done
    {
        return Err(Error::LaneDone {
            item: r.item.clone(),
        });
    }
    // A standing lane's paths are judged in its own repository, the one its
    // holders are compared in: a request naming none takes the lane's, and
    // one naming another is refused.
    let repo = match position.map(|i| lanes[i].repo.as_deref()) {
        None => r.repo.as_deref(),
        Some(lane_repo) => match (r.repo.as_deref(), lane_repo) {
            (None, lane_repo) => lane_repo,
            (Some(asked), Some(lane_repo)) if asked.eq_ignore_ascii_case(lane_repo) => {
                Some(lane_repo)
            }
            (Some(asked), lane_repo) => {
                return Err(Error::from(agent_runtime::Error::refused(
                    "lane-repo-conflict",
                    &[
                        ("item", &r.item),
                        ("repo", asked),
                        ("lane_repo", lane_repo.unwrap_or("none")),
                    ],
                )));
            }
        },
    };
    let standing = position.map(|i| (i, &lanes[i]));
    let removed = match r.mode()? {
        AdmitMode::Unjoin(item) => return unjoin(path, doc, standing, r, item, env, host),
        AdmitMode::Narrow(removed) => Some(removed),
        AdmitMode::Add => None,
    };
    let waiting = standing
        .filter(|(_, lane)| matches!(lane.status, LaneStatus::Stopped | LaneStatus::Parked));
    let intents = if removed.is_none() || waiting.is_some() {
        intents(path, doc)?
    } else {
        Vec::new()
    };
    let before_relaunch = waiting.is_some_and(|(_, lane)| {
        matches!(holding(lane, &intents, env, host), Holding::Yields)
            // Holding read both recorded process identities. A local pane
            // without one still needs the session-end judgement.
            && (lane.host.is_some()
                || lane.launch.as_ref().and_then(occupancy::identity_of).is_some()
                || super::lane::ended(lane, host).is_ok())
    });
    if let Some(removed) = removed {
        narrow(
            path,
            doc,
            standing,
            &r.item,
            Narrowing::Remove {
                paths: removed,
                before_relaunch,
            },
        )?;
        return recorded_paths(path, doc, position.expect("narrowed a standing lane"));
    }
    let launch = if before_relaunch {
        Launch::BeforeRelaunch
    } else {
        Launch::Added
    };
    let standing_scope = position
        .and_then(|i| lanes[i].in_scope.clone())
        .unwrap_or_default();
    let requested_scope = LanePaths::read(&r.in_scope, r.repo_dir.as_deref(), PathInput::Request)
        .map_err(|cause| Error::TouchedUnreadable {
        item: r.item.clone(),
        read: "in-scope",
        cause,
    })?;
    let in_scope = union(&standing_scope, &requested_scope);
    let mut refused_paths = Vec::new();
    let judged = judge_with_scope(
        path,
        &lanes,
        &intents,
        &Admission {
            item: &r.item,
            tracker: r.tracker.as_deref(),
            repo,
            brief_file: r.brief_file.as_deref(),
            repo_dir: r.repo_dir.as_deref(),
            scope_range: r.scope_range.as_ref(),
            in_scope: &in_scope,
            paths: &r.paths,
            launch,
            local: None,
            read_only: position.is_some_and(|i| lanes[i].read_only),
            heartbeat: None,
            alert_verdicts: &[],
            triage_decisions: doc.get("triage_decisions"),
        },
        None,
        env,
        host,
        |paths| refused_paths = paths,
    );
    let judged = match judged {
        Ok(judged) => judged,
        Err(error) => {
            if matches!(error, Error::LaunchOverlap { .. })
                && let Some(index) = position
            {
                let ask = state::RefusedPathAsk {
                    paths: refused_paths,
                    in_scope: requested_scope,
                };
                record::set(
                    lane_doc_mut(path, doc, index)?,
                    state::REFUSED_PATH_ASK,
                    serde_json::to_value(ask)?,
                );
            }
            return Err(error);
        }
    };
    let Some(index) = position else {
        return Ok(PathsAdmitted {
            lane: None,
            touched: judged.checkout_paths,
            admitted_paths: None,
            in_scope: judged.in_scope,
            recorded: false,
        });
    };
    let standing = &lanes[index];
    let added_checkout = LanePaths::read_checkout(
        &judged.checkout_paths,
        standing.mail_root.as_deref().map(Path::new),
        PathInput::Request,
    )
    .map_err(|cause| Error::TouchedUnreadable {
        item: r.item.clone(),
        read: "paths",
        cause,
    })?;
    let added = LanePaths::identities(&added_checkout);
    let (touched, excluded) = widened(standing, &added);
    // An addition by the carrier also claims an entry a carried item
    // already owns. Keep both attributions for release and unjoin.
    let mut carried = standing.carried.clone();
    let mut shared = standing.shared_paths().clone();
    shared.touched = LanePaths::combine(
        shared.touched.into_iter().chain(
            added
                .iter()
                .filter(|entry| carried.iter().any(|row| row.holds(entry) == Some(true)))
                .cloned(),
        ),
    );
    shared.in_scope = shared_carrier_scope(standing, &requested_scope);
    shared.checkout = LanePaths::combine(
        shared.checkout.into_iter().chain(
            added_checkout
                .iter()
                .filter(|entry| {
                    carried
                        .iter()
                        .any(|row| LanePaths::contains(row.checkout_paths(), entry))
                })
                .cloned(),
        ),
    );
    for row in &mut carried {
        let mut lifts = row.checkout_exclusions();
        lifts.retain(|file| {
            !added_checkout
                .iter()
                .any(|entry| LanePaths::physical_covers(entry, file))
        });
        row.checkout_paths = Some(CheckoutProjection::Bound(NarrowedPaths {
            include: row.checkout_paths().to_vec(),
            exclude: lifts,
        }));
        row.exclusions
            .retain(|file| !added.iter().any(|entry| covers(entry, file)));
    }
    let lane = lane_doc_mut(path, doc, index)?;
    let checkout = widened_checkout(standing, &added_checkout);
    update_paths(
        lane,
        standing,
        &touched,
        excluded.as_deref(),
        &judged.in_scope,
        checkout,
    )?;
    stamp_admitted_paths(lane, &added, env)?;
    record::delete(lane, state::REFUSED_PATH_ASK);
    Lane::write_shared_paths(lane, &shared)?;
    write_carried(lane, carried, &touched, &judged.in_scope)?;
    recorded_paths(path, doc, index)
}

/// How long one read may take: a tracker call, or `harness-only` over a
/// range.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The runner tag the admission's reads are counted under.
const TAG: &str = "admission";

/// The linear package's `issues get ID --format=safe`
/// (`lib/formatters.sh` `format_issue_with_bundle`): the description, the
/// label names, the flattened children, the in-PR bundle mark, the
/// container's id and the launch blockers its one classifier judges.
/// `blocked_by_launch` has no default: a bundle formatter without the field
/// answers `None`, which the gate refuses rather than reads as no blocker.
#[derive(Deserialize)]
struct LinearIssue {
    #[serde(default)]
    description: String,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    children: Vec<Value>,
    #[serde(default)]
    in_pr_bundle: bool,
    uuid: Option<String>,
    #[serde(default)]
    owner_ask: bool,
    #[serde(default)]
    parent_id: String,
    blocked_by_launch: Option<Vec<String>>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    state_type: String,
    #[serde(default)]
    launch_policy: Nullable<LinearLaunchPolicy>,
}

/// The safe issue read binds these roles to the issue's team. The
/// Verifying role requires both its configured name and its state type.
#[derive(Deserialize)]
struct LinearLaunchPolicy {
    blocked_label: String,
    verifying: bool,
}

/// `gh issue view N --repo R --json body,labels`: the body and the labels
/// as `{name}` objects.
#[derive(Deserialize)]
struct GithubIssue {
    #[serde(default)]
    body: String,
    #[serde(default)]
    labels: Vec<GithubLabel>,
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct GithubLabel {
    name: String,
}

/// Run `cli` with `args` through the one runner, answering its stdout; a
/// run that could not start or exited nonzero is the failure's cause.
#[allow(
    clippy::disallowed_methods,
    reason = "the admission's reads of the tracker, gh and the change-scope path reader through agent-runtime's one runner, no effect on a lane or a controller"
)]
fn read_stdout(
    program: &'static str,
    cli: &Path,
    read: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, ReadFailure> {
    let output =
        host::run_tagged(TAG, program, cli, read, args, READ_TIMEOUT).map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{read} {}: {}",
            output.status,
            crate::provider::cause_line(&host::stderr_text(&output))
        ));
    }
    Ok(output.stdout)
}

#[derive(Deserialize)]
struct TriageDecision {
    uuid: String,
    phase: TriagePhase,
    launch: Option<TriageLaunch>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum TriagePhase {
    Planned,
    Waiting,
    Applying,
    Verified,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum TriageLaunch {
    Location {
        line: String,
        comment: String,
        author: String,
    },
    Approved {
        repo: String,
        number: u64,
        ask: String,
        answer: String,
        body: String,
    },
}

/// The approved body travels in the fleet-generated launch brief so the
/// lane and its delegate use the same body that supplied admitted paths.
#[derive(Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ApprovedBrief {
    uuid: String,
    ask: String,
    answer: String,
    body: String,
}

const APPROVED_TRIAGE_SCOPE: &str = "Approved Triage scope: ";

impl ApprovedBrief {
    fn in_brief(&self, brief: &str) -> bool {
        let mut scopes = brief
            .lines()
            .filter_map(|line| line.strip_prefix(APPROVED_TRIAGE_SCOPE));
        scopes
            .next()
            .and_then(|scope| serde_json::from_str::<Self>(scope).ok())
            .as_ref()
            == Some(self)
            && scopes.next().is_none()
    }
}

/// A recovery keeps the admitted lane's item and repository. Use the same
/// fleet binding to prepare its brief and to judge the locked relaunch.
fn approved_relaunch_scope(
    decisions: Option<&Value>,
    item: &str,
    repo: Option<&str>,
) -> std::result::Result<Option<ApprovedBrief>, ReadFailure> {
    let uuid = decisions
        .and_then(|rows| rows.get(item))
        .and_then(|decision| decision["uuid"].as_str());
    match triage_launch(decisions, item, uuid, repo)? {
        Some(TriageLaunch::Approved {
            ask, answer, body, ..
        }) => Ok(Some(ApprovedBrief {
            uuid: uuid
                .expect("the approved decision supplied its UUID")
                .to_owned(),
            ask,
            answer,
            body,
        })),
        _ => Ok(None),
    }
}

/// Compose the scope before recovery can prepare the predecessor's close.
#[allow(
    clippy::disallowed_methods,
    reason = "the relaunch composer reads the same fleet record as locked admission before preparing a close"
)]
pub(crate) fn bind_relaunch_brief(
    fleet: &Path,
    item: &str,
    repo: Option<&str>,
    brief: String,
) -> std::result::Result<String, ReadFailure> {
    let snapshot = state::load(fleet)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "triage-fleet-record-missing".to_owned())?;
    let Some(approved) = approved_relaunch_scope(snapshot.doc.get("triage_decisions"), item, repo)?
    else {
        return Ok(brief);
    };
    let scope = serde_json::to_string(&approved).map_err(|error| error.to_string())?;
    Ok(format!("{brief}\n{APPROVED_TRIAGE_SCOPE}{scope}\n"))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the heartbeat's single lazy snapshot of the fleet's durable Triage decisions before queuing launches"
)]
fn read_triage_decisions(path: &Path) -> std::result::Result<Option<Value>, ReadFailure> {
    state::load(path)
        .map(|snapshot| snapshot.and_then(|snapshot| snapshot.doc.get("triage_decisions").cloned()))
        .map_err(|error| error.to_string())
}

fn triage_launch(
    decisions: Option<&Value>,
    item: &str,
    uuid: Option<&str>,
    repo: Option<&str>,
) -> std::result::Result<Option<TriageLaunch>, ReadFailure> {
    let Some(decisions) = decisions.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let rows = decisions
        .as_object()
        .ok_or_else(|| "triage-decisions-not-an-object".to_owned())?;
    let Some(row) = rows.get(item).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let decision: TriageDecision =
        serde_json::from_value(row.clone()).map_err(|error| error.to_string())?;
    if decision.uuid.is_empty() || uuid != Some(decision.uuid.as_str()) {
        return Err("triage-decision-issue-changed".to_owned());
    }
    if decision.phase != TriagePhase::Verified {
        return Err("triage-decision-pending".to_owned());
    }
    match &decision.launch {
        Some(TriageLaunch::Location {
            line,
            comment,
            author,
        }) if !is_location_line(line) || comment.is_empty() || author.is_empty() => {
            return Err("triage-location-unverified".to_owned());
        }
        Some(TriageLaunch::Approved {
            repo: approved_repo,
            number,
            ask,
            answer,
            body,
        }) if !repo.is_some_and(|repo| repo.eq_ignore_ascii_case(approved_repo))
            || *number == 0
            || ask.is_empty()
            || answer.is_empty()
            || !location_paths(body, None).is_ok_and(|paths| !paths.is_empty()) =>
        {
            return Err("triage-approved-scope-unverified".to_owned());
        }
        _ => {}
    }
    Ok(decision.launch)
}

#[derive(Deserialize)]
struct TriageComment {
    #[serde(default)]
    id: String,
    #[serde(default)]
    user_id: String,
    #[serde(default)]
    bot_actor_id: Nullable<String>,
    body: String,
    created_at: String,
}

impl TriageComment {
    fn actor(&self) -> std::result::Result<&str, ReadFailure> {
        match &self.bot_actor_id {
            Nullable::Present(id) if !id.is_empty() => Ok(id),
            Nullable::Null if !self.user_id.is_empty() => Ok(&self.user_id),
            _ => Err(format!("triage-comment-author-unread comment={}", self.id)),
        }
    }
}

/// The Location line in the newest legacy Triage contract that lane launch
/// would copy into its brief for a Linear item without one.
fn read_triage_location(
    clis: &Clis,
    item: &str,
) -> std::result::Result<Option<String>, ReadFailure> {
    let stdout = read_stdout(
        "linear",
        &clis.tracker,
        "triage-location",
        &["comments", "list", item, "--format=safe"],
    )?;
    let comments: Vec<TriageComment> =
        serde_json::from_slice(&stdout).map_err(|e| format!("triage-location: {e}"))?;
    let newest = newest_triage_contract(comments.iter())?;
    Ok(newest.and_then(|(_, comment)| {
        let mut lines = comment.body.lines();
        lines.find(|line| is_location_line(line)).map(str::to_owned)
    }))
}

fn newest_triage_contract<'a>(
    comments: impl Iterator<Item = &'a TriageComment>,
) -> std::result::Result<Option<(jiff::Timestamp, &'a TriageComment)>, ReadFailure> {
    let mut newest = None;
    for comment in
        comments.filter(|comment| comment.body.lines().next() == Some("Triage contract:"))
    {
        let stamp = comment
            .created_at
            .parse::<jiff::Timestamp>()
            .map_err(|e| format!("triage-location: created_at: {e}"))?;
        if newest.as_ref().is_none_or(|(at, _)| stamp > *at) {
            newest = Some((stamp, comment));
        }
    }
    Ok(newest)
}

pub(crate) fn read_triage_checklist(
    settings: &Settings,
    item: &str,
) -> std::result::Result<Option<String>, ReadFailure> {
    let fleet = state::item_path(&settings.state_dir, state::FLEET_KEY);
    let decisions = read_triage_decisions(&fleet)?;
    let uuid = decisions
        .as_ref()
        .and_then(|rows| rows[item]["uuid"].as_str());
    let binding = triage_launch(decisions.as_ref(), item, uuid, None)?;
    let stdout = read_stdout(
        "linear",
        &settings.reads.tracker_cli,
        "triage-checklist",
        &["comments", "bulk-list", item, "--format=safe"],
    )?;
    let rows: BTreeMap<String, Vec<TriageComment>> =
        serde_json::from_slice(&stdout).map_err(|e| format!("triage-checklist: {e}"))?;
    let comments = rows.get(item).ok_or("triage-comments-item-unread")?;
    let candidates = comments.iter().filter(|candidate| match &binding {
        Some(TriageLaunch::Location {
            comment, author, ..
        }) => candidate.id == *comment && candidate.actor().ok() == Some(author),
        _ => true,
    });
    let mut candidates_amendment = comments
        .iter()
        .filter(|comment| comment.body.starts_with("Triage contract amendment:"));
    let Some((at, contract)) = newest_triage_contract(candidates)? else {
        return match candidates_amendment.next() {
            None if binding.is_none() => Ok(None),
            _ => Err("triage-contract-comment-unread".into()),
        };
    };
    let author = contract.actor()?;
    let mut amendments = Vec::new();
    for comment in candidates_amendment {
        let stamp = comment
            .created_at
            .parse::<jiff::Timestamp>()
            .map_err(|e| format!("triage-checklist: created_at: {e}"))?;
        if stamp > at && comment.actor()? == author {
            amendments.push((stamp, comment.body.as_str()));
        }
    }
    amendments.sort_by_key(|(stamp, _)| *stamp);
    let mut sections = vec![contract.body.as_str()];
    sections.extend(amendments.into_iter().map(|(_, body)| body));
    Ok(Some(sections.join("\n\n## Done when\n\n")))
}

/// The production item read: the linear CLI's bundle read for a `linear`
/// item, `gh issue view` for a `github` item keyed `issue-N`.
pub(super) fn read_item(
    clis: &Clis,
    tracker: &str,
    item: &str,
    repo: Option<&str>,
) -> std::result::Result<ItemRead, ReadFailure> {
    read_tracker_item(clis, tracker, item, repo, false).map(|read| read.item)
}

fn read_tracker_item(
    clis: &Clis,
    tracker: &str,
    item: &str,
    repo: Option<&str>,
    dispatch: bool,
) -> std::result::Result<TrackerItem, ReadFailure> {
    match tracker {
        "linear" => {
            let stdout = read_stdout(
                "linear",
                &clis.tracker,
                "issue-read",
                &["issues", "get", item, "--format=safe"],
            )?;
            let issue: LinearIssue =
                serde_json::from_slice(&stdout).map_err(|e| format!("issue-read: {e}"))?;
            let state = dispatch.then_some(TrackerState::Linear {
                name: issue.state,
                kind: issue.state_type,
                policy: issue.launch_policy,
            });
            let item = ItemRead {
                body: issue.description,
                labels: issue.labels,
                children: issue.children.len(),
                uuid: issue.uuid,
                in_pr_bundle: issue.in_pr_bundle,
                owner_ask: issue.owner_ask,
                parent_id: Some(issue.parent_id).filter(|p| !p.is_empty()),
                blocked_by_launch: issue.blocked_by_launch,
            };
            Ok(TrackerItem { item, state })
        }
        "github" => {
            let number = item
                .strip_prefix("issue-")
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| "key-form".to_owned())?;
            let repo = repo.ok_or_else(|| "repo-unnamed".to_owned())?;
            let read = "issue-view";
            let answer = Gh::new(&clis.gh)
                .tagged(TAG)
                .run(
                    read,
                    &[
                        "issue",
                        "view",
                        number,
                        "--repo",
                        repo,
                        "--json",
                        if dispatch {
                            "body,labels,state"
                        } else {
                            "body,labels"
                        },
                    ],
                    None,
                )
                .map_err(|unrun| unrun.detail())?;
            let stdout = match answer {
                Answer::Printed { stdout, .. } => stdout,
                Answer::Failed(failed) => {
                    return Err(format!(
                        "{read} {}: {}",
                        failed.status,
                        crate::provider::cause_line(&failed.stderr)
                    ));
                }
            };
            let issue: GithubIssue =
                serde_json::from_slice(&stdout).map_err(|e| format!("issue-view: {e}"))?;
            let state = dispatch.then_some(TrackerState::Github(issue.state));
            let item = ItemRead {
                body: issue.body,
                labels: issue.labels.into_iter().map(|l| l.name).collect(),
                children: 0,
                uuid: None,
                in_pr_bundle: false,
                owner_ask: false,
                parent_id: None,
                blocked_by_launch: None,
            };
            Ok(TrackerItem { item, state })
        }
        other => Err(format!("tracker-unknown:{other}")),
    }
}

/// The production range read: the change-scope package's `harness-only`
/// over the range in the checkout, its changed paths written to stdout
/// (`--paths-output`), one per line, ahead of the one line its stdout
/// documents, the verdict `harness_only=true|false`, which is dropped.
pub(super) fn read_range_paths(
    scope_paths: &Path,
    repo_dir: &Path,
    range: &ScopeRange,
) -> std::result::Result<Vec<String>, ReadFailure> {
    let dir = repo_dir.display().to_string();
    let stdout = read_stdout(
        "harness-only",
        scope_paths,
        "range-paths",
        &[
            "--event",
            "pull_request",
            "--base",
            &range.base,
            "--head",
            &range.head,
            "--repo",
            &dir,
            "--output",
            "/dev/null",
            "--paths-output",
            "/dev/stdout",
        ],
    )?;
    let text = String::from_utf8(stdout).map_err(|e| format!("range-paths: {e}"))?;
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    match lines.pop() {
        Some("harness_only=true" | "harness_only=false") => {}
        other => return Err(format!("range-paths: no verdict line, found {other:?}")),
    }
    Ok(lines.into_iter().map(str::to_owned).collect())
}

/// The label the pull-request reads carry in a `gh` refusal.
const PULLS_READ: &str = "pr-holders";

/// The production checkout read: git's common directory for `dir`,
/// resolved, and the `owner/name` its `origin` names ([`crate::repo::origin`]),
/// `None` where it has no origin or one off github.com; `None` for a
/// directory git reads as in no repository, and any other failure of git (a
/// directory that does not stand, a repository git cannot read) or of the
/// resolver the cause.
#[allow(
    clippy::disallowed_methods,
    reason = "the admission's reads of a checkout's repository through the one runner; they act on nothing"
)]
fn read_checkout(clis: &Clis, dir: &Path) -> std::result::Result<Option<Repository>, ReadFailure> {
    let place = dir.display().to_string();
    // git's "not a git repository" is read by its words, which a translated
    // git words otherwise: the C locale outranks `LANGUAGE` too.
    let c_locale = [("LC_ALL", std::ffi::OsStr::new("C"))];
    let output = host::run_tagged_in(
        TAG,
        "git",
        Path::new("git"),
        "common-dir",
        &[
            "-C",
            &place,
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ],
        host::Place {
            cwd: None,
            env: &c_locale,
        },
        READ_TIMEOUT,
    )
    .map_err(|e| e.to_string())?;
    if !output.status.success() {
        if host::stderr_text(&output).starts_with("fatal: not a git repository") {
            return Ok(None);
        }
        return Err(format!(
            "common-dir {}: {}",
            output.status,
            crate::provider::cause_line(&host::stderr_text(&output))
        ));
    }
    let common = host::stdout_text(&output);
    let root = std::fs::canonicalize(&common).map_err(|e| format!("common-dir {common}: {e}"))?;
    let slug = match crate::repo::origin(&clis.resolver, dir) {
        Ok(slug) => Some(slug),
        Err(crate::repo::Unread::Unresolved) => None,
        Err(unread) => return Err(format!("origin {unread}")),
    };
    Ok(Some(Repository { root, slug }))
}

/// `teams get TEAM --format=safe` (`lib/formatters.sh`
/// `format_team_single`): the team's key, which prefixes its items'
/// identifiers.
#[derive(Deserialize)]
struct LinearTeam {
    key: String,
}

/// The production team read: the key the linear CLI answers for a team
/// key or name; an answer with no key is the failure.
fn read_team_key(clis: &Clis, team: &str) -> std::result::Result<String, ReadFailure> {
    let stdout = read_stdout(
        "linear",
        &clis.tracker,
        "team-read",
        &["teams", "get", team, "--format=safe"],
    )?;
    let read: LinearTeam =
        serde_json::from_slice(&stdout).map_err(|e| format!("team-read: {e}"))?;
    Some(read.key)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| "team-read: key-empty".to_owned())
}

/// The production pull-request read: the open same-repository pull
/// requests of the repository the request names, else of the checkout it
/// names ([`crate::repo::of`]), `None` where it names neither, through the
/// one `gh api` transport: the open list paged to a short page, each pull
/// request read by number for its state and head. A closed one, a fork's
/// and a deleted fork's are left out. A repository that cannot be named, a
/// failed call, a 404, a member the documented shapes do not decode or a
/// state outside the documented pair is the failure, named by read.
fn read_open_pulls(
    clis: &Clis,
    repo: Option<&str>,
    repo_dir: Option<&Path>,
) -> std::result::Result<Option<OpenPulls>, PullsFailure> {
    let Some(slug) = open_pull_repo(clis, repo, repo_dir)? else {
        return Ok(None);
    };
    let failed = |read: &'static str, cause: String| PullsFailure {
        read,
        repo: slug.clone(),
        cause,
    };
    let gh = crate::watch::github::handle(&clis.gh);
    let repo = slug.to_ascii_lowercase();
    let listed: Vec<Pull> = gh
        .list(PULLS_READ, &format!("repos/{repo}/pulls?state=open"))
        .map_err(|e| failed("pulls", e.to_string()))?
        .ok_or_else(|| failed("pulls", "not-found".to_owned()))?;
    read_open_details(
        clis,
        &slug,
        listed.into_iter().map(|pull| pull.number),
        OpenPullScope::All,
    )
    .map(Some)
}

fn open_pull_repo(
    clis: &Clis,
    repo: Option<&str>,
    repo_dir: Option<&Path>,
) -> std::result::Result<Option<String>, PullsFailure> {
    let slug = match (repo, repo_dir) {
        (Some(named), _) => {
            crate::verify::validate_repo(named).map_err(|_| PullsFailure {
                read: "repo",
                repo: named.to_owned(),
                cause: format!("slug-form: {named}"),
            })?;
            named.to_owned()
        }
        (None, Some(dir)) => {
            crate::repo::of(&clis.resolver, dir).map_err(|unread| PullsFailure {
                read: "repo",
                repo: dir.display().to_string(),
                cause: unread.to_string(),
            })?
        }
        (None, None) => return Ok(None),
    };
    Ok(Some(slug))
}

/// Widening only needs details of PRs a narrowed holder could own.
/// The list rules out known forks. GitHub can return a null head repo
/// for a deleted fork, so ownership candidates still need a detail read.
fn read_narrowed_pulls<'a>(
    clis: &Clis,
    admission: &Admission,
    repo_dir: Option<&Path>,
    fleet: &Path,
    lanes: &'a [Lane],
) -> Result<(Option<OpenPulls>, Vec<PullOwner<'a>>)> {
    let failed = |failure: PullsFailure| failure.for_item(admission.item);
    let Some(slug) = open_pull_repo(clis, admission.repo, repo_dir).map_err(failed)? else {
        return Ok((None, Vec::new()));
    };
    let local_reads = HeartbeatReads::default();
    let reads = admission.heartbeat.unwrap_or(&local_reads);
    let listed = reads
        .listing(&clis.gh, &slug.to_ascii_lowercase())
        .map_err(|cause| PullsFailure {
            read: "pulls",
            repo: slug.clone(),
            cause,
        })
        .map_err(failed)?;
    let mut candidates = listed
        .iter()
        .map(|entry| &entry.pull)
        .filter(|pull| head_repo_matches(pull, &slug) != Some(false))
        .peekable();
    if candidates.peek().is_none() {
        return Ok((None, Vec::new()));
    }
    let owners = read_pr_owners(fleet, lanes, admission.repo)?;
    let numbers = candidates
        .filter(|pull| {
            pull_owner(&owners, pull.number, &pull.head.branch, &slug)
                .is_some_and(|owner| owns_narrowed_hold(owner.lane, admission.item))
        })
        .map(|pull| pull.number);
    let pulls =
        read_open_details(clis, &slug, numbers, OpenPullScope::NarrowedHolders).map_err(failed)?;
    Ok((Some(pulls), owners))
}

fn head_repo_matches(pull: &Pull, repo: &str) -> Option<bool> {
    match &pull.head.repo {
        Nullable::Present(head) => Some(head.full_name.eq_ignore_ascii_case(repo)),
        Nullable::Null | Nullable::Absent => None,
    }
}

enum OpenPullScope {
    All,
    NarrowedHolders,
}

fn read_open_details(
    clis: &Clis,
    slug: &str,
    numbers: impl IntoIterator<Item = u64>,
    scope: OpenPullScope,
) -> std::result::Result<OpenPulls, PullsFailure> {
    let failed = |cause| PullsFailure {
        read: "pull",
        repo: slug.to_owned(),
        cause,
    };
    let gh = crate::watch::github::handle(&clis.gh);
    let repo = slug.to_ascii_lowercase();
    let mut out = Vec::new();
    for number in numbers {
        let pull: Pull = gh
            .object(PULLS_READ, &format!("repos/{repo}/pulls/{number}"))
            .map_err(|e| failed(format!("#{number}: {e}")))?
            .ok_or_else(|| failed(format!("#{number}: not-found")))?;
        match (pull.state.as_str(), head_repo_matches(&pull, &repo)) {
            ("open", Some(true)) => {}
            ("open", None) if matches!(scope, OpenPullScope::NarrowedHolders) => {
                // The lane may already have released this pull's paths.
                return Err(failed(format!("#{number}: head.repo unavailable")));
            }
            ("open" | "closed", _) => continue,
            (other, _) => return Err(failed(format!("#{number}: state {other:?}"))),
        }
        out.push(OpenPull {
            number,
            branch: pull.head.branch,
            body: pull.body,
            // Branch names can be chosen by anyone. GitHub identifies the
            // PR by user.login in its Dependabot automation guide:
            // https://docs.github.com/en/code-security/tutorials/secure-your-dependencies/automate-dependabot-with-actions
            dependabot: matches!(
                pull.user,
                Nullable::Present(user) if user.login == "dependabot[bot]" && user.kind == "Bot"
            ),
            changed_files: pull.changed_files.present().copied(),
        });
    }
    Ok(OpenPulls {
        repo: slug.to_owned(),
        pulls: out,
    })
}

/// Read both sides of a rename. The files endpoint can truncate the list,
/// so its count must match the pull request's detail before it clears a path.
fn read_pull_files(
    clis: &Clis,
    repo: &str,
    pull: &OpenPull,
) -> std::result::Result<Vec<String>, ReadFailure> {
    let number = pull.number;
    let changed = pull
        .changed_files
        .ok_or_else(|| format!("#{number}: changed_files absent"))?;
    let repo = repo.to_ascii_lowercase();
    let gh = crate::watch::github::handle(&clis.gh);
    let files: Vec<PullFile> = gh
        .list(PULLS_READ, &format!("repos/{repo}/pulls/{number}/files"))
        .map_err(|e| format!("#{number}: {e}"))?
        .ok_or_else(|| format!("#{number}: not-found"))?;
    if files.len() as u64 != changed {
        return Err(format!("#{number}: {} of {changed} files", files.len()));
    }
    Ok(both_sides(files))
}

/// Each file's path, and its earlier one where it was renamed.
fn both_sides(files: Vec<PullFile>) -> Vec<String> {
    let mut paths = Vec::with_capacity(files.len());
    for file in files {
        paths.extend(file.previous_filename.present().cloned());
        paths.push(file.filename);
    }
    paths
}

/// The label the branch reads carry in a `gh` refusal.
const BRANCH_READ: &str = "holder-branch";

/// The most changed files the compare endpoint lists, for the whole
/// comparison (repos, "Compare two commits"): a list this long may be cut.
const COMPARE_FILES_MAX: usize = 300;

/// `GET /repos/{owner}/{repo}` (repos, `full-repository`): its default
/// branch, required.
#[derive(Deserialize)]
struct RepoDefault {
    default_branch: String,
}

/// `GET /repos/{owner}/{repo}/compare/{base}...{head}` (repos,
/// `commit-comparison`): the changed files from the merge base to the head,
/// `files` optional.
#[derive(Deserialize)]
struct Comparison {
    #[serde(default)]
    files: Option<Vec<PullFile>>,
}

fn compare_branch_files(
    gh: &Gh,
    repo: &str,
    base: &str,
    head: &str,
) -> std::result::Result<Vec<String>, String> {
    let compared: Comparison = gh
        .object(
            BRANCH_READ,
            &format!("repos/{repo}/compare/{base}...{head}"),
        )
        .map_err(|e| format!("compare-unread {e}"))?
        .ok_or_else(|| format!("head-unpushed head={head}"))?;
    let files = compared.files.ok_or_else(|| "files-absent".to_owned())?;
    if files.len() >= COMPARE_FILES_MAX {
        return Err(format!("files-capped files={}", files.len()));
    }
    Ok(both_sides(files))
}

/// The production branch read: the hosted lane's head, read on its host
/// ([`crate::watch::hosted::worktree_head`]), then GitHub's comparison of
/// that commit with the repository's default branch. GitHub compares commit
/// SHAs it holds, so a 404 is a head the lane has not pushed, whose commits
/// may change any path. A lane's fresh worktree stands on its base commit,
/// which GitHub holds.
fn read_branch_change(clis: &Clis, lane: &Lane) -> std::result::Result<BranchChange, BranchUnread> {
    let unread = |branch: Option<&str>, cause: String| BranchUnread {
        branch: branch.map(str::to_owned),
        cause,
    };
    let root = lane
        .mail_root
        .as_deref()
        .filter(|root| !root.is_empty())
        .ok_or_else(|| unread(None, "worktree-unrecorded".to_owned()))?;
    let head = crate::watch::hosted::worktree_head(
        &clis.scripts,
        crate::watch::hosted::host_of(lane),
        &lane.item,
        root,
    )
    .map_err(|()| unread(None, "head-unread".to_owned()))?;
    let branch = Some(head.branch.as_str());
    let repo = lane
        .repo
        .as_deref()
        .ok_or_else(|| unread(branch, "repo-unnamed".to_owned()))?
        .to_ascii_lowercase();
    let gh = crate::watch::github::handle(&clis.gh);
    let base: RepoDefault = gh
        .object(BRANCH_READ, &format!("repos/{repo}"))
        .map_err(|e| unread(branch, format!("repo-unread {e}")))?
        .ok_or_else(|| unread(branch, "repo-absent".to_owned()))?;
    let files = compare_branch_files(&gh, &repo, &base.default_branch, &head.head)
        .map_err(|cause| unread(branch, cause))?;
    Ok(BranchChange {
        files,
        branch: head.branch,
        head: head.head,
    })
}

/// A controller and its own checkout for state-transition fixtures that
/// apply a retained local launch without starting a harness.
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "initializes a temporary Git fixture"
)]
pub(super) fn registered_fixture_settings(root: &Path) -> Settings {
    let init = std::process::Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .args(["init", "-q", "--template="])
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let root = root.canonicalize().unwrap();
    crate::settings::load(
        &agent_runtime::settings::Roots {
            project: root.clone(),
            common: root.clone(),
        },
        &[],
        &crate::settings::Flags {
            state_dir: Some(root),
            private_env: false,
        },
    )
    .unwrap()
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows write the brief and fleet fixtures they judge"
)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use agent_runtime::process::Identity;
    use agent_runtime::reading::Reading;
    use serde_json::json;

    use super::super::testing::*;
    use super::*;

    /// A test host whose item reads answer from a planted map and whose
    /// identity reads answer a planted reading per pid.
    struct Planted {
        items: BTreeMap<String, std::result::Result<ItemRead, ReadFailure>>,
        readings: BTreeMap<u32, Reading<Identity>>,
        ranges: Vec<String>,
        reads: RefCell<Vec<String>>,
    }

    impl Planted {
        fn host<'a>(&'a self, still_runs: &'a dyn Fn(&Identity) -> Reading<Identity>) -> Host<'a> {
            Host {
                lane_cap: Some(agent_runtime::settings::Judged { read: Ok(4) }),
                cloud_lane_cap: None,
                still_runs,
                accounts: None,
                admission: Some(AdmissionReads {
                    clis: no_clis(),
                    item: Box::new(|_: &Clis, tracker: &str, item: &str, _: Option<&str>| {
                        self.reads.borrow_mut().push(format!("{tracker}:{item}"));
                        self.items
                            .get(item)
                            .cloned()
                            .unwrap_or_else(|| Err("unplanted".to_owned()))
                    }),
                    range_paths: Box::new(|_: &Clis, _: &Path, _: &ScopeRange| {
                        Ok(self.ranges.clone())
                    }),
                    // No pull request: the process rows read them through
                    // the gh fixture.
                    pulls: Box::new(|_: &Clis, _: Option<&str>, _: Option<&Path>| Ok(None)),
                    branch: unplanted_branch(),
                    checkout: Box::new(|_: &Clis, _: &Path| Ok(None)),
                    team_key: Box::new(|_: &Clis, _: &str| Err("unplanted".to_owned())),
                    tier: as_requested(),
                }),
            }
        }

        /// The identity reader over the planted readings: `Gone` for a
        /// pid not planted.
        fn still_runs(&self) -> impl Fn(&Identity) -> Reading<Identity> + '_ {
            move |id: &Identity| self.readings.get(&id.pid).cloned().unwrap_or(Reading::Gone)
        }
    }

    /// A tracker answer judging no launch blocker, its body naming one
    /// Location.
    fn body(location: &str) -> std::result::Result<ItemRead, ReadFailure> {
        Ok(ItemRead {
            body: format!("Some text.\n**Location**: {location}\nMore.\n"),
            blocked_by_launch: Some(Vec::new()),
            ..ItemRead::default()
        })
    }

    fn holder(item: &str, status: &str, pid: u32, touched: Option<Vec<&str>>) -> Lane {
        let mut doc = json!({
            "item": item,
            "tracker": "linear",
            "status": status,
            "launch": {"pane": "%1", "server": 7, "pid": pid, "start": "ticks:1"},
        });
        if let Some(paths) = touched {
            doc["touched"] = json!(paths);
        }
        serde_json::from_value(doc).unwrap()
    }

    fn delegating_holder(status: &str, touched: Vec<&str>) -> Lane {
        let mut lane = holder("KEN-H", status, 11, Some(touched));
        lane.surface = Some("tmux".into());
        lane.extra.insert("tier".into(), json!("standard"));
        lane
    }

    fn admission<'r>(item: &'r str, paths: &'r [String]) -> Admission<'r> {
        Admission {
            item,
            tracker: Some("linear"),
            repo: None,
            brief_file: None,
            repo_dir: None,
            scope_range: None,
            in_scope: &[],
            paths,
            launch: Launch::Added,
            local: None,
            read_only: false,
            heartbeat: None,
            alert_verdicts: &[],
            triage_decisions: None,
        }
    }

    fn fleet_path() -> PathBuf {
        PathBuf::from("/nowhere/workflow-state-oversee.json")
    }

    #[test]
    fn the_recorded_partial_pull_admits_its_item_and_holds_against_another() {
        use std::os::unix::fs::PermissionsExt;

        const REPO: &str = "vanillagreencom/kendex";
        const FILE: &str = "skills/agent-runtime/README.md";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = fleet_file(&root);
        let gh = root.join("gh");
        // Replay #7724 while open, retaining the body line and the changed
        // file that triggered the refusal. Omit the other changed files.
        let mut pull = json!({
            "number": 7724, "state": "open",
            "title": "feat(KEN-5878): support standalone and adopted Herdr sessions",
            "changed_files": 1, "merged_at": null, "merge_commit_sha": null,
            "head": {"ref": "ken-5878-part1", "sha": "3be29eb015c298ad76cac3b205651a40e0470e5b",
                "repo": {"full_name": REPO, "owner": {"login": "vanillagreencom", "type": "Organization"}}},
            "base": {"ref": "main", "sha": "base"},
            "author_association": "NONE", "user": null,
        });
        let resolver = root.join("resolver.sh");
        std::fs::write(
            &resolver,
            format!("kendex_github_resolve_gh_repo() {{ printf '%s\\n' '{REPO}'; }}\n"),
        )
        .unwrap();
        let tracker_reads = Rc::new(std::cell::Cell::new(0));
        let mut host = host();
        let reads = host.admission.as_mut().unwrap();
        reads.clis.gh = gh.clone();
        reads.clis.resolver = resolver;
        reads.pulls = Box::new(read_open_pulls);
        let item_reads = Rc::clone(&tracker_reads);
        reads.item = Box::new(move |_, _, _, _| {
            item_reads.set(item_reads.get() + 1);
            body(&format!("`{FILE}`"))
        });

        let paths = [FILE.to_owned()];
        let request = |item| Admission {
            repo: Some(REPO),
            launch: Launch::First(&root),
            ..admission(item, &paths)
        };
        // A retained-record relaunch reads a competing narrowed lane's PRs.
        let mut narrowed = holder("KEN-H", "stopped", 11, Some(vec![]));
        narrowed.repo = Some(REPO.into());
        narrowed
            .extra
            .insert(NARROWED_PUBLICATION.into(), json!({"attempt": "previous"}));
        narrowed
            .extra
            .insert("pending_pr".into(), json!({"pr": 7724, "repo": REPO}));

        // GitHub publication uses `Refs #N` for an issue with post-merge checks.
        for (tracker, item, reference, expected_reads) in [
            ("linear", "KEN-5878", "KEN-5878", 1),
            ("github", "issue-7", "#7", 0),
        ] {
            pull["body"] = json!(format!("Refs {reference}\n"));
            std::fs::write(
                &gh,
                format!(
                    r#"#!/bin/sh
case "$2" in
  'repos/{REPO}/pulls?state=open&per_page=100&page=1') printf '%s\n' '[{pull}]' ;;
  'repos/{REPO}/pulls/7724') printf '%s\n' '{pull}' ;;
  'repos/{REPO}/pulls/7724/files?per_page=100&page=1') printf '%s\n' '[{{"filename":"{FILE}"}}]' ;;
  *) exit 1 ;;
esac
"#,
                ),
            )
            .unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).unwrap();

            let refused = judge(&path, &[], &[], &request("KEN-6266"), &env(), &host).unwrap_err();
            assert!(matches!(refused, Error::LaunchOverlap { file, holder, .. }
                if file == FILE && holder == "#7724"));

            let mut record = holder(item, "stopped", 12, Some(vec![FILE]));
            record.tracker = Some(tracker.into());
            let lanes = [narrowed.clone(), record];
            tracker_reads.set(0);
            let judged = judge_launch(
                &path,
                &lanes,
                &[],
                &Admission {
                    tracker: None,
                    ..request(item)
                },
                Some(&lanes[1]),
                &env(),
                &host,
            )
            .unwrap_or_else(|err| panic!("{tracker} relaunch: {err:?}"));
            assert!(matches!(judged, LaunchJudgement::Relaunch { .. }));
            assert_eq!(tracker_reads.get(), expected_reads, "{tracker} relaunch");
        }
    }

    #[test]
    fn mirror_launch_brief_must_carry_the_exact_owner_bound_scope() {
        let approved = ApprovedBrief {
            uuid: "uuid-1".into(),
            ask: "ask-1".into(),
            answer: "answer-1".into(),
            body: "**Location**: `src/approved.rs`\n## Requirements\nKeep the approved scope."
                .into(),
        };
        let row = json!({
            "uuid": "uuid-1", "ask": "ask-1", "answer": "answer-1", "body": approved.body,
        });
        let brief = format!("start KEN-1\nApproved Triage scope: {row}");
        assert!(approved.in_brief(&brief));
        assert!(!approved.in_brief("start KEN-1"));
        assert!(!approved.in_brief(&brief.replace("src/approved.rs", "src/unapproved.rs")));
        assert!(!approved.in_brief(&format!("{brief}\n{brief}")));
    }

    #[test]
    fn a_heartbeat_reuses_a_hosted_holder_read_and_the_next_one_reads_again() {
        let planted = Planted {
            items: BTreeMap::new(),
            readings: BTreeMap::new(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let still_runs = planted.still_runs();
        let calls = std::cell::Cell::new(0);
        let mut host = planted.host(&still_runs);
        host.admission.as_mut().unwrap().branch = Box::new(|_, _| {
            calls.set(calls.get() + 1);
            Err(BranchUnread {
                branch: None,
                cause: "fixture-head-unread".to_owned(),
            })
        });
        let mut held = holder("KEN-H", "running", 12, Some(vec!["src/a.rs"]));
        held.host = Some("/fixture/provider".to_owned());
        held.mail_root = Some("/fixture/worktree".to_owned());
        let lanes = [held];
        let paths = ["src/a.rs".to_owned()];
        for expected in [1, 2] {
            let readings = HeartbeatReads::new(false);
            for item in ["KEN-B", "KEN-A"] {
                let result = judge(
                    &fleet_path(),
                    &lanes,
                    &[],
                    &Admission {
                        tracker: None,
                        launch: Launch::First(Path::new("/fixture")),
                        heartbeat: Some(&readings),
                        ..admission(item, &paths)
                    },
                    &env(),
                    &host,
                );
                let refused = result.unwrap_err();
                assert_eq!(refused.key(), "join-unreachable");
                assert!(refused.to_string().contains("fixture-head-unread"));
            }
            assert_eq!(calls.get(), expected);
        }
    }

    #[test]
    fn eligibility_is_judged_from_the_body_by_the_container_rule() {
        let item = |children: usize, labels: &[&str], bundle: bool| ItemRead {
            body: String::new(),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            children,
            in_pr_bundle: bundle,
            ..ItemRead::default()
        };
        let rows = [
            (item(0, &[], false), Ok(())),
            (item(2, &[], false), Err("parent-with-children")),
            (item(0, &["agent:multi"], false), Err("agent-multi")),
            (item(0, &["agent:backend"], false), Ok(())),
            (item(2, &["agent:multi"], true), Ok(())),
        ];
        for (read, expected) in rows {
            assert_eq!(eligibility(&read), expected, "{read:?}");
        }
    }

    #[test]
    fn location_lines_are_read_into_their_paths() {
        let rows: [(&str, std::result::Result<Vec<&str>, &str>); 14] = [
            ("**Location**: `src/a.sh`", Ok(vec!["src/a.sh"])),
            (
                "**Location**: `skills/x/a.rs` (`location_paths`, the `--overseer` flag)",
                Ok(vec!["skills/x/a.rs"]),
            ),
            (
                "**Location**: the `--overseer` branch of `location_paths`",
                Err("location"),
            ),
            (
                "**Location**: `Cargo.toml` (`[workspace.dependencies]`), `Cargo.lock`",
                Ok(vec!["Cargo.lock", "Cargo.toml"]),
            ),
            (
                "**Location**: `skills/a/SKILL.md` (Tests), `skills/b/x.md`, `src/c.rs`, \
                 with their `.agents/skills` renders.",
                Ok(vec!["skills/a/SKILL.md", "skills/b/x.md", "src/c.rs"]),
            ),
            (
                "**Location**: `skills/a/SKILL.md` (and the `.agents/skills` render)",
                Ok(vec!["skills/a/SKILL.md"]),
            ),
            (
                "**Location**: `skills/a/SKILL.md` plus `.agents/skills/` renders",
                Ok(vec!["skills/a/SKILL.md"]),
            ),
            (
                "* **Location**: `src/a.sh` (the gate)",
                Ok(vec!["src/a.sh"]),
            ),
            (
                "- Location: `src/a.sh`, `src/c.sh`",
                Ok(vec!["src/a.sh", "src/c.sh"]),
            ),
            ("**Location**: `src/a.sh:19-24`", Ok(vec!["src/a.sh"])),
            ("**Location**: `src/a.sh:19`", Ok(vec!["src/a.sh"])),
            ("**Location**: src/a.sh (the gate)", Err("location")),
            ("No location line.", Ok(vec![])),
            ("_Location_:\r\n`a/b`\n**Location**: `c/d`", Ok(vec!["c/d"])),
        ];
        for (body, expected) in rows {
            assert_eq!(
                location_paths(body, None),
                expected
                    .map(|v| v.into_iter().map(str::to_owned).collect())
                    .map_err(str::to_owned),
                "{body:?}"
            );
        }
    }

    #[test]
    fn text_names_the_tokens_that_read_as_paths() {
        let rows: [(&str, &[&str]); 11] = [
            ("", &[]),
            // A pattern reserves the folder above its first wildcard part.
            (
                "`scripts/smoke/rows/*.sh`, `src/**/t.rs`, `ui/a?/b`",
                &["scripts/smoke/rows/", "src/", "ui/"],
            ),
            // A bracket part is a real name, not a pattern.
            (
                "`app/[slug]/page.tsx`, `[id]/x.vue`",
                &["app/[slug]/page.tsx", "[id]/x.vue"],
            ),
            (
                "Edit `src/a.sh` and `docs/`. Run `cargo test`, pass `--json`, see \
                 `https://x.y/z`, read `README.md`, line `src/b.rs:12`.",
                &["src/a.sh", "docs/", "README.md", "src/b.rs"],
            ),
            (
                "`.gitignore`, `pnpm-lock.yaml`, `kendex.settings.toml.example`",
                &[
                    ".gitignore",
                    "pnpm-lock.yaml",
                    "kendex.settings.toml.example",
                ],
            ),
            (
                "`ticks`, `Error::refused`, `classify()`, `0.4.1`, `-x/y`, `e.g.`, `rust-version`",
                &[],
            ),
            ("the `.agents/skills/` tree", &[".agents/skills/"]),
            (
                "`docs/x.md` and its `.agents/skills` render",
                &["docs/x.md", ".agents/skills/"],
            ),
            (
                "`kendex-local.toml` (`[skill-instructions]`) and the `.agents/skills/` renders it writes",
                &["kendex-local.toml", ".agents/skills/"],
            ),
            (
                "`crates/r.rs`, `skills/a/SKILL.md` and their `.agents/skills/` renders",
                &[
                    "crates/r.rs",
                    "skills/a/SKILL.md",
                    ".agents/skills/a/SKILL.md",
                ],
            ),
            (
                "`skills/` and its `.agents/skills/` render",
                &["skills/", ".agents/skills/"],
            ),
        ];
        for (text, expected) in rows {
            assert_eq!(
                named_paths(text, PathSource::Location, None).unwrap(),
                expected,
                "{text:?}"
            );
        }
        let brief = r#"Amend `src/path.rs`. The request `{"item": "KEN-1", "paths": ["src/a.rs"]}` and `fn f() { x/y }` describe `**/tests/**`."#;
        assert_eq!(
            named_paths(brief, PathSource::Brief, None).unwrap(),
            ["src/path.rs"]
        );
    }

    #[test]
    fn overlap_meets_files_directories_and_the_scope() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let rows = [
            (
                s(&["src/a.sh"]),
                s(&["src/a.sh", "x.md"]),
                s(&[]),
                s(&["src/a.sh"]),
            ),
            (s(&["src/a.sh"]), s(&["src/"]), s(&[]), s(&["src/a.sh"])),
            (s(&["src/"]), s(&["src/a.sh"]), s(&[]), s(&["src/a.sh"])),
            (s(&["src/a.sh"]), s(&["src/b.sh"]), s(&[]), s(&[])),
            (s(&[".agents/"]), s(&["skills/x"]), s(&[]), s(&["skills/x"])),
            // A folder entry meets by its string, with or without its `/`:
            // a folder on a lane's host alone, a submodule's gitlink a pull
            // request names bare, a file a branch replaced with a folder.
            (s(&["src"]), s(&["src/a.sh"]), s(&[]), s(&["src/a.sh"])),
            (
                s(&["vendor/lib/"]),
                s(&["vendor/lib"]),
                s(&[]),
                s(&["vendor/lib/"]),
            ),
            // A name that only begins another is no folder of it.
            (s(&["src/a"]), s(&["src/ab.sh"]), s(&[]), s(&[])),
            (s(&["src/a.sh"]), s(&["src/a.sh"]), s(&["src"]), s(&[])),
            (s(&["changelog.d/"]), s(&["changelog.d"]), s(&[]), s(&[])),
            (
                s(&["changelog.d/orch/", "src/b.sh"]),
                s(&["changelog.d/orch/y.md"]),
                s(&[]),
                s(&[]),
            ),
            (s(&["src/a.sh"]), s(&["src/a.sh"]), s(&["src/"]), s(&[])),
            (
                s(&["src/a.sh"]),
                s(&["src/a.sh"]),
                s(&["docs/"]),
                s(&["src/a.sh"]),
            ),
            (
                s(&["src/a.sh", "src/c.sh"]),
                s(&["src/a.sh", "src/c.sh"]),
                s(&["src/a.sh"]),
                s(&["src/c.sh"]),
            ),
        ];
        for (touched, held, scope, expected) in rows {
            assert_eq!(
                shared(
                    PathSet::included(&touched),
                    PathSet::included(&held),
                    &scope,
                    None,
                ),
                expected,
                "{touched:?} {held:?}"
            );
        }
    }

    #[test]
    fn publication_keeps_paths_admitted_at_or_after_its_attempt() {
        let mut doc = json!({
            "item": "KEN-H",
            "status": "running",
            "touched": ["src/", "docs/future.md", "docs/unused.md"],
        });
        let mut time = env();
        time.now_secs = 100;
        stamp_admitted_paths(
            doc.as_object_mut().unwrap(),
            &["docs/future.md".to_owned()],
            &time,
        )
        .unwrap();
        let lane: Lane = serde_json::from_value(doc).unwrap();
        for (at, expected) in [
            (99, &["docs/future.md", "src/changed.rs"][..]),
            (100, &["docs/future.md", "src/changed.rs"][..]),
            (101, &["src/changed.rs"][..]),
        ] {
            assert_eq!(
                publication_paths(&lane, at, vec!["src/changed.rs".to_owned()])
                    .unwrap()
                    .unwrap()
                    .include,
                expected,
                "push attempt at {at}",
            );
        }
    }

    #[test]
    fn publication_matches_aliases_and_keeps_git_braces_literal() {
        let lane = serde_json::from_value(json!({
            "item": "KEN-H",
            "status": "running",
            "touched": [".agents/skills/a/", "./skills/a/pending.sh"],
            "paths_admitted_at": {"./skills/a/pending.sh": 9, ".agents/skills/a/pending.sh": 20},
        }))
        .unwrap();
        let published = publication_paths(&lane, 15, vec![".agents/skills/a/{id}.sh".into()])
            .unwrap()
            .unwrap();
        assert_eq!(
            published.include,
            ["skills/a/pending.sh", "skills/a/{id}.sh"]
        );
        let refusal = publication_paths(&lane, 15, vec![".agents/skills/a/{a,b}.sh".into()])
            .err()
            .unwrap();
        assert_eq!(refusal.key(), "publication-path");
        assert!(
            refusal
                .fields()
                .iter()
                .any(|(key, value)| key == "cause" && value.starts_with("path-brace-ambiguous "))
        );
    }

    #[test]
    fn publication_attributes_materialized_checkout_paths_to_their_owners() {
        let path = fleet_path();
        let mut doc = json!({"lanes": [{
            "item": "KEN-H", "status": "running", "surface": "tmux", "tier": "standard",
            "touched": ["skills/a/"],
            "touched_checkout": [".agents/skills/a/", "skills/a/"],
            "carrier_shared": {"touched": ["skills/a/"]},
            "carried": [{"item": "KEN-J", "at": "2026-01-29T15:01:00Z",
                "paths": ["skills/a/"], "checkout_paths": [".agents/skills/a/"]}],
        }]})
        .as_object()
        .unwrap()
        .clone();
        let lane = lane_at(&path, &doc, 0).unwrap();
        let published = publication_paths(&lane, 15, vec!["skills/a/changed.sh".into()])
            .unwrap()
            .unwrap();
        narrow(
            &path,
            &mut doc,
            Some((0, &lane)),
            "KEN-H",
            Narrowing::Published(&published),
        )
        .unwrap();
        let narrowed = lane_at(&path, &doc, 0).unwrap();
        assert_eq!(
            narrowed.carried[0].checkout_paths(),
            [".agents/skills/a/", ".agents/skills/a/changed.sh"]
        );
        assert!(narrowed.own_path("skills/a/changed.sh"));
        assert!(narrowed.carried[0].holds("skills/a/changed.sh") == Some(true));
        assert!(!LanePaths::contains(
            &narrowed.shared_paths().checkout,
            ".agents/skills/a/changed.sh"
        ));
    }

    #[test]
    fn publication_and_unjoin_keep_only_the_surviving_checkout_owners() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mail = dir.path().join("lane-mail");
        std::fs::write(
            &mail,
            "#!/bin/sh\nprintf '%s\\n' 'lane-mail: sent item=KEN-H id=test monitor=none'\n",
        )
        .unwrap();
        std::fs::set_permissions(&mail, std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: dir.path().to_path_buf(),
                common: dir.path().to_path_buf(),
            },
            &[("LANE_MAIL_CLI".into(), mail.into_os_string())],
            &crate::settings::Flags {
                state_dir: Some(dir.path().to_path_buf()),
                private_env: false,
            },
        )
        .unwrap();
        let host = Host {
            accounts: Some(&settings),
            ..host()
        };
        let request: AdmitPaths =
            serde_json::from_value(json!({"item": "KEN-H", "unjoin": "KEN-J"})).unwrap();
        let mut row = json!({"item": "KEN-J", "at": "2026-01-29T15:01:00Z"});
        for (name, held, checkout, carried, lifted, changed, narrowed, surviving) in [
            (
                "retained",
                vec!["skills/a/", "skills/a/entry.sh"],
                vec![".agents/skills/a/", "skills/a/entry.sh"],
                "skills/a/entry.sh",
                vec![],
                vec![],
                vec!["skills/a/entry.sh"],
                vec![],
            ),
            (
                "legacy literal",
                vec!["src/", "src/{a,b}.sh"],
                vec!["src/", "src/{a,b}.sh"],
                "src/{a,b}.sh",
                vec![],
                vec!["src/{a,b}.sh"],
                vec!["src/{a,b}.sh"],
                vec!["src/{a,b}.sh"],
            ),
            (
                "published lift",
                vec!["skills/", "skills/a/"],
                vec!["skills/", "skills/a/"],
                "skills/a/",
                vec!["skills/a/x.sh"],
                vec!["skills/a/x.sh"],
                vec!["skills/a/", "skills/a/x.sh"],
                vec!["skills/a/x.sh"],
            ),
        ] {
            row["paths"] = json!([carried]);
            row["exclusions"] = json!(lifted);
            let mut doc = json!({"lanes": [{
                "item": "KEN-H", "status": "running", "surface": "tmux", "tier": "standard",
                "mail_root": dir.path(), "touched": held, "touched_checkout": checkout,
                "touched_excluded": [], "carried": [row],
            }]})
            .as_object()
            .unwrap()
            .clone();
            let lane = lane_at(&path, &doc, 0).unwrap();
            let published =
                publication_paths(&lane, 15, changed.into_iter().map(str::to_owned).collect())
                    .unwrap()
                    .unwrap();
            let result = narrow(
                &path,
                &mut doc,
                Some((0, &lane)),
                "KEN-H",
                Narrowing::Published(&published),
            )
            .unwrap();
            assert_eq!(result.include, narrowed, "{name}");
            let result = admit_paths(&path, &mut doc, &request, &env(), &host).unwrap();
            let lane = result.lane.unwrap();
            assert_eq!(lane.touched_paths().unwrap(), surviving, "{name}");
            assert_eq!(lane.touched_excluded().unwrap(), [] as [&str; 0], "{name}");
            assert_eq!(
                result.admitted_paths.unwrap(),
                NarrowedPaths {
                    include: surviving.into_iter().map(str::to_owned).collect(),
                    exclude: Vec::new(),
                },
                "{name}"
            );
        }
    }

    #[test]
    fn narrowing_releases_paths_for_launch_and_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut doc = object(&path);
        let live = |pid| {
            Reading::Live(Identity {
                pid,
                start: "ticks:1".into(),
            })
        };
        let planted = Planted {
            items: BTreeMap::new(),
            readings: [(11, live(11)), (12, live(12))].into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let still_runs = planted.still_runs();
        let host = planted.host(&still_runs);
        let mut original = delegating_holder("running", vec!["src/"]);
        original.extra.insert("pending_pr".into(), json!(7));
        doc["lanes"] = json!([original]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        // Neither path exists in this checkout, so enumerating the
        // directory would also release its still-held future paths.
        let released = "src/future.rs";
        let held = "src/future.rs.more";
        let first = |file: &str, lanes: &[Lane]| {
            let paths = [file.to_owned()];
            judge(
                &path,
                lanes,
                &[],
                &Admission {
                    tracker: None,
                    launch: Launch::First(dir.path()),
                    ..admission("KEN-L", &paths)
                },
                &env(),
                &host,
            )
        };
        let before = first(released, &fleet(&path).lanes).unwrap_err();
        assert!(matches!(before, Error::LaunchOverlap { file, holder, .. }
            if file == released && holder == "KEN-H"));

        let request = serde_json::from_value(json!({
            "item": "KEN-H", "remove_paths": [released, "src/other.rs"]
        }))
        .unwrap();
        let request = super::super::Request::AdmitPaths(Box::new(request));

        for (status, tier, surface, kind, cause) in [
            ("preparing", "standard", "tmux", "local", "lane-not-running"),
            (
                "running",
                "micro",
                "tmux",
                "local",
                "lane-workflow-unsupported",
            ),
            (
                "running",
                "standard",
                "tmux",
                super::super::CLOUD_KIND,
                "lane-workflow-unsupported",
            ),
            (
                "running",
                "standard",
                "gui",
                "local",
                "lane-workflow-unsupported",
            ),
        ] {
            let mut refused = object(&path);
            refused["lanes"][0]["status"] = json!(status);
            refused["lanes"][0]["tier"] = json!(tier);
            refused["lanes"][0]["surface"] = json!(surface);
            refused["lanes"][0]["kind"] = json!(kind);
            std::fs::write(&path, serde_json::to_vec(&refused).unwrap()).unwrap();
            let error = super::super::apply_on(&path, &request, &env(), LOCK, &host).unwrap_err();
            assert_eq!(error.key(), "admit-narrow");
            assert!(
                error
                    .fields()
                    .iter()
                    .any(|(key, value)| key == "cause" && value == cause)
            );
            assert_eq!(object(&path), refused, "{status} {tier} {surface} {kind}");
        }
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let applied = super::super::apply_on(&path, &request, &env(), LOCK, &host).unwrap();
        let mut narrowed = lane(&path, "KEN-H");
        let set = json!({"include": ["src/"], "exclude": [released, "src/other.rs"]});
        let super::super::Report::AdmitPaths(answer) = applied.report else {
            panic!("unexpected report: {:?}", applied.report);
        };
        assert!(answer.recorded);
        assert_eq!(answer.touched, ["src/"], "the legacy reply stays an array");
        assert_eq!(serde_json::to_value(answer.admitted_paths).unwrap(), set);
        assert_eq!(narrowed.touched_paths().unwrap(), ["src/"]);
        assert_eq!(
            narrowed.touched_excluded().unwrap(),
            [released, "src/other.rs"]
        );
        assert_eq!(
            narrowed.admitted_line(),
            Some(format!("Admitted paths: {set}"))
        );

        let lanes = std::slice::from_ref(&narrowed);
        let child = "src/future.rs/child.rs";
        for name in [released, "src/future.rs/", child] {
            assert_eq!(first(name, lanes).unwrap().join, None);
        }
        for name in [held, "src/"] {
            let refusal = first(name, lanes).unwrap_err();
            assert!(matches!(refusal, Error::LaunchOverlap { file, holder, .. }
                if file == name && holder == "KEN-H"));
        }

        let claimant = holder("KEN-L", "running", 12, Some(vec![released]));
        doc = object(&path);
        doc["lanes"] = json!([narrowed, claimant]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let widen = |paths: &[&str]| {
            serde_json::from_value(json!({"item": "KEN-H", "paths": paths})).unwrap()
        };
        for (name, expected) in [(released, released), ("src/", released), (child, child)] {
            let refusal = admit_paths(&path, &mut doc, &widen(&[name]), &env(), &host).unwrap_err();
            assert!(matches!(refusal, Error::LaunchOverlap { file, holder, .. }
                if file == expected && holder == "KEN-L"));
            assert_eq!(doc["lanes"][0]["touched_excluded"], set["exclude"]);
        }
        let lanes = fleet(&path).lanes;
        narrowed = lanes[0].clone();
        relaunch_held(
            &path,
            &lanes,
            &[],
            &narrowed,
            None,
            None,
            None,
            &env(),
            &host,
        )
        .unwrap();

        doc["lanes"] = json!([narrowed]);
        let widened_child = admit_paths(&path, &mut doc, &widen(&[child]), &env(), &host).unwrap();
        let widened_child = widened_child.lane.unwrap();
        let lanes = std::slice::from_ref(widened_child.as_ref());
        assert_eq!(first("src/future.rs/sibling.rs", lanes).unwrap().join, None);
        for name in [released, child] {
            let refusal = first(name, lanes).unwrap_err();
            assert!(matches!(refusal, Error::LaunchOverlap { file, holder, .. }
                if file == child && holder == "KEN-H"));
        }

        let widened = admit_paths(&path, &mut doc, &widen(&[released]), &env(), &host).unwrap();
        let expected = json!({"include": ["src/", released, child], "exclude": ["src/other.rs"]});
        assert_eq!(
            serde_json::to_value(widened.admitted_paths).unwrap(),
            expected
        );
        assert_eq!(
            widened.lane.unwrap().admitted_line(),
            Some(format!("Admitted paths: {expected}"))
        );
    }

    #[test]
    fn removing_the_last_path_keeps_a_bounded_empty_set() {
        let path = fleet_path();
        let mut doc = json!({
            "lanes": [delegating_holder("running", vec!["src/a.rs"])]
        })
        .as_object()
        .unwrap()
        .clone();
        let request =
            serde_json::from_value(json!({"item": "KEN-H", "remove_paths": ["src/a.rs"]})).unwrap();
        let answer = admit_paths(&path, &mut doc, &request, &env(), &host()).unwrap();
        assert_eq!(
            answer.lane.unwrap().admitted_line().as_deref(),
            Some(r#"Admitted paths: {"include":[],"exclude":[]}"#)
        );
        let add = serde_json::from_value(json!({"item": "KEN-H", "paths": ["src/b.rs"]})).unwrap();
        let answer = admit_paths(&path, &mut doc, &add, &env(), &host()).unwrap();
        assert_eq!(
            answer.lane.unwrap().admitted_line().as_deref(),
            Some(r#"Admitted paths: {"include":["src/b.rs"],"exclude":[]}"#)
        );
    }

    #[test]
    fn effective_release_refuses_when_joined_paths_are_unattributed() {
        let path = fleet_path();
        let mut holder = delegating_holder("running", vec!["src/"]);
        let carried = Carried {
            item: "KEN-L".into(),
            tracker: Some("linear".into()),
            repo: None,
            at: env().iso(),
            paths: None,
            checkout_paths: None,
            exclusions: Vec::new(),
            in_scope: Vec::new(),
        };
        holder.carried.push(carried);
        let mut holder = serde_json::to_value(holder).unwrap();
        holder["touched_excluded"] = json!(["src/released"]);
        let record = json!({"lanes": [holder]}).as_object().unwrap().clone();
        for (remove, effective) in [
            ("src/kept.rs", true),
            ("src", true),
            ("src/released/child.rs", false),
            ("other.rs", false),
        ] {
            let mut doc = record.clone();
            let request =
                serde_json::from_value(json!({"item": "KEN-H", "remove_paths": [remove]})).unwrap();
            let result = admit_paths(&path, &mut doc, &request, &env(), &host());
            if effective {
                assert_eq!(result.unwrap_err().key(), "admit-narrow-joined-paths");
                assert_eq!(doc, record);
            } else {
                assert!(result.is_ok(), "{remove}: {result:?}");
                assert_eq!(doc["lanes"][0]["carried"], record["lanes"][0]["carried"]);
            }
        }
    }

    /// A release takes an entry only one carried row names: never the
    /// lane's own item's, one two joined items share, or any while a row
    /// names none. A taken entry leaves its row; an entry the running lane
    /// adds for itself leaves every row first.
    #[test]
    fn a_release_takes_an_entry_one_joined_item_alone_holds() {
        let path = fleet_path();
        let row = |item: &str, paths: Option<&[&str]>| Carried {
            item: item.into(),
            tracker: Some("linear".into()),
            repo: None,
            at: env().iso(),
            paths: paths.map(|p| p.iter().map(|e| (*e).to_owned()).collect()),
            checkout_paths: None,
            exclusions: Vec::new(),
            in_scope: Vec::new(),
        };
        let record = |carried: Vec<Carried>| {
            let mut include = vec!["notes/", "src/own.rs", "ui/"];
            for entry in carried.iter().flat_map(|c| c.paths.iter().flatten()) {
                if !include.contains(&entry.as_str()) {
                    include.push(entry);
                }
            }
            include.sort_unstable();
            let mut lane = delegating_holder("running", include);
            lane.carried = carried;
            json!({"lanes": [lane]}).as_object().unwrap().clone()
        };
        let attributed = || {
            vec![
                row("KEN-L", Some(&["notes/", "ui/"])),
                row("KEN-M", Some(&["notes/"])),
            ]
        };
        // The carried rows, the released name, and the answer: the refused
        // entry, else the include set and each row's entries after it.
        type Row = (
            Vec<Carried>,
            &'static str,
            std::result::Result<(Vec<&'static str>, Vec<Vec<&'static str>>), &'static str>,
        );
        let rows: Vec<Row> = vec![
            (
                attributed(),
                "ui",
                Ok((
                    vec!["notes/", "src/own.rs"],
                    vec![vec!["notes/"], vec!["notes/"]],
                )),
            ),
            (
                attributed(),
                "ui/x.rs",
                Ok((
                    vec!["notes/", "src/own.rs", "ui/"],
                    vec![vec!["notes/", "ui/"], vec!["notes/"]],
                )),
            ),
            (attributed(), "notes/a.md", Err("notes/")),
            (attributed(), "src/own.rs", Err("src/own.rs")),
            (attributed(), "src", Err("src/own.rs")),
            (
                vec![row("KEN-L", Some(&["ui/"])), row("KEN-K", None)],
                "ui",
                Err("ui/"),
            ),
            // Nested entries of two rows: each admitted the released file.
            (
                vec![
                    row("KEN-L", Some(&["ui/"])),
                    row("KEN-M", Some(&["ui/b.rs"])),
                ],
                "ui/b.rs",
                Err("ui/b.rs"),
            ),
            (
                vec![
                    row("KEN-L", Some(&["ui/b.rs"])),
                    row("KEN-M", Some(&["ui/"])),
                ],
                "ui",
                Err("ui/b.rs"),
            ),
            (
                vec![
                    row("KEN-L", Some(&["ui/", "ui/b.rs"])),
                    row("KEN-M", Some(&["notes/"])),
                ],
                "ui",
                Ok((vec!["notes/", "src/own.rs"], vec![vec![], vec!["notes/"]])),
            ),
        ];
        for (carried, remove, expected) in rows {
            let record = record(carried);
            let mut doc = record.clone();
            let request =
                serde_json::from_value(json!({"item": "KEN-H", "remove_paths": [remove]})).unwrap();
            let result = admit_paths(&path, &mut doc, &request, &env(), &host());
            match expected {
                Err(entry) => {
                    let refusal = result.unwrap_err();
                    assert_eq!(refusal.key(), "admit-narrow-joined-paths", "{remove}");
                    assert!(
                        refusal
                            .fields()
                            .iter()
                            .any(|(k, v)| k == "file" && v == entry),
                        "{remove}: {refusal:?}"
                    );
                    assert_eq!(doc, record, "{remove}");
                }
                Ok((include, rows)) => {
                    let lane = result.unwrap().lane.unwrap();
                    assert_eq!(lane.touched_paths().unwrap(), include, "{remove}");
                    let named: Vec<Vec<String>> = lane
                        .carried
                        .iter()
                        .map(|c| c.paths.clone().unwrap())
                        .collect();
                    assert_eq!(named, rows, "{remove}");
                }
            }
        }

        let mut doc = record(attributed());
        let add = serde_json::from_value(json!({"item": "KEN-H", "paths": ["ui/"]})).unwrap();
        let lane = admit_paths(&path, &mut doc, &add, &env(), &host())
            .unwrap()
            .lane
            .unwrap();
        assert_eq!(lane.carried[0].paths.as_deref().unwrap(), ["notes/", "ui/"]);
        let release =
            serde_json::from_value(json!({"item": "KEN-H", "remove_paths": ["ui"]})).unwrap();
        let refusal = admit_paths(&path, &mut doc, &release, &env(), &host()).unwrap_err();
        assert_eq!(refusal.key(), "admit-narrow-joined-paths");

        // A release a row's join lifted that the lane's own addition covers,
        // leaves that row. Re-admitting an in-scope entry keeps its
        // attribution to both the carrier and the carried item.
        let mut lifted = attributed();
        lifted[0].exclusions = vec!["ui/x.rs".into()];
        lifted[0].in_scope = vec!["docs/log.md".into()];
        lifted[1].exclusions = vec!["notes/a.md".into()];
        lifted[1].in_scope = vec!["docs/other.md".into()];
        let mut doc = record(lifted);
        let add = serde_json::from_value(
            json!({"item": "KEN-H", "paths": ["ui/x.rs"], "in_scope": ["docs/log.md"]}),
        )
        .unwrap();
        let lane = admit_paths(&path, &mut doc, &add, &env(), &host())
            .unwrap()
            .lane
            .unwrap();
        let lists: Vec<(&[String], &[String])> = lane
            .carried
            .iter()
            .map(|c| (c.exclusions.as_slice(), c.in_scope.as_slice()))
            .collect();
        assert_eq!(
            lists,
            [
                (&[][..], &["docs/log.md".to_owned()][..]),
                (
                    &["notes/a.md".to_owned()][..],
                    &["docs/other.md".to_owned()][..]
                )
            ]
        );
    }

    /// An unjoin judges every row and every item staying before it writes:
    /// a row with no `paths`, the unjoined one or one staying, refuses
    /// `paths-unattributed`; an item staying whose launch blockers name the
    /// unjoined item, the lane's own or a carried one, refuses
    /// `blocks-carried`; a blocker read that cannot finish refuses as the
    /// launch does. With none of these the lane is told, and a send that
    /// cannot land (this host has no mailbox settings) writes nothing.
    #[test]
    fn an_unjoin_refuses_an_unknown_holder_or_an_item_its_return_would_unblock() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let row = |item: &str, paths: Option<&[&str]>| Carried {
            item: item.into(),
            tracker: Some("linear".into()),
            repo: None,
            at: env().iso(),
            paths: paths.map(|p| p.iter().map(|e| (*e).to_owned()).collect()),
            checkout_paths: None,
            exclusions: Vec::new(),
            in_scope: Vec::new(),
        };
        let blocked_by = |blockers: &[&str]| {
            Ok(ItemRead {
                blocked_by_launch: Some(blockers.iter().map(|b| (*b).to_owned()).collect()),
                ..ItemRead::default()
            })
        };
        let open = || blocked_by(&[]);
        // The carried rows, the planted item reads, and the refusal's key
        // with the field it names.
        type Row = (
            Vec<Carried>,
            Vec<(&'static str, std::result::Result<ItemRead, ReadFailure>)>,
            (&'static str, (&'static str, &'static str)),
        );
        let rows: Vec<Row> = vec![
            (
                vec![row("KEN-L", None)],
                vec![],
                ("admit-unjoin", ("row", "KEN-L")),
            ),
            (
                vec![row("KEN-L", Some(&["ui/"])), row("KEN-K", None)],
                vec![],
                ("admit-unjoin", ("row", "KEN-K")),
            ),
            (
                vec![row("KEN-L", Some(&["ui/"])), row("KEN-B", Some(&[]))],
                vec![("KEN-H", open()), ("KEN-B", blocked_by(&["KEN-L"]))],
                ("admit-unjoin", ("blocked", "KEN-B")),
            ),
            (
                vec![row("KEN-L", Some(&["ui/"]))],
                vec![("KEN-H", blocked_by(&["KEN-L"]))],
                ("admit-unjoin", ("blocked", "KEN-H")),
            ),
            (
                vec![row("KEN-L", Some(&["ui/"])), row("KEN-B", Some(&[]))],
                vec![("KEN-H", open())],
                ("launch-blocked-unread", ("item", "KEN-B")),
            ),
            (
                vec![row("KEN-L", Some(&["ui/"])), row("KEN-B", Some(&[]))],
                vec![("KEN-H", open()), ("KEN-B", blocked_by(&["KEN-X"]))],
                ("unjoin-unsent", ("cause", "settings-unavailable")),
            ),
        ];
        for (carried, items, (key, (field, value))) in rows {
            let planted = Planted {
                items: items
                    .into_iter()
                    .map(|(item, read)| (item.to_owned(), read))
                    .collect(),
                readings: BTreeMap::new(),
                ranges: Vec::new(),
                reads: RefCell::new(Vec::new()),
            };
            let still_runs = planted.still_runs();
            let host = planted.host(&still_runs);
            let mut lane = delegating_holder("running", vec!["src/a.rs", "ui/"]);
            lane.mail_root = Some("/nowhere/h".into());
            lane.carried = carried;
            let mut record = object(&path);
            record["lanes"] = json!([lane]);
            std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
            let request =
                serde_json::from_value(json!({"item": "KEN-H", "unjoin": "KEN-L"})).unwrap();
            let request = super::super::Request::AdmitPaths(Box::new(request));
            let refusal = super::super::apply_on(&path, &request, &env(), LOCK, &host).unwrap_err();
            assert_eq!(refusal.key(), key, "{value}: {refusal:?}");
            assert!(
                refusal
                    .fields()
                    .iter()
                    .any(|(k, v)| k == field && v == value),
                "{value}: {refusal:?}"
            );
            assert_eq!(object(&path), record, "{value}");
        }
    }

    /// The mode a request names is decided once: a release or a hand-back
    /// that also names another mode's field refuses its own key with
    /// `mixed-request`, a hand-back taking a request that names both.
    #[test]
    fn an_admit_request_names_one_mode() {
        let rows = [
            (
                json!({"unjoin": "KEN-L", "paths": ["a"]}),
                Err("admit-unjoin"),
            ),
            (
                json!({"unjoin": "KEN-L", "remove_paths": ["a"]}),
                Err("admit-unjoin"),
            ),
            (
                json!({"unjoin": "KEN-L", "tracker": "linear"}),
                Err("admit-unjoin"),
            ),
            (
                json!({"remove_paths": ["a"], "in_scope": ["b"]}),
                Err("admit-narrow"),
            ),
            (
                json!({"remove_paths": ["a"], "brief_file": "/b.md"}),
                Err("admit-narrow"),
            ),
            (json!({"unjoin": "KEN-L", "repo": "o/r"}), Ok("unjoin")),
            (json!({"remove_paths": ["a"], "repo": "o/r"}), Ok("narrow")),
            (
                json!({"paths": ["a"], "in_scope": ["b"], "tracker": "linear"}),
                Ok("add"),
            ),
        ];
        for (mut fields, expected) in rows {
            fields["item"] = json!("KEN-H");
            let request: AdmitPaths = serde_json::from_value(fields.clone()).unwrap();
            let answer = request.mode().map(|mode| match mode {
                AdmitMode::Add => "add",
                AdmitMode::Narrow(_) => "narrow",
                AdmitMode::Unjoin(_) => "unjoin",
            });
            match (answer, expected) {
                (Ok(mode), Ok(expected)) => assert_eq!(mode, expected, "{fields}"),
                (Err(refusal), Err(key)) => {
                    assert_eq!(refusal.key(), key, "{fields}");
                    assert!(
                        refusal
                            .fields()
                            .iter()
                            .any(|(k, v)| k == "cause" && v == "mixed-request"),
                        "{fields}"
                    );
                }
                (answer, _) => panic!("{fields}: {:?}", answer.map_err(|e| e.key())),
            }
        }
    }

    #[test]
    fn malformed_exclusions_refuse_the_lane_record() {
        for malformed in [json!("src/a.rs"), json!(["src/a.rs", 17])] {
            let lane = json!({
                "item": "KEN-H",
                "status": "running",
                "touched": ["src/"],
                "touched_excluded": malformed,
            });
            assert!(serde_json::from_value::<Lane>(lane).is_err());
        }
    }

    /// At the lane: a pull request a record names, by its
    /// `pending_pr` or `parked` number for this repository or by its head
    /// branch (the recorded branch, or the item key, case apart), is that
    /// lane's work and no second holder; a number of another repository or
    /// another branch is not a name.
    #[test]
    fn a_pull_request_is_a_lanes_own_by_the_record_that_names_it() {
        let lane = |record: Value| -> Lane {
            let mut doc = json!({"item": "KEN-S", "status": "stopped"});
            for (key, value) in record.as_object().unwrap() {
                doc[key] = value.clone();
            }
            serde_json::from_value(doc).unwrap()
        };
        /// The record's extra fields, the lane's branch, the pull request
        /// and whether the record names it.
        type Row = (Value, Option<&'static str>, (u64, &'static str), bool);
        let rows: [Row; 9] = [
            (
                json!({"pending_pr": {"repo": "o/r", "pr": 7}}),
                None,
                (7, "feat"),
                true,
            ),
            (
                json!({"pending_pr": {"repo": "O/R", "pr": 7}}),
                None,
                (7, "feat"),
                true,
            ),
            (
                json!({"pending_pr": {"repo": "x/y", "pr": 7}}),
                None,
                (7, "feat"),
                false,
            ),
            (
                json!({"pending_pr": {"repo": "o/r", "pr": 9}}),
                None,
                (7, "feat"),
                false,
            ),
            (json!({"parked": {"pr": 7}}), None, (7, "feat"), true),
            (json!({}), Some("ken-s-work"), (8, "ken-s-work"), true),
            (json!({}), Some("ken-s-work"), (8, "feat"), false),
            (json!({}), None, (8, "KEN-S"), true),
            (json!({}), None, (8, "feat"), false),
        ];
        for (record, branch, (number, head), expected) in rows {
            assert_eq!(
                names_pull(&lane(record.clone()), branch, number, head, "o/r"),
                expected,
                "{record} {branch:?} #{number} {head}"
            );
        }
    }

    /// At the holder: the holder is judged by its identity
    /// reading, never by its status word, and an unreadable identity
    /// blocks as unknown.
    #[test]
    fn a_holder_is_judged_by_its_identity_reading_never_by_its_status_word() {
        let live = Identity {
            pid: 11,
            start: "ticks:1".into(),
        };
        let planted = Planted {
            items: [("KEN-L".to_owned(), body("`src/a.sh`"))].into(),
            readings: [
                (11, Reading::Live(live)),
                (
                    13,
                    Reading::Unreadable {
                        cause: "permission-denied",
                    },
                ),
            ]
            .into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        /// A holder's status word and pid, and the judgement: `Ok` yields,
        /// `Err` a refusal key and the field value it names.
        type Row = (
            &'static str,
            u32,
            std::result::Result<&'static str, (&'static str, &'static str)>,
        );
        let rows: [Row; 6] = [
            ("stopped", 11, Err(("launch-overlap", "src/a.sh"))),
            ("running", 11, Err(("launch-overlap", "src/a.sh"))),
            ("running", 12, Ok("yields")),
            ("stopped", 12, Ok("yields")),
            ("parked", 12, Ok("yields")),
            ("running", 13, Err(("holder-unreadable", "identity"))),
        ];
        for (status, pid, expected) in rows {
            let lanes = vec![holder("KEN-H", status, pid, Some(vec!["src/a.sh"]))];
            let judged = judge(
                &fleet_path(),
                &lanes,
                &[],
                &admission("KEN-L", &[]),
                &env(),
                &planted.host(&planted.still_runs()),
            );
            match (judged, expected) {
                (Ok(j), Ok(_)) => {
                    assert_eq!(j.touched, ["src/a.sh"], "{status} {pid}");
                }
                (Err(e), Err((key, field))) => {
                    assert_eq!(e.key(), key, "{status} {pid}: {e}");
                    assert!(
                        e.fields().iter().any(|(_, v)| v == field),
                        "{status} {pid}: {:?}",
                        e.fields()
                    );
                }
                (other, expected) => panic!("{status} {pid}: {other:?} against {expected:?}"),
            }
        }
        let done = vec![holder("KEN-H", "done", 11, Some(vec!["src/a.sh"]))];
        let judged = judge(
            &fleet_path(),
            &done,
            &[],
            &admission("KEN-L", &[]),
            &env(),
            &planted.host(&planted.still_runs()),
        );
        assert!(judged.is_ok(), "a done lane holds nothing: {judged:?}");
    }

    #[test]
    fn admit_refusal_lists_every_shared_file_and_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let lanes = [
            holder("KEN-A", "running", 11, Some(vec!["src/a.rs", "src/b.rs"])),
            holder("KEN-B", "running", 12, Some(vec!["src/c.rs"])),
        ];
        let mut doc = object(&path);
        record::set(&mut doc, "lanes", json!(lanes));
        let host = Host {
            still_runs: &|id| Reading::Live(id.clone()),
            ..Host::kernel()
        };
        let request = serde_json::from_value(json!({
            "item": "KEN-C", "paths": ["src/c.rs", "src/a.rs", "src/b.rs"],
        }))
        .unwrap();
        let err = admit_paths(&path, &mut doc, &request, &env(), &host).unwrap_err();
        assert_eq!(err.key(), "launch-overlap");
        let fields: BTreeMap<_, _> = err.fields().into_iter().collect();
        assert_eq!(fields["file"], "src/a.rs");
        assert_eq!(fields["holder"], "KEN-A");
        let overlaps: Value = serde_json::from_str(&fields["overlaps"]).unwrap();
        assert_eq!(
            overlaps,
            json!([
                {"file": "src/a.rs", "holder": "KEN-A"},
                {"file": "src/b.rs", "holder": "KEN-A"},
                {"file": "src/c.rs", "holder": "KEN-B"},
            ])
        );
    }

    #[test]
    fn shared_publication_holds_a_pushed_unresolved_legacy_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut world = object(&path);
        record::set(
            &mut world,
            "lanes",
            json!([
                {"item":"KEN-1", "status":"running", "touched":["src/b.sh"], "in_scope":["src/b.sh"]},
                {"item":"KEN-2", "status":"running", "host":"fixture-provider", "touched":["src/{a,b}.sh"]},
            ]),
        );
        std::fs::write(&path, serde_json::to_vec(&world).unwrap()).unwrap();
        let read = |pushed: bool| {
            shared_publication_evidence(
                &path,
                "KEN-1",
                &env(),
                |_, _, _| Ok(()),
                |lane, reference, _| {
                    assert_eq!(lane.item, "KEN-2");
                    Ok(pushed.then(|| (reference.to_owned(), "a".repeat(40))))
                },
            )
        };
        assert!(read(false).unwrap().unwrap().holders.is_empty());
        let refused = read(true).unwrap_err();
        assert_eq!(refused.key(), "push-shared-evidence-unread");
        assert!(
            refused
                .fields()
                .contains(&("holder".into(), "KEN-2".into()))
        );
        assert!(
            refused
                .fields()
                .contains(&("cause".into(), "unresolved-scoped-hold".into()))
        );
    }

    #[test]
    fn shared_publication_reads_tips_only_for_effective_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut world = object(&path);
        record::set(
            &mut world,
            "lanes",
            json!([
                {"item":"KEN-1", "status":"running", "touched":["src/", "src/reopened/keep.rs"],
                 "touched_excluded":["src/future.rs", "src/reopened/"], "in_scope":["src/"]},
                {"item":"KEN-2", "status":"running", "host":"fixture-provider", "touched":["src/future.rs"]},
                {"item":"KEN-3", "status":"running", "host":"fixture-provider", "touched":["src/reopened/"]},
            ]),
        );
        std::fs::write(&path, serde_json::to_vec(&world).unwrap()).unwrap();
        let evidence = shared_publication_evidence(
            &path,
            "KEN-1",
            &env(),
            |_, _, _| Ok(()),
            |lane, reference, _| {
                assert_eq!(lane.item, "KEN-3", "the released file needs no tip read");
                Ok(Some((reference.to_owned(), "a".repeat(40))))
            },
        )
        .unwrap()
        .unwrap();
        let [holder] = evidence.holders.as_slice() else {
            panic!("missing re-admitted path holder");
        };
        assert!(evidence.includes(holder, "src/reopened/keep.rs"));
        assert!(!evidence.includes(holder, "src/reopened/other.rs"));
    }

    /// A relaunch meets a running local holder of one of its record's exact
    /// files as a running lane's added path does, with one pass: under
    /// `ORCH_DELIVERY=push-base` it passes a holder whose current session
    /// holds a `review` stage (`lane-directive.md` § Recovery relaunch).
    #[test]
    fn a_relaunch_passes_a_holder_of_its_file_only_in_review_under_push_base() {
        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let planted = Planted {
            items: BTreeMap::new(),
            readings: [(
                11,
                Reading::Live(Identity {
                    pid: 11,
                    start: "ticks:1".into(),
                }),
            )]
            .into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let still_runs = planted.still_runs();
        let settings = |delivery: &[(&str, &str)]| {
            let environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = delivery
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect();
            crate::settings::load(
                &agent_runtime::settings::Roots {
                    project: dir.path().to_path_buf(),
                    common: dir.path().to_path_buf(),
                },
                &environment,
                &crate::settings::Flags {
                    state_dir: Some(dir.path().to_path_buf()),
                    private_env: true,
                },
            )
            .unwrap()
        };
        let push_base = settings(&[("ORCH_DELIVERY", "push-base")]);
        let pr = settings(&[]);
        let mut held = holder("KEN-H", "running", 11, Some(vec!["src/validate"]));
        held.session_since = Some("2026-01-29T15:00:00Z".into());
        let mut record = holder(
            "KEN-R",
            "stopped",
            12,
            Some(vec!["src/validate", "docs/v.md"]),
        );
        record.session_since = Some("2026-01-26T00:38:44Z".into());
        let lanes = [held, record.clone()];
        let state = state::item_path(dir.path(), "KEN-H");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        // Delivery, whether the holder's session holds a review stage, and
        // the judgement: `None` admits, else the refusal's held file.
        let rows: [(&Settings, bool, Option<&str>); 4] = [
            (&push_base, true, None),
            (&push_base, false, Some("src/validate")),
            (&pr, true, Some("src/validate")),
            (&pr, false, Some("src/validate")),
        ];
        for (settings, reviewed, expected) in rows {
            let stages = if reviewed {
                json!([{"kind": "review", "start": 1_769_699_000_u64, "end": 1_769_699_500_u64}])
            } else {
                json!([{"kind": "implement", "start": 1_769_699_000_u64}])
            };
            std::fs::write(&state, json!({"stages": stages}).to_string()).unwrap();
            let host = Host {
                accounts: Some(settings),
                ..planted.host(&still_runs)
            };
            let judged =
                relaunch_held(&path, &lanes, &[], &record, None, None, None, &env(), &host);
            match (judged, expected) {
                (Ok(()), None) => {}
                (Err(Error::LaunchOverlap { file, holder, .. }), Some(expected)) => {
                    assert_eq!((file.as_str(), holder.as_str()), (expected, "KEN-H"));
                }
                (other, _) => panic!(
                    "{:?} reviewed={reviewed}: {other:?}",
                    settings.validate.delivery()
                ),
            }
        }
    }

    /// A holder whose Location names a pattern holds the files it matches,
    /// so a running lane's added file meets that holder first, not only a
    /// later one whose folder holds it.
    #[test]
    fn a_holders_location_pattern_holds_the_files_it_matches() {
        let live = |pid| {
            Reading::Live(Identity {
                pid,
                start: "ticks:1".into(),
            })
        };
        let planted = Planted {
            items: [("KEN-A".to_owned(), body("`scripts/smoke/rows/*.sh`"))].into(),
            readings: [(11, live(11)), (12, live(12))].into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let lanes = vec![
            holder("KEN-A", "running", 11, None),
            holder("KEN-B", "running", 12, Some(vec!["scripts/smoke/rows/"])),
        ];
        let paths = ["scripts/smoke/rows/bar-controls.sh".to_owned()];
        let judged = judge(
            &fleet_path(),
            &lanes,
            &[],
            &Admission {
                tracker: None,
                ..admission("KEN-C", &paths)
            },
            &env(),
            &planted.host(&planted.still_runs()),
        );
        assert!(
            matches!(&judged, Err(Error::LaunchOverlap { file, holder, .. })
                if file == "scripts/smoke/rows/bar-controls.sh" && holder == "KEN-A"),
            "{judged:?}"
        );
    }

    /// A live holder with no recorded set is read from its item, once, and
    /// one whose item cannot be read blocks; a holder of another repository
    /// is never read.
    #[test]
    fn a_holder_without_a_touched_set_is_read_from_its_item_or_blocks_unread() {
        let planted = Planted {
            items: [
                ("KEN-L".to_owned(), body("`src/a.sh`")),
                ("KEN-H".to_owned(), body("`src/b.sh`")),
                (
                    "KEN-U".to_owned(),
                    Err("issue-read exit 1: refused".to_owned()),
                ),
                ("KEN-T".to_owned(), body("src/a.sh (unticked)")),
            ]
            .into(),
            readings: [(
                12,
                Reading::Live(Identity {
                    pid: 12,
                    start: "ticks:1".into(),
                }),
            )]
            .into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let mut other = holder("KEN-O", "running", 12, None);
        other.repo = Some("o/other".into());
        let lanes = vec![holder("KEN-H", "running", 12, None), other];
        judge(
            &fleet_path(),
            &lanes,
            &[],
            &admission("KEN-L", &[]),
            &env(),
            &planted.host(&planted.still_runs()),
        )
        .unwrap();
        assert_eq!(
            *planted.reads.borrow(),
            ["linear:KEN-L", "linear:KEN-H"],
            "the other repository's holder is not read"
        );
        for (item, cause) in [("KEN-U", "exit"), ("KEN-T", "location")] {
            let lanes = vec![holder(item, "running", 12, None)];
            let err = judge(
                &fleet_path(),
                &lanes,
                &[],
                &admission("KEN-L", &[]),
                &env(),
                &planted.host(&planted.still_runs()),
            )
            .unwrap_err();
            assert_eq!(err.key(), "holder-unreadable", "{item}");
            assert!(err.to_string().contains(cause), "{item}: {err}");
            assert_eq!(
                err.fields(),
                [
                    ("item".to_owned(), "KEN-L".to_owned()),
                    ("holder".to_owned(), item.to_owned()),
                    ("read".to_owned(), "touched".to_owned())
                ]
            );
        }
    }

    /// The touched set is the union of the Location
    /// paths, the brief's paths, the range's paths and the added paths; a
    /// path only one source names overlaps a holder.
    #[test]
    fn the_touched_set_is_the_union_of_every_source_and_each_alone_overlaps() {
        let dir = tempfile::tempdir().unwrap();
        let brief = dir.path().join("brief.md");
        std::fs::write(&brief, "Change `src/b.sh` under `tools/`.\n").unwrap();
        let planted = Planted {
            items: [("KEN-L".to_owned(), body("`src/a.sh`"))].into(),
            readings: [(
                11,
                Reading::Live(Identity {
                    pid: 11,
                    start: "ticks:1".into(),
                }),
            )]
            .into(),
            ranges: vec![
                "src/c.sh".to_owned(),
                "changelog.d/orch/x.md".to_owned(),
                "changelog.d".to_owned(),
            ],
            reads: RefCell::new(Vec::new()),
        };
        let range = ScopeRange {
            base: "main".into(),
            head: "HEAD".into(),
        };
        let added = ["src/d.sh".to_owned()];
        let full = Admission {
            brief_file: Some(&brief),
            repo_dir: Some(dir.path()),
            scope_range: Some(&range),
            paths: &added,
            ..admission("KEN-L", &[])
        };
        let judged = judge(
            &fleet_path(),
            &[],
            &[],
            &full,
            &env(),
            &planted.host(&planted.still_runs()),
        )
        .unwrap();
        assert_eq!(
            judged.touched,
            ["src/a.sh", "src/b.sh", "src/c.sh", "src/d.sh", "tools/"]
        );
        for held in ["src/a.sh", "src/b.sh", "src/c.sh", "src/d.sh", "tools/x"] {
            let lanes = vec![holder("KEN-H", "running", 11, Some(vec![held]))];
            let err = judge(
                &fleet_path(),
                &lanes,
                &[],
                &full,
                &env(),
                &planted.host(&planted.still_runs()),
            )
            .unwrap_err();
            assert_eq!(err.key(), "launch-overlap", "{held} overlaps");
        }
        let no_range = Admission {
            scope_range: Some(&range),
            repo_dir: None,
            ..admission("KEN-L", &[])
        };
        let err = judge(
            &fleet_path(),
            &[],
            &[],
            &no_range,
            &env(),
            &planted.host(&planted.still_runs()),
        )
        .unwrap_err();
        assert_eq!(err.key(), "touched-unreadable");
        assert_eq!(err.fields()[1].1, "classification");
    }

    #[test]
    fn a_relaunch_keeps_a_file_shared_with_an_append_only_lane() {
        use super::super::{LaunchLane, Request, apply_on};
        use agent_runtime::protocol::Outcome;
        use std::cell::Cell;

        const FILE: &str = "docs/log.md";
        const EXISTING_SCOPE: &str = "docs/notes.md";
        let writer = "KEN-W";
        let peer = "KEN-P";
        for (first, appender, close_reason) in [
            (writer, Some(peer), "keep-sandbox"),
            (writer, Some(peer), "restart-recovery"),
            (peer, Some(writer), "keep-sandbox"),
            (writer, None, "keep-sandbox"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let settings = registered_fixture_settings(dir.path());
            let brief = dir.path().join("brief");
            let append_brief = dir.path().join("append-brief");
            std::fs::write(&brief, "Edit `docs/log.md`.\n").unwrap();
            std::fs::write(&append_brief, "Append to `docs/log.md`.\n").unwrap();
            let writer_live = Cell::new(true);
            let still_runs = |id: &Identity| {
                if id.pid == 6000 || (id.pid == 6001 && writer_live.get()) {
                    Reading::Live(id.clone())
                } else {
                    Reading::Gone
                }
            };
            let host = Host {
                still_runs: &still_runs,
                accounts: Some(&settings),
                ..host()
            };
            let nonce = Cell::new(BASE_NONCE);
            let apply = |request: &Request| {
                let stamp = Env {
                    nonce: nonce.get(),
                    ..env()
                };
                nonce.set(stamp.nonce + 1);
                apply_on(&path, request, &stamp, LOCK, &host)
            };
            let initial_scope = |item| match appender {
                Some(appender) if appender == item => vec![FILE.to_owned()],
                None if item == writer => vec![EXISTING_SCOPE.to_owned()],
                _ => Vec::new(),
            };
            let launch = |item, append, in_scope| {
                Request::LaunchLane(Box::new(LaunchLane {
                    brief_file: Some(if append {
                        append_brief.clone()
                    } else {
                        brief.clone()
                    }),
                    in_scope,
                    mail_root: settings.roots.project.display().to_string(),
                    ..launch_fields(item)
                }))
            };
            let confirm = |id: &str, item| {
                let (pane, pid) = if item == writer {
                    writer_live.set(true);
                    ("%11", 6001)
                } else {
                    ("%12", 6000)
                };
                let Request::RecordOutcome(mut confirmation) = outcome(id, Outcome::Confirmed)
                else {
                    unreachable!()
                };
                confirmation.launch = Some(identity(pane, pid));
                apply(&Request::RecordOutcome(confirmation)).unwrap();
            };
            let start = |item| {
                let id = intent_id(
                    &apply(&launch(item, appender == Some(item), initial_scope(item))).unwrap(),
                );
                confirm(&id, item);
            };
            let stop = || {
                // The context handoff ends the attempt and keeps the worktree.
                writer_live.set(false);
                let close = serde_json::from_value(json!({
                    "op": "close-owned-resources",
                    "item": writer,
                    "no_landing": {"reason": close_reason, "source": "overseer"},
                }))
                .unwrap();
                let id = intent_id(&apply(&close).unwrap());
                apply(&outcome(&id, Outcome::Confirmed)).unwrap();
                assert_eq!(lane_doc(&path, writer)["status"], "stopped");
            };
            start(first);
            // An exclusive holder can take the path while the writer yields.
            if appender.is_none() {
                stop();
            }
            start(if first == writer { peer } else { writer });

            let peer_record = lane_doc(&path, peer);
            assert_eq!(peer_record["status"], "running");
            assert_eq!(peer_record["touched"], json!([FILE]));
            assert_eq!(peer_record["in_scope"], json!(initial_scope(peer)));
            assert_eq!(
                lane_doc(&path, writer)["in_scope"],
                json!(initial_scope(writer))
            );

            let without_scope = launch(writer, false, Vec::new());
            let expected_scope = if appender.is_none() {
                let before = object(&path);
                let refused = apply(&without_scope).unwrap_err();
                assert!(matches!(refused, Error::LaunchOverlap { file, holder, .. }
                    if file == FILE && holder == peer));
                assert_eq!(object(&path), before);

                let requested = launch(writer, true, vec!["./docs//log.md".into()]);
                let launched = apply(&requested)
                    .unwrap_or_else(|err| panic!("explicit scope refused {}: {err}", err.key()));
                let expected = json!([FILE, EXISTING_SCOPE]);
                let resumed = lane_doc(&path, writer);
                assert_eq!(resumed["status"], "preparing");
                assert_eq!(resumed["touched"], json!([FILE]));
                assert_eq!(resumed["in_scope"], expected);
                assert_eq!(lane_doc(&path, peer), peer_record);
                confirm(&intent_id(&launched), writer);
                stop();
                expected
            } else {
                stop();
                json!(initial_scope(writer))
            };

            apply(&without_scope)
                .unwrap_or_else(|err| panic!("relaunch refused {}: {err}", err.key()));
            let resumed = lane_doc(&path, writer);
            assert_eq!(resumed["status"], "preparing");
            assert_eq!(resumed["touched"], json!([FILE]));
            assert_eq!(resumed["in_scope"], expected_scope);
            assert_eq!(lane_doc(&path, peer), peer_record);
        }
    }

    #[test]
    fn an_explicit_relaunch_scope_is_owned_by_the_carrier_too() {
        use super::super::{LaunchLane, Request, apply_on};

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let settings = registered_fixture_settings(dir.path());
        let file = "docs/log.md";
        let mut carrier = delegating_holder("stopped", vec![file]);
        carrier.tracker = None;
        carrier.in_scope = Some(vec![file.into()]);
        carrier.carried.push(Carried {
            item: "KEN-L".into(),
            tracker: Some("linear".into()),
            repo: None,
            at: env().iso(),
            paths: Some(vec![file.into()]),
            checkout_paths: None,
            exclusions: Vec::new(),
            in_scope: vec![file.into()],
        });
        let mut doc = object(&path);
        doc["lanes"] = json!([carrier]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();

        let request = Request::LaunchLane(Box::new(LaunchLane {
            in_scope: vec![file.into()],
            mail_root: settings.roots.project.display().to_string(),
            ..launch_fields("KEN-H")
        }));
        let host = Host {
            accounts: Some(&settings),
            ..host()
        };
        apply_on(&path, &request, &env(), LOCK, &host).unwrap();
        let resumed = lane(&path, "KEN-H");
        assert_eq!(resumed.shared_paths().in_scope, [file]);
        assert_eq!(resumed.carried[0].in_scope, [file]);
    }

    #[test]
    fn a_relaunch_checks_each_peers_scope_against_its_own_hold() {
        let planted = Planted {
            items: BTreeMap::new(),
            readings: [11, 12]
                .into_iter()
                .map(|pid| {
                    (
                        pid,
                        Reading::Live(Identity {
                            pid,
                            start: "ticks:1".into(),
                        }),
                    )
                })
                .collect(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let file = "docs/log.md";
        let other = "docs/notes.md";
        let appender = holder("KEN-A", "running", 11, Some(vec![file, other]));
        let mut appender = serde_json::to_value(appender).unwrap();
        appender["in_scope"] = json!([file]);
        let joined = json!({
            "item": "KEN-C", "at": env().iso(), "paths": [file], "in_scope": [file]
        });
        let exclusive = holder("KEN-E", "running", 12, Some(vec![file]));
        let stopped = holder("KEN-S", "stopped", 13, Some(vec![file, other]));
        // The carrier still holds the file if its joined item leaves.
        for (owner, carried, carrier_shared, held_by_appender) in [
            ("holder", json!([]), json!({}), vec![other]),
            (
                "joined item",
                json!([&joined]),
                json!({"touched": [file]}),
                vec![file, other],
            ),
            (
                "both",
                json!([&joined]),
                json!({"touched": [file], "in_scope": [file]}),
                vec![other],
            ),
        ] {
            let mut appender = appender.clone();
            appender["carried"] = carried;
            appender["carrier_shared"] = carrier_shared;
            let lanes = [serde_json::from_value(appender).unwrap(), exclusive.clone()];
            let result = relaunch_held(
                &fleet_path(),
                &lanes,
                &[],
                &stopped,
                None,
                None,
                None,
                &env(),
                &planted.host(&planted.still_runs()),
            );
            let Err(Error::LaunchOverlap { overlaps, .. }) = result else {
                panic!("expected the exclusive holds to block relaunch: {result:?}");
            };
            let expected: Vec<_> = held_by_appender
                .into_iter()
                .map(|path| (path.to_owned(), "KEN-A".to_owned()))
                .chain([(file.to_owned(), "KEN-E".to_owned())])
                .collect();
            assert_eq!(overlaps, expected, "scope owner: {owner}");
        }
    }

    fn judge_brief_against_holder(text: &str) -> Result<Judged> {
        let dir = tempfile::tempdir().unwrap();
        let brief = dir.path().join("brief.md");
        std::fs::write(&brief, text).unwrap();
        let identity = Identity {
            pid: 11,
            start: "ticks:1".into(),
        };
        let planted = Planted {
            items: [("KEN-L".to_owned(), body("`src/portal.sh`"))].into(),
            readings: [(identity.pid, Reading::Live(identity))].into(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let mut held = holder(
            "KEN-H",
            "running",
            11,
            Some(vec!["scripts/sandbox-shots.sh"]),
        );
        held.mail_root = Some(dir.path().display().to_string());
        judge(
            &dir.path().join("workflow-state-oversee.json"),
            &[held],
            &[],
            &Admission {
                brief_file: Some(&brief),
                launch: Launch::First(dir.path()),
                ..admission("KEN-L", &[])
            },
            &env(),
            &planted.host(&planted.still_runs()),
        )
    }

    #[test]
    fn do_not_edit_brief_paths_leave_the_holder_alone() {
        // KEN-5910's reported brief and the same direction with the path as its object.
        for brief in [
            "KEN-H holds `scripts/sandbox-shots.sh`; ask for screenshot units, do not edit it.",
            "Do not edit `scripts/sandbox-shots.sh:14`. Do not edit `src/portal.sh`.",
        ] {
            let judged = judge_brief_against_holder(brief).unwrap();
            assert_eq!(judged.join, None, "{brief}");
            assert_eq!(judged.touched, ["src/portal.sh"], "{brief}");
        }
    }

    #[test]
    fn edit_brief_paths_are_held_by_existing_lanes() {
        for brief in [
            "Edit `scripts/sandbox-shots.sh`.",
            "Edit `scripts/sandbox-shots.sh` for portal coverage. Do not edit `scripts/sandbox-shots.sh` for clock coverage.",
        ] {
            let refused = judge_brief_against_holder(brief).unwrap_err();
            assert!(
                matches!(refused, Error::LaunchOverlap { file, holder, .. }
                    if file == "scripts/sandbox-shots.sh" && holder == "KEN-H"),
                "{brief}"
            );
        }
    }

    /// A container is refused from its body with nothing
    /// written; a launch naming no tracker reads no item.
    #[test]
    fn an_ineligible_item_is_refused_and_an_untracked_launch_reads_nothing() {
        let planted = Planted {
            items: [(
                "KEN-C".to_owned(),
                Ok(ItemRead {
                    children: 2,
                    ..ItemRead::default()
                }),
            )]
            .into(),
            readings: BTreeMap::new(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let err = judge(
            &fleet_path(),
            &[],
            &[],
            &admission("KEN-C", &[]),
            &env(),
            &planted.host(&planted.still_runs()),
        )
        .unwrap_err();
        assert_eq!(err.key(), "item-ineligible");
        assert_eq!(err.fields()[1].1, "parent-with-children");
        let untracked = Admission {
            tracker: None,
            ..admission("KEN-C", &[])
        };
        let judged = judge(
            &fleet_path(),
            &[],
            &[],
            &untracked,
            &env(),
            &planted.host(&planted.still_runs()),
        )
        .unwrap();
        assert!(judged.touched.is_empty());
        assert_eq!(
            *planted.reads.borrow(),
            ["linear:KEN-C"],
            "one read, the refused one"
        );
    }
}
