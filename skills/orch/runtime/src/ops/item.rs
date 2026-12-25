//! The item transitions: rounds minted and superseded, a validation run
//! admitted for a round before any work starts, a stage closed with its
//! outcome, a round's admitted runs reconciled against the host, the
//! verification verdict of a published head (recorded, or read from GitHub
//! and then recorded by the `verify` module), the handoff record a
//! session leaves for the one that continues its round, and the round's
//! Cargo prune with its record.
use agent_runtime::record::{self, Document};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use agent_runtime::clock;
use agent_runtime::host;
use agent_runtime::process::{self, Identity};
use agent_runtime::reading::Reading;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::state::{
    self, Authorization, AuthorizedBy, Exception, ItemState, PendingAttachments, Record,
    RoundGroup, Stage, StageKind, StageOutcome, SummaryComment, ValidateJob,
};
use agent_runtime::effects::{JobHandle, SidecarRead};
use agent_runtime::journal::Env;

/// The round kinds `begin-round` mints. A CI round keys its cleanup entries
/// in `round_prunes` and opens no stage: its fix runs as a dev round's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoundKind {
    Dev,
    Review,
    Ci,
}

impl RoundKind {
    pub(crate) const FIELDS: [&'static str; 3] = ["dev_round_id", "review_round_id", "ci_round_id"];

    fn stage(self) -> Option<StageKind> {
        match self {
            RoundKind::Dev => Some(StageKind::Dev),
            RoundKind::Review => Some(StageKind::Review),
            RoundKind::Ci => None,
        }
    }

    fn field(self) -> &'static str {
        match self {
            RoundKind::Dev => Self::FIELDS[0],
            RoundKind::Review => Self::FIELDS[1],
            RoundKind::Ci => Self::FIELDS[2],
        }
    }
}

/// Mint a round token, supersede the open stage of the kind and open the
/// new one, in one write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeginRound {
    pub kind: RoundKind,
    /// The item's `updatedAt` as the caller's own read of the item returned it,
    /// recorded on the round's stage as handed; the reply says `body_moved`
    /// where it is later than the revision the kind's previous round recorded,
    /// compared as the tracker's own ISO 8601 UTC text. A stale value is
    /// recorded, not judged: the record says what the round read.
    #[serde(default)]
    pub body_revision: Option<String>,
    /// The round's group where the delegating side runs groups one after
    /// another, recorded on the round's stage: a receipt hands its work over
    /// only from a group that is not the last.
    #[serde(default)]
    pub group: Option<RoundGroup>,
    /// The known failures the round may end with, granted here by the
    /// delegating side and recorded on the round's stage; a receipt only
    /// cites it.
    #[serde(default)]
    pub exception: Option<Exception>,
    /// The exact head this fix round began at, for changed-round publication.
    #[serde(default)]
    pub checkpoint_base: Option<String>,
}

/// Record that a validation run was admitted for a round before any work
/// starts, so a run with no process yet is not read as no run.
///
/// Without `run_dir` the runtime mints the run's identity: `run_id` is `<UTC
/// stamp>-<nonce>` and `run_dir` is `<worktree>/tmp/dev-validate-<run_id>`
/// under the item's recorded worktree, the directory `orch-runtime validate
/// entry --run-id <run_id>` then creates. The request is idempotent per round: while an
/// admitted run of the round stands open, a repeat returns that run and writes
/// nothing, whatever clock or nonce the call carries, so a replayed delegation
/// command continues the attempt it admitted instead of minting a second
/// identity. A further attempt is minted only when the request says `attempt:
/// next`, the rerun the dev gate permits after a run that ended without a pass,
/// or when no open admission of the round stands. With `run_dir` the caller's
/// runner minted the identity first, `run_id` is read from the directory's
/// name, and the same directory admitted again is a no-op. An empty `run_dir`
/// is read as absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordValidationAdmission {
    pub round_id: String,
    #[serde(default)]
    pub run_dir: Option<String>,
    #[serde(default)]
    pub attempt: Attempt,
}

/// Which attempt of the round a minted admission names: the one that
/// stands open, or the next one beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Attempt {
    #[default]
    Current,
    Next,
}

/// Close a round's stage with its outcome, which the request names: the
/// round acceptance owner computes the word, and no word is assumed. With
/// `run_dir` the open `validate` stage of the round for that run closes
/// instead. `end`, when given, names the artifact whose modification time
/// is the stage's end, bounded to `[start, now]`; the review workflow names
/// the batch's last accepted artifact. Without it the stage ends now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcceptResult {
    pub round_id: String,
    #[serde(default)]
    pub run_dir: Option<String>,
    pub outcome: StageOutcome,
    #[serde(default)]
    pub end: Option<EndSource>,
    /// Who accepts the step, recorded on the stage at the close and part of
    /// the acceptance's identity after it. A
    /// round's own close on an item keyed `directive-<id>` must name the
    /// owner's directive, by that id; a run's close (`run_dir`) is the
    /// runner's verdict and names none.
    #[serde(default)]
    pub authorization: Option<Authorization>,
    /// The round's Completion Summary to post after the close, by
    /// `ops::accept`.
    #[serde(default)]
    pub summary_file: Option<PathBuf>,
    /// The round's screenshots as the dev return artifact names them.
    /// Acceptance attaches them on create or appends them on update.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PathBuf>,
    /// The comment the post earned, recorded as the item's
    /// `summary_comment` by the acceptance's own repeat of its request. A
    /// caller names the file, never the comment.
    #[serde(default)]
    pub summary_comment: Option<Box<SummaryComment>>,
    /// The draft accepted internally before the tracker mutation. Requests
    /// from callers cannot supply it.
    #[serde(skip)]
    pub pending_summary_attachments: Option<Box<PendingAttachments>>,
}

/// Evidence for a stage's end: a local artifact's time or the hosted round
/// accepted through the fleet controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum EndSource {
    Artifact {
        from_artifact: PathBuf,
    },
    Hosted {
        hosted_no_change: super::accept::HostedNoChangeRequest,
    },
}

/// Reconcile a round's admitted validation runs against the host, so no
/// admitted run stays open after it ended. Every open
/// `validate` stage of the round is read through its run directory: an
/// ended run, its sentinel written, closes with the word the sentinel
/// names; an admitted directory that was never created, a refused or never
/// attempted start, closes `stopped`; a run whose recorded child is gone
/// with no sentinel, or that never recorded one, closes `lost`; a run whose
/// recorded child still runs stays open; a run whose process or files
/// cannot be read stays open and is reported so. The stages' starts, the
/// `validate_rounds` cost rows and every other key are untouched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileRound {
    pub round_id: String,
}

/// Record the verification verdict of a published head as `.verification`,
/// `{head, verdict, reason, source, at}`, written over an earlier record: a
/// newer head's verdict replaces the one before it. `round_id`, when given,
/// must name a stage the item ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordVerification {
    #[serde(default)]
    pub round_id: Option<String>,
    pub head: String,
    /// One of [`Verdict`]'s words, read as the request wrote it so the
    /// refusal names the word.
    pub verdict: String,
    /// What the reader read: for `none`, the affirmative absence evidence.
    pub reason: String,
    /// The reader, such as `verify-pr`.
    pub source: String,
}

/// Verify a published head where it stands and record the verdict.
/// `verify::run` reads GitHub for `head`, a full 40-hex
/// lowercase commit id, on `base` of `repo` (`owner/name`), and on a final
/// verdict writes `.verification` through [`RecordVerification`] in the
/// same call. `required_only` judges the base's required contexts alone
/// and, where it names none and no check exists, derives `none` from the
/// absence probes. The reads come before the transition, so `apply`
/// refuses this request as `op-not-transition`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyHead {
    pub repo: String,
    pub base: String,
    pub head: String,
    #[serde(default)]
    pub required_only: bool,
}

/// The session route a relaunch over a standing handoff takes: a `fresh`
/// session that continues from the record, or a `resume` of the session
/// the lane is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Relaunch {
    Fresh,
    Resume,
}

/// Write the lane's handoff record, `.handoff`, for the session that
/// continues the item: the round it continues, what merged, what remains,
/// the branch, worktree, open pull request and traps, the context decision
/// that caused it and the relaunch route. `written_at` is stamped from the
/// runtime's clock when absent; a given one must be ISO 8601 UTC and not
/// later than that clock. The content, every field but `written_at`, is
/// the operation's identity: a repeat with the same content is a no-op that
/// reports the standing record's stamp, and a standing record with other
/// content refuses unless `supersede` is set. A record a resume stamped
/// `resumed_at` is an earlier life's, consumed by the session writing now:
/// the new record replaces it whole, with no `resumed_at`, so it stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordHandoff {
    #[serde(default)]
    pub supersede: bool,
    #[serde(default)]
    pub round_id: Option<String>,
    #[serde(default)]
    pub merged: Vec<String>,
    #[serde(default)]
    pub remaining: Vec<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub open_pr: Value,
    #[serde(default)]
    pub traps: Vec<String>,
    #[serde(default)]
    pub context: Value,
    #[serde(default)]
    pub relaunch: Option<Relaunch>,
    /// The session the lane handed off from and why, as the turn-end hook
    /// records them on a model switch: the relaunch resumes the session they
    /// name. Each is written only where given.
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub pane_key: Option<String>,
    #[serde(default)]
    pub cause: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub written_at: Option<String>,
}

/// Stamp the standing handoff record resumed and report the round it
/// continues. A record stands while its `resumed_at` is unset; a second
/// resume changes nothing and reports the first stamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResumeHandoff {}

/// The verdicts a verification record carries. A read that ended without
/// a result (`pending`, `unreadable`) is no verdict about the head: it is
/// refused, never recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    /// The repository runs no CI for the head, on affirmative absence
    /// evidence.
    None,
}

impl Verdict {
    /// The verdict a word names, `None` for a word that is no verdict.
    pub fn parse(word: &str) -> Option<Verdict> {
        match word {
            "pass" => Some(Verdict::Pass),
            "fail" => Some(Verdict::Fail),
            "none" => Some(Verdict::None),
            _ => Option::None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundBegun {
    pub kind: RoundKind,
    pub round_id: String,
    pub start: u64,
    /// The round ids of the open stages of this kind the new round closed.
    pub superseded: Vec<Option<String>>,
    /// True where `body_revision` was handed and is later than the
    /// one the kind's previous round recorded; false with nothing to
    /// compare.
    pub body_moved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationAdmitted {
    pub round_id: String,
    pub run_id: String,
    pub run_dir: String,
    /// True when this call minted the run's identity. False when the
    /// caller's runner named it, or an admitted run of the round already
    /// stood and its identity won.
    pub minted: bool,
    pub start: u64,
    /// False when the same run was already admitted.
    pub admitted_now: bool,
}

/// A stage closed with its outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultAccepted {
    pub round_id: String,
    pub kind: StageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_dir: Option<String>,
    pub start: u64,
    pub end: u64,
    /// The word on the stage; absent on a stage another writer closed
    /// without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<StageOutcome>,
    /// False when the stage was already closed.
    pub closed_now: bool,
    /// The authorization the stage was closed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<Authorization>,
    /// The item's recorded Completion Summary comment, after this
    /// request's own record of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_comment: Option<Box<SummaryComment>>,
    /// The unresolved mutation read in the same transition as the posted
    /// comment. Only the acceptance's tracker effect uses this draft.
    #[serde(skip)]
    pub(super) pending_summary_attachments: Option<Box<PendingAttachments>>,
    /// How this acceptance's summary post ended, where a file was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<super::accept::SummaryPost>,
    /// How this acceptance ended the GitHub issue an unchanged result
    /// completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<super::accept::IssueClose>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationRecorded {
    pub head: String,
    pub verdict: String,
    pub reason: String,
    pub source: String,
    pub at: String,
    /// True when a record stood before and this write replaced it.
    pub replaced: bool,
}

/// A handoff record written, or found standing with the same content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRecorded {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    /// The record's stamp: this write's, or the standing record's on a
    /// repeat.
    pub written_at: String,
    /// True when a record stood, with other content or consumed by a resume,
    /// and this write replaced it.
    pub replaced: bool,
    /// False when the same content already stood unconsumed and nothing was
    /// written.
    pub recorded_now: bool,
}

/// A round's admitted runs reconciled: one row per open `validate` stage
/// the round had when the call began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundReconciled {
    pub round_id: String,
    pub runs: Vec<RunReconciled>,
}

/// What the reconcile found for one admitted run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunReconciled {
    pub run_dir: String,
    #[serde(flatten)]
    pub state: RunState,
}

/// How an admitted run stands after the reconcile read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum RunState {
    /// The recorded child, or the started run's job, still runs; the stage
    /// stays open.
    Live { pid: u32 },
    /// The started run's unit still runs under the user manager.
    LiveUnit { unit: String },
    /// This call closed the stage with the word. A stage an earlier call
    /// closed is not read again and has no row.
    Closed {
        outcome: StageOutcome,
        cause: RunCause,
        /// The run's wall time from its `timing` record; absent where the
        /// run left none, which is reported, never estimated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seconds: Option<u64>,
    },
    /// The run's files or process could not be read; the stage stays open
    /// and the cause is the reader's.
    Unreadable { cause: String },
}

/// What closed an admitted run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunCause {
    /// The run's own sentinel named the word.
    Sentinel,
    /// The admitted directory was never created: the start was refused or
    /// never attempted. A refusal the runtime's own start returned stands
    /// as the stage's `refused`; another runner's is nowhere the runtime
    /// can read.
    RunDirAbsent,
    /// The recorded child is gone and left no sentinel.
    ProcessGone,
    /// The directory holds no sentinel and the run has no runtime job whose
    /// identity could be read: the launch failed, or a runner outside the
    /// runtime started it.
    PidUnrecorded,
    /// The started run's unit ended under the user manager with no
    /// sentinel.
    UnitEnded,
    /// The launcher's record says the launch ended with nothing started.
    LaunchFailed,
}

impl RunCause {
    /// The word as the reconcile's reply and the stage hold it.
    pub fn word(self) -> &'static str {
        match self {
            RunCause::Sentinel => "sentinel",
            RunCause::RunDirAbsent => "run-dir-absent",
            RunCause::ProcessGone => "process-gone",
            RunCause::PidUnrecorded => "pid-unrecorded",
            RunCause::UnitEnded => "unit-ended",
            RunCause::LaunchFailed => "launch-failed",
        }
    }
}

/// A run of the round the continuation reads instead of starting a new one:
/// an open validation stage it waits on (`outcome` none), or a stage that
/// ended while the lane was away, whose recorded `outcome` the continuation
/// reuses. Listed newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRun {
    pub run_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<StageOutcome>,
}

/// A handoff record stamped resumed: what the continuing session reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffResumed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunch: Option<Relaunch>,
    pub remaining: Vec<String>,
    /// The round's runs whose result the continuation has not consumed: its
    /// open validation stages and the stages closed since the handoff, each
    /// with its outcome.
    pub open_runs: Vec<OpenRun>,
    pub resumed_at: u64,
    /// False when the record was already stamped; `resumed_at` is then the
    /// first stamp.
    pub resumed_now: bool,
}

/// The handoff record as the resume reads it. Every other field stays in
/// the document, unread.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct HandoffRecord {
    #[serde(default)]
    round_id: Option<String>,
    #[serde(default)]
    remaining: Vec<String>,
    #[serde(default)]
    relaunch: Option<Relaunch>,
    #[serde(default)]
    resumed_at: Option<u64>,
}

fn stages(path: &Path, doc: &Document) -> Result<Vec<Stage>> {
    Ok(ItemState::view(path, doc)?.stages)
}

/// True when a non-validate stage of the item carries the round.
fn round_known(stages: &[Stage], round_id: &str) -> bool {
    stages
        .iter()
        .any(|s| s.kind != StageKind::Validate && s.round_id.as_deref() == Some(round_id))
}

const RUN_DIR_PREFIX: &str = "dev-validate-";

/// The item a state file names: the stem after `workflow-state-`.
fn item_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("workflow-state-"))
        .unwrap_or_default()
        .to_owned()
}

/// The run id a run directory's name carries: its basename without the
/// prefix, or the whole basename where a caller named it otherwise.
pub(crate) fn run_id_of(run_dir: &str) -> String {
    let name = Path::new(run_dir)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(run_dir);
    name.strip_prefix(RUN_DIR_PREFIX).unwrap_or(name).to_owned()
}

/// The run id the runtime mints: the compact UTC stamp `validate entry`'s
/// `--run-id` takes, then the call's nonce, so two admissions in
/// one second never share a directory.
fn mint_run_id(env: &Env) -> String {
    let stamp: String = env
        .iso()
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    format!("{stamp}-{}", env.nonce)
}

pub(super) fn begin_round(
    path: &Path,
    doc: &mut Document,
    r: &BeginRound,
    env: &Env,
) -> Result<RoundBegun> {
    let round_id = env.round_id();
    let now = env.now_secs;
    if let Some(base) = &r.checkpoint_base
        && (r.kind != RoundKind::Dev || !super::artifact::sha(base))
    {
        return Err(agent_runtime::Error::refused("checkpoint-base", &[("base", base)]).into());
    }
    if let Some(group) = r.group
        && (group.n == 0 || group.n > group.of || r.kind.stage().is_none())
    {
        let kind = serde_json::to_value(r.kind)?;
        return Err(agent_runtime::Error::refused(
            "round-group",
            &[
                ("kind", kind.as_str().unwrap_or_default()),
                ("n", &group.n.to_string()),
                ("of", &group.of.to_string()),
            ],
        )
        .into());
    }
    if let Some(exception) = &r.exception {
        let cause = match exception.check() {
            Err(cause) => Some(cause),
            Ok(()) if r.kind.stage().is_none() => Some("kind=ci".to_owned()),
            Ok(()) => None,
        };
        if let Some(cause) = cause {
            return Err(
                agent_runtime::Error::refused("exception-invalid", &[("cause", &cause)]).into(),
            );
        }
    }
    let Some(kind) = r.kind.stage() else {
        record::set(doc, r.kind.field(), round_id.clone());
        return Ok(RoundBegun {
            kind: r.kind,
            round_id,
            start: now,
            superseded: Vec::new(),
            body_moved: false,
        });
    };
    let stages = stages(path, doc)?;
    if kind == StageKind::Dev
        && let Some((index, stage)) = stages
            .iter()
            .enumerate()
            .rev()
            .find(|(_, stage)| stage.kind == StageKind::Review && stage.end.is_some())
        && doc["stages"][index]["review_completion"].is_null()
    {
        return Err(agent_runtime::Error::refused(
            "review-completion-missing",
            &[
                ("round_id", stage.round_id.as_deref().unwrap_or("unknown")),
                ("route", "record-round-completed"),
            ],
        )
        .into());
    }
    // The kind's previous round is the last stage of the kind that
    // recorded a revision; the stamps are the tracker's own ISO 8601 UTC
    // text, so later is greater.
    let previous = stages
        .iter()
        .rev()
        .filter(|s| s.kind == kind)
        .find_map(|s| s.body_revision.as_deref());
    let body_moved = match (r.body_revision.as_deref(), previous) {
        (Some(now), Some(before)) => now > before,
        (_, _) => false,
    };
    let tier = doc.get("tier").cloned();
    record::set(doc, r.kind.field(), round_id.clone());
    if r.kind == RoundKind::Dev {
        // A replacement can be minted in the same second as the previous
        // delegation. The old timestamp must not mark the fresh token as sent.
        record::delete(doc, "dev_delegated_at");
        // Each launch supplies its attempt to the worker. Keep it with the
        // minted token even when the next launch retains this item record.
        match std::env::var(state::LANE_ATTEMPT_ENV) {
            Ok(attempt) if !attempt.is_empty() => record::set(doc, "dev_round_attempt", attempt),
            _ => {
                record::delete(doc, "dev_round_attempt");
            }
        }
    }
    let rows = record::array_mut(path, doc, "stages")?;
    let mut superseded = Vec::new();
    for (index, stage) in stages.iter().enumerate() {
        if stage.kind == kind && stage.end.is_none() {
            let row = record::element_mut(path, rows, index, "stages")?;
            record::set(row, "end", now);
            record::set(row, "superseded", true);
            superseded.push(stage.round_id.clone());
        }
    }
    let mut row = json!({
        "kind": kind.word(),
        "round_id": round_id,
        "start": now,
        "end": Value::Null,
    });
    if let Some(tier) = tier {
        row["tier"] = tier;
    }
    if let Some(revision) = &r.body_revision {
        row["body_revision"] = json!(revision);
    }
    if let Some(group) = r.group {
        row["group"] = serde_json::to_value(group)?;
    }
    if let Some(exception) = &r.exception {
        row["exception"] = serde_json::to_value(exception)?;
    }
    if let Some(base) = &r.checkpoint_base {
        row["checkpoint_base"] = json!(base);
    }
    rows.push(row);
    Ok(RoundBegun {
        kind: r.kind,
        round_id,
        start: now,
        superseded,
        body_moved,
    })
}

/// The count a round adds one to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Counter {
    /// A dev fix round: `cycles`.
    Fix,
    /// A pass of the bot comments' triage: `pr_comment_review.iterations`.
    External,
}

/// A round's records beside its token, tagged by `step`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecordRound {
    /// The checkout's HEAD as the round's base, `pre_delegate_sha`, read
    /// before the transition; `review_fix` also marks the review's fix
    /// round, which `REVIEW_MAX_CYCLES` 0 allows once.
    Base {
        worktree: PathBuf,
        #[serde(default)]
        review_fix: bool,
    },
    /// The delegation time of the minted round `round`: `dev_delegated_at`
    /// for a dev or CI round, `review_delegated_at` for a review round. Its
    /// own step, so a cleanup run between the mint and the delegation is not
    /// counted against the agent's quiet window.
    Delegated {
        round: RoundKind,
        /// The concrete full-branch range of a first-cycle review.
        #[serde(default)]
        review_range: Option<super::ScopeRange>,
    },
    Counted {
        counter: Counter,
    },
    Completed {
        round_id: String,
        assignments: Vec<ReviewAssignment>,
        batch: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewAssignment {
    agent: String,
    path: Option<PathBuf>,
    checked: Option<super::review_artifact::CheckedArtifact>,
}

fn complete_review(
    path: &Path,
    doc: &mut Document,
    round_id: &str,
    assignments: &[ReviewAssignment],
    batch: &Value,
) -> Result<Value> {
    let (index, stage) = stages(path, doc)?
        .into_iter()
        .enumerate()
        .find(|(_, s)| s.kind == StageKind::Review && s.round_id.as_deref() == Some(round_id))
        .ok_or_else(|| Error::RoundUnknown {
            round_id: round_id.to_owned(),
        })?;
    let refusal = |key| agent_runtime::Error::refused(key, &[("round_id", round_id)]);
    let mut assignments = assignments.to_vec();
    assignments.sort_by(|a, b| (&a.agent, &a.path).cmp(&(&b.agent, &b.path)));
    assignments.dedup();
    let mut paths = BTreeSet::new();
    let mut count = 0usize;
    let mut all_read = !assignments.is_empty();
    for assignment in &assignments {
        if let Some(path) = &assignment.path
            && !paths.insert(path)
        {
            return Err(refusal("review-assignment").into());
        }
        let Some(checked) = &assignment.checked else {
            all_read = false;
            continue;
        };
        if assignment.path.as_ref() != Some(&checked.path)
            || (!matches!(assignment.agent.as_str(), "external" | "local")
                && checked.agent.as_ref() != Some(&assignment.agent))
            || checked.round_id.as_deref().is_some_and(|id| id != round_id)
            || stage
                .review_range
                .as_ref()
                .is_some_and(|range| range.head != checked.head)
        {
            return Err(refusal("review-assignment").into());
        }
        if let Some(n) = checked.finding_count {
            count = count
                .checked_add(n)
                .ok_or_else(|| refusal("review-count-overflow"))?;
        } else {
            all_read = false;
        }
    }
    // Missing assignments can hide findings, but cannot undo findings we read.
    let count = (count > 0 || all_read).then_some(count);
    let completion = json!({"assignments": assignments, "finding_count": count});
    let prior = &doc["stages"][index]["review_completion"];
    if !prior.is_null() {
        if *prior != completion {
            return Err(refusal("review-completion-conflict").into());
        }
        let mut replay = doc.clone();
        let mut report = super::store::findings_record_batch(&mut replay, batch.clone(), path)?;
        if replay.get("finding_occurrences") != doc.get("finding_occurrences")
            || !report["conflict"].is_null()
        {
            return Err(refusal("review-completion-conflict").into());
        }
        report["finding_count"] = json!(count);
        return Ok(report);
    }
    let records = batch.get("records").and_then(Value::as_array);
    for report in assignments
        .iter()
        .filter(|assignment| assignment.checked.is_none())
        .filter_map(|assignment| assignment.path.as_deref())
    {
        let cited = records
            .into_iter()
            .flatten()
            .filter_map(|finding| finding.pointer("/source/artifact").and_then(Value::as_str))
            .any(|artifact| !artifact.is_empty() && report.ends_with(artifact));
        if cited {
            return Err(agent_runtime::Error::refused(
                "review-assignment-unchecked",
                &[
                    ("round_id", round_id),
                    ("path", &report.display().to_string()),
                    ("route", "copy-checked-from-acceptance-reply"),
                ],
            )
            .into());
        }
    }
    let mut report = super::store::findings_record_batch(doc, batch.clone(), path)?;
    if report["conflict"].is_null() {
        let rows = record::array_mut(path, doc, "stages")?;
        let row = record::element_mut(path, rows, index, "stages")?;
        record::set(row, "review_completion", completion);
        report["finding_count"] = json!(count);
    }
    Ok(report)
}

/// `head` is the checkout's HEAD a `base` step read before its transition.
pub(crate) fn record_round(
    path: &Path,
    doc: &mut Document,
    r: &RecordRound,
    env: &Env,
    head: Option<&str>,
) -> Result<Value> {
    match r {
        RecordRound::Base { review_fix, .. } => {
            let Some(head) = head else {
                unreachable!("a base step reads its head before the transition")
            };
            record::set(doc, "pre_delegate_sha", head);
            if *review_fix {
                record::set(doc, "review_fix_round", true);
            }
            Ok(json!({"step": "base", "pre_delegate_sha": head, "review_fix_round": review_fix}))
        }
        RecordRound::Delegated {
            round,
            review_range,
        } => {
            let minted = doc
                .get(round.field())
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let Some(round_id) = minted else {
                let word = serde_json::to_value(round)?;
                return Err(agent_runtime::Error::refused(
                    "round-unminted",
                    &[("round", word.as_str().unwrap_or_default())],
                )
                .into());
            };
            if let Some(range) = review_range {
                if *round != RoundKind::Review
                    || !super::artifact::sha(&range.base)
                    || !super::artifact::sha(&range.head)
                {
                    return Err(agent_runtime::Error::refused("review-range", &[]).into());
                }
                let index = stages(path, doc)?
                    .into_iter()
                    .position(|stage| {
                        stage.round_id.as_deref() == Some(round_id)
                            && stage.kind == StageKind::Review
                            && stage.end.is_none()
                    })
                    .ok_or_else(|| Error::RoundUnknown {
                        round_id: round_id.to_owned(),
                    })?;
                let rows = record::array_mut(path, doc, "stages")?;
                let row = record::element_mut(path, rows, index, "stages")?;
                record::set(row, "review_range", json!(range));
                record::set(row, "delegated_at", env.now_secs);
            }
            let field = match round {
                RoundKind::Dev | RoundKind::Ci => "dev_delegated_at",
                RoundKind::Review => "review_delegated_at",
            };
            record::set(doc, field, env.now_secs);
            Ok(json!({"step": "delegated", "field": field, "value": env.now_secs}))
        }
        RecordRound::Counted { counter } => {
            let pointer = match counter {
                Counter::Fix => "/cycles",
                Counter::External => "/pr_comment_review/iterations",
            };
            let mut counted = super::store::increment(path, doc, pointer)?;
            counted["step"] = json!("counted");
            Ok(counted)
        }
        RecordRound::Completed {
            round_id,
            assignments,
            batch,
        } => complete_review(path, doc, round_id, assignments, batch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_round_requires_completion_of_newest_closed_review() {
        let path = Path::new("workflow-state-KEN-1.json");
        let env = Env {
            now_secs: 10,
            now_nanos: 10,
            nonce: 1,
            owner: None,
        };
        let head = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let request: BeginRound = serde_json::from_value(json!({"kind": "dev"})).unwrap();
        let older = json!({"kind":"review","round_id":"older","start":1,"end":2});
        let latest =
            json!({"kind":"review","round_id":"latest","start":3,"end":4,"outcome":"pass"});
        let open = json!({"kind":"review","round_id":"open","start":5});
        let mut positive = latest.clone();
        positive["review_completion"] = json!({"finding_count": 1, "assignments": [{
            "agent": "reviewer-correctness", "path": "review.json", "checked": {
                "agent": "reviewer-correctness", "path": "review.json", "head": head,
                "round_id": "latest", "identity": [1, 1], "finding_count": 1
            }
        }]});
        let mut unread = latest.clone();
        unread["review_completion"] = json!({"assignments": [], "finding_count": null});
        let mut delegated = latest.clone();
        delegated["review_range"] = json!({"base": "b".repeat(40), "head": head});
        let mut older_completed = older.clone();
        older_completed["outcome"] = json!("pass");
        older_completed["review_completion"] = json!({"assignments": [], "finding_count": null});
        let mut failed = latest;
        failed["outcome"] = json!("fail");
        let rows = [
            (
                "missing",
                vec![older_completed, failed, open.clone()],
                false,
                Some("latest"),
            ),
            (
                "positive",
                vec![older.clone(), positive, open.clone()],
                false,
                None,
            ),
            ("unread", vec![older, unread, open], false, None),
            ("no review", vec![], false, None),
            ("unmarked base", vec![delegated], true, Some("latest")),
        ];
        for (case, stages, write_base, missing) in rows {
            let mut doc: Document = serde_json::from_value(json!({"stages": stages})).unwrap();
            if write_base {
                let base =
                    serde_json::from_value(json!({"step":"base","worktree":"worktree"})).unwrap();
                record_round(path, &mut doc, &base, &env, Some(head)).unwrap();
                assert_eq!(doc["pre_delegate_sha"], head);
                assert!(doc.get("review_fix_round").is_none());
            }
            let before = doc.clone();
            let result = begin_round(path, &mut doc, &request, &env);
            if let Some(round_id) = missing {
                let err = result.expect_err(case);
                let Error::Runtime(agent_runtime::Error::Refused { key, fields }) = err else {
                    panic!("{case}: {err}");
                };
                assert_eq!(key, "review-completion-missing", "{case}");
                assert_eq!(
                    fields,
                    [
                        ("round_id".to_owned(), round_id.to_owned()),
                        ("route".to_owned(), "record-round-completed".to_owned())
                    ],
                    "{case}"
                );
                assert_eq!(doc, before, "{case}");
            } else {
                assert_eq!(doc["dev_round_id"], result.expect(case).round_id, "{case}");
            }
        }
    }
}

/// The index of the round's open admitted run: its newest open validate
/// stage that names a run directory.
pub(super) fn open_admission(stages: &[Stage], round_id: &str) -> Option<usize> {
    stages.iter().rposition(|s| {
        s.kind == StageKind::Validate
            && s.round_id.as_deref() == Some(round_id)
            && s.end.is_none()
            && s.run_dir.is_some()
    })
}

pub(super) fn record_validation_admission(
    path: &Path,
    doc: &mut Document,
    r: &RecordValidationAdmission,
    env: &Env,
) -> Result<ValidationAdmitted> {
    let stages = stages(path, doc)?;
    if !round_known(&stages, &r.round_id) {
        return Err(Error::RoundUnknown {
            round_id: r.round_id.clone(),
        });
    }
    let given = r.run_dir.as_deref().filter(|d| !d.is_empty());
    let (run_id, run_dir, minted) = match given {
        Some(run_dir) => {
            if let Some(existing) = stages.iter().find(|s| {
                s.kind == StageKind::Validate
                    && s.round_id.as_deref() == Some(&r.round_id)
                    && s.run_dir.as_deref() == Some(run_dir)
            }) {
                return Ok(ValidationAdmitted {
                    round_id: r.round_id.clone(),
                    run_id: run_id_of(run_dir),
                    run_dir: run_dir.to_owned(),
                    minted: false,
                    start: existing.start,
                    admitted_now: false,
                });
            }
            (run_id_of(run_dir), run_dir.to_owned(), false)
        }
        None => {
            // The operation's identity is the round: the open admission is
            // the request's result until the request asks for the next
            // attempt, so a replay never mints a second run.
            let open = open_admission(&stages, &r.round_id)
                .and_then(|i| stages[i].run_dir.as_deref().map(|d| (d, stages[i].start)));
            if let (Attempt::Current, Some((run_dir, start))) = (r.attempt, open) {
                return Ok(ValidationAdmitted {
                    round_id: r.round_id.clone(),
                    run_id: run_id_of(run_dir),
                    run_dir: run_dir.to_owned(),
                    minted: false,
                    start,
                    admitted_now: false,
                });
            }
            let worktree: Option<String> = record::field(path, doc, "worktree")?;
            let worktree =
                worktree
                    .filter(|w| !w.is_empty())
                    .ok_or_else(|| Error::WorktreeUnrecorded {
                        path: path.to_path_buf(),
                    })?;
            let run_id = mint_run_id(env);
            let run_dir = format!("{worktree}/tmp/{RUN_DIR_PREFIX}{run_id}");
            (run_id, run_dir, true)
        }
    };
    record::array_mut(path, doc, "stages")?.push(json!({
        "kind": StageKind::Validate.word(),
        "round_id": r.round_id,
        "start": env.now_secs,
        "end": Value::Null,
        "run_dir": run_dir,
    }));
    Ok(ValidationAdmitted {
        round_id: r.round_id.clone(),
        run_id,
        run_dir,
        minted,
        start: env.now_secs,
        admitted_now: true,
    })
}

pub(super) fn accept_result(
    path: &Path,
    doc: &mut Document,
    r: &AcceptResult,
    env: &Env,
    checkpoint: Option<super::accept::CheckpointVerified>,
) -> Result<ResultAccepted> {
    if checkpoint.is_none() && checkpoint_stage(path, doc, r)?.is_some() {
        return Err(agent_runtime::Error::refused(
            "checkpoint-unverified",
            &[("round", &r.round_id)],
        )
        .into());
    }
    accept_result_at(path, doc, r, None, env)
}

pub(super) fn checkpoint_stage(
    path: &Path,
    doc: &Document,
    r: &AcceptResult,
) -> Result<Option<Stage>> {
    if r.run_dir.is_some()
        || !matches!(
            r.outcome,
            StageOutcome::Pass | StageOutcome::PassExcused | StageOutcome::HandedOver
        )
    {
        return Ok(None);
    }
    Ok(stages(path, doc)?.into_iter().find(|stage| {
        stage.kind != StageKind::Validate
            && stage.round_id.as_deref() == Some(&r.round_id)
            && stage.end.is_none()
            && stage.checkpoint_base.is_some()
    }))
}

/// [`accept_result`] with the end the caller read itself, where it gives
/// one: the validation job's close at its sentinel's time; the request's
/// own source, or now, otherwise.
pub(super) fn accept_result_at(
    path: &Path,
    doc: &mut Document,
    r: &AcceptResult,
    read_end: Option<u64>,
    env: &Env,
) -> Result<ResultAccepted> {
    if matches!(r.end, Some(EndSource::Hosted { .. })) {
        return Err(agent_runtime::Error::refused(
            "hosted-no-change-effect-required",
            &[("round", &r.round_id)],
        )
        .into());
    }
    let stages = stages(path, doc)?;
    let index = match &r.run_dir {
        Some(run_dir) => stages
            .iter()
            .position(|s| {
                s.kind == StageKind::Validate
                    && s.round_id.as_deref() == Some(&r.round_id)
                    && s.run_dir.as_deref() == Some(run_dir)
            })
            .ok_or_else(|| Error::RunUnknown {
                round_id: r.round_id.clone(),
                run_dir: run_dir.clone(),
            })?,
        None => stages
            .iter()
            .position(|s| {
                s.kind != StageKind::Validate && s.round_id.as_deref() == Some(&r.round_id)
            })
            .ok_or_else(|| Error::RoundUnknown {
                round_id: r.round_id.clone(),
            })?,
    };
    let stage = &stages[index];
    if stage.superseded == Some(true) {
        return Err(Error::RoundSuperseded {
            round_id: r.round_id.clone(),
        });
    }
    // A failure is excused only by the exception its round began with; a
    // run's own close keeps its verdict.
    if r.outcome == StageOutcome::PassExcused && (r.run_dir.is_some() || stage.exception.is_none())
    {
        return Err(agent_runtime::Error::refused(
            "exception-unbegun",
            &[("round_id", r.round_id.as_str())],
        )
        .into());
    }
    // A directed item's step is accepted under the owner's directive alone;
    // its runs close on their verdicts.
    if r.run_dir.is_none()
        && let Some(directive) = state::directive_of(path)
        && !r
            .authorization
            .as_ref()
            .is_some_and(|a| a.by == AuthorizedBy::OwnerDirective && a.id == directive)
    {
        return Err(Error::AuthorizationMissing {
            directive: directive.to_owned(),
        });
    }
    // The authorization is part of the acceptance's identity: a closed
    // stage keeps the one it was closed under.
    if stage.end.is_some()
        && let Some(given) = &r.authorization
        && stage.authorization.as_ref() != Some(given)
    {
        return Err(Error::AuthorizationDiffers {
            round_id: r.round_id.clone(),
        });
    }
    let end = match (read_end, &r.end) {
        (Some(end), _) => end,
        (None, Some(EndSource::Artifact { from_artifact })) => artifact_mtime(from_artifact)?,
        (None, Some(EndSource::Hosted { .. })) => {
            unreachable!("hosted evidence uses its own transition")
        }
        (None, None) => env.now_secs,
    };
    let closed = close_stage(path, doc, index, stage, end, r.outcome, env)?;
    let authorization = match (closed.closed_now, &r.authorization) {
        (true, Some(given)) => {
            let rows = record::array_mut(path, doc, "stages")?;
            let row = record::element_mut(path, rows, index, "stages")?;
            record::set(row, "authorization", serde_json::to_value(given)?);
            Some(given.clone())
        }
        (true, None) => None,
        (false, _) => stage.authorization.clone(),
    };
    let summary_comment = record_summary_comment(path, doc, r.summary_comment.as_deref())?;
    let pending_summary_attachments = record_pending_summary_attachments(path, doc, r)?;
    Ok(ResultAccepted {
        round_id: r.round_id.clone(),
        kind: stage.kind,
        run_dir: stage.run_dir.clone(),
        start: stage.start,
        end: closed.end,
        outcome: closed.outcome,
        closed_now: closed.closed_now,
        authorization,
        summary_comment,
        pending_summary_attachments,
        summary: None,
        issue: None,
    })
}

const SUMMARY_COMMENT_KEY: &str = "summary_comment";

/// Record the comment the acceptance's post earned or its list found, and
/// answer the item's recorded comment after it. The id alone is the comment's
/// identity: a given id that differs refuses, so no comment is orphaned by a
/// second record, and a given naming the recorded id writes its stamp and
/// attachments over the record's.
fn record_summary_comment(
    path: &Path,
    doc: &mut Document,
    given: Option<&SummaryComment>,
) -> Result<Option<Box<SummaryComment>>> {
    let recorded: Option<Box<SummaryComment>> = record::field(path, doc, SUMMARY_COMMENT_KEY)?;
    let Some(given) = given else {
        return Ok(recorded);
    };
    if let Some(recorded) = recorded.as_deref()
        && recorded.id != given.id
    {
        return Err(Error::SummaryCommentDiffers {
            path: path.to_path_buf(),
            recorded: recorded.id.clone(),
            given: given.id.clone(),
        });
    }
    record::set(doc, SUMMARY_COMMENT_KEY, serde_json::to_value(given)?);
    Ok(Some(Box::new(given.clone())))
}

/// Keep the draft beside the posted comment in the acceptance transaction.
/// A confirmed or reconciled comment clears the draft unless this write
/// records the next draft.
fn record_pending_summary_attachments(
    path: &Path,
    doc: &mut Document,
    r: &AcceptResult,
) -> Result<Option<Box<PendingAttachments>>> {
    const KEY: &str = "pending_summary_attachments";
    if let Some(draft) = &r.pending_summary_attachments {
        record::set(doc, KEY, serde_json::to_value(draft)?);
        return Ok(Some(draft.clone()));
    }
    if r.summary_comment.is_some() {
        record::delete(doc, KEY);
        return Ok(None);
    }
    Ok(record::field(path, doc, KEY)?)
}

/// The modification time of the artifact an acceptance rests on, in epoch
/// seconds; a file that cannot be stat'ed refuses, never ends the stage now.
#[allow(
    clippy::disallowed_methods,
    reason = "arithmetic over a file's recorded modification time, read from its metadata; no clock is read"
)]
fn artifact_mtime(artifact: &Path) -> Result<u64> {
    let unreadable = |cause: String| Error::EndArtifactUnreadable {
        path: artifact.to_path_buf(),
        cause,
    };
    let modified = fs::metadata(artifact)
        .and_then(|m| m.modified())
        .map_err(|e| unreadable(e.to_string()))?;
    modified
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|e| unreadable(e.to_string()))
}

/// A stage as a close left it.
pub(super) struct Closed {
    pub(super) end: u64,
    /// The word on the stage; absent on a stage another writer closed
    /// without one.
    pub(super) outcome: Option<StageOutcome>,
    pub(super) closed_now: bool,
}

/// The one close of a stage: `end` is held to `[start, now]` before anything
/// else, a stale request being a request error whatever the stage holds; an
/// open stage takes the end and the word, a closed one keeps its own and
/// reports them.
pub(super) fn close_stage(
    path: &Path,
    doc: &mut Document,
    index: usize,
    stage: &Stage,
    end: u64,
    outcome: StageOutcome,
    env: &Env,
) -> Result<Closed> {
    if end < stage.start || end > env.now_secs {
        return Err(Error::EndOutOfRange {
            round_id: stage.round_id.clone().unwrap_or_default(),
            end,
            start: stage.start,
            now: env.now_secs,
        });
    }
    Ok(match stage.end {
        Some(recorded) => Closed {
            end: recorded,
            outcome: stage.outcome,
            closed_now: false,
        },
        None => {
            let rows = record::array_mut(path, doc, "stages")?;
            let row = record::element_mut(path, rows, index, "stages")?;
            record::set(row, "end", end);
            record::set(row, "outcome", outcome.word());
            Closed {
                end,
                outcome: Some(outcome),
                closed_now: true,
            }
        }
    })
}

/// How a run directory reads at the reconcile: the sentinel's verdict and
/// time once the run ended, the recorded child's liveness before, or what
/// its absence means.
enum RunRead {
    Ended {
        outcome: StageOutcome,
        /// The sentinel's `at=` time, where it parses.
        at: Option<u64>,
        seconds: Option<u64>,
    },
    Live {
        pid: u32,
    },
    /// The recorded unit still runs under the user manager.
    LiveUnit {
        unit: String,
    },
    /// No run will end: the word its absence closes with, and why.
    Gone {
        outcome: StageOutcome,
        cause: RunCause,
    },
    Unreadable(String),
}

/// The seconds the user manager is given to answer for a unit.
const UNIT_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// What a unit's `LoadState` and `ActiveState` say of the job: ended, or
/// still running (`None`), as the operation handle reads its own jobs.
fn unit_ended(load: &str, active: &str) -> Option<bool> {
    match (load, active) {
        ("not-found", _) => Some(true),
        ("loaded", "inactive" | "failed") => Some(true),
        ("loaded", _) => Some(false),
        (_, _) => None,
    }
}

/// The job a started run records, read by its identity: the unit through
/// the user manager, or the group its process leads by the shared group
/// reading (the leader by pid and start, then the group's members), so a
/// pid the system reused reads gone under another start and never keeps a
/// dead run open, and a leader that exited leaving a member is a job still
/// running. A job whose launcher never answered is
/// read from the launcher's record beside the run, through the one reader
/// of that record: an ended launch is nothing started, a group the launcher
/// could not read empty is read by its key, and a record that names no
/// identity is unreadable, never gone.
#[allow(
    clippy::disallowed_methods,
    reason = "a started validation run's job is read by its recorded identity for the stage's reconcile, the unit through the user manager, the process through the one reader; nothing is signalled here"
)]
fn read_job(job: &ValidateJob) -> RunRead {
    let (runner, unit, pid, start) = match job.runner.as_deref() {
        Some(runner) => (
            runner.to_owned(),
            job.unit.clone(),
            job.pid,
            job.start.clone(),
        ),
        // The launcher was asked and the start never wrote its answer: the
        // record it writes before the fork is the job's own statement.
        None => match agent_runtime::effects::job::read_handle(Path::new(&job.record)) {
            SidecarRead::Absent => {
                return RunRead::Gone {
                    outcome: StageOutcome::Lost,
                    cause: RunCause::PidUnrecorded,
                };
            }
            SidecarRead::Failed { .. } => {
                return RunRead::Gone {
                    outcome: StageOutcome::Stopped,
                    cause: RunCause::LaunchFailed,
                };
            }
            SidecarRead::Unreadable { cause } => {
                return RunRead::Unreadable(format!("job record: {cause}"));
            }
            SidecarRead::Present(JobHandle::Unit { unit }) => {
                ("systemd".to_owned(), Some(unit), None, None)
            }
            SidecarRead::Present(JobHandle::Group(identity)) => (
                "setsid".to_owned(),
                None,
                Some(identity.pid),
                Some(identity.start),
            ),
            SidecarRead::Present(JobHandle::Pgid(pgid)) => {
                return match agent_runtime::effects::job::pgid_reading(pgid) {
                    Reading::Live(()) => RunRead::Live { pid: pgid },
                    Reading::Gone => RunRead::Gone {
                        outcome: StageOutcome::Lost,
                        cause: RunCause::ProcessGone,
                    },
                    Reading::Unreadable { cause } => {
                        RunRead::Unreadable(format!("job group {pgid}: {cause}"))
                    }
                };
            }
        },
    };
    if runner == "attached" {
        return read_attached(job, pid, start);
    }
    match (runner.as_str(), unit, pid, start) {
        ("systemd", Some(unit), _, _) => {
            let service = format!("{unit}.service");
            let out = host::run_tagged(
                "validate",
                "systemctl",
                Path::new("systemctl"),
                "show",
                &[
                    "--user",
                    "show",
                    "-p",
                    "LoadState,ActiveState",
                    "--value",
                    "--",
                    &service,
                ],
                UNIT_READ_TIMEOUT,
            );
            let out = match out {
                Ok(out) if out.status.success() => out,
                Ok(out) => {
                    return RunRead::Unreadable(format!(
                        "unit {unit}: {}",
                        host::stderr_text(&out)
                    ));
                }
                Err(e) => return RunRead::Unreadable(format!("unit {unit}: {e}")),
            };
            let text = host::stdout_text(&out);
            let mut lines = text.lines();
            match unit_ended(
                lines.next().unwrap_or_default(),
                lines.next().unwrap_or_default(),
            ) {
                Some(true) => RunRead::Gone {
                    outcome: StageOutcome::Lost,
                    cause: RunCause::UnitEnded,
                },
                Some(false) => RunRead::LiveUnit { unit },
                None => RunRead::Unreadable(format!("unit {unit}: state {text:?}")),
            }
        }
        (_, _, Some(pid), Some(start)) => {
            match agent_runtime::effects::job::group_reading(&Identity { pid, start }) {
                Reading::Live(()) => RunRead::Live { pid },
                Reading::Gone => RunRead::Gone {
                    outcome: StageOutcome::Lost,
                    cause: RunCause::ProcessGone,
                },
                Reading::Unreadable { cause } => {
                    RunRead::Unreadable(format!("job pid {pid}: {cause}"))
                }
            }
        }
        (runner, _, _, _) => RunRead::Unreadable(format!("job runner {runner:?}: no identity")),
    }
}

/// A foreground run's job is the caller's own process, which leads no group
/// of its own, while the command it started leads one: the executor is read
/// by its identity, and once it is gone the command it recorded in the run
/// directory holds the run until that command's group ends.
#[allow(
    clippy::disallowed_methods,
    reason = "a foreground run's executor is read by its recorded identity for the stage's reconcile; nothing is signalled here"
)]
fn read_attached(job: &ValidateJob, pid: Option<u32>, start: Option<String>) -> RunRead {
    let (Some(pid), Some(start)) = (pid, start) else {
        return RunRead::Unreadable("job runner \"attached\": no identity".to_owned());
    };
    match process::still_runs(&Identity { pid, start }) {
        Reading::Live(_) => return RunRead::Live { pid },
        Reading::Unreadable { cause } => {
            return RunRead::Unreadable(format!("job pid {pid}: {cause}"));
        }
        Reading::Gone => {}
    }
    let Some(run_dir) = Path::new(&job.record).parent() else {
        return RunRead::Unreadable(format!("job record {}: no run directory", job.record));
    };
    match crate::validate::run::command_reading(run_dir) {
        Ok(Some(Reading::Live(()))) => RunRead::Live { pid },
        Ok(Some(Reading::Unreadable { cause })) => {
            RunRead::Unreadable(format!("command of job pid {pid}: {cause}"))
        }
        Ok(Some(Reading::Gone) | None) => RunRead::Gone {
            outcome: StageOutcome::Lost,
            cause: RunCause::ProcessGone,
        },
        Err(e) => RunRead::Unreadable(format!("command of job pid {pid}: {e}")),
    }
}

/// Whether the job a started run records has ended, for the stop's bounded
/// wait on the job it ended: `Some(true)` read gone
/// by its identity, `Some(false)` live, `None` where the read could not
/// say, which is never gone.
pub(crate) fn job_ended(job: &ValidateJob) -> Option<bool> {
    match read_job(job) {
        RunRead::Gone { .. } => Some(true),
        RunRead::Live { .. } | RunRead::LiveUnit { .. } => Some(false),
        RunRead::Unreadable(_) => None,
        RunRead::Ended { .. } => unreachable!("the job's identity read names no sentinel"),
    }
}

/// One file of a run directory: its text, `None` where it does not exist
/// or is empty (the runner writes each whole, by rename, and reads an empty
/// one as absent).
fn run_file(run_dir: &Path, name: &str) -> std::result::Result<Option<String>, String> {
    match fs::read_to_string(run_dir.join(name)) {
        Ok(text) if text.trim().is_empty() => Ok(None),
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

/// The `key=value` line of a run record, as a validation run writes its
/// `start` and `timing` files.
fn record_field(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
        .map(str::to_owned)
}

/// The sentinel a run directory holds, as an `Ended` read: its verdict, the
/// `at=` time where it parses and the `timing` seconds. `None` where no
/// sentinel stands; an unreadable file or an exit line that is no sentinel is
/// the reader's cause.
fn sentinel_ended(run_dir: &Path) -> std::result::Result<Option<RunRead>, String> {
    let Some(line) = run_file(run_dir, "exit")? else {
        return Ok(None);
    };
    let line = line.trim_end();
    let Some(outcome) = super::validate::sentinel_outcome(line) else {
        return Err(format!("exit: no sentinel line in {line:?}"));
    };
    let at = line
        .split(' ')
        .find_map(|f| f.strip_prefix("at="))
        .and_then(clock::epoch_secs);
    let seconds = run_file(run_dir, "timing")?
        .as_deref()
        .and_then(|t| record_field(t, "seconds"))
        .and_then(|s| s.parse().ok());
    Ok(Some(RunRead::Ended {
        outcome,
        at,
        seconds,
    }))
}

fn read_run(run_dir: &Path, job: Option<&ValidateJob>) -> RunRead {
    // Three-valued: the directory is opened for listing, and
    // only `NotFound` proves it absent; a path that is not a directory, or
    // one that cannot be read, holds the stage as unreadable rather than
    // closing it.
    match fs::read_dir(run_dir) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return RunRead::Gone {
                outcome: StageOutcome::Stopped,
                cause: RunCause::RunDirAbsent,
            };
        }
        Err(e) => return RunRead::Unreadable(format!("run directory: {e}")),
    }
    // A run the runtime started is read by its job's identity first: while
    // the job lives it owns the close and the end notice, so its stage stays
    // open even past the sentinel the child wrote; only a job read gone
    // falls to the sentinel it left, which the reconcile then closes with the
    // notice owed. A run that ran nothing, or one its caller's runner
    // started, has no runtime job and falls through.
    if let Some(job) = job.filter(|j| j.runner.as_deref() != Some("none")) {
        return match read_job(job) {
            RunRead::Gone { outcome, cause } => match sentinel_ended(run_dir) {
                Ok(Some(ended)) => ended,
                Ok(None) => RunRead::Gone { outcome, cause },
                Err(cause) => RunRead::Unreadable(cause),
            },
            other => other,
        };
    }
    // A run with no runtime job is read by its sentinel alone: a pid file
    // beside it names no identity to read, so without the sentinel the run
    // is lost.
    match sentinel_ended(run_dir) {
        Ok(Some(ended)) => ended,
        Ok(None) => RunRead::Gone {
            outcome: StageOutcome::Lost,
            cause: RunCause::PidUnrecorded,
        },
        Err(cause) => RunRead::Unreadable(cause),
    }
}

pub(super) fn reconcile_round(
    path: &Path,
    doc: &mut Document,
    r: &ReconcileRound,
    env: &Env,
) -> Result<RoundReconciled> {
    let stages = stages(path, doc)?;
    if !round_known(&stages, &r.round_id) {
        return Err(Error::RoundUnknown {
            round_id: r.round_id.clone(),
        });
    }
    let runs = settle_round(
        path,
        doc,
        |s| {
            s.kind == StageKind::Validate
                && s.round_id.as_deref() == Some(&r.round_id)
                && s.end.is_none()
        },
        env,
    )?;
    Ok(RoundReconciled {
        round_id: r.round_id.clone(),
        runs,
    })
}

/// The reconcile's walk over the open admitted runs `keep` selects, each
/// read and settled once: one row per run whose stage names its directory.
pub(super) fn settle_round(
    path: &Path,
    doc: &mut Document,
    keep: impl Fn(&Stage) -> bool,
    env: &Env,
) -> Result<Vec<RunReconciled>> {
    let mut runs = Vec::new();
    for (index, stage) in stages(path, doc)?.iter().enumerate() {
        if !keep(stage) {
            continue;
        }
        let Some(run_dir) = stage.run_dir.as_deref() else {
            continue;
        };
        let read = read_run(Path::new(run_dir), stage.job.as_ref());
        runs.push(settle_stage(path, doc, index, stage, read, env)?);
    }
    Ok(runs)
}

/// The reconcile's close of one open admitted run from its read: a run that
/// will not end itself closes with its word, and a runtime-started run's
/// close owes its lane the end notice in the same write; a live or unread
/// run keeps its stage open.
fn settle_stage(
    path: &Path,
    doc: &mut Document,
    index: usize,
    stage: &Stage,
    read: RunRead,
    env: &Env,
) -> Result<RunReconciled> {
    let run_dir = stage.run_dir.clone().unwrap_or_default();
    let (outcome, end, cause, seconds) = match read {
        RunRead::Live { pid } => {
            return Ok(RunReconciled {
                run_dir,
                state: RunState::Live { pid },
            });
        }
        RunRead::LiveUnit { unit } => {
            return Ok(RunReconciled {
                run_dir,
                state: RunState::LiveUnit { unit },
            });
        }
        RunRead::Unreadable(cause) => {
            return Ok(RunReconciled {
                run_dir,
                state: RunState::Unreadable { cause },
            });
        }
        RunRead::Ended {
            outcome,
            at,
            seconds,
        } => {
            // The sentinel's time is the end where it lies in the
            // stage's bounds; a time outside them, a clock the runner
            // and this host disagree on, yields to the reconcile's.
            let end = at
                .filter(|t| (stage.start..=env.now_secs).contains(t))
                .unwrap_or(env.now_secs);
            // A recorded stop decides the word, as the job's own close
            // reads it: the stop's signal ends the command, whose
            // executor still writes the sentinel of that ending.
            let outcome = if stage.stop.is_some() {
                StageOutcome::Stopped
            } else {
                outcome
            };
            (outcome, end, RunCause::Sentinel, seconds)
        }
        // A job gone with no sentinel closes `lost`, unless the stage
        // records the intentional stop `validate stop` wrote before it
        // ended the job: then `stopped`, the word the
        // job's own close reads the same way. No one recorded an
        // intent for a `lost` run.
        RunRead::Gone { outcome, cause } => {
            let outcome = match (outcome, &stage.stop) {
                (StageOutcome::Lost, Some(_)) => StageOutcome::Stopped,
                (word, _) => word,
            };
            (outcome, env.now_secs, cause, None)
        }
    };
    if close_stage(path, doc, index, stage, end, outcome, env)?.closed_now {
        // The cause stands on the stage for a wait that follows the run by
        // its id after this reply is gone.
        let rows = record::array_mut(path, doc, "stages")?;
        let row = record::element_mut(path, rows, index, "stages")?;
        record::set(row, "cause", cause.word());
    }
    // A runtime-started run's close owes its lane the end notice, written
    // in the same transition; the next owed walk sends it, which
    // `reconcile-round` and the validation start each run right after their
    // store. The job closed a live run itself and already owns its notice; a
    // run with no runtime job owes none.
    if stage
        .job
        .as_ref()
        .is_some_and(|j| j.runner.as_deref() != Some("none"))
    {
        let notice = super::validate::end_notice(&run_id_of(&run_dir), &run_dir, outcome);
        let rows = record::array_mut(path, doc, "stages")?;
        let row = record::element_mut(path, rows, index, "stages")?;
        record::set(
            row,
            "notice",
            serde_json::to_value(agent_runtime::intent::Notice {
                key: notice.key,
                text: notice.text,
                to: Some(item_name(path)),
                owner: agent_runtime::intent::NOTICE_OWED.to_owned(),
            })?,
        );
    }
    Ok(RunReconciled {
        run_dir,
        state: RunState::Closed {
            outcome,
            cause,
            seconds,
        },
    })
}

const VERIFICATION_KEY: &str = "verification";

pub(super) fn record_verification(
    path: &Path,
    doc: &mut Document,
    r: &RecordVerification,
    env: &Env,
) -> Result<VerificationRecorded> {
    let verdict = Verdict::parse(&r.verdict).ok_or_else(|| Error::VerdictInvalid {
        verdict: r.verdict.clone(),
    })?;
    if let Some(round_id) = &r.round_id {
        let bound = stages(path, doc)?
            .iter()
            .any(|s| s.round_id.as_deref() == Some(round_id));
        if !bound {
            return Err(Error::RoundUnknown {
                round_id: round_id.clone(),
            });
        }
    }
    let replaced = !matches!(doc.get(VERIFICATION_KEY), None | Some(Value::Null));
    let at = env.iso();
    record::set(
        doc,
        VERIFICATION_KEY,
        json!({
            "head": r.head,
            "verdict": verdict.word(),
            "reason": r.reason,
            "source": r.source,
            "at": at,
        }),
    );
    Ok(VerificationRecorded {
        head: r.head.clone(),
        verdict: verdict.word().to_owned(),
        reason: r.reason.clone(),
        source: r.source.clone(),
        at,
        replaced,
    })
}

const HANDOFF_KEY: &str = "handoff";

/// The stamp rule for `written_at`: absent or empty is stamped from
/// the clock; a given stamp must be the ISO 8601 UTC form and not later
/// than the clock, and a past one is kept.
fn written_at(given: Option<&str>, env: &Env) -> Result<String> {
    let Some(given) = given.filter(|g| !g.is_empty()) else {
        return Ok(env.iso());
    };
    let secs = clock::epoch_secs(given).ok_or_else(|| Error::HandoffWrittenAtInvalid {
        written_at: given.to_owned(),
    })?;
    if secs > env.now_secs {
        return Err(Error::HandoffWrittenAtFuture {
            written_at: given.to_owned(),
            now: env.iso(),
        });
    }
    Ok(given.to_owned())
}

pub(super) fn record_handoff(
    path: &Path,
    doc: &mut Document,
    r: &RecordHandoff,
    env: &Env,
) -> Result<HandoffRecorded> {
    if let Some(round_id) = &r.round_id
        && !round_known(&stages(path, doc)?, round_id)
    {
        return Err(Error::RoundUnknown {
            round_id: round_id.clone(),
        });
    }
    let written_at = written_at(r.written_at.as_deref(), env)?;
    let mut record = Document::new();
    for (key, value) in [
        ("round_id", json!(r.round_id)),
        ("merged", json!(r.merged)),
        ("remaining", json!(r.remaining)),
        ("branch", json!(r.branch)),
        ("worktree", json!(r.worktree)),
        ("open_pr", r.open_pr.clone()),
        ("traps", json!(r.traps)),
        ("context", r.context.clone()),
        ("relaunch", json!(r.relaunch)),
    ] {
        record::set(&mut record, key, value);
    }
    for (key, value) in [
        ("session_id", &r.session_id),
        ("pane_key", &r.pane_key),
        ("cause", &r.cause),
        ("model", &r.model),
    ] {
        if let Some(value) = value {
            record::set(&mut record, key, value.clone());
        }
    }
    let standing = match doc.get(HANDOFF_KEY) {
        None | Some(Value::Null) => None,
        Some(_) => Some(record::object_mut(path, doc, HANDOFF_KEY)?),
    };
    let replaced = standing.is_some();
    // Every standing reader reads a record carrying `resumed_at` as none, so
    // only an unconsumed record is compared; a consumed one is replaced.
    if let Some(standing) = standing
        && standing.get("resumed_at").is_none_or(Value::is_null)
    {
        // The content is the operation's identity: a field the standing
        // record lacks reads as null, as the request's absent field does.
        let differing: Vec<String> = record
            .iter()
            .filter(|(key, value)| standing.get(*key).unwrap_or(&Value::Null) != *value)
            .map(|(key, _)| key.clone())
            .collect();
        if differing.is_empty() {
            let recorded = standing
                .get("written_at")
                .and_then(Value::as_str)
                .map(str::to_owned);
            return Ok(HandoffRecorded {
                round_id: r.round_id.clone(),
                written_at: recorded.unwrap_or(written_at),
                replaced: false,
                recorded_now: false,
            });
        }
        if !r.supersede {
            return Err(Error::HandoffDiffers {
                path: path.to_path_buf(),
                fields: differing,
            });
        }
    }
    record::set(&mut record, "written_at", written_at.clone());
    record::set(doc, HANDOFF_KEY, record);
    Ok(HandoffRecorded {
        round_id: r.round_id.clone(),
        written_at,
        replaced,
        recorded_now: true,
    })
}

pub(super) fn resume_handoff(
    path: &Path,
    doc: &mut Document,
    _r: &ResumeHandoff,
    env: &Env,
) -> Result<HandoffResumed> {
    let record: HandoffRecord =
        record::field(path, doc, HANDOFF_KEY)?.ok_or_else(|| Error::HandoffNone {
            path: path.to_path_buf(),
        })?;
    // The runs the continuation reads: the round's validation stages whose
    // result it has not consumed, each with its outcome, so a run the job
    // closed while the lane was away is reused by its outcome rather than
    // re-run or refused. The round is open at a resume (the handoff was
    // recorded before any accept), so every one of its non-superseded
    // validation stages is unconsumed, open or closed; no cut at the
    // handoff's `written_at` is made, since the job's close can land on
    // either side of it, seconds later and under load.
    // Newest first, by `(start, index)`: a recovery round
    // hands its failed run beside the later pass, and the continuation reads
    // the first.
    let mut runs: Vec<(u64, usize, OpenRun)> = stages(path, doc)?
        .into_iter()
        .enumerate()
        .filter(|(_, s)| {
            s.kind == StageKind::Validate
                && s.round_id == record.round_id
                && s.superseded != Some(true)
        })
        .filter_map(|(index, s)| {
            let run_dir = s.run_dir?;
            Some((
                s.start,
                index,
                OpenRun {
                    run_dir,
                    outcome: s.outcome,
                },
            ))
        })
        .collect();
    runs.sort_by_key(|(start, index, _)| std::cmp::Reverse((*start, *index)));
    let open_runs = runs.into_iter().map(|(_, _, run)| run).collect();
    let (resumed_at, resumed_now) = match record.resumed_at {
        Some(stamped) => (stamped, false),
        None => {
            let handoff = record::object_mut(path, doc, HANDOFF_KEY)?;
            record::set(handoff, "resumed_at", env.now_secs);
            (env.now_secs, true)
        }
    };
    Ok(HandoffResumed {
        round_id: record.round_id,
        relaunch: record.relaunch,
        remaining: record.remaining,
        open_runs,
        resumed_at,
        resumed_now,
    })
}

/// Which round token a prune records under: the development round's, or
/// the CI route's, so a CI cleanup never replaces a development round's
/// record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoundField {
    Dev,
    Ci,
}

impl RoundField {
    fn key(self) -> &'static str {
        match self {
            RoundField::Dev => "dev_round_id",
            RoundField::Ci => "ci_round_id",
        }
    }
}

/// Reclaim the lane worktree's Cargo output at a round's start where the
/// volume holding it is at or past `ORCH_ROUND_PRUNE_DISK_PCT`, and record
/// what that freed under `round_prunes[<round>]`. The consumer's cleanup
/// policy decides whether a round runs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PruneRound {
    pub field: RoundField,
}

/// What the prune did, recorded as it is reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoundPruned {
    pub action: &'static str,
    pub used_pct: u64,
    pub mark_pct: u64,
    pub bytes: u64,
    pub round: String,
    pub worktree: String,
    /// The round's earlier prune whose answer was lost, read as `unknown`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<Value>,
    pub exit: i32,
}

const PRUNE_TAG: &str = "prune";
const PRUNE_READ: Duration = Duration::from_secs(120);
const CLEANUP_BOUND: Duration = Duration::from_secs(30 * 60);
const DEFAULT_MARK: u64 = 75;

fn prune_refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// A git read for the prune through the one runner: its raw stdout, or
/// `Err` with its first stderr line.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's reads of the lane's repository through the one runner; they act on nothing"
)]
fn prune_git(
    dir: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, String> {
    let dir = dir.display().to_string();
    let mut argv = vec!["-C", dir.as_str()];
    argv.extend_from_slice(args);
    let out = host::run_tagged(
        PRUNE_TAG,
        "git",
        Path::new("git"),
        operation,
        &argv,
        PRUNE_READ,
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(host::stderr_text(&out)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned());
    }
    Ok(out.stdout)
}

fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// The linked worktree the record names, never the main checkout:
/// `recorded` where it is one of the repository's linked worktrees, else the
/// linked worktree with `branch` checked out, else none. A tree git still
/// lists whose directory is gone answers for nothing; git is asked only
/// where there is a candidate, and a listing it cannot give is `Err`.
fn lane_worktree(
    project: &Path,
    recorded: &str,
    branch: &str,
) -> std::result::Result<Option<PathBuf>, String> {
    let want = (!recorded.is_empty() && is_dir(Path::new(recorded)))
        .then(|| fs::canonicalize(recorded).ok())
        .flatten();
    if want.is_none() && branch.is_empty() {
        return Ok(None);
    }
    let listing = prune_git(
        project,
        "worktree-list",
        &["worktree", "list", "--porcelain", "-z"],
    )?;
    let mut n = 0;
    let mut path = PathBuf::new();
    let mut lane = false;
    let mut branch_hit = None;
    let want_branch = format!("branch refs/heads/{branch}");
    for field in listing.split(|b| *b == 0) {
        let field = String::from_utf8_lossy(field);
        if let Some(tree) = field.strip_prefix("worktree ") {
            path = PathBuf::from(tree);
            n += 1;
            lane = n > 1 && is_dir(&path);
            if lane
                && let Some(want) = &want
                && fs::canonicalize(&path).ok().as_ref() == Some(want)
            {
                return Ok(Some(path));
            }
        } else if lane && !branch.is_empty() && branch_hit.is_none() && field == want_branch {
            branch_hit = Some(path.clone());
        }
    }
    Ok(branch_hit)
}

/// The issue id the lease start-worktree claims is keyed by: the one the
/// worktree's branch names (a paused rebase detaches HEAD, and its
/// `head-name` keeps the branch), in the tracker's canonical case; `key`
/// where the branch names none.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's issue-key read through the GitHub skill's branch extractor"
)]
fn lease_owner(project: &Path, tree: &Path, key: &str) -> std::result::Result<String, String> {
    let mut branch =
        String::from_utf8_lossy(&prune_git(tree, "branch", &["branch", "--show-current"])?)
            .trim_end()
            .to_owned();
    if branch.is_empty() {
        let git_dir = String::from_utf8_lossy(&prune_git(
            tree,
            "git-dir",
            &["rev-parse", "--absolute-git-dir"],
        )?)
        .trim_end()
        .to_owned();
        for state in ["rebase-merge", "rebase-apply"] {
            if let Ok(name) = fs::read_to_string(Path::new(&git_dir).join(state).join("head-name"))
            {
                let name = name.trim_end_matches('\n');
                branch = name.strip_prefix("refs/heads/").unwrap_or(name).to_owned();
                break;
            }
        }
    }
    let extractor = project.join(".agents/skills/github/scripts/commands/pr-issue.sh");
    let out = host::run_tagged(
        PRUNE_TAG,
        "pr-issue",
        &extractor,
        "issue-from-branch",
        &["--branch-name", &branch],
        PRUNE_READ,
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(host::stderr_text(&out).trim_end().to_owned());
    }
    let owner = host::stdout_text(&out);
    let owner = owner.trim_end_matches('\n');
    Ok(if owner.is_empty() { key } else { owner }.to_owned())
}

/// The use percent `df -P` reports for the volume holding `probe`.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's one read of the volume's use through the one runner; it acts on nothing"
)]
fn volume_use(probe: &Path) -> Option<u64> {
    let probe = probe.display().to_string();
    let out = host::run_tagged(
        PRUNE_TAG,
        "df",
        Path::new("df"),
        "df",
        &["-P", "--", &probe],
        PRUNE_READ,
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = host::stdout_text(&out);
    let used = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(4)?
        .strip_suffix('%')?;
    (!used.is_empty() && used.len() <= 3 && used.bytes().all(|b| b.is_ascii_digit()))
        .then(|| used.parse().ok())
        .flatten()
}

/// The owner-scoped cleanup of the worktree's own Cargo profiles through
/// the worktree skill, by the one runner: `pruned` only on exit 0 with its
/// summary, `failed` on any other answer or none started, `unknown` where it
/// started and gave no answer.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's one removal through the worktree skill's owner-scoped cleanup, the one runner, its record written `pruning` first"
)]
fn cleanup(cli: &Path, tree: &Path, owner: &str) -> (&'static str, u64, Value) {
    let wt = tree.display().to_string();
    let argv = [
        "cleanup",
        "--targets-only",
        "--apply",
        "--worktree",
        &wt,
        "--owner",
        owner,
    ];
    let place = host::Place {
        cwd: Some(tree),
        env: crate::settings::worktree_env(),
    };
    match host::run_tagged_in(
        PRUNE_TAG,
        "worktree",
        cli,
        "cleanup",
        &argv,
        place,
        CLEANUP_BOUND,
    ) {
        Ok(out) => {
            let stdout = host::stdout_text(&out);
            let bytes = stdout.lines().find_map(|line| {
                let rest = line.strip_prefix("worktree-output-prune-summary: ")?;
                rest.contains(" mode=apply ").then_some(())?;
                let (_, after) = rest.split_once(" bytes=")?;
                let (digits, _) = after.split_once(' ')?;
                (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| digits.parse::<u64>().ok())
                    .flatten()
            });
            let answer = json!({"exit": out.status.code(), "stdout": stdout, "stderr": host::stderr_text(&out)});
            match (out.status.code(), bytes) {
                (Some(0), Some(bytes)) => ("pruned", bytes, answer),
                (_, bytes) => ("failed", bytes.unwrap_or(0), answer),
            }
        }
        Err(e @ agent_runtime::Error::NotStarted { .. }) => {
            ("failed", 0, json!({"cause": e.to_string()}))
        }
        Err(e) => ("unknown", 0, json!({"cause": e.to_string()})),
    }
}

/// `round_prunes[round]` written in one transition.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's record committed under the item's write check, before the cleanup and after its answer"
)]
fn record_prune(path: &Path, round: &str, record: Value, locking: record::Locking) -> Result<()> {
    record::reread(
        || {
            let snapshot = super::loaded(path)?;
            let mut doc = snapshot.doc.clone();
            let mut prunes = match doc.get("round_prunes") {
                Some(Value::Object(map)) => map.clone(),
                _ => serde_json::Map::new(),
            };
            prunes.insert(round.to_owned(), record.clone());
            record::set(&mut doc, "round_prunes", Value::Object(prunes));
            Ok(record::store(path, &snapshot.doc, &doc, locking)?)
        },
        Error::key,
    )
}

/// The prune of the round under `r.field`.
#[allow(
    clippy::disallowed_methods,
    reason = "the prune's one read of the item record before its effects"
)]
pub fn prune_round(
    path: &Path,
    r: &PruneRound,
    settings: &crate::settings::Settings,
    locking: record::Locking,
) -> Result<RoundPruned> {
    let field = r.field.key();
    let missing = |what: &str| prune_refused("state-missing", &[("field", what)]);
    let snapshot = state::load(path)?.ok_or_else(|| missing(field))?;
    let doc = &snapshot.doc;
    let text = |key: &str| {
        doc.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let round = text(field);
    if round.is_empty() {
        return Err(missing(field));
    }
    let previous = (doc
        .get("round_prunes")
        .and_then(|p| p.get(&round))
        .and_then(|r| r.get("action"))
        .and_then(Value::as_str)
        == Some("pruning"))
    .then_some("unknown");
    let branch = text("branch");
    let tree =
        lane_worktree(&settings.roots.project, &text("worktree"), &branch).map_err(|cause| {
            prune_refused("worktree-list", &[("branch", &branch), ("cause", &cause)])
        })?;
    let mark = match settings.round_prune_mark.as_deref() {
        None => DEFAULT_MARK,
        Some(value) => value
            .parse::<u64>()
            .ok()
            .filter(|m| {
                value.len() <= 3
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && (1..=100).contains(m)
            })
            .ok_or_else(|| {
                crate::Error::from(agent_runtime::settings::value_refusal(
                    crate::settings::ROUND_PRUNE_KEY,
                    value,
                ))
            })?,
    };
    let mut answer = RoundPruned {
        action: "no-worktree",
        used_pct: 0,
        mark_pct: mark,
        bytes: 0,
        round: round.clone(),
        worktree: String::new(),
        previous,
        cleanup: None,
        exit: 0,
    };
    let record = |a: &RoundPruned| json!({"action": a.action, "used_pct": a.used_pct, "mark_pct": a.mark_pct, "bytes": a.bytes});
    let Some(tree) = tree else {
        record_prune(path, &round, record(&answer), locking)?;
        return Ok(answer);
    };
    answer.worktree = tree.display().to_string();
    let key = state::item_of(path).unwrap_or_default();
    let owner = lease_owner(&settings.roots.project, &tree, key).map_err(|cause| {
        prune_refused(
            "owner",
            &[("worktree", &answer.worktree), ("cause", &cause)],
        )
    })?;
    // The Cargo target the validation run builds into, as tools/guard
    // resolves it, and the volume holding it: the target where it stands,
    // else its nearest existing ancestor.
    let target = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "target".into());
    let target = if Path::new(&target).is_absolute() {
        PathBuf::from(target.trim_end_matches('/'))
    } else {
        tree.join(target.trim_end_matches('/'))
    };
    let own = tree.join("target");
    let own_target = if is_dir(&target) && is_dir(&own) {
        fs::canonicalize(&target).ok() == fs::canonicalize(&own).ok()
    } else {
        target == own
    };
    let mut probe = target.clone();
    while !is_dir(&probe) && probe.pop() {}
    if probe.as_os_str().is_empty() {
        probe = PathBuf::from("/");
    }
    let used = volume_use(&probe)
        .ok_or_else(|| prune_refused("disk", &[("probe", &probe.display().to_string())]))?;
    answer.used_pct = used;
    answer.action = "below-mark";
    if used >= mark {
        if !own_target {
            answer.action = "target-elsewhere";
            answer.exit = 1;
        } else {
            answer.action = "pruning";
            record_prune(path, &round, record(&answer), locking)?;
            let (action, bytes, report) = cleanup(&settings.worktree_cli, &tree, &owner);
            answer.action = action;
            answer.bytes = bytes;
            answer.cleanup = Some(report);
            answer.exit = match action {
                "pruned" => 0,
                "unknown" => super::push::UNKNOWN_EXIT,
                _ => 1,
            };
        }
    }
    record_prune(path, &round, record(&answer), locking)?;
    Ok(answer)
}
