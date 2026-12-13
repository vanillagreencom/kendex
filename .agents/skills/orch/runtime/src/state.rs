//! Workflow records: the item state
//! `<state-dir>/items/<ITEM>/workflow-state-<ITEM>.json` and the fleet state
//! `<state-dir>/workflow-state-oversee.json`.
//!
//! A record is held as the document the file holds, a `serde_json::Map` in
//! the file's own key order. The typed structs here are read views derived
//! from that document; an operation changes the document by patching named
//! keys, so every key it does not touch keeps its value and its position,
//! and a key it adds appends. No typed struct is ever the serialized form of
//! a file, so no absent optional field is written back as `null`.
//!
//! agent-runtime's `record` module owns the document store: the lock, the
//! atomic replacement, the write check and the refusal of a stamped file.
//! This module owns the read views and the kind a file's name selects.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use agent_runtime::controller::Overseer;
use agent_runtime::controller::transition::target_generation;
use agent_runtime::controller::views::number;
use agent_runtime::intent::{
    EffectOp, Intent, LaunchIdentity, Notice, Obligation, Phase, PrincipalKeys, Role,
};
use agent_runtime::protocol::Outcome;
use agent_runtime::record::{self, Document, FLEET_FILE_NAME, field};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};

/// The folder every item's own folder stands in under the state directory
/// `dir`.
pub fn items_dir(dir: &Path) -> PathBuf {
    dir.join("items")
}

/// The folder of `item`'s own records under the state directory `dir`,
/// `items/<ITEM>`: the record, its lock, its mutex and its temporary files,
/// and nothing of another item or of the fleet, so a confined lane can be
/// granted it alone.
pub fn item_dir(dir: &Path, item: &str) -> PathBuf {
    items_dir(dir).join(item)
}

/// The key the fleet record is kept under: its file stands at the top of
/// the state directory, in no item's folder.
pub const FLEET_KEY: &str = "oversee";

/// The state file for the key `item` under the state directory `dir`:
/// `items/<ITEM>/workflow-state-<ITEM>.json`, and the fleet record for
/// [`FLEET_KEY`], which the overseer's and the controller's turn ends read
/// as their own record.
pub fn item_path(dir: &Path, item: &str) -> PathBuf {
    if item == FLEET_KEY {
        return record::fleet_path(dir);
    }
    item_dir(dir, item).join(format!("workflow-state-{item}.json"))
}

/// The item record's stamp a confined lane's `state remove` writes, an
/// ISO-8601 UTC time, where an unconfined call removes the record: its
/// grants hold the item's own folder, so it can mark the close-out's end
/// but not run it. The close reads a stamp of the lane's current attempt as
/// it reads a removed record.
pub const CLOSED_OUT_AT: &str = "closed_out_at";
pub const CLOSE_OUT_DELIVERY: &str = "close_out_delivery";
pub const CLOSE_OUT_ATTEMPT: &str = "close_out_attempt";
pub const LANE_ATTEMPT_ENV: &str = "KENDEX_LANE_ATTEMPT";
pub(crate) const LAUNCH_ATTEMPT: &str = "launch_attempt";

/// The verified merge workflow writes these members together.
#[derive(Debug, Serialize, Deserialize)]
pub struct CloseOutStamp {
    pub closed_out_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_out_delivery: Option<BoxDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_out_attempt: Option<String>,
}

impl From<u64> for CloseOutStamp {
    fn from(now: u64) -> Self {
        Self {
            closed_out_at: agent_runtime::clock::iso_utc(now),
            close_out_delivery: None,
            close_out_attempt: None,
        }
    }
}

pub(crate) const PHASE_SINCE: &str = "phase_since";

/// The state directory a state file of [`item_path`]'s stands in, its
/// inverse; `None` for a path outside that layout.
pub fn dir_of(path: &Path) -> Option<&Path> {
    let item = item_of(path)?;
    if item == FLEET_KEY {
        return path.parent();
    }
    let folder = path
        .parent()
        .filter(|f| f.file_name() == Some(item.as_ref()))?;
    let items = folder
        .parent()
        .filter(|i| i.file_name() == Some("items".as_ref()))?;
    items.parent()
}

/// The item an item state file's path names, the inverse of [`item_path`];
/// `None` for a path outside that naming.
pub fn item_of(path: &Path) -> Option<&str> {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("workflow-state-"))
        .and_then(|n| n.strip_suffix(".json"))
}

/// The status file a lane writes under its root `root`: every reader in
/// this runtime names the file through this one function.
pub fn status_file(root: &Path, item: &str) -> PathBuf {
    root.join("tmp").join(status_file_name(item))
}

pub(crate) fn status_file_name(item: &str) -> String {
    format!("lane-status-{item}.md")
}

/// The directive id of an owner-directed micro change's item, keyed
/// `directive-<id>`: the hook's item alphabet
/// (`hooks/lane-mail-check.sh` `item_alphabet`) and the mailbox's
/// (`lane-mail` `item-invalid`) admit `A-Za-z0-9._-` alone, so the word and
/// the id join with a hyphen, never a colon. `None` for every other item.
pub fn directive_of(path: &Path) -> Option<&str> {
    item_of(path).and_then(|item| item.strip_prefix("directive-"))
}

/// Which state file a path names. The fleet state has one fixed name; every
/// other `workflow-state-*.json` is an item's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Item,
    Fleet,
}

impl Kind {
    /// The kind the file name selects.
    pub fn of_path(path: &Path) -> Kind {
        if path.file_name().and_then(|n| n.to_str()) == Some(FLEET_FILE_NAME) {
            Kind::Fleet
        } else {
            Kind::Item
        }
    }

    /// The kind's word in a diagnostic.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Fleet => "fleet",
        }
    }
}

/// A state file as read: the document a later write is checked against,
/// and its kind.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub kind: Kind,
    pub doc: Document,
}

impl Snapshot {
    /// The typed read view of the document, refusing `record-shape` on the
    /// first field the view cannot read.
    pub fn view<T: Record>(&self, path: &Path) -> Result<T> {
        T::view(path, &self.doc)
    }

    pub fn into_fleet(self, path: &Path) -> Result<FleetState> {
        let mut doc = self.doc;
        let intents = doc.shift_remove("intents").unwrap_or(Value::Null);
        FleetState::read_with_intents(path, &doc, || {
            Ok(record::decode_field::<Option<_>>(path, "intents", intents)?.unwrap_or_default())
        })
    }

    /// A duty with a narrow intent read still validates every row.
    pub fn into_fleet_matching(
        self,
        path: &Path,
        matches: impl FnMut(&Intent) -> bool,
    ) -> Result<FleetState> {
        FleetState::view_matching(path, &self.doc, matches)
    }
}

/// A typed read view of one kind of state file.
pub trait Record: Sized {
    /// Derive the view from the document, refusing `record-shape` on a
    /// field whose value is not the shape the operations read.
    fn view(path: &Path, doc: &Document) -> Result<Self>;
}

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

/// The kinds a `stages[]` entry carries: `dev` and `review` opened by
/// `new-round-id`, `implement` and `fix` set on a dev stage by
/// `dev-return check`, `validate` written per validation run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StageKind {
    Dev,
    Review,
    Implement,
    Fix,
    Validate,
}

impl StageKind {
    /// The kind's word as the file holds it.
    pub fn word(self) -> &'static str {
        match self {
            StageKind::Dev => "dev",
            StageKind::Review => "review",
            StageKind::Implement => "implement",
            StageKind::Fix => "fix",
            StageKind::Validate => "validate",
        }
    }
}

/// The word `accept-result` and `reconcile-round` close a stage with: the
/// run's verdict, how an admitted run ended without one, or a round its
/// item let end with no change. A request names the word; none is assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StageOutcome {
    Pass,
    Fail,
    /// The run ended by its bound or an unavailable host check.
    NoVerdict,
    /// The run's process went away before a verdict.
    Lost,
    /// The run was stopped before a verdict.
    Stopped,
    /// The round changed nothing, as its item's own text permits, and ran
    /// no check.
    NoChange,
    /// A group that is not the last committed its work and passed it to
    /// the group after it, which owns validation: no acceptance is claimed.
    HandedOver,
    /// The round's run failed only on checks the exception its round began
    /// with excuses; the run keeps its own `fail`.
    PassExcused,
}

impl StageOutcome {
    /// The word as the file holds it.
    pub fn word(self) -> &'static str {
        match self {
            StageOutcome::Pass => "pass",
            StageOutcome::Fail => "fail",
            StageOutcome::NoVerdict => "no-verdict",
            StageOutcome::Lost => "lost",
            StageOutcome::Stopped => "stopped",
            StageOutcome::NoChange => "no-change",
            StageOutcome::HandedOver => "handed-over",
            StageOutcome::PassExcused => "pass-excused",
        }
    }
}

/// Known failures a round may end with, granted by the delegating side
/// when the round begins: the authority and the exact checks excused. A
/// worker cites the exception its round began with and never grants one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exception {
    #[serde(flatten)]
    pub authorization: Authorization,
    pub excused: ExcusedChecks,
}

/// Check names in the order recorded when the round began.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExcusedChecks(Vec<String>);

impl ExcusedChecks {
    pub fn contains(&self, name: &(impl AsRef<str> + ?Sized)) -> bool {
        let name = name.as_ref();
        self.0.iter().any(|check| check == name)
    }

    /// The names joined with commas, as `DEV_VALIDATE_EXCUSED` carries them:
    /// a reader that splits on commas sees a name holding commas as its parts.
    pub(crate) fn csv(&self) -> String {
        self.0.join(",")
    }
}

/// A check name is non-empty and unpadded; the error carries the offending
/// name quoted.
pub fn check_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() || name.trim() != name {
        return Err(format!("{name:?}"));
    }
    Ok(())
}

impl PartialEq for ExcusedChecks {
    fn eq(&self, other: &Self) -> bool {
        // Receipts cite the same set of checks regardless of order or repetition.
        BTreeSet::from_iter(&self.0) == BTreeSet::from_iter(&other.0)
    }
}

impl Eq for ExcusedChecks {}

impl Exception {
    /// The exception a file holds, refused `exception-invalid` where it is
    /// not one.
    pub fn read(path: &Path) -> Result<Exception> {
        let invalid = |cause: String| {
            agent_runtime::Error::refused(
                "exception-invalid",
                &[("path", &path.display().to_string()), ("cause", &cause)],
            )
        };
        let text = fs::read_to_string(path).map_err(|e| invalid(e.kind().to_string()))?;
        let exception: Exception =
            serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))?;
        exception.check().map_err(invalid)?;
        Ok(exception)
    }

    /// An exception excuses at least one check, each a [`check_name`].
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.authorization.id.trim().is_empty() {
            return Err("id=empty".into());
        }
        if self.excused.0.is_empty() {
            return Err("excused=empty".into());
        }
        self.excused
            .0
            .iter()
            .try_for_each(|name| check_name(name))
            .map_err(|name| format!("excused={name}"))
    }
}

/// A round's place among the groups its delegating side runs one after
/// another: group `n` of `of`, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundGroup {
    pub n: u32,
    pub of: u32,
}

/// One `stages[]` entry as read: `{kind, round_id, start, end}` in epoch
/// seconds, `superseded: true` once a later round of the kind opened over
/// it, `run_dir` on a validation run's entry, `outcome` once `accept-result`
/// closed it. A validation run `validate start` owns carries its `proof`
/// and its `job` from before its launch, and its `notice` from its close.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Stage {
    pub kind: StageKind,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub review_range: Option<crate::ops::ScopeRange>,
    #[serde(default)]
    pub delegated_at: Option<u64>,
    #[serde(default)]
    pub round_id: Option<String>,
    pub start: u64,
    #[serde(default)]
    pub end: Option<u64>,
    #[serde(default)]
    pub superseded: Option<bool>,
    #[serde(default)]
    pub run_dir: Option<String>,
    #[serde(default)]
    pub outcome: Option<StageOutcome>,
    #[serde(default)]
    pub proof: Option<Proof>,
    #[serde(default)]
    pub job: Option<ValidateJob>,
    #[serde(default)]
    pub notice: Option<Notice>,
    // Who accepted the step, and the item body revision the round
    // read.
    #[serde(default)]
    pub authorization: Option<Authorization>,
    #[serde(default)]
    pub body_revision: Option<String>,
    #[serde(default)]
    pub checkpoint_base: Option<String>,
    #[serde(default)]
    pub group: Option<RoundGroup>,
    #[serde(default)]
    pub exception: Option<Exception>,
    // The intentional stop a `validate stop` recorded on the open
    // stage before it ended the run's job.
    #[serde(default)]
    pub stop: Option<Stop>,
    // The key of the last start refused before it recorded the run, on an
    // open stage no start has recorded since: a wait that follows the run
    // by its id ends on it, and the admission stays open for the next
    // start under the same id.
    #[serde(default)]
    pub refused: Option<String>,
    // What closed an admitted run its job did not close: the launcher's
    // refusal, or the reconcile's reading of the run.
    #[serde(default)]
    pub cause: Option<crate::ops::RunCause>,
}

/// An intentional stop of a validation run, recorded on its open stage
/// before the job is ended, a record before the effect. A
/// job then read gone closes `stopped`, whatever sentinel its executor wrote
/// for the ending the stop caused; one with no such record closes by its
/// sentinel, or `lost` with none, since no one recorded an intent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub at: u64,
}

/// The stage that began the round, regardless of the kind later recorded on it.
pub(crate) fn round_stage<'a>(stages: &'a [Stage], round_id: &str) -> Option<&'a Stage> {
    stages.iter().find(|stage| {
        stage.kind != StageKind::Validate && stage.round_id.as_deref() == Some(round_id)
    })
}

/// Who accepted a round's step, recorded on its stage at the close:
/// the overseer's acceptance, or the owner's
/// directive a micro change was made under, each by its id. The field is
/// part of the acceptance's identity: a closed stage keeps the one it was
/// closed under, and a request naming another refuses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Authorization {
    pub by: AuthorizedBy,
    pub id: String,
}

/// The two authorities an acceptance records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthorizedBy {
    Overseer,
    OwnerDirective,
}

/// A landing whose outcome the close could not record, given up by an
/// authority with its reason: the one way a close ends a lane over a merge
/// cycle it could not write or merged boxes it could not settle. It names
/// what it gives up, and the close writes it once, as the fleet log's
/// `landing-disposed` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandingDisposal {
    #[serde(flatten)]
    pub authority: Authorization,
    pub reason: String,
    pub of: Disposed,
}

/// Missing proof the close has already read when it asks to end the lane.
/// Its comment has not been attempted at the confirmation transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseBoxGap {
    pub note: String,
    pub comment_at_confirmation: String,
}

/// The held gap's tracker comment, posted only by the close that confirms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BoxGapComment {
    pub(crate) item: String,
    pub(crate) body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxDelivery {
    pub repo: String,
    pub pr: u64,
}

impl BoxDelivery {
    pub fn same_pull(&self, other: &Self) -> bool {
        self.pr == other.pr && self.repo.eq_ignore_ascii_case(&other.repo)
    }
}

/// What a landing's disposal gives up: the merge cycle's record, the merged
/// item's box completion, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Disposed {
    Record,
    Boxes,
    Both,
}

impl Disposed {
    pub fn record(self) -> bool {
        matches!(self, Disposed::Record | Disposed::Both)
    }

    pub fn boxes(self) -> bool {
        matches!(self, Disposed::Boxes | Disposed::Both)
    }
}

/// The item's Completion Summary comment on the tracker, the
/// item's `summary_comment`: the
/// comment's id, the stamp of the acceptance's last post, and the
/// attachments its body carries. The acceptance updates the comment in
/// place by its id; on Linear a comment's attachments are links in its
/// body, so the record keeps them for every update's body to render. A
/// record written with an `origin` word reads without it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryComment {
    pub id: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Rounds whose files the tracker confirmed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_rounds: Vec<String>,
}

/// The draft saved before sending a comment mutation. Its body ends where
/// the tracker CLI will append any uploads. It is stored separately from
/// the posted comment so the comment record stays readable during recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAttachments {
    pub round: String,
    pub body: String,
    pub count: usize,
}

/// One attachment of the summary comment: the link line the tracker CLI
/// appended under the body, as `![name](url)` for an image and
/// `[name](url)` otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub image: bool,
}

/// The validation mode a run records: the project's whole battery, its
/// range command over the changes since a base, or a round deferred to
/// required CI after publication (`orch-runtime validate entry --help`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValidateMode {
    Full,
    Range,
    Ci,
    Docs,
}

impl ValidateMode {
    /// The word as the file and the run's `start` record hold it.
    pub fn word(self) -> &'static str {
        match self {
            ValidateMode::Full => "full",
            ValidateMode::Range => "range",
            ValidateMode::Ci => "ci",
            ValidateMode::Docs => "docs",
        }
    }
}

/// The proof facts of one validation run, written on its stage before the
/// launch: the tree the run validated, the check selection
/// it ran, and the mode the declaration resolved with the cause a wider
/// mode was asked for. A stage closed `pass` with these is a proof row; a
/// `ci` row records CI pending and proves nothing locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    /// The worktree's snapshot tree as the classifier read it, committed
    /// or not; empty where the snapshot could not be written.
    pub tree: String,
    /// The worktree's HEAD when the run started; empty with no commit.
    pub head: String,
    /// The base commit a range or ci run judges from; empty for a full run.
    pub base: String,
    pub mode: ValidateMode,
    /// Why a wider mode than the declaration's narrowest was run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The caller's word: `dev`, `submit` or `restack`.
    pub caller: String,
    /// The command text the run executes, as the run's `cmd` file holds it.
    pub cmd: String,
    pub class: String,
    pub docs_only: bool,
    /// A stable digest of the changed paths the class read, one per line.
    pub paths_hash: String,
    pub scoped: bool,
    /// `all`, `subset`, `battery` or `unreported`, as the selector's preview
    /// or the command's own `validate:` line reports it.
    pub selection: String,
    pub finding_prefix: String,
    pub poll_secs: u64,
    /// The selector's estimate of the run's time, which a warning compares
    /// with and which ends nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_secs: Option<u64>,
    /// The class base a range or scoped run read its class from; absent
    /// for the whole branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_base: Option<String>,
    /// Why a ci request ran locally instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_fallback: Option<String>,
    /// `pull_request` or `merge_group` on a ci row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_event: Option<String>,
    /// The comparison an admitted round's start left its selected suites
    /// over to required merge-group CI under the queue policy, recorded
    /// where that start decided it. A proof read from a run directory,
    /// which the worker can write, never carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_deferred: Option<String>,
    /// The class read fell back to standard: the cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_fallback: Option<String>,
    /// An earlier row answered this run and it ran nothing: the run
    /// directory of the pass it carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused: Option<Reused>,
}

/// The earlier run a start reused in place of running its command
/// (the run log's `pass-run=` line).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Reused {
    PassRun { run_dir: String },
}

/// The detached job a validation run runs in, as job-unit records it:
/// the record's path from before the launcher is asked,
/// then the identity the launcher's record names. `reconcile-round` reads
/// the identity three-valued, never the child's bare pid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidateJob {
    /// The launcher's record, `<run_dir>/runner`.
    pub record: String,
    /// `systemd`, `setsid`, `attached` where the caller's own process runs
    /// it in the foreground, or `none` where the start ran nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// The launcher's runner line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Why the launch was refused, on a stage closed `stopped` by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

/// An item's workflow state: the fields the round operations read. Every
/// other field stays in the document, unread.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemState {
    pub dev_round_id: Option<String>,
    pub review_round_id: Option<String>,
    pub stages: Vec<Stage>,
}

impl ItemState {
    pub(crate) fn accepted_dev(&self) -> Option<(usize, &Stage)> {
        let round = self.dev_round_id.as_deref()?;
        self.stages.iter().enumerate().find(|(_, stage)| {
            matches!(stage.kind, StageKind::Implement | StageKind::Fix)
                && stage.round_id.as_deref() == Some(round)
                && stage.end.is_some()
                && stage.superseded != Some(true)
                && matches!(
                    stage.outcome,
                    Some(StageOutcome::Pass | StageOutcome::PassExcused)
                )
        })
    }
}

impl Record for ItemState {
    fn view(path: &Path, doc: &Document) -> Result<Self> {
        Ok(ItemState {
            dev_round_id: field(path, doc, "dev_round_id")?,
            review_round_id: field(path, doc, "review_round_id")?,
            stages: field(path, doc, "stages")?.unwrap_or_default(),
        })
    }
}

/// A lane record's `status` word, as the launch, `close-lane` and the
/// watch read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaneStatus {
    Preparing,
    Running,
    Stopped,
    Parked,
    Done,
}

impl LaneStatus {
    /// The status word as the file holds it.
    pub fn word(self) -> &'static str {
        match self {
            LaneStatus::Preparing => "preparing",
            LaneStatus::Running => "running",
            LaneStatus::Stopped => "stopped",
            LaneStatus::Parked => "parked",
            LaneStatus::Done => "done",
        }
    }

    /// A lane a launch is still on: `preparing` or `running`. A `stopped`,
    /// `parked` or `done` lane admits a relaunch, the parked one through the
    /// `parked-merged` route, in the same cap.
    pub fn in_flight(self) -> bool {
        match self {
            LaneStatus::Preparing | LaneStatus::Running => true,
            LaneStatus::Stopped | LaneStatus::Parked | LaneStatus::Done => false,
        }
    }

    /// Whether this recorded lane holds an item out of queued dispatch.
    pub(crate) fn holds_queued_launch(self) -> bool {
        self.in_flight() || self == LaneStatus::Parked
    }
}

/// The latest carrying row index for each item. A newer terminal row
/// supersedes an older active row.
pub(crate) fn latest_carrying_rows<'a>(
    rows: impl IntoIterator<Item = impl IntoIterator<Item = &'a str>>,
) -> BTreeMap<&'a str, usize> {
    let mut latest = BTreeMap::new();
    for (index, items) in rows.into_iter().enumerate() {
        latest.extend(items.into_iter().map(|item| (item, index)));
    }
    latest
}

pub(crate) fn lane_item_keys<'a>(
    item: &'a str,
    carried: impl Iterator<Item = &'a str>,
) -> impl Iterator<Item = &'a str> {
    std::iter::once(item).chain(carried)
}

/// A deliberate, finite hold on a lane's slot in the fleet cap:
/// `reason` names why an op wrote it and `until` the ISO 8601 UTC
/// stamp it lapses at. The cap charges the lane while the hold stands, and
/// nothing else about the lane does once its harness is gone; a relaunch,
/// `release-lane` and a confirmed close drop it. Expiry never slides on a
/// read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reservation {
    pub reason: String,
    pub until: String,
}

/// An item a running lane carries beside its own: a candidate whose launch
/// the admission joined to the lane before its review, written with the
/// candidate's tracker and repository as its launch named them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub item: String,
    #[serde(default)]
    pub tracker: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    /// When the join was recorded.
    pub at: String,
    /// The entries of the lane's `touched` set this item holds. An entry
    /// no carried row names is the lane's own, as are entries explicitly
    /// shared with the carrier. `None` where the join could not tell the lane's own
    /// entries from the item's: a row joined before rows named their
    /// entries, or one joined to a lane whose record kept no `touched` set.
    /// Such a row leaves every entry's holder unknown ([`Carried::holds`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_paths: Option<CheckoutProjection>,
    /// The lane's releases (`touched_excluded`) this item's entries cover,
    /// which its join lifted: an unjoin restores each one no other row and
    /// not the lane's own item still needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclusions: Vec<String>,
    /// The `in_scope` entries this join added that the lane's own item did
    /// not name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_scope: Vec<String>,
}

impl Carried {
    pub(crate) fn checkout_paths(&self) -> &[String] {
        self.checkout_paths
            .as_ref()
            .map(CheckoutProjection::include)
            .or(self.paths.as_deref())
            .unwrap_or_default()
    }

    pub(crate) fn checkout_exclusions(&self) -> Vec<String> {
        CheckoutProjection::exclusions(self.checkout_paths.as_ref(), &self.exclusions)
    }

    pub(crate) fn align_paths(
        &mut self,
        include: &[String],
        scope: &[String],
        checkout: NarrowedPaths,
    ) {
        if let Some(paths) = &mut self.paths {
            LanePaths::align(paths, include);
        }
        self.checkout_paths = CheckoutProjection::of(
            self.paths.as_deref().unwrap_or_default(),
            &self.exclusions,
            checkout,
        );
        LanePaths::align(&mut self.in_scope, scope);
    }

    /// Whether the row holds `entry`, as the set records it: `None` where
    /// the row names no entries, so its holding is unknown and every
    /// judgement over the lane's holders refuses rather than reads it empty.
    pub fn holds(&self, entry: &str) -> Option<bool> {
        self.paths
            .as_ref()
            .map(|paths| LanePaths::contains(paths, entry))
    }
}

/// The checkout edit bound, with releases when the lane has any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarrowedPaths {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// Physical grants and releases that differ from the lane's identities.
/// Older records store only the physical includes as an array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CheckoutProjection {
    Include(Vec<String>),
    Bound(NarrowedPaths),
}

impl CheckoutProjection {
    pub(crate) fn include(&self) -> &[String] {
        match self {
            Self::Include(paths) => paths,
            Self::Bound(paths) => &paths.include,
        }
    }

    fn exclusions(projection: Option<&Self>, recorded: &[String]) -> Vec<String> {
        match projection {
            Some(Self::Bound(paths)) => paths.exclude.clone(),
            Some(Self::Include(_)) | None => recorded.to_vec(),
        }
    }

    fn of(include: &[String], exclude: &[String], checkout: NarrowedPaths) -> Option<Self> {
        if exclude != checkout.exclude {
            Some(Self::Bound(checkout))
        } else if include != checkout.include {
            Some(Self::Include(checkout.include))
        } else {
            None
        }
    }
}

/// The two persisted arrays of a lane's path set. An empty exclusion
/// array marks a narrowed set, even if the included paths are also empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanePaths {
    #[serde(rename = "touched", default, skip_serializing_if = "Option::is_none")]
    include: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "touched_excluded"
    )]
    exclude: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "touched_checkout"
    )]
    checkout: Option<CheckoutProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused_path_ask: Option<RefusedPathAsk>,
    #[serde(default, skip_serializing_if = "SharedPaths::is_empty")]
    carrier_shared: SharedPaths,
    /// The possible paths of an unresolved legacy Location list. They
    /// prevent a conflicting grant and supply no edit permission.
    #[serde(skip)]
    unresolved: Vec<String>,
}

/// Carrier ownership that cannot be inferred once a carried row names
/// the same path. All other carrier entries remain implicit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SharedPaths {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touched: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkout: Vec<String>,
}

impl SharedPaths {
    fn is_empty(&self) -> bool {
        self.touched.is_empty() && self.in_scope.is_empty() && self.checkout.is_empty()
    }
}

pub(crate) const PATHS_ADMITTED_AT: &str = "paths_admitted_at";
pub(crate) const REFUSED_PATH_ASK: &str = "refused_path_ask";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RefusedPathAsk {
    pub paths: Vec<String>,
    pub in_scope: Vec<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum PathInput {
    Location,
    Brief,
    Stored,
    Request,
    Release,
    Git,
}

impl LanePaths {
    pub(crate) const SKILLS: &str = "skills";
    pub(crate) const RENDERS: &str = ".agents/skills";

    /// The directory marker is for the tier and the edit bound.
    pub(crate) fn name(path: &str) -> &str {
        path.trim_end_matches('/')
    }

    pub(crate) fn contains(paths: &[String], path: &str) -> bool {
        paths
            .iter()
            .any(|entry| Self::name(entry) == Self::name(path))
    }

    fn within(root: &str, path: &str) -> bool {
        path == root
            || path
                .strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    pub(crate) fn covers(scope: &str, path: &str) -> bool {
        let (scope, path) = (Self::name(scope), Self::name(path));
        Self::within(scope, path)
            // The physical parent still covers the render subtree whose
            // identity is recorded under the source catalog.
            || (scope == ".agents" && Self::within(Self::SKILLS, path))
    }

    pub(crate) fn checkout_exclusions(paths: &[String]) -> Vec<String> {
        let paths = paths.iter().filter(|path| Self::repository_relative(path));
        Self::combine(paths.clone().cloned().chain(paths.filter_map(|path| {
            if Self::name(path) == ".agents" {
                Some(format!("{}/", Self::SKILLS))
            } else {
                Self::render(path)
            }
        })))
    }

    pub(crate) fn render(path: &str) -> Option<String> {
        Self::within(Self::SKILLS, path)
            .then(|| format!("{}{}", Self::RENDERS, &path[Self::SKILLS.len()..]))
    }

    pub(crate) fn canonical(path: &str) -> String {
        if Self::within(Self::RENDERS, path) {
            format!("{}{}", Self::SKILLS, &path[Self::RENDERS.len()..])
        } else {
            path.to_owned()
        }
    }

    pub(crate) fn identities(paths: &[String]) -> Vec<String> {
        Self::combine(paths.iter().map(|path| Self::canonical(path)))
    }

    pub(crate) fn align(paths: &mut [String], entries: &[String]) {
        for path in paths {
            if let Some(entry) = entries
                .iter()
                .find(|entry| Self::name(entry) == Self::name(path))
            {
                path.clone_from(entry);
            }
        }
    }

    pub(crate) fn physical_covers(scope: &str, path: &str) -> bool {
        Self::within(Self::name(scope), Self::name(path))
    }

    pub(crate) fn is_legacy_list(path: &str) -> bool {
        Self::brace_list(path).is_ok_and(|list| list.is_some())
    }

    fn repository_relative(path: &str) -> bool {
        let mut parts = path.split('/').filter(|part| !matches!(*part, "" | "."));
        !path.starts_with('/')
            && !path.contains(['\0', '\n', '\r'])
            && parts
                .next()
                .is_some_and(|part| part != ".." && !part.starts_with('-'))
            && !parts.any(|part| part == "..")
    }

    /// The names an existing edit bound authorizes for a canonical entry.
    pub(crate) fn project(path: &str, checkout: &[String], excluded: &[String]) -> Vec<String> {
        std::iter::once(path.to_owned())
            .chain(Self::render(path))
            .filter(|name| {
                checkout.iter().any(|scope| {
                    Self::physical_covers(scope, name)
                        && !Self::excluded(scope, name, excluded, Self::physical_covers)
                })
            })
            .collect()
    }

    /// A checkout release removes the shared hold only when neither
    /// physical spelling is still granted.
    pub(crate) fn canonical_exclusions(
        include: &[String],
        checkout: &NarrowedPaths,
    ) -> Vec<String> {
        Self::identities(&checkout.exclude)
            .into_iter()
            .filter(|path| {
                include.iter().any(|entry| Self::covers(entry, path))
                    && Self::project(path, &checkout.include, &checkout.exclude).is_empty()
            })
            .collect()
    }

    /// A narrower include can reopen part of a general release.
    pub(crate) fn excluded(
        entry: &str,
        file: &str,
        exclusions: &[String],
        covers: fn(&str, &str) -> bool,
    ) -> bool {
        exclusions.iter().any(|excluded| {
            covers(excluded, file) && (!covers(excluded, entry) || covers(entry, excluded))
        })
    }

    /// Union by identity, retaining an explicit directory marker.
    pub(crate) fn combine(paths: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut entries = BTreeMap::new();
        for path in paths {
            let name = Self::name(&path).to_owned();
            entries
                .entry(name)
                .and_modify(|entry: &mut String| {
                    if path.ends_with('/') {
                        entry.clone_from(&path);
                    }
                })
                .or_insert(path);
        }
        let mut entries: Vec<_> = entries.into_values().collect();
        entries.sort_unstable();
        entries
    }

    pub(crate) fn read(
        paths: &[String],
        root: Option<&Path>,
        input: PathInput,
    ) -> std::result::Result<Vec<String>, String> {
        Ok(Self::identities(&Self::read_checkout(paths, root, input)?))
    }

    pub(crate) fn read_one(
        path: &str,
        root: Option<&Path>,
        input: PathInput,
    ) -> std::result::Result<Vec<String>, String> {
        Ok(Self::identities(&Self::read_checkout_one(
            path, root, input,
        )?))
    }

    pub(crate) fn read_checkout(
        paths: &[String],
        root: Option<&Path>,
        input: PathInput,
    ) -> std::result::Result<Vec<String>, String> {
        let mut read = Vec::new();
        for path in paths {
            read.extend(Self::read_checkout_one(path, root, input)?);
        }
        Ok(Self::combine(read))
    }

    pub(crate) fn read_checkout_one(
        path: &str,
        root: Option<&Path>,
        input: PathInput,
    ) -> std::result::Result<Vec<String>, String> {
        let refuse = |cause| format!("{cause} path={path:?}");
        let expanded = match input {
            PathInput::Location | PathInput::Brief => match Self::brace_list(path) {
                Ok(list) => list,
                Err(()) if matches!(input, PathInput::Brief) => return Ok(Vec::new()),
                Err(()) => return Err(refuse("path-brace-pattern")),
            },
            // A stored comma list can be a literal Git filename. Keep
            // the original entry as the owner and the edit permission.
            PathInput::Stored => None,
            PathInput::Release => Self::brace_list(path).unwrap_or(None),
            PathInput::Request if Self::is_legacy_list(path) => {
                return Err(refuse("path-brace-ambiguous"));
            }
            PathInput::Request | PathInput::Git => None,
        };
        let paths = expanded.unwrap_or_else(|| vec![path.to_owned()]);
        paths
            .into_iter()
            .map(|name| {
                if !Self::repository_relative(&name) {
                    if matches!(input, PathInput::Stored) {
                        return Ok(name);
                    }
                    return Err(refuse("path-not-relative"));
                }
                let mut directory = name.ends_with('/');
                let mut parts: Vec<_> = name
                    .split('/')
                    .filter(|part| !matches!(*part, "" | "."))
                    .collect();
                if matches!(input, PathInput::Location | PathInput::Brief)
                    && let Some(wild) = parts.iter().position(|part| part.contains(['*', '?']))
                {
                    if wild == 0 {
                        return Err(refuse("path-wildcard-root"));
                    }
                    parts.truncate(wild);
                    directory = true;
                }
                let physical = parts.join("/");
                directory |= matches!(physical.as_str(), Self::SKILLS | Self::RENDERS)
                    || root.is_some_and(|root| {
                        fs::symlink_metadata(root.join(&physical))
                            .is_ok_and(|metadata| metadata.is_dir())
                    });
                Ok(if directory {
                    format!("{physical}/")
                } else {
                    physical
                })
            })
            .collect()
    }

    /// Location accepts one non-nested comma list. A brace component
    /// without a comma, such as `{id}`, is a literal path component.
    fn brace_list(path: &str) -> std::result::Result<Option<Vec<String>>, ()> {
        if !path.contains(',') || !path.contains(['{', '}']) {
            return Ok(None);
        }
        let (prefix, rest) = path.split_once('{').ok_or(())?;
        let (alternatives, suffix) = rest.split_once('}').ok_or(())?;
        if !alternatives.contains(',') {
            return Ok(None);
        }
        if [prefix, alternatives, suffix]
            .iter()
            .any(|part| part.contains(['{', '}']))
        {
            return Err(());
        }
        alternatives
            .split(',')
            .map(|part| {
                if part.is_empty() || part.chars().any(char::is_whitespace) {
                    return Err(());
                }
                Ok(format!("{prefix}{part}{suffix}"))
            })
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Some)
    }
}

fn lane_paths<'de, D>(deserializer: D) -> std::result::Result<Option<LanePaths>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // Deserialize the group before deciding whether it is absent. An
    // optional flattened group can otherwise turn a bad field into None.
    let paths = LanePaths::deserialize(deserializer)?;
    Ok((paths.include.is_some()
        || paths.exclude.is_some()
        || paths.checkout.is_some()
        || paths.refused_path_ask.is_some()
        || !paths.carrier_shared.is_empty())
    .then_some(paths))
}

/// One `lanes[]` record as read. The named fields are the ones the lane
/// operations read or write; `extra` carries the rest for a report. Only
/// `item` and `status` are required, the two every reader selects on; a
/// record a hand wrote may lack any other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Lane {
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The home the lane's last confirmed local launch ran its sessions
    /// under, as that launch prepared it; a relaunch reads the bound
    /// session there. A record without it relaunches under its account,
    /// else under the home a fresh launch picks (`relaunch_route`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// That launch named no home: an accountless Claude launch on its
    /// implicit default config dir, which a resume repeats.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_implicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_root: Option<String>,
    /// The launch recorded the root its host named. The host and the
    /// control checkout can use the same path in separate filesystems.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mail_root_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The model class the lane's assignment runs at and the reason
    /// stated for it, written by every launch: a relaunch naming neither
    /// keeps them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ModelClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_missed: Option<ClassMiss>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_at: Option<String>,
    pub status: LaneStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_cap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchIdentity>,
    /// The local Claude launch's last pre-existing session row position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_rows_at_launch: Option<usize>,
    /// The lane's harness runs under its provider and no process here; a
    /// pane `launch` names is only a window a person watches it through.
    /// Read through
    /// [`Lane::viewer`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub viewer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<Reservation>,
    /// The lane ships no repository change: on this machine its confinement
    /// binds its checkout read-only bar the checkout's `tmp` scratch, and on
    /// an ssh host only `record-push` refuses its push. A relaunch keeps the
    /// record's, set or not, whatever its request names; a launch over a
    /// `done` record takes its request's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The path set admitted for the lane, with releases in
    /// `touched_excluded`. Entries are sorted and unique.
    /// The set is empty where a `read_only` launch is judged,
    /// which writes none of them. A relaunch keeps the record's set, scope,
    /// `read_only`, Ancestor gate and tier, and the set meets the holders
    /// standing now as a running lane's added path does. `None` on a record
    /// written with no judgement.
    #[serde(
        flatten,
        deserialize_with = "lane_paths",
        skip_serializing_if = "Option::is_none"
    )]
    pub touched: Option<LanePaths>,
    /// The paths the launch named in scope: a file the brief names as an
    /// append-only addition, left out of the overlap judgement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_scope: Option<Vec<String>>,
    /// The items the admission joined to this running lane, each delivered
    /// with the lane's branch beside `item`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<Carried>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Serialize for Lane {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Lane {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let mut lane = Self::deserialize(deserializer)?;
        lane.normalize_paths().map_err(serde::de::Error::custom)?;
        Ok(lane)
    }
}

// The one reading of a lane's channel the runtime makes.
impl Lane {
    fn normalize_paths(&mut self) -> std::result::Result<(), String> {
        let normalize = |paths: &[String]| LanePaths::read(paths, None, PathInput::Stored);
        let normalize_checkout = |paths: &[String]| {
            let mut paths = LanePaths::read_checkout(paths, None, PathInput::Stored)?;
            paths.retain(|path| LanePaths::repository_relative(path));
            Ok(paths)
        };
        let mut shared = self.shared_paths().clone();
        // Compare raw spellings before normalizing. A name outside the
        // known carried rows used to be the carrier's implicit entry.
        let carry = self.carried.iter().filter_map(|row| row.paths.as_deref());
        if self.carried.iter().all(|row| row.paths.is_some()) {
            shared.touched =
                recover_shared(self.touched_paths(), carry, shared.touched, normalize)?;
            if self
                .touched
                .as_ref()
                .is_none_or(|paths| paths.checkout.is_none())
            {
                shared.checkout = recover_shared(
                    self.touched_paths(),
                    self.carried.iter().map(Carried::checkout_paths),
                    shared.checkout,
                    normalize_checkout,
                )?;
            }
        }
        shared.in_scope = recover_shared(
            self.in_scope.as_deref(),
            self.carried.iter().map(|row| row.in_scope.as_slice()),
            shared.in_scope,
            normalize,
        )?;
        shared.checkout = normalize_checkout(&shared.checkout)?;
        if let Some(touched) = &mut self.touched {
            let checkout = normalize_checkout(
                touched
                    .checkout
                    .as_ref()
                    .map(CheckoutProjection::include)
                    .or(touched.include.as_deref())
                    .unwrap_or_default(),
            )?;
            let checkout = NarrowedPaths {
                include: checkout,
                exclude: normalize_checkout(&CheckoutProjection::exclusions(
                    touched.checkout.as_ref(),
                    touched.exclude.as_deref().unwrap_or_default(),
                ))?,
            };
            touched.include = touched.include.as_deref().map(normalize).transpose()?;
            let include = touched.include.as_deref().unwrap_or_default();
            if touched.exclude.is_some() {
                touched.exclude = Some(LanePaths::canonical_exclusions(include, &checkout));
            }
            let exclude = touched.exclude.as_deref().unwrap_or_default();
            touched.checkout = CheckoutProjection::of(include, exclude, checkout);
            touched.unresolved = LanePaths::combine(
                include
                    .iter()
                    .filter(|path| {
                        LanePaths::is_legacy_list(path)
                            && !LanePaths::excluded(path, path, exclude, LanePaths::covers)
                    })
                    .filter_map(|path| LanePaths::read_one(path, None, PathInput::Release).ok())
                    .flatten(),
            );
        }
        self.set_shared_paths(shared);
        self.in_scope = self.in_scope.as_deref().map(normalize).transpose()?;
        let entries = self
            .touched
            .as_ref()
            .and_then(|paths| paths.include.as_deref())
            .unwrap_or_default();
        for row in &mut self.carried {
            let checkout = normalize_checkout(row.checkout_paths())?;
            let checkout_exclude = normalize_checkout(&row.checkout_exclusions())?;
            row.paths = row.paths.as_deref().map(normalize).transpose()?;
            row.exclusions = normalize(&row.exclusions)?;
            row.in_scope = normalize(&row.in_scope)?;
            row.align_paths(
                entries,
                self.in_scope.as_deref().unwrap_or_default(),
                NarrowedPaths {
                    include: checkout,
                    exclude: checkout_exclude,
                },
            );
        }
        if let Some(Value::Object(stamps)) = self.extra.get_mut(PATHS_ADMITTED_AT) {
            let mut names = Map::new();
            for (path, stamp) in std::mem::take(stamps) {
                for path in LanePaths::read_one(&path, None, PathInput::Stored)? {
                    let name = LanePaths::name(&path).to_owned();
                    match names.entry(name) {
                        serde_json::map::Entry::Vacant(entry) => {
                            entry.insert(stamp.clone());
                        }
                        serde_json::map::Entry::Occupied(mut entry) => {
                            // Leave malformed data visible to the typed
                            // publication reader even on an alias collision.
                            if entry.get().as_u64().is_some_and(|previous| {
                                stamp.as_u64().is_none_or(|now| now > previous)
                            }) {
                                entry.insert(stamp.clone());
                            }
                        }
                    }
                }
            }
            *stamps = names;
        }
        Ok(())
    }

    pub(crate) fn shared_paths(&self) -> &SharedPaths {
        static EMPTY: SharedPaths = SharedPaths {
            touched: Vec::new(),
            in_scope: Vec::new(),
            checkout: Vec::new(),
        };
        self.touched
            .as_ref()
            .map_or(&EMPTY, |paths| &paths.carrier_shared)
    }

    fn set_shared_paths(&mut self, shared: SharedPaths) {
        if let Some(touched) = &mut self.touched {
            touched.carrier_shared = shared;
        } else if !shared.is_empty() {
            self.touched = Some(LanePaths {
                include: None,
                exclude: None,
                checkout: None,
                refused_path_ask: None,
                carrier_shared: shared,
                unresolved: Vec::new(),
            });
        }
    }

    pub(crate) fn write_shared_paths(doc: &mut Document, shared: &SharedPaths) -> Result<()> {
        if shared.is_empty() {
            record::delete(doc, "carrier_shared");
        } else {
            record::set(doc, "carrier_shared", serde_json::to_value(shared)?);
        }
        Ok(())
    }

    /// Write the whole path group before editing individual members, so a
    /// later read never infers ownership from partially migrated spellings.
    pub(crate) fn migrate_paths(&self, doc: &mut Document) -> Result<()> {
        for (key, paths) in [
            ("touched", self.touched_paths()),
            (TOUCHED_EXCLUDED, self.touched_excluded()),
            ("in_scope", self.in_scope.as_deref()),
        ] {
            if let Some(paths) = paths {
                record::set(doc, key, serde_json::to_value(paths)?);
            }
        }
        if !self.carried.is_empty() {
            record::set(doc, "carried", serde_json::to_value(&self.carried)?);
        }
        if let Some(stamps) = self.extra.get(PATHS_ADMITTED_AT) {
            record::set(doc, PATHS_ADMITTED_AT, stamps.clone());
        }
        if let Some(include) = self.touched_paths() {
            Self::write_checkout_paths(
                doc,
                include,
                self.touched_excluded().unwrap_or_default(),
                self.checkout_bound(),
            )?;
        }
        Self::write_shared_paths(doc, self.shared_paths())
    }

    pub(crate) fn checkout_paths(&self) -> &[String] {
        self.touched
            .as_ref()
            .and_then(|paths| paths.checkout.as_ref().map(CheckoutProjection::include))
            .or(self.touched_paths())
            .unwrap_or_default()
    }

    pub(crate) fn write_checkout_paths(
        doc: &mut Document,
        include: &[String],
        exclude: &[String],
        checkout: NarrowedPaths,
    ) -> Result<()> {
        if let Some(checkout) = CheckoutProjection::of(include, exclude, checkout) {
            record::set(doc, "touched_checkout", serde_json::to_value(checkout)?);
        } else {
            record::delete(doc, "touched_checkout");
        }
        Ok(())
    }

    pub(crate) fn own_path(&self, path: &str) -> bool {
        LanePaths::contains(&self.shared_paths().touched, path)
            || self
                .carried
                .iter()
                .all(|row| row.holds(path) == Some(false))
    }

    pub(crate) fn launch_attempt(&self) -> Option<&str> {
        self.extra.get(LAUNCH_ATTEMPT)?.as_str()
    }

    /// The checkout edit bound for a brief or directive. It uses physical
    /// paths so a dev round can compare them with its repository edits.
    /// Read-only and unbounded lanes get no line ([`UNBOUNDED`]).
    pub fn admitted_line(&self) -> Option<String> {
        self.admitted_paths()?;
        let set = match self.narrowed_paths() {
            Some(narrowed) => serde_json::json!(narrowed),
            None => serde_json::json!(self.checkout_paths()),
        };
        Some(format!("Admitted paths: {set}"))
    }

    pub(crate) fn narrowed_paths(&self) -> Option<NarrowedPaths> {
        self.admitted_paths()?;
        self.touched_excluded()?;
        Some(self.checkout_bound())
    }

    pub(crate) fn checkout_bound(&self) -> NarrowedPaths {
        NarrowedPaths {
            include: self.checkout_paths().to_vec(),
            exclude: CheckoutProjection::exclusions(
                self.touched
                    .as_ref()
                    .and_then(|paths| paths.checkout.as_ref()),
                self.touched_excluded().unwrap_or_default(),
            ),
        }
    }

    pub(crate) fn unresolved_paths(&self) -> &[String] {
        self.touched
            .as_ref()
            .map_or(&[], |paths| paths.unresolved.as_slice())
    }

    /// The decoded exclusions. An empty array still marks a narrowed set.
    pub(crate) fn touched_excluded(&self) -> Option<&[String]> {
        self.touched.as_ref()?.exclude.as_deref()
    }

    pub(crate) fn touched_paths(&self) -> Option<&[String]> {
        self.touched.as_ref()?.include.as_deref()
    }

    pub(crate) fn refused_path_ask(&self) -> Option<&RefusedPathAsk> {
        self.touched.as_ref()?.refused_path_ask.as_ref()
    }

    pub(crate) fn admitted_paths(&self) -> Option<&[String]> {
        if self.extra.get(UNBOUNDED).and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let paths = self.touched_paths()?;
        if self.read_only || (paths.is_empty() && self.touched_excluded().is_none()) {
            return None;
        }
        Some(paths)
    }

    /// The [`RESTART_CLOSED`] close that left this lane stopped with no
    /// successor launch, by its intent id; none while a launch is on the
    /// lane, whose outcome settles the mark.
    pub fn restart_closed(&self) -> Option<&str> {
        if self.status != LaneStatus::Stopped {
            return None;
        }
        self.extra.get(RESTART_CLOSED).and_then(Value::as_str)
    }

    /// Whether the lane delivers `item`: its own, or one joined to it.
    pub fn carries(&self, item: &str) -> bool {
        self.item_keys().any(|key| key == item)
    }

    pub(crate) fn item_keys(&self) -> impl Iterator<Item = &str> {
        lane_item_keys(&self.item, self.carried.iter().map(|row| row.item.as_str()))
    }

    /// Whether the lane runs in a Claude cloud session, reached through a
    /// directive send and no mailbox: its kind or host is the cloud kind.
    pub fn session_channel(&self) -> bool {
        let cloud = Some(crate::ops::CLOUD_KIND);
        self.kind.as_deref() == cloud || self.host.as_deref() == cloud
    }

    /// The provider holding the lane's mailbox: its recorded host, where it
    /// names one other than this machine and the lane has a mailbox at all.
    pub fn mail_host(&self) -> Option<&str> {
        self.host
            .as_deref()
            .filter(|h| *h != "local" && !self.session_channel())
    }

    /// Whether the lane's harness runs under its provider and no process
    /// here. A pane the record names is then only a tmux window a person
    /// watches it through: nothing read in it, its foreground or its
    /// screen, is the lane's, since a tmux hook respawns it while a person
    /// watches.
    pub fn viewer(&self) -> bool {
        self.viewer
    }

    /// Whether the close ends the lane through its window before its
    /// provider's stop: a hosted Copilot CLI lane whose recorded window is
    /// this machine's, no viewer's, so its recorded identity is the window's
    /// ssh client. Copilot writes its session totals on `/exit`, which the
    /// close's effect types there; the provider's stop would end the
    /// client, and with it that window, first.
    pub fn exits_in_window(&self) -> bool {
        self.harness.as_deref() == Some("copilot")
            && self.provider_hosted()
            && !self.viewer()
            && self.launch.as_ref().is_some_and(|l| l.pane.is_some())
    }

    /// Whether the lane's sandbox is a provider's, which the provider's own
    /// close ends: a record naming a host that is not the cloud kind.
    pub fn provider_hosted(&self) -> bool {
        self.host.as_deref().is_some_and(|h| !h.is_empty())
            && self.kind.as_deref() != Some(crate::ops::CLOUD_KIND)
    }

    /// Whether the lane's last pause is a park: its sandbox was stopped with
    /// its disk kept, and no launch has brought it back for certain since.
    pub fn parked_last(&self) -> bool {
        self.extra
            .get("pauses")
            .and_then(Value::as_array)
            .and_then(|pauses| pauses.last())
            .and_then(|pause| pause.get("cause"))
            .and_then(Value::as_str)
            == Some("parked")
    }

    /// Whether a failed relaunch left the previous park's mailbox reading
    /// valid. A launch that may have started or replaced that sandbox
    /// keeps the sandbox charge and needs a new close reading.
    pub fn park_unresumed(&self) -> bool {
        self.status == LaneStatus::Stopped
            && self.parked_last()
            && self.extra.get(SANDBOX).and_then(Value::as_str) != Some(STANDING)
    }

    /// What a close reads of the lane's box before the provider's close
    /// takes its sandbox: the one judgement the close's ask read and its
    /// last-mail read both take ([`CloseMail`]).
    pub fn close_mail(&self) -> CloseMail {
        if self.status == LaneStatus::Parked || self.park_unresumed() || self.launch_unstarted() {
            CloseMail::Unread
        } else if self.extra.contains_key(PARK_OWED) {
            CloseMail::AsksOnly
        } else {
            CloseMail::Read
        }
    }

    /// Whether the lane is a `stopped` record whose first launch's create
    /// the provider acknowledged and which failed before it asked for its
    /// harness's start ([`UNSTARTED`]). A legacy provider's close skips the
    /// mailbox. A provider with admission must prove the sandbox's ownership
    /// and start history, including where this mark cleared the pending root.
    pub fn launch_unstarted(&self) -> bool {
        self.status == LaneStatus::Stopped
            && self.extra.get(UNSTARTED).and_then(Value::as_bool) == Some(true)
    }

    /// The launch's own record can identify a pending mail root, but only
    /// the provider can tell what its sandbox was used for.
    pub(crate) fn pending_host_ownership(&self) -> bool {
        self.mail_host().is_some_and(|host| !host.is_empty())
            && matches!(self.status, LaneStatus::Preparing | LaneStatus::Stopped)
            && !self.park_unresumed()
            && !self.mail_root_confirmed
            && (crate::watch::hosted::root_pending(self)
                || (self.mail_root.is_none() && self.launch_unstarted()))
    }
}

fn recover_shared<'a>(
    total: Option<&[String]>,
    rows: impl Iterator<Item = &'a [String]>,
    shared: Vec<String>,
    read: impl Fn(&[String]) -> std::result::Result<Vec<String>, String>,
) -> std::result::Result<Vec<String>, String> {
    let raw_carried: BTreeSet<_> = rows.flatten().collect();
    let named = read(
        &raw_carried
            .iter()
            .map(|path| (*path).clone())
            .collect::<Vec<_>>(),
    )?;
    let mut own = read(&shared)?;
    own.extend(read(
        &total
            .into_iter()
            .flatten()
            .filter(|path| !raw_carried.contains(path))
            .cloned()
            .collect::<Vec<_>>(),
    )?);
    own.retain(|path| LanePaths::contains(&named, path));
    Ok(LanePaths::combine(own))
}

/// What a close reads of a hosted lane's box before the provider's close
/// takes its sandbox ([`Lane::close_mail`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseMail {
    /// Its asks, an unanswered one refusing the close of an open item, and
    /// its mail past the watch's cursor.
    Read,
    /// Its asks alone: a record that owes a park ([`PARK_OWED`]). The
    /// park's sandbox stop failed, so the sandbox stands and an ask still
    /// unanswered reads; its mail past the cursor is the park's, which read
    /// it when the mark was written.
    AsksOnly,
    /// Nothing. A parked record and a failed relaunch from a park
    /// ([`Lane::park_unresumed`]) have a sandbox the park stopped, which
    /// answers no read and holds nothing the park did not read. A record no
    /// session ran under ([`Lane::launch_unstarted`]) has no box.
    Unread,
}

/// What the tracker judged the lane's item: shipped, or ended any other
/// way. The judge stays the tracker package's; the close op takes its
/// verdict as evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalVerdict {
    Completed,
    Canceled,
}

/// What authorizes a close to end a lane's harness, recorded on the close
/// intent so its outcome moves the record the way that ground allows.
/// `exited` and `terminal` end the lane as done;
/// `no-landing` retires the attempt alone and keeps the item's work and
/// history, the lane reading `stopped`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ground", rename_all = "kebab-case")]
pub enum CloseGround {
    /// The recorded harness read gone when the close was asked: there is
    /// nothing live to protect.
    Exited,
    /// The tracker read the item terminal; `source` names the read.
    Terminal {
        verdict: TerminalVerdict,
        source: String,
    },
    /// An explicit disposition: the attempt ends with no landing while the
    /// item stays open, on idle-or-gone proof of its harness, or, under
    /// `interrupt`, with the harness stopped mid-turn: the session it runs
    /// is unusable (a model switch), so its idle proof is not asked for.
    /// `source` names who recorded it.
    NoLanding {
        reason: String,
        source: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        interrupt: bool,
        /// The judged park whose sandbox stop follows this close: the park
        /// stays owed on the lane until that stop confirms.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        park: Option<crate::ops::OwedPark>,
    },
    /// The close judged the lane ended while its item stays open: its merge
    /// cycle stands and its work is over (its worktree gone, or its item
    /// closed out: the record removed, or, for a confined lane, stamped
    /// `closed_out_at` at its current attempt), or its host kind declares no
    /// stop this machine can make (a cloud session). The lane ends done
    /// whatever its harness reads, the item's files kept. `source` names the
    /// reading; [`HOST_ABSENT`] is the one that ends an item its tracker
    /// ended, whose sandbox its provider no longer holds: its files leave
    /// and no provider close is asked.
    Ended { source: String },
    /// Retry provider teardown on exactly the settled attempt.
    DoneCleanup { target: DoneSandbox },
}

/// The record whose provider disk a previous close left standing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoneSandbox {
    host: String,
    repo: Option<String>,
    session_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_attempt: Option<String>,
    launch: Option<agent_runtime::intent::LaunchIdentity>,
    read_only: bool,
}

impl DoneSandbox {
    pub(crate) fn read(lane: &Lane) -> Option<Self> {
        if lane.status != LaneStatus::Done || !lane.provider_hosted() {
            return None;
        }
        let host = lane.host.as_deref().filter(|host| *host != "local")?;
        Some(Self {
            host: host.to_owned(),
            repo: lane.repo.clone(),
            session_since: lane.session_since.clone(),
            launch_attempt: lane.launch_attempt().map(str::to_owned),
            launch: lane.launch.clone(),
            read_only: lane.read_only,
        })
    }

    pub(crate) fn matches(&self, lane: &Lane) -> bool {
        Self::read(lane).as_ref() == Some(self)
    }
}

/// The [`CloseGround::Ended`] source of a terminal close whose provider
/// lists no sandbox for the item.
pub const HOST_ABSENT: &str = "host-absent";

/// A sandbox charge that a failed launch or no-landing close leaves.
/// After a park an unresolved provider call can leave a replacement disk
/// standing. The charge stays until a confirmed close, park or launch.
pub const SANDBOX: &str = "sandbox";
pub const STANDING: &str = "standing";

pub(crate) const HOST_START: &str = "host-start";
pub(crate) const HOST_CREATE: &str = "host-create";
pub(crate) const HOST_EXEC: &str = "host-exec";

/// A hosted launch records these phases only after the provider handed off
/// its sandbox. The phase survives even if reconciliation replaces the
/// launcher's observation.
pub(crate) fn hosted_handoff(phase: &Phase) -> bool {
    phase.opened().is_some()
        || matches!(phase, Phase::Opening { .. })
        || matches!(phase, Phase::Preparing { step, .. } if step == HOST_EXEC)
}

/// The lane field `true` on a hosted record whose first launch's create the
/// provider acknowledged, a launch that then failed before it asked for its
/// harness's start ([`HARNESS_UNSTARTED`]); that failure also empties the
/// pending `mail_root`. A relaunch's preparation removes it, so no later
/// launch, confirmed or failed, inherits it.
pub const UNSTARTED: &str = "unstarted";

/// The launch outcome's member `true` where a first hosted launch's create
/// was acknowledged and the launch failed before it asked for its
/// harness's start. A launch held with a step's answer lost, which a close
/// settles `failed`, carries none.
pub const HARNESS_UNSTARTED: &str = "harness_unstarted";

/// The lane field holding the wait a park asked for whose sandbox stop has
/// not confirmed: a stopped lane whose sandbox stands because its park
/// failed, told apart from one an operator kept.
pub const PARK_OWED: &str = "park_owed";

/// The lane field a confirmed `restart-recovery` close writes, holding that
/// close's intent id: orch's own restart relaunch left the lane `stopped`
/// and no successor launch has confirmed. `lane relaunch` sends the launch
/// alone over it, and Jarvis resume selects such a lane beside the running
/// ones. A confirmed launch and a confirmed close on any other ground
/// remove it.
pub const RESTART_CLOSED: &str = "restart_closed";

/// The lane field `true` where the lane opened with no admitted set and a
/// widening of its touched set since, a join or an added path, kept it
/// unbounded: the widened set holds only paths judged for other work,
/// never its own item's, so it bounds no round. A relaunch keeps it; a
/// launch over a `done` record, judged afresh, drops it.
pub const UNBOUNDED: &str = "unbounded";

/// The lane field carrying the excluded paths and the narrowed-set mark.
pub const TOUCHED_EXCLUDED: &str = "touched_excluded";

/// What a close does with its lane's sandbox: ends it (`full`), keeps it
/// standing (`keep`), or keeps it for the park's stop (`park`). A repeated
/// close reconciles an open close intent only of its own kind, since the
/// reconcile runs that intent's effect, never the one asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseKind {
    Full,
    Keep,
    Park,
}

impl CloseKind {
    /// The kind of a close on `ground`; a close recorded with none is full.
    pub fn of(ground: Option<&CloseGround>) -> CloseKind {
        match ground {
            Some(CloseGround::NoLanding { park: Some(_), .. }) => CloseKind::Park,
            Some(CloseGround::NoLanding { park: None, .. }) => CloseKind::Keep,
            None
            | Some(
                CloseGround::Exited
                | CloseGround::Terminal { .. }
                | CloseGround::Ended { .. }
                | CloseGround::DoneCleanup { .. },
            ) => CloseKind::Full,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            CloseKind::Full => "full",
            CloseKind::Keep => "keep",
            CloseKind::Park => "park",
        }
    }
}

impl CloseGround {
    pub(crate) fn merged(&self) -> bool {
        matches!(self, Self::Ended { source } if source == "merged")
    }

    pub(crate) fn done_sandbox(&self) -> Option<&DoneSandbox> {
        match self {
            Self::DoneCleanup { target } => Some(target),
            _ => None,
        }
    }

    /// Whether the ground is a terminal close of a sandbox its provider no
    /// longer holds.
    pub fn host_absent(&self) -> bool {
        matches!(self, CloseGround::Ended { source } if source == HOST_ABSENT)
    }

    /// Whether the close ends the item: the tracker's terminal verdict, or
    /// a terminal close of an absent sandbox. Its files leave with it.
    pub fn ends_item(&self) -> bool {
        matches!(self, CloseGround::Terminal { .. }) || self.host_absent()
    }
}

/// A merge cycle a close records on its lane when it confirms: the cycle
/// object (`lanes[].cycle`) and the lines the recorder printed, each joining
/// the fleet log as a `cycle` row in the same write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CycleRow {
    pub cycle: Value,
    pub lines: Vec<String>,
    /// What the recorder could not read, in its own lines
    /// (`cycle: class-unread cause=`, `rounds-unread`,
    /// `merged-unread`, `negative-interval`), for the close's answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A PR number or commit has meaning only in its repository.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct DeliveryKey {
    pub(crate) repo: String,
    #[serde(flatten)]
    pub(crate) identity: DeliveryIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub(crate) enum DeliveryIdentity {
    Pr { pr: u64 },
    Commit { commit: String },
}

impl DeliveryKey {
    pub(crate) fn pull(repo: &str, pr: u64) -> Self {
        Self {
            repo: repo.to_ascii_lowercase(),
            identity: DeliveryIdentity::Pr { pr },
        }
    }

    pub(crate) fn commit(repo: &str, commit: &str) -> Option<Self> {
        (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Self {
            repo: repo.to_ascii_lowercase(),
            identity: DeliveryIdentity::Commit {
                commit: commit.to_ascii_lowercase(),
            },
        })
    }

    pub(crate) fn cycle(cycle: &Value, bound_repo: Option<&str>) -> Option<Self> {
        let repo = cycle["repo"].as_str().or(bound_repo)?.to_ascii_lowercase();
        match (cycle["pr"].as_u64(), cycle["commit"].as_str()) {
            (Some(pr), None) => Some(Self {
                repo,
                identity: DeliveryIdentity::Pr { pr },
            }),
            (None, Some(commit)) => Self::commit(&repo, commit),
            (Some(_), Some(_)) | (None, None) => None,
        }
    }

    pub(crate) fn request(&self) -> crate::ops::Delivery {
        match &self.identity {
            DeliveryIdentity::Pr { pr } => crate::ops::Delivery::Pr {
                repo: Some(self.repo.clone()),
                pr: *pr,
            },
            DeliveryIdentity::Commit { commit } => crate::ops::Delivery::Commit {
                commit: commit.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeliveryProof {
    pub(crate) key: DeliveryKey,
    pub(crate) phase: crate::ops::cycle::PhaseWindow,
    pub(crate) at: Option<u64>,
    /// Missing only when an older intent did not record its checklist mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) named: Option<bool>,
}

/// The admitted key and the joins that already existed when the close was
/// locked. Later reads can complete the same delivery's evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HeldDelivery {
    pub(crate) proof: DeliveryProof,
    pub(crate) joins: Vec<(String, u64)>,
    /// The admitted GitHub issue repositories, independent of delivery.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) issue_repos: BTreeMap<String, String>,
}

impl HeldDelivery {
    pub(crate) fn confirmed(&self, joins_eligible: bool) -> Option<LoggedDelivery> {
        let merged_at = self.proof.at?;
        let carried_items = self
            .joins
            .iter()
            .filter(|(_, at)| joins_eligible && *at <= merged_at)
            .map(|(item, _)| item.clone())
            .collect();
        Some(LoggedDelivery {
            key: self.proof.key.clone(),
            phase: self.proof.phase,
            merged_at,
            carried_items,
            issue_repos: self.issue_repos.clone(),
        })
    }
}

/// The confirmed cycle row's stable delivery identity and join membership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LoggedDelivery {
    pub(crate) key: DeliveryKey,
    pub(crate) phase: crate::ops::cycle::PhaseWindow,
    pub(crate) merged_at: u64,
    pub(crate) carried_items: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) issue_repos: BTreeMap<String, String>,
}

impl CycleRow {
    /// The fleet-log rows of the lines, stamped `at`.
    pub fn rows(&self, item: &str, at: &str) -> Vec<Value> {
        self.lines
            .iter()
            .map(|text| serde_json::json!({"at": at, "kind": "cycle", "item": item, "text": text}))
            .collect()
    }
}

/// The model class an assignment runs at: kendex's four class words, in
/// descending order, ASCII case folded as kendex's `ModelClass::parse`
/// folds them. kendex's parser also takes the Claude family names
/// (`fable`, `opus`, `sonnet`, `haiku`); here they name no class, being
/// the model words a launch's `model` carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelClass {
    Top,
    Standard,
    Light,
    Fast,
}

impl ModelClass {
    const ALL: [ModelClass; 4] = [
        ModelClass::Top,
        ModelClass::Standard,
        ModelClass::Light,
        ModelClass::Fast,
    ];

    /// The class a word names, `None` for any other word.
    pub fn parse(word: &str) -> Option<ModelClass> {
        Self::ALL
            .into_iter()
            .find(|class| word.eq_ignore_ascii_case(class.word()))
    }

    /// The class word as the record holds it.
    pub fn word(self) -> &'static str {
        match self {
            ModelClass::Top => "top",
            ModelClass::Standard => "standard",
            ModelClass::Light => "light",
            ModelClass::Fast => "fast",
        }
    }

    /// A class below `standard`, whose first miss moves the item's work up.
    pub fn below_standard(self) -> bool {
        match self {
            ModelClass::Top | ModelClass::Standard => false,
            ModelClass::Light | ModelClass::Fast => true,
        }
    }
}

/// An attempt below `standard` that a `no_landing` close retired for its
/// outcome: the class it ran at, the close's reason and when. It stands on
/// the lane until a launch at `standard` or above confirms, and no launch
/// below `standard` runs the item while it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassMiss {
    pub class: ModelClass,
    pub cause: String,
    pub at: String,
}

/// The harness, account, model, effort, permission word and class a
/// launch was asked for. The lane takes them when it records `running`, not
/// `preparing`, so a launch intent carries them until
/// its outcome confirms. `account`, `model` and `effort` left out keep the
/// record's values, and `permission` left out keeps the record's word where
/// the confirmed harness carries it; the class and its reason are the
/// launch's own or, on a relaunch naming neither, the record's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    pub class: ModelClass,
    pub class_reason: String,
    /// Whether the launch re-enters a standing record, so a provider reuses
    /// the worktree it holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relaunch: bool,
}

/// The members of an intent row that are a lane's: orch's one typed view of
/// them, read from and written to the members the intent's frame keeps as
/// written. A lane intent's own writes go through [`LaneMembers::write`]; no
/// other code reads or writes these keys of an intent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneMembers {
    /// The lane's `session_since` when a lane intent was written; a lane
    /// relaunched since carries another, and the outcome is stale.
    pub lane_since: Option<String>,
    /// What a launch intent writes on the lane when its outcome confirms.
    pub selection: Option<Selection>,
    pub(crate) launch_checkout: Option<LaunchCheckout>,
    /// The account a wall relaunch must not run on, canonical, recorded on
    /// the launch intent that refused it. Absent elsewhere.
    pub exclude_account: Option<String>,
    /// What authorized a close; its confirmed outcome
    /// moves the lane as that ground allows. Absent on the other operations
    /// and on a close recorded without one, which ends the lane
    /// as done.
    pub close: Option<CloseGround>,
    /// The attempt whose merge or exit authorized the close.
    pub(crate) close_attempt: Option<CloseAttempt>,
    /// The delivery whose evidence and checklist work this close may finish.
    pub(crate) held_delivery: Option<HeldDelivery>,
    /// A fresh terminal verdict while the original teardown remains held.
    pub(crate) close_completion: Option<TerminalVerdict>,
    /// Checklist work must settle before the admitted effect may act.
    pub(crate) checklist_pending: Option<bool>,
    /// Check unanswered asks under this intent before its stopped-mail recovery.
    pub mail_guard: Option<bool>,
    /// The merge cycle a close writes on its lane when it confirms.
    pub cycle: Option<CycleRow>,
    /// The landing a close gave up, written as its fleet-log row when it
    /// confirms.
    pub disposed: Option<LandingDisposal>,
    /// Missing checklist proof retained on a close and its confirmed row.
    pub box_gap: Option<CloseBoxGap>,
    pub(crate) box_gap_comment: Option<BoxGapComment>,
    /// The exact pull request admitted for the saved checklist check. This
    /// key survives a readable result, a disposal or an unavailable check.
    pub box_check_delivery: Option<BoxDelivery>,
    /// The lane status an outcome read when the lane had moved under its
    /// intent.
    pub observed_status: Option<LaneStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LaunchCheckout {
    pub root: PathBuf,
    pub common: Option<PathBuf>,
}

impl LaunchCheckout {
    pub(crate) fn legacy(
        lane: &Lane,
        overseer: &Path,
        intent: &Intent,
        view: &Path,
    ) -> Option<Self> {
        use crate::archive::resolve;

        let overseer_common = overseer.join(".git");
        let matches = |root: &Path| crate::effects::seat_view_path(root, &lane.item) == view;
        let common = lane
            .extra
            .get(crate::ops::lane::CHECKOUT_COMMON)
            .and_then(Value::as_str)
            .map(Path::new);
        let current = lane
            .mail_root
            .as_deref()
            .filter(|_| lane.host.is_none())
            .map(Path::new)
            .map(resolve);
        let same_attempt = match lane.launch_attempt() {
            Some(id) => id == intent.id,
            None => lane.session_since.as_deref().is_some_and(|since| {
                intent.extra.get("lane_since").and_then(Value::as_str) == Some(since)
            }),
        };
        let bound_current = current
            .as_ref()
            .filter(|root| matches(root) || (same_attempt && view.starts_with(root)))
            .map(|root| Self {
                root: root.clone(),
                common: common.map(Path::to_path_buf),
            });
        if let Some(checkout) = bound_current.as_ref().filter(|c| c.common.is_some()) {
            return Some(checkout.clone());
        }
        // A launch replaces this marker in the common Git directory.
        for common in [common, Some(overseer_common.as_path())]
            .into_iter()
            .flatten()
        {
            if let agent_runtime::reading::Reading::Live(root) =
                crate::marker::read_in(common, &lane.item)
            {
                let root = resolve(Path::new(&root));
                // A marker still naming a predecessor proves its root after
                // release removes the tmp link. The current marker needs the
                // launch's lineage or its exact proposed view path.
                if matches(&root)
                    || (view.starts_with(&root)
                        && (same_attempt || current.as_ref() != Some(&root))
                        && root != common.parent().unwrap_or(common))
                {
                    return Some(Self {
                        root,
                        common: Some(common.to_path_buf()),
                    });
                }
            }
        }
        bound_current
    }
}

pub(crate) const LAUNCH_CHECKOUT: &str = "launch_checkout";
pub(crate) const CLEANED_SEAT_VIEWS: &str = "cleaned_seat_views";
pub(crate) const SEAT_VIEW_CLEANED: &str = "seat_view_cleaned";

pub(crate) fn pending_seat_view(intent: &Intent) -> Option<&Path> {
    let cleaned_by_close = intent.extra.get(SEAT_VIEW_CLEANED) == Some(&Value::Bool(true));
    let cleaned_by_rollback = intent.outcome == agent_runtime::protocol::Outcome::Failed
        && intent
            .observation
            .as_ref()
            .and_then(|o| o.get(SEAT_VIEW_CLEANED))
            == Some(&Value::Bool(true));
    intent
        .seat_view
        .as_deref()
        .filter(|_| !cleaned_by_close && !cleaned_by_rollback)
}

/// Before closes recorded cleaned launch IDs, ordinary local stop and
/// reconcile removed the view of the launch they read last. Correlate that
/// launch with the closed session while both records still stand.
pub(crate) fn legacy_cleaned_seat_views(
    path: &Path,
    lanes: &[Value],
    intents: &[Value],
) -> BTreeMap<usize, LegacySeatView> {
    let mut launches = BTreeMap::new();
    let mut cleaned = BTreeMap::new();
    for (index, row) in intents.iter().enumerate() {
        let Some(item) = row["target"].as_str() else {
            continue;
        };
        let op = row["op"].as_str();
        if op == Some(EffectOp::LaunchSession.word()) {
            launches.insert(item, (index, row));
        } else if op == Some(EffectOp::CloseResources.word())
            && row["outcome"] == "confirmed"
            && let Some(&(launch_index, launch)) = launches.get(item)
            && !cleaned.contains_key(&launch_index)
            && let Some(view) = legacy_cleaned_seat_view(path, launch, row, lanes)
        {
            cleaned.insert(launch_index, view);
        }
    }
    cleaned
}

pub(crate) struct LegacySeatView {
    pub item: String,
    pub path: PathBuf,
    pub checkout: LaunchCheckout,
}

fn legacy_cleaned_seat_view(
    path: &Path,
    launch: &Value,
    close: &Value,
    lanes: &[Value],
) -> Option<LegacySeatView> {
    let observation = &close["observation"];
    // A moved-lane or Done sandbox close can confirm without cleaning a
    // view. The ordinary close has a window result or a reconcile reading.
    if !close["reconciled"].is_null()
        || observation["lane"] == "moved"
        || !observation[CLEANED_SEAT_VIEWS].is_null()
        || (observation["reconcile"] != "close" && !observation["window"].is_string())
    {
        return None;
    }
    let launch = Intent::deserialize(launch)
        .ok()
        .filter(|launch| !launch.open())?;
    let view = pending_seat_view(&launch)?;
    let close = Intent::deserialize(close).ok()?;
    let members = LaneMembers::of(path, &close).ok()?;
    let since = members.lane_since.as_deref()?;
    if since != launch.created_at || matches!(members.close, Some(CloseGround::DoneCleanup { .. }))
    {
        return None;
    }
    let lane = lanes
        .iter()
        .find(|lane| lane["item"] == close.target)
        .and_then(|row| Lane::deserialize(row).ok())
        .filter(|lane| lane.host.is_none());
    let lane_root = lane
        .as_ref()
        .and_then(|lane| lane.mail_root.as_deref())
        .map(Path::new);
    let saved = LaneMembers::of(path, &launch).ok()?.launch_checkout;
    let identity = launch
        .phase
        .as_ref()
        .and_then(Phase::opened)
        .and_then(|opened| opened.identity.clone())
        .map(Obligation::Process);
    let matches = |attempt: Option<&str>, keys: &[Obligation]| match attempt {
        Some(id) => id == launch.id,
        None => identity.as_ref().is_some_and(|id| keys.contains(id)),
    };
    let root = if let Some(attempt) = members.close_attempt.as_ref() {
        if attempt.host.is_some()
            || attempt.keys.since.as_deref() != Some(since)
            || !matches(attempt.launch_attempt.as_deref(), &attempt.keys.keys)
        {
            return None;
        }
        PathBuf::from(attempt.mail_root.as_deref()?)
    } else if lane.as_ref().is_some_and(|lane| {
        lane.session_since.as_deref() == Some(since)
            && matches(
                lane.launch_attempt(),
                &agent_runtime::intent::launch_obligations(lane.launch.as_ref()),
            )
    }) {
        lane_root?.to_path_buf()
    } else {
        // A relaunch replaces the live lane, but the preceding close's set
        // still records the exact process it stopped under the harness role.
        if !matches(
            None,
            &close.obligations.as_ref()?.principal_keys(Role::Harness),
        ) {
            return None;
        }
        let released = crate::ops::LaneObligationRecord::of(path, &close)
            .ok()?
            .and_then(|set| {
                set.discharged
                    .into_iter()
                    .find_map(|row| match row.obligation {
                        crate::ops::LaneObligation::Worktree { path } => Some(PathBuf::from(path)),
                        crate::ops::LaneObligation::Validation => None,
                    })
            });
        released
            .or_else(|| saved.as_ref().map(|saved| saved.root.clone()))
            .or_else(|| {
                lane_root
                    .filter(|root| crate::effects::seat_view_path(root, &launch.target) == view)
                    .map(Path::to_path_buf)
            })?
    };
    if !root.is_absolute() || !view.starts_with(&root) {
        return None;
    }
    let common = saved
        .filter(|saved| saved.root == root)
        .and_then(|saved| saved.common)
        .or_else(|| {
            lane.as_ref()
                .filter(|_| lane_root == Some(root.as_path()))?
                .extra
                .get(crate::ops::lane::CHECKOUT_COMMON)?
                .as_str()
                .map(PathBuf::from)
        });
    Some(LegacySeatView {
        path: view.to_path_buf(),
        item: launch.target,
        checkout: LaunchCheckout { root, common },
    })
}

impl LaneMembers {
    /// Recover only compatible keys already held by the intent. Failure to
    /// recover a known named delivery must block its operational replay.
    pub(crate) fn delivery_key(
        &self,
        bound_repo: Option<&str>,
    ) -> std::result::Result<Option<DeliveryKey>, &'static str> {
        if let Some(held) = &self.held_delivery {
            return Ok(Some(held.proof.key.clone()));
        }
        let checked = self
            .box_check_delivery
            .as_ref()
            .map(|pull| DeliveryKey::pull(&pull.repo, pull.pr));
        let proved = self
            .close_attempt
            .as_ref()
            .and_then(CloseAttempt::proven_delivery)
            .and_then(|delivery| match delivery {
                crate::ops::Delivery::Pr { repo, pr } => {
                    Some(DeliveryKey::pull(repo.as_deref()?, *pr))
                }
                crate::ops::Delivery::Commit { commit } => DeliveryKey::commit(bound_repo?, commit),
            });
        let mut candidates = checked.iter().chain(proved.iter());
        let exact = candidates.next();
        if candidates.any(|candidate| Some(candidate) != exact) {
            return Err("held-delivery-conflict");
        }
        if let Some(cycle) = &self.cycle {
            let Some(key) = DeliveryKey::cycle(
                &cycle.cycle,
                exact.map(|key| key.repo.as_str()).or(bound_repo),
            ) else {
                return Err("held-delivery-unresolved");
            };
            if exact.is_some_and(|expected| *expected != key) {
                return Err("held-delivery-conflict");
            }
            return Ok(Some(key));
        }
        if exact.is_none()
            && (self.box_gap.is_some()
                || self.disposed.as_ref().is_some_and(|d| d.of.record())
                || self.close.as_ref().is_some_and(CloseGround::merged))
        {
            return Err("held-delivery-unresolved");
        }
        Ok(exact.cloned())
    }

    /// The lane members `intent` records. A member that is not its type
    /// refuses `record-shape` naming it.
    pub fn of(path: &Path, intent: &Intent) -> Result<LaneMembers> {
        let row = &intent.extra;
        Ok(LaneMembers {
            lane_since: field(path, row, "lane_since")?,
            selection: field(path, row, "selection")?,
            launch_checkout: field(path, row, LAUNCH_CHECKOUT)?,
            exclude_account: field(path, row, "exclude_account")?,
            close: field(path, row, "close")?,
            close_attempt: field(path, row, "close_attempt")?,
            held_delivery: field(path, row, "held_delivery")?,
            close_completion: field(path, row, "close_completion")?,
            checklist_pending: field(path, row, "checklist_pending")?,
            mail_guard: field(path, row, "close_mail_guard")?,
            cycle: field(path, row, "cycle")?,
            disposed: field(path, row, "disposed")?,
            box_gap: field(path, row, "box_gap")?,
            box_gap_comment: field(path, row, "box_gap_comment")?,
            box_check_delivery: field(path, row, "box_check_delivery")?.or(field(
                path,
                row,
                "box_gap_delivery",
            )?),
            observed_status: field(path, row, "observed_status")?,
        })
    }

    /// Write the members onto `row`, an intent's kept members or its row in
    /// the record: a member set is written in place, or appended where the
    /// row lacks it; a member unset removes a value the row holds. A view
    /// written back unchanged leaves the row as it was.
    pub fn write(&self, row: &mut Document) -> Result<()> {
        put(row, "lane_since", self.lane_since.as_ref())?;
        put(row, "selection", self.selection.as_ref())?;
        put(row, LAUNCH_CHECKOUT, self.launch_checkout.as_ref())?;
        put(row, "exclude_account", self.exclude_account.as_ref())?;
        put(row, "close", self.close.as_ref())?;
        put(row, "close_attempt", self.close_attempt.as_ref())?;
        put(row, "held_delivery", self.held_delivery.as_ref())?;
        put(row, "close_completion", self.close_completion.as_ref())?;
        put(row, "checklist_pending", self.checklist_pending.as_ref())?;
        put(row, "close_mail_guard", self.mail_guard.as_ref())?;
        put(row, "cycle", self.cycle.as_ref())?;
        put(row, "disposed", self.disposed.as_ref())?;
        put(row, "box_gap", self.box_gap.as_ref())?;
        put(row, "box_gap_comment", self.box_gap_comment.as_ref())?;
        put(row, "box_check_delivery", self.box_check_delivery.as_ref())?;
        put(row, "observed_status", self.observed_status.as_ref())
    }
}

/// The attempt whose observed state authorized a close and provider stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CloseAttempt {
    keys: PrincipalKeys,
    status: LaneStatus,
    session_id: Option<String>,
    phase_since: Option<String>,
    launch_attempt: Option<String>,
    mail_root: Option<String>,
    host: Option<String>,
    authorization: CloseAuthorization,
    pub(crate) stop_host: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "basis")]
enum CloseAuthorization {
    Merge {
        recovering: bool,
        original_delivery: Option<(String, u64)>,
        delivery: crate::ops::Delivery,
        implicit: bool,
    },
    LegacyExit,
    Independent,
}

impl CloseAttempt {
    fn observe(lane: &Lane, authorization: CloseAuthorization) -> Self {
        Self {
            keys: PrincipalKeys {
                since: lane.session_since.clone(),
                keys: agent_runtime::intent::launch_obligations(lane.launch.as_ref()),
            },
            status: lane.status,
            session_id: lane.session_id.clone(),
            phase_since: lane
                .extra
                .get(PHASE_SINCE)
                .and_then(Value::as_str)
                .map(str::to_owned),
            launch_attempt: lane.launch_attempt().map(str::to_owned),
            mail_root: lane.mail_root.clone(),
            host: lane.host.clone(),
            authorization,
            stop_host: false,
        }
    }

    pub(crate) fn merged(
        lane: &Lane,
        phase: Option<crate::ops::cycle::PhaseWindow>,
        delivery: crate::ops::Delivery,
        recovering: bool,
        implicit: bool,
    ) -> Self {
        Self::observe(
            lane,
            CloseAuthorization::Merge {
                recovering,
                original_delivery: recovering
                    .then(|| crate::watch::github::recovery_recorded(lane, phase))
                    .flatten(),
                delivery,
                implicit,
            },
        )
    }

    pub(crate) fn legacy_exit(lane: &Lane) -> Self {
        Self::observe(lane, CloseAuthorization::LegacyExit)
    }

    pub(crate) fn independent(lane: &Lane) -> Self {
        Self::observe(lane, CloseAuthorization::Independent)
    }

    pub(crate) fn matches(
        &self,
        lane: &Lane,
        phase: Option<crate::ops::cycle::PhaseWindow>,
    ) -> bool {
        !crate::ops::lane_moved(lane, &self.keys)
            && self.keys.keys == agent_runtime::intent::launch_obligations(lane.launch.as_ref())
            && self.status == lane.status
            && self.session_id == lane.session_id
            && self.phase_since.as_deref() == lane.extra.get(PHASE_SINCE).and_then(Value::as_str)
            && self.launch_attempt.as_deref() == lane.launch_attempt()
            && self.mail_root == lane.mail_root
            && self.host == lane.host
            && match &self.authorization {
                CloseAuthorization::Merge {
                    recovering,
                    original_delivery,
                    delivery,
                    implicit,
                } => {
                    (!implicit
                        || crate::ops::cycle::current_cycle(lane, phase)
                            .and_then(crate::ops::Delivery::from_cycle_value)
                            .is_some_and(|recorded| {
                                recorded.with_repo(lane.repo.as_deref()) == *delivery
                            }))
                        && (!recovering
                            || (self.launch_attempt.is_some()
                                && *original_delivery
                                    == crate::watch::github::recovery_recorded(lane, phase)))
                }
                CloseAuthorization::LegacyExit => !lane.extra.contains_key(LAUNCH_ATTEMPT),
                CloseAuthorization::Independent => true,
            }
    }

    pub(crate) fn merge_recovery(&self) -> Option<bool> {
        match self.authorization {
            CloseAuthorization::Merge { recovering, .. } => Some(recovering),
            CloseAuthorization::LegacyExit | CloseAuthorization::Independent => None,
        }
    }

    pub(crate) fn proven_delivery(&self) -> Option<&crate::ops::Delivery> {
        match &self.authorization {
            CloseAuthorization::Merge { delivery, .. } => Some(delivery),
            CloseAuthorization::LegacyExit | CloseAuthorization::Independent => None,
        }
    }

    pub(crate) fn tokenless_exit(&self) -> bool {
        self.authorization == CloseAuthorization::LegacyExit
    }

    pub(crate) fn named_delivery(&self) -> Option<bool> {
        match self.authorization {
            CloseAuthorization::Merge { implicit, .. } => Some(!implicit),
            CloseAuthorization::LegacyExit | CloseAuthorization::Independent => None,
        }
    }
}

/// Write one member: a value the row already holds as the same member, in
/// whatever spelling, is left as it is.
fn put<T>(row: &mut Document, key: &str, value: Option<&T>) -> Result<()>
where
    T: Serialize + DeserializeOwned + PartialEq,
{
    let held = row
        .get(key)
        .filter(|held| !held.is_null())
        .and_then(|held| serde_json::from_value::<T>(held.clone()).ok());
    if held.as_ref() == value {
        return Ok(());
    }
    match value {
        Some(value) => record::set(row, key, serde_json::to_value(value)?),
        None => {
            record::delete(row, key);
        }
    }
    Ok(())
}

pub(crate) const HELD_TRIAGE_VERDICT: &str = "held";

/// The fleet state: the fields the lane, overseer and intent operations
/// read. `triaged` rows stay untyped: a row may be a string or carry an
/// `item` key, and the watch reads such rows without refusing
/// the file.
#[derive(Debug, Clone, PartialEq)]
pub struct FleetState {
    pub lanes: Vec<Lane>,
    pub overseer: Option<Overseer>,
    pub lane_tmux_servers: Vec<agent_runtime::intent::TmuxEndpoint>,
    pub fleet_log: Vec<Value>,
    pub triaged: Vec<Value>,
    pub alert_verdicts: Vec<Value>,
    pub launch_queue: Vec<String>,
    pub intents: Vec<Intent>,
}

impl FleetState {
    /// The sockets the lanes of this state, read from the fleet record at
    /// `path`, are searched on. A lane's saved reach that does not decode
    /// refuses the whole set: a server searched without it may be the wrong
    /// one.
    pub fn tmux_sockets(
        &self,
        path: &Path,
        watch: Option<PathBuf>,
    ) -> Result<agent_runtime::effects::FleetSockets<'_>> {
        let mut saved = Vec::new();
        for lane in &self.lanes {
            saved.extend(crate::ops::lane::saved_tmux_reach(path, lane)?);
        }
        Ok(agent_runtime::effects::fleet_sockets(
            &self.lane_tmux_servers,
            self.overseer
                .as_ref()
                .and_then(agent_runtime::effects::overseer_socket),
            watch,
        )
        .with_saved(saved))
    }

    pub(crate) fn lane_tmux_server(
        &self,
        path: &Path,
        lane: &Lane,
        watch: Option<PathBuf>,
    ) -> Result<agent_runtime::host::Server> {
        use agent_runtime::effects::Observed;
        let unrecorded =
            || agent_runtime::Error::refused("server-socket-unrecorded", &[("item", &lane.item)]);
        let Some((pid, start)) = lane
            .launch
            .as_ref()
            .and_then(|launch| launch.server.map(|pid| (pid, launch.server_start)))
        else {
            return Err(unrecorded().into());
        };
        let sockets = self.tmux_sockets(path, watch)?;
        match sockets.server(pid, start)? {
            Observed::Present(server) => Ok(server),
            Observed::Gone { cause } | Observed::Unobservable { cause } => {
                Err(agent_runtime::Error::refused(cause, &[("item", &lane.item)]).into())
            }
        }
    }

    /// The issues waiting on an owner ask, which the watch skips in Triage.
    pub fn held_triage_issues(&self) -> std::collections::BTreeSet<&str> {
        self.triaged
            .iter()
            .filter(|row| row["verdict"] == HELD_TRIAGE_VERDICT)
            .filter_map(|row| row["issue"].as_str())
            .collect()
    }

    pub(crate) fn view_matching(
        path: &Path,
        doc: &Document,
        matches: impl FnMut(&Intent) -> bool,
    ) -> Result<Self> {
        Self::read_with_intents(path, doc, || {
            Ok(agent_runtime::journal::intents_matching(
                path, doc, matches,
            )?)
        })
    }

    fn read_with_intents(
        path: &Path,
        doc: &Document,
        intents: impl FnOnce() -> Result<Vec<Intent>>,
    ) -> Result<Self> {
        let overseer = field(path, doc, "controller")?;
        Ok(FleetState {
            lanes: fleet_lanes(path, doc)?,
            lane_tmux_servers: agent_runtime::effects::lane_tmux_servers(path, doc)?,
            overseer,
            fleet_log: field(path, doc, "fleet_log")?.unwrap_or_default(),
            triaged: field(path, doc, "triaged")?.unwrap_or_default(),
            alert_verdicts: alert_verdicts(doc).to_vec(),
            launch_queue: field(path, doc, "launch_queue")?.unwrap_or_default(),
            intents: intents()?,
        })
    }
}

/// Preserve a malformed ledger as evidence for the watch's unread report.
pub(crate) fn alert_verdicts(doc: &Document) -> &[Value] {
    match doc.get("alerts_triaged") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(rows)) => rows,
        Some(other) => std::slice::from_ref(other),
    }
}

impl Record for FleetState {
    fn view(path: &Path, doc: &Document) -> Result<Self> {
        Self::read_with_intents(path, doc, || {
            Ok(field(path, doc, "intents")?.unwrap_or_default())
        })
    }
}

fn fleet_lanes(path: &Path, doc: &Document) -> Result<Vec<Lane>> {
    let rows = match doc.get("lanes") {
        Some(Value::Array(rows)) => rows,
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(other) => return record::decode_field(path, "lanes", other).map_err(Error::from),
    };
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            <Lane as Deserialize>::deserialize(row).map_err(|error| {
                // Older orch releases wrote these terminal statuses.
                if let Some(status @ ("closed" | "handed-off" | "canceled")) =
                    row.get("status").and_then(Value::as_str)
                {
                    let item = row.get("item").and_then(Value::as_str).unwrap_or("-");
                    return agent_runtime::Error::refused(
                        "released-lane-status",
                        &[
                            ("path", &path.display().to_string()),
                            ("row", &format!("lanes/{index}")),
                            ("item", item),
                            ("status", status),
                            ("repair", "set-status-done"),
                        ],
                    )
                    .into();
                }
                agent_runtime::Error::RecordShape {
                    path: path.to_path_buf(),
                    field: "lanes".to_owned(),
                    reason: agent_runtime::error::ShapeReason::TypeMismatch,
                    cause: error.to_string(),
                }
                .into()
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Read a state file. The reader refuses what the shell readers refuse on
/// the same file: unparsable bytes (`json-invalid`), a non-object, a
/// `launch_queue` entry that is not a string (`record-shape`), and a file
/// stamped with `record_version` or `revision` (`record-stamped`). Every
/// other field is read when an operation needs it.
#[allow(
    clippy::disallowed_methods,
    reason = "the one reader of a state file, whose typed snapshot every transition and effect reads"
)]
pub fn load(path: &Path) -> Result<Option<Snapshot>> {
    let Some(doc) = record::read_document(path)? else {
        return Ok(None);
    };
    let kind = Kind::of_path(path);
    if kind == Kind::Fleet {
        queue_read(path, &doc)?;
    }
    Ok(Some(Snapshot { kind, doc }))
}

/// The one field a fleet read refuses the whole file on: a `launch_queue`
/// entry that is not a string refuses `record-shape`. Every fleet
/// transition reads it before it moves the record.
pub fn queue_read(path: &Path, doc: &Document) -> Result<()> {
    field::<Vec<String>>(path, doc, "launch_queue")?;
    Ok(())
}

fn validate(path: &Path, snapshot: &Snapshot) -> Result<()> {
    match snapshot.kind {
        Kind::Item => snapshot.view::<ItemState>(path).map(|_| ()),
        Kind::Fleet => snapshot.view::<FleetState>(path).map(|_| ()),
    }
}

// ---------------------------------------------------------------------------
// Initialization and inspection
// ---------------------------------------------------------------------------

/// What `orch-runtime state init` takes beside the item: the fields a caller
/// knows at creation, each written empty where it names none.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InitFields {
    pub agent: String,
    pub worktree: String,
    pub branch: String,
    /// JSON, `[]` when unnamed.
    pub qa_labels: Option<Value>,
    /// JSON, `[]` when unnamed.
    pub sub_issues: Option<Value>,
}

/// The object `orch-runtime state init` writes, key for key and in its
/// order. `issue_id` is the item, or `oversee` for the fleet state.
pub fn init_document(issue_id: &str, fields: &InitFields) -> Document {
    let value = serde_json::json!({
        "issue_id": issue_id,
        "sub_issues": fields.sub_issues.clone().unwrap_or_else(|| Value::Array(Vec::new())),
        "agent": fields.agent,
        "worktree": fields.worktree,
        "branch": fields.branch,
        "qa_labels": fields.qa_labels.clone().unwrap_or_else(|| Value::Array(Vec::new())),
        "near_ceiling": [],
        "finding_occurrences": {"prior": "none", "records": []},
        "child_sessions": {},
        "review_agents": [],
        "review_agent_ids": {},
        "review_agent_runtime_types": {},
        "pre_delegate_sha": Value::Null,
        "skip_qa": false,
        "cycles": 0,
        "rereview_cycles": 0,
        "json_paths": [],
        "fixed_items": [],
        "escalated_items": [],
        "audit_issues_created": [],
        "pr_review_baseline": Value::Null,
        "pr_comment_review": {
            "iterations": 0,
            "fixes": [],
            "issues_created": [],
            "skipped": []
        },
        "post_pr_budgets": {
            "review_wait": Value::Null,
            "ci_fix": Value::Null
        },
        "post_pr_stop": Value::Null
    });
    match value {
        Value::Object(doc) => doc,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            unreachable!("the literal above is an object")
        }
    }
}

/// A state file created.
#[derive(Debug, Clone, Serialize)]
pub struct Initialized {
    pub path: PathBuf,
    pub kind: Kind,
}

/// Create the state file at `path` with the init object through the store's
/// one creation (`record::create_document`): refused `state-exists` where one already
/// stands, the object pretty-printed with jq's two-space indent and final
/// newline, in the shape the shell writers read.
pub fn init(path: &Path, fields: &InitFields) -> Result<Initialized> {
    let kind = Kind::of_path(path);
    let issue_id = match kind {
        Kind::Fleet => "oversee".to_owned(),
        Kind::Item => path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("workflow-state-"))
            .and_then(|n| n.strip_suffix(".json"))
            .map(str::to_owned)
            .ok_or_else(|| {
                agent_runtime::Error::refused(
                    "state-path-invalid",
                    &[("path", &path.display().to_string())],
                )
            })?,
    };
    record::create_document(path, &init_document(&issue_id, fields))?;
    Ok(Initialized {
        path: path.to_path_buf(),
        kind,
    })
}

/// A read-only view of a state file for diagnostics and compatibility.
#[derive(Debug, Clone, Serialize)]
pub struct Inspection {
    pub path: PathBuf,
    pub kind: Kind,
    /// The object exactly as the file holds it.
    pub state: Value,
    /// The fleet's intents whose effect may still be in flight, as this
    /// runtime judges them (`Intent::open`): a reader that must know whether
    /// an operation stands on a target takes the judgement from here rather
    /// than from the outcome words. Empty on an item file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_intents: Vec<Intent>,
}

/// Read every typed field of the file by its kind and return it unchanged.
#[allow(
    clippy::disallowed_methods,
    reason = "the inspection's one read of the state file, for the `state inspect` command"
)]
pub fn inspect(path: &Path) -> Result<Inspection> {
    let Some(snapshot) = load(path)? else {
        return Err(Error::Runtime(agent_runtime::Error::RecordMissing {
            path: path.to_path_buf(),
        }));
    };
    validate(path, &snapshot)?;
    let open_intents = match snapshot.kind {
        Kind::Fleet => snapshot
            .view::<FleetState>(path)?
            .intents
            .into_iter()
            .filter(Intent::open)
            .collect(),
        Kind::Item => Vec::new(),
    };
    Ok(Inspection {
        path: path.to_path_buf(),
        kind: snapshot.kind,
        state: Value::Object(snapshot.doc),
        open_intents,
    })
}

/// The generation a confirmed start published, while it is still the
/// controller's generation. Takeover reads its resume proof even after
/// the confirmation clears the pending launch.
pub(crate) fn published_start(intent: &Intent, generation: Option<u64>) -> bool {
    intent.op == EffectOp::StartController
        && intent.outcome == Outcome::Confirmed
        && intent.reconciled.is_none()
        && target_generation(&intent.target)
            .and_then(|previous| previous.checked_add(1))
            .is_some_and(|published| Some(published) == generation)
}

/// The one start and the controller fields the takeover's base sync needs.
pub fn inspect_start(
    path: &Path,
    doc: &Document,
    server: u64,
    socket: &str,
    pane: &str,
) -> Result<Value> {
    let controller: Option<Overseer> = field(path, doc, "controller")?;
    let generation = controller.as_ref().and_then(|row| row.generation);
    let pending_resume = controller
        .as_ref()
        .and_then(|row| row.pending.as_ref())
        .and_then(|pending| pending.resume.as_deref());
    let published_here = controller.as_ref().is_some_and(|row| {
        number(row.extra.get("server")) == Some(server)
            && row.extra.get("server_socket").and_then(Value::as_str) == Some(socket)
            && row.extra.get("pane").and_then(Value::as_str) == Some(pane)
            && row.extra.get("off").is_none_or(Value::is_null)
    });
    let intents = agent_runtime::journal::intents_matching(path, doc, |intent| {
        if intent.op != EffectOp::StartController {
            return false;
        }
        let target = target_generation(&intent.target);
        let current = target == Some(generation.unwrap_or(0));
        // A terminal start can reach its pane before a failed publication
        // or a competing controller moves the generation.
        let previous = !intent.open()
            && target.and_then(|target| target.checked_add(1)) == generation
            && generation.is_some();
        (current || previous)
            && intent.phase.as_ref().and_then(|phase| match phase {
                Phase::Opening { opening } => opening.tmux().and_then(|tmux| {
                    tmux.pane
                        .as_deref()
                        .map(|pane| (tmux.server, tmux.socket.as_str(), pane))
                }),
                _ => phase
                    .opened()
                    .and_then(|opened| opened.tmux())
                    .map(|tmux| (tmux.server, tmux.socket.as_str(), tmux.pane.as_str())),
            }) == Some((server, socket, pane))
    })?;
    let start = intents.last().map(|intent| {
        let session_id = match intent.phase.as_ref() {
            Some(Phase::Opening { opening }) => opening.session_id.as_deref(),
            phase => phase
                .and_then(Phase::opened)
                .and_then(|opened| opened.session_id.as_deref()),
        };
        serde_json::json!({
            "id": intent.id,
            "target": intent.target,
            "open": intent.open(),
            "outcome": intent.outcome,
            "reconciled": intent.reconciled,
            "publication_proved": published_here && published_start(intent, generation),
            "session_id": session_id,
            "retired": intent.observation.as_ref().and_then(|row| row["retired"].as_bool()),
        })
    });
    Ok(serde_json::json!({
        "path": path,
        "controller": {
            "generation": generation,
            "pending_resume": pending_resume,
            "session_id": controller.as_ref().and_then(|row| row.session_id.as_deref()),
            "published_here": published_here,
        },
        "start": start,
    }))
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! The samples in the shell writers' shape, checked in beside the
    //! integration harness and shared with it.
    pub const ITEM: &str = include_str!("../../tests/rust/fixtures/workflow-state-KEN-4687.json");
    pub const FLEET: &str = include_str!("../../tests/rust/fixtures/workflow-state-oversee.json");

    /// The init fields a standing record may lack: one written before the
    /// init object named them still loads, since nothing re-initializes a
    /// standing record.
    pub const LATER_INIT_FIELDS: &[&str] = &[
        "finding_occurrences",
        "near_ceiling",
        "post_pr_budgets",
        "post_pr_stop",
    ];

    /// `text` without the keys in `LATER_INIT_FIELDS`, serialized the way
    /// this runtime writes, so a byte comparison after an unchanged store
    /// is exact.
    pub fn without_init_fields(text: &str) -> String {
        let serde_json::Value::Object(mut map) = serde_json::from_str(text).unwrap() else {
            panic!("fixture is not an object")
        };
        for key in LATER_INIT_FIELDS {
            assert!(map.shift_remove(*key).is_some(), "{key} in the fixture");
        }
        let mut out = serde_json::to_string_pretty(&serde_json::Value::Object(map)).unwrap();
        out.push('\n');
        out
    }

    /// The surface-2 lane record `workflows/oversee.md` has the overseer
    /// append by hand, in its key order.
    pub const HAND_WRITTEN_LANE: &str = r#"{"item":"KEN-4500","tracker":"linear","repo":null,"harness":"codex","window":null,"account":null,"host":null,"mail_root":"/home/u/dev/.worktrees/kendex/ken-4500","surface":"gui","model":"gpt-5.5-codex","session_id":null,"launched_at":"2026-10-24T19:00:00Z","status":"running","obligation":null}"#;
}

#[allow(
    clippy::disallowed_methods,
    reason = "the rows measure the store's real lock waits"
)]
#[cfg(test)]
mod tests {
    use super::*;
    use agent_runtime::record::{Locking, array_mut, element_mut, object_mut, set};

    #[test]
    fn exception_citations_compare_check_sets() {
        let recorded: Exception = serde_json::from_value(serde_json::json!({
            "by": "overseer", "id": "approval", "excused": ["z check", "a check"]
        }))
        .unwrap();
        let cited: Exception = serde_json::from_value(serde_json::json!({
            "by": "overseer", "id": "approval", "excused": ["a check", "z check", "a check"]
        }))
        .unwrap();

        assert_eq!(recorded, cited);
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn object(path: &Path) -> Document {
        match serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap() {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    fn keys(doc: &Document) -> Vec<String> {
        doc.keys().cloned().collect()
    }

    fn snapshot(path: &Path) -> Snapshot {
        load(path).unwrap().unwrap()
    }

    /// An item's record stands in a folder of the item's own under the
    /// state directory, so its lock and temporary files do too, and the
    /// directory is read back from the record's path.
    #[test]
    fn an_item_record_stands_in_the_item_s_own_folder() {
        let path = item_path(Path::new("/s"), "KEN-1");
        assert_eq!(path, Path::new("/s/items/KEN-1/workflow-state-KEN-1.json"));
        assert_eq!(
            item_dir(Path::new("/s"), "KEN-1"),
            Path::new("/s/items/KEN-1")
        );
        assert_eq!(item_of(&path), Some("KEN-1"));
        assert_eq!(dir_of(&path), Some(Path::new("/s")));
        assert_eq!(dir_of(Path::new("/s/workflow-state-KEN-1.json")), None);
        assert_eq!(
            dir_of(Path::new("/s/items/KEN-2/workflow-state-KEN-1.json")),
            None
        );
        let fleet = item_path(Path::new("/s"), FLEET_KEY);
        assert_eq!(fleet, record::fleet_path(Path::new("/s")));
        assert_eq!(dir_of(&fleet), Some(Path::new("/s")));
    }

    #[test]
    fn the_fleet_file_name_selects_the_fleet_kind() {
        let rows = [
            ("tmp/workflow-state-oversee.json", Kind::Fleet),
            ("tmp/workflow-state-KEN-1.json", Kind::Item),
            ("tmp/workflow-state-issue-12.json", Kind::Item),
        ];
        for (path, kind) in rows {
            assert_eq!(Kind::of_path(Path::new(path)), kind, "{path}");
        }
    }

    /// A file an older init wrote lacks the newest init
    /// fields and still reads and stores.
    #[test]
    fn a_file_missing_the_newer_init_fields_reads_and_stores() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("workflow-state-KEN-4687.json", fixtures::ITEM),
            (FLEET_FILE_NAME, fixtures::FLEET),
        ];
        for (name, text) in rows {
            let uninitialized = fixtures::without_init_fields(text);
            let path = write(dir.path(), name, &uninitialized);
            let s = snapshot(&path);
            validate(&path, &s).unwrap();
            for key in fixtures::LATER_INIT_FIELDS {
                assert!(!s.doc.contains_key(*key), "{name}: {key}");
            }
            // An unchanged store writes the same bytes back.
            record::store(&path, &s.doc, &s.doc, Locking::FLOCK).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), uninitialized, "{name}");
            inspect(&path).unwrap();
        }
    }

    /// A store on either
    /// kind of file keeps the full top-level key sequence and every nested
    /// key sequence; it adds no key and reorders none.
    #[test]
    fn a_store_keeps_every_key_sequence_and_adds_no_key() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("workflow-state-KEN-4687.json", fixtures::ITEM),
            (FLEET_FILE_NAME, fixtures::FLEET),
        ];
        for (name, text) in rows {
            let path = write(dir.path(), name, text);
            let before = object(&path);
            let s = snapshot(&path);
            // The patch an operation makes: one top-level key, one nested.
            let mut doc = s.doc.clone();
            set(&mut doc, "cycles", 5);
            match Kind::of_path(&path) {
                Kind::Item => {
                    let stages = array_mut(&path, &mut doc, "stages").unwrap();
                    set(element_mut(&path, stages, 0, "stages").unwrap(), "end", 1);
                }
                Kind::Fleet => {
                    let lanes = array_mut(&path, &mut doc, "lanes").unwrap();
                    set(
                        element_mut(&path, lanes, 0, "lanes").unwrap(),
                        "status",
                        "stopped",
                    );
                    set(
                        object_mut(&path, &mut doc, "controller").unwrap(),
                        "generation",
                        4,
                    );
                }
            }
            record::store(&path, &s.doc, &doc, Locking::FLOCK).unwrap();
            let after = object(&path);
            assert_eq!(
                keys(&after),
                keys(&before),
                "{name}: top-level key sequence"
            );
            assert_eq!(after["cycles"], Value::from(5), "{name}");
            for (key, value) in &before {
                if key == "cycles" || key == "stages" || key == "lanes" || key == "controller" {
                    continue;
                }
                assert_eq!(&after[key], value, "{name}: {key}");
            }
            match Kind::of_path(&path) {
                Kind::Item => {
                    let (b, a) = (
                        before["stages"][0].as_object().unwrap(),
                        after["stages"][0].as_object().unwrap(),
                    );
                    assert_eq!(keys(a), keys(b), "{name}: stage key sequence");
                    assert_eq!(a["end"], Value::from(1));
                }
                Kind::Fleet => {
                    let (b, a) = (
                        before["lanes"][0].as_object().unwrap(),
                        after["lanes"][0].as_object().unwrap(),
                    );
                    assert_eq!(keys(a), keys(b), "{name}: lane key sequence");
                    assert_eq!(a["status"], Value::from("stopped"));
                    let (b, a) = (
                        before["controller"].as_object().unwrap(),
                        after["controller"].as_object().unwrap(),
                    );
                    assert_eq!(keys(a), keys(b), "{name}: overseer key sequence");
                    assert_eq!(a["generation"], Value::from(4));
                    let (b, a) = (
                        before["triaged"][0].as_object().unwrap(),
                        after["triaged"][0].as_object().unwrap(),
                    );
                    assert_eq!(keys(a), keys(b), "{name}: triaged row key sequence");
                }
            }
        }
    }

    /// A hand-written lane without the
    /// launcher's optional fields and an overseer without `generation` gain
    /// no key through a store that patches beside them.
    #[test]
    fn absent_optional_fields_stay_absent_through_a_store() {
        let dir = tempfile::tempdir().unwrap();
        let text = fixtures::FLEET.replacen(
            "\"lanes\": [\n",
            &format!("\"lanes\": [\n    {},\n", fixtures::HAND_WRITTEN_LANE),
            1,
        );
        let text = text.replacen("    \"generation\": 3,\n", "", 1);
        let path = write(dir.path(), FLEET_FILE_NAME, &text);
        let before = object(&path);
        let hand_keys: Vec<String> = keys(before["lanes"][0].as_object().unwrap());
        assert_eq!(hand_keys[0], "item");
        assert!(!hand_keys.contains(&"kind".to_owned()));
        let s = snapshot(&path);
        let fleet = s.view::<FleetState>(&path).unwrap();
        assert_eq!(fleet.lanes[0].kind, None);
        assert_eq!(fleet.lanes[0].status, LaneStatus::Running);
        assert_eq!(fleet.overseer.as_ref().unwrap().generation, None);
        let mut doc = s.doc.clone();
        let lanes = array_mut(&path, &mut doc, "lanes").unwrap();
        set(
            element_mut(&path, lanes, 1, "lanes").unwrap(),
            "status",
            "stopped",
        );
        record::store(&path, &s.doc, &doc, Locking::FLOCK).unwrap();
        let after = object(&path);
        assert_eq!(keys(after["lanes"][0].as_object().unwrap()), hand_keys);
        assert_eq!(
            keys(after["controller"].as_object().unwrap()),
            keys(before["controller"].as_object().unwrap())
        );
        assert!(after["controller"].get("generation").is_none());
        assert_eq!(after["lanes"][1]["status"], Value::from("stopped"));
    }

    /// `triaged` rows with an `item` key or a
    /// bare string read as the watch reads them, never refusing the file.
    #[test]
    fn released_triaged_rows_are_admitted_and_read_as_the_watch_reads_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), FLEET_FILE_NAME, fixtures::FLEET);
        let s = snapshot(&path);
        let fleet = s.view::<FleetState>(&path).unwrap();
        assert_eq!(
            fleet.triaged.len(),
            3,
            "the fixture plants the three row shapes"
        );
        assert!(fleet.triaged[1].get("item").is_some());
        assert!(fleet.triaged[2].is_string());
        assert!(fleet.held_triage_issues().is_empty());
        inspect(&path).unwrap();
    }

    #[test]
    fn consuming_fleet_reads_keep_members_and_refusal_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), FLEET_FILE_NAME, fixtures::FLEET);
        let mut read = snapshot(&path);
        set(
            &mut read.doc,
            "intents",
            serde_json::json!([
                {
                    "id": "held",
                    "op": "launch-session",
                    "target": "KEN-1",
                    "created_at": "2026-11-29T00:00:00Z",
                    "outcome": "not-started",
                    "selection": {"harness": "codex"}
                },
                {
                    "id": "closed",
                    "op": "close-resources",
                    "target": "KEN-2",
                    "created_at": "2026-11-28T00:00:00Z",
                    "outcome": "confirmed"
                }
            ]),
        );
        let mut expected = read.view::<FleetState>(&path).unwrap();
        assert_eq!(read.clone().into_fleet(&path).unwrap(), expected);
        expected.intents.truncate(1);
        assert_eq!(
            read.clone()
                .into_fleet_matching(&path, Intent::open)
                .unwrap(),
            expected
        );
        read.doc["lanes"][0]["status"] = Value::from("closed");
        read.doc["intents"] = Value::from("invalid");
        for refusal in [
            read.clone().into_fleet(&path).unwrap_err(),
            read.into_fleet_matching(&path, |_| false).unwrap_err(),
        ] {
            assert_eq!(refusal.key(), "released-lane-status");
        }
    }

    #[test]
    fn a_missing_file_reads_as_none_and_inspects_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workflow-state-KEN-1.json");
        assert!(load(&path).unwrap().is_none());
        assert_eq!(inspect(&path).unwrap_err().key(), "record-missing");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
