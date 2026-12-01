//! The admission judgement a lane launch runs before the cap, and a
//! running lane runs for a path it adds: the item's eligibility from its
//! body, its touched set as the
//! union of the item's Location paths, the brief's edit paths, the change-scope
//! paths over the range the request names and the paths the request adds,
//! and every holder of a shared path judged by its lane's liveness through
//! the occupancy identity reads, never by its status word.
//!
//! | Holder's lane reads (`occupancy::lane_charge`) | Judgement |
//! |---|---|
//! | `live`, `wake` or `preparing`, before its review | a first launch joins it where [`join_checkout`] allows; a running lane's added path, and a relaunch's recorded set, block: `launch-overlap holder=<item>` |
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
//! names in scope is left out of the comparison. A `read_only` lane, which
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
//! issue number or a body line `Closes` naming it) nor a fleet lane holds
//! its changed paths against a first launch: `launch-overlap holder=#N`.
//! The open pull requests are read once after the lanes through `verify::Gh`
//! where a join stands or a first launch names touched paths. Closed, merged
//! and forked pull requests hold nothing. An unread or incomplete inventory
//! blocks `holders-unreadable`. They are read of the repository
//! the request names, else of the checkout it names (`repo_dir`, the
//! fleet's own repository, whose lane records name none): the slug `gh repo
//! view` answers in the checkout, else the one its `origin` remote names on
//! github.com; a checkout naming no GitHub repository blocks
//! `holders-unreadable read=repo`. A request naming neither reads none.
//!
//! The item's body is read only where the request names its tracker: a
//! launch that names none is judged on the sources it does name. A writing
//! `linear` item's launch blockers are read with it, and every container
//! ancestor's up its `parent_id` chain: an open blocker anywhere on the
//! chain refuses `launch-blocked` naming the blockers, and a node the
//! tracker could not read whole, or whose answer carries no launch-blocker
//! field, refuses `launch-blocked-unread`, before any holder is judged or
//! any record is written.
//!
//! A launch is bound before its item is read: its checkout (`mail_root`)
//! is of the fleet's repository, the one the fleet file sits in, by git
//! common directory or by the `owner/name` both origins name, or of one
//! the fleet's `ORCH_CONNECTED_REPOS` lists; any other refuses
//! `overseer-foreign`, and a binding that cannot be read `overseer-unjudged`.
//! A fleet file in no checkout names no repository and binds every launch
//! as its own. A relaunch is bound the same way, on its request's checkout
//! and its effective tracker and repository (the request's, else the
//! record's). Its touched set, scope and Ancestor gate stand from its first
//! admission, and that set meets the holders standing now as a running
//! lane's added path does ([`relaunch_held`]). A `github` item of another repository than the checkout's,
//! or a `linear` item of another team than the fleet's `LINEAR_TEAM` on
//! the fleet's own repository, refuses `item-foreign`, and a repository or
//! team that cannot be resolved `item-repo-unresolved`.

use agent_runtime::confine::{self, Answer as Confinement};
use agent_runtime::harness::Harness;
use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::record::{self, Document};
use std::borrow::Cow;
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
use crate::settings::{Delivery, Settings};
use crate::state::{
    self, Carried, CheckedFiles, CloseFiles, FileHold, Lane, LaneMembers, LaneStatus,
    NarrowedPaths, PreviousFiles, StageKind,
};
use crate::verify::wire::{Nullable, Pull, PullFile};
use crate::verify::{Answer, Gh};
use agent_runtime::journal::{Env, intents};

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
    Linear { name: String, kind: String },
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
    roles: Cache<(), crate::watch::tracker::WorkflowRoles>,
    asks: Cache<(), Vec<crate::mailbox::Envelope>>,
    items: Cache<TrackerItemKey, TrackerItem>,
    branches: Cache<HostedBranchKey, BranchChange, BranchUnread>,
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
                read_open_details(clis, repo, listed.iter().map(|entry| entry.pull.number))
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

/// A first launch's requested cycle judged over its touched set by the arm
/// the `tier` verb runs: a brief that requests a cycle narrower than the one
/// its touched set earns refuses the launch, naming both; an arm that could
/// not answer refuses it too, since an unjudged cycle grants nothing. A
/// standard request is the widest cycle, which no touched set can widen.
pub(super) fn tier_judged(
    item: &str,
    requested: &str,
    touched: &[String],
    dir: &Path,
    host: &Host,
) -> Result<()> {
    let Some(judged) = wider_cycle(item, requested, touched, dir, host)? else {
        return Ok(());
    };
    let cause = judged.cause.split(' ').next().unwrap_or_default();
    Err(Error::from(agent_runtime::Error::refused(
        "tier-narrower",
        &[
            ("item", item),
            ("requested", requested),
            ("judged", judged.cycle.word()),
            ("cause", cause),
        ],
    )))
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

/// Judge the paths a lane adds, or release paths from a running lane.
/// Without `remove_paths`, the request judges the union of its sources
/// and `paths`, and adds that set to the existing lane record, if any.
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
    /// Release these repository-relative names from a running lane.
    /// This request takes no paths or sources to add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_paths: Option<Vec<String>>,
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

/// The judgement, and the lane record as written where one stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathsAdmitted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Box<Lane>>,
    /// The resulting touched set.
    pub touched: Vec<String>,
    /// The narrowed set to forward to the lane when this field is present.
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
    /// The lane changes no repository file, as its launch enforces: it
    /// touches no path and is not held on its item's launch blockers.
    pub read_only: bool,
    /// The read-only inputs shared by this heartbeat, where it is the caller.
    pub heartbeat: Option<&'r HeartbeatReads>,
}

/// What the judged set is to the fleet, which decides what a live holder
/// of a shared path does to it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Launch<'r> {
    /// A first launch, from the checkout it runs in, bound to the fleet's
    /// repository before anything is read: it may join a live holder.
    First(&'r Path),
    /// A native launcher needs a checked preparation and opens its own session.
    Native(&'r Path),
    /// A recorded lane's relaunch, bound on its own ([`bound`]): it carries
    /// its own record's work, so it never joins another lane.
    Relaunch(&'r [String]),
    /// Paths a running lane adds, bound when it was admitted.
    Added,
}

impl<'r> Admission<'r> {
    /// The checkout a first launch runs in; none for any other judgement.
    fn checkout(&self) -> Option<&'r Path> {
        match self.launch {
            Launch::First(checkout) | Launch::Native(checkout) => Some(checkout),
            Launch::Relaunch(_) | Launch::Added => None,
        }
    }
}

/// What the judge answers when it admits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Judged {
    /// The paths the lane holds: its sources', none for a read-only lane.
    pub touched: Vec<String>,
    pub excluded: Option<Vec<String>>,
    pub repo: Option<String>,
    /// The sources' paths the tier classifies, whatever the lane writes.
    pub classified: Vec<String>,
    pub in_scope: Vec<String>,
    /// The running lane a first launch joins in place of opening its own.
    pub join: Option<Join>,
    /// The launch checkout's canonical common git folder, as the binding
    /// read it; `None` where no checkout was read.
    pub checkout_common: Option<PathBuf>,
    pub passed_review: bool,
}

/// A live holder before its review that a first launch ships with, at its
/// index among the judged lanes, and what tied them: a shared path, or the
/// candidate's launch blockers the holder carries. The tie is the refusal
/// the launch answers where the holder turns out to own a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Join {
    pub holder: usize,
    tie: Tie,
    location: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tie {
    File(String),
    Blockers(Vec<String>),
}

impl Tie {
    /// The field a refusal names the tie by, so the overseer sees what
    /// holds the launch without searching the fleet for it.
    fn field(&self) -> (&'static str, String) {
        match self {
            Tie::File(file) => ("file", file.clone()),
            Tie::Blockers(blockers) => ("blockers", blockers.join(",")),
        }
    }
}

/// The `join-unreachable` refusal of `item` by a holder whose stage and
/// mailbox are on its host (`route`): the tie, the holder and the route,
/// then whatever the head verdict adds.
fn join_unreachable(
    item: &str,
    tie: &Tie,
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
    fn refusal(&self, item: &str, holder: &str) -> Error {
        match &self.tie {
            Tie::File(file) => Error::LaunchOverlap {
                item: item.to_owned(),
                file: file.clone(),
                holder: holder.to_owned(),
            },
            Tie::Blockers(blockers) => Error::LaunchBlocked {
                item: item.to_owned(),
                blockers: blockers.clone(),
            },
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
        Some(TrackerState::Linear { name, kind }) if !name.is_empty() && !kind.is_empty() => {
            if crate::watch::tracker::finished(kind) {
                Some("selection-terminal")
            } else if kind == "triage" {
                Some("selection-triage")
            } else {
                let roles = observe(
                    Some(&heartbeat.roles),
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
                if *name == roles.states.verifying {
                    Some("selection-verifying")
                } else if item
                    .item
                    .blocked_by_launch
                    .as_ref()
                    .is_some_and(Vec::is_empty)
                    && labels.contains(&roles.labels.blocked)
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
            .any(|label| label == "blocked")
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

/// The backticked tokens of `text` holding no whitespace, each less a
/// `:N` or `:N-M` line suffix. In a brief, omit a do-not-edit mention.
fn ticks(text: &str, source: PathSource) -> Vec<String> {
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
        if token.is_empty()
            || token.chars().any(char::is_whitespace)
            || (matches!(source, PathSource::Brief) && do_not_edit(before, rest))
        {
            continue;
        }
        found.push(without_line_suffix(token).to_owned());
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
fn location_paths(body: &str) -> std::result::Result<Vec<String>, &'static str> {
    let mut located = false;
    let mut paths = Vec::new();
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if is_location_line(line) {
            located = true;
            paths.extend(named_paths(line, PathSource::Location));
        }
    }
    if located && paths.is_empty() {
        return Err("location");
    }
    Ok(paths)
}

/// Where a source catalog's `skills/` tree renders in the checkout that
/// installs it.
const SKILLS_SOURCE: &str = "skills/";
const SKILLS_RENDER: &str = ".agents/skills/";

/// The paths `text` names: its backticked tokens that read as a path
/// ([`is_path`]). Item text names files in prose beside flags and function
/// names, so the form is the rule; the touched set reaches change-scope
/// as `--path` values, which refuses one that reads as an option. Text
/// that names the bare render directory beside paths under `skills/`
/// ("with their `.agents/skills` renders") names the render of each of
/// those paths in place of the directory, which no file of a branch meets.
/// With no `skills/` path to render, the directory stays, spelled
/// [`SKILLS_RENDER`] so it meets every render under it: it is then the only
/// claim on the renders the item writes, such as those a `kendex-local.toml`
/// instruction or a render-engine change rewrites.
fn named_paths(text: &str, source: PathSource) -> Vec<String> {
    let mut paths: Vec<String> = ticks(text, source)
        .into_iter()
        .filter(|t| is_path(t))
        .map(|t| reserved(&t))
        .collect();
    let is_render_root = |p: &str| p.trim_end_matches('/') == SKILLS_RENDER.trim_end_matches('/');
    if paths.iter().any(|p| is_render_root(p)) {
        let mut renders: Vec<String> = paths
            .iter()
            .filter_map(|p| p.strip_prefix(SKILLS_SOURCE))
            .map(|rest| format!("{SKILLS_RENDER}{rest}"))
            .collect();
        if renders.is_empty() {
            renders.push(SKILLS_RENDER.to_owned());
        }
        paths.retain(|p| !is_render_root(p));
        paths.extend(renders);
    }
    paths
}

/// Whether a backticked token reads as a path: one holding a `/`, less a
/// URL, or a file name with an extension (`Cargo.lock`, `.gitignore`), and
/// never an option word or a pattern wild from its first part, which has
/// no folder to reserve ([`reserved`]). A function, a field or a version
/// names no file.
fn is_path(token: &str) -> bool {
    if token.starts_with('-') || token.contains("://") {
        return false;
    }
    if token.split('/').next().is_some_and(is_wild) {
        return false;
    }
    if token.contains('/') {
        return true;
    }
    let name_chars = token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@'));
    let extension = token.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.starts_with(|c: char| c.is_ascii_alphabetic())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    name_chars && extension
}

/// A reservation names files and folders, and overlap is judged on the
/// names alone ([`meets`]), so a pattern such as `scripts/rows/*.sh` read
/// as a name would hold no file it matches. A path token holding a
/// wildcard reserves the folder above its first wildcard part, which holds
/// every file the pattern can match.
fn reserved(token: &str) -> String {
    let parts: Vec<&str> = token.split('/').collect();
    match parts.iter().position(|part| is_wild(part)) {
        Some(at) => format!("{}/", parts[..at].join("/")),
        None => token.to_owned(),
    }
}

/// `[` is no wildcard here: frameworks put it in real file names
/// (`app/[slug]/page.tsx`), which stay exact names.
fn is_wild(part: &str) -> bool {
    part.contains(['*', '?'])
}

/// The touched set: the body's Location paths, the brief's edit paths, the
/// range's changed paths and the paths added, `changelog.d/` left out in
/// either spelling, read in `root`, the checkout it is recorded for
/// ([`folders`]). The admission judges holders over it and the tier
/// classifies it, so both read one set from the same inputs. A Location
/// line naming no path is unread (`location`).
pub(super) fn touched(
    root: Option<&Path>,
    body: Option<&str>,
    brief: Option<&str>,
    range: &[String],
    added: &[String],
) -> std::result::Result<Vec<String>, &'static str> {
    let mut touched: BTreeSet<String> = BTreeSet::new();
    if let Some(body) = body {
        touched.extend(location_paths(body)?);
    }
    if let Some(brief) = brief {
        touched.extend(named_paths(brief, PathSource::Brief));
    }
    touched.extend(range.iter().chain(added).cloned());
    touched.retain(|p| !p.is_empty() && !covers(UNCOUNTED_PREFIX, p));
    let touched: Vec<String> = touched.into_iter().collect();
    Ok(folders(root, &touched))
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
fn covers(scope: &str, file: &str) -> bool {
    let (scope, file) = (scope.trim_end_matches('/'), file.trim_end_matches('/'));
    file == scope
        || file
            .strip_prefix(scope)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `entries` as an admitted set records them, sorted and once each: an
/// entry naming a folder in `root`, the checkout it is recorded for, ends
/// in `/`, the spelling a dev round reads as covering the paths under it
/// and the tier classifies. A file, a symlink (a pull request's files name
/// one at its own path, whatever it points at), or a path naming nothing
/// there or whose metadata cannot be read, stays as written. Matching
/// never needs it: [`meets`] reads either spelling as the folder.
fn folders(root: Option<&Path>, entries: &[String]) -> Vec<String> {
    let is_folder =
        |root: &Path, e: &str| std::fs::symlink_metadata(root.join(e)).is_ok_and(|m| m.is_dir());
    let folder = |e: &String| match root {
        Some(root) if !e.is_empty() && !e.ends_with('/') && is_folder(root, e) => format!("{e}/"),
        _ => e.clone(),
    };
    let set: BTreeSet<String> = entries.iter().map(folder).collect();
    set.into_iter().collect()
}

#[derive(Clone, Copy)]
struct PathSet<'a> {
    include: &'a [String],
    exclude: &'a [String],
}

impl<'a> PathSet<'a> {
    fn included(include: &'a [String]) -> Self {
        Self {
            include,
            exclude: &[],
        }
    }

    fn exclusions(self) -> impl Iterator<Item = &'a str> {
        self.exclude.iter().map(String::as_str)
    }

    // A separately admitted descendant can restore part of a release.
    fn excludes(self, entry: &str, file: &str) -> bool {
        self.exclusions()
            .any(|e| covers(e, file) && (!covers(e, entry) || covers(entry, e)))
    }
}

impl<'a> From<&'a Lane> for PathSet<'a> {
    fn from(lane: &'a Lane) -> Self {
        Self {
            include: lane.touched_paths().unwrap_or_default(),
            exclude: lane.touched_excluded().unwrap_or_default(),
        }
    }
}

fn shared_name<'a>(a: &'a str, b: &'a str) -> Option<&'a str> {
    meets(a, b).then_some(if b.len() > a.len() { b } else { a })
}

/// The paths `a` and `b` share that the scope leaves in, each the longer
/// of its pair, sorted and unique. A released name uses the same coverage
/// rule as an included name, so both lanes cannot claim any descendants
/// should the name later become a directory.
fn shared(a: PathSet, b: PathSet, scope: &[String]) -> Vec<String> {
    let mut files = BTreeSet::new();
    for x in a.include {
        for y in b.include {
            if !covers(UNCOUNTED_PREFIX, y)
                && let Some(file) = shared_name(x, y)
                && !a.excludes(x, file)
                && !b.excludes(y, file)
                && !scope.iter().any(|s| covers(s, file))
            {
                files.insert(file.to_owned());
            }
        }
    }
    files.into_iter().collect()
}

/// Whether a holder record belongs to the request's repository: both name
/// the same one, case apart, or neither names one, the fleet's own.
pub(super) fn same_repo(left: Option<&str>, right: Option<&str>, own: Option<&str>) -> bool {
    match (left.or(own), right.or(own)) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, Some(_)) | (Some(_), None) => false,
    }
}

/// How a holder stands: live blocks, unknown blocks as unreadable,
/// anything else yields.
enum Holding {
    Live,
    Closing,
    Retained,
    Unknown(String),
    Yields,
}

/// The effective set and authority of a standing lane. Legacy tracker
/// failures are part of the claim and survive a pending close or park.
struct Claim<'a> {
    repo: Option<&'a str>,
    paths: std::result::Result<Cow<'a, [String]>, String>,
    exclude: Cow<'a, [String]>,
    scope: Cow<'a, [String]>,
    authority: Option<FileHold>,
    holding: Holding,
}

impl Claim<'_> {
    fn paths(&self, unreadable: impl FnOnce(String) -> Error) -> Result<PathSet<'_>> {
        let include = self
            .paths
            .as_deref()
            .map_err(|cause| unreadable(cause.clone()))?;
        Ok(PathSet {
            include,
            exclude: &self.exclude,
        })
    }

    fn append_exceptions(&self) -> &[String] {
        match self.holding {
            Holding::Retained | Holding::Closing => &self.scope,
            _ => &[],
        }
    }

    fn snapshot(&self, retain: bool) -> CloseFiles {
        let files = match &self.paths {
            Ok(include) => CheckedFiles::Paths {
                include: include.to_vec(),
                exclude: self.exclude.to_vec(),
            },
            Err(cause) => CheckedFiles::Unreadable {
                cause: cause.clone(),
            },
        };
        CloseFiles {
            files,
            retain,
            append_only: if retain {
                self.scope.to_vec()
            } else {
                self.append_exceptions().to_vec()
            },
        }
    }
}

fn closing(lane: &Lane, intents: &[Intent]) -> bool {
    lane.extra.contains_key(state::PARK_OWED)
        || handoff(lane, intents).is_some()
        || intents.iter().any(|intent| {
            intent.target == lane.item && intent.op == EffectOp::CloseResources && intent.open()
        })
}

pub(super) fn refuse_owed_park(lane: &Lane) -> Result<()> {
    if lane.extra.contains_key(state::PARK_OWED) {
        return Err(agent_runtime::Error::refused("park-owed", &[("item", &lane.item)]).into());
    }
    Ok(())
}

/// A superseded launch owns its destination until its close confirms.
pub(crate) fn handoff<'a>(lane: &Lane, intents: &'a [Intent]) -> Option<&'a Intent> {
    if let Some(id) = lane.extra.get(state::FILE_HANDOFF).and_then(Value::as_str) {
        return intents.iter().find(|intent| intent.id == id);
    }
    // Older supersession records stamped Stopped before writing this
    // pointer. Match the last launch to the same attempt and its close.
    if lane.status != LaneStatus::Stopped {
        return None;
    }
    let index = intents
        .iter()
        .rposition(|intent| intent.target == lane.item && intent.op == EffectOp::LaunchSession)?;
    let launch = &intents[index];
    if lane.session_since.as_deref() != Some(launch.created_at.as_str())
        || launch
            .observation
            .as_ref()
            .and_then(|value| value.get("cause"))
            .and_then(Value::as_str)
            != Some("superseded-by-close")
        || intents[index + 1..].iter().any(|intent| {
            intent.target == lane.item
                && intent.op == EffectOp::CloseResources
                && intent.outcome == agent_runtime::protocol::Outcome::Confirmed
        })
    {
        return None;
    }
    Some(launch)
}

pub(super) fn previous_files(
    path: &Path,
    lane: &Lane,
    intents: &[Intent],
) -> Result<Option<PreviousFiles>> {
    let pending = handoff(lane, intents).or_else(|| {
        intents.iter().find(|intent| {
            intent.op == EffectOp::LaunchSession && intent.target == lane.item && intent.open()
        })
    });
    pending
        .map(|intent| LaneMembers::of(path, intent).map(|members| members.previous_files))
        .transpose()
        .map(Option::flatten)
}

fn standing_claim<'a>(
    path: &Path,
    lane: &'a Lane,
    intents: &[Intent],
    heartbeat: Option<&HeartbeatReads>,
    env: &Env,
    host: &Host,
) -> Result<Claim<'a>> {
    let authority = lane.file_hold(path)?;
    let close = intents.iter().find(|intent| {
        intent.target == lane.item && intent.op == EffectOp::CloseResources && intent.open()
    });
    let snapshot = match close {
        Some(intent) => LaneMembers::of(path, intent)?.close_files,
        None => None,
    };
    let snapshot = match snapshot {
        Some(files) => Some(files),
        None if lane.extra.contains_key(state::PARK_OWED) => {
            record::field(path, &lane.extra, state::PARK_FILES)?
        }
        None => None,
    };
    if let Some(files) = snapshot {
        let (paths, exclude) = match files.files {
            CheckedFiles::Paths { include, exclude } => (Ok(Cow::Owned(include)), exclude),
            CheckedFiles::Unreadable { cause } => (Err(cause), Vec::new()),
        };
        return Ok(Claim {
            repo: lane.repo.as_deref(),
            paths,
            exclude: Cow::Owned(exclude),
            scope: Cow::Owned(files.append_only),
            authority,
            holding: Holding::Closing,
        });
    }
    let closing = closing(lane, intents);
    let holding = if lane.read_only || matches!(lane.status, LaneStatus::Done | LaneStatus::Parked)
    {
        Holding::Yields
    } else if handoff(lane, intents).is_some() {
        Holding::Closing
    } else if authority == Some(FileHold::Retained) {
        Holding::Retained
    } else {
        match execution(lane, intents, env, host) {
            Holding::Live if closing => Holding::Closing,
            Holding::Yields if lane.status.in_flight() && (closing || authority.is_some()) => {
                Holding::Closing
            }
            state => state,
        }
    };
    let paths = if matches!(holding, Holding::Yields) {
        Ok(Cow::Borrowed(&[] as &[String]))
    } else {
        if lane.touched_paths().is_none()
            && let Some(tracker) = lane.tracker.as_deref()
        {
            require_tracker_read(heartbeat, tracker, "holder")?;
        }
        effective_paths(lane, heartbeat, host)
    };
    Ok(Claim {
        repo: lane.repo.as_deref(),
        paths,
        exclude: Cow::Borrowed(lane.touched_excluded().unwrap_or_default()),
        scope: Cow::Borrowed(match holding {
            Holding::Closing => &[],
            _ => lane.in_scope.as_deref().unwrap_or_default(),
        }),
        authority,
        holding,
    })
}

fn execution(lane: &Lane, intents: &[Intent], env: &Env, host: &Host) -> Holding {
    if super::lane::native_surface(lane.surface.as_deref()) {
        return if lane.status.in_flight() {
            Holding::Live
        } else {
            Holding::Yields
        };
    }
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

/// A stored empty set is authoritative. A legacy writer's Location is read
/// only when the transition needs its claim, through that writer's tracker.
fn effective_paths<'a>(
    lane: &'a Lane,
    heartbeat: Option<&HeartbeatReads>,
    host: &Host,
) -> std::result::Result<Cow<'a, [String]>, String> {
    if lane.read_only {
        return Ok(Cow::Borrowed(&[]));
    }
    if let Some(paths) = lane.touched_paths() {
        return Ok(Cow::Borrowed(paths));
    }
    let tracker = lane.tracker.as_deref().ok_or("tracker-unnamed")?;
    let reads = host
        .admission
        .as_ref()
        .ok_or("admission-reads-unavailable")?;
    let item = item_observation(reads, heartbeat, tracker, &lane.item, lane.repo.as_deref())?;
    legacy_paths(lane, &item.item.body).map(Cow::Owned)
}

fn legacy_paths(lane: &Lane, body: &str) -> std::result::Result<Vec<String>, String> {
    let paths = location_paths(body)?;
    if paths.is_empty() {
        return Err("location-unnamed".to_owned());
    }
    Ok(folders(lane.mail_root.as_deref().map(Path::new), &paths))
}

/// The branch the holder's item state records, read beside the fleet
/// record: `None` where no item state stands or it names none.
#[allow(
    clippy::disallowed_methods,
    reason = "the admission's one read of a holder's item state, for the branch its obligation names; nothing is written"
)]
fn holder_branch(fleet: &Path, holder: &str) -> Result<Option<String>> {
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
fn holds(lane: &Lane, repo: Option<&str>, own: Option<&str>) -> bool {
    lane.status != LaneStatus::Done && !lane.read_only && same_repo(lane.repo.as_deref(), repo, own)
}

/// The one lane that [`holds`] and carries every launch blocker, as its
/// item or a joined one: the lane a blocked candidate ships with. None, or
/// two, is no such lane.
fn carrier(
    lanes: &[Lane],
    blockers: &[String],
    repo: Option<&str>,
    own: Option<&str>,
) -> Option<usize> {
    let mut found = lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| holds(lane, repo, own) && blockers.iter().all(|b| lane.carries(b)));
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
fn before_review(path: &Path, lane: &Lane, item: &str, tie: &Tie) -> Result<bool> {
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
    tie: &Tie,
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
    if shared(touched, PathSet::included(&change.files), in_scope).is_empty() {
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

struct CheckoutBinding {
    common: Option<PathBuf>,
    repo: Option<String>,
    fleet_repo: Option<String>,
}

fn fleet_dir<'a>(path: &'a Path, settings: Option<&'a Settings>) -> &'a Path {
    settings.map_or_else(
        || path.parent().unwrap_or(Path::new("/")),
        |settings| settings.roots.project.as_path(),
    )
}

fn fleet_checkout(
    path: &Path,
    settings: Option<&Settings>,
    reads: &AdmissionReads,
    pass: Option<&HeartbeatReads>,
) -> Result<Rc<Option<Repository>>> {
    // A fleet can keep its state outside Git and admit a connected checkout.
    let dir = fleet_dir(path, settings);
    observe(
        pass.map(|p| &p.checkouts),
        || dir.to_owned(),
        || (reads.checkout)(&reads.clis, dir),
    )
    .map_err(|detail| unjudged("overseer-root", dir, pass.map(|_| detail.as_str())))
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
) -> Result<CheckoutBinding> {
    let fleet_dir = fleet_dir(path, settings);
    let read_checkout = |dir: &Path| {
        observe(
            a.heartbeat.map(|pass| &pass.checkouts),
            || dir.to_owned(),
            || (reads.checkout)(&reads.clis, dir),
        )
    };
    let fleet = fleet_checkout(path, settings, reads, a.heartbeat)?;
    let mut result = CheckoutBinding {
        common: None,
        repo: a.repo.map(str::to_owned),
        fleet_repo: fleet.as_ref().as_ref().and_then(|repo| repo.slug.clone()),
    };
    let binding = match fleet.as_ref() {
        None => Binding::Own,
        Some(fleet) => {
            let launch = read_checkout(checkout).map_err(|detail| {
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
            result.common = Some(launch.root.clone());
            if a.repo.is_none() && matches!(a.launch, Launch::Native(_)) {
                result.repo.clone_from(&launch.slug);
            }
            if let (Some(asked), Some(actual)) = (a.repo, &launch.slug)
                && (!same_slug && launch.root != fleet.root
                    || matches!(a.launch, Launch::Native(_)))
                && !asked.eq_ignore_ascii_case(actual)
            {
                return Err(item_foreign(asked));
            }
            if launch.root == fleet.root || same_slug {
                Binding::Own
            } else {
                let connected = &settings
                    .ok_or_else(|| unjudged("setting", fleet_dir, None))?
                    .reads
                    .connected_repos;
                match &launch.slug {
                    Some(slug) if connected.contains(&slug.to_ascii_lowercase()) => {
                        result.repo = Some(slug.clone());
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
                || checkout.to_owned(),
                || {
                    crate::repo::of(&reads.clis.resolver, checkout)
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
                return Ok(result);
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
    Ok(result)
}

/// The binding alone (the module's binding paragraph): a first launch's,
/// inside the judgement, and a relaunch's, whose touched set and Ancestor
/// gate were judged when it was first admitted but whose checkout, tracker
/// and repository the request may change. Answers the checkout's common
/// git folder as [`bind`] read it.
fn bound(path: &Path, a: &Admission, checkout: &Path, host: &Host) -> Result<CheckoutBinding> {
    let reads = host
        .admission
        .as_ref()
        .ok_or_else(|| unjudged("admission-reads-unavailable", checkout, None))?;
    bind(path, a, checkout, reads, host.accounts)
}

/// A relaunch's holders (the module's binding paragraph): the record's
/// touched set and scope, kept from its admission, met against the lanes
/// that hold paths now, as a running lane's added path is, never joined. A
/// stopped or parked record yields while it stands, so another lane can be
/// admitted a path it holds; its relaunch must not take that path back.
/// `tracker` and `repo` are the relaunch's effective ones, the request's
/// else the record's. A record no judgement wrote, a surface lane's, holds
/// no set: its item's Location paths are its set, read as a first launch
/// reads them, and refused where the item names no Location path, since
/// a surface lane's item can keep its paths outside its description. A
/// record naming no tracker is judged on no item, as a first launch naming
/// none is.
#[allow(
    clippy::too_many_arguments,
    reason = "the relaunch's one holder judgement: the fleet as the transition read it, the record and its effective tracker and repository, and the host"
)]
fn relaunch_held(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    record: &Lane,
    tracker: Option<&str>,
    binding: CheckoutBinding,
    heartbeat: Option<&HeartbeatReads>,
    env: &Env,
    host: &Host,
) -> Result<Judged> {
    let repo = binding.repo.as_deref();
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
            if tracker == "linear" && !record.read_only {
                owner_ask_blockers(host.accounts, &record.item, &observed.item, &[], heartbeat)?;
            }
            Some(observed)
        }
        _ => None,
    };
    let read;
    let paths = match (record.touched_paths(), item.as_ref()) {
        (Some(_), _) => PathSet::from(record),
        (None, Some(item)) if !record.read_only => {
            read = legacy_paths(record, &item.item.body)
                .map_err(|cause| unreadable("location", cause))?;
            PathSet::included(&read)
        }
        (None, _) => PathSet::included(&[]),
    };
    let a = Admission {
        item: &record.item,
        tracker: None,
        repo: None,
        brief_file: None,
        repo_dir: None,
        scope_range: None,
        in_scope: record.in_scope.as_deref().unwrap_or_default(),
        paths: paths.include,
        launch: Launch::Relaunch(paths.exclude),
        read_only: record.read_only,
        heartbeat,
    };
    judge_bound(path, lanes, intents, &a, binding, env, host)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the checked standing claim meets the same fleet and readers as a contender"
)]
fn judge_claim(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    lane: &Lane,
    claim: &Claim,
    paths: PathSet<'_>,
    env: &Env,
    host: &Host,
) -> Result<Judged> {
    let candidate = Admission {
        item: &lane.item,
        tracker: None,
        repo: claim.repo,
        brief_file: None,
        repo_dir: None,
        scope_range: None,
        in_scope: &claim.scope,
        paths: paths.include,
        launch: Launch::Relaunch(paths.exclude),
        read_only: lane.read_only,
        heartbeat: None,
    };
    judge(path, lanes, intents, &candidate, env, host)
}

pub(super) fn retained_files(
    path: &Path,
    lane: &Lane,
    intents: &[Intent],
    env: &Env,
    host: &Host,
) -> Result<Option<CloseFiles>> {
    let claim = standing_claim(path, lane, intents, None, env, host)?;
    if !matches!(claim.holding, Holding::Retained) {
        return Ok(None);
    }
    claim.paths(|cause| Error::TouchedUnreadable {
        item: lane.item.clone(),
        read: "touched",
        cause,
    })?;
    Ok(Some(claim.snapshot(true)))
}

/// A checked close keeps the same writer obligation through forward and
/// replay paths. Older intents have only the lane's persisted claim.
pub(crate) fn writer_claim(lane: &Lane, files: Option<&CloseFiles>) -> bool {
    if lane.read_only {
        return false;
    }
    if lane.extra.contains_key(state::FILE_HANDOFF) {
        return true;
    }
    match files.map(|snapshot| &snapshot.files) {
        Some(CheckedFiles::Paths { include, .. }) => !include.is_empty(),
        Some(CheckedFiles::Unreadable { .. }) | None => lane
            .touched_paths()
            .map_or_else(|| lane.tracker.is_some(), |paths| !paths.is_empty()),
    }
}

/// Carry the files already protected. An old record can gain recovery
/// authority only after checking its complete set against the fleet.
pub(super) fn close_files(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    lane: &Lane,
    ground: &state::CloseGround,
    env: &Env,
    host: &Host,
) -> Result<Option<CloseFiles>> {
    if lane.read_only {
        return Ok(None);
    }
    let claim = standing_claim(path, lane, intents, None, env, host)?;
    if matches!(claim.holding, Holding::Yields) {
        return Ok(None);
    }
    let no_landing = matches!(ground, state::CloseGround::NoLanding { .. });
    let parking = matches!(ground, state::CloseGround::NoLanding { park: Some(_), .. })
        || lane.extra.contains_key(state::PARK_OWED);
    let retain = if !no_landing || parking {
        false
    } else {
        match claim.authority {
            Some(FileHold::Admitted | FileHold::Retained) => true,
            Some(FileHold::PassedReview) => false,
            None if lane.tracker.is_none() && lane.touched_paths().is_none() => false,
            None => {
                let recover = |cause| Error::TouchedUnreadable {
                    item: lane.item.clone(),
                    read: "location",
                    cause,
                };
                let recovery = matches!(ground, state::CloseGround::NoLanding { reason, .. }
                    if super::lane::RecoveryReason::read(reason).is_some() || reason == "native-close");
                match claim.paths(recover).and_then(|paths| {
                    judge_claim(path, lanes, intents, lane, &claim, paths, env, host)
                }) {
                    Ok(judged) => !judged.passed_review && !judged.touched.is_empty(),
                    Err(error) if recovery && !matches!(error, Error::LaunchOverlap { .. }) => {
                        return Err(error);
                    }
                    Err(_) => false,
                }
            }
        }
    };
    // Old open intents did not snapshot their checked paths.
    Ok(Some(claim.snapshot(retain)))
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
    let binding = match a.checkout() {
        Some(checkout) => bound(path, a, checkout, host)?,
        None => CheckoutBinding {
            common: None,
            repo: a.repo.map(str::to_owned),
            fleet_repo: match &host.admission {
                Some(reads) => fleet_checkout(path, host.accounts, reads, a.heartbeat)?
                    .as_ref()
                    .as_ref()
                    .and_then(|repo| repo.slug.clone()),
                None => None,
            },
        },
    };
    judge_bound(path, lanes, intents, a, binding, env, host)
}

fn judge_bound(
    path: &Path,
    lanes: &[Lane],
    intents: &[Intent],
    a: &Admission,
    binding: CheckoutBinding,
    env: &Env,
    host: &Host,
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
    let a = &Admission {
        repo: binding.repo.as_deref(),
        ..*a
    };
    let own = binding.fleet_repo.as_deref();
    let mut body = None;
    let mut blocked = None;
    if let Some(tracker) = a.tracker {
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
                Err(Error::LaunchBlocked { item, blockers })
                    if matches!(a.launch, Launch::First(_)) =>
                {
                    match carrier(lanes, &blockers, a.repo, own) {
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
        if tracker == "linear"
            && a.heartbeat.is_some()
            && !a.read_only
            && !description.lines().any(is_location_line)
        {
            let location = read_triage_location(&reads.clis, a.item)
                .map_err(|cause| unreadable("triage-location", cause))?
                .ok_or_else(|| unreadable("location", "location-unnamed".to_owned()))?;
            description.push('\n');
            description.push_str(&location);
        }
        location_paths(&description).map_err(|c| unreadable("location", c.into()))?;
        body = Some(description);
    }
    let brief = a
        .brief_file
        .map(|brief| std::fs::read_to_string(brief).map_err(|e| unreadable("brief", e.to_string())))
        .transpose()?;
    let mut range_paths = Vec::new();
    if let Some(range) = a.scope_range {
        let reads = reads("classification")?;
        let dir = a
            .repo_dir
            .ok_or_else(|| unreadable("classification", "repo-dir-unnamed".to_owned()))?;
        range_paths = (reads.range_paths)(&reads.clis, dir, range)
            .map_err(|c| unreadable("classification", c))?;
    }
    let classified = touched(
        a.checkout(),
        body.as_deref(),
        brief.as_deref(),
        &range_paths,
        a.paths,
    )
    .map_err(|c| unreadable("location", c.into()))?;
    let touched = if a.read_only {
        Vec::new()
    } else {
        classified.clone()
    };
    let candidate = match a.launch {
        Launch::Relaunch(exclude) => PathSet {
            include: &touched,
            exclude,
        },
        Launch::First(_) | Launch::Native(_) | Launch::Added => PathSet::included(&touched),
    };
    let in_scope: Vec<String> = a
        .in_scope
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut join = None;
    if let Some((index, blockers)) = blocked {
        let holder = &lanes[index];
        let tied = Join {
            holder: index,
            tie: Tie::Blockers(blockers),
            location: None,
        };
        let claim = standing_claim(path, holder, intents, a.heartbeat, env, host)?;
        let joins = matches!(claim.holding, Holding::Live)
            && before_review(path, holder, a.item, &tied.tie)?;
        if !joins {
            return Err(tied.refusal(a.item, &holder.item));
        }
        join = Some(tied);
    }
    let holder_unreadable =
        |holder: &str, read: &'static str, cause: String| Error::HolderUnreadable {
            item: a.item.to_owned(),
            holder: holder.to_owned(),
            read,
            cause,
        };
    let mut passed_review = false;
    for (index, lane) in lanes.iter().enumerate().filter(|_| !touched.is_empty()) {
        if lane.item == a.item || lane.read_only || lane.status == LaneStatus::Done {
            continue;
        }
        if let Some(previous) = previous_files(path, lane, intents)?
            && same_repo(previous.repo.as_deref(), a.repo, own)
            && !same_repo(previous.repo.as_deref(), lane.repo.as_deref(), own)
            && let Some(CloseFiles {
                files: CheckedFiles::Paths { include, exclude },
                append_only,
                ..
            }) = previous.claim
            && let Some(file) = shared(
                candidate,
                PathSet {
                    include: &include,
                    exclude: &exclude,
                },
                &in_scope,
            )
            .into_iter()
            .find(|file| !append_only.iter().any(|path| covers(path, file)))
        {
            return Err(Error::LaunchOverlap {
                item: a.item.to_owned(),
                file,
                holder: lane.item.clone(),
            });
        }
        if !holds(lane, a.repo, own) {
            continue;
        }
        // A holder that yields holds nothing, so its set is never read: an
        // item that cannot be read refuses only beside a lane holding paths.
        let claim = standing_claim(path, lane, intents, a.heartbeat, env, host)?;
        if matches!(claim.holding, Holding::Yields) {
            continue;
        }
        let held = claim.paths(|cause| holder_unreadable(&lane.item, "touched", cause))?;
        let paths = shared(candidate, held, &in_scope);
        if let Some(join) = join.as_mut().filter(|join| join.holder == index)
            && let Ok(Cow::Owned(location)) = &claim.paths
        {
            join.location = Some(location.clone());
        }
        let Some(file) = paths.iter().find(|file| {
            !claim
                .append_exceptions()
                .iter()
                .any(|scope| covers(scope, file))
        }) else {
            continue;
        };
        if let Holding::Unknown(cause) = &claim.holding {
            return Err(holder_unreadable(&lane.item, "identity", cause.clone()));
        }
        if matches!(claim.holding, Holding::Closing | Holding::Retained) {
            return Err(Error::LaunchOverlap {
                item: a.item.to_owned(),
                file: file.clone(),
                holder: lane.item.clone(),
            });
        }
        // A first launch joins one live holder before its review, and under
        // direct delivery passes one in its review, the publication taking
        // the order; a relaunch, which never joins, passes one in its review
        // there too, where its review reads here; the paths a running lane
        // adds never merge two lanes.
        let first = matches!(a.launch, Launch::First(_));
        let tie = Tie::File(file.clone());
        if first && let Some(route) = unreachable(lane) {
            branch_judged(lane, route, &tie, candidate, &in_scope, a, host)?;
        }
        let joinable = first && join.as_ref().is_none_or(|j: &Join| j.holder == index);
        let direct = match a.launch {
            Launch::First(_) => direct(host)?,
            Launch::Relaunch(_) | Launch::Native(_) => unreachable(lane).is_none() && direct(host)?,
            Launch::Added => false,
        };
        let before = if joinable || direct {
            Some(before_review(path, lane, a.item, &tie)?)
        } else {
            None
        };
        match before {
            Some(true) if joinable => {
                join.get_or_insert(Join {
                    holder: index,
                    tie,
                    location: match claim.paths {
                        Ok(Cow::Owned(location)) => Some(location),
                        _ => None,
                    },
                });
            }
            Some(false) if direct => passed_review = true,
            _ => {
                return Err(Error::LaunchOverlap {
                    item: a.item.to_owned(),
                    file: file.clone(),
                    holder: lane.item.clone(),
                });
            }
        }
    }
    let check_unowned = a.checkout().is_some() && !touched.is_empty();
    if (join.is_some() || check_unowned) && (a.repo.is_some() || a.repo_dir.is_some()) {
        let reads = host
            .admission
            .as_ref()
            .ok_or_else(|| Error::HoldersUnreadable {
                item: a.item.to_owned(),
                repo: a
                    .repo
                    .map(str::to_owned)
                    .or_else(|| a.repo_dir.map(|dir| dir.display().to_string()))
                    .unwrap_or_default(),
                read: "pulls",
                cause: "admission-reads-unavailable".to_owned(),
            })?;
        let read = match (a.heartbeat, a.repo) {
            (Some(pass), Some(repo)) => pass.open_pulls(&reads.clis, repo).map(Some),
            _ => (reads.pulls)(&reads.clis, a.repo, a.repo_dir).map(|pulls| pulls.map(Rc::new)),
        };
        let read = read.map_err(|failure| Error::HoldersUnreadable {
            item: a.item.to_owned(),
            repo: failure.repo,
            read: failure.read,
            cause: failure.cause,
        })?;
        if let Some(read) = read {
            let OpenPulls { repo, pulls } = read.as_ref();
            // A holder that owns an open pull request is in its review.
            if let Some(join) = &join {
                let holder = &lanes[join.holder];
                let branch = holder_branch(path, &holder.item)?;
                if pulls
                    .iter()
                    .any(|pull| names_pull(holder, branch.as_deref(), pull, repo))
                {
                    return Err(join.refusal(a.item, &holder.item));
                }
            }
            if check_unowned && !pulls.is_empty() {
                let own_branch = holder_branch(path, a.item)?;
                let issue_number = if a.tracker == Some("github") {
                    super::accept::issue_number(a.item)
                } else {
                    None
                };
                let closes = issue_number.map_or_else(|| a.item.to_owned(), |n| format!("#{n}"));
                let named = lanes
                    .iter()
                    .filter(|lane| {
                        lane.status != LaneStatus::Done
                            && same_repo(lane.repo.as_deref(), a.repo, own)
                    })
                    .map(|lane| Ok((lane, holder_branch(path, &lane.item)?)))
                    .collect::<Result<Vec<_>>>()?;
                for pull in pulls {
                    if own_branch.as_deref() == Some(pull.branch.as_str())
                        || pull.branch.eq_ignore_ascii_case(a.item)
                        || issue_number == Some(pull.number)
                        || crate::watch::github::body_closes(&pull.body, &closes)
                        || named
                            .iter()
                            .any(|(lane, branch)| names_pull(lane, branch.as_deref(), pull, repo))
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
                    if let Some(file) = shared(candidate, PathSet::included(&files), &in_scope)
                        .into_iter()
                        .next()
                    {
                        return Err(Error::LaunchOverlap {
                            item: a.item.to_owned(),
                            file,
                            holder: format!("#{}", pull.number),
                        });
                    }
                }
            }
        }
    }
    if let (Some(join), Some(checkout)) = (&join, a.checkout()) {
        join_checkout(path, a.item, checkout, &lanes[join.holder], intents)?;
    }
    if let Some(join) = &mut join {
        let holder = &lanes[join.holder];
        if holder.touched_paths().is_none() {
            let location = match join.location.take() {
                Some(location) => location,
                None => effective_paths(holder, a.heartbeat, host)
                    .map_err(|cause| holder_unreadable(&holder.item, "touched", cause))?
                    .into_owned(),
            };
            let widened = union(&location, &touched);
            let widened_scope = widened_scope(
                PathSet::included(&location),
                holder.in_scope.as_deref().unwrap_or_default(),
                &touched,
                &in_scope,
            );
            judge(
                path,
                lanes,
                intents,
                &Admission {
                    item: &holder.item,
                    tracker: None,
                    repo: holder.repo.as_deref(),
                    brief_file: None,
                    repo_dir: None,
                    scope_range: None,
                    in_scope: &widened_scope,
                    paths: &widened,
                    launch: Launch::Added,
                    read_only: false,
                    heartbeat: a.heartbeat,
                },
                env,
                host,
            )?;
            join.location = Some(location);
        }
    }
    Ok(Judged {
        excluded: match a.launch {
            Launch::Relaunch(excluded) if !excluded.is_empty() => Some(excluded.to_vec()),
            _ => None,
        },
        repo: binding.repo,
        touched,
        classified,
        in_scope,
        join,
        checkout_common: binding.common,
        passed_review,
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
        // prove a harness whose launcher never confines it here.
        None if holder.status != LaneStatus::Preparing => holder
            .harness
            .as_deref()
            .and_then(|name| Harness::named(name).ok())
            .map(|harness| confine::answer(confine::Host::this(), harness))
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
fn names_pull(lane: &Lane, branch: Option<&str>, pull: &OpenPull, repo: &str) -> bool {
    let numbered = ["pending_pr", "parked"]
        .iter()
        .filter_map(|key| lane.extra.get(*key))
        .any(|record| {
            let here = record
                .get("repo")
                .and_then(Value::as_str)
                .is_none_or(|r| r.eq_ignore_ascii_case(repo));
            here && record.get("pr").and_then(Value::as_u64) == Some(pull.number)
        });
    numbered || branch == Some(pull.branch.as_str()) || pull.branch.eq_ignore_ascii_case(&lane.item)
}

/// `a` and `b` as one sorted set.
fn union(a: &[String], b: &[String]) -> Vec<String> {
    a.iter()
        .chain(b)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// An append exception survives a fold only where both applicable claims
/// allow it. A broad exception cannot cover an earlier ordinary edit.
fn widened_scope(
    standing: PathSet<'_>,
    old_scope: &[String],
    added: &[String],
    new_scope: &[String],
) -> Vec<String> {
    let allows = |scope: &str, paths: PathSet<'_>, exceptions: &[String]| {
        paths
            .include
            .iter()
            .filter(|path| meets(path, scope))
            .all(|path| {
                let overlap = if path.len() > scope.len() {
                    path.as_str()
                } else {
                    scope
                };
                paths.excludes(path, overlap)
                    || exceptions
                        .iter()
                        .any(|exception| covers(exception, overlap))
            })
    };
    let added = PathSet::included(added);
    old_scope
        .iter()
        .filter(|scope| allows(scope, added, new_scope))
        .chain(
            new_scope
                .iter()
                .filter(|scope| allows(scope, standing, old_scope)),
        )
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Write a launch's judgement onto the lane record at `index`: the set it
/// opens with replaces whatever an earlier opening left,
/// [`state::UNBOUNDED`] included.
pub(super) fn record(
    path: &Path,
    doc: &mut Document,
    index: usize,
    judged: &Judged,
    preserve_unbounded: bool,
) -> Result<()> {
    let lane = lane_doc_mut(path, doc, index)?;
    set_paths(lane, &judged.touched, judged.excluded.as_deref())?;
    record::set(
        lane,
        "repo",
        judged.repo.as_deref().map_or(Value::Null, Value::from),
    );
    record::set(lane, "in_scope", serde_json::to_value(&judged.in_scope)?);
    let hold = if judged.passed_review {
        FileHold::PassedReview
    } else {
        FileHold::Admitted
    };
    if judged.touched.is_empty() {
        record::delete(lane, state::FILE_HOLD);
    } else {
        record::set(lane, state::FILE_HOLD, serde_json::to_value(hold)?);
    }
    if preserve_unbounded {
        record::set(lane, state::UNBOUNDED, true);
    } else {
        record::delete(lane, state::UNBOUNDED);
    }
    Ok(())
}

/// A lane whose record renders no admitted line runs unbounded. An
/// addition preserves that fact since the added paths alone would bound
/// its own item's work by paths no judge read for it.
fn update_paths(
    path: &Path,
    doc: &mut Document,
    index: usize,
    standing: &Lane,
    touched: &[String],
    excluded: Option<&[String]>,
    in_scope: &[String],
) -> Result<()> {
    let lane = lane_doc_mut(path, doc, index)?;
    set_paths(lane, touched, excluded)?;
    record::set(lane, "in_scope", serde_json::to_value(in_scope)?);
    if standing.admitted_paths().is_none() {
        record::set(lane, state::UNBOUNDED, true);
    }
    Ok(())
}

fn set_paths(lane: &mut Document, touched: &[String], excluded: Option<&[String]>) -> Result<()> {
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
    Ok(())
}

pub(super) fn retain_files(
    path: &Path,
    row: &mut Document,
    lane: &Lane,
    files: &CheckedFiles,
) -> Result<()> {
    let CheckedFiles::Paths { include, exclude } = files else {
        return Err(Error::TouchedUnreadable {
            item: lane.item.clone(),
            read: "location",
            cause: format!("retained-files-unreadable path={}", path.display()),
        });
    };
    set_paths(row, include, (!exclude.is_empty()).then_some(exclude))?;
    if lane.admitted_paths().is_none() && lane.touched_paths().is_none() {
        record::set(row, state::UNBOUNDED, true);
    }
    record::set(
        row,
        state::FILE_HOLD,
        serde_json::to_value(FileHold::Retained)?,
    );
    Ok(())
}

/// Restore released paths only after the added paths have met the holders.
fn widened(
    standing: &Lane,
    added: &[String],
    location: &[String],
) -> (Vec<String>, Option<Vec<String>>) {
    let set = PathSet::from(standing);
    let include = union(standing.touched_paths().unwrap_or(location), added);
    let exclude = standing.touched_excluded().map(|_| {
        set.exclusions()
            .filter(|file| !added.iter().any(|entry| covers(entry, file)))
            .map(str::to_owned)
            .collect()
    });
    (include, exclude)
}

/// The widened paths that a join may record at the holder's current tier.
pub(super) struct CheckedJoin<'a> {
    index: usize,
    holder: &'a Lane,
    touched: Vec<String>,
    excluded: Option<Vec<String>>,
    in_scope: Vec<String>,
}

pub(super) enum LaunchJudgement<'a> {
    First(Judged),
    Relaunch(Judged),
    Join(CheckedJoin<'a>),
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
        let checkout = a.checkout().expect("a launch has a checkout");
        let a = Admission { tracker, ..*a };
        let mut binding = bound(path, &a, checkout, host)?;
        if binding.repo.is_none()
            && same_repo(record.repo.as_deref(), None, binding.fleet_repo.as_deref())
        {
            binding.repo.clone_from(&record.repo);
        }
        let recovery_precedence = record.file_hold(path)? == Some(FileHold::Retained)
            && same_repo(
                record.repo.as_deref(),
                binding.repo.as_deref(),
                binding.fleet_repo.as_deref(),
            );
        let mut judged = relaunch_held(
            path,
            lanes,
            intents,
            record,
            tracker,
            binding,
            a.heartbeat,
            env,
            host,
        )?;
        if recovery_precedence {
            judged.passed_review = false;
        }
        return Ok(LaunchJudgement::Relaunch(judged));
    }
    let judged = judge(path, lanes, intents, a, env, host)?;
    match &judged.join {
        Some(join) => {
            check_join(a, &judged, join, &lanes[join.holder], host).map(LaunchJudgement::Join)
        }
        None => Ok(LaunchJudgement::First(judged)),
    }
}

/// Judge the widened set at the holder's recorded tier before either
/// caller can admit the join.
fn check_join<'a>(
    a: &Admission,
    judged: &Judged,
    join: &Join,
    holder: &'a Lane,
    host: &Host,
) -> Result<CheckedJoin<'a>> {
    if judged.passed_review {
        return Err(join.refusal(a.item, &holder.item));
    }
    let location = join.location.as_deref().unwrap_or_default();
    let old = PathSet {
        include: holder.touched_paths().unwrap_or(location),
        exclude: holder.touched_excluded().unwrap_or_default(),
    };
    let (touched, excluded) = widened(
        holder,
        &judged.touched,
        join.location.as_deref().unwrap_or_default(),
    );
    if let Some(tier) = holder.extra.get("tier").and_then(Value::as_str) {
        let dir = a.checkout().unwrap_or(Path::new(""));
        if let Some(needs) = wider_cycle(a.item, tier, &touched, dir, host)? {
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
    let in_scope = widened_scope(
        old,
        holder.in_scope.as_deref().unwrap_or_default(),
        &judged.touched,
        &judged.in_scope,
    );
    Ok(CheckedJoin {
        index: join.holder,
        holder,
        touched,
        excluded,
        in_scope,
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
    } = checked;
    let mut carried = holder.carried.clone();
    if !carried.iter().any(|c| c.item == a.item) {
        carried.push(Carried {
            item: a.item.to_owned(),
            tracker: a.tracker.map(str::to_owned),
            repo: a.repo.map(str::to_owned),
            at: env.iso(),
        });
    }
    update_paths(
        path,
        doc,
        index,
        holder,
        &touched,
        excluded.as_deref(),
        &in_scope,
    )?;
    let lane = lane_doc_mut(path, doc, index)?;
    record::set(lane, "carried", serde_json::to_value(&carried)?);
    let widened = lane_at(path, doc, index)?;
    tell(path, a, &widened, env, host)?;
    Ok(widened)
}

/// The candidate's brief written to the holder's own inbox through the
/// mailbox program its turn end reads, `lane-mail send --directive` on the
/// holder's recorded root, under the delivery `join-<item>@<launched_at>`.
/// The key lives as long as the record that carries the candidate: a
/// relaunch keeps the record's `launched_at` and its `carried`, so a
/// repeated join lands once, while the mailbox at the root outlives a record
/// retention drops, and a fresh record's join is a new delivery. The
/// directive opens with `joined item=<item> holder=<holder>`,
/// then the holder's widened `Admitted paths:` line where it renders one,
/// which replaces the set its next dev round is delegated, so that round
/// asks for none of the paths the join already admitted.
/// A send that does not answer delivered refuses `join-unsent` with its
/// cause, and the launch lock's transition then writes nothing.
#[allow(
    clippy::disallowed_methods,
    reason = "the join's directive file, created exclusively under the fleet's state directory for the mailbox program to read and removed after its send"
)]
fn tell(path: &Path, a: &Admission, holder: &Lane, env: &Env, host: &Host) -> Result<()> {
    use std::io::Write;
    let unsent = |cause: String| {
        Error::from(agent_runtime::Error::refused(
            "join-unsent",
            &[
                ("item", a.item),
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
    let brief = match a.brief_file {
        Some(file) => std::fs::read_to_string(file)
            .map_err(|e| unsent(format!("brief-unreadable:{:?}", e.kind())))?,
        None => String::new(),
    };
    let dir = path.parent().unwrap_or(Path::new("")).join("join");
    std::fs::create_dir_all(&dir).map_err(|e| unsent(format!("dir:{:?}", e.kind())))?;
    let file = dir.join(format!("{}.{}.directive", a.item, env.round_id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .and_then(|mut f| {
            writeln!(f, "joined item={} holder={}", a.item, holder.item)?;
            if let Some(line) = holder.admitted_line() {
                writeln!(f, "{line}")?;
            }
            writeln!(f, "\n{brief}")
        })
        .map_err(|e| unsent(format!("write:{:?}", e.kind())))?;
    // The launch writes `launched_at` on every record it creates, so only a
    // hand-written row lacks one, and its key names the item alone.
    let delivery = match &holder.launched_at {
        Some(at) => format!("join-{}@{at}", a.item),
        None => format!("join-{}", a.item),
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

/// Release names directly from the stored set. Its remaining positives
/// retain their coverage, including files that do not exist yet.
fn narrow(
    path: &Path,
    doc: &mut Document,
    standing: Option<(usize, &Lane)>,
    request: &AdmitPaths,
    removed: &[String],
) -> Result<PathsAdmitted> {
    let refused = |cause: &str| {
        Error::from(agent_runtime::Error::refused(
            "admit-narrow",
            &[("item", &request.item), ("cause", cause)],
        ))
    };
    if !request.paths.is_empty()
        || request.tracker.is_some()
        || request.brief_file.is_some()
        || request.repo_dir.is_some()
        || request.scope_range.is_some()
        || !request.in_scope.is_empty()
    {
        return Err(refused("mixed-request"));
    }
    if removed.is_empty() {
        return Err(refused("paths-empty"));
    }
    for name in removed {
        if name.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(Error::from(agent_runtime::Error::refused(
                "admit-narrow",
                &[
                    ("item", &request.item),
                    ("cause", "path-not-normalized"),
                    ("file", name),
                ],
            )));
        }
    }
    let (index, lane) = standing.ok_or_else(|| refused("lane-missing"))?;
    if lane.status != LaneStatus::Running {
        return Err(refused("lane-not-running"));
    }
    // Micro work and cloud sessions edit directly, and surface records
    // outside tmux do not launch with the delegated path bound.
    let cycle = lane
        .extra
        .get("tier")
        .and_then(Value::as_str)
        .and_then(super::tier::Cycle::parse);
    if lane.session_channel()
        || lane.surface.as_deref() != Some("tmux")
        || !matches!(
            cycle,
            Some(super::tier::Cycle::Small | super::tier::Cycle::Standard)
        )
    {
        return Err(refused("lane-workflow-unsupported"));
    }
    let include = lane
        .admitted_paths()
        .ok_or_else(|| refused("lane-unbounded"))?;
    let set = PathSet::from(lane);
    // A carried item names its identity but owns no individual path
    // records. An effective release could take a path it still needs.
    if !lane.carried.is_empty()
        && include.iter().any(|entry| {
            removed
                .iter()
                .any(|name| shared_name(entry, name).is_some_and(|name| !set.excludes(entry, name)))
        })
    {
        return Err(Error::from(agent_runtime::Error::refused(
            "admit-narrow-joined-paths",
            &[("item", &request.item)],
        )));
    }
    let include = include
        .iter()
        .filter(|entry| !removed.iter().any(|name| covers(name, entry)))
        .cloned()
        .collect::<Vec<_>>();
    let exclude = set
        .exclusions()
        .chain(removed.iter().map(String::as_str))
        .filter(|file| include.iter().any(|entry| covers(entry, file)))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let lane_doc = lane_doc_mut(path, doc, index)?;
    set_paths(lane_doc, &include, Some(&exclude))?;
    recorded_paths(path, doc, index)
}

fn recorded_paths(path: &Path, doc: &Document, index: usize) -> Result<PathsAdmitted> {
    let lane = lane_at(path, doc, index)?;
    Ok(PathsAdmitted {
        touched: lane.touched_paths().unwrap_or_default().to_vec(),
        admitted_paths: lane.narrowed_paths(),
        in_scope: lane.in_scope.clone().unwrap_or_default(),
        lane: Some(Box::new(lane)),
        recorded: true,
    })
}

/// The `admit-paths` transition runs under the launch lock. A narrowing
/// releases paths. An addition judges the request's sources and paths
/// against the current holders before widening the record.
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
            (Some(asked), lane_repo) => {
                let fleet = match (&host.admission, lane_repo) {
                    (Some(reads), None) => Some(fleet_checkout(path, host.accounts, reads, None)?),
                    _ => None,
                };
                let own = fleet
                    .as_deref()
                    .and_then(Option::as_ref)
                    .and_then(|repo| repo.slug.as_deref());
                if !same_repo(Some(asked), lane_repo, own) {
                    return Err(Error::from(agent_runtime::Error::refused(
                        "lane-repo-conflict",
                        &[
                            ("item", &r.item),
                            ("repo", asked),
                            ("lane_repo", lane_repo.unwrap_or("none")),
                        ],
                    )));
                }
                lane_repo
            }
        },
    };
    let intents = intents(path, doc)?;
    if let Some(standing) = position.map(|i| &lanes[i])
        && closing(standing, &intents)
    {
        return Err(Error::from(agent_runtime::Error::refused(
            "lane-close-open",
            &[("item", &r.item)],
        )));
    }
    if let Some(removed) = &r.remove_paths {
        return narrow(path, doc, position.map(|i| (i, &lanes[i])), r, removed);
    }
    let judged = judge(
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
            in_scope: &r.in_scope,
            paths: &r.paths,
            launch: Launch::Added,
            read_only: position.is_some_and(|i| lanes[i].read_only),
            heartbeat: None,
        },
        env,
        host,
    )?;
    let Some(index) = position else {
        return Ok(PathsAdmitted {
            lane: None,
            touched: judged.touched,
            admitted_paths: None,
            in_scope: judged.in_scope,
            recorded: false,
        });
    };
    let standing = &lanes[index];
    let added = folders(
        standing.mail_root.as_deref().map(Path::new),
        &judged.touched,
    );
    let location: Cow<'_, [String]> =
        if standing.touched_paths().is_none() && standing.tracker.is_some() {
            effective_paths(standing, None, host).map_err(|cause| Error::TouchedUnreadable {
                item: r.item.clone(),
                read: "location",
                cause,
            })?
        } else {
            Cow::Borrowed(&[])
        };
    let in_scope = widened_scope(
        PathSet {
            include: standing.touched_paths().unwrap_or(&location),
            exclude: standing.touched_excluded().unwrap_or_default(),
        },
        standing.in_scope.as_deref().unwrap_or_default(),
        &added,
        &judged.in_scope,
    );
    let (touched, excluded) = widened(standing, &added, &location);
    if !location.is_empty() {
        judge(
            path,
            &lanes,
            &intents,
            &Admission {
                item: &r.item,
                tracker: None,
                repo,
                brief_file: None,
                repo_dir: None,
                scope_range: None,
                in_scope: &in_scope,
                paths: &touched,
                launch: Launch::Added,
                read_only: standing.read_only,
                heartbeat: None,
            },
            env,
            host,
        )?;
    }
    update_paths(
        path,
        doc,
        index,
        standing,
        &touched,
        excluded.as_deref(),
        &in_scope,
    )?;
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

/// The Location line in the newest Triage contract that lane launch
/// would copy into its brief for a Linear item without one.
fn read_triage_location(
    clis: &Clis,
    item: &str,
) -> std::result::Result<Option<String>, ReadFailure> {
    #[derive(Deserialize)]
    struct Comment {
        body: String,
        created_at: String,
    }
    let stdout = read_stdout(
        "linear",
        &clis.tracker,
        "triage-location",
        &["comments", "list", item, "--format=safe"],
    )?;
    let comments: Vec<Comment> =
        serde_json::from_slice(&stdout).map_err(|e| format!("triage-location: {e}"))?;
    let mut newest = None;
    for comment in comments
        .into_iter()
        .filter(|comment| comment.body.lines().next() == Some("Triage contract:"))
    {
        let stamp = comment
            .created_at
            .parse::<jiff::Timestamp>()
            .map_err(|e| format!("triage-location: created_at: {e}"))?;
        if newest.as_ref().is_none_or(|(at, _)| stamp > *at) {
            newest = Some((stamp, comment.body));
        }
    }
    Ok(newest.and_then(|(_, body)| {
        body.lines()
            .find(|line| is_location_line(line))
            .map(str::to_owned)
    }))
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
    read_open_details(clis, &slug, listed.into_iter().map(|pull| pull.number)).map(Some)
}

fn read_open_details(
    clis: &Clis,
    slug: &str,
    numbers: impl IntoIterator<Item = u64>,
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
        let same_repo = match &pull.head.repo {
            Nullable::Present(head) => head.full_name.eq_ignore_ascii_case(&repo),
            Nullable::Absent | Nullable::Null => false,
        };
        match pull.state.as_str() {
            "open" if same_repo => {}
            "open" | "closed" => continue,
            other => return Err(failed(format!("#{number}: state {other:?}"))),
        }
        out.push(OpenPull {
            number,
            branch: pull.head.branch,
            body: pull.body,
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
    let compared: Comparison = gh
        .object(
            BRANCH_READ,
            &format!(
                "repos/{repo}/compare/{}...{}",
                base.default_branch, head.head
            ),
        )
        .map_err(|e| unread(branch, format!("compare-unread {e}")))?
        .ok_or_else(|| unread(branch, format!("head-unpushed head={}", head.head)))?;
    let files = compared
        .files
        .ok_or_else(|| unread(branch, "files-absent".to_owned()))?;
    if files.len() >= COMPARE_FILES_MAX {
        return Err(unread(
            branch,
            format!("files-capped files={}", files.len()),
        ));
    }
    Ok(BranchChange {
        files: both_sides(files),
        branch: head.branch,
        head: head.head,
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the rows write the brief and fleet fixtures they judge"
)]
#[cfg(test)]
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
            read_only: false,
            heartbeat: None,
        }
    }

    fn fleet_path() -> PathBuf {
        PathBuf::from("/nowhere/workflow-state-oversee.json")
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
        let rows: [(&str, std::result::Result<Vec<&str>, &str>); 12] = [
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
                Ok(vec!["Cargo.toml", "Cargo.lock"]),
            ),
            (
                "**Location**: `skills/a/SKILL.md` (Tests), `skills/b/x.md`, `src/c.rs`, \
                 with their `.agents/skills` renders.",
                Ok(vec![
                    "skills/a/SKILL.md",
                    "skills/b/x.md",
                    "src/c.rs",
                    ".agents/skills/a/SKILL.md",
                    ".agents/skills/b/x.md",
                ]),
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
                location_paths(body),
                expected.map(|v| v.into_iter().map(str::to_owned).collect()),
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
                "`scripts/smoke/rows/*.sh`, `src/**/t.rs`, `ui/a?/b`, `**/x.rs`, `*/y`",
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
                named_paths(text, PathSource::Location),
                expected,
                "{text:?}"
            );
        }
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
                    &scope
                ),
                expected,
                "{touched:?} {held:?}"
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
            CheckoutBinding {
                common: None,
                repo: None,
                fleet_repo: None,
            },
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

    #[cfg(unix)]
    #[test]
    fn legacy_native_location_survives_widening_and_both_joins() {
        use super::super::{Report, Request, apply_on, lane::RecordSurfaceLane};
        use std::os::unix::fs::PermissionsExt;

        for mode in ["paths", "file", "blocker"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let path = fleet_file(&root);
            let mut row = holder("KEN-H", "running", 11, None);
            row.surface = Some("gui".into());
            row.harness = Some("claude".into());
            row.mail_root = Some(root.display().to_string());
            row.launch = None;
            let mut doc = object(&path);
            doc["lanes"] = json!([row]);
            std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();

            let mail = root.join("lane-mail");
            std::fs::write(
                &mail,
                "#!/bin/sh\ntouch mailed\nprintf 'lane-mail: sent item=KEN-H id=joined monitor=none\\n'\n",
            )
            .unwrap();
            std::fs::set_permissions(&mail, std::fs::Permissions::from_mode(0o700)).unwrap();
            let settings = crate::settings::load(
                &agent_runtime::settings::Roots {
                    project: root.clone(),
                    common: root.clone(),
                },
                &[("LANE_MAIL_CLI".into(), mail.into_os_string())],
                &crate::settings::Flags {
                    state_dir: Some(root.clone()),
                    private_env: true,
                },
            )
            .unwrap();
            let mut candidate = body("`src/new.rs`").unwrap();
            if mode == "blocker" {
                candidate.blocked_by_launch = Some(vec!["KEN-H".into()]);
            }
            let planted = Planted {
                items: [
                    ("KEN-H".into(), body("`src/original.rs`, `src/legacy/`")),
                    ("KEN-C".into(), Ok(candidate)),
                ]
                .into(),
                readings: BTreeMap::new(),
                ranges: Vec::new(),
                reads: RefCell::new(Vec::new()),
            };
            let still_runs = planted.still_runs();
            let host = planted.host(&still_runs).judging(&settings);
            let nonce = std::cell::Cell::new(4000);
            let next = || {
                nonce.set(nonce.get() + 1);
                Env {
                    nonce: nonce.get(),
                    ..env()
                }
            };
            let op = |request: &Request| apply_on(&path, request, &next(), LOCK, &host);
            let extend = |item, file| {
                serde_json::from_value(json!({"op":"admit-paths","item":item,"paths":[file]}))
                    .unwrap()
            };
            let widen = serde_json::from_value(json!({"op":"admit-paths","item":"KEN-H",
                "paths":["src/added.rs", "src/new.rs"],
                "in_scope":["src/original.rs", "src/new.rs"]}))
            .unwrap();
            let mut launch = launch_fields("KEN-C");
            launch.mail_root = root.display().to_string();
            launch.tracker = Some("linear".into());
            launch.in_scope = vec!["src/original.rs".into(), "src/new.rs".into()];
            if mode == "file" {
                let brief = root.join("brief");
                std::fs::write(&brief, "Edit `src/legacy/deep.rs`.").unwrap();
                launch.brief_file = Some(brief);
            }
            let launch = Request::LaunchLane(Box::new(launch));

            let close = RecordSurfaceLane::Close {
                item: "KEN-H".into(),
                keep: true,
                park: false,
            };
            let reply =
                super::super::lane::record_surface_lane(&path, &mut doc, &close, &next(), &host)
                    .unwrap();
            std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
            assert_eq!(op(&widen).unwrap_err().key(), "lane-close-open");
            match mode {
                "blocker" => assert_eq!(op(&launch).unwrap_err().key(), "launch-blocked"),
                "file" => assert_eq!(op(&launch).unwrap_err().key(), "launch-overlap"),
                _ => {}
            }
            assert!(lane(&path, "KEN-H").carried.is_empty());
            assert!(!root.join("mailed").exists());

            let observation = root.join("observation");
            std::fs::write(
                &observation,
                json!({"intent_id":reply["intent"]["id"], "outcome":"failed",
                    "evidence":"operator observed the session still running"})
                .to_string(),
            )
            .unwrap();
            let merge = RecordSurfaceLane::Merge {
                item: "KEN-H".into(),
                file: observation.clone(),
            };
            super::super::lane::record_surface_lane(&path, &mut doc, &merge, &next(), &host)
                .unwrap();
            std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
            if mode == "paths" {
                op(&widen).unwrap();
            } else {
                assert!(matches!(op(&launch).unwrap().report, Report::Joined(_)));
                assert!(root.join("mailed").exists());
            }
            let row = lane(&path, "KEN-H");
            assert!(
                row.touched_paths()
                    .unwrap()
                    .contains(&"src/legacy/".to_owned())
            );
            assert!(row.admitted_line().is_none());

            let mut doc = object(&path);
            let checked =
                super::super::lane::record_surface_lane(&path, &mut doc, &close, &next(), &host)
                    .unwrap();
            std::fs::write(
                &observation,
                json!({"intent_id":checked["intent"]["id"], "outcome":"confirmed",
                    "evidence":"operator observed the session exit"})
                .to_string(),
            )
            .unwrap();
            super::super::lane::record_surface_lane(&path, &mut doc, &merge, &next(), &host)
                .unwrap();
            std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
            assert_eq!(
                lane(&path, "KEN-H").file_hold(&path).unwrap(),
                Some(FileHold::Retained)
            );
            assert!(op(&extend("KEN-Y", "src/new.rs")).is_ok());

            assert!(matches!(op(&extend("KEN-X", "src/original.rs")),
                Err(Error::LaunchOverlap { holder, file, .. })
                if holder == "KEN-H" && file == "src/original.rs"));
            assert_eq!(
                row.in_scope.as_deref(),
                Some(["src/new.rs".to_owned()].as_slice())
            );
        }
    }

    #[test]
    fn local_and_hosted_recovery_hold_until_terminal_close_or_park() {
        use super::super::Request;
        use agent_runtime::protocol::Outcome;

        for hosted in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = fleet_file(dir.path());
            let brief = dir.path().join("brief");
            std::fs::write(&brief, "Edit `src/keep.rs`.").unwrap();
            let mut request = launch_fields("KEN-H");
            request.brief_file = Some(brief);
            if hosted {
                request.host = Some("provider".into());
            }
            let launch = Request::LaunchLane(Box::new(request));
            let probe: Request = serde_json::from_value(json!({
                "op": "admit-paths", "item": "KEN-C", "paths": ["src/keep.rs"]
            }))
            .unwrap();
            let keep: Request = serde_json::from_value(json!({
                "op": "close-owned-resources", "item": "KEN-H",
                "no_landing": {"reason":"restart-recovery", "source":"fixture"}
            }))
            .unwrap();
            let widen: Request = serde_json::from_value(json!({
                "op": "admit-paths", "item": "KEN-H", "paths": ["src/other.rs"]
            }))
            .unwrap();
            let full = close("KEN-H");
            let settle = |id: &str, answer| run(&path, &outcome(id, answer)).unwrap();
            let held = || assert_eq!(run(&path, &probe).unwrap_err().key(), "launch-overlap");
            let free = || assert!(run(&path, &probe).is_ok());

            let first = intend(&path, &launch);
            held();
            settle(&first, Outcome::Failed);
            free();
            settle(&intend(&path, &launch), Outcome::Confirmed);
            let closing = intend(&path, &keep);
            settle(&closing, Outcome::Unconfirmed);
            held();
            assert_eq!(run(&path, &widen).unwrap_err().key(), "lane-close-open");
            settle(&closing, Outcome::Failed);
            held();
            settle(&intend(&path, &keep), Outcome::Confirmed);
            assert_eq!(lane(&path, "KEN-H").status, LaneStatus::Stopped);
            held();
            settle(&intend(&path, &launch), Outcome::Failed);
            held();

            if hosted {
                let park = |owed| {
                    serde_json::from_value(json!({
                        "op":"park-lane", "item":"KEN-H", "repo":"o/r",
                        "head":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "hold":true, "owed":owed
                    }))
                    .unwrap()
                };
                run(&path, &park(true)).unwrap();
                held();
                run(&path, &park(false)).unwrap();
            } else {
                let closing = intend(&path, &full);
                held();
                settle(&closing, Outcome::Failed);
                held();
                settle(&intend(&path, &full), Outcome::Confirmed);
            }
            free();
            settle(&intend(&path, &launch), Outcome::Failed);
            free();
        }
    }

    #[test]
    fn an_owed_legacy_park_keeps_its_snapshot_until_confirmed() {
        use super::super::{Request, apply_on};
        use agent_runtime::protocol::Outcome;

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut standing = holder("KEN-H", "running", 11, None);
        standing.host = Some("provider".into());
        standing.harness = Some("claude".into());
        standing.launch = None;
        let mut doc = object(&path);
        doc["lanes"] = json!([standing]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();

        let probe = serde_json::from_value(json!({"op":"admit-paths",
            "item":"KEN-C", "paths":["src/free.rs"]}))
        .unwrap();
        let close = serde_json::from_value(json!({"op":"close-owned-resources","item":"KEN-H",
            "no_landing":{"reason":"keep-sandbox","source":"fixture",
                "park":{"hold":true,"head":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}))
        .unwrap();
        let park = serde_json::from_value(json!({"op":"park-lane","item":"KEN-H",
            "repo":"o/r","hold":true,"head":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}))
        .unwrap();
        let nonce = std::cell::Cell::new(7000);
        for tracker_recovered in [false, true] {
            let items = if tracker_recovered {
                [("KEN-H".into(), body("`src/new.rs`"))].into()
            } else {
                BTreeMap::new()
            };
            let planted = Planted {
                items,
                readings: BTreeMap::new(),
                ranges: Vec::new(),
                reads: RefCell::new(Vec::new()),
            };
            let still_runs = planted.still_runs();
            let host = planted.host(&still_runs);
            let op = |request: &Request| {
                nonce.set(nonce.get() + 1);
                apply_on(
                    &path,
                    request,
                    &Env {
                        nonce: nonce.get(),
                        ..env()
                    },
                    LOCK,
                    &host,
                )
            };
            if !tracker_recovered {
                let id = intent_id(&op(&close).unwrap());
                op(&outcome(&id, Outcome::Confirmed)).unwrap();
            }
            assert_eq!(op(&probe).unwrap_err().key(), "holder-unreadable");
            let mut request = launch_fields("KEN-H");
            request.mail_root = dir.path().display().to_string();
            request.host = Some("provider".into());
            let launch = Request::LaunchLane(Box::new(request));
            assert_eq!(op(&launch).unwrap_err().key(), "park-owed");
            if tracker_recovered {
                op(&park).unwrap();
                assert!(op(&probe).is_ok());
                let id = intent_id(&op(&launch).unwrap());
                op(&outcome(&id, Outcome::Confirmed)).unwrap();
                assert!(op(&probe).is_ok());
            }
        }
    }

    #[test]
    fn a_shared_review_overlap_cannot_widen_an_exclusive_carrier() {
        use super::super::Request;

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        let mut carrier = holder("KEN-A", "running", 11, Some(vec!["src/a.rs"]));
        carrier.tracker = None;
        carrier.surface = Some("gui".into());
        carrier.mail_root = Some(dir.path().display().to_string());
        carrier
            .extra
            .insert(state::FILE_HOLD.into(), json!(FileHold::Admitted));
        let mut review = holder("KEN-B", "running", 12, Some(vec!["src/b.rs"]));
        review.tracker = None;
        review.surface = Some("gui".into());
        review
            .extra
            .insert("pending_pr".into(), json!({"pr":1,"head":"abc"}));
        let mut doc = object(&path);
        doc["lanes"] = json!([carrier, review]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: dir.path().into(),
                common: dir.path().into(),
            },
            &[("ORCH_DELIVERY".into(), "push-base".into())],
            &crate::settings::Flags {
                state_dir: None,
                private_env: true,
            },
        )
        .unwrap();
        let host = host().judging(&settings);
        let mut request = launch_fields("KEN-C");
        let brief = dir.path().join("brief");
        std::fs::write(&brief, "Edit `src/a.rs` and `src/b.rs`.").unwrap();
        request.brief_file = Some(brief);
        request.mail_root = dir.path().display().to_string();
        let answer = super::super::apply_on(
            &path,
            &Request::LaunchLane(Box::new(request)),
            &env(),
            LOCK,
            &host,
        );
        assert!(
            matches!(&answer, Err(Error::LaunchOverlap { holder, file, .. })
                if holder == "KEN-A" && file == "src/a.rs"),
            "{answer:?}"
        );
        let standing = lane(&path, "KEN-A");
        assert_eq!(standing.file_hold(&path).unwrap(), Some(FileHold::Admitted));
        assert!(standing.carried.is_empty());
    }

    #[test]
    fn review_and_append_only_co_writers_leave_the_first_holders_recovery_open() {
        use super::super::{Request, apply_on};
        use agent_runtime::protocol::Outcome;

        for append in [false, true] {
            for stop in [["KEN-A", "KEN-B"], ["KEN-B", "KEN-A"]] {
                for retry in [["KEN-A", "KEN-B"], ["KEN-B", "KEN-A"]] {
                    let dir = tempfile::tempdir().unwrap();
                    let path = fleet_file(dir.path());
                    let mut row = holder("KEN-A", "running", 11, Some(vec!["src/shared.rs"]));
                    row.tracker = None;
                    row.extra
                        .insert(state::FILE_HOLD.into(), json!(FileHold::Admitted));
                    row.extra
                        .insert("pending_pr".into(), json!({"pr":1,"head":"abc"}));
                    let mut doc = object(&path);
                    doc["lanes"] = json!([row]);
                    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
                    let settings = crate::settings::load(
                        &agent_runtime::settings::Roots {
                            project: dir.path().to_path_buf(),
                            common: dir.path().to_path_buf(),
                        },
                        &[("ORCH_DELIVERY".into(), "push-base".into())],
                        &crate::settings::Flags {
                            state_dir: None,
                            private_env: true,
                        },
                    )
                    .unwrap();
                    let a_live = std::cell::Cell::new(true);
                    let b_live = std::cell::Cell::new(true);
                    let live = |identity: &Identity| {
                        if (identity.pid == 11 && a_live.get())
                            || (identity.pid == 6000 && b_live.get())
                        {
                            Reading::Live(identity.clone())
                        } else {
                            Reading::Gone
                        }
                    };
                    let host = Host {
                        still_runs: &live,
                        ..host().judging(&settings)
                    };
                    let nonce = std::cell::Cell::new(6000);
                    let op = |request: &Request| {
                        nonce.set(nonce.get() + 1);
                        apply_on(
                            &path,
                            request,
                            &Env {
                                nonce: nonce.get(),
                                ..env()
                            },
                            LOCK,
                            &host,
                        )
                    };
                    let keep = |item| {
                        serde_json::from_value(json!({
                            "op":"close-owned-resources", "item":item,
                            "no_landing":{"reason":"restart-recovery","source":"fixture"}
                        }))
                        .unwrap()
                    };
                    let launch = |item| {
                        let mut request = launch_fields(item);
                        request.mail_root = dir.path().display().to_string();
                        request.brief_file = Some(dir.path().join("brief"));
                        if append && item == "KEN-B" {
                            request.in_scope = vec!["src/shared.rs".into()];
                        }
                        Request::LaunchLane(Box::new(request))
                    };
                    std::fs::write(dir.path().join("brief"), "Edit `src/shared.rs`.").unwrap();
                    let launch_b = intent_id(&op(&launch("KEN-B")).unwrap());
                    op(&outcome(&launch_b, Outcome::Confirmed)).unwrap();
                    assert_eq!(
                        lane(&path, "KEN-B").file_hold(&path).unwrap(),
                        Some(if append {
                            FileHold::Admitted
                        } else {
                            FileHold::PassedReview
                        }),
                    );
                    for item in stop {
                        let close = intent_id(&op(&keep(item)).unwrap());
                        op(&outcome(&close, Outcome::Confirmed)).unwrap();
                        if item == "KEN-A" {
                            a_live.set(false);
                        } else {
                            b_live.set(false);
                        }
                    }
                    for item in retry {
                        let answer = op(&launch(item));
                        if item == "KEN-B" && !append {
                            assert!(
                                matches!(answer, Err(Error::LaunchOverlap { ref holder, .. })
                                if holder == "KEN-A"),
                                "{answer:?}"
                            );
                        } else {
                            let id = intent_id(&answer.unwrap());
                            op(&outcome(&id, Outcome::Failed)).unwrap();
                        }
                    }
                    let close_a = intent_id(&op(&close("KEN-A")).unwrap());
                    op(&outcome(&close_a, Outcome::Confirmed)).unwrap();
                    assert!(op(&launch("KEN-B")).is_ok());
                }
            }
        }
    }

    #[test]
    fn a_connected_relaunch_protects_both_repositories_until_its_outcome() {
        use super::super::{Request, apply_on};
        use agent_runtime::protocol::Outcome;

        let dir = tempfile::tempdir().unwrap();
        let path = fleet_file(dir.path());
        use crate::watch::lanes::{Composition, compose_relaunch};

        let root = dir.path().canonicalize().unwrap();
        let source = root.join("retained-checkout");
        let destination = root.join("connected-checkout");
        let remote = root.join("remote-mailbox");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        let settings = crate::settings::load(
            &agent_runtime::settings::Roots {
                project: source.clone(),
                common: dir.path().to_path_buf(),
            },
            &[("ORCH_CONNECTED_REPOS".into(), "o/b".into())],
            &crate::settings::Flags {
                state_dir: Some(dir.path().to_path_buf()),
                private_env: true,
            },
        )
        .unwrap();
        let planted = Planted {
            items: BTreeMap::new(),
            readings: BTreeMap::new(),
            ranges: Vec::new(),
            reads: RefCell::new(Vec::new()),
        };
        let still_runs = planted.still_runs();
        let mut host = planted.host(&still_runs);
        host.accounts = Some(&settings);
        host.admission.as_mut().unwrap().checkout = Box::new(|_, checkout| {
            let (root, repo) = if checkout == destination {
                (destination.clone(), "o/b")
            } else if checkout == source {
                (source.clone(), "o/a")
            } else {
                return Ok(None);
            };
            Ok(Some(Repository {
                root,
                slug: Some(repo.into()),
            }))
        });
        let mut owner = holder("KEN-A", "stopped", 11, Some(vec!["src/shared.rs"]));
        owner.tracker = None;
        owner.launch = None;
        owner.repo = None;
        owner.mail_root = Some(remote.display().to_string());
        owner.host = Some("/configured-provider".into());
        owner.class = Some(state::ModelClass::Standard);
        owner.model = Some("claude-fable-5-1".into());
        owner.class_reason = Some("exercise recovery on the saved checkout".into());
        owner.extra.insert("checkout".into(), json!(source));
        owner
            .extra
            .insert(state::FILE_HOLD.into(), json!(FileHold::Retained));
        let mut contender = owner.clone();
        contender.item = "KEN-B".into();
        contender.repo = Some("O/B".into());
        let mut doc = object(&path);
        doc["lanes"] = json!([owner, contender]);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let nonce = std::cell::Cell::new(5000);
        let op = |request: &Request| {
            nonce.set(nonce.get() + 1);
            apply_on(
                &path,
                request,
                &Env {
                    nonce: nonce.get(),
                    ..env()
                },
                LOCK,
                &host,
            )
        };
        let move_to_b = {
            let mut r = launch_fields("KEN-A");
            r.host = Some("/configured-provider".into());
            r.mail_root = destination.display().to_string();
            Request::LaunchLane(Box::new(r))
        };
        let probe = |repo: Option<&str>| {
            serde_json::from_value(
                json!({"op":"admit-paths", "item":"KEN-C", "repo":repo, "paths":["src/shared.rs"]}),
            )
            .unwrap()
        };
        assert!(
            matches!(op(&move_to_b), Err(Error::LaunchOverlap { holder, .. }) if holder == "KEN-B")
        );
        assert_eq!(lane(&path, "KEN-A").mail_root.as_deref(), remote.to_str());
        let closed = intent_id(&op(&close("KEN-B")).unwrap());
        op(&outcome(&closed, Outcome::Confirmed)).unwrap();

        let launched = intent_id(&op(&move_to_b).unwrap());
        for repo in [None, Some("O/A"), Some("o/b")] {
            assert!(
                matches!(op(&probe(repo)), Err(Error::LaunchOverlap { holder, .. }) if holder == "KEN-A")
            );
        }
        assert!(op(&probe(Some("o/c"))).is_ok());
        op(&outcome(&launched, Outcome::Failed)).unwrap();
        let original = lane(&path, "KEN-A");
        assert_eq!(original.repo, None);
        assert_eq!(original.mail_root.as_deref(), remote.to_str());
        assert!(op(&probe(Some("o/b"))).is_ok());
        let composed = compose_relaunch(
            &original,
            Harness::Claude,
            &Composition {
                stem: "retry",
                account: None,
                exclude: None,
                brief: |_, _| Ok("Continue the admitted work.".into()),
                ground: super::super::lane::RecoveryReason::RestartRecovery,
            },
            &root,
        )
        .unwrap();
        assert_eq!(composed.cwd, source);
        let request: Request =
            serde_json::from_slice(&std::fs::read(composed.launch).unwrap()).unwrap();
        let mut doc = object(&path);
        doc["lanes"][1]["status"] = json!("stopped");
        doc["lanes"][1]["repo"] = json!("o/a");
        doc["lanes"][1]["file_hold"] = json!("retained");
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let retry_answer = op(&request);
        assert!(
            matches!(&retry_answer, Err(Error::LaunchOverlap { holder, .. }) if holder == "KEN-B"),
            "{retry_answer:?}"
        );
        let closed = intent_id(&op(&close("KEN-B")).unwrap());
        op(&outcome(&closed, Outcome::Confirmed)).unwrap();
        let retry = intent_id(&op(&request).unwrap());
        op(&outcome(&retry, Outcome::Failed)).unwrap();
        assert!(
            matches!(op(&probe(None)), Err(Error::LaunchOverlap { holder, .. }) if holder == "KEN-A")
        );

        let launched = intent_id(&op(&move_to_b).unwrap());
        let Request::RecordOutcome(mut superseded) = outcome(&launched, Outcome::Failed) else {
            unreachable!();
        };
        superseded.observation = Some(json!({"cause": "superseded-by-close"}));
        op(&Request::RecordOutcome(superseded)).unwrap();
        for repo in [None, Some("o/b")] {
            assert!(
                matches!(op(&probe(repo)), Err(Error::LaunchOverlap { holder, .. })
                if holder == "KEN-A")
            );
        }
        let keep = serde_json::from_value(json!({
            "op":"close-owned-resources", "item":"KEN-A",
            "no_landing":{"reason":"restart-recovery","source":"fixture"}
        }))
        .unwrap();
        let closing = intent_id(&op(&keep).unwrap());
        op(&outcome(&closing, Outcome::Failed)).unwrap();
        assert!(matches!(
            op(&probe(Some("o/b"))),
            Err(Error::LaunchOverlap { .. })
        ));
        let closing = intent_id(&op(&keep).unwrap());
        op(&outcome(&closing, Outcome::Confirmed)).unwrap();
        assert!(op(&probe(Some("o/b"))).is_ok());
        assert!(matches!(op(&probe(None)), Err(Error::LaunchOverlap { .. })));

        let launched = intent_id(&op(&move_to_b).unwrap());
        op(&outcome(&launched, Outcome::Confirmed)).unwrap();
        assert!(op(&probe(None)).is_ok());
        assert!(
            matches!(op(&probe(Some("o/b"))), Err(Error::LaunchOverlap { holder, .. }) if holder == "KEN-A")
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
        let pull = |number: u64, branch: &str| OpenPull {
            number,
            branch: branch.to_owned(),
            body: Nullable::Null,
            changed_files: None,
        };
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
                names_pull(&lane(record.clone()), branch, &pull(number, head), "o/r"),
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
            let judged = relaunch_held(
                &path,
                &lanes,
                &[],
                &record,
                None,
                CheckoutBinding {
                    common: None,
                    repo: None,
                    fleet_repo: None,
                },
                None,
                &env(),
                &host,
            );
            match (judged, expected) {
                (Ok(_), None) => {}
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

    fn judge_brief_against_holder(text: &str) -> Judged {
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
        .unwrap()
    }

    #[test]
    fn do_not_edit_brief_paths_leave_the_holder_alone() {
        // KEN-5910's reported brief and the same direction with the path as its object.
        for brief in [
            "KEN-H holds `scripts/sandbox-shots.sh`; ask for screenshot units, do not edit it.",
            "Do not edit `scripts/sandbox-shots.sh:14`. Do not edit `src/portal.sh`.",
        ] {
            let judged = judge_brief_against_holder(brief);
            assert_eq!(judged.join, None, "{brief}");
            assert_eq!(judged.touched, ["src/portal.sh"], "{brief}");
        }
    }

    #[test]
    fn edit_brief_paths_still_join_the_holder() {
        for brief in [
            "Edit `scripts/sandbox-shots.sh`.",
            "Edit `scripts/sandbox-shots.sh` for portal coverage. Do not edit `scripts/sandbox-shots.sh` for clock coverage.",
        ] {
            let judged = judge_brief_against_holder(brief);
            assert_eq!(
                judged.join,
                Some(Join {
                    location: None,
                    holder: 0,
                    tie: Tie::File("scripts/sandbox-shots.sh".into()),
                }),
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
