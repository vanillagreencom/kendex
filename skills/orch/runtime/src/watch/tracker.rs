//! The tracker read duty reuses a recent inventory when an idle fleet's
//! team has no issue updates. Full reads use complete bounded batches
//! through the linear package's CLI, with a refusal that
//! is never an empty set: a failed call, a chain the CLI left open at its
//! page cap or a malformed member refuses the inventory with its cause,
//! which the runner prints as `watch-step-failed step=tracker` and the
//! duty's next run repeats. Owner effects reported before a failed read stand.
//!
//! One body runs the reads in order: the tracker's own (the team's
//! statuses and open inventory including Triage, the lane items' terminal
//! states, and owner answers and due tracker asks through the mailbox),
//! the GitHub-tracked lane items' ends
//! (the tracker of those items is GitHub), then the closes the terminal
//! verdicts call for, last so a refused read never discards a close's
//! line. The GitHub inventories are the GitHub duty's (`github`): its
//! refusal discards nothing here. The tracker's own quota refusal
//! (`RATELIMITED`, the linear package's receipt) is the one limit event:
//! held as a typed record in the baseline, it stops the tracker reads until
//! its reset and nothing else; the GitHub duty and the mail thread go on.
//!
//! Owner-ask baseline rows distinguish the standing causes of unconfirmed
//! tracker effects.
//!
//! The results the heartbeat and verification duties read (the owed
//! items, the Verifying items, the open unblocked items no lane holds) are
//! handed over through `Shared`; those duties make no second read.

use agent_runtime::intent::{EffectOp, Intent, Owner};
use agent_runtime::record::Locking;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_runtime::clock;
use agent_runtime::host;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::mailbox::{Mailbox, OwnerImportRead, OwnerImportReceipt, Resolved};
use crate::ops::{
    self, CloseIdentity, CloseLane, CloseMode, CloseOwnedResources, Request, Terminal, admission,
    boxes,
};
use crate::settings::{ReadSettings, Settings};
use crate::state::{self, CycleRow, FleetState, Lane, LaneStatus, TerminalVerdict};
use crate::verify::wire::Nullable;
use crate::watch::{Body, Change, Event, Produced, Tick};
use agent_runtime::journal::Env;

use super::github;
use super::verifying::{is_reading_lane, open_branch_boxes};

pub mod reconcile_items;

/// The bound on one tracker call: a `--max` read walks every page inside
/// the CLI, so the bound covers a chain, not a page.
const TRACKER_TIMEOUT: Duration = Duration::from_secs(300);

/// The start-counter tag every tracker call is counted under.
const TAG: &str = "tracker";

/// Baseline row kinds this duty owns.
pub const QUOTA_ROW: &str = "tracker-quota";
pub const TERMINAL_CLOSE_ROW: &str = "terminal-close";
/// An owner ask's standing tracker cause, keyed by ask, issue and step.
pub const OWNER_MARK_ROW: &str = "owner-ask-mark";
/// The owner-tracker read's standing unread cause, keyed `fleet`.
pub const OWNER_UNREAD_ROW: &str = "owner-tracker-unread";

const HELD_CLOSE_PREFIX: &str = "held|";
// A retryable refusal uses the report's close-refused format with a key no
// terminal verdict can match.
const SUPERSESSION_CLOSE_KEY: &str = "retry|supersession";

pub(crate) fn held_close(value: &str) -> Option<&str> {
    value.strip_prefix(HELD_CLOSE_PREFIX)
}

/// A refused close's `terminal-close` value as its key and its cause:
/// `<state word>|<launch attempt or session start>|<cause>`. The row's other form,
/// `held|<cause>`, is told apart by its first field, which no state word is.
pub(crate) fn refused_close(value: &str) -> Option<(&str, &str)> {
    let first = value.find('|')?;
    let second = first + 1 + value[first + 1..].find('|')?;
    Some((&value[..second], &value[second + 1..]))
}

/// The row identity the quota receipt is held under.
const FLEET: &str = "fleet";

// --- the shared slot -------------------------------------------------------

/// What a tracker pass hands the heartbeat and verification duties.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackerInventory {
    /// The epoch second of the pass that read it.
    pub read_at: u64,
    /// The work the fleet owes, one row per item, sorted by priority then ID.
    pub owed: Vec<OwedItem>,
    /// Positive tracker priorities, including items already in the launch queue.
    pub priorities: BTreeMap<String, u64>,
    /// The Verifying items and the containers whose children all ended.
    pub verifying: Vec<VerifyingItem>,
    /// For each dependent, the blockers its relation rows report as Verifying.
    pub verifying_blockers: BTreeMap<String, BTreeSet<String>>,
    /// The team's unblocked open items that no lane holds and the launch
    /// queue does not name, sorted.
    pub open_unblocked: Vec<String>,
    /// Every open item of the team, with what holds it, for
    /// the heartbeat's ended lanes (`watch::ended`).
    pub open: BTreeMap<String, OpenHold>,
}

/// The item's own tracker hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenHold {
    Unblocked,
    Relation,
    Label,
}

/// The latest results of the read duties; `None` until the first
/// successful read of each. The tracker and GitHub duties share one
/// `Arc<Mutex>`, each writing the results of its own reads.
#[derive(Debug, Default)]
pub struct Latest {
    pub tracker: Option<TrackerInventory>,
    pub ranking_current: bool,
    /// Prioritized work with a tracker hold, from the same read as `tracker`.
    pub launch_held: Vec<(OwedItem, OpenHold)>,
    /// Triage IDs from the same read as `tracker`, before local holds.
    pub triage: Vec<String>,
    pub fleet_inputs: FleetInventoryInputs,
    pub quota: Option<Quota>,
    /// The terminal state of every parked or stopped lane item the last
    /// tracker pass answered for, which the GitHub duty's parked-merged
    /// hand consults; an item not here has no verdict yet.
    pub terminal: BTreeMap<String, TerminalState>,
    pub github: Option<github::Inventory>,
}

pub type Shared = Arc<Mutex<Latest>>;

/// Local inputs to the shared inventory and its terminal reads.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FleetInventoryInputs {
    queue: Vec<String>,
    lanes: Vec<LaneInventoryInputs>,
}

#[derive(Debug, PartialEq, Eq)]
struct LaneInventoryInputs {
    items: Vec<String>,
    status: LaneStatus,
    tracker: Option<String>,
    repo: Option<String>,
    linear_items: Vec<String>,
    session_since: Option<String>,
    host: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    delivery: Option<String>,
}

impl FleetInventoryInputs {
    fn of(fleet: &FleetState) -> Self {
        Self {
            queue: fleet.launch_queue.clone(),
            lanes: fleet
                .lanes
                .iter()
                .map(|lane| LaneInventoryInputs {
                    items: lane.item_keys().map(str::to_owned).collect(),
                    status: lane.status,
                    tracker: lane.tracker.clone(),
                    repo: lane.repo.clone(),
                    linear_items: terminal_items(lane).map(str::to_owned).collect(),
                    session_since: lane.session_since.clone(),
                    host: lane.host.clone(),
                    harness: lane.harness.clone(),
                    model: lane.model.clone(),
                    delivery: lane_delivery(lane, &fleet.fleet_log),
                })
                .collect(),
        }
    }
}

/// The owed states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwedState {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Verifying,
}

impl OwedState {
    /// Work not yet begun by its tracker type, since a team names its
    /// Backlog and Todo states as it likes; a started state by the name the
    /// team's roles give it. Triage is the triage pass's, never owed.
    fn of_item(name: &str, state_type: &str, roles: &RoleStates) -> Option<OwedState> {
        match state_type {
            "backlog" => Some(OwedState::Backlog),
            "unstarted" => Some(OwedState::Todo),
            _ if name == roles.active => Some(OwedState::InProgress),
            _ if name == roles.review => Some(OwedState::InReview),
            _ if name == roles.verifying => Some(OwedState::Verifying),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            OwedState::Backlog => "backlog",
            OwedState::Todo => "todo",
            OwedState::InProgress => "in-progress",
            OwedState::InReview => "in-review",
            OwedState::Verifying => "verifying",
        }
    }

    /// Work no lane has begun, owed only where it can start.
    fn unstarted(self) -> bool {
        match self {
            OwedState::Backlog | OwedState::Todo => true,
            OwedState::InProgress | OwedState::InReview | OwedState::Verifying => false,
        }
    }
}

/// One owed item with what its `owed` line carries before the wall
/// verdict: the account judge is the heartbeat's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwedItem {
    pub id: String,
    pub state: OwedState,
    /// The tracker's priority, `-` for none or Linear's 0.
    pub priority: String,
    /// The last lane record's status word, `none` with no record.
    pub lane: String,
    pub host: String,
    pub harness: String,
    pub model: String,
    /// `pr=N` or `commit=SHA` from the record's cycle; `None` with none.
    pub delivery: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyingItem {
    pub id: String,
    pub created_at: String,
    pub description: String,
    pub priority: String,
    pub container: bool,
    /// Open tracker relations for the box judge in `watch::verifying`.
    pub blocked_by_open: Vec<String>,
}

// --- the quota receipt -----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaStatus {
    Future,
    Elapsed,
    Missing,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaLimit {
    Requests,
    Complexity,
    Endpoint,
    Unknown,
}

/// The linear package's quota receipt, `{"code":"RATELIMITED","quota":…}`
/// on a refused call's stderr, held to one shape: a `future` or `elapsed`
/// status carries the reset epoch and its ISO rendering, the others
/// `unavailable` and no epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub limit: QuotaLimit,
    pub status: QuotaStatus,
    pub reset: String,
    pub reset_epoch: Option<u64>,
}

impl Quota {
    fn well_formed(&self) -> bool {
        match self.status {
            QuotaStatus::Future | QuotaStatus::Elapsed => self
                .reset_epoch
                .is_some_and(|epoch| self.reset == clock::iso_utc(epoch)),
            QuotaStatus::Missing | QuotaStatus::Invalid => {
                self.reset_epoch.is_none() && self.reset == "unavailable"
            }
        }
    }

    /// The receipt on a refused call's stderr: the last JSON object line
    /// with the code and a well-formed quota, none otherwise.
    pub fn of_stderr(text: &str) -> Option<Quota> {
        text.lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|v| v.get("code").and_then(|c| c.as_str()) == Some("RATELIMITED"))
            .filter_map(|v| serde_json::from_value::<Quota>(v.get("quota")?.clone()).ok())
            .find(Quota::well_formed)
    }

    /// The two resets the last quota receipt on `text` names, the requests
    /// window's (`requests_reset`) and the hold's (`quota.reset`), each
    /// `unavailable` where the line names none; `None` where no line is a
    /// receipt.
    pub fn receipt_resets(text: &str) -> Option<(String, String)> {
        let line = text
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|v| v.get("code").and_then(|c| c.as_str()) == Some("RATELIMITED"))?;
        let word = |v: Option<&serde_json::Value>| {
            v.and_then(|v| v.as_str())
                .unwrap_or("unavailable")
                .to_owned()
        };
        Some((
            word(line.get("requests_reset")),
            word(line.pointer("/quota/reset")),
        ))
    }

    /// Whether the receipt still holds tracker reads at `now`.
    pub fn holds(&self, now: u64) -> bool {
        self.status == QuotaStatus::Future && self.reset_epoch.is_some_and(|epoch| now < epoch)
    }

    /// The `tracker-quota` line's body: a future reset already reached at
    /// `now` reads `elapsed`.
    pub fn line(&self, now: u64) -> String {
        let status = match self.status {
            QuotaStatus::Future if self.reset_epoch.is_some_and(|epoch| epoch <= now) => "elapsed",
            QuotaStatus::Future => "future",
            QuotaStatus::Elapsed => "elapsed",
            QuotaStatus::Missing => "missing",
            QuotaStatus::Invalid => "invalid",
        };
        let limit = match self.limit {
            QuotaLimit::Requests => "requests",
            QuotaLimit::Complexity => "complexity",
            QuotaLimit::Endpoint => "endpoint",
            QuotaLimit::Unknown => "unknown",
        };
        format!(
            "tracker-quota status={status} reset={} limit={limit}",
            self.reset
        )
    }

    /// The row value, the receipt's JSON.
    fn row_value(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

// --- the transport ----------------------------------------------------------

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// What one tracker read answered: the typed value, or the quota receipt
/// that refused it.
pub(super) enum Answered<T> {
    Value(T),
    Quota(Quota),
}

macro_rules! quota {
    ($answered:expr) => {
        match $answered {
            Answered::Value(value) => value,
            Answered::Quota(quota) => return Ok(Answered::Quota(quota)),
        }
    };
}

/// The linear package's CLI through agent-runtime's one runner, every call
/// counted under the duty's tag.
pub(crate) struct Linear<'a> {
    cli: &'a Path,
}

impl<'a> Linear<'a> {
    pub(crate) fn new(cli: &'a Path) -> Self {
        Self { cli }
    }

    pub(super) fn comment_bodies(cli: &Path, item: &str) -> Result<Answered<Vec<String>>> {
        #[derive(Deserialize)]
        struct Comment {
            body: String,
        }
        let linear = Linear { cli };
        let comments: Vec<Comment> = quota!(linear.json(
            "verification-comments",
            &["comments", "list", item, "--format=safe"],
        )?);
        Ok(Answered::Value(
            comments.into_iter().map(|c| c.body).collect(),
        ))
    }

    /// One call, its stdout as printed. A call that could not run or
    /// exited nonzero without a quota receipt refuses
    /// `tracker-list-failed`; a quota receipt is the answer.
    #[allow(
        clippy::disallowed_methods,
        reason = "the tracker duty reads the tracker inventories through the Linear CLI"
    )]
    fn call(&self, read: &'static str, args: &[&str]) -> Result<Answered<Vec<u8>>> {
        let output = host::run_tagged(TAG, "linear", self.cli, read, args, TRACKER_TIMEOUT)
            .map_err(|e| {
                refused(
                    "tracker-list-failed",
                    &[("read", read), ("cause", &e.to_string())],
                )
            })?;
        if !output.status.success() {
            let stderr = host::stderr_text(&output);
            if let Some(quota) = Quota::of_stderr(&stderr) {
                return Ok(Answered::Quota(quota));
            }
            let detail = stderr
                .lines()
                .find(|l| !l.trim().is_empty())
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            return Err(refused(
                "tracker-list-failed",
                &[
                    ("read", read),
                    ("exit", &output.status.to_string()),
                    ("cause", &detail),
                ],
            ));
        }
        Ok(Answered::Value(output.stdout))
    }

    /// The team's role names: a local read, so a quota receipt is no answer.
    pub(crate) fn roles(&self) -> Result<WorkflowRoles> {
        match self.json("workflow-roles", &WORKFLOW_ROLES)? {
            Answered::Value(roles) => Ok(roles),
            Answered::Quota(_) => Err(invalid("workflow-roles", "quota", "unexpected")),
        }
    }

    fn changed_since(
        &self,
        team: &str,
        since: u64,
        stopped: &BTreeSet<&str>,
    ) -> Result<Answered<bool>> {
        #[derive(Deserialize)]
        struct Nodes<T> {
            nodes: Vec<T>,
        }
        #[derive(Deserialize)]
        struct Team {
            issues: Nodes<Value>,
        }
        #[derive(Deserialize)]
        struct Probe {
            teams: Nodes<Team>,
            stopped: Option<Nodes<Value>>,
        }

        // The CLI's linear_issue_refs_read uses id.in for both identifiers
        // and UUIDs. Known stopped lane items can be outside this team.
        const QUERY: &str = concat!(
            "query TrackerIdleProbe($team: TeamFilter!, $since: DateTimeOrDuration!, $refs: [ID!]!, $checkStopped: Boolean!) { ",
            "teams(filter: $team, first: 2) { nodes { ",
            "issues(filter: {updatedAt: {gte: $since}}, first: 1, includeArchived: true) { nodes { id } } } } ",
            "stopped: issues(filter: {id: {in: $refs}, updatedAt: {gte: $since}}, first: 1, includeArchived: true) ",
            "@include(if: $checkStopped) { nodes { id } } }"
        );
        let filter = if linear_uuid(team) {
            serde_json::json!({"id": {"eq": team}})
        } else {
            serde_json::json!({"or": [{"key": {"eq": team}}, {"name": {"eq": team}}]})
        };
        let variables = serde_json::json!({
            "team": filter, "since": clock::iso_utc(since),
            "refs": stopped, "checkStopped": !stopped.is_empty()
        });
        let probe: Probe = quota!(self.json(
            "idle-probe",
            &[
                "graphql",
                "--query",
                QUERY,
                "--variables",
                &variables.to_string()
            ]
        )?);
        let [team] = probe.teams.nodes.as_slice() else {
            return Err(invalid(
                "idle-probe",
                "team-count",
                &probe.teams.nodes.len().to_string(),
            ));
        };
        let stopped_changed = if stopped.is_empty() {
            false
        } else {
            let read = probe
                .stopped
                .ok_or_else(|| invalid("idle-probe", "stopped", "missing"))?;
            !read.nodes.is_empty()
        };
        Ok(Answered::Value(
            !team.issues.nodes.is_empty() || stopped_changed,
        ))
    }

    /// One call, its stdout decoded as `T`; an answer `T` cannot decode
    /// refuses `tracker-list-invalid`.
    fn json<T: DeserializeOwned>(&self, read: &'static str, args: &[&str]) -> Result<Answered<T>> {
        let bytes = quota!(self.call(read, args)?);
        serde_json::from_slice::<T>(&bytes)
            .map(Answered::Value)
            .map_err(|e| {
                refused(
                    "tracker-list-invalid",
                    &[("read", read), ("cause", &e.to_string())],
                )
            })
    }
}

// --- the wire shapes ---------------------------------------------------------

/// The linear package's `workflow-roles` read: the provider's settings
/// alone, no tracker request.
pub(crate) const WORKFLOW_ROLES: [&str; 1] = ["workflow-roles"];

/// Its answer, the names the project's team gives each lifecycle state and
/// workflow label. The provider owns the mapping; orch compares against the
/// names it answers and keeps no copy.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct WorkflowRoles {
    pub(crate) states: RoleStates,
    pub(crate) labels: RoleLabels,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RoleStates {
    pub(crate) active: String,
    pub(crate) review: String,
    pub(crate) verifying: String,
    pub(crate) canceled: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RoleLabels {
    /// The label for a blocker outside the tracker.
    pub(crate) blocked: String,
}

/// `statuses list --format=safe`: `[{name, type}]`.
#[derive(Debug, Deserialize)]
struct StatusRow {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

/// `issues list --select owed --format=safe` (`commands/issues.sh`'s `owed`
/// selection).
#[derive(Debug, Clone, Deserialize)]
struct OpenItem {
    id: String,
    description: Nullable<String>,
    in_pr_bundle: bool,
    #[serde(default)]
    owner_ask: bool,
    priority: Nullable<u64>,
    state: String,
    state_type: String,
    parent_id: String,
    created_at: String,
    blocked_by_open: Vec<String>,
    #[serde(default)]
    blocked_by_verifying: BTreeSet<String>,
    /// The blockers that hold dispatch (the Ancestor gate's field): open,
    /// and not Verifying.
    blocked_by_launch: Vec<String>,
    labels: Vec<String>,
}

impl OpenItem {
    /// A relation that holds launch takes precedence over the label.
    fn hold(&self, blocked: &str) -> OpenHold {
        if !self.blocked_by_launch.is_empty() {
            OpenHold::Relation
        } else if self.labels.iter().any(|l| l == blocked) {
            OpenHold::Label
        } else {
            OpenHold::Unblocked
        }
    }

    fn chain_node(&self) -> admission::ChainNode {
        admission::ChainNode {
            blocked_by_launch: Some(self.blocked_by_launch.clone()),
            parent_id: Some(self.parent_id.clone()),
        }
    }
}

/// `issues bulk-get --format=raw`: requested refs and their distinct
/// issue nodes with state type, description and children.
#[derive(Debug, Deserialize)]
pub(super) struct BulkReply {
    issues: BulkNodes,
    refs: Option<BTreeMap<String, String>>,
}

impl BulkReply {
    pub(super) fn node(&self, requested: &str) -> Option<&BulkNode> {
        let key = match &self.refs {
            // Linear normalizes issue identifiers to uppercase and leaves
            // UUIDs unchanged.
            Some(refs) => refs
                .get(requested)
                .or_else(|| refs.get(&requested.to_ascii_uppercase()))?,
            // Older Linear CLI versions only return the nodes. An exact
            // identifier is the only identity that response can prove.
            None => requested,
        };
        self.issues.nodes.iter().find(|node| node.identifier == key)
    }
}

#[derive(Debug, Deserialize)]
struct BulkNodes {
    nodes: Vec<BulkNode>,
}

#[derive(Debug, Deserialize)]
pub(super) struct BulkNode {
    pub(super) identifier: String,
    #[serde(default)]
    pub(super) description: Nullable<String>,
    state: StateType,
    #[serde(default)]
    children: Nullable<ChildNodes>,
}

impl BulkNode {
    fn may_owe_supersession(&self) -> bool {
        self.state.kind == "completed"
            && matches!(&self.description, Nullable::Present(d) if d.lines().any(|line| line == "**Supersedes**:"))
    }
}

#[derive(Debug, Deserialize)]
struct StateType {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct ChildNodes {
    nodes: Vec<ChildNode>,
}

#[derive(Debug, Deserialize)]
struct ChildNode {
    identifier: String,
    state: StateType,
}

/// The terminal verdict reads the section's ticks. The completion parser's
/// separate verdict also checks evidence, outside boxes and verification fields.
#[derive(Debug, Deserialize)]
struct DoneWhen {
    boxes: Vec<DoneWhenBox>,
    completion_state: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DoneWhenBox {
    checked: bool,
}

impl DoneWhen {
    fn checked(&self) -> bool {
        self.boxes.iter().all(|b| b.checked)
    }

    fn replay(&self) -> ReplayEligibility {
        if self.completion_state.as_deref() == Some("Done") {
            ReplayEligibility::Ready
        } else {
            ReplayEligibility::ChecklistUnsettled
        }
    }
}

#[derive(Clone, Copy)]
enum ReplayEligibility {
    Ready,
    ChecklistUnsettled,
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The epoch second of a tracker stamp, its fractional seconds before a
/// closing `Z` dropped.
pub(super) fn stamp_epoch(stamp: &str) -> Option<u64> {
    let whole = match stamp.find('.') {
        Some(dot) if stamp.ends_with('Z') => format!("{}Z", &stamp[..dot]),
        Some(_) | None => stamp.to_owned(),
    };
    clock::epoch_secs(&whole)
}

fn invalid(read: &'static str, field: &str, value: &str) -> Error {
    refused(
        "tracker-list-invalid",
        &[("read", read), ("field", field), ("value", value)],
    )
}

/// The recorded tracker, or `linear` for an item whose key does not name
/// a GitHub issue or a trackerless reading lane.
pub(crate) fn tracker_of<'a>(tracker: Option<&'a str>, item: &str) -> &'a str {
    match tracker {
        Some(tracker) => tracker,
        None if item.starts_with("issue-") || is_reading_lane(item) => "",
        None => "linear",
    }
}

/// Whether `key` is a Linear issue identifier, `TEAM-123`: the form the
/// linear package's `linear_issue_refs` (`skills/linear/scripts/lib/common.sh`)
/// holds an identifier to, `\A[A-Za-z0-9]+-[0-9]+\z`.
pub(crate) fn linear_identifier(key: &str) -> bool {
    key.split_once('-').is_some_and(|(team, number)| {
        !team.is_empty()
            && team.bytes().all(|b| b.is_ascii_alphanumeric())
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Whether `issues bulk-get` reads `key`: an identifier or an issue UUID,
/// `linear_issue_refs`' `refs` form. It refuses the whole batch on any other
/// key (`Not an issue identifier (TEAM-123) or UUID`).
fn bulk_readable(key: &str) -> bool {
    linear_identifier(key) || (linear_uuid(key) && !key.bytes().any(|b| b.is_ascii_uppercase()))
}

fn linear_uuid(key: &str) -> bool {
    key.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && key.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
}

/// The items a parked or stopped lane delivers that its terminal close
/// reads from the tracker: its own and each joined to it, `linear` ones.
fn terminal_items(lane: &Lane) -> impl Iterator<Item = &str> {
    std::iter::once((lane.tracker.as_deref(), lane.item.as_str()))
        .chain(
            lane.carried
                .iter()
                .map(|c| (c.tracker.as_deref(), c.item.as_str())),
        )
        .filter(|(tracker, item)| tracker_of(*tracker, item) == "linear")
        .map(|(_, item)| item)
}

/// Replay only the effect a Done update can leave behind. The Linear
/// command rereads the item and owns the authority to cancel its targets.
fn settle_supersessions<'a>(
    settings: &Settings,
    items: impl Iterator<Item = (&'a str, ReplayEligibility)>,
) -> Result<()> {
    for (item, eligibility) in items {
        if matches!(eligibility, ReplayEligibility::ChecklistUnsettled) {
            return Err(refused(
                "supersession-checklist-unsettled",
                &[("item", item)],
            ));
        }
        let cause = match boxes::retry_supersession(settings, item) {
            boxes::Supersession::Settled => continue,
            boxes::Supersession::NotDone => "replacement-not-done".to_owned(),
            boxes::Supersession::Unsettled(cause) => cause,
        };
        return Err(refused(
            "supersession-unsettled",
            &[("item", item), ("cause", &cause)],
        ));
    }
    Ok(())
}

/// The Linear read shared by a command-line close's verdict, box repair,
/// and supersession settlement. An `if-terminal` precheck judges the
/// primary alone before deciding whether to read the carried items.
pub(crate) struct CloseRead<'a> {
    linear: Linear<'a>,
    item: &'a str,
    settlement: Vec<&'a str>,
    precheck_primary: bool,
    reply: OnceCell<Result<BulkReply>>,
}

impl<'a> CloseRead<'a> {
    pub(crate) fn new(
        reads: &'a ReadSettings,
        lane: &'a Lane,
        primary: bool,
        mode: &CloseMode,
    ) -> Self {
        let settlement = if matches!(mode, CloseMode::Close | CloseMode::IfTerminal) {
            primary
                .then_some(lane.item.as_str())
                .into_iter()
                .chain(terminal_items(lane).filter(|item| *item != lane.item))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            linear: Linear {
                cli: &reads.tracker_cli,
            },
            item: &lane.item,
            settlement,
            precheck_primary: primary && *mode == CloseMode::IfTerminal,
            reply: OnceCell::new(),
        }
    }

    fn bulk(&self, items: &[&str], read: &'static str) -> Result<BulkReply> {
        let mut args = vec!["issues", "bulk-get"];
        args.extend_from_slice(items);
        args.push("--format=raw");
        let error = match self.linear.json(read, &args) {
            Ok(Answered::Value(reply)) => return Ok(reply),
            Ok(Answered::Quota(_)) => refused("supersession-unsettled", &[("cause", "quota")]),
            Err(error) => error,
        };
        let mut fields = error.fields();
        let (field, scope) = match items {
            [item] => ("item", (*item).to_owned()),
            _ => ("items", items.join(",")),
        };
        fields.push((field.to_owned(), scope));
        Err(agent_runtime::Error::Refused {
            key: error.key(),
            fields,
        }
        .into())
    }

    fn read(&self) -> Result<&BulkReply> {
        self.reply
            .get_or_init(|| {
                if self.settlement.is_empty() || self.precheck_primary {
                    self.bulk(&[self.item], "terminal")
                } else {
                    self.bulk(&self.settlement, "terminal-supersessions")
                }
            })
            .as_ref()
            .map_err(|e| {
                agent_runtime::Error::Refused {
                    key: e.key(),
                    fields: e.fields(),
                }
                .into()
            })
    }

    fn primary_node(&self) -> Result<&BulkNode> {
        self.read()?
            .node(self.item)
            .ok_or_else(|| refused("tracker-item-unread", &[("item", self.item)]))
    }

    pub(crate) fn primary_key(&self) -> Result<&str> {
        Ok(&self.primary_node()?.identifier)
    }

    /// The primary item reads canceled or Duplicate ([`dropped`]).
    pub(crate) fn primary_dropped(&self) -> Result<bool> {
        Ok(dropped(&self.primary_node()?.state.kind))
    }

    /// Box repair is the only step here that can change the primary item's
    /// state. Re-read that state by the key resolved before repair.
    pub(crate) fn settle(&self, settings: &Settings, refresh_primary: bool) -> Result<()> {
        if self.settlement.is_empty() {
            return Ok(());
        }
        let reply = self.read()?;
        let carried = (self.precheck_primary && self.settlement.len() > 1)
            .then(|| self.bulk(&self.settlement[1..], "terminal-supersessions"))
            .transpose()?;
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for item in &self.settlement {
            let reply = if *item == self.item {
                reply
            } else {
                carried.as_ref().unwrap_or(reply)
            };
            let node = reply
                .node(item)
                .ok_or_else(|| refused("tracker-item-unread", &[("item", item)]))?;
            let key = &node.identifier;
            if !seen.insert(key) {
                continue;
            }
            let fresh;
            let node = if refresh_primary && *item == self.item {
                fresh = self.bulk(&[key], "terminal-supersessions")?;
                fresh
                    .issues
                    .nodes
                    .iter()
                    .find(|node| node.identifier == *key)
                    .ok_or_else(|| refused("tracker-item-unread", &[("item", key)]))?
            } else {
                node
            };
            if node.state.kind.is_empty() {
                return Err(invalid("terminal-supersessions", "state_type", key));
            }
            if node.may_owe_supersession()
                && let Nullable::Present(description) = &node.description
            {
                candidates.push((
                    key.as_str(),
                    completion_checklist(&self.linear, description)?.replay(),
                ));
            }
        }
        settle_supersessions(settings, candidates.into_iter())
    }
}

/// What the tracker says of a lane's item (`close-lane`'s `terminal-state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalState {
    Completed,
    Canceled,
    Open,
}

pub(crate) enum VerdictUnread {
    Cause(&'static str),
    Linear(Error),
    /// A Verifying primary's checklist for the named delivery did not
    /// resolve ([`boxes::automatic_checklist`]): its cause, a fleet approval
    /// or mirror read the refusal names apart from the tracker's.
    Checklist(String),
    Carried {
        target: (&'static str, String),
        tracker: String,
        cause: &'static str,
        detail: Option<Box<Error>>,
    },
}

impl VerdictUnread {
    pub(crate) fn refusal(&self, lane_item: &str, tracker: &str, source: &str) -> Error {
        let linear_target;
        let (target, tracker, source, cause, detail) = match self {
            Self::Cause(cause) => (("item", lane_item), tracker, source, *cause, None),
            Self::Checklist(detail) => {
                return refused(
                    "checklist-unread",
                    &[("item", lane_item), ("detail", detail)],
                );
            }
            Self::Linear(error) => {
                linear_target = linear_verdict_target(error);
                (
                    linear_target
                        .as_ref()
                        .map_or(("item", lane_item), |(field, scope)| {
                            (*field, scope.as_str())
                        }),
                    tracker,
                    source,
                    linear_verdict_cause(error),
                    Some(error.to_string()),
                )
            }
            Self::Carried {
                target,
                tracker,
                cause,
                detail,
            } => (
                (target.0, target.1.as_str()),
                tracker.as_str(),
                "carried",
                *cause,
                detail.as_deref().map(ToString::to_string),
            ),
        };
        let mut fields = vec![
            target,
            ("tracker", tracker),
            ("source", source),
            ("cause", cause),
        ];
        if matches!(self, Self::Carried { .. }) {
            fields.push(("lane_item", lane_item));
        }
        fields.extend(detail.as_deref().map(|detail| ("detail", detail)));
        refused("tracker-read-failed", &fields)
    }
}

fn linear_verdict_target(error: &Error) -> Option<(&'static str, String)> {
    error
        .fields()
        .into_iter()
        .find_map(|(key, scope)| match key.as_str() {
            "item" => Some(("item", scope)),
            "items" => Some(("items", scope)),
            _ => None,
        })
}

fn linear_verdict_cause(error: &Error) -> &'static str {
    if error.key() == "supersession-unsettled" {
        "quota"
    } else {
        "read-failed"
    }
}

/// A lane's assignment as the watch's finished close and the close's
/// assignment check read it: the primary item and every carried item.
pub(crate) enum Assignment {
    Completed,
    Canceled,
    /// The primary reads Verifying with no open branch box on its
    /// effective checklist, and every carried item ended.
    Verifying,
    Open,
}

/// The named delivery a Verifying primary's checklist is read for.
pub(crate) struct VerifyingClose<'a> {
    pub reads: &'a ReadSettings,
    /// The state directory the fleet's Triage approvals are read under.
    pub state_dir: &'a Path,
    pub delivery: &'a state::DeliveryKey,
}

pub(super) fn running_verdict(
    reads: &ReadSettings,
    gh: &Path,
    lane: &Lane,
    verifying: Option<&VerifyingClose<'_>>,
) -> Result<Assignment> {
    let recorded = lane.tracker.as_deref().filter(|word| !word.is_empty());
    let tracker = tracker_of(recorded, &lane.item);
    let read = CloseRead::new(reads, lane, tracker == "linear", &CloseMode::Close);
    assignment_verdict(&read, gh, lane, tracker, lane.repo.as_deref(), verifying).map_err(|error| {
        error.refusal(
            &lane.item,
            tracker,
            if recorded.is_some() {
                "given"
            } else {
                "derived"
            },
        )
    })
}

/// The primary's verdict stands only where every carried item ended. An
/// open primary counts as [`Assignment::Verifying`] only under `verifying`.
pub(crate) fn assignment_verdict(
    read: &CloseRead<'_>,
    gh: &Path,
    lane: &Lane,
    tracker: &str,
    repo: Option<&str>,
    verifying: Option<&VerifyingClose<'_>>,
) -> std::result::Result<Assignment, VerdictUnread> {
    let primary = match lane_verdict(read, gh, lane, tracker, repo, false)? {
        TerminalState::Completed => Assignment::Completed,
        TerminalState::Canceled => Assignment::Canceled,
        TerminalState::Open => match verifying {
            Some(gate) if tracker == "linear" && only_post_merge_left(read, lane, gate)? => {
                Assignment::Verifying
            }
            Some(_) | None => return Ok(Assignment::Open),
        },
    };
    for carried in &lane.carried {
        let tracker = tracker_of(carried.tracker.as_deref(), &carried.item);
        let unread = |target, cause, detail: Option<Error>| VerdictUnread::Carried {
            target,
            tracker: tracker.to_owned(),
            cause,
            detail: detail.map(Box::new),
        };
        let carried_item = || ("item", carried.item.clone());
        let ended = match tracker {
            "linear" => {
                let node = read
                    .read()
                    .map_err(|error| {
                        let target = linear_verdict_target(&error).unwrap_or_else(carried_item);
                        unread(target, linear_verdict_cause(&error), Some(error))
                    })?
                    .node(&carried.item)
                    .ok_or_else(|| unread(carried_item(), "tracker-item-unread", None))?;
                if node.state.kind.is_empty() {
                    return Err(unread(carried_item(), "no-state-type", None));
                }
                finished(&node.state.kind)
            }
            "github" => github::terminal_of(
                &github::handle(gh),
                &Lane {
                    item: carried.item.clone(),
                    repo: carried.repo.clone(),
                    ..lane.clone()
                },
            )
            .map_err(|error| unread(carried_item(), "read-failed", Some(error)))?
            .verdict()
            .is_some(),
            _ => return Err(unread(carried_item(), "tracker-unknown", None)),
        };
        if !ended {
            return Ok(Assignment::Open);
        }
    }
    Ok(primary)
}

/// The primary reads the team's Verifying state and its effective checklist
/// for the named delivery, the approved mirror's where one applies, holds no
/// open branch box: only post-merge work is left.
fn only_post_merge_left(
    read: &CloseRead<'_>,
    lane: &Lane,
    gate: &VerifyingClose<'_>,
) -> std::result::Result<bool, VerdictUnread> {
    let node = read.primary_node().map_err(VerdictUnread::Linear)?;
    if node.state.kind != "started" || node.state.name.is_empty() {
        return Ok(false);
    }
    let roles = read.linear.roles().map_err(VerdictUnread::Linear)?;
    if node.state.name != roles.states.verifying {
        return Ok(false);
    }
    let own = match &node.description {
        Nullable::Present(description) => description.as_str(),
        Nullable::Null => "",
        Nullable::Absent => return Err(VerdictUnread::Cause("no-description")),
    };
    let checklist = match boxes::automatic_checklist(
        gate.state_dir,
        gate.reads,
        &lane.item,
        Some(gate.delivery),
        own,
    )
    .map_err(VerdictUnread::Checklist)?
    {
        boxes::Automatic::Read(checklist) => checklist,
        // The verification duty reports the manual completion it waits on.
        boxes::Automatic::Manual => return Ok(false),
    };
    Ok(open_branch_boxes(gate.reads, &checklist.description)
        .map_err(VerdictUnread::Cause)?
        .is_empty())
}

/// One lane's item judged for the close (`close-lane`): its retained pull
/// request waits first where `waits` (a parked record, a `pending_pr`, a
/// parked status naming none), an open one holding the item open; then its
/// tracker, `tracker` and `repo` the identity the close resolved. A linear
/// item Done with an unchecked Done-when box reads open where `boxes`. `Err`
/// is the cause word of a read that did not answer, as the tracker
/// refusal names it.
pub(crate) fn lane_verdict(
    read: &CloseRead<'_>,
    gh: &Path,
    lane: &Lane,
    tracker: &str,
    repo: Option<&str>,
    waits: bool,
) -> std::result::Result<TerminalState, VerdictUnread> {
    let gh = github::handle(gh);
    let mut boxes = false;
    if waits {
        let record = lane
            .extra
            .get("parked")
            .filter(|v| !v.is_null())
            .or_else(|| lane.extra.get("pending_pr").filter(|v| !v.is_null()));
        if record.is_none() && lane.status == LaneStatus::Parked {
            return Err(VerdictUnread::Cause("parked-record-invalid"));
        }
        if let Some(record) = record {
            boxes = true;
            for (wait_repo, number) in pull_waits(record).map_err(VerdictUnread::Cause)? {
                let pull = gh
                    .object::<crate::verify::wire::Pull>(
                        "terminal",
                        &format!("repos/{wait_repo}/pulls/{number}"),
                    )
                    .map_err(|_| VerdictUnread::Cause("pr-read-failed"))?
                    .ok_or(VerdictUnread::Cause("pr-read-failed"))?;
                match pull.state.as_str() {
                    "open" => return Ok(TerminalState::Open),
                    "closed" => {}
                    _ => return Err(VerdictUnread::Cause("pr-state-invalid")),
                }
            }
        }
        boxes |= matches!(lane.status, LaneStatus::Parked | LaneStatus::Stopped);
    }
    match tracker {
        "linear" => {
            let node = read.primary_node().map_err(VerdictUnread::Linear)?;
            match node.state.kind.as_str() {
                "" => Err(VerdictUnread::Cause("no-state-type")),
                kind if dropped(kind) => Ok(TerminalState::Canceled),
                "completed" if boxes => {
                    let description = match &node.description {
                        Nullable::Present(d) => d,
                        Nullable::Absent | Nullable::Null => "",
                    };
                    match all_boxes_checked(&read.linear, description) {
                        Ok(true) => Ok(TerminalState::Completed),
                        Ok(false) => Ok(TerminalState::Open),
                        Err(_) => Err(VerdictUnread::Cause("checklist-unparsed")),
                    }
                }
                "completed" => Ok(TerminalState::Completed),
                _ => Ok(TerminalState::Open),
            }
        }
        "github" => {
            if !lane.item.starts_with("issue-") {
                return Err(VerdictUnread::Cause("key-not-issue"));
            }
            let Some(repo) = repo.filter(|r| !r.is_empty()) else {
                return Err(VerdictUnread::Cause("repo-missing"));
            };
            let with_repo = Lane {
                repo: Some(repo.to_owned()),
                ..lane.clone()
            };
            github::terminal_of(&gh, &with_repo).map_err(|_| VerdictUnread::Cause("read-failed"))
        }
        "" if lane.item.starts_with("issue-") => Err(VerdictUnread::Cause("key-ambiguous")),
        "" if is_reading_lane(&lane.item) => Ok(TerminalState::Open),
        _ => Err(VerdictUnread::Cause("tracker-unknown")),
    }
}

/// The pull requests a retained wait names, `(repo, number)` each once: the
/// lane's own and a dependency, the dependency in its own repository where
/// the record names one; a park on the lane's own ask or a hold names none. A record
/// naming no wait or hold, or a number or repository of the wrong shape, is
/// `parked-record-invalid`.
fn pull_waits(record: &serde_json::Value) -> std::result::Result<Vec<(String, u64)>, &'static str> {
    let invalid = || "parked-record-invalid";
    let repo = record
        .get("repo")
        .and_then(serde_json::Value::as_str)
        .filter(|r| !r.is_empty())
        .ok_or_else(invalid)?;
    let until_repo = match record.get("until_repo") {
        None | Some(serde_json::Value::Null) => repo,
        Some(v) => v.as_str().filter(|r| !r.is_empty()).ok_or_else(invalid)?,
    };
    let mut waits = Vec::new();
    for (wait_repo, key) in [(repo, "pr"), (until_repo, "until_pr")] {
        match record.get(key) {
            None | Some(serde_json::Value::Null) => {}
            Some(v) => {
                let number = v.as_u64().filter(|n| *n > 0).ok_or_else(invalid)?;
                let wait = (wait_repo.to_owned(), number);
                if !waits.contains(&wait) {
                    waits.push(wait);
                }
            }
        }
    }
    let asked = record
        .get("ask")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|ask| !ask.is_empty());
    let hold = record.get("hold").and_then(serde_json::Value::as_bool) == Some(true);
    if waits.is_empty() && !asked && !hold {
        return Err(invalid());
    }
    Ok(waits)
}

/// Whether a tracker state type ends the item's work unshipped: Linear's
/// `canceled` and `duplicate` (an item marked Duplicate is done as another).
pub(crate) fn dropped(state_type: &str) -> bool {
    matches!(state_type, "canceled" | "duplicate")
}

/// Whether a tracker state type ends the item's work, shipped or not.
pub(crate) fn finished(state_type: &str) -> bool {
    state_type == "completed" || dropped(state_type)
}

impl TerminalState {
    pub(crate) fn verdict(self) -> Option<TerminalVerdict> {
        match self {
            TerminalState::Completed => Some(TerminalVerdict::Completed),
            TerminalState::Canceled => Some(TerminalVerdict::Canceled),
            TerminalState::Open => None,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            TerminalState::Completed => "completed",
            TerminalState::Canceled => "canceled",
            TerminalState::Open => "open",
        }
    }
}

// --- the duty ------------------------------------------------------------------

/// What the duty runs with, fixed at registration.
pub struct Context {
    /// The fleet state file.
    pub fleet: PathBuf,
    pub settings: Settings,
    /// The merge discovery floor the run was started with (`--since`), as an
    /// epoch second.
    pub since: Option<u64>,
    /// The `gh` program the GitHub-tracked items' ends are read through;
    /// `gh` on `PATH` in production.
    pub gh: PathBuf,
    /// The watch's `--repo` names, the GitHub duty's own, which a terminal
    /// close's merge read covers beside the lane's repository.
    pub repos: Vec<String>,
    pub locking: Locking,
    pub nonce: u32,
    pub owner: Option<Owner>,
    pub shared: Shared,
}

/// The duty's body; the count of passes in a row whose due-ask close was
/// refused is this run's, as the mail duty counts its refused turns.
pub fn body<'a>(ctx: Context) -> Body<'a> {
    Box::new(move |tick: &Tick| run(&ctx, tick))
}

/// Register the duty on `runner` for the fleet at `path`: `--since` is one
/// UTC stamp (`since-invalid` otherwise), read here as the merge discovery floor;
/// `gh` is found on `PATH`. The slot the heartbeat, verification and GitHub
/// duties read is returned.
pub fn register(
    runner: &mut crate::watch::Runner<'_>,
    path: &Path,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    since: Option<String>,
    repos: Vec<String>,
) -> Result<Shared> {
    let since_epoch = match since.as_deref() {
        None => None,
        Some(stamp) => Some(
            clock::epoch_secs(stamp)
                .ok_or_else(|| refused("since-invalid", &[("value", stamp)]))?,
        ),
    };
    let shared = Shared::default();
    runner.register(
        crate::schedule::Duty::Tracker,
        body(Context {
            fleet: path.to_path_buf(),
            settings: settings.clone(),
            since: since_epoch,
            gh: PathBuf::from("gh"),
            repos,
            locking,
            nonce: env.nonce,
            owner: env.owner.clone(),
            shared: shared.clone(),
        }),
    );
    Ok(shared)
}

/// The fleet record, read once per pass.
#[allow(
    clippy::disallowed_methods,
    reason = "the tracker duty's one read of the fleet record per pass, which it judges and never writes"
)]
fn load_fleet(path: &Path) -> Result<FleetState> {
    state::load(path)?
        .ok_or_else(|| {
            Error::Runtime(agent_runtime::Error::RecordMissing {
                path: path.to_path_buf(),
            })
        })?
        .into_fleet_matching(path, Intent::open)
}

/// What the tracker reads settle in one pass.
struct TrackerRead {
    open: OpenRead,
    /// The tracker's terminal state of each linear-tracked lane item.
    terminal: BTreeMap<String, TerminalState>,
    supersessions: BTreeMap<String, ReplayEligibility>,
    /// The linear-tracked lane items left out of the terminal read because
    /// the tracker refuses their key: no verdict, so no close.
    unread: Vec<String>,
}

fn run(ctx: &Context, tick: &Tick) -> Result<Produced> {
    // Keep the last good inventory for display, not for deferring a launch.
    ctx.shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .ranking_current = false;
    let fleet = load_fleet(&ctx.fleet)?;
    let fleet_inputs = FleetInventoryInputs::of(&fleet);
    let github_terminal = OnceCell::new();
    let mut produced = Produced::default();
    let linear = Linear {
        cli: &ctx.settings.reads.tracker_cli,
    };
    // The standing receipt: an elapsed one is cleared, a future one holds.
    let mut held = match tick.baseline.get(QUOTA_ROW, FLEET) {
        None => None,
        Some(value) => {
            let quota: Quota = serde_json::from_str(value)
                .ok()
                .filter(Quota::well_formed)
                .ok_or_else(|| invalid("quota-row", "value", value))?;
            if quota.holds(tick.wall) {
                Some(quota)
            } else {
                produced.changes.push(Change::Clear {
                    kind: QUOTA_ROW.to_owned(),
                    identity: FLEET.to_owned(),
                });
                None
            }
        }
    };
    let mut tracker = None;
    let mut owner = OwnerPass::default();
    if held.is_none() {
        match read_tracker_if_needed(
            &linear,
            &fleet,
            &fleet_inputs,
            ctx,
            tick,
            &mut owner,
            &github_terminal,
        ) {
            Ok(Answered::Value(read)) => tracker = read,
            Ok(Answered::Quota(quota)) => {
                // The one limit event: printed when the receipt is taken,
                // held as the row until its reset.
                produced.events.push(Event::TrackerQuota {
                    line: quota.line(tick.wall),
                });
                produced.changes.push(Change::Set {
                    kind: QUOTA_ROW.to_owned(),
                    identity: FLEET.to_owned(),
                    value: quota.row_value(),
                });
                held = Some(quota);
            }
            Err(cause) if owner.changes.is_empty() && owner.events.is_empty() => {
                return Err(cause);
            }
            Err(cause) => {
                // Owner effects can land before all tracker reads finish.
                produced.events.extend(owner.events);
                produced.changes.extend(owner.changes);
                owner.failed.push(cause.to_string());
                produced.failed = Some(owner.failed.join("\n"));
                return Ok(produced);
            }
        }
    }
    produced.events.append(&mut owner.events);
    produced.changes.append(&mut owner.changes);
    let mut terminal: BTreeMap<String, TerminalState> = BTreeMap::new();
    if let Some(read) = &tracker {
        terminal.extend(read.terminal.iter().map(|(k, v)| (k.clone(), *v)));
    }
    if held.is_none() && ctx.settings.linear_team.is_some() {
        let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        let triage = tracker
            .as_ref()
            .map_or(&latest.triage, |read| &read.open.triage);
        let holds = fleet.held_triage_issues();
        produced.events.extend(
            triage
                .iter()
                .filter(|id| !holds.contains(id.as_str()))
                .cloned()
                .map(|id| Event::Triage { id }),
        );
    }
    // The GitHub-tracked lane items' ends: their tracker is GitHub. A
    // refused read leaves its item with no verdict, so no close, and is
    // the pass's partial failure, a per-item `lane-close-failed`; the
    // tracker's lines, rows and other closes stand.
    let mut failed = Vec::new();
    let github_terminal = github_terminal
        .into_inner()
        .unwrap_or_else(|| github::terminal_github(&github::handle(&ctx.gh), &fleet.lanes));
    for (item, read) in github_terminal {
        match read {
            Ok(state) => {
                terminal.insert(item, state);
            }
            Err(cause) => failed.push(format!("lane-close-failed item={item} cause={cause}")),
        }
    }
    // A record keyed outside the tracker's forms is left out of its batch,
    // which it would refuse whole, and named the same way.
    if let Some(read) = &tracker {
        failed.extend(
            read.unread
                .iter()
                .map(|item| format!("lane-close-failed item={item} cause=key-not-issue")),
        );
    }
    // The closes, last: every parked or stopped lane whose item the tracker
    // shows ended, with no refused close recorded under the same key.
    let supersessions = tracker.as_ref().map(|read| &read.supersessions);
    let closes = close_terminal_lanes(ctx, tick, &fleet, &terminal, supersessions)?;
    produced.events.extend(closes.events);
    produced.changes.extend(closes.changes);
    // A refused terminal read, due-ask close or owner-ask mailbox read is
    // the pass's partial failure, counted and said by the runner under its
    // one rule, as the mail duty's refused turn is; the pass's own lines
    // stand.
    failed.append(&mut owner.failed);
    produced.failed = (!failed.is_empty()).then(|| failed.join("\n"));
    {
        let mut latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
        latest.ranking_current = held.is_none() && ctx.settings.linear_team.is_some();
        if let Some(read) = tracker {
            latest.tracker = Some(read.open.inventory);
            latest.launch_held = read.open.launch_held;
            latest.triage = read.open.triage;
            latest.fleet_inputs = fleet_inputs;
            latest.terminal = terminal;
        } else if held.is_none() && ctx.settings.linear_team.is_some() {
            // On a skipped Linear read, replace only the GitHub verdicts
            // and discard Linear verdicts for lanes that have moved on.
            let linear_items: BTreeSet<&str> = fleet
                .lanes
                .iter()
                .filter(|lane| lane.status == LaneStatus::Stopped)
                .flat_map(terminal_items)
                .collect();
            latest
                .terminal
                .retain(|item, _| linear_items.contains(item.as_str()));
            latest.terminal.extend(terminal);
        }
        latest.quota = held;
    }
    Ok(produced)
}

fn read_tracker_if_needed(
    linear: &Linear,
    fleet: &FleetState,
    fleet_inputs: &FleetInventoryInputs,
    ctx: &Context,
    tick: &Tick,
    owner: &mut OwnerPass,
    github_terminal: &OnceCell<BTreeMap<String, Result<TerminalState>>>,
) -> Result<Answered<Option<TrackerRead>>> {
    if let Some(team) = ctx.settings.linear_team.as_deref()
        && let Some((since, stopped)) = idle_probe_cutoff(ctx, fleet, fleet_inputs, tick)
    {
        match linear.changed_since(team, since, &stopped) {
            Ok(Answered::Value(false)) if !mixed_terminal_moved(ctx, fleet, github_terminal) => {
                quota!(reconcile_owner_tracker(ctx, tick, owner));
                return Ok(Answered::Value(None));
            }
            Ok(Answered::Quota(quota)) => return Ok(Answered::Quota(quota)),
            Ok(Answered::Value(_)) => {}
            Err(cause) => {
                let _ = writeln!(std::io::stderr(), "tracker-idle-probe-failed cause={cause}");
            }
        }
    }
    read_tracker(linear, fleet, ctx, tick, owner)
}

fn idle_probe_cutoff<'a>(
    ctx: &Context,
    fleet: &'a FleetState,
    fleet_inputs: &FleetInventoryInputs,
    tick: &Tick,
) -> Option<(u64, BTreeSet<&'a str>)> {
    if !fleet.intents.is_empty()
        || fleet
            .lanes
            .iter()
            .any(|lane| lane.status.holds_queued_launch())
    {
        return None;
    }
    let cadence = tick.baseline.cadences.as_ref()?;
    let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
    let since = latest.tracker.as_ref()?.read_at;
    // Keep the full read's watermark so periodic reads also catch changes
    // Linear cannot surface as an issue update, such as a deletion.
    let age_next_pass = tick
        .wall
        .checked_sub(since)?
        .saturating_add(cadence.interval_secs);
    let heartbeat = cadence
        .interval_secs
        .saturating_mul(u64::from(cadence.max_loops));
    if age_next_pass > heartbeat || &latest.fleet_inputs != fleet_inputs {
        return None;
    }
    let mut stopped = BTreeSet::new();
    for lane in fleet
        .lanes
        .iter()
        .filter(|lane| lane.status == LaneStatus::Stopped)
    {
        let retry_close = tick
            .baseline
            .get(TERMINAL_CLOSE_ROW, &lane.item)
            .is_some_and(|value| {
                held_close(value).is_some()
                    || refused_close(value).is_some_and(|(key, _)| key == SUPERSESSION_CLOSE_KEY)
            });
        for item in terminal_items(lane) {
            if retry_close || !bulk_readable(item) || !latest.terminal.contains_key(item) {
                return None;
            }
            stopped.insert(item);
        }
    }
    Some((since, stopped))
}

fn mixed_terminal_moved(
    ctx: &Context,
    fleet: &FleetState,
    github_terminal: &OnceCell<BTreeMap<String, Result<TerminalState>>>,
) -> bool {
    let mut mixed = fleet
        .lanes
        .iter()
        .filter(|lane| {
            lane.status == LaneStatus::Stopped
                && lane.tracker.as_deref() == Some("github")
                && terminal_items(lane).next().is_some()
        })
        .peekable();
    if mixed.peek().is_none() {
        return false;
    }
    let github_terminal = github_terminal
        .get_or_init(|| github::terminal_github(&github::handle(&ctx.gh), &fleet.lanes));
    let latest = ctx.shared.lock().unwrap_or_else(|p| p.into_inner());
    mixed.any(|lane| {
        matches!(github_terminal.get(&lane.item), Some(Ok(state))
            if state.verdict().is_some() && latest.terminal.get(&lane.item) != Some(state))
    })
}

fn completed_containers<'a>(
    candidates: impl Iterator<Item = (&'a str, &'a str, bool)>,
    children: impl Iterator<Item = (&'a str, &'a str)>,
) -> BTreeSet<String> {
    let mut by_parent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (parent, kind) in children {
        if !parent.is_empty() {
            by_parent.entry(parent).or_default().push(kind);
        }
    }
    candidates
        .filter(|(_, kind, bundle)| !bundle && !finished(kind))
        .filter(|(id, _, _)| {
            by_parent
                .get(id)
                .is_some_and(|kinds| kinds.iter().all(|kind| finished(kind)))
        })
        .map(|(id, _, _)| id.to_owned())
        .collect()
}

/// Read the team's open inventory, Triage items and lane terminal states,
/// and reconcile owner asks through the mailbox.
fn read_tracker(
    linear: &Linear,
    fleet: &FleetState,
    ctx: &Context,
    tick: &Tick,
    owner: &mut OwnerPass,
) -> Result<Answered<Option<TrackerRead>>> {
    let team = ctx.settings.linear_team.as_deref();
    let open = match team {
        Some(team) => Some(quota!(read_list(linear, team, fleet, tick.wall)?)),
        None => None,
    };
    // The lane items' terminal states, one batch (`close-lane`'s
    // `terminal-state`), for every parked or stopped lane's linear-tracked
    // items, its own and those joined to it.
    let (lane_items, unread): (Vec<&str>, Vec<&str>) = fleet
        .lanes
        .iter()
        .filter(|_| open.is_some())
        .filter(|l| matches!(l.status, LaneStatus::Parked | LaneStatus::Stopped))
        .flat_map(terminal_items)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .partition(|item| bulk_readable(item));
    let mut terminal = BTreeMap::new();
    let mut supersessions = BTreeMap::new();
    if !lane_items.is_empty() {
        let mut args = vec!["issues", "bulk-get"];
        args.extend(lane_items.iter().copied());
        args.push("--format=raw");
        let reply: BulkReply = quota!(linear.json("terminal", &args)?);
        let mut nodes: BTreeMap<String, BulkNode> = reply
            .issues
            .nodes
            .into_iter()
            .map(|n| (n.identifier.clone(), n))
            .collect();
        for item in &lane_items {
            let Some(node) = nodes.remove(*item) else {
                return Err(refused("tracker-item-unread", &[("item", item)]));
            };
            let supersession = node.may_owe_supersession();
            let state = match node.state.kind.as_str() {
                kind if dropped(kind) => TerminalState::Canceled,
                "completed" => {
                    // Done at merge before the lane's close-out ticked its
                    // boxes is not ended: an open box keeps it open.
                    let description = match node.description {
                        Nullable::Present(d) => d,
                        Nullable::Absent | Nullable::Null => String::new(),
                    };
                    let parsed = (supersession || description.contains("## Done when"))
                        .then(|| completion_checklist(linear, &description))
                        .transpose()?;
                    if supersession && let Some(parsed) = &parsed {
                        supersessions.insert((*item).to_owned(), parsed.replay());
                    }
                    if parsed.as_ref().is_none_or(DoneWhen::checked) {
                        TerminalState::Completed
                    } else {
                        TerminalState::Open
                    }
                }
                "" => return Err(invalid("terminal", "state_type", item)),
                _ => TerminalState::Open,
            };
            terminal.insert((*item).to_owned(), state);
        }
    }
    quota!(reconcile_owner_tracker(ctx, tick, owner));
    Ok(Answered::Value(open.map(|open| TrackerRead {
        open,
        terminal,
        supersessions,
        unread: unread.into_iter().map(str::to_owned).collect(),
    })))
}

struct OpenRead {
    inventory: TrackerInventory,
    launch_held: Vec<(OwedItem, OpenHold)>,
    triage: Vec<String>,
}

/// The team's open items and the inventory they make, read at `read_at`:
/// the team's statuses, its items in every open state, and the children of
/// the container candidates.
fn read_list(
    linear: &Linear,
    team: &str,
    fleet: &FleetState,
    read_at: u64,
) -> Result<Answered<OpenRead>> {
    let statuses: Vec<StatusRow> = quota!(linear.json(
        "statuses",
        &["statuses", "list", "--team", team, "--format=safe"]
    )?);
    if statuses.is_empty() {
        return Err(invalid("statuses", "statuses", "[]"));
    }
    let open_states: Vec<&str> = statuses
        .iter()
        .filter(|s| !finished(&s.kind))
        .map(|s| s.name.as_str())
        .collect();
    let mut items: Vec<OpenItem> = Vec::new();
    if !open_states.is_empty() {
        let states = open_states.join(",");
        items = quota!(linear.json(
            "issues",
            &[
                "issues",
                "list",
                "--team",
                team,
                "--state",
                &states,
                "--select",
                "owed",
                "--max",
                "--format=safe",
            ]
        )?);
    }
    for item in &items {
        if !is_word(&item.id) {
            return Err(invalid("issues", "id", &item.id));
        }
        if stamp_epoch(&item.created_at).is_none() {
            return Err(invalid("issues", "created_at", &item.created_at));
        }
        if item.state_type.is_empty() {
            return Err(invalid("issues", "state_type", &item.state_type));
        }
    }
    let candidates: Vec<&str> = items
        .iter()
        .filter(|i| !i.owner_ask && !i.in_pr_bundle)
        .map(|i| i.id.as_str())
        .collect();
    let mut state_types: BTreeMap<String, (String, String)> = items
        .iter()
        .map(|i| (i.id.clone(), (i.parent_id.clone(), i.state_type.clone())))
        .collect();
    if !candidates.is_empty() {
        let mut args = vec!["issues", "bulk-get"];
        args.extend(candidates.iter().copied());
        args.push("--format=raw");
        let reply: BulkReply = quota!(linear.json("children", &args)?);
        for node in reply.issues.nodes {
            if !is_word(&node.identifier) {
                return Err(invalid("children", "identifier", &node.identifier));
            }
            let children = match node.children {
                Nullable::Present(children) => children.nodes,
                Nullable::Absent | Nullable::Null => {
                    return Err(invalid("children", "children", &node.identifier));
                }
            };
            for child in children {
                if !is_word(&child.identifier) || child.state.kind.is_empty() {
                    return Err(invalid("children", "child", &child.identifier));
                }
                state_types
                    .entry(child.identifier)
                    .or_insert((node.identifier.clone(), child.state.kind));
            }
        }
    }
    let containers = completed_containers(
        items
            .iter()
            .map(|i| (i.id.as_str(), i.state_type.as_str(), i.in_pr_bundle)),
        state_types
            .values()
            .map(|(parent, kind)| (parent.as_str(), kind.as_str())),
    );
    // Every item an open item or a child read names as its parent.
    let parents: BTreeSet<&str> = state_types
        .values()
        .map(|(parent, _)| parent.as_str())
        .filter(|parent| !parent.is_empty())
        .collect();
    let roles = linear.roles()?;
    Ok(Answered::Value(inventory_of(
        &items,
        &containers,
        &parents,
        &roles,
        fleet,
        read_at,
    )))
}

/// Whether every Done-when box of `description` is checked, through the
/// linear package's parser; a description with no section
/// has no open box.
fn all_boxes_checked(linear: &Linear, description: &str) -> Result<bool> {
    if !description.contains("## Done when") {
        return Ok(true);
    }
    Ok(completion_checklist(linear, description)?.checked())
}

fn completion_checklist(linear: &Linear, description: &str) -> Result<DoneWhen> {
    match linear.json(
        "done-when",
        &["done-when", "parse", "--description", description],
    )? {
        Answered::Value(parsed) => Ok(parsed),
        Answered::Quota(_) => Err(invalid("done-when", "quota", "unexpected")),
    }
}

fn priority_of(priority: &Nullable<u64>) -> Option<u64> {
    match priority {
        Nullable::Present(n) if *n > 0 => Some(*n),
        Nullable::Present(_) | Nullable::Absent | Nullable::Null => None,
    }
}

pub(super) fn priority_rank(priority: Option<u64>) -> (bool, u64) {
    priority.map_or((true, 0), |n| (false, n))
}

/// The inventory the heartbeat and verification read, from the open items
/// and the fleet: the owed rows (`LANE_RUNNING_JQ`), the Verifying items
/// and containers, the open unblocked items no lane holds. An item joined to
/// a lane is that lane's, as its own item is. `containers` are those whose
/// children all ended, `parents` every item with a child.
fn inventory_of(
    items: &[OpenItem],
    containers: &BTreeSet<String>,
    parents: &BTreeSet<&str>,
    roles: &WorkflowRoles,
    fleet: &FleetState,
    read_at: u64,
) -> OpenRead {
    let latest = state::latest_carrying_rows(fleet.lanes.iter().map(Lane::item_keys));
    let by_id: BTreeMap<&str, &OpenItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut owed = Vec::new();
    let mut launch_held = Vec::new();
    let mut verifying = Vec::new();
    let mut verifying_blockers = BTreeMap::new();
    let mut open = BTreeMap::new();
    let mut priorities = BTreeMap::new();
    for item in items.iter().filter(|item| !item.owner_ask) {
        let priority = priority_of(&item.priority);
        if let Some(n) = priority {
            priorities.insert(item.id.clone(), n);
        }
        let hold = item.hold(&roles.labels.blocked);
        open.insert(item.id.clone(), hold);
        let container = containers.contains(&item.id);
        let state = if container {
            Some(OwedState::Verifying)
        } else {
            OwedState::of_item(&item.state, &item.state_type, &roles.states)
        };
        let Some(state) = state else { continue };
        let priority_word = priority.map_or_else(|| "-".to_owned(), |n| n.to_string());
        if state == OwedState::Verifying {
            if !item.blocked_by_verifying.is_empty() {
                verifying_blockers.insert(item.id.clone(), item.blocked_by_verifying.clone());
            }
            verifying.push(VerifyingItem {
                id: item.id.clone(),
                created_at: item.created_at.clone(),
                description: match &item.description {
                    Nullable::Present(d) => d.clone(),
                    Nullable::Absent | Nullable::Null => String::new(),
                },
                priority: priority_word,
                container,
                blocked_by_open: item.blocked_by_open.clone(),
            });
            continue;
        }
        let record = latest
            .get(item.id.as_str())
            .map(|&index| &fleet.lanes[index]);
        let parked = record.is_some_and(|lane| lane.status == LaneStatus::Parked);
        if record.is_some_and(|lane| lane.status.in_flight()) {
            continue;
        }
        let selection = launch_selection(item, &by_id, parents);
        let excluded = hold == OpenHold::Label
            || (!parked && fleet.launch_queue.contains(&item.id))
            || (state.unstarted() && selection != LaunchSelection::Ready);
        let hold = if selection == LaunchSelection::Dependency {
            OpenHold::Relation
        } else {
            hold
        };
        let launch_hold = priority.is_some()
            && hold != OpenHold::Unblocked
            && !parked
            && record.is_none_or(|lane| lane.item == item.id)
            && selection != LaunchSelection::Excluded;
        if excluded && !launch_hold {
            continue;
        }
        let text = |value: Option<&str>, none: &str| {
            value.filter(|v| !v.is_empty()).unwrap_or(none).to_owned()
        };
        let row = OwedItem {
            id: item.id.clone(),
            state,
            priority: priority_word,
            lane: record.map_or("none".to_owned(), |r| r.status.word().to_owned()),
            host: text(record.and_then(|r| r.host.as_deref()), "local"),
            harness: text(record.and_then(|r| r.harness.as_deref()), "-"),
            model: text(record.and_then(|r| r.model.as_deref()), "-"),
            delivery: record.and_then(|lane| lane_delivery(lane, &fleet.fleet_log)),
        };
        if launch_hold {
            launch_held.push((row.clone(), hold));
        }
        if !excluded {
            owed.push(row);
        }
    }
    owed.sort_by(|a, b| {
        let rank = |id: &str| priority_rank(priorities.get(id).copied());
        rank(&a.id).cmp(&rank(&b.id)).then_with(|| a.id.cmp(&b.id))
    });
    let held: BTreeSet<&str> = fleet
        .lanes
        .iter()
        .filter(|l| l.status != LaneStatus::Done)
        .flat_map(Lane::item_keys)
        .chain(fleet.launch_queue.iter().map(String::as_str))
        .collect();
    let open_unblocked = open
        .iter()
        .filter(|(id, hold)| **hold == OpenHold::Unblocked && !held.contains(id.as_str()))
        .map(|(id, _)| id.clone())
        .collect();
    OpenRead {
        inventory: TrackerInventory {
            read_at,
            owed,
            priorities,
            verifying,
            verifying_blockers,
            open_unblocked,
            open,
        },
        launch_held,
        triage: items
            .iter()
            .filter(|item| item.state == "Triage")
            .map(|item| item.id.clone())
            .collect(),
    }
}

fn lane_delivery(lane: &Lane, log: &[Value]) -> Option<String> {
    let cycle = if lane.status == LaneStatus::Done {
        lane.extra.get("cycle")?
    } else {
        ops::cycle::current_cycle(lane, ops::cycle::phase_window(lane, log))?
    };
    let pr = cycle.get("pr").and_then(Value::as_u64);
    let commit = cycle.get("commit").and_then(Value::as_str);
    match (pr, commit) {
        (Some(pr), None) => Some(format!("pr={pr}")),
        (None, Some(commit)) => Some(format!("commit={commit}")),
        (Some(_), Some(_)) | (None, None) => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchSelection {
    Ready,
    Dependency,
    Excluded,
}

/// Whether work no lane has begun can start, on the rows this read holds:
/// the launch's own container and chain-blocker rules
/// (`ops::admission`) and the hold of an open in-PR bundle root ancestor,
/// whose own lane works its children. The chain ends at an ancestor the
/// read does not hold, ended or in another team, which the admission's own
/// read judges; a chain the walk cannot read is not startable, as the
/// admission refuses it.
fn launch_selection(
    item: &OpenItem,
    by_id: &BTreeMap<&str, &OpenItem>,
    parents: &BTreeSet<&str>,
) -> LaunchSelection {
    let has_children = parents.contains(item.id.as_str());
    if admission::container_cause(item.in_pr_bundle, has_children, &item.labels).is_err() {
        return LaunchSelection::Excluded;
    }
    let read = |parent: &str| Ok(by_id.get(parent).map(|row| row.chain_node()));
    let Ok(chain) = admission::chain(&item.id, item.chain_node(), read) else {
        return LaunchSelection::Excluded;
    };
    if chain
        .ancestors
        .iter()
        .any(|a| by_id.get(a.as_str()).is_some_and(|row| row.in_pr_bundle))
    {
        LaunchSelection::Excluded
    } else if chain.blockers.is_empty() {
        LaunchSelection::Ready
    } else {
        LaunchSelection::Dependency
    }
}

// --- owner asks ---------------------------------------------------------------

#[derive(Default)]
struct OwnerPass {
    events: Vec<Event>,
    changes: Vec<Change>,
    failed: Vec<String>,
}

impl OwnerPass {
    fn keep_owner_read(&mut self, tick: &Tick, cause: Option<&str>) {
        if let Some(cause) = cause {
            let _ = writeln!(std::io::stderr(), "owner-tracker-unread cause={cause}");
        }
        if tick.baseline.get(OWNER_UNREAD_ROW, FLEET) == cause {
            return;
        }
        self.changes.push(match cause {
            Some(cause) => {
                self.events.push(Event::OwnerTrackerUnread {
                    cause: cause.to_owned(),
                });
                Change::Set {
                    kind: OWNER_UNREAD_ROW.to_owned(),
                    identity: FLEET.to_owned(),
                    value: cause.to_owned(),
                }
            }
            None => Change::Clear {
                kind: OWNER_UNREAD_ROW.to_owned(),
                identity: FLEET.to_owned(),
            },
        });
    }

    fn observe_effects(&mut self, tick: &Tick, receipts: Vec<OwnerImportReceipt>) {
        let mut effects = BTreeMap::new();
        for receipt in receipts {
            match receipt {
                OwnerImportReceipt::Effect {
                    ask,
                    issue,
                    step,
                    cause,
                } => {
                    effects.insert((ask, issue, step), cause);
                }
                OwnerImportReceipt::Line { .. } | OwnerImportReceipt::Delivered { .. } => {}
            }
        }
        for ((ask, issue, step), cause) in effects {
            let issue = if issue.is_empty() {
                "-".to_owned()
            } else {
                issue
            };
            let identity = format!("{ask}/{issue}/{step}");
            if tick.baseline.get(OWNER_MARK_ROW, &identity) == cause.as_deref() {
                continue;
            }
            self.changes.push(match cause {
                Some(cause) => {
                    self.events.push(Event::OwnerAskUnmarked {
                        ask,
                        issue,
                        step,
                        cause: cause.clone(),
                    });
                    Change::Set {
                        kind: OWNER_MARK_ROW.to_owned(),
                        identity,
                        value: cause,
                    }
                }
                None => Change::Clear {
                    kind: OWNER_MARK_ROW.to_owned(),
                    identity,
                },
            });
        }
    }
}

/// The mailbox chooses whether the origin has a tracker to reconcile and
/// owns its effects. Only a whole answer read permits deadline defaults.
fn reconcile_owner_tracker(ctx: &Context, tick: &Tick, owner: &mut OwnerPass) -> Answered<()> {
    let owner_settings = &ctx.settings.reads.owner_asks;
    if !owner_settings.answer_pass_enabled() {
        owner.keep_owner_read(tick, None);
        return Answered::Value(());
    }
    let reach = crate::effects::fleet_mailbox(&ctx.settings);
    let mailbox = Mailbox::new(reach.mail_program);
    let root = &reach.mail_root;
    let imported =
        match mailbox.owner_answers(root, &ctx.settings.reads.tracker_cli, owner_settings) {
            Ok(imported) => imported,
            Err(_) => {
                owner.keep_owner_read(tick, Some("mailbox"));
                return Answered::Value(());
            }
        };
    owner.observe_effects(tick, imported.receipts);
    match imported.read {
        OwnerImportRead::Disabled if owner_settings.selected() => {
            owner.keep_owner_read(tick, Some("tracker-disabled"));
        }
        OwnerImportRead::Disabled => owner.keep_owner_read(tick, None),
        OwnerImportRead::Read => {
            owner.keep_owner_read(tick, None);
            owner.failed.extend(resolve_due_tracker_asks(
                &mailbox,
                root,
                owner_settings.selected(),
            ));
        }
        OwnerImportRead::Unread(cause) => owner.keep_owner_read(tick, Some(&cause)),
        OwnerImportRead::Quota(quota) => return Answered::Quota(quota),
    }
    Answered::Value(())
}

fn resolve_due_tracker_asks(
    mailbox: &Mailbox,
    root: &Path,
    projection_selected: bool,
) -> Option<String> {
    let due = match mailbox.due_owner_asks(root) {
        Ok(due) => due,
        Err(refusal) => return Some(format!("ask-due-unread cause={refusal}")),
    };
    let mut failed = Vec::new();
    for ask in due {
        if ask.id().is_empty() || !ask.needs_tracker_for_deadline(projection_selected) {
            continue;
        }
        match mailbox.resolve_default(root, ask.id()) {
            Ok(Resolved::Closed { .. } | Resolved::Already { .. } | Resolved::Deferred) => {}
            Err(refusal) => {
                failed.push(format!(
                    "ask-resolve-failed id={} cause={refusal}",
                    ask.id()
                ));
            }
        }
    }
    (!failed.is_empty()).then(|| failed.join("\n"))
}

// --- the closes ---------------------------------------------------------------

/// The runtime's close, `close-owned-resources` with `terminal {verdict,
/// source: tracker}`, for every parked or stopped lane whose item the
/// tracker shows ended and whose refusal, if one stands, was under another
/// key: one line per close, a refused close reported and held under its
/// key so it is not asked again until the record or the verdict moves.
fn close_terminal_lanes(
    ctx: &Context,
    tick: &Tick,
    fleet: &FleetState,
    terminal: &BTreeMap<String, TerminalState>,
    supersessions: Option<&BTreeMap<String, ReplayEligibility>>,
) -> Result<Produced> {
    let mut produced = Produced::default();
    let mut carried: BTreeSet<String> = BTreeSet::new();
    let mut closed = github::ClosedPulls::default();
    let mut open = github::OpenPulls::default();
    let repos = github::repositories(&ctx.repos, &fleet.lanes, &ctx.settings);
    for (i, lane) in fleet
        .lanes
        .iter()
        .filter(|l| matches!(l.status, LaneStatus::Parked | LaneStatus::Stopped))
        .enumerate()
    {
        carried.insert(lane.item.clone());
        if let Err(cause) = settle_supersessions(
            &ctx.settings,
            terminal_items(lane).filter_map(|item| Some((item, *supersessions?.get(item)?))),
        ) {
            let value = format!("{SUPERSESSION_CLOSE_KEY}|{cause}");
            if tick.baseline.get(TERMINAL_CLOSE_ROW, &lane.item) != Some(value.as_str()) {
                let _ = writeln!(
                    std::io::stderr(),
                    "lane-close-failed item={} step=supersession cause={cause}",
                    lane.item
                );
                produced.changes.push(Change::Set {
                    kind: TERMINAL_CLOSE_ROW.to_owned(),
                    identity: lane.item.clone(),
                    value,
                });
            }
            continue;
        }
        let Some(state) = terminal.get(&lane.item) else {
            continue;
        };
        // A GitHub verdict alone cannot retry a mixed close or clear its
        // refusal. A new terminal verdict triggers a live Linear read.
        if supersessions.is_none()
            && state.verdict().is_some()
            && terminal_items(lane).next().is_some()
        {
            continue;
        }
        // A lane delivers every item joined to it: it ends with the last of
        // them, and one this batch did not read ended holds it open.
        let carried_ended = lane.carried.iter().all(|c| {
            terminal
                .get(&c.item)
                .is_some_and(|state| state.verdict().is_some())
        });
        let Some(verdict) = state.verdict().filter(|_| carried_ended) else {
            produced.changes.push(Change::Clear {
                kind: TERMINAL_CLOSE_ROW.to_owned(),
                identity: lane.item.clone(),
            });
            continue;
        };
        let key = format!(
            "{}|{}",
            state.word(),
            lane.launch_attempt()
                .or(lane.session_since.as_deref())
                .unwrap_or("-")
        );
        // Read before the close removes the lane-side state it is read
        // from, and carried by the close's own request. A landing that
        // cannot be recorded holds the close: its line is said once per
        // cause, and every pass asks again, since a GitHub read can clear on
        // any of them.
        let held = fleet
            .intents
            .iter()
            .find(|intent| intent.target == lane.item && intent.op == EffectOp::CloseResources)
            .map(|intent| state::LaneMembers::of(&ctx.fleet, intent))
            .transpose()?
            .filter(|members| {
                state::CloseKind::of(members.close.as_ref()) == state::CloseKind::Full
            });
        let previous = tick.baseline.get(TERMINAL_CLOSE_ROW, &lane.item);
        if held.is_none()
            && previous
                .and_then(refused_close)
                .is_some_and(|(held, _)| held == key)
        {
            continue;
        }
        let discovery = if held.is_some() {
            Ok(None)
        } else {
            cycle_of(ctx, tick, fleet, lane, &repos, &mut closed, &mut open)
        };
        let cycle = match discovery {
            Ok(cycle) => cycle,
            Err(cause) => {
                hold_close(&mut produced, &lane.item, previous, "cycle", &cause);
                continue;
            }
        };
        let lines = if let Some(members) = &held {
            members
                .cycle
                .as_ref()
                .map(|row| row.lines.clone())
                .unwrap_or_default()
        } else {
            cycle
                .as_ref()
                .map(|c| c.row.lines.clone())
                .unwrap_or_default()
        };
        let env = Env {
            now_secs: tick.wall,
            now_nanos: u128::from(tick.wall) * 1_000_000_000 + i as u128,
            nonce: ctx.nonce,
            owner: ctx.owner.clone(),
        };
        let landing = held.is_none().then_some(FreshTerminalLanding {
            cycle,
            repos: &repos,
        });
        let closed = close_one(ctx, tick, &env, lane, verdict, landing).and_then(
            |(closed, observation, notes)| {
                // The lane's last mail the close read before its sandbox
                // went, said whatever the close's outcome.
                super::mail::closing_mail(
                    &lane.item,
                    observation.as_ref(),
                    tick.baseline,
                    &mut produced.events,
                    &mut produced.changes,
                );
                match closed {
                    Closed::Confirmed { kept } => {
                        produced.events.extend(notes.into_iter().map(Event::Tail));
                        let line = kept.map_or_else(String::new, |kept| format!("kept={kept}"));
                        let copy = &observation.as_ref().unwrap_or(&serde_json::Value::Null)["preserve_copy"];
                        Ok(Some(super::hosted::close_detail(&lane.item, copy, line)))
                    }
                    Closed::Open => Ok(None),
                    Closed::Failed(cause) => Err(Error::Runtime(agent_runtime::Error::refused(
                        "close-failed",
                        &[("cause", &cause)],
                    ))),
                }
            },
        );
        match closed {
            Ok(Some(detail)) => {
                produced.events.extend(lines.into_iter().map(Event::Tail));
                produced.events.push(Event::LaneClosed {
                    item: lane.item.clone(),
                });
                if !detail.is_empty() {
                    produced.events.push(Event::Tail(detail));
                }
                produced.changes.push(Change::Clear {
                    kind: TERMINAL_CLOSE_ROW.to_owned(),
                    identity: lane.item.clone(),
                });
            }
            // The close's intent stands open, and the next pass's request,
            // this watch's own, reconciles it: nothing is said of it yet.
            Ok(None) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "lane-close-pending item={} outcome=unconfirmed",
                    lane.item
                );
            }
            Err(cause)
                if matches!(
                    &cause,
                    Error::Runtime(agent_runtime::Error::Refused {
                        key: "consumer-notice-unsettled",
                        ..
                    })
                ) =>
            {
                let value = format!("{HELD_CLOSE_PREFIX}{cause}");
                if previous != Some(value.as_str()) {
                    produced.events.push(Event::LaneCloseRefused {
                        item: lane.item.clone(),
                    });
                }
                hold_close(
                    &mut produced,
                    &lane.item,
                    previous,
                    "consumer-notice",
                    cause,
                );
            }
            Err(cause) if held.is_none() && landing_read_failed(&cause) => {
                hold_close(&mut produced, &lane.item, previous, "landing", cause);
            }
            Err(cause) => {
                // The cause is said once, here, for the launcher's record
                // of this run's stderr, and kept in the row for the report;
                // the line carries the item alone.
                let value = if held.is_some() {
                    format!("{HELD_CLOSE_PREFIX}{cause}")
                } else {
                    format!("{key}|{cause}")
                };
                if previous != Some(value.as_str()) {
                    let _ = writeln!(
                        std::io::stderr(),
                        "lane-close-refused item={} cause={cause}",
                        lane.item
                    );
                    produced.events.push(Event::LaneCloseRefused {
                        item: lane.item.clone(),
                    });
                    produced.changes.push(Change::Set {
                        kind: TERMINAL_CLOSE_ROW.to_owned(),
                        identity: lane.item.clone(),
                        value,
                    });
                }
            }
        }
    }
    for item in tick.baseline.identities(TERMINAL_CLOSE_ROW) {
        if !carried.contains(&item) {
            produced.changes.push(Change::Clear {
                kind: TERMINAL_CLOSE_ROW.to_owned(),
                identity: item,
            });
        }
    }
    Ok(produced)
}

fn hold_close(
    produced: &mut Produced,
    item: &str,
    previous: Option<&str>,
    step: &str,
    cause: impl std::fmt::Display,
) {
    let value = format!("{HELD_CLOSE_PREFIX}{cause}");
    if previous != Some(value.as_str()) {
        let _ = writeln!(
            std::io::stderr(),
            "lane-close-failed item={item} step={step} cause={cause}"
        );
        produced.changes.push(Change::Set {
            kind: TERMINAL_CLOSE_ROW.to_owned(),
            identity: item.to_owned(),
            value,
        });
    }
}

fn landing_read_failed(error: &Error) -> bool {
    let Error::Runtime(agent_runtime::Error::Refused { key, fields }) = error else {
        return false;
    };
    let field = |name| {
        fields
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value.as_str()))
    };
    match *key {
        "boxes-unsettled" => matches!(
            field("cause"),
            Some("item-unread" | "roles-unread" | "pr-unread" | "evidence-history-unread")
        ),
        "tracker-item-unread" | "github-auth-failed" => true,
        "tracker-list-failed" | "tracker-list-invalid" => {
            field("read") == Some("terminal-supersessions")
        }
        "supersession-unsettled" => field("cause") == Some("quota"),
        "github-read-failed"
        | "github-response-invalid"
        | "github-capped"
        | "github-total-mismatch" => {
            matches!(field("read"), Some("merged" | "merged-search"))
        }
        _ => false,
    }
}

struct TerminalCycle {
    row: CycleRow,
    proof: state::DeliveryProof,
}

/// Read only a new terminal delivery. A held intent resumes its own key.
fn cycle_of(
    ctx: &Context,
    tick: &Tick,
    fleet: &FleetState,
    lane: &Lane,
    repos: &[String],
    closed: &mut github::ClosedPulls,
    open: &mut github::OpenPulls,
) -> std::result::Result<Option<TerminalCycle>, String> {
    let Some(phase) = ops::cycle::phase_window(lane, &fleet.fleet_log) else {
        return if ops::cycle::parked_pull_wait(lane) {
            Err("delivery-phase-unread".to_owned())
        } else {
            Ok(None)
        };
    };
    if phase.needs_attempt_proof() {
        return Err("delivery-phase-unproved".to_owned());
    }
    let gh = github::handle(&ctx.gh);
    let own = ops::cycle::terminal_landing(
        &gh,
        lane,
        repos,
        None,
        phase,
        None,
        github::TerminalMergeSource::Indexed { closed, open },
    )
    .map_err(|error| format!("merged-unread {error}"))?;
    let Some(own) = own else {
        return Ok(None);
    };
    let key = state::DeliveryKey::pull(&own.repo, own.pr);
    let row = if let Some(cycle) = ops::cycle::current_cycle(lane, Some(phase))
        && state::DeliveryKey::cycle(cycle, lane.repo.as_deref()) == Some(key.clone())
    {
        CycleRow {
            cycle: cycle.clone(),
            lines: vec![ops::cycle::line_of(&lane.item, cycle)],
            notes: Vec::new(),
        }
    } else {
        ops::cycle::recorded(
            &ctx.settings,
            &ctx.gh,
            &ctx.fleet,
            lane,
            &key.request(),
            tick.wall,
        )?
    };
    for note in &row.notes {
        let _ = writeln!(std::io::stderr(), "{note}");
    }
    Ok(Some(TerminalCycle {
        row,
        proof: state::DeliveryProof {
            key,
            phase,
            at: Some(own.at),
            named: Some(false),
        },
    }))
}

/// How a close's effect ended, by the outcome it recorded.
enum Closed {
    Confirmed {
        kept: Option<String>,
    },
    /// Failed, with the intent's note.
    Failed(String),
    /// Unconfirmed, the intent left open.
    Open,
}

fn close_kept(report: &ops::Report) -> Option<String> {
    let ops::Report::RecordOutcome(outcome) = report else {
        return None;
    };
    outcome
        .lane
        .as_ref()?
        .extra
        .get("kept")?
        .as_str()
        .map(str::to_owned)
}

type CloseAnswer = (Closed, Option<serde_json::Value>, Vec<String>);

struct FreshTerminalLanding<'a> {
    cycle: Option<TerminalCycle>,
    repos: &'a [String],
}

/// One close through the store and the effect module, as the `op` command
/// runs it: its landing taken, the request persisted on the host's facts,
/// then its effect run and recorded, read by the outcome it recorded.
#[allow(
    clippy::disallowed_methods,
    reason = "the terminal-lanes step's one store call per ended item: the close request the fleet record's own close effect runs on"
)]
fn close_one(
    ctx: &Context,
    tick: &Tick,
    env: &Env,
    lane: &Lane,
    verdict: TerminalVerdict,
    landing: Option<FreshTerminalLanding<'_>>,
) -> Result<CloseAnswer> {
    let Some(FreshTerminalLanding { cycle, repos }) = landing else {
        let request = CloseLane {
            item: lane.item.clone(),
            mode: CloseMode::IfTerminal,
            identity: CloseIdentity::default(),
            delivery: None,
            recover_close_out: false,
            require_merge: false,
            landing: None,
        };
        let close = crate::effects::close_lane(
            &ctx.fleet,
            &request,
            &ctx.settings,
            env,
            ctx.locking,
            tick.clock,
            &ctx.gh,
        )?;
        let ended = match close.word {
            crate::effects::CloseWord::Closed => Closed::Confirmed {
                kept: match &close.effect {
                    Some(crate::effects::Effected::Recorded(recorded)) => {
                        close_kept(&recorded.report)
                    }
                    Some(crate::effects::Effected::Started(_)) | None => None,
                },
            },
            crate::effects::CloseWord::Unconfirmed => Closed::Open,
            crate::effects::CloseWord::Failed
            | crate::effects::CloseWord::Stopped
            | crate::effects::CloseWord::Parked
            | crate::effects::CloseWord::State => Closed::Failed(format!("{:?}", close.word)),
        };
        return Ok((ended, close.observation, box_notes(close.notes)));
    };
    let (cycle, delivery_proof) =
        cycle.map_or((None, None), |cycle| (Some(cycle.row), Some(cycle.proof)));
    let request = Request::CloseOwnedResources(Box::new(CloseOwnedResources {
        item: lane.item.clone(),
        terminal: Some(Terminal {
            verdict,
            source: "tracker".to_owned(),
        }),
        no_landing: None,
        ended: None,
        identity: Some(CloseIdentity {
            close_attempt: Some({
                let mut attempt = state::CloseAttempt::independent(lane);
                attempt.stop_host = lane.exits_in_window();
                attempt
            }),
            close_completion: Some(verdict),
            delivery_proof,
            ..CloseIdentity::default()
        }),
        cycle,
        disposed: None,
        box_gap: None,
        box_gap_delivery: None,
        box_check_delivery: None,
    }));
    // The close's bounds are judged before its intent persists, as the
    // command's admission judges them.
    ops::judge_effect_settings(&request, &ctx.settings)?;
    let Request::CloseOwnedResources(owned) = &request else {
        unreachable!("the terminal close is a close-owned-resources request")
    };
    // The close's landing, as the `op` command takes it: the boxes the
    // carried merge proves, completed before the transition.
    crate::effects::owned_landing_with_github(
        &ctx.fleet,
        owned,
        &ctx.settings,
        env,
        ctx.locking,
        tick.clock,
        crate::effects::LandingGithub {
            program: &ctx.gh,
            repositories: Some(repos),
        },
    )?;
    let host = ops::Host::kernel();
    let applied = ops::apply_on(&ctx.fleet, &request, env, ctx.locking, &host)?;
    let effected = crate::effects::run(
        &ctx.fleet,
        &request,
        &applied.report,
        &ctx.settings,
        env,
        ctx.locking,
        tick.clock,
    )?;
    let Some(crate::effects::Effected::Recorded(recorded)) = effected else {
        return Ok((Closed::Open, None, Vec::new()));
    };
    let ops::Report::RecordOutcome(outcome) = &recorded.report else {
        return Ok((Closed::Open, None, Vec::new()));
    };
    let intent = &outcome.intent;
    let observation = intent.observation.clone();
    if intent.open() {
        return Ok((Closed::Open, observation, Vec::new()));
    }
    if intent.outcome == agent_runtime::protocol::Outcome::Confirmed {
        return Ok((
            Closed::Confirmed {
                kept: close_kept(&recorded.report),
            },
            observation,
            Vec::new(),
        ));
    }
    let note = intent
        .observation
        .as_ref()
        .and_then(|o| o.get("note").or_else(|| o.get("cause")))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("failed");
    Ok((Closed::Failed(note.to_owned()), observation, Vec::new()))
}

/// The close's notes the owner is told of: what it left of a merged item's
/// boxes.
fn box_notes(notes: Vec<String>) -> Vec<String> {
    notes
        .into_iter()
        .filter(|note| note.starts_with("boxes-unticked ") || note.starts_with("boxes-comment="))
        .collect()
}

pub fn row_kinds() -> [&'static str; 3] {
    [QUOTA_ROW, TERMINAL_CLOSE_ROW, OWNER_MARK_ROW]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys `issues bulk-get` reads, as the linear package's
    /// `linear_issue_refs refs` answered each one when run.
    #[test]
    fn the_terminal_batch_takes_the_keys_the_tracker_reads() {
        for (key, read) in [
            ("KEN-1", true),
            ("A1-0", true),
            ("ken-12", true),
            ("939b478f-071c-42eb-8dc3-1f9a80f4cc84", true),
            ("HT-2649-review", false),
            ("X-1-review", false),
            ("KEN-T", false),
            ("KEN-", false),
            ("-1", false),
            ("KEN-1x", false),
            ("KEN-1\n", false),
            ("verify-KEN-1-box-1", false),
            ("939B478F-071C-42EB-8DC3-1F9A80F4CC84", false),
            ("939b478f071c42eb8dc31f9a80f4cc84", false),
            ("", false),
        ] {
            assert_eq!(bulk_readable(key), read, "{key:?}");
        }
    }

    /// The receipt's shape: a future or elapsed status
    /// needs its epoch and the matching ISO reset, the others `unavailable`
    /// and no epoch; the last well-formed receipt on stderr is the one;
    /// a future reset holds until its epoch and not from it.
    #[test]
    fn a_quota_receipt_is_read_in_the_clis_shape_and_holds_until_its_reset() {
        let future = r#"{"code":"RATELIMITED","quota":{"limit":"requests","status":"future","reset":"2026-01-01T00:10:00Z","reset_epoch":1767226200}}"#;
        let quota = Quota::of_stderr(&format!("noise\n{future}\n")).unwrap();
        assert_eq!(quota.limit, QuotaLimit::Requests);
        assert!(quota.holds(1767226199));
        assert!(!quota.holds(1767226200));
        let malformed = [
            r#"{"code":"RATELIMITED","quota":{"limit":"requests","status":"future","reset":"2026-01-01T00:10:01Z","reset_epoch":1767226200}}"#,
            r#"{"code":"RATELIMITED","quota":{"limit":"requests","status":"missing","reset":"unavailable","reset_epoch":5}}"#,
            r#"{"code":"RATELIMITED","quota":{"limit":"bytes","status":"missing","reset":"unavailable","reset_epoch":null}}"#,
            r#"{"code":"OTHER","quota":{"limit":"requests","status":"future","reset":"2026-01-01T00:10:00Z","reset_epoch":1767226200}}"#,
        ];
        for text in malformed {
            assert_eq!(Quota::of_stderr(text), None, "{text}");
        }
        let missing = r#"{"code":"RATELIMITED","quota":{"limit":"unknown","status":"missing","reset":"unavailable","reset_epoch":null}}"#;
        let quota = Quota::of_stderr(&format!("{future}\n{missing}\n")).unwrap();
        assert_eq!(quota.status, QuotaStatus::Missing);
        assert!(!quota.holds(0));
        let row: Quota = serde_json::from_str(&quota.row_value()).unwrap();
        assert_eq!(row, quota);
    }

    /// A tracker stamp with fractional seconds reads as its whole second;
    /// a stamp of another shape reads as none.
    #[test]
    fn a_stamp_drops_its_fraction_before_the_epoch_read() {
        assert_eq!(stamp_epoch("2026-01-01T00:00:00.123Z"), Some(1767225600));
        assert_eq!(stamp_epoch("2026-01-01T00:00:00Z"), Some(1767225600));
        assert_eq!(stamp_epoch("2026-01-01"), None);
        assert_eq!(stamp_epoch(""), None);
    }
}
