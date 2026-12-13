//! `record-push`: an item's push through the worktree skill's `push`, run by
//! the one runner in its own process group, with the commits the item
//! records reconciled from the worktree's `kendex-rebase-map` in one
//! transition per read of the map: the hops a restack left before the push,
//! then the hop the push itself wrote. The modes are the branch push, the
//! review checkpoint, the push-base delivery's preparation and publication,
//! the admitted publication validation start, the live-round check, the
//! conflict proof read, and the post-push record of a restack run.
//! A mode that publishes refuses `push-read-only` from a worktree whose git
//! directory holds the read-only record a hosted `read_only` launch puts
//! there. On its host this refusal is the lane's only hold, and it binds
//! `record-push` alone: a direct `git push` passes it.
//!
//! The push's answer is read three-valued: a push that never started pushed
//! nothing; a receipt or explicit refusal gives a verdict. A lost answer
//! can follow a signal, a timeout or a generic Git failure. The pre-send
//! receipt binds that attempt to the repository, ref, OID and lease until
//! a remote read can settle it.
use agent_runtime::record::{self, Document, Locking};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host::{self, Place};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::admission::{self, ScopeRange};
use super::proof::{self, Hop};
use super::{findings, loaded, tier, validate};
use crate::error::{Error, Result};
use crate::mailbox::{
    PublicationRequest, PublicationTransport, publication_branch, publication_oid,
};
use crate::policy::{Stage, Stages};
use crate::settings::{self, Settings};
use crate::state::{self, Record};
use crate::validate::files::{self, RunFile};
use agent_runtime::journal::Env;

/// The push transport's bound: a pre-push hook may run the whole battery.
pub const BOUND: Duration = Duration::from_secs(2 * 60 * 60);
/// The bound on one git read.
const READ: Duration = Duration::from_secs(120);
const TAG: &str = "push";
/// The exit of a live round in check mode.
pub const LIVE_EXIT: i32 = 3;
/// The exit of a push whose answer was lost.
pub const UNKNOWN_EXIT: i32 = 75;
pub(crate) const MAP: &str = "kendex-rebase-map";
const LANDING: &str = "restack_landing";
const PENDING: &str = "kendex-restack-validation";
const FOLD_MESSAGE: &str = "kendex-fold-message";
const RESTACK: &str = "restack-reconcile";
pub(crate) const PUSHED: &str = "sha-reconcile";
const SLOT_QUEUE: &str = "tmp/nested-slots/queue";

/// One mode of the push, tagged by `mode`. `args` take Worktree's push
/// options. The publisher supplies its own transport expectations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecordPush {
    Branch {
        worktree: PathBuf,
        #[serde(default)]
        args: Vec<String>,
        /// Save the current item branch to origin without rewriting it.
        /// A lane retiring its attempt or closing its stopped disk uses this.
        #[serde(default)]
        preserve: bool,
        #[serde(default)]
        preserve_target: Option<PublicationTarget>,
        #[serde(default)]
        binding: Option<PathBuf>,
    },
    Checkpoint {
        worktree: PathBuf,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        round: Option<RoundCheckpoint>,
    },
    Prepare {
        worktree: PathBuf,
    },
    Publish {
        worktree: PathBuf,
        base: String,
        head: String,
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        repository: Option<String>,
        #[serde(default)]
        base_ref: Option<String>,
        #[serde(default)]
        binding: Option<PathBuf>,
    },
    ValidatePublication {
        worktree: PathBuf,
        binding: PathBuf,
        round: String,
        run_id: String,
    },
    /// The worktree transport asks on the exact commit it will send, after
    /// any rebase. Read-only with respect to the worktree and item state.
    CheckShared {
        worktree: PathBuf,
        send: SharedSend,
    },
    Retry {
        worktree: PathBuf,
        attempt_id: String,
        base: Option<String>,
        head: Option<String>,
        #[serde(rename = "ref")]
        reference: Option<String>,
    },
    CheckLiveRound {
        worktree: PathBuf,
        #[serde(default)]
        landing: bool,
    },
    CheckConflictRestack {
        worktree: PathBuf,
        head: String,
        base: String,
    },
    RecordRestackValidation {
        worktree: PathBuf,
        run_dir: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSend {
    head: String,
    #[serde(rename = "ref")]
    reference: String,
    repositories: Vec<String>,
    transport: PublicationTransport,
    repository: String,
    base_ref: String,
    base_oid: String,
    expectation: String,
    mode: PublicationMode,
    attempt_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PublicationMode {
    Branch,
    PrepareBase,
    ToBase,
    Checkpoint,
    Preserve,
}

impl PublicationMode {
    fn word(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::PrepareBase => "prepare-base",
            Self::ToBase => "to-base",
            Self::Checkpoint => "checkpoint",
            Self::Preserve => "preserve",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundCheckpoint {
    id: String,
    head: String,
}

impl RoundCheckpoint {
    pub(crate) fn reference(&self, item: &str) -> String {
        format!(
            "refs/heads/recovery/{}-review-{}",
            item.to_ascii_lowercase(),
            self.id
        )
    }

    fn matches(&self, item: &str, send: &SendIdentity) -> bool {
        send.version == ATTEMPT_VERSION
            && self.head == send.head
            && self.reference(item) == send.reference
            && send.before.is_empty()
            && send.lease.as_deref() == Some("")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub(crate) struct CheckpointSend {
    pub reference: String,
    pub head: String,
    pub destination: String,
    pub sent_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub(crate) enum CheckpointRelease {
    Pending,
    Deleted,
    Absent,
    Kept { cause: String },
    Unconfirmed { cause: String },
}

impl CheckpointRelease {
    pub(crate) fn unsettled(&self) -> bool {
        matches!(self, Self::Pending | Self::Unconfirmed { .. })
    }

    pub(crate) fn unconfirmed(cause: impl Into<String>) -> Self {
        Self::Unconfirmed {
            cause: cause.into(),
        }
    }

    pub(crate) fn kept(cause: impl Into<String>) -> Self {
        Self::Kept {
            cause: cause.into(),
        }
    }
}

fn checkpoint_attempts(doc: &Document) -> impl Iterator<Item = &Value> {
    doc.get("push_attempt")
        .into_iter()
        .chain(
            doc.get("push_attempt_history")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|history| history.values()),
        )
        .filter(|attempt| attempt["mode"] == "checkpoint")
}

/// Scope destinations to the GitHub origin transport and keep URL credentials
/// outside the receipt and the argument list of every child we start.
fn credential_free_checkpoint_url(url: &str) -> bool {
    let parts = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://git@"))
    {
        rest.split_once('/')
    } else {
        url.strip_prefix("git@")
            .and_then(|rest| rest.split_once(':'))
    };
    parts.is_some_and(|(authority, path)| {
        !authority.is_empty()
            && !path.is_empty()
            && authority
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
            && path
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-/".contains(&byte))
    })
}

/// An unconfirmed push can have reached origin before its answer was lost.
pub(crate) fn review_checkpoint_sends(
    record: &Path,
    doc: &Document,
    item: &str,
) -> impl Iterator<
    Item = (
        RoundCheckpoint,
        std::result::Result<CheckpointSend, &'static str>,
    ),
> {
    checkpoint_attempts(doc).filter_map(move |attempt| {
        let round: RoundCheckpoint = serde_json::from_value(attempt["round"].clone()).ok()?;
        if !valid_item(&round.id) || !publication_oid(&round.head) {
            return None;
        }
        let send = match attempt["state"].as_str()? {
            "confirmed" | "attempted" if attempt.get("send").is_some() => inline_send(attempt)
                .and_then(|send| send.ok_or_else(|| unsettled("invalid-record"))),
            "attempted" => match attempt_receipt(record, attempt) {
                Ok(AttemptReceipt::Preparing { .. }) => return None,
                Ok(AttemptReceipt::Sending(send)) => Ok(*send),
                Err(error) => Err(error),
            },
            "confirmed" => Err(unsettled("missing-receipt")),
            _ => return None,
        };
        let result = send.map_err(|_| "send-unread").and_then(|send| {
            let plan =
                PublicationPlan::recorded(attempt).map_err(|_| "publication-binding-unproved")?;
            if !round.matches(item, &send) {
                return Err("send-identity-mismatch");
            }
            if plan.mode != PublicationMode::Checkpoint
                || plan.check_receipt(&plan.worktree, &send).is_err()
            {
                return Err("publication-binding-mismatch");
            }
            let [destination] = send.repositories.as_slice() else {
                return Err("origin-unbound");
            };
            if !credential_free_checkpoint_url(destination) {
                return Err("destination-url-refused");
            }
            Ok(CheckpointSend {
                reference: send.reference,
                head: send.head,
                destination: destination.clone(),
                sent_at: attempt["at"].as_u64().ok_or("send-time-unread")?,
                repository: send.publication_repository,
                base_ref: send.base_ref,
            })
        });
        Some((round, result))
    })
}

impl CheckpointSend {
    pub(crate) fn delivery_binding<'a>(
        &'a self,
        delivery: &state::BoxDelivery,
    ) -> std::result::Result<(&'a str, &'a str), &'static str> {
        let repository = self
            .repository
            .as_deref()
            .ok_or("publication-binding-unproved")?;
        let reference = self
            .base_ref
            .as_deref()
            .ok_or("publication-binding-unproved")?;
        if !valid_publication_repository(repository)
            || !reference.starts_with("refs/remotes/origin/")
        {
            return Err("publication-binding-unproved");
        }
        if !repository
            .strip_prefix("github.com/")
            .is_some_and(|repo| repo.eq_ignore_ascii_case(&delivery.repo))
        {
            return Err("publication-repository-mismatch");
        }
        Ok((repository, reference))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the close invokes the worktree package's bound transport after its journal stands"
    )]
    pub(crate) fn release(
        &self,
        project: &Path,
        worktree_cli: &Path,
        item: &str,
        delivery: &state::BoxDelivery,
    ) -> CheckpointRelease {
        let (repository, base_ref) = match self.delivery_binding(delivery) {
            Ok(binding) => binding,
            Err(cause) => return CheckpointRelease::kept(cause),
        };
        if !credential_free_checkpoint_url(&self.destination) {
            return CheckpointRelease::kept("destination-url-refused");
        }
        let out = host::run_tagged_in(
            "close",
            "worktree",
            worktree_cli,
            "publication-delete-checkpoint",
            &[
                "publication-delete-checkpoint",
                item,
                repository,
                base_ref,
                &self.reference,
                &self.head,
                &self.destination,
            ],
            Place {
                cwd: Some(project),
                env: settings::worktree_env(),
            },
            READ,
        );
        match out {
            Ok(out) if out.status.success() => match host::stdout_text(&out).trim() {
                "checkpoint-deleted" => CheckpointRelease::Deleted,
                "checkpoint-unconfirmed" => CheckpointRelease::unconfirmed("delete-reply-unread"),
                "checkpoint-absent" => CheckpointRelease::Absent,
                "checkpoint-kept symbolic-ref" => CheckpointRelease::kept("symbolic-ref"),
                "checkpoint-kept tip-changed" => CheckpointRelease::kept("tip-changed"),
                "checkpoint-unconfirmed origin-mismatch" => {
                    CheckpointRelease::unconfirmed("origin-mismatch")
                }
                "checkpoint-kept destination-url-refused" => {
                    CheckpointRelease::kept("destination-url-refused")
                }
                "checkpoint-unconfirmed origin-unbound" => {
                    CheckpointRelease::unconfirmed("origin-unbound")
                }
                "checkpoint-unconfirmed ref-unread" => CheckpointRelease::unconfirmed("ref-unread"),
                "checkpoint-kept ref-rejected" => CheckpointRelease::kept("ref-rejected"),
                _ => CheckpointRelease::unconfirmed("release-reply-unread"),
            },
            Ok(out) => CheckpointRelease::unconfirmed(format!("release-failed: {}", out.status)),
            Err(error) => {
                CheckpointRelease::unconfirmed(format!("release-failed: {}", error.key()))
            }
        }
    }
}

impl RecordPush {
    fn publication_mode(&self) -> Option<PublicationMode> {
        match self {
            Self::Branch { preserve: true, .. } => Some(PublicationMode::Preserve),
            Self::Checkpoint { round: Some(_), .. } => Some(PublicationMode::Checkpoint),
            Self::Branch { .. } | Self::Checkpoint { .. } => Some(PublicationMode::Branch),
            Self::Prepare { .. } => Some(PublicationMode::PrepareBase),
            Self::Publish { .. } => Some(PublicationMode::ToBase),
            Self::CheckShared { .. }
            | Self::Retry { .. }
            | Self::CheckLiveRound { .. }
            | Self::CheckConflictRestack { .. }
            | Self::RecordRestackValidation { .. }
            | Self::ValidatePublication { .. } => None,
        }
    }

    fn worktree(&self) -> &Path {
        match self {
            RecordPush::Branch { worktree, .. }
            | RecordPush::Checkpoint { worktree, .. }
            | RecordPush::Prepare { worktree }
            | RecordPush::Publish { worktree, .. }
            | RecordPush::ValidatePublication { worktree, .. }
            | RecordPush::CheckShared { worktree, .. }
            | RecordPush::Retry { worktree, .. }
            | RecordPush::CheckLiveRound { worktree, .. }
            | RecordPush::CheckConflictRestack { worktree, .. }
            | RecordPush::RecordRestackValidation { worktree, .. } => worktree,
        }
    }

    fn word(&self) -> &'static str {
        match self {
            RecordPush::Branch { .. } => "branch",
            RecordPush::Checkpoint { .. } => "checkpoint",
            RecordPush::Prepare { .. } => "prepare",
            RecordPush::Publish { .. } => "publish",
            RecordPush::ValidatePublication { .. } => "validate-publication",
            RecordPush::CheckShared { .. } => "check-shared",
            RecordPush::Retry { .. } => "retry",
            RecordPush::CheckLiveRound { .. } => "check-live-round",
            RecordPush::CheckConflictRestack { .. } => "check-conflict-restack",
            RecordPush::RecordRestackValidation { .. } => "record-restack-validation",
        }
    }

    /// Whether the mode can move the item's branch or the base on the
    /// remote.
    fn publishes(&self) -> bool {
        match self {
            RecordPush::Branch { .. }
            | RecordPush::Checkpoint { .. }
            | RecordPush::Prepare { .. }
            | RecordPush::Publish { .. } => true,
            RecordPush::Retry { .. }
            | RecordPush::ValidatePublication { .. }
            | RecordPush::CheckShared { .. }
            | RecordPush::CheckLiveRound { .. }
            | RecordPush::CheckConflictRestack { .. }
            | RecordPush::RecordRestackValidation { .. } => false,
        }
    }
}

/// One hop's reconciliation: the key it reports under, the mappings it
/// carried and the recorded commits it moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reconciled {
    pub key: &'static str,
    pub map_entries: usize,
    pub fixed_items: usize,
    pub pr_fixes: usize,
}

/// How the push answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PushStatus {
    Confirmed,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PushRun {
    pub status: PushStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// The publication's receipts, as the worktree skill printed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub base: String,
    pub before: String,
    pub commit: String,
    pub repository: String,
    pub base_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum AttemptOutcome {
    Confirmed,
    NotLanded,
    Unresolved,
    Held,
}

impl AttemptOutcome {
    fn word(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::NotLanded => "not-landed",
            Self::Unresolved => "unresolved",
            Self::Held => "held",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct AttemptOverseer {
    role: &'static str,
    item: String,
    checkout: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct AttemptResult {
    id: String,
    outcome: AttemptOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repositories: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overseer: Option<AttemptOverseer>,
}

/// The reply: what each step did, and the exit the command answers with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pushed {
    pub mode: &'static str,
    pub exit: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared_check: Option<SharedAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_round: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt: Option<AttemptResult>,
    pub reconciled: Vec<Reconciled>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<PushRun>,
    /// The restack run's stage: the run directory recorded, or
    /// `unrecorded` with its cause; the push's verdict stands either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepared: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Receipt>,
    /// Why a successful branch publication could not report hold evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_evidence_unread: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SharedAnswer {
    head: String,
    #[serde(rename = "ref")]
    reference: String,
    repository: String,
    base_ref: String,
    base_oid: String,
    expectation: String,
    mode: PublicationMode,
    attempt_id: String,
}

fn refuse(key: &'static str, fields: &[(&str, &str)]) -> Error {
    agent_runtime::Error::refused(key, fields).into()
}

/// A refusal after the push ran: the same key and fields, and the push's
/// own answer beside them.
fn after_push(error: Error, push: &PushRun) -> Error {
    let exit = push
        .exit
        .map_or_else(|| "unknown".to_owned(), |c| c.to_string());
    let mut fields: Vec<(String, String)> = error.fields();
    fields.push(("push-exit".into(), exit));
    let borrowed: Vec<(&str, &str)> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    refuse(error.key(), &borrowed)
}

fn after_attempt(error: Error, push: &PushRun, attempt: &AttemptResult) -> Error {
    let error = after_push(error, push);
    let mut fields = error.fields();
    fields.push(("attempt-id".into(), attempt.id.clone()));
    fields.push(("attempt-outcome".into(), attempt.outcome.word().into()));
    if let Some(commit) = &attempt.commit {
        fields.push(("attempt-commit".into(), commit.clone()));
    }
    let borrowed: Vec<_> = fields
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    refuse(error.key(), &borrowed)
}

/// An item key a state file path can carry.
fn valid_item(item: &str) -> bool {
    let mut bytes = item.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !item.contains("..")
}

/// `git -C dir args` through the one runner: its stdout, or `Err` with the
/// first line of its stderr where it did not succeed.
#[allow(
    clippy::disallowed_methods,
    reason = "read-only Git probes use the one runner"
)]
fn git(dir: &Path, operation: &'static str, args: &[&str]) -> std::result::Result<String, String> {
    let dir = dir.display().to_string();
    let mut argv = vec!["-C", dir.as_str()];
    argv.extend_from_slice(args);
    let out = host::run_tagged_in(
        TAG,
        "git",
        Path::new("git"),
        operation,
        &argv,
        Place::default(),
        READ,
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(host::stderr_text(&out)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned());
    }
    Ok(host::stdout_text(&out))
}

fn head(worktree: &Path) -> Result<String> {
    git(worktree, "rev-parse", &["rev-parse", "HEAD"]).map_err(|cause| {
        refuse(
            "not-worktree",
            &[("path", &worktree.display().to_string()), ("cause", &cause)],
        )
    })
}

/// A detached checkout has no matching checked-out branch.
pub(super) fn matches_branch_tip(
    worktree: &Path,
    reference: &str,
    head: &str,
) -> std::result::Result<bool, String> {
    let attached = git(
        worktree,
        "publication-ref",
        &[
            "for-each-ref",
            "--format=%(HEAD) %(refname) %(objectname)",
            reference,
        ],
    )
    .map_err(|cause| format!("publication-ref: {cause}"))?;
    Ok(attached == format!("* {reference} {head}"))
}

/// Bind the clean-worktree report to the ref and commit the push sent.
fn clean_hold_base<'a>(
    worktree: &Path,
    send: &'a SendIdentity,
) -> std::result::Result<Option<&'a str>, String> {
    let read_git = |operation, args: &[&str]| {
        git(worktree, operation, args).map_err(|cause| format!("{operation}: {cause}"))
    };
    if !matches_branch_tip(worktree, &send.reference, &send.head)?
        || !read_git(
            "publication-status",
            &[
                "--no-optional-locks",
                "status",
                "--porcelain",
                "--untracked-files=all",
            ],
        )?
        .is_empty()
    {
        return Ok(None);
    }
    let base = send
        .base_oid
        .as_deref()
        .ok_or("publication-base: unrecorded")?;
    Ok(matches_branch_tip(worktree, &send.reference, &send.head)?.then_some(base))
}

/// Use the same evidence owner when Git confirms a send or a retry
/// observes it. The proof is advisory to the transport result.
fn record_hold_evidence(
    attempt: &mut Value,
    worktree: &Path,
    send: &SendIdentity,
) -> Option<String> {
    if attempt["state"] != "confirmed"
        || !matches!(attempt["mode"].as_str(), Some("branch" | "checkpoint"))
        || attempt["preserve"] == true
        || attempt.get("round").is_some()
    {
        return None;
    }
    match clean_hold_base(worktree, send) {
        Ok(Some(base)) => {
            attempt["clean_worktree"] = json!(true);
            attempt["hold_base"] = json!(base);
            None
        }
        Ok(None) => None,
        Err(cause) => {
            let diagnostic = format!("hold-evidence-unread head={} cause={cause}", send.head);
            attempt["hold_evidence_unread"] = json!(diagnostic);
            Some(diagnostic)
        }
    }
}

/// The worktree the request names, resolved: a directory git reads as a
/// checkout, and its own git directory.
fn resolve(worktree: &Path) -> Result<(PathBuf, PathBuf)> {
    let resolved = fs::canonicalize(worktree)
        .ok()
        .filter(|p| fs::metadata(p).is_ok_and(|m| m.is_dir()))
        .ok_or_else(|| {
            refuse(
                "not-directory",
                &[("path", &worktree.display().to_string())],
            )
        })?;
    let git_dir = git(
        &resolved,
        "absolute-git-dir",
        &["rev-parse", "--absolute-git-dir"],
    )
    .map_err(|cause| {
        refuse(
            "not-worktree",
            &[("path", &resolved.display().to_string()), ("cause", &cause)],
        )
    })?;
    Ok((resolved, PathBuf::from(git_dir)))
}

/// Refuse a publishing push from a worktree a `read_only` launch put its
/// record in. Absent, or empty as a hosted writing launch puts it, holds
/// nothing; a plain file holding bytes, or an entry of any other kind,
/// refuses; one that cannot be read refuses by its cause, since an unread
/// record proves no writing lane.
fn not_read_only(item: &str, git_dir: &Path) -> Result<()> {
    let record = crate::marker::read_only_path(git_dir);
    let held = match fs::symlink_metadata(&record) {
        Ok(meta) => !meta.is_file() || meta.len() > 0,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => {
            return Err(agent_runtime::Error::io("read-only-record-read", &record, e).into());
        }
    };
    if held {
        return Err(refuse(
            "push-read-only",
            &[("issue", item), ("record", &record.display().to_string())],
        ));
    }
    Ok(())
}

fn shared_unread(item: &str, cause: &str) -> Error {
    refuse(
        "push-shared-evidence-unread",
        &[("item", item), ("cause", cause)],
    )
}

fn hosted_publisher(worktree: &Path, item: &str) -> Result<bool> {
    let checkout = crate::marker::checkout(worktree)?;
    let path = crate::marker::launch_path(&checkout.common, item);
    path.try_exists()
        .map_err(|e| shared_unread(item, &e.to_string()))
}

/// Git and its transport may print credentials in an error URL. Preserve
/// the cause class and operation while keeping the transport's text private.
fn shared_git_cause(stderr: &[u8]) -> &'static str {
    let stderr = String::from_utf8_lossy(stderr);
    [
        ("Authentication failed", "authentication-failed"),
        ("could not read Username", "credential-unavailable"),
        ("Permission denied", "permission-denied"),
        ("Could not resolve host", "host-unresolved"),
        ("Could not resolve hostname", "host-unresolved"),
        ("repository not found", "repository-unavailable"),
        ("Repository not found", "repository-unavailable"),
        (
            "does not appear to be a git repository",
            "repository-unavailable",
        ),
        (
            "refusing to merge unrelated histories",
            "unrelated-histories",
        ),
        ("bad object", "object-unreadable"),
    ]
    .into_iter()
    .find_map(|(text, cause)| stderr.contains(text).then_some(cause))
    .unwrap_or("git-failed")
}

#[allow(
    clippy::disallowed_methods,
    reason = "record-push seeds the existing attempt path before the worktree transport takes it"
)]
fn seed_shared_check(
    attempt: &Path,
    path: &Path,
    settings: &Settings,
    flags: &settings::Flags,
    item: &str,
) -> Result<String> {
    let state_dir = std::path::absolute(&settings.state_dir)
        .map_err(|e| shared_unread(item, &e.to_string()))?;
    let item_file = std::path::absolute(path).map_err(|e| shared_unread(item, &e.to_string()))?;
    let context =
        json!({"state_dir": state_dir, "item_file": item_file, "private_env": flags.private_env});
    let seed = json!({
        "phase": "preparing",
        "version": ATTEMPT_VERSION,
        "publisher": std::process::id(),
        "shared_check": &context,
    });
    let doc = serde_json::from_value(seed)?;
    record::create_document(attempt, &doc)?;
    Ok(context.to_string())
}

#[allow(
    clippy::disallowed_methods,
    reason = "reads path evidence from local Git objects"
)]
fn shared_git(
    worktree: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, String> {
    let out = host::run_tagged_in(
        TAG,
        "git",
        Path::new("git"),
        operation,
        args,
        Place {
            cwd: Some(worktree),
            env: &shared_local_git_env(),
        },
        READ,
    )
    .map_err(|error| format!("{operation}: {}", error.key()))?;
    if !out.status.success() {
        return Err(format!(
            "{operation}: {} {}",
            shared_git_cause(&out.stderr),
            out.status
        ));
    }
    Ok(out.stdout)
}

fn shared_local_git_env() -> [(&'static str, &'static std::ffi::OsStr); 2] {
    [
        ("LC_ALL", std::ffi::OsStr::new("C")),
        ("GIT_NO_LAZY_FETCH", std::ffi::OsStr::new("1")),
    ]
}

fn pushed_shared_tip(
    settings: &Settings,
    worktree: &Path,
    send: &SharedSend,
    lane: &state::Lane,
    reference: &str,
    intents: &[agent_runtime::intent::Intent],
) -> std::result::Result<Option<(String, String)>, String> {
    let mut reference = reference.to_owned();
    use crate::watch::hosted;
    if let Some(host) = lane.mail_host() {
        let scripts = crate::watch::overseer::scripts_dir(&settings.roots.project);
        let rooted = hosted::publication_root(lane, intents, || Some(READ))?;
        let root = hosted::mail_root(&rooted)?;
        let attached = hosted::worktree_head_evidence(&scripts, host, &lane.item, root, false)?
            .ok_or_else(|| "holder-branch-detached".to_owned())?;
        reference = format!("refs/heads/{}", attached.branch);
    } else if !lane.session_channel()
        && let Some(root) = &lane.mail_root
    {
        reference = git(
            Path::new(root),
            "shared-holder-branch",
            &["symbolic-ref", "--quiet", "HEAD"],
        )?;
    }
    if publication_branch(&reference).is_none() {
        return Err("invalid-holder-branch".to_owned());
    }
    let oid = publication_peer(settings, worktree, send, &reference, None)?;
    Ok((!oid.is_empty()).then_some((reference, oid)))
}

#[allow(
    clippy::disallowed_methods,
    reason = "Worktree revalidates and pins the bound fetch before reading a peer"
)]
fn publication_peer(
    settings: &Settings,
    worktree: &Path,
    send: &SharedSend,
    reference: &str,
    expected: Option<&str>,
) -> std::result::Result<String, String> {
    #[derive(Deserialize)]
    struct PeerTip {
        version: u32,
        oid: String,
    }
    let path = worktree.to_string_lossy();
    let mut args = vec![
        "publication-peer",
        &path,
        send.mode.word(),
        &send.expectation,
        &send.repository,
        reference,
    ];
    args.extend(expected);
    let out = host::run_tagged_in_own_group(
        TAG,
        "worktree",
        &settings.worktree_cli,
        "publication-peer",
        &args,
        Place {
            cwd: Some(&settings.roots.project),
            env: settings::worktree_env(),
        },
        READ,
    )
    .map_err(|error| format!("publication-peer: {}", error.key()))?;
    if !out.status.success() {
        return Err(format!("publication-peer: {}", out.status));
    }
    serde_json::from_slice::<PeerTip>(&out.stdout)
        .ok()
        .filter(|tip| {
            tip.version == ATTEMPT_VERSION
                && expected.map_or(tip.oid.is_empty() || publication_oid(&tip.oid), |oid| {
                    tip.oid == oid
                })
        })
        .map(|tip| tip.oid)
        .ok_or_else(|| "publication-peer: invalid-answer".to_owned())
}

/// A trial merge as `git merge-tree --write-tree --name-only -z` writes it.
pub(crate) struct TrialMerge<'a> {
    pub tree: &'a str,
    /// Every conflicted path; empty for a clean merge.
    pub conflicts: BTreeSet<&'a str>,
}

/// Git's NUL-delimited merge-tree output: a clean merge writes its tree
/// alone, and a merge with conflicts adds its conflicted index paths and
/// structured records for conflicts such as directory renames without
/// stages. Not every conflict kind has a space after `CONFLICT`: git
/// 2.56.1 names a directory rename split
/// `CONFLICT(directory rename unclear split)`, so the word alone marks a
/// conflict. `None` is output of neither shape.
/// https://git-scm.com/docs/git-merge-tree/2.41.0#_output
pub(crate) fn trial_merge(bytes: &[u8]) -> Option<TrialMerge<'_>> {
    let mut fields = std::str::from_utf8(bytes)
        .ok()?
        .strip_suffix('\0')?
        .split('\0')
        .peekable();
    let tree = fields.next().filter(|tree| publication_oid(tree))?;
    let mut conflicts = BTreeSet::new();
    if fields.peek().is_none() {
        return Some(TrialMerge { tree, conflicts });
    }
    loop {
        let field = fields.next()?;
        if field.is_empty() {
            break;
        }
        conflicts.insert(field);
    }
    while let Some(count) = fields.next() {
        let count = count.parse::<usize>().ok()?;
        let affected: Vec<_> = fields.by_ref().take(count).collect();
        if affected.len() != count {
            return None;
        }
        let kind = fields.next()?;
        fields.next()?; // Human message. Only Git's stable kind classifies it.
        if kind.starts_with("CONFLICT") {
            conflicts.extend(affected);
        }
    }
    (!conflicts.is_empty()).then_some(TrialMerge { tree, conflicts })
}

#[allow(
    clippy::disallowed_methods,
    reason = "runs the worktree skill's existing merge trial on pinned commits"
)]
fn check_shared_trial(
    settings: &Settings,
    worktree: &Path,
    item: &str,
    send: &SharedSend,
    evidence: &admission::SharedPublicationEvidence,
    holder: &admission::SharedPublicationHolder,
) -> Result<()> {
    let unread = |cause: &str| {
        refuse(
            "push-shared-evidence-unread",
            &[("item", item), ("holder", &holder.item), ("cause", cause)],
        )
    };
    if !publication_oid(&holder.head) || publication_branch(&holder.reference).is_none() {
        return Err(unread("invalid-holder-tip"));
    }
    if shared_git(
        worktree,
        "shared-object",
        &["cat-file", "-e", &format!("{}^{{commit}}", holder.head)],
    )
    .is_err()
    {
        publication_peer(
            settings,
            worktree,
            send,
            &holder.reference,
            Some(&holder.head),
        )
        .map_err(|cause| unread(&cause))?;
    }
    let head = &send.head;
    let range = format!("{head}...{}", holder.head);
    let changed = shared_git(
        worktree,
        "shared-paths",
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            &range,
            "--",
        ],
    )
    .map_err(|cause| unread(&cause))?;
    let changed = std::str::from_utf8(&changed).map_err(|_| unread("invalid-shared-paths"))?;
    if !changed.is_empty() && !changed.ends_with('\0') {
        return Err(unread("incomplete-shared-paths"));
    }
    if !changed
        .split_terminator('\0')
        .any(|file| evidence.includes(holder, file))
    {
        return Ok(());
    }
    let base_reading = settings
        .worktree_cli
        .with_file_name("lib")
        .join("base-reading.sh");
    let command = r#"source "$1" || exit 2
merge_trial "$2" "$3" --paths git
case "$MERGE_TRIAL" in clean) exit 0;; conflicts) exit 1;; *) exit 2;; esac"#;
    let bash = crate::ready::on_path("bash")
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(|| unread("bash-unavailable"))?;
    let out = host::run_tagged_in(
        TAG,
        "bash",
        &bash,
        "shared-trial",
        &[
            "-c",
            command,
            "shared-trial",
            &base_reading.to_string_lossy(),
            head,
            &holder.head,
        ],
        Place {
            cwd: Some(worktree),
            env: &shared_local_git_env(),
        },
        READ,
    )
    .map_err(|error| unread(error.key()))?;
    let trial = trial_merge(&out.stdout);
    match out.status.code() {
        Some(0)
            if trial
                .as_ref()
                .is_some_and(|trial| trial.conflicts.is_empty()) =>
        {
            Ok(())
        }
        Some(0) => Err(unread("invalid-trial-output")),
        Some(1) => {
            let paths = trial
                .filter(|trial| !trial.conflicts.is_empty())
                .ok_or_else(|| unread("invalid-trial-output"))?
                .conflicts;
            if let Some(path) = paths
                .into_iter()
                .find(|path| evidence.includes(holder, path))
            {
                return Err(refuse(
                    "push-shared-conflict",
                    &[("item", item), ("file", path), ("holder", &holder.item)],
                ));
            }
            Ok(())
        }
        _ => Err(unread(&format!(
            "shared-trial-failed: {} {}",
            shared_git_cause(&out.stderr),
            out.status
        ))),
    }
}

fn check_shared(
    settings: &Settings,
    worktree: &Path,
    item: &str,
    send: &SharedSend,
    env: &Env,
) -> Result<()> {
    if !publication_oid(&send.head)
        || publication_branch(&send.reference).is_none()
        || !send.transport.valid()
        || send.repositories.is_empty()
    {
        return Err(shared_unread(item, "invalid-send-identity"));
    }
    let repository = send.repository.strip_prefix("github.com/");
    let evidence = if hosted_publisher(worktree, item)? {
        let repo = repository
            .ok_or_else(|| shared_unread(item, "hosted-publication-repository-unavailable"))?;
        crate::mailbox::Mailbox::new(settings.lane_mail_cli.clone()).request_shared_publication(
            worktree,
            &PublicationRequest::new(
                item,
                repo,
                &send.reference,
                &send.head,
                send.transport.clone(),
            ),
            settings.watch.get()?.mail_interval,
            &agent_runtime::clock::SystemClock,
        )?
    } else {
        let fleet = record::fleet_path(&settings.state_dir);
        let evidence = admission::shared_publication_evidence(
            &fleet,
            item,
            env,
            |lane, _scoped, _intents| {
                if repository.is_some_and(|repo| {
                    lane.repo
                        .as_deref()
                        .is_none_or(|registered| !registered.eq_ignore_ascii_case(repo))
                }) {
                    return Err(shared_unread(item, "publisher-repository-mismatch"));
                }
                if let Some(root) = &lane.mail_root {
                    let root = fs::canonicalize(root)
                        .map_err(|_| shared_unread(item, "publisher-worktree-unread"))?;
                    if root != worktree {
                        return Err(shared_unread(item, "publisher-worktree-mismatch"));
                    }
                }
                Ok(())
            },
            |lane, reference, intents| {
                pushed_shared_tip(settings, worktree, send, lane, reference, intents)
            },
        )?;
        let Some(evidence) = evidence else {
            return Ok(());
        };
        evidence
    };
    for holder in &evidence.holders {
        check_shared_trial(settings, worktree, item, send, &evidence, holder)?;
    }
    Ok(())
}

/// A record resolved for other arguments would have another item's commits
/// rewritten, so the record must name this item and this worktree before
/// anything runs; an empty recorded worktree is taken as it stands.
fn bind(doc: &Document, item: &str, worktree: &Path) -> Result<()> {
    let recorded = doc.get("issue_id").and_then(Value::as_str).unwrap_or("");
    if recorded != item {
        return Err(refuse(
            "issue-mismatch",
            &[("issue", item), ("recorded", recorded)],
        ));
    }
    let tree = doc.get("worktree").and_then(Value::as_str).unwrap_or("");
    if !tree.is_empty() {
        let resolved = fs::canonicalize(tree)
            .map_err(|_| refuse("state-worktree", &[("issue", item), ("path", tree)]))?;
        if resolved != worktree {
            return Err(refuse(
                "worktree-mismatch",
                &[
                    ("issue", item),
                    ("recorded", &resolved.display().to_string()),
                    ("worktree", &worktree.display().to_string()),
                ],
            ));
        }
    }
    Ok(())
}

fn checkpoint_worktree(doc: &Document, item: &str) -> Result<PathBuf> {
    let tree = doc
        .get("worktree")
        .and_then(Value::as_str)
        .filter(|tree| !tree.is_empty())
        .ok_or_else(|| refuse("checkpoint-worktree", &[("issue", item)]))?;
    fs::canonicalize(tree)
        .map_err(|_| refuse("checkpoint-worktree", &[("issue", item), ("path", tree)]))
}

fn current_checkpoint(
    settings: &Settings,
    worktree: &Path,
    item: &str,
    id: &str,
) -> Result<RoundCheckpoint> {
    let receipt = super::artifact::checkpoint_head(
        settings,
        &super::artifact::Identity {
            worktree: worktree.to_path_buf(),
            issue: item.to_owned(),
            round_id: id.to_owned(),
        },
    )?;
    let current = head(worktree)?;
    if receipt != current {
        return Err(refuse(
            "checkpoint-head",
            &[("round", id), ("receipt", &receipt), ("head", &current)],
        ));
    }
    Ok(RoundCheckpoint {
        id: id.to_owned(),
        head: receipt,
    })
}

fn check_checkpoint_request(
    path: &Path,
    doc: Option<&Document>,
    settings: &Settings,
    worktree: &Path,
    item: &str,
    round: &RoundCheckpoint,
) -> Result<()> {
    let inactive = || refuse("checkpoint-round", &[("round", &round.id)]);
    let doc = doc.ok_or_else(inactive)?;
    if doc.get("dev_round_id").and_then(Value::as_str) != Some(&round.id) {
        return Err(inactive());
    }
    let base = state::ItemState::view(path, doc)?
        .stages
        .into_iter()
        .find(|stage| {
            stage.kind != state::StageKind::Validate
                && stage.end.is_none()
                && stage.round_id.as_deref() == Some(&round.id)
        })
        .and_then(|stage| stage.checkpoint_base)
        .ok_or_else(inactive)?;
    if checkpoint_worktree(doc, item)? != worktree {
        return Err(refuse("checkpoint-worktree", &[("issue", item)]));
    }
    let current = current_checkpoint(settings, worktree, item, &round.id)?;
    if *round != current || round.head == base {
        return Err(refuse(
            "checkpoint-head",
            &[
                ("round", &round.id),
                ("head", &round.head),
                ("receipt", &current.head),
                ("base", &base),
            ],
        ));
    }
    Ok(())
}

pub(super) fn confirm_checkpoint(
    path: &Path,
    doc: &Document,
    settings: &Settings,
    id: &str,
    base: &str,
) -> Result<()> {
    let item = state::item_of(path).unwrap_or_default();
    let worktree = checkpoint_worktree(doc, item)?;
    bind(doc, item, &worktree)?;
    let round = current_checkpoint(settings, &worktree, item, id)?;
    if round.head == base {
        return Ok(());
    }
    let (send, plan) = checkpoint_attempts(doc)
        .filter(|attempt| attempt["state"] == "confirmed")
        .filter_map(|attempt| {
            let recorded: RoundCheckpoint =
                serde_json::from_value(attempt["round"].clone()).ok()?;
            let send: SendIdentity = serde_json::from_value(attempt["send"].clone()).ok()?;
            let plan = PublicationPlan::recorded(attempt).ok()?;
            (recorded == round
                && round.matches(item, &send)
                && plan.mode == PublicationMode::Checkpoint)
                .then_some((send, plan))
        })
        .next()
        .ok_or_else(|| {
            refuse(
                "checkpoint-unconfirmed",
                &[
                    ("round", id),
                    ("head", &round.head),
                    ("ref", &round.reference(item)),
                ],
            )
        })?;
    send.confirm_live(&worktree, settings, false, &plan)
}

/// Whether `path` stands, read three-valued: an unreadable path is no
/// answer.
fn stands(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refuse(
            "round-read",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )),
    }
}

/// The active fix round in flight: the record's `dev_round_id` whose round
/// record stands in the worktree with no receipt of the round beside it,
/// bare or keyed by its run, no paths ask, and whose stage has not ended. A
/// rebase would move every commit out from under it. A hand `accept-result`
/// ends the stage and writes no receipt, and a round paused on a paths ask
/// returns with none: no dev agent works the round after either.
fn live_round(path: &Path, doc: &Document, item: &str, worktree: &Path) -> Result<Option<String>> {
    let round = doc
        .get("dev_round_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if round.is_empty() {
        return Ok(None);
    }
    let tmp = worktree.join("tmp");
    if !stands(&tmp.join(format!("dev-round-{item}-{round}.json")))? {
        return Ok(None);
    }
    for end in [
        format!("dev-return-{item}-{round}.json"),
        format!("paths-ask-{item}-{round}.md"),
    ] {
        if stands(&tmp.join(end))? {
            return Ok(None);
        }
    }
    let keyed = format!("dev-return-{item}-{round}-");
    let receipt = fs::read_dir(&tmp)
        .map_err(|e| refuse("round-read", &[("cause", &e.to_string())]))?
        .filter_map(std::result::Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(&keyed) && n.ends_with(".json"))
        });
    if receipt {
        return Ok(None);
    }
    let ended = validate::stages(path, doc)?.iter().any(|s| {
        s.kind != state::StageKind::Validate
            && s.round_id.as_deref() == Some(round)
            && s.end.is_some()
    });
    Ok((!ended).then(|| round.to_owned()))
}

/// The worktree-private map every rewrite records its hops in, where the
/// worktree skill asks git for it.
fn map_file(worktree: &Path) -> Result<PathBuf> {
    let refused = |cause: &str| {
        refuse(
            "restack-map-path",
            &[
                ("worktree", &worktree.display().to_string()),
                ("cause", cause),
            ],
        )
    };
    let path = git(worktree, "git-path", &["rev-parse", "--git-path", MAP])
        .map_err(|cause| refused(&cause))?;
    if path.is_empty() {
        return Err(refused("empty git path"));
    }
    let path = PathBuf::from(path);
    Ok(if path.is_absolute() {
        path
    } else {
        worktree.join(path)
    })
}

fn restack_hops(map: &Path) -> Result<Option<Vec<Hop>>> {
    match fs::read_to_string(map) {
        Ok(text) => match proof::hops(&text) {
            Ok(hops) => Ok(Some(hops)),
            Err(e) if e.cause == "rebase-unmapped" => Ok(None),
            Err(e) => Err(refuse(
                "rebase-map-unreadable",
                &[("cause", e.cause), ("line", &e.line.to_string())],
            )),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Some(Vec::new())),
        Err(error) => Err(refuse(
            "rebase-map-unreadable",
            &[
                ("path", &map.display().to_string()),
                ("cause", &error.to_string()),
            ],
        )),
    }
}

/// The emitter orders old commits oldest first, even when rebase orders
/// the rewritten commits differently. An all-dropped hop has no new side
/// to compare, so only the guarded branch move can bind its candidate.
fn hop_source<'a>(worktree: &Path, hop: &'a Hop, candidate: &str) -> Result<Option<&'a str>> {
    let Some((original, _)) = hop.last() else {
        return Ok(None);
    };
    let reaches = hop.iter().any(|(_, new)| new == candidate)
        || (hop.iter().all(|(_, new)| new == "dropped")
            && base_move(worktree, original, candidate)?);
    Ok(reaches.then_some(original.as_str()))
}

/// A clean retry may follow the unvalidated conflict. Walk back to the
/// oldest linked rewrite; an ordinary commit can separate earlier hops.
pub(crate) fn pre_restack_head(worktree: &Path, head: &str) -> Result<Option<String>> {
    let Some(hops) = restack_hops(&map_file(worktree)?)? else {
        return Ok(None);
    };
    let mut source = None;
    for hop in hops.iter().rev() {
        let Some(original) = hop_source(worktree, hop, source.unwrap_or(head))? else {
            break;
        };
        source = Some(original);
    }
    Ok(source.map(str::to_owned))
}

/// The guarded restack workflow's admission, before it runs worktree.
/// The map binds the admission's original head to the rewritten head.
/// Keep that head when consuming the map, until publication is confirmed.
/// A force-push lease remains the worktree publisher's authority.
#[derive(Debug, Serialize, Deserialize)]
struct RestackLanding {
    original: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<String>,
    at: u64,
    round: Option<String>,
}

impl RestackLanding {
    fn read(doc: &Document, item: &str, worktree: &Path) -> Result<Option<Self>> {
        let Some(value) = doc.get(LANDING) else {
            return Ok(None);
        };
        bind(doc, item, worktree)?;
        let landing: Self = serde_json::from_value(value.clone())
            .map_err(|e| refuse("restack-landing-unreadable", &[("cause", &e.to_string())]))?;
        let stopped = doc.get("post_pr_stop").and_then(|stop| stop["at"].as_u64());
        let current = doc.get("dev_round_id").and_then(Value::as_str);
        Ok(
            ((current == landing.round.as_deref() || landing.precedes(doc, current))
                && stopped.is_none_or(|at| at < landing.at))
            .then_some(landing),
        )
    }

    /// The restack's own validation round begins after the landing: its
    /// admitted run checks the exact restacked tree, so it keeps the
    /// landing until the push confirms. A round begun before the landing
    /// is not one the restack minted.
    fn precedes(&self, doc: &Document, round: Option<&str>) -> bool {
        let Some(round) = round.filter(|round| !round.is_empty()) else {
            return false;
        };
        doc.get("stages")
            .and_then(Value::as_array)
            .is_some_and(|stages| {
                stages.iter().any(|stage| {
                    stage["kind"] != "validate"
                        && stage["round_id"].as_str() == Some(round)
                        && stage["start"]
                            .as_u64()
                            .is_some_and(|start| start >= self.at)
                })
            })
    }

    fn reaches_head(&self, worktree: &Path, map: &Path, head: &str) -> Result<bool> {
        let Some(hops) = restack_hops(map)? else {
            return Ok(false);
        };
        let start = self.head.as_deref().unwrap_or(&self.original);
        if head == start {
            return Ok(self.head.is_some());
        }
        let mut candidate = head;
        for hop in hops.iter().rev() {
            let Some(original) = hop_source(worktree, hop, candidate)? else {
                break;
            };
            if original == start {
                return Ok(true);
            }
            candidate = original;
        }
        // A renewed landing can move again with zero commits in the
        // replay range. The worktree emits no hop for that fast-forward.
        Ok(self.head.is_some()
            && base_move(worktree, start, head)?
            && git(worktree, "restack-base", &["merge-base", start, head])
                .map_err(|cause| refuse("restack-base", &[("cause", &cause)]))?
                == start)
    }

    /// The last validation for this head must have an acceptable native
    /// result. A restack with no run yet still owes validation.
    fn ready(&self, worktree: &Path, item: &str, head: &str) -> Result<bool> {
        if conflict_marker(worktree, item)?.is_some() {
            return Ok(!matches!(
                conflict_validation(
                    worktree,
                    &files::runs(worktree)?,
                    head,
                    ConflictNeed::default()
                )?,
                Some(ConflictValidation::Unproved)
            ));
        }
        let run = files::runs(worktree)?
            .into_iter()
            .filter(|run| run.get("head") == head)
            .max_by_key(|run| (run.get("start").parse::<u64>().ok(), run.dir.clone()));
        let Some(run) = run else { return Ok(true) };
        run.record()?;
        Ok(matches!(run.verdict()?, "pass" | "pending"))
    }
}

struct ConflictMarker {
    validated_head: Option<String>,
}

fn conflict_marker(worktree: &Path, item: &str) -> Result<Option<ConflictMarker>> {
    let marker = worktree
        .join("tmp")
        .join(format!("restack-conflict-{item}"));
    match fs::read_to_string(&marker) {
        Ok(text) if text.trim() == "conflict" => Ok(Some(ConflictMarker {
            validated_head: None,
        })),
        Ok(ref text)
            if let Some(head) = text.trim().strip_prefix("conflict ")
                && full_base_oid(head) =>
        {
            Ok(Some(ConflictMarker {
                validated_head: Some(head.to_owned()),
            }))
        }
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && fs::symlink_metadata(&marker)
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        _ => Err(refuse(
            "restack-conflict-marker-unreadable",
            &[("path", &marker.display().to_string())],
        )),
    }
}

enum ConflictValidation<'a> {
    Owed,
    Unproved,
    Passed(&'a RunFile),
}

/// What a conflict validation is judged against.
#[derive(Clone, Copy, Default)]
struct ConflictNeed<'a> {
    /// The candidate's pinned base; none takes the latest run's own.
    base: Option<&'a str>,
    admission: ConflictAdmission<'a>,
    queued_range: bool,
    ci: ConflictCi<'a>,
    /// The heads whose narrowed runs cite this one: a source among them
    /// closes a cycle, which proves nothing.
    citing: &'a [&'a str],
}

#[derive(Clone, Copy, Default)]
enum ConflictCi<'a> {
    #[default]
    Unchecked,
    Unavailable,
    Event(&'a str),
}

impl ConflictCi<'_> {
    fn covers(self, run: &RunFile, proof: &state::Proof) -> bool {
        proof.mode != state::ValidateMode::Ci
            || match self {
                Self::Unchecked => true,
                Self::Unavailable => false,
                Self::Event(event) => run.get("ci-event") == event,
            }
    }
}

/// Which passes the current declaration must still admit exactly.
#[derive(Clone, Copy, Default)]
enum ConflictAdmission<'a> {
    /// None: the reader asks only whether a pass stands.
    #[default]
    Unjudged,
    /// The head's own pass and every source its narrowed runs cite.
    Exact(&'a proof::Declaration),
    /// Every cited source alone: the caller judges the head's own pass
    /// under restacked coverage.
    Sources(&'a proof::Declaration),
}

impl<'a> ConflictAdmission<'a> {
    fn head(self) -> Option<&'a proof::Declaration> {
        match self {
            ConflictAdmission::Exact(declaration) => Some(declaration),
            ConflictAdmission::Unjudged | ConflictAdmission::Sources(_) => None,
        }
    }

    fn source(self) -> ConflictAdmission<'a> {
        match self {
            ConflictAdmission::Unjudged => ConflictAdmission::Unjudged,
            ConflictAdmission::Exact(declaration) | ConflictAdmission::Sources(declaration) => {
                ConflictAdmission::Exact(declaration)
            }
        }
    }
}

/// Whether `head`'s conflict validation in `worktree` is an exact pass that
/// `declaration` still admits: the source a later conflict's validation
/// narrows its selection from.
pub(crate) fn conflict_source_passed(
    worktree: &Path,
    head: &str,
    declaration: &proof::Declaration,
) -> Result<bool> {
    let need = ConflictNeed {
        admission: ConflictAdmission::Exact(declaration),
        ..ConflictNeed::default()
    };
    source_passed(worktree, &files::runs(worktree)?, head, need)
}

/// Whether `head`'s conflict validation passed and stands as a narrowing
/// source: no local run at its tree that started no earlier than that pass
/// failed or is unfinished. A CI-only pending record is no contrary
/// evidence.
fn source_passed(
    worktree: &Path,
    runs: &[RunFile],
    head: &str,
    need: ConflictNeed<'_>,
) -> Result<bool> {
    let Some(ConflictValidation::Passed(pass)) = conflict_validation(worktree, runs, head, need)?
    else {
        return Ok(false);
    };
    let tree = pass.get("tree");
    let start = pass.stage()?.start;
    for run in runs.iter().filter(|run| run.get("tree") == tree) {
        let stage = run.stage()?;
        if proof::unpassed_at(tree, &stage, &[]) && proof::starts_at_or_after(stage.start, start) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Ordinary CI pending records have no conflict base and cannot replace a
/// failed worker run in the workflow or the interrupted-landing reader.
fn conflict_validation<'a>(
    worktree: &Path,
    all_runs: &'a [RunFile],
    head: &str,
    need: ConflictNeed<'_>,
) -> Result<Option<ConflictValidation<'a>>> {
    let mut runs = all_runs
        .iter()
        .rev()
        .filter(|run| run.get("head") == head && !run.get("restack-conflict-base").is_empty());
    let Some(latest) = runs.next() else {
        return Ok(None);
    };
    let required_base = need
        .base
        .unwrap_or_else(|| latest.get("restack-conflict-base"));
    let start = |run: &RunFile| run.get("start").parse::<u64>().unwrap_or(u64::MAX);
    let latest_start = start(latest);
    // Directory order can choose a record only once every run in that
    // recorded second proves the candidate.
    let tied = runs.take_while(|run| proof::starts_at_or_after(start(run), latest_start));
    let tree = git(
        worktree,
        "restack-tree",
        &["rev-parse", &format!("{head}^{{tree}}")],
    )
    .map_err(|cause| refuse("restack-tree", &[("cause", &cause)]))?;
    let mut declared = true;
    for run in std::iter::once(latest).chain(tied) {
        if required_base != run.get("restack-conflict-base") {
            return Ok(Some(ConflictValidation::Unproved));
        }
        run.record()?;
        let stage = run.stage()?;
        let Some(pass) = proof::conflict_pass(&stage).filter(|pass| pass.tree == tree) else {
            return Ok(Some(ConflictValidation::Unproved));
        };
        declared &= need.ci.covers(run, pass);
        if let Some(declaration) = need.admission.head() {
            let coverage = if need.queued_range
                && run.get("ci-event") == "merge_group"
                && pass.base == required_base
                && pass.class_base.as_deref() == Some(required_base)
                && run.get("restack-conflict-source").is_empty()
            {
                proof::ConflictCoverage::QueuedRange
            } else {
                proof::ConflictCoverage::Exact
            };
            declared &= declaration.admits_conflict(pass, coverage);
        }
        // A narrowed run selected only what its resolution changed from its
        // source's passed tree, so it proves the candidate only while that
        // source's own conflict validation still passes.
        let source = run.get("restack-conflict-source");
        if !source.is_empty() {
            let mut citing = need.citing.to_vec();
            citing.push(head);
            declared &= !citing.contains(&source)
                && source_passed(
                    worktree,
                    all_runs,
                    source,
                    ConflictNeed {
                        base: None,
                        admission: need.admission.source(),
                        ci: need.ci,
                        citing: &citing,
                        ..ConflictNeed::default()
                    },
                )?;
        }
    }
    Ok(Some(if declared {
        ConflictValidation::Passed(latest)
    } else {
        ConflictValidation::Owed
    }))
}

/// `settings` judge the candidate: its declaration with the publisher's
/// programs (`validate::candidate_settings`).
fn conflict_candidate<'a>(
    worktree: &Path,
    runs: &'a [RunFile],
    marker: &ConflictMarker,
    candidate: &str,
    target: &PublicationBase,
    settings: &Settings,
    env: &Env,
) -> Result<ConflictValidation<'a>> {
    let base = target.tip.as_str();
    let declaration = proof::Declaration::of(&settings.validate);
    let repository = target.ci_repository();
    let event = if repository.is_some()
        && runs.iter().any(|run| {
            !run.get("restack-conflict-base").is_empty() && run.get("validate-mode") == "ci"
        }) {
        crate::validate::conflict_ci_admitted(
            settings,
            worktree,
            candidate,
            crate::validate::PublicationCiTarget {
                repository,
                branch: target.branch(),
                base,
                queue_policy: None,
            },
            env,
        )?
    } else {
        None
    };
    let ci = event
        .as_deref()
        .map_or(ConflictCi::Unavailable, ConflictCi::Event);
    let queued_range = event.as_deref() == Some("merge_group");
    // Any exact attempt has priority, including a pass whose declaration
    // now owes a new run.
    let exact = ConflictNeed {
        base: Some(base),
        admission: ConflictAdmission::Exact(&declaration),
        queued_range,
        ci,
        ..ConflictNeed::default()
    };
    if let Some(exact) = conflict_validation(worktree, runs, candidate, exact)? {
        return Ok(exact);
    }
    let Some(previous) = marker.validated_head.as_deref() else {
        return Ok(ConflictValidation::Owed);
    };
    if previous == candidate {
        return Ok(ConflictValidation::Owed);
    }
    let reuse = ConflictNeed {
        admission: ConflictAdmission::Sources(&declaration),
        ci,
        ..ConflictNeed::default()
    };
    let Some(ConflictValidation::Passed(run)) =
        conflict_validation(worktree, runs, previous, reuse)?
    else {
        return Ok(ConflictValidation::Owed);
    };
    let previous_base = run.get("restack-conflict-base");
    if !full_base_oid(previous_base) || previous_base == base {
        return Ok(ConflictValidation::Owed);
    }
    let operand_base = |a, b| {
        git(worktree, "restack-base", &["merge-base", "--all", a, b])
            .map_err(|cause| refuse("restack-base", &[("cause", &cause)]))
    };
    if operand_base(previous_base, previous)? != previous_base
        || operand_base(previous_base, base)? != previous_base
        || operand_base(base, candidate)? != base
    {
        return Ok(ConflictValidation::Owed);
    }
    let tree = git(
        worktree,
        "restack-tree",
        &["rev-parse", &format!("{candidate}^{{tree}}")],
    )
    .map_err(|cause| refuse("restack-tree", &[("cause", &cause)]))?;
    let validated_tree = run.get("tree");
    let source = run.stage()?;
    let branch_base = operand_base(previous, base)?;
    if proof::conflict_reuse(
        &source,
        &declaration,
        candidate,
        |base| base == previous_base && base == branch_base,
        || crate::validate::docs_only(settings, worktree, candidate, base) == Some(true),
    )
    .is_none()
    {
        return Ok(ConflictValidation::Owed);
    }
    let start = source.start;
    for other in runs {
        if other.get("start").parse::<u64>().is_ok_and(|at| at < start) {
            continue;
        }
        if !other.get("restack-conflict-base").is_empty() && other.get("head") != previous {
            // A later attempt can establish a new source only through its
            // exact-head pass. An older marker cannot overtake that attempt.
            return Ok(ConflictValidation::Unproved);
        }
        let other_tree = other.get("tree");
        if [validated_tree, tree.as_str()].contains(&other_tree) {
            let stage = other.stage()?;
            if proof::unpassed_at(other_tree, &stage, &[]) {
                return Ok(ConflictValidation::Unproved);
            }
        }
    }
    if !proof::matches_clean_restack(
        worktree,
        &proof::RestackTrees {
            base,
            head: candidate,
            validated_head: previous,
            validated_tree,
        },
    )? {
        return Ok(ConflictValidation::Owed);
    }
    Ok(ConflictValidation::Passed(run))
}

/// Anchor the checkout's current tip to the mapped drop or prior owed head.
/// Git rebase records the onto commit. The worktree replay's
/// finish_replay_branch_move resets the branch to detached HEAD, then checks
/// it out again. Read both records for that route to exclude an ordinary
/// reset or unrelated checkout movement.
fn base_move(worktree: &Path, prior: &str, head: &str) -> Result<bool> {
    let read = |args: &[&str]| {
        git(worktree, "restack-reflog", args)
            .map_err(|cause| refuse("restack-reflog", &[("cause", &cause)]))
    };
    let branch = read(&["reflog", "show", "-2", "--format=%H%x09%gs", "@{0}"])?;
    let mut entries = branch.lines().filter_map(|line| line.split_once('\t'));
    let Some((tip, action)) = entries.next() else {
        return Ok(false);
    };
    if tip != head || entries.next().is_none_or(|(old, _)| old != prior) {
        return Ok(false);
    }
    if action.contains(" (finish): refs/heads/") && action.ends_with(&format!(" onto {head}")) {
        return Ok(true);
    }
    Ok(action == "branch: Reset to HEAD"
        && read(&["reflog", "show", "-1", "--format=%H%x09%gs", "HEAD"])?
            .starts_with(&format!("{head}\tcheckout: moving from {head} to ")))
}

pub(crate) fn open_restack(doc: &Document, item: &str, worktree: &Path) -> Result<Option<String>> {
    let Some(landing) = RestackLanding::read(doc, item, worktree)? else {
        return Ok(None);
    };
    let current = head(worktree)?;
    if !landing.reaches_head(worktree, &map_file(worktree)?, &current)?
        || doc.get("branch").and_then(Value::as_str)
            != Some(
                git(
                    worktree,
                    "restack-branch",
                    &["symbolic-ref", "--short", "HEAD"],
                )
                .map_err(|cause| refuse("restack-branch", &[("cause", &cause)]))?
                .as_str(),
            )
        || !landing.ready(worktree, item, &current)?
    {
        return Ok(None);
    }
    Ok(Some(current))
}

/// Record the landing head before consuming its map, or retire it when
/// direct prepare proves that this exact head is already on the base.
#[allow(
    clippy::disallowed_methods,
    reason = "the landing head committed under the item's write check before map removal"
)]
fn remember_landing(
    path: &Path,
    item: &str,
    worktree: &Path,
    map: &Path,
    locking: Locking,
    integrated: bool,
) -> Result<()> {
    record::reread(
        || {
            let Some(snapshot) = state::load(path)? else {
                return Ok(());
            };
            let Some(mut landing) = RestackLanding::read(&snapshot.doc, item, worktree)? else {
                return Ok(());
            };
            let current = head(worktree)?;
            if (integrated || landing.head.as_deref() != Some(&current))
                && landing.reaches_head(worktree, map, &current)?
            {
                let mut after = snapshot.doc.clone();
                if integrated {
                    record::delete(&mut after, LANDING);
                } else {
                    landing.head = Some(current);
                    record::set(&mut after, LANDING, serde_json::to_value(landing)?);
                }
                record::store(path, &snapshot.doc, &after, locking)?;
            }
            Ok(())
        },
        Error::key,
    )
}

/// Apply `hops` in order to the recorded commits, the item's `rebase_map`
/// and, for a restack's hops, its restack count: each hop compares a record
/// against the value the previous hop left, and a hop the map already holds
/// whole is a kept file read again, which counts no second restack.
fn apply_hops(doc: &mut Document, hops: &[Hop], key: &'static str) -> Vec<Reconciled> {
    let mut reports = Vec::new();
    for hop in hops {
        let mut seen = match doc.get("rebase_map") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        if key == RESTACK
            && hop
                .iter()
                .any(|(old, new)| seen.get(old).and_then(Value::as_str) != Some(new.as_str()))
        {
            let count = doc.get("restacks").and_then(Value::as_u64).unwrap_or(0);
            record::set(doc, "restacks", count + 1);
        }
        for (old, new) in hop {
            seen.insert(old.clone(), json!(new));
        }
        record::set(doc, "rebase_map", Value::Object(seen));
        let (fixed_items, pr_fixes) = findings::remap_commits(doc, hop);
        reports.push(Reconciled {
            key,
            map_entries: hop.len(),
            fixed_items,
            pr_fixes,
        });
    }
    reports
}

type LandingProof<'a> = (&'a Path, &'a dyn Fn(&BTreeSet<&str>) -> bool);

/// One read of the map: every hop parsed before any is applied, all of
/// them applied in one transition, then the file removed. A map that does
/// not parse whole, an item with no record, a write that does not land or a
/// file that will not go each refuse with the file kept, since it holds the
/// mappings that repair the stale commits. `before` runs after the write
/// and before the removal. At close the package keeps any unproved map.
#[allow(
    clippy::disallowed_methods,
    reason = "the map's one consumer: the hops committed under the item's write check, then the reconciled map file removed"
)]
pub(crate) fn consume(
    path: &Path,
    item: &str,
    map: &Path,
    key: &'static str,
    locking: Locking,
    landing: Option<LandingProof<'_>>,
    before: &mut dyn FnMut(),
) -> Result<Option<Vec<Reconciled>>> {
    let file = map.display().to_string();
    let text = match fs::read_to_string(map) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(refuse(
                "rebase-map-unreadable",
                &[
                    ("cause", "map-read"),
                    ("file", &file),
                    ("error", &e.to_string()),
                ],
            ));
        }
    };
    let hops = proof::hops(&text);
    // The package keeps the unproved map and reports its removal refusal.
    if landing.is_some() && hops.is_err() {
        return Ok(None);
    }
    let hops = hops.map_err(|e| {
        refuse(
            "rebase-map-unreadable",
            &[
                ("cause", e.cause),
                ("line", &e.line.to_string()),
                ("file", &file),
            ],
        )
    })?;
    if let Some((_, on_base)) = landing {
        // Later hops can rewrite a destination that never reached the base.
        let mut destinations = BTreeSet::new();
        for hop in &hops {
            for (old, _) in hop {
                destinations.remove(old.as_str());
            }
            destinations.extend(hop.iter().map(|(_, new)| new.as_str()));
        }
        // A dropped patch has no destination commit to prove against the base.
        if destinations.contains("dropped") || !on_base(&destinations) {
            return Ok(None);
        }
    }
    let state_file = path.display().to_string();
    let reports = record::reread(
        || {
            let Some(snapshot) = state::load(path)? else {
                return Err(refuse(
                    "restack-map-nostate",
                    &[("issue", item), ("state", &state_file), ("file", &file)],
                ));
            };
            if let Some((worktree, _)) = landing {
                bind(&snapshot.doc, item, worktree)?;
            }
            let mut doc = snapshot.doc.clone();
            let reports = apply_hops(&mut doc, &hops, key);
            record::store(path, &snapshot.doc, &doc, locking).map_err(|e| {
                if e.key() == "record-changed" {
                    e.into()
                } else {
                    refuse(
                        "restack-map-write",
                        &[
                            ("issue", item),
                            ("state", &state_file),
                            ("file", &file),
                            ("cause", &e.to_string()),
                        ],
                    )
                }
            })?;
            Ok(reports)
        },
        Error::key,
    );
    let reports = match reports {
        Err(error) if landing.is_some() && error.key() == "restack-map-nostate" => return Ok(None),
        result => result?,
    };
    before();
    fs::remove_file(map).map_err(|e| {
        refuse(
            "restack-map-clear",
            &[("file", &file), ("cause", &e.to_string())],
        )
    })?;
    Ok(Some(reports))
}

/// A restack run chosen for its stage: its directory, its files and its record's words.
type Chosen = (PathBuf, RunFile, Map<String, Value>);

/// The `key=value` words of a run's record line.
fn words(line: &str) -> Map<String, Value> {
    line.split(' ')
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_owned(), json!(v)))
        .collect()
}

/// The finished, timed run for `head` among `dirs`, newest by its start:
/// a run for another head is no candidate. `Err` is a run directory whose
/// record cannot be read.
fn restack_run(dirs: &[PathBuf], head: &str) -> std::result::Result<Option<Chosen>, String> {
    let mut best: Option<(i64, PathBuf, RunFile, Map<String, Value>)> = None;
    for dir in dirs {
        if !fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let run = RunFile::read(dir).map_err(|e| e.to_string())?;
        let line = words(&run.record().map_err(|e| e.to_string())?);
        let word = |k: &str| line.get(k).and_then(Value::as_str).unwrap_or("");
        if word("verdict") == "unfinished" || word("seconds").is_empty() || word("head") != head {
            continue;
        }
        let start: i64 = word("start").parse().map_err(|_| "start".to_owned())?;
        if best.as_ref().is_none_or(|(s, ..)| start > *s) {
            best = Some((start, dir.clone(), run, line));
        }
    }
    Ok(best.map(|(_, dir, run, line)| (dir, run, line)))
}

/// The restack run's stage and validation row, once per run: the
/// run's identity and times with its proof and outcome, so the proof reader
/// reads a restack range run as it reads a round's. `Ok(None)` where the
/// item has no record or no run qualifies and none was named.
#[allow(
    clippy::disallowed_methods,
    reason = "the restack stage committed under the item's write check"
)]
fn record_stage(
    path: &Path,
    dirs: &[PathBuf],
    named: bool,
    head: &str,
    skip: Option<&Value>,
    locking: Locking,
) -> std::result::Result<Option<String>, String> {
    if state::load(path).map_err(|e| e.to_string())?.is_none() {
        return Ok(None);
    }
    let Some((dir, run, line)) = restack_run(dirs, head)? else {
        return if named {
            Err("no-run".into())
        } else {
            Ok(None)
        };
    };
    let word = |k: &str| line.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let epoch =
        |k: &str| agent_runtime::clock::epoch_secs(&word(k)).ok_or_else(|| format!("timing {k}"));
    let run_dir = dir.display().to_string();
    let id = super::run_id_of(&run_dir);
    let seconds: u64 = word("seconds").parse().map_err(|_| "seconds".to_owned())?;
    let proof = run.proof().map_err(|e| e.to_string())?;
    let stage = json!({
        "kind": "validate",
        "reason": "restack",
        "round_id": Value::Null,
        "run_dir": run_dir,
        "start": epoch("started-at")?,
        "end": epoch("ended-at")?,
        "outcome": run.outcome(),
        "proof": proof,
    });
    let mut row = json!({
        "round_id": format!("restack-{id}"),
        "kind": "restack",
        "mode": word("validate-mode"),
        "seconds": seconds,
    });
    if line.contains_key("lanes") {
        row["lanes"] = json!(word("lanes"));
    }
    if line.contains_key("selection") {
        row["selection"] = json!(word("selection"));
    }
    record::reread(
        || {
            let snapshot = loaded(path)?;
            let mut doc = snapshot.doc.clone();
            let stages = record::array_mut(path, &mut doc, "stages")?;
            // A round's stage spells the run's directory from the record's
            // worktree, which may differ from the canonical one: the run's
            // id is the same in both.
            let already_recorded = stages.iter().any(|s| {
                s.get("run_dir")
                    .and_then(Value::as_str)
                    .is_some_and(|d| super::run_id_of(d) == id)
            });
            if !already_recorded {
                stages.push(stage.clone());
                record::array_mut(path, &mut doc, "validate_rounds")?.push(row.clone());
            }
            if let Some(skip) = skip {
                super::progress::set_restack_skip(path, &mut doc, skip.clone())?;
            } else if already_recorded {
                return Ok(());
            }
            Ok(record::store(path, &snapshot.doc, &doc, locking)?)
        },
        Error::key,
    )
    .map_err(|e| e.to_string())?;
    Ok(Some(run_dir))
}

/// The run directories a restack's stage chooses among: every run under the
/// worktree's `tmp/`.
fn run_dirs(worktree: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(worktree.join("tmp")) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("dev-validate-"))
        })
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs
}

/// The pre-push restack run's identity, kept in the worktree's git dir
/// beside the map, so a transport that fails after the map's removal leaves
/// the run a successful retry of the same head records.
#[allow(
    clippy::disallowed_methods,
    reason = "the push's private timing record beside the map, written whole and renamed into place"
)]
fn save_pending(pending: &Path, item: &str, head: &str, run: &PendingRun) -> std::io::Result<()> {
    let tmp = pending.with_extension(format!("{}", std::process::id()));
    let mut record = json!(run);
    record["issue"] = json!(item);
    record["head"] = json!(head);
    fs::write(&tmp, record.to_string() + "\n")?;
    fs::rename(&tmp, pending)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the push's private timing record removed once its stage is written"
)]
fn clear_pending(pending: &Path) -> std::io::Result<()> {
    match fs::remove_file(pending) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The pending identity where it names this item and this head.
#[derive(Serialize, Deserialize)]
struct PendingRun {
    #[serde(rename = "run_dir")]
    dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reused: Option<ReusedConflictRun>,
}

#[derive(Serialize, Deserialize)]
struct ReusedConflictRun {
    head: String,
    candidate_base: String,
}

fn pending_run(pending: &Path, item: &str, head: &str) -> Option<PendingRun> {
    let value: Value = serde_json::from_str(&fs::read_to_string(pending).ok()?).ok()?;
    if value["issue"] != item || value["head"] != head {
        return None;
    }
    serde_json::from_value(value).ok()
}

fn finish_restack_stage(
    path: &Path,
    pending: &Path,
    worktree: &Path,
    head: &str,
    bound_run: Option<PendingRun>,
    locking: Locking,
) -> String {
    let recorded = if let Some(run) = bound_run {
        let skip = run.reused.as_ref().map(|prior| {
            json!({
                "head": head,
                "validated_head": prior.head,
                "condition": "no-conflict",
                "paths": [],
                "conflict": {"base": prior.candidate_base, "run_dir": run.dir},
            })
        });
        let validated_head = run
            .reused
            .as_ref()
            .map_or(head, |prior| prior.head.as_str());
        record_stage(
            path,
            &[run.dir],
            true,
            validated_head,
            skip.as_ref(),
            locking,
        )
    } else {
        record_stage(path, &run_dirs(worktree), false, head, None, locking)
    };
    match recorded {
        Ok(recorded) => match clear_pending(pending) {
            Ok(()) => recorded.unwrap_or_else(|| "none".into()),
            Err(e) => format!("unrecorded cause={e}"),
        },
        Err(cause) => format!("unrecorded cause={cause}"),
    }
}

/// An older configured transport can overwrite the attempt without running
/// its shared check. Verify the selected executable before giving it the send.
#[allow(
    clippy::disallowed_methods,
    reason = "read-only help from the exact configured transport in its publication environment"
)]
fn require_shared_check(cli: &Path, cwd: &Path, item: &str) -> Result<()> {
    let help = host::run_tagged_in(
        TAG,
        "worktree",
        cli,
        "push-help",
        &["push", "--help"],
        Place {
            cwd: Some(cwd),
            env: settings::worktree_env(),
        },
        READ,
    )
    .map_err(|error| shared_unread(item, error.key()))?;
    if !help.status.success() {
        let stderr = host::stderr_text(&help);
        let repair = stderr
            .lines()
            .find(|line| {
                line.starts_with("worktree-message-library: path=")
                    && line.ends_with(" recovery=fix-links-from-main")
            })
            .unwrap_or_default();
        return Err(shared_unread(
            item,
            format!("worktree-shared-check-unread: {} {repair}", help.status).trim_end(),
        ));
    }
    if host::stdout_text(&help)
        .lines()
        .any(|line| line == "Managed attempt capability: shared-check-v2.")
    {
        return Ok(());
    }
    Err(shared_unread(item, "worktree-shared-check-unsupported"))
}

/// `worktree push` in the worktree through the one runner, in its own
/// process group so the bound ends whatever it started. A push that never
/// started pushed nothing and refuses.
#[allow(
    clippy::disallowed_methods,
    reason = "the item's one push through the worktree skill, in its own group, its attempt written first"
)]
fn push_once(
    cli: &Path,
    cwd: &Path,
    worktree: &Path,
    args: &[String],
    preserve: bool,
) -> Result<PushRun> {
    let wt = worktree.display().to_string();
    let mut argv = vec!["push", wt.as_str()];
    argv.extend(args.iter().map(String::as_str));
    let mut env = settings::worktree_env().to_vec();
    if preserve {
        env.push(("BOT_REMOTE_NAME", std::ffi::OsStr::new("origin")));
    }
    let place = Place {
        cwd: Some(cwd),
        env: &env,
    };
    match host::run_tagged_in_own_group(TAG, "worktree", cli, "push", &argv, place, BOUND) {
        Ok(out) => Ok(PushRun {
            status: match out.status.code() {
                Some(0) => PushStatus::Confirmed,
                Some(_) => PushStatus::Failed,
                None => PushStatus::Unknown,
            },
            exit: out.status.code(),
            stdout: host::stdout_text(&out),
            stderr: host::stderr_text(&out),
        }),
        Err(agent_runtime::Error::NotStarted { .. }) => Err(refuse(
            "push-not-started",
            &[("path", &cli.display().to_string())],
        )),
        Err(e) => Ok(PushRun {
            status: PushStatus::Unknown,
            exit: None,
            stdout: String::new(),
            stderr: e.to_string(),
        }),
    }
}

/// The message the preparation folds the item's commits under, where it
/// folds more than one: the item's own header, then every folded commit's
/// subject, oldest first; one commit keeps its own message and takes none.
/// The folded commits are the ones above Worktree's bound base.
/// The item's own header is the first folded one whose scope names the item
/// by the lane-own rule: the implementation round commits the item's change
/// under it and each later round refines it, while a bundled child's header
/// names one part. With no such header the item's change has no name here,
/// and the preparation refuses before it folds.
fn fold_message(worktree: &Path, item: &str, base: &str) -> Result<Option<String>> {
    let unread = |cause: String| refuse("delivery-message", &[("item", item), ("cause", &cause)]);
    let log = git(
        worktree,
        "log",
        &[
            "log",
            "--reverse",
            "--format=%H %s",
            &format!("{base}..HEAD"),
            "--",
        ],
    )
    .map_err(unread)?;
    let subjects: Vec<&str> = log
        .lines()
        .map(|line| line.split_once(' ').map_or("", |(_, subject)| subject))
        .collect();
    if subjects.len() < 2 {
        return Ok(None);
    }
    let key = item.to_ascii_lowercase();
    let header = subjects
        .iter()
        .find(|subject| crate::watch::github::scope_names(&subject.to_ascii_lowercase(), &key))
        .ok_or_else(|| {
            refuse(
                "delivery-message",
                &[
                    ("item", item),
                    ("cause", "no-item-header"),
                    ("commits", &subjects.len().to_string()),
                ],
            )
        })?;
    let mut message = format!("{header}\n\n");
    for subject in &subjects {
        message.push_str("- ");
        message.push_str(subject);
        message.push('\n');
    }
    Ok(Some(message))
}

/// The preparation's one push, its fold given the item's message in `file`
/// where `fold_message` composes one.
#[allow(
    clippy::disallowed_methods,
    reason = "the fold's private message file beside the map, written whole before the fold and removed after it"
)]
fn prepare_once(
    settings: &Settings,
    cwd: &Path,
    worktree: &Path,
    item: &str,
    file: &Path,
    target: &PublicationTarget,
) -> Result<PushRun> {
    let mut args = vec![
        "--prepare-base".to_owned(),
        "--expect-base".to_owned(),
        target.base_oid.clone(),
        "--expect-publication".to_owned(),
        target.expectation.clone(),
    ];
    if let Some(message) = fold_message(worktree, item, &target.base_oid)? {
        fs::write(file, message).map_err(|e| {
            refuse(
                "delivery-message",
                &[
                    ("item", item),
                    ("path", &file.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            )
        })?;
        args.extend(["--message-file".to_owned(), file.display().to_string()]);
    }
    let push = push_once(&settings.worktree_cli, cwd, worktree, &args, false);
    // Every fold that reads the file has it written whole first, so one left
    // behind is never read.
    let _ = fs::remove_file(file);
    push
}

/// Keep the latest attempt at its existing state path and retain prior IDs.
#[allow(
    clippy::disallowed_methods,
    reason = "the push's attempt record committed under the item's write check"
)]
fn mark_attempt(
    path: &Path,
    previous_id: Option<&str>,
    value: Value,
    landing: Option<&str>,
    locking: Locking,
) -> Result<()> {
    record::reread(
        || {
            let snapshot = loaded(path)?;
            let mut doc = snapshot.doc.clone();
            if doc.get("push_attempt").and_then(attempt_id) != previous_id {
                return Err(refuse(
                    "push-attempt-changed",
                    &[("attempt-id", previous_id.unwrap_or_default())],
                ));
            }
            if let Some(previous) = doc.get("push_attempt")
                && let Some(id) = attempt_id(previous)
                && Some(id) != attempt_id(&value)
            {
                let mut history = doc
                    .get("push_attempt_history")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                history.insert(id.to_owned(), previous.clone());
                record::set(&mut doc, "push_attempt_history", Value::Object(history));
            }
            record::set(&mut doc, "push_attempt", value.clone());
            if let Some(head) = landing
                && doc.get(LANDING).and_then(|value| value["head"].as_str()) == Some(head)
            {
                record::delete(&mut doc, LANDING);
            }
            Ok(record::store(path, &snapshot.doc, &doc, locking)?)
        },
        Error::key,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "prepare records its bound base and exact head before handing them to the publisher"
)]
fn mark_prepared(path: &Path, prepared: &Receipt, locking: Locking) -> Result<()> {
    record::reread(
        || {
            let snapshot = loaded(path)?;
            let mut doc = snapshot.doc.clone();
            record::set(
                &mut doc,
                "prepared_publication",
                serde_json::to_value(prepared)?,
            );
            Ok(record::store(path, &snapshot.doc, &doc, locking)?)
        },
        Error::key,
    )
}

fn attempt_id(value: &Value) -> Option<&str> {
    value["id"]
        .as_str()
        .or_else(|| value["receipt"].as_str())
        .or_else(|| (value["state"] == "attempted").then_some("legacy"))
}

fn find_attempt<'a>(doc: Option<&'a Document>, id: &str) -> Option<(&'a Value, bool)> {
    let doc = doc?;
    let current = doc
        .get("push_attempt")
        .filter(|row| attempt_id(row) == Some(id));
    current.map(|row| (row, true)).or_else(|| {
        doc.get("push_attempt_history")?
            .get(id)
            .map(|row| (row, false))
    })
}

const ATTEMPT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct SendIdentity {
    version: u32,
    publisher: u32,
    repositories: Vec<String>,
    observations: Vec<Option<String>>,
    #[serde(rename = "ref")]
    reference: String,
    head: String,
    lease: Option<String>,
    before: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expectation: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
enum AttemptReceipt {
    Preparing { version: u32, publisher: u32 },
    Sending(Box<SendIdentity>),
}

impl AttemptReceipt {
    fn read(path: &Path) -> Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(agent_runtime::Error::io("push-attempt-read", path, e).into()),
        };
        let receipt = serde_json::from_slice(&bytes).map_err(|_| unsettled("invalid-receipt"))?;
        match &receipt {
            Self::Preparing { version, publisher } => check_attempt_version(*version, *publisher)?,
            Self::Sending(send) => check_attempt_version(send.version, send.publisher)?,
        }
        Ok(Some(receipt))
    }
}

fn check_attempt_version(version: u32, publisher: u32) -> Result<()> {
    if version != ATTEMPT_VERSION {
        return Err(unsettled("receipt-version"));
    }
    if publisher == 0 {
        return Err(unsettled("invalid-publisher"));
    }
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "an interrupted caller can leave its worktree and Git group running"
)]
fn publisher_stopped(publisher: u32) -> Result<()> {
    let processes = agent_runtime::process::table().map_err(|e| unsettled(e.cause))?;
    if processes.iter().any(|row| row.pgrp == publisher) {
        return Err(unsettled("publisher-running"));
    }
    Ok(())
}

#[derive(Deserialize)]
struct PushRefs {
    version: u32,
    oids: Vec<String>,
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the recorded endpoints through the worktree package"
)]
fn observed_refs(
    cli: &Path,
    cwd: &Path,
    worktree: &Path,
    send: &SendIdentity,
    plan: &PublicationPlan,
) -> Result<Vec<String>> {
    let worktree = worktree.display().to_string();
    let command = "publication-read";
    let mut args: Vec<&str> = vec![
        command,
        &worktree,
        plan.mode.word(),
        &plan.target.repository,
        &plan.target.base_ref,
        &plan.reference,
    ];
    args.extend(plan.target.repositories.iter().map(String::as_str));
    let out = host::run_tagged_in_own_group(
        TAG,
        "worktree",
        cli,
        command,
        &args,
        Place {
            cwd: Some(cwd),
            env: settings::worktree_env(),
        },
        READ,
    )
    .map_err(|_| unsettled("remote-unreadable"))?;
    if !out.status.success() {
        let stderr = host::stderr_text(&out);
        if stderr
            .lines()
            .any(|line| line.starts_with("worktree-command-unknown: "))
        {
            return Err(unsettled("recovery-cli-incompatible"));
        }
        if stderr
            .lines()
            .any(|line| line.starts_with("worktree-push-base-destination-mismatch: "))
        {
            return Err(unsettled(if send.before.is_empty() {
                "branch-destination-mismatch"
            } else {
                "base-destination-mismatch"
            }));
        }
        return Err(unsettled("remote-unreadable"));
    }
    let refs: PushRefs =
        serde_json::from_slice(&out.stdout).map_err(|_| unsettled("remote-unreadable"))?;
    if refs.version != ATTEMPT_VERSION || refs.oids.len() != send.repositories.len() {
        return Err(unsettled("remote-unreadable"));
    }
    Ok(refs.oids)
}

impl SendIdentity {
    fn confirm_live(
        &self,
        worktree: &Path,
        settings: &Settings,
        lane_local: bool,
        plan: &PublicationPlan,
    ) -> Result<()> {
        plan.check_receipt(worktree, self)?;
        let common = &settings.roots.common;
        let common_settings;
        let (cli, cwd) = if lane_local {
            (&settings.worktree_cli, worktree)
        } else if &settings.roots.project == common {
            (&settings.worktree_cli, common.as_path())
        } else {
            let flags = settings::Flags {
                state_dir: Some(settings.state_dir.clone()),
                private_env: settings.private_env,
            };
            common_settings = crate::validate::entry::resolve_at(common, &flags)?;
            (&common_settings.worktree_cli, common.as_path())
        };
        let oids = observed_refs(cli, cwd, worktree, self, plan)?;
        let matching = oids.iter().filter(|oid| oid.as_str() == self.head).count();
        if matching == oids.len() {
            Ok(())
        } else if matching > 0 {
            Err(unsettled("partial-publication"))
        } else if oids.iter().any(String::is_empty) {
            Err(unsettled("remote-ref-absent"))
        } else {
            Err(unsettled("remote-moved"))
        }
    }
}

fn unsettled(cause: &str) -> Error {
    refuse("push-attempt-unsettled", &[("cause", cause)])
}

// Git aggregates the exit status across push URLs. A named refusal in that
// combined transcript accounts for the entire send only with one destination.
fn definitive_rejection(push: &PushRun, send: &SendIdentity) -> bool {
    send.repositories.len() == 1
        && push.stderr.lines().any(|line| {
            [
                "worktree-push-rejected: ",
                "worktree-push-ref-rejected: ",
                "worktree-push-hook-rejected: ",
                "worktree-push-base-rejected: ",
            ]
            .iter()
            .any(|key| line.starts_with(key))
        })
}

impl AttemptResult {
    fn from_record(id: &str, attempt: &Value) -> Self {
        Self {
            id: id.to_owned(),
            outcome: AttemptOutcome::Unresolved,
            commit: attempt["head"].as_str().map(str::to_owned),
            reference: None,
            repositories: Vec::new(),
            cause: None,
            overseer: None,
        }
    }

    fn bind(&mut self, send: &SendIdentity) {
        self.commit = Some(send.head.clone());
        self.reference = Some(send.reference.clone());
        self.repositories.clone_from(&send.repositories);
    }

    fn hold(&mut self, cause: impl Into<String>, path: &Path, common: &Path) {
        self.cause = Some(cause.into());
        self.overseer = Some(AttemptOverseer {
            role: "item-overseer",
            item: state::item_of(path).unwrap_or_default().to_owned(),
            checkout: common.to_path_buf(),
        });
    }
}

fn inline_send(attempt: &Value) -> Result<Option<SendIdentity>> {
    attempt
        .get("send")
        .map(|send| {
            let send: SendIdentity =
                serde_json::from_value(send.clone()).map_err(|_| unsettled("invalid-record"))?;
            check_attempt_version(send.version, send.publisher)?;
            Ok(send)
        })
        .transpose()
}

fn attempt_receipt(path: &Path, attempt: &Value) -> Result<AttemptReceipt> {
    if let Some(send) = inline_send(attempt)? {
        publisher_stopped(send.publisher)?;
        return Ok(AttemptReceipt::Sending(Box::new(send)));
    }
    let name = attempt["receipt"]
        .as_str()
        .filter(|name| valid_item(name))
        .ok_or_else(|| unsettled("legacy-attempt"))?;
    let receipt_path = path.with_file_name(name);
    let receipt =
        AttemptReceipt::read(&receipt_path)?.ok_or_else(|| unsettled("missing-receipt"))?;
    let publisher = match receipt {
        AttemptReceipt::Preparing { publisher, .. } => publisher,
        AttemptReceipt::Sending(ref send) => send.publisher,
    };
    publisher_stopped(publisher)?;
    // The publisher may record a send between the first read and the
    // check that its process group stopped.
    AttemptReceipt::read(&receipt_path)?.ok_or_else(|| unsettled("missing-receipt"))
}

fn full_base_oid(oid: &str) -> bool {
    oid.len() == 40
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[allow(
    clippy::too_many_arguments,
    reason = "retry binds the requested identity and its Git execution context"
)]
fn retry_attempt(
    id: &str,
    prepared: Option<(&str, &str)>,
    attempt: &Value,
    path: &Path,
    store_path: &Path,
    worktree: &Path,
    settings: &Settings,
    expected_ref: Option<&str>,
    confined: bool,
) -> (AttemptResult, Option<SendIdentity>) {
    let mut result = AttemptResult::from_record(id, attempt);
    let mut confirmed_send = None;
    let outcome = (|| {
        let base_attempt = attempt["mode"] == "publish";
        if base_attempt != prepared.is_some() {
            return Err(unsettled("prepared-identity-required"));
        }
        if attempt.get("send").is_none()
            && matches!(attempt["state"].as_str(), Some("failed" | "not-landed"))
        {
            return Ok(AttemptOutcome::NotLanded);
        }
        let AttemptReceipt::Sending(send) = attempt_receipt(store_path, attempt)? else {
            return Ok(AttemptOutcome::NotLanded);
        };
        result.bind(&send);
        if let Some((base, head)) = prepared {
            if send.before != base || send.head != head {
                return Err(unsettled("prepared-identity-mismatch"));
            }
        } else if !send.before.is_empty() {
            return Err(unsettled("prepared-identity-required"));
        }
        let round = attempt
            .get("round")
            .map(|value| {
                serde_json::from_value::<RoundCheckpoint>(value.clone())
                    .map_err(|_| unsettled("checkpoint-identity-mismatch"))
            })
            .transpose()?;
        if let Some(round) = &round
            && (attempt["mode"] != "checkpoint"
                || !round.matches(state::item_of(path).unwrap_or_default(), &send)
                || expected_ref.is_some_and(|reference| reference != send.reference))
        {
            return Err(unsettled("checkpoint-identity-mismatch"));
        }
        let lane_local = !base_attempt
            && round.is_none()
            && confined
            && settings.roots.project == worktree
            && settings.reads.lane_origin.as_ref().is_some_and(|origin| {
                fs::canonicalize(origin).is_ok_and(|origin| origin == worktree)
            });
        if round.is_none() && !base_attempt && !lane_local {
            let item_ref = format!(
                "refs/heads/{}",
                state::item_of(path)
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            );
            if expected_ref.unwrap_or(&item_ref) != send.reference {
                return Err(unsettled("branch-ref-mismatch"));
            }
        }
        let plan = PublicationPlan::recorded(attempt)?;
        let mode = if base_attempt {
            PublicationMode::ToBase
        } else if round.is_some() {
            PublicationMode::Checkpoint
        } else if attempt["preserve"] == true {
            PublicationMode::Preserve
        } else {
            PublicationMode::Branch
        };
        if plan.mode != mode {
            return Err(unsettled("publication-binding-mismatch"));
        }
        match send.confirm_live(worktree, settings, lane_local, &plan) {
            Ok(()) if base_attempt => Ok(AttemptOutcome::Held),
            Ok(()) => {
                confirmed_send = Some(*send);
                Ok(AttemptOutcome::Confirmed)
            }
            Err(error)
                if attempt["state"] == "failed"
                    && error.fields().iter().any(|(key, value)| {
                        key == "cause"
                            && matches!(value.as_str(), "remote-moved" | "remote-ref-absent")
                    }) =>
            {
                Ok(AttemptOutcome::NotLanded)
            }
            Err(error) => Err(error),
        }
    })();
    match outcome {
        Ok(AttemptOutcome::Held) => {
            result.outcome = AttemptOutcome::Held;
            result.hold("publication-time-unproved", path, &settings.roots.common);
        }
        Ok(outcome) => result.outcome = outcome,
        Err(error) => result.hold(
            error
                .fields()
                .into_iter()
                .find(|(key, _)| key == "cause")
                .map_or_else(|| error.key().to_owned(), |(_, cause)| cause),
            path,
            &settings.roots.common,
        ),
    }
    (result, confirmed_send)
}

/// Read back the identity Worktree actually used for preparation or delivery.
fn receipt(stdout: &str, prefix: &str) -> Option<Receipt> {
    let line = stdout.lines().find_map(|l| l.strip_prefix(prefix))?;
    let fields = words(line);
    let get = |k: &str| fields.get(k).and_then(Value::as_str).map(str::to_owned);
    let r = Receipt {
        base: get("base").filter(|b| !b.is_empty())?,
        before: get("before").filter(|s| publication_oid(s))?,
        commit: get("commit").filter(|s| publication_oid(s))?,
        repository: get("repository")?,
        base_ref: get("base_ref")?,
        at: get("at"),
    };
    Some(r)
}

impl Receipt {
    fn matches_base(&self, base: &PublicationBase) -> bool {
        self.repository == base.repository
            && self.base_ref == base.reference
            && self.base == base.branch()
            && self.before == base.tip
    }
}

/// The micro cycle's own check over the prepared range; anything but micro
/// publishes nothing.
fn micro_tier(settings: &Settings, worktree: &Path, base: &str, head: &str) -> Result<()> {
    let request = tier::Request {
        range: Some(ScopeRange {
            base: base.to_owned(),
            head: head.to_owned(),
        }),
        repo: worktree.to_path_buf(),
        ..tier::Request::default()
    };
    let answer = tier::tier(&settings.scope_paths_cli, &request)
        .map_err(|refused| refuse("delivery-tier", &[("result", &refused.line())]))?;
    if answer.classified.cycle != tier::Cycle::Micro {
        return Err(refuse("delivery-tier", &[("result", &answer.line())]));
    }
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "the confined publication reads effective access without writing to the consumer's nested-slot queue"
)]
fn slot_queue_read_only(common: &Path) -> Result<bool> {
    let queue = common.join(SLOT_QUEUE);
    match fs::metadata(&queue) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(agent_runtime::Error::io("slot-queue-read", &queue, e).into()),
    }
    // Mode bits cannot see the read-only mount a confined lane inherits.
    let out = host::run_tagged_in(
        TAG,
        "test",
        Path::new("test"),
        "slot-queue-access",
        &["-w", SLOT_QUEUE],
        Place {
            cwd: Some(common),
            env: &[],
        },
        READ,
    )?;
    match out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(refuse(
            "delivery-validate",
            &[
                ("cause", "slot-queue-access"),
                ("queue", &queue.display().to_string()),
            ],
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationBase {
    repository: String,
    reference: String,
    tip: String,
}

impl PublicationBase {
    fn branch(&self) -> &str {
        self.reference
            .strip_prefix("refs/remotes/origin/")
            .expect("validated origin ref")
    }

    fn ci_repository(&self) -> Option<&str> {
        self.repository.strip_prefix("github.com/")
    }

    fn valid(&self) -> bool {
        valid_publication_repository(&self.repository)
            && publication_oid(&self.tip)
            && self
                .reference
                .strip_prefix("refs/remotes/origin/")
                .is_some_and(|branch| publication_branch(&format!("refs/heads/{branch}")).is_some())
    }
}

fn valid_publication_repository(repository: &str) -> bool {
    if let Some(slug) = repository.strip_prefix("github.com/") {
        !slug.bytes().any(|byte| byte.is_ascii_uppercase())
            && crate::verify::validate_repo(slug).is_ok()
    } else {
        repository
            .strip_prefix("local:")
            .is_some_and(publication_oid)
    }
}

fn check_shared_repository(
    item: &str,
    worktree: &Path,
    attempt: Option<&Value>,
    send: &SharedSend,
) -> Result<PublicationPlan> {
    let mismatch = || shared_unread(item, "publication-attempt-mismatch");
    let attempt = attempt
        .filter(|attempt| attempt["state"] == "attempted")
        .filter(|attempt| attempt_id(attempt) == Some(send.attempt_id.as_str()))
        .ok_or_else(mismatch)?;
    let plan = PublicationPlan::recorded(attempt).map_err(|_| mismatch())?;
    let transport = match plan.mode {
        PublicationMode::Branch | PublicationMode::Checkpoint => PublicationTransport::Branch,
        PublicationMode::ToBase => PublicationTransport::PreparedBase {
            base: plan.target.base_oid.clone(),
        },
        PublicationMode::Preserve | PublicationMode::PrepareBase => return Err(mismatch()),
    };
    if plan.worktree != worktree
        || plan.mode != send.mode
        || plan.reference != send.reference
        || transport != send.transport
        || plan.target.repository != send.repository
        || plan.target.base_ref != send.base_ref
        || plan.target.base_oid != send.base_oid
        || plan.target.expectation != send.expectation
        || plan.target.repositories != send.repositories
        || plan
            .authorized_head
            .as_ref()
            .is_some_and(|head| head != &send.head)
    {
        return Err(mismatch());
    }
    let exact = if plan.mode == PublicationMode::Branch {
        matches_branch_tip(worktree, &send.reference, &send.head)
            .map_err(|_| shared_unread(item, "publisher-head-unread"))?
    } else {
        head(worktree)? == send.head
    };
    if !exact {
        return Err(shared_unread(item, "publisher-head-mismatch"));
    }
    Ok(plan)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the push callback commits the approved head under the active attempt's write check"
)]
fn authorize_shared_head(
    path: &Path,
    item: &str,
    worktree: &Path,
    send: &SharedSend,
    locking: Locking,
) -> Result<()> {
    record::reread(
        || {
            let snapshot = loaded(path)?;
            let active = snapshot.doc.get("push_attempt");
            let mut plan = check_shared_repository(item, worktree, active, send)?;
            if plan.authorized_head.is_some() {
                return Ok(());
            }
            plan.authorized_head = Some(send.head.clone());
            let mut attempt = active.expect("checked active publication").clone();
            attempt["publication_plan"] = serde_json::to_value(plan)?;
            let mut doc = snapshot.doc.clone();
            record::set(&mut doc, "push_attempt", attempt);
            Ok(record::store(path, &snapshot.doc, &doc, locking)?)
        },
        Error::key,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationTarget {
    version: u32,
    repository: String,
    base_ref: String,
    base_oid: String,
    expectation: String,
    repositories: Vec<String>,
}

impl PublicationTarget {
    fn base(&self) -> PublicationBase {
        PublicationBase {
            repository: self.repository.clone(),
            reference: self.base_ref.clone(),
            tip: self.base_oid.clone(),
        }
    }

    fn valid(&self, mode: PublicationMode) -> bool {
        self.version == 1
            && self.base().valid()
            && publication_oid(&self.expectation)
            && self.repositories.is_empty() == (mode == PublicationMode::PrepareBase)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationPlan {
    worktree: PathBuf,
    mode: PublicationMode,
    reference: String,
    target: PublicationTarget,
    authorized_head: Option<String>,
}

impl PublicationPlan {
    fn recorded(attempt: &Value) -> Result<Self> {
        let plan = serde_json::from_value::<Self>(attempt["publication_plan"].clone())
            .map_err(|_| unsettled("publication-binding-unproved"))?;
        if plan.mode == PublicationMode::PrepareBase
            || !plan.target.valid(plan.mode)
            || publication_branch(&plan.reference).is_none()
        {
            return Err(unsettled("publication-binding-unproved"));
        }
        Ok(plan)
    }

    fn check_receipt(&self, worktree: &Path, send: &SendIdentity) -> Result<()> {
        if self.worktree != worktree || self.reference != send.reference {
            return Err(unsettled("branch-ref-mismatch"));
        }
        if self.target.repositories != send.repositories {
            return Err(unsettled(if self.mode == PublicationMode::ToBase {
                "base-destination-mismatch"
            } else {
                "branch-destination-mismatch"
            }));
        }
        if self.authorized_head.as_deref() != Some(&send.head)
            || !publication_oid(&send.head)
            || send.publication_repository.as_deref() != Some(&self.target.repository)
            || send.base_ref.as_deref() != Some(&self.target.base_ref)
            || send.base_oid.as_deref() != Some(&self.target.base_oid)
            || send.expectation.as_deref() != Some(&self.target.expectation)
            || match self.mode {
                PublicationMode::ToBase => send.before != self.target.base_oid,
                _ => !send.before.is_empty(),
            }
        {
            return Err(unsettled("publication-binding-mismatch"));
        }
        Ok(())
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "Worktree is the reader of the repository and base it will use for transport"
)]
fn publication_target(
    cli: &Path,
    cwd: &Path,
    worktree: &Path,
    item: &str,
    mode: PublicationMode,
) -> Result<PublicationTarget> {
    let unread = |cause: &str| {
        selector_refusal(
            item,
            &[
                ("cause", "unread"),
                ("read", &format!("publication-base: {cause}")),
            ],
        )
    };
    let output = host::run_tagged_in_own_group(
        TAG,
        "worktree",
        cli,
        "publication-target",
        &[
            "publication-target",
            &worktree.to_string_lossy(),
            mode.word(),
        ],
        Place {
            cwd: Some(cwd),
            env: settings::worktree_env(),
        },
        READ,
    )
    .map_err(|error| unread(error.key()))?;
    if !output.status.success() {
        let diagnostic = host::stderr_text(&output);
        let cause = diagnostic
            .lines()
            .filter_map(|line| line.split_once(": ").map(|(key, _)| key))
            .find(|key| {
                matches!(
                    *key,
                    "worktree-default-branch-unreadable"
                        | "worktree-default-branch-unknown"
                        | "worktree-push-base-fetch-failed"
                        | "worktree-push-base-destination-credential"
                        | "worktree-push-base-destination-mismatch"
                        | "worktree-push-base-destination-unread"
                        | "worktree-command-unknown"
                        | "worktree-message-library"
                )
            })
            .unwrap_or("publication-target-unreadable");
        if diagnostic
            .lines()
            .any(|line| line == "worktree-github-auth: fallback=keyring")
        {
            return Err(unread(&format!("{cause} fallback=keyring")));
        }
        return Err(unread(cause));
    }
    serde_json::from_slice::<PublicationTarget>(&output.stdout)
        .ok()
        .filter(|target| target.valid(mode))
        .ok_or_else(|| unread("invalid-publication-target"))
}

fn selector_refusal(item: &str, fields: &[(&str, &str)]) -> Error {
    refuse(
        "selector-worker-unproved",
        &[&[("issue", item)], fields].concat(),
    )
}

fn judged_base(
    settings: &Settings,
    judgement: &crate::validate::Judgement,
    item: &str,
    worktree: &Path,
    base: &PublicationBase,
) -> Result<crate::validate::Gate> {
    let gate = judgement.gate(settings, worktree, &base.tip)?;
    if gate != crate::validate::Gate::Open && crate::validate::publisher_is(settings, worktree)? {
        return Err(selector_refusal(
            item,
            &[("cause", "publisher-is-candidate")],
        ));
    }
    Ok(gate)
}

/// Inputs copied from the publisher's judgement for the admitted worker.
/// The worker retains its own environment, tools, credentials and limits.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationValidation {
    cmd: Option<String>,
    range_cmd: Option<String>,
    ci_context: Option<String>,
    selection_cmd: Option<String>,
    text_cmd: Option<String>,
    finding_prefix: Option<String>,
}

impl PublicationValidation {
    fn of(settings: &settings::ValidateSettings) -> Self {
        Self {
            cmd: settings.cmd.clone(),
            range_cmd: settings.range_cmd.clone(),
            ci_context: settings.ci_context.clone(),
            selection_cmd: settings.selection_cmd.clone(),
            text_cmd: settings.text_cmd.clone(),
            finding_prefix: settings.finding_prefix.clone(),
        }
    }

    fn apply(self, settings: &mut settings::ValidateSettings, direct: bool) {
        settings.cmd = self.cmd;
        settings.range_cmd = self.range_cmd;
        settings.ci_context = self.ci_context;
        settings.selection_cmd = self.selection_cmd;
        settings.text_cmd = self.text_cmd;
        settings.finding_prefix = self.finding_prefix;
        settings.delivery = Some(if direct { "push-base" } else { "pr" }.into());
        settings.order_unread.clear();
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidationBinding {
    item: String,
    worktree: PathBuf,
    publisher: PathBuf,
    head: String,
    base: PublicationBase,
    direct: bool,
    declaration: PublicationValidation,
    scope: crate::validate::PublicationScope,
}

impl ValidationBinding {
    fn identity(&self, file: &Path) -> Result<state::PublicationBindingId> {
        let name = file.file_name().and_then(|name| name.to_str());
        let bytes = serde_json::to_vec(&(name, self))?;
        Ok(state::PublicationBindingId::of(&bytes))
    }
}

struct WorkerBinding<'a> {
    handoff: bool,
    expected: Option<&'a (
        state::PublicationBindingId,
        crate::validate::PublicationScope,
    )>,
    direct: bool,
    env: &'a Env,
}

fn publisher_scope(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &PublicationBase,
    direct: bool,
    env: &Env,
) -> Result<crate::validate::PublicationScope> {
    crate::validate::PublicationScope::read(
        settings,
        &crate::validate::Scratch::new(env)?,
        worktree,
        (head, &base.tip),
        !direct && base.ci_repository().is_some(),
        &mut String::new(),
    )
}

const BINDING_PREFIX: &str = "publication-binding-";

fn binding_refusal(item: &str, cause: &str) -> Error {
    selector_refusal(item, &[("cause", cause)])
}

fn binding_folder(common: &Path, item: &str) -> Result<PathBuf> {
    let common =
        fs::canonicalize(common).map_err(|_| binding_refusal(item, "binding-unreadable"))?;
    Ok(common.join("tmp"))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the publisher creates one private validation handoff in its own scratch directory"
)]
fn write_binding(common: &Path, binding: &ValidationBinding) -> Result<PathBuf> {
    let failed = || files::unread_value("publication-binding", "cause", "binding-unwritable");
    let folder = binding_folder(common, &binding.item)?;
    match fs::create_dir(&folder) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
        Err(_) => return Err(failed()),
    }
    if fs::canonicalize(&folder).ok().as_ref() != Some(&folder) {
        return Err(failed());
    }
    let mut file = tempfile::Builder::new()
        .prefix(BINDING_PREFIX)
        .tempfile_in(&folder)
        .map_err(|_| failed())?;
    serde_json::to_writer(file.as_file_mut(), binding).map_err(|_| failed())?;
    file.keep().map(|(_, path)| path).map_err(|_| failed())
}

fn read_binding(
    common: &Path,
    item: &str,
    worktree: &Path,
    path: &Path,
) -> Result<ValidationBinding> {
    let unread = || binding_refusal(item, "binding-unreadable");
    if path.parent() != Some(binding_folder(common, item)?.as_path())
        || !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(BINDING_PREFIX))
        || fs::canonicalize(path).ok().as_deref() != Some(path)
        || !fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
    {
        return Err(unread());
    }
    let file = fs::File::open(path).map_err(|_| unread())?;
    let binding: ValidationBinding = serde_json::from_reader(file).map_err(|_| unread())?;
    if !binding.base.valid() || !publication_oid(&binding.head) {
        return Err(unread());
    }
    if binding.item != item || binding.worktree != worktree {
        return Err(binding_refusal(item, "binding-changed"));
    }
    Ok(binding)
}

/// Ordinary branch publication can rebase onto the chosen tip. A held
/// gate can send only the exact head authorized by the worker's proof.
/// If the head lacks the chosen tip, restack before asking for that proof.
///
/// The proof is read from the item's controller-owned record, never from a
/// run directory the worker can write, by this publisher's executable, in
/// a checkout apart from the candidate's: run in the candidate worktree,
/// its private env file and programs would be the worker's.
fn worker_candidate(
    path: &Path,
    judgement: &crate::validate::Judgement,
    worktree: &Path,
    record: Option<&Document>,
    (target, gate): &(PublicationBase, crate::validate::Gate),
    binding: WorkerBinding<'_>,
) -> Result<()> {
    use crate::validate::Gate;
    let item = state::item_of(path).expect("the publication item was validated");
    let unproved = |fields: &[(&str, &str)]| selector_refusal(item, fields);
    let unread = |cause: String| unproved(&[("cause", "unread"), ("read", &cause)]);
    if *gate == Gate::Open {
        return Ok(());
    }
    let candidate = judgement.commit.clone();
    let Some(doc) = record else {
        return Err(unproved(&[("cause", "unrecorded")]));
    };
    let base = git(
        worktree,
        "publication-merge-base",
        &["merge-base", &candidate, &target.tip],
    )
    .map_err(|cause| unread(format!("publication-merge-base: {cause}")))?;
    if base != target.tip {
        return Err(unproved(&[
            ("cause", "base-behind"),
            ("head", &candidate),
            ("base-ref", &target.reference),
            ("base", &target.tip),
        ]));
    }
    if *gate == Gate::Conflict {
        return Err(unproved(&[
            ("cause", "declaration-conflict"),
            ("head", &candidate),
        ]));
    }
    let tree = git(
        worktree,
        "rev-parse-tree",
        &["rev-parse", "--verify", &format!("{candidate}^{{tree}}")],
    )
    .map_err(|cause| unread(format!("rev-parse-tree: {cause}")))?;
    let need = if RestackLanding::read(doc, item, worktree)?.is_some() {
        proof::Need::Restack
    } else {
        proof::Need::Submit
    };
    // The round an overseer let close `pass-excused` proves its tree under
    // that exception, as the submit read names it.
    let exception = validate::stages(path, doc)?
        .into_iter()
        .rev()
        .find(|stage| {
            stage.kind != state::StageKind::Validate
                && stage.outcome == Some(state::StageOutcome::PassExcused)
        })
        .and_then(|stage| stage.exception);
    let queue_admission = std::cell::OnceCell::new();
    let queue_admitted = |scope: &crate::validate::PublicationScope| {
        *queue_admission.get_or_init(|| {
            scope.admits_queue_now(
                &judgement.declaration,
                worktree,
                target.ci_repository(),
                target.branch(),
                &target.tip,
            )
        })
    };
    let bound = binding
        .expected
        .map(|(identity, scope)| proof::BoundWorker {
            identity,
            head: &candidate,
            direct: binding.direct,
            scope,
            queue_admitted: &queue_admitted,
        });
    let read = (!binding.direct || bound.is_some())
        .then(|| {
            crate::proof::run_at(
                &judgement.declaration,
                item,
                &proof::ReadProof {
                    need,
                    tree: tree.clone(),
                    head: Some(candidate.clone()),
                    base: Some(base.clone()),
                    round: None,
                    exception,
                },
                worktree,
                bound,
            )
        })
        .transpose()?;
    if !read
        .as_ref()
        .is_some_and(proof::ProofRead::authorizes_publication)
    {
        let verdict =
            serde_json::to_value(read.map_or(proof::Verdict::Missing, |read| read.proof))?;
        let mut fields = vec![
            ("cause", "unproved"),
            ("need", need.word()),
            ("proof", verdict.as_str().unwrap_or_default()),
            ("head", &candidate),
            ("tree", &tree),
            ("base-ref", &target.reference),
            ("base", &base),
        ];
        let binding = binding
            .handoff
            .then(|| {
                let scope = publisher_scope(
                    &judgement.declaration,
                    worktree,
                    &candidate,
                    target,
                    binding.direct,
                    binding.env,
                )?;
                write_binding(
                    &judgement.declaration.roots.common,
                    &ValidationBinding {
                        item: item.to_owned(),
                        worktree: worktree.to_path_buf(),
                        publisher: judgement.declaration.roots.project.clone(),
                        head: candidate.clone(),
                        base: target.clone(),
                        direct: binding.direct,
                        declaration: PublicationValidation::of(&judgement.declaration.validate),
                        scope,
                    },
                )
            })
            .transpose();
        let field;
        match &binding {
            Ok(Some(path)) => {
                field = path.to_string_lossy();
                fields.push(("binding", &field));
            }
            Err(Error::ValidateValue {
                read:
                    read @ ("publication-tools" | "publication-classification" | "publication-binding"),
                field: "cause",
                value,
            }) => {
                fields.push(("binding-read", read));
                fields.push(("binding-error", value));
            }
            Err(Error::ValidateUnreadable { read, .. }) => {
                fields.push(("binding-read", read));
                fields.push(("binding-error", "validate-unreadable"));
            }
            Err(error) => {
                fields.push(("binding-error", error.key()));
            }
            Ok(None) => {}
        }
        return Err(unproved(&fields));
    }
    Ok(())
}

/// The publication can read managed rounds and the same standalone run
/// files as `validate entry`. The item owns the outcome of a managed run.
fn standing_validation(
    path: &Path,
    record: Option<&Document>,
    worktree: &Path,
    settings: &Settings,
    base: &str,
    commit: &str,
) -> Result<bool> {
    let mut stages = record
        .map(|doc| validate::stages(path, doc))
        .transpose()?
        .unwrap_or_default();
    let run_ids: std::collections::HashSet<_> = stages
        .iter()
        .filter_map(|stage| stage.run_dir.as_deref().map(super::run_id_of))
        .collect();
    let standalone = crate::validate::files::stages(worktree)?;
    stages.extend(standalone.into_iter().filter(|stage| {
        let id = stage.run_dir.as_deref().map(super::run_id_of);
        id.is_some_and(|id| !run_ids.contains(&id))
    }));
    stages.retain(|stage| {
        stage.outcome != Some(state::StageOutcome::Pass)
            || stage
                .proof
                .as_ref()
                .is_none_or(|proof| proof.publication_binding.is_none())
    });
    let mut tree_of = |commit: &str| {
        let spec = format!("{commit}^{{tree}}");
        let args = ["rev-parse", "--verify", "--end-of-options", &spec];
        git(worktree, "rev-parse-tree", &args).ok()
    };
    let Some(tree) = tree_of(commit) else {
        return Ok(false);
    };
    let declaration = proof::Declaration::of(&settings.validate);
    // The prepared base is the base branch's commit the prepared head was
    // rebased onto: the base a docs run classifies against.
    let mut docs_only = |head: &str| crate::validate::docs_only(settings, worktree, head, base);
    Ok(validate::reusable_run(
        &stages,
        &tree,
        Some(commit),
        base,
        &declaration,
        &mut tree_of,
        &mut docs_only,
    )
    .is_some())
}

/// Hold transport until the fresh run passes the publisher's judgement
/// on the exact prepared snapshot and comparison.
fn validate_range(
    settings: &Settings,
    worktree: &Path,
    base: &str,
    commit: &str,
    env: &Env,
    locking: Locking,
) -> Result<Value> {
    use crate::state::{StageOutcome, ValidateMode};
    use crate::validate::entry::{WAIT_BUDGET_SECS, start_publication};
    use agent_runtime::clock::SystemClock;

    let unread = |cause: &str| refuse("delivery-validate", &[("commit", commit), ("cause", cause)]);
    let started = start_publication(settings, worktree, base, commit, env, locking)
        .map_err(|e| unread(&e.to_string()))?;
    let mut stdout = started.line;
    let follow = |budget| {
        files::wait(&started.dir, budget, &SystemClock).map_err(|e| unread(&e.to_string()))
    };
    let (line, mut exit) = follow(1)?;
    stdout.push('\n');
    stdout.push_str(&line);
    if exit == 3 {
        let (line, status) = follow(WAIT_BUDGET_SECS)?;
        if status == 3 {
            return Err(refuse(
                "delivery-validate",
                &[
                    ("commit", commit),
                    ("cause", "wait-expired"),
                    ("run-dir", &started.dir.display().to_string()),
                ],
            ));
        }
        stdout.push('\n');
        stdout.push_str(&line);
        exit = status;
    }
    if exit != 0 {
        return Err(refuse(
            "delivery-validate",
            &[("commit", commit), ("stdout", &stdout)],
        ));
    }

    let stage = RunFile::read(&started.dir)
        .and_then(|run| run.stage())
        .map_err(|e| unread(&e.to_string()))?;
    let expected = started.proof;
    let Some(actual) = &stage.proof else {
        return Err(unread("proof-missing"));
    };
    let executed = crate::validate::executed_locally(&started.dir)
        .map_err(|e| unread(&format!("execution-unreadable: {e}")))?;
    if !executed
        || stage.start != env.now_secs
        || stage.end.is_none()
        || stage.outcome != Some(StageOutcome::Pass)
        || actual.reused.is_some()
        || actual.head != commit
        || actual.tree != expected.tree
        || actual.mode != expected.mode
        || actual.class_base.as_deref() != Some(base)
        || match actual.mode {
            ValidateMode::Ci => true,
            ValidateMode::Range | ValidateMode::Docs => actual.base != base,
            ValidateMode::Full => !actual.base.is_empty(),
        }
        || actual.cmd != expected.cmd
        || actual.scoped != expected.scoped
        || actual.class != expected.class
        || actual.docs_only != expected.docs_only
        || actual.paths_hash != expected.paths_hash
        || actual.finding_prefix != expected.finding_prefix
    {
        return Err(unread("proof-mismatch"));
    }
    let declaration = proof::Declaration::of(&settings.validate);
    if validate::reusable_run(
        &[stage],
        &expected.tree,
        Some(commit),
        base,
        &declaration,
        &mut |_| None,
        &mut |head| crate::validate::docs_only(settings, worktree, head, base),
    )
    .is_none()
    {
        return Err(unread("proof-unproved"));
    }
    Ok(json!({"exit": exit, "stdout": stdout, "stderr": ""}))
}

/// Serialize publishers in this checkout while a call observes or sends.
#[allow(
    clippy::disallowed_methods,
    reason = "one publisher at a time owns the worktree rebase map and attempt"
)]
pub fn run(
    path: &Path,
    r: &RecordPush,
    settings: &Settings,
    flags: &settings::Flags,
    env: &Env,
    locking: Locking,
    confined: bool,
) -> Result<Pushed> {
    let (worktree, git_dir) = resolve(r.worktree())?;
    let lock = git_dir.join("kendex-push");
    let run = || {
        run_resolved(
            path,
            r,
            settings,
            flags,
            env,
            locking,
            confined,
            (worktree, git_dir.clone()),
        )
    };
    if r.publishes() {
        not_read_only(state::item_of(path).unwrap_or_default(), &git_dir)?;
    }
    if r.publishes() || matches!(r, RecordPush::Retry { .. }) {
        return record::locked(&lock, Locking::FLOCK, run);
    }
    run()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the push's one read of the item record before its effects, binding the request to it"
)]
#[allow(
    clippy::too_many_arguments,
    reason = "the run takes the request with its already resolved worktree"
)]
fn run_resolved(
    path: &Path,
    r: &RecordPush,
    settings: &Settings,
    flags: &settings::Flags,
    env: &Env,
    locking: Locking,
    confined: bool,
    (worktree, git_dir): (PathBuf, PathBuf),
) -> Result<Pushed> {
    let item = state::item_of(path).unwrap_or_default().to_owned();
    if !valid_item(&item) {
        return Err(refuse("invalid-issue", &[("issue", &item)]));
    }
    let preserve = matches!(r, RecordPush::Branch { preserve: true, .. });
    let worktree_roots = agent_runtime::settings::roots(&worktree)?;
    if settings.roots.common != worktree_roots.common
        && matches!(
            r,
            RecordPush::Branch {
                preserve: false,
                ..
            } | RecordPush::Prepare { .. }
                | RecordPush::Publish { .. }
                | RecordPush::Checkpoint { .. }
                | RecordPush::CheckShared { .. }
                | RecordPush::CheckConflictRestack { .. }
        )
    {
        return Err(selector_refusal(
            &item,
            &[("cause", "publisher-repository-mismatch")],
        ));
    }
    let publication_cwd = settings.roots.project.as_path();
    if preserve {
        let common = &worktree_roots.common;
        if *common != settings.roots.common || worktree == *common {
            return Err(refuse(
                "preserve-worktree-unowned",
                &[("worktree", &worktree.display().to_string())],
            ));
        }
    }
    let mut reply = Pushed {
        mode: r.word(),
        exit: 0,
        head: None,
        shared_check: None,
        live_round: None,
        attempt: None,
        reconciled: Vec::new(),
        push: None,
        stage: None,
        prepared: None,
        validation: None,
        delivery: None,
        hold_evidence_unread: None,
    };
    let record = state::load(path)?.map(|s| s.doc);
    if let Some(doc) = &record {
        bind(doc, &item, &worktree)?;
    }
    let standalone_path = state::item_path(&git_dir.join("kendex-push-recovery"), &item);
    if let RecordPush::CheckShared { send, .. } = r {
        let standalone = if record.is_none() {
            state::load(&standalone_path)?.map(|snapshot| snapshot.doc)
        } else {
            None
        };
        let attempt = record
            .as_ref()
            .or(standalone.as_ref())
            .and_then(|doc| doc.get("push_attempt"));
        check_shared_repository(&item, &worktree, attempt, send)?;
        check_shared(settings, &worktree, &item, send, env)?;
        let attempt_store = if record.is_some() {
            path
        } else {
            &standalone_path
        };
        authorize_shared_head(attempt_store, &item, &worktree, send, locking)?;
        reply.head = Some(send.head.clone());
        reply.shared_check = Some(SharedAnswer {
            head: send.head.clone(),
            reference: send.reference.clone(),
            repository: send.repository.clone(),
            base_ref: send.base_ref.clone(),
            base_oid: send.base_oid.clone(),
            expectation: send.expectation.clone(),
            mode: send.mode,
            attempt_id: send.attempt_id.clone(),
        });
        return Ok(reply);
    }
    if let RecordPush::ValidatePublication {
        binding,
        round,
        run_id,
        ..
    } = r
    {
        if record.is_none()
            || !crate::validate::publisher_is(settings, &worktree)?
            || settings
                .reads
                .lane_origin
                .as_ref()
                .map_or(confined, |origin| {
                    fs::canonicalize(origin).ok().as_ref() != Some(&worktree)
                })
        {
            return Err(binding_refusal(&item, "validation-worker-required"));
        }
        let expected = read_binding(&worktree_roots.common, &item, &worktree, binding)?;
        let id = expected.identity(binding)?;
        let mut worker = settings.clone();
        expected
            .declaration
            .apply(&mut worker.validate, expected.direct);
        let comparison = crate::validate::PinnedComparison {
            head: &expected.head,
            base_ref: &expected.base.reference,
            base: &expected.base.tip,
            binding: &id,
            direct: expected.direct,
            scope: &expected.scope,
            repository: expected.base.ci_repository(),
        };
        reply.validation = Some(crate::validate::entry::start_bound_publication(
            &worker,
            (&item, round, run_id),
            &worktree,
            comparison,
            env,
            locking,
        )?);
        return Ok(reply);
    }
    let checkpoint = match r {
        RecordPush::Checkpoint {
            round: Some(round),
            args,
            ..
        } => {
            if !args.is_empty() {
                return Err(refuse("checkpoint-options", &[("round", &round.id)]));
            }
            Some(round)
        }
        RecordPush::Branch { args, .. } | RecordPush::Checkpoint { args, .. }
            if args.iter().any(|arg| arg == "--checkpoint-ref") =>
        {
            return Err(refuse("checkpoint-options", &[("issue", &item)]));
        }
        RecordPush::Branch { args, .. }
        | RecordPush::Checkpoint {
            args, round: None, ..
        } if args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "--expect-base"
                    | "--expect-publication"
                    | "--expect-head"
                    | "--prepare-base"
                    | "--to-base"
                    | "--preserve-head"
                    | "--require-shared-check"
                    | "--record-attempt"
            )
        }) =>
        {
            return Err(refuse("publication-options", &[("issue", &item)]));
        }
        _ => None,
    };
    // Keep the existing item-record writer. Callers without an item record
    // retain the same attempt fields beside their worktree's other push state.
    let standalone = if r.publishes() || matches!(r, RecordPush::Retry { .. }) {
        state::load(&standalone_path)?.map(|snapshot| snapshot.doc)
    } else {
        None
    };
    let latest = record.as_ref().and_then(|doc| doc.get("push_attempt"));
    let standalone_latest = standalone.as_ref().and_then(|doc| doc.get("push_attempt"));
    if let RecordPush::Retry {
        attempt_id: id,
        base,
        head,
        reference,
        ..
    } = r
    {
        let prepared = match (base.as_deref(), head.as_deref()) {
            (None, None) => None,
            (Some(base), Some(head)) if publication_oid(base) && publication_oid(head) => {
                Some((base, head))
            }
            _ => {
                return Err(refuse(
                    "push-retry-prepared-identity",
                    &[("attempt-id", id)],
                ));
            }
        };
        let ((attempt, current), store_path) = find_attempt(record.as_ref(), id)
            .map(|found| (found, path))
            .or_else(|| {
                find_attempt(standalone.as_ref(), id)
                    .map(|found| (found, standalone_path.as_path()))
            })
            .ok_or_else(|| refuse("push-attempt-unknown", &[("attempt-id", id)]))?;
        let (result, confirmed_send) = retry_attempt(
            id,
            prepared,
            attempt,
            path,
            store_path,
            &worktree,
            settings,
            reference.as_deref(),
            confined,
        );
        if current
            && store_path == path
            && attempt.get("round").is_none()
            && result.outcome == AttemptOutcome::Confirmed
            && let Some(head) = result.commit.as_deref()
        {
            let pending = git_dir.join(PENDING);
            if let Some(dir) = pending_run(&pending, &item, head) {
                reply.stage = Some(finish_restack_stage(
                    path,
                    &pending,
                    &worktree,
                    head,
                    Some(dir),
                    locking,
                ));
            }
        }
        let state = match result.outcome {
            AttemptOutcome::Confirmed => Some("confirmed"),
            AttemptOutcome::NotLanded => {
                reply.exit = 1;
                Some("not-landed")
            }
            AttemptOutcome::Unresolved | AttemptOutcome::Held => {
                reply.exit = UNKNOWN_EXIT;
                None
            }
        };
        if current
            && attempt["state"] == "attempted"
            && let Some(state) = state
        {
            let mut updated = attempt.clone();
            updated["state"] = json!(state);
            if let Some(send) = confirmed_send {
                updated["head"] = json!(send.head);
                updated["send"] = serde_json::to_value(&send)?;
                reply.hold_evidence_unread = record_hold_evidence(&mut updated, &worktree, &send);
            }
            let landing = if state == "confirmed" && attempt.get("round").is_none() {
                result.commit.as_deref()
            } else {
                None
            };
            mark_attempt(store_path, Some(id), updated, landing, locking)?;
        }
        reply.attempt = Some(result);
        return Ok(reply);
    }
    if r.publishes()
        && let Some(attempt) = latest
            .into_iter()
            .chain(standalone_latest)
            .find(|attempt| attempt["state"] == "attempted")
        && let Some(id) = attempt_id(attempt)
    {
        let mut held = AttemptResult::from_record(id, attempt);
        let cause = if id == "legacy" {
            "legacy-attempt"
        } else {
            "retry-required"
        };
        held.hold(cause, path, &settings.roots.common);
        reply.exit = UNKNOWN_EXIT;
        reply.attempt = Some(held);
        return Ok(reply);
    }
    if let Some(round) = checkpoint {
        check_checkpoint_request(path, record.as_ref(), settings, &worktree, &item, round)?;
    } else if let Some(doc) = &record {
        // Preservation leaves the stopped round's commit identities intact.
        if !preserve && let Some(round) = live_round(path, doc, &item, &worktree)? {
            if let RecordPush::CheckLiveRound { .. } = r {
                reply.exit = LIVE_EXIT;
                reply.live_round = Some(round);
                return Ok(reply);
            }
            return Err(refuse(
                "live-round",
                &[
                    ("round", &round),
                    ("worktree", &worktree.display().to_string()),
                ],
            ));
        }
    }
    if let RecordPush::Branch {
        args,
        preserve: true,
        ..
    } = r
    {
        if !args.is_empty() {
            return Err(refuse("preserve-branch-options", &[("issue", &item)]));
        }
        let branch = git(&worktree, "current-branch", &["branch", "--show-current"])
            .map_err(|cause| refuse("preserve-branch-unread", &[("cause", &cause)]))?;
        let expected = record
            .as_ref()
            .and_then(|doc| doc.get("branch"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty());
        if branch.is_empty()
            || !expected.map_or_else(|| branch.eq_ignore_ascii_case(&item), |name| branch == name)
        {
            return Err(refuse(
                "preserve-branch-mismatch",
                &[("issue", &item), ("branch", &branch)],
            ));
        }
    }
    match r {
        RecordPush::CheckLiveRound { landing, .. } => {
            if *landing {
                let Some(before) = record else {
                    return Err(refuse("restack-state", &[("issue", &item)]));
                };
                let current = head(&worktree)?;
                let mut landing = match RestackLanding::read(&before, &item, &worktree)? {
                    Some(landing)
                        if landing.reaches_head(&worktree, &map_file(&worktree)?, &current)? =>
                    {
                        landing
                    }
                    _ => RestackLanding {
                        original: current.clone(),
                        head: None,
                        at: env.now_secs,
                        round: before
                            .get("dev_round_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                };
                if landing.original != current {
                    landing.head = Some(current);
                }
                let mut after = before.clone();
                record::set(&mut after, LANDING, serde_json::to_value(landing)?);
                record::store(path, &before, &after, locking)?;
            }
            return Ok(reply);
        }
        RecordPush::RecordRestackValidation { run_dir, .. } => {
            let at = head(&worktree)?;
            reply.stage = Some(
                match record_stage(
                    path,
                    std::slice::from_ref(run_dir),
                    true,
                    &at,
                    None,
                    locking,
                ) {
                    Ok(Some(dir)) => dir,
                    Ok(None) => "none".into(),
                    Err(cause) => format!("unrecorded cause={cause}"),
                },
            );
            return Ok(reply);
        }
        RecordPush::CheckConflictRestack {
            head: candidate,
            base,
            ..
        } => {
            let Some(marker) = conflict_marker(&worktree, &item)? else {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            };
            if *candidate != head(&worktree)? || !publication_oid(base) {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            }
            let target = publication_target(
                &settings.worktree_cli,
                publication_cwd,
                &worktree,
                &item,
                PublicationMode::Branch,
            )?
            .base();
            if *base != target.tip {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            }
            let runs = files::runs(&worktree)?;
            let judged = crate::validate::candidate_settings(settings, &worktree, candidate)?;
            let validation = match conflict_candidate(
                &worktree, &runs, &marker, candidate, &target, &judged, env,
            )? {
                ConflictValidation::Owed => json!({"status": "owed"}),
                ConflictValidation::Unproved => json!({"status": "unproved"}),
                ConflictValidation::Passed(run) => json!({
                    "status": if run.get("head") == candidate { "exact" } else { "reused" },
                    "head": run.get("head"),
                    "run_dir": run.dir,
                }),
            };
            reply.validation = Some(validation);
            return Ok(reply);
        }
        _ => {}
    }
    if let RecordPush::Publish { base, head, .. } = r
        && (!publication_oid(base) || !publication_oid(head))
    {
        return Err(refuse("delivery-phase", &[("mode", "publish")]));
    }
    let judgement = crate::validate::publication_judgement(
        settings,
        &worktree,
        &match r {
            RecordPush::Publish { head: prepared, .. } => prepared.clone(),
            _ => head(&worktree)?,
        },
    )?;
    let delivery = judgement.delivery == crate::settings::Delivery::PushBase;
    match r {
        RecordPush::Branch { .. } if delivery && !preserve => {
            return Err(refuse("delivery-phase", &[("phase", "missing")]));
        }
        RecordPush::Prepare { .. } | RecordPush::Publish { .. } if !delivery => {
            return Err(refuse("delivery-phase", &[("delivery", "pr")]));
        }
        _ => {}
    }
    let target_mode = r
        .publication_mode()
        .expect("publication mode answered above");
    let publication_cwd = if preserve {
        worktree_roots.common.as_path()
    } else {
        publication_cwd
    };
    let target = publication_target(
        &settings.worktree_cli,
        publication_cwd,
        &worktree,
        &item,
        target_mode,
    )?;
    if let RecordPush::Branch {
        preserve_target: Some(expected),
        ..
    } = r
        && (!preserve || expected != &target)
    {
        return Err(refuse(
            "preserve-branch-binding-changed",
            &[("issue", &item)],
        ));
    }
    let target_base = target.base();
    let gate = if matches!(r, RecordPush::Checkpoint { .. }) || preserve {
        crate::validate::Gate::Open
    } else {
        judged_base(settings, &judgement, &item, &worktree, &target_base)?
    };
    let selected = (target_base, gate);
    if preserve {
        let branch = git(&worktree, "current-branch", &["branch", "--show-current"])
            .map_err(|cause| refuse("preserve-branch-unread", &[("cause", &cause)]))?;
        if target.base_ref == format!("refs/remotes/origin/{branch}") {
            return Err(refuse("preserve-branch-base", &[("branch", &branch)]));
        }
    }
    match r {
        RecordPush::Prepare { .. } | RecordPush::Publish { .. }
            if selected.1 == crate::validate::Gate::Conflict =>
        {
            return Err(selector_refusal(
                &item,
                &[
                    ("cause", "declaration-conflict"),
                    ("head", &judgement.commit),
                ],
            ));
        }
        RecordPush::Publish {
            base,
            branch,
            repository,
            base_ref,
            head: prepared,
            ..
        } => {
            let (target, gate) = &selected;
            if branch
                .as_deref()
                .map_or(*gate != crate::validate::Gate::Open, |branch| {
                    branch != target.branch()
                })
                || target.tip != *base
                || repository
                    .as_ref()
                    .is_some_and(|repo| repo != &target.repository)
                || base_ref
                    .as_ref()
                    .is_some_and(|reference| reference != &target.reference)
            {
                return Err(refuse(
                    "delivery-base-changed",
                    &[("base-ref", &target.reference), ("base", &target.tip)],
                ));
            }
            let current = head(&worktree)?;
            if current != *prepared {
                return Err(refuse(
                    "delivery-validate",
                    &[("commit", prepared), ("head", &current)],
                ));
            }
            let stored = record
                .as_ref()
                .or(standalone.as_ref())
                .and_then(|doc| doc.get("prepared_publication"))
                .and_then(|prepared| serde_json::from_value::<Receipt>(prepared.clone()).ok());
            if stored
                .is_none_or(|receipt| !receipt.matches_base(target) || receipt.commit != *prepared)
            {
                return Err(refuse(
                    "delivery-prepare",
                    &[("cause", "prepared-binding-unproved")],
                ));
            }
        }
        _ => {}
    }
    let binding_file = match r {
        RecordPush::Branch { binding, .. } | RecordPush::Publish { binding, .. } => {
            binding.as_deref()
        }
        _ => None,
    };
    let expected = if let Some(file) = binding_file {
        let expected = read_binding(&worktree_roots.common, &item, &worktree, file)?;
        if preserve
            || expected.direct != delivery
            || selected.1 != crate::validate::Gate::Held
            || selected.0 != expected.base
            || judgement.commit != expected.head
            || settings.roots.project != expected.publisher
            || PublicationValidation::of(&judgement.declaration.validate) != expected.declaration
        {
            return Err(binding_refusal(&item, "binding-changed"));
        }
        let scope = publisher_scope(
            &judgement.declaration,
            &worktree,
            &expected.head,
            &expected.base,
            expected.direct,
            env,
        )?;
        if scope != expected.scope {
            return Err(binding_refusal(&item, "binding-scope-changed"));
        }
        Some((expected.identity(file)?, scope))
    } else {
        None
    };
    let map = map_file(&worktree)?;
    let pending = map.with_file_name(PENDING);
    let conflict = match r {
        RecordPush::Branch { args, .. }
            if let Some(marker) = conflict_marker(&worktree, &item)? =>
        {
            let (target, _) = &selected;
            let [flag, candidate, base] = args.as_slice() else {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            };
            if flag != "--publish-candidate"
                || *candidate != judgement.commit
                || !publication_oid(base)
                || *base != target.tip
                || preserve
                || matches!(
                    r,
                    RecordPush::Branch {
                        binding: Some(_),
                        ..
                    }
                )
            {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            }
            let runs = files::runs(&worktree)?;
            let ConflictValidation::Passed(run) = conflict_candidate(
                &worktree,
                &runs,
                &marker,
                candidate,
                target,
                &judgement.declaration,
                env,
            )?
            else {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            };
            let reused = (run.get("head") != candidate).then(|| ReusedConflictRun {
                head: run.get("head").to_owned(),
                candidate_base: base.clone(),
            });
            Some((
                candidate.clone(),
                PendingRun {
                    dir: run.dir.clone(),
                    reused,
                },
            ))
        }
        RecordPush::Checkpoint { round: None, .. }
            if conflict_marker(&worktree, &item)?.is_some() =>
        {
            return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
        }
        _ => None,
    };
    // Judged before the landing and the map are touched: a refusal leaves
    // the restack owing its head.
    if conflict.is_none()
        && matches!(
            r,
            RecordPush::Branch {
                preserve: false,
                ..
            } | RecordPush::Publish { .. }
        )
    {
        worker_candidate(
            path,
            &judgement,
            &worktree,
            record.as_ref(),
            &selected,
            WorkerBinding {
                handoff: binding_file.is_none()
                    && !confined
                    && settings.roots.common == worktree_roots.common,
                expected: expected.as_ref(),
                direct: delivery,
                env,
            },
        )?;
    }
    // The hops a restack left are reconciled before the push, where nothing
    // new is stale yet; the run that validated the restacked head is kept
    // for the stage the push records once it lands.
    let manual_conflict = conflict.is_some();
    let keep_pending = |worktree: &Path| {
        if manual_conflict {
            return;
        }
        let Ok(at) = head(worktree) else {
            return;
        };
        if let Ok(Some((dir, ..))) = restack_run(&run_dirs(worktree), &at) {
            let _ = save_pending(&pending, &item, &at, &PendingRun { dir, reused: None });
        }
    };
    let restacked = if checkpoint.is_none() {
        remember_landing(path, &item, &worktree, &map, locking, false)?;
        let reports = consume(path, &item, &map, RESTACK, locking, None, &mut || {
            keep_pending(&worktree)
        })?;
        if let Some(reports) = reports {
            reply.reconciled.extend(reports);
            true
        } else {
            false
        }
    } else {
        false
    };
    let current = head(&worktree)?;
    let bound = if let Some((at, run)) = conflict {
        save_pending(&pending, &item, &at, &run).map_err(|cause| {
            refuse(
                "restack-conflict-record-unwritable",
                &[("cause", &cause.to_string())],
            )
        })?;
        Some((at, Some(run)))
    } else if checkpoint.is_none() {
        pending_run(&pending, &item, &current)
            .map(|dir| (current.clone(), Some(dir)))
            .or_else(|| restacked.then(|| (current.clone(), None)))
    } else {
        None
    };
    let common = &settings.roots.common;
    let cli = &settings.worktree_cli;
    let branch = selected.0.branch();
    if let RecordPush::Prepare { .. } = r {
        let push = prepare_once(
            settings,
            publication_cwd,
            &worktree,
            &item,
            &map.with_file_name(FOLD_MESSAGE),
            &target,
        )?;
        let integrated = push.status == PushStatus::Failed
            && push
                .stderr
                .lines()
                .any(|line| line.starts_with("worktree-push-base-empty: "));
        remember_landing(path, &item, &worktree, &map, locking, integrated)
            .map_err(|e| after_push(e, &push))?;
        if let Some(reports) = consume(path, &item, &map, RESTACK, locking, None, &mut || {
            keep_pending(&worktree)
        })
        .map_err(|e| after_push(e, &push))?
        {
            reply.reconciled.extend(reports);
        }
        let status = push.status.clone();
        let exit = push.exit;
        let stdout = push.stdout.clone();
        reply.push = Some(push);
        match status {
            PushStatus::Unknown => reply.exit = UNKNOWN_EXIT,
            PushStatus::Failed => reply.exit = exit.unwrap_or(1),
            PushStatus::Confirmed => {
                let base = &selected.0;
                let prepared = receipt(&stdout, "prepared-base: ")
                    .filter(|prepared| prepared.matches_base(base))
                    .ok_or_else(|| {
                        refuse(
                            "delivery-prepare",
                            &[("worktree", &worktree.display().to_string())],
                        )
                    })?;
                let store = if record.is_some() {
                    path
                } else {
                    if standalone.is_none() {
                        record::create_document(&standalone_path, &Document::new())?;
                    }
                    &standalone_path
                };
                mark_prepared(store, &prepared, locking)?;
                reply.prepared = Some(prepared);
            }
        }
        return Ok(reply);
    }
    let mut args = match r {
        RecordPush::Branch { .. } if preserve => vec![
            "--preserve-head".to_owned(),
            "--expect-head".to_owned(),
            current.clone(),
        ],
        RecordPush::Checkpoint {
            round: Some(round), ..
        } => {
            vec![
                "--checkpoint-ref".to_owned(),
                round.reference(&item),
                round.head.clone(),
            ]
        }
        RecordPush::Branch { args, .. } => {
            let (target, gate) = &selected;
            if *gate == crate::validate::Gate::Held && !manual_conflict {
                let mut pinned = vec![
                    "--publish-candidate".to_owned(),
                    judgement.commit.clone(),
                    target.tip.clone(),
                ];
                pinned.extend(args.iter().filter(|arg| *arg != "--no-rebase").cloned());
                pinned
            } else {
                args.clone()
            }
        }
        RecordPush::Checkpoint { args, .. } => args.clone(),
        RecordPush::Publish {
            base,
            head: prepared,
            ..
        } => {
            let tier = record
                .as_ref()
                .and_then(|d| d.get("tier"))
                .and_then(Value::as_str)
                .unwrap_or("standard");
            if tier == "micro" {
                micro_tier(settings, &worktree, base, prepared)?;
            }
            // The micro cycle's proof is the armed commit chain, so a range
            // whose repository's committed policy runs no git hooks is
            // validated as every other tier's is.
            let common = &worktree_roots.common;
            let chain_proves =
                tier == "micro" && Stages::read(common, flags.private_env)?.runs(Stage::GitHooks);
            if selected.1 == crate::validate::Gate::Open
                && !chain_proves
                && !standing_validation(
                    path,
                    record.as_ref(),
                    &worktree,
                    &judgement.declaration,
                    base,
                    prepared,
                )?
            {
                if confined && slot_queue_read_only(common)? {
                    return Err(refuse(
                        "delivery-validate",
                        &[("cause", "confined"), ("route", "overseer-run-validation")],
                    ));
                }
                reply.validation = Some(validate_range(
                    &judgement.declaration,
                    &worktree,
                    base,
                    prepared,
                    env,
                    locking,
                )?);
            }
            vec![
                "--to-base".to_owned(),
                base.clone(),
                "--expect-repository".to_owned(),
                target.repository.clone(),
                "--expect-base-ref".to_owned(),
                target.base_ref.clone(),
                "--expect-head".to_owned(),
                prepared.clone(),
            ]
        }
        _ => unreachable!("the read-only modes answered above"),
    };
    args.extend([
        "--expect-base".to_owned(),
        target.base_oid.clone(),
        "--expect-publication".to_owned(),
        target.expectation.clone(),
    ]);
    let name = format!("push-attempt-{}", env.round_id());
    let (store_path, previous) = if record.is_some() {
        (path, latest)
    } else {
        if standalone.is_none() {
            record::create_document(&standalone_path, &Document::new())?;
        }
        (standalone_path.as_path(), standalone_latest)
    };
    let attempt_path = store_path.with_file_name(&name);
    let mut attempt = json!({
        "id": name, "state": "attempted", "mode": r.word(), "receipt": name, "at": env.now_secs,
        "preserve": preserve,
    });
    let reference = match r {
        RecordPush::Publish { .. } => format!("refs/heads/{branch}"),
        RecordPush::Checkpoint {
            round: Some(round), ..
        } => round.reference(&item),
        _ => git(
            &worktree,
            "current-branch",
            &["symbolic-ref", "--quiet", "HEAD"],
        )
        .map_err(|_| refuse("publication-ref-unread", &[("issue", &item)]))?,
    };
    if publication_branch(&reference).is_none() {
        return Err(refuse("publication-ref-unread", &[("issue", &item)]));
    }
    let plan = PublicationPlan {
        worktree: worktree.clone(),
        mode: target_mode,
        reference,
        target,
        authorized_head: (target_mode != PublicationMode::Branch).then_some(current.clone()),
    };
    attempt["publication_repository"] = json!(plan.target.repository);
    attempt["publication_plan"] = serde_json::to_value(&plan)?;
    if let Some(round) = checkpoint {
        attempt["round"] = serde_json::to_value(round)?;
    }
    args.extend([
        "--record-attempt".into(),
        attempt_path.display().to_string(),
    ]);
    mark_attempt(
        store_path,
        previous.and_then(attempt_id),
        attempt.clone(),
        None,
        locking,
    )?;
    let cwd = publication_cwd;
    // A retiring lane can save its branch after its watch has stopped
    // reading that mailbox. Preservation does not deliver the change.
    let mut push = match (|| {
        if preserve {
            return push_once(cli, cwd, &worktree, &args, true);
        }
        let context = seed_shared_check(&attempt_path, path, settings, flags, &item)?;
        args.extend(["--require-shared-check".to_owned(), context]);
        let pushed = require_shared_check(cli, cwd, &item)
            .and_then(|()| push_once(cli, cwd, &worktree, &args, false));
        if pushed.is_err() {
            fs::remove_file(&attempt_path)
                .map_err(|e| agent_runtime::Error::io("push-attempt-remove", &attempt_path, e))?;
        }
        pushed
    })() {
        Ok(push) => push,
        Err(e) => {
            attempt["state"] = json!("failed");
            mark_attempt(store_path, Some(&name), attempt, None, locking)?;
            return Err(e);
        }
    };
    let mut answer = AttemptResult::from_record(&name, &attempt);
    let finish = (|| -> Result<Pushed> {
        let sidecar = AttemptReceipt::read(&attempt_path)?;
        let send = match &sidecar {
            Some(AttemptReceipt::Sending(send)) => {
                let recorded = loaded(store_path)?.doc;
                let active = recorded
                    .get("push_attempt")
                    .filter(|attempt| {
                        attempt_id(attempt) == Some(name.as_str())
                            && attempt["state"] == "attempted"
                    })
                    .ok_or_else(|| unsettled("publication-binding-unproved"))?;
                let authorized = PublicationPlan::recorded(active)?;
                if authorized.worktree != plan.worktree
                    || authorized.mode != plan.mode
                    || authorized.reference != plan.reference
                    || authorized.target != plan.target
                    || plan
                        .authorized_head
                        .as_ref()
                        .is_some_and(|head| authorized.authorized_head.as_ref() != Some(head))
                {
                    return Err(unsettled("publication-binding-mismatch"));
                }
                authorized.check_receipt(&worktree, send)?;
                attempt["publication_plan"] = serde_json::to_value(authorized)?;
                attempt["head"] = json!(send.head);
                attempt["send"] = serde_json::to_value(send)?;
                if (push.status == PushStatus::Failed && !definitive_rejection(&push, send))
                    || checkpoint.is_some_and(|round| !round.matches(&item, send))
                {
                    push.status = PushStatus::Unknown;
                }
                Some(send)
            }
            _ => {
                if push.status == PushStatus::Confirmed {
                    push.status = PushStatus::Unknown;
                }
                None
            }
        };
        if push.status == PushStatus::Confirmed
            && let RecordPush::Publish { base, head, .. } = r
        {
            if let Some(delivery) = receipt(&push.stdout, "pushed-base: ").filter(|d| {
                d.at.is_some()
                    && d.before == *base
                    && d.commit == *head
                    && d.matches_base(&selected.0)
            }) {
                reply.delivery = Some(delivery);
            } else {
                push.status = PushStatus::Unknown;
            }
        }
        attempt["state"] = json!(match push.status {
            PushStatus::Confirmed => "confirmed",
            PushStatus::Unknown => "attempted",
            PushStatus::Failed => "failed",
        });
        attempt["exit"] = json!(push.exit);
        if let Some(send) = send {
            answer.bind(send);
        }
        match push.status {
            PushStatus::Confirmed => answer.outcome = AttemptOutcome::Confirmed,
            PushStatus::Failed => answer.outcome = AttemptOutcome::NotLanded,
            PushStatus::Unknown => answer.hold("retry-required", path, common),
        }
        // Keep the durable sidecar until the push's hop has moved its landing
        // to the exact head the attempt can clear.
        if checkpoint.is_none() {
            remember_landing(path, &item, &worktree, &map, locking, false)?;
            if let Some(reports) = consume(path, &item, &map, PUSHED, locking, None, &mut || {})? {
                reply.reconciled.extend(reports);
            }
        }
        if let Some(send) = send {
            reply.hold_evidence_unread = record_hold_evidence(&mut attempt, &worktree, send);
        }
        mark_attempt(
            store_path,
            Some(&name),
            attempt,
            send.filter(|_| checkpoint.is_none() && push.status == PushStatus::Confirmed)
                .map(|send| send.head.as_str()),
            locking,
        )?;
        if send.is_some() || (sidecar.is_some() && push.status != PushStatus::Unknown) {
            fs::remove_file(&attempt_path)
                .map_err(|e| agent_runtime::Error::io("push-attempt-remove", &attempt_path, e))?;
        }
        if preserve && push.status == PushStatus::Confirmed {
            let confirmed = head(&worktree)?;
            if confirmed != current || send.is_none_or(|send| send.head != current) {
                return Err(refuse(
                    "preserve-head-moved",
                    &[("before", &current), ("head", &confirmed)],
                ));
            }
            reply.head = Some(confirmed);
        }
        reply.exit = match push.status {
            PushStatus::Confirmed => 0,
            PushStatus::Failed => push.exit.unwrap_or(1),
            PushStatus::Unknown => UNKNOWN_EXIT,
        };
        if reply.exit == 0
            && let Some((at, dir)) = bound
        {
            reply.stage = Some(finish_restack_stage(
                path, &pending, &worktree, &at, dir, locking,
            ));
        }
        reply.attempt = Some(answer.clone());
        reply.push = Some(push.clone());
        Ok(reply)
    })();
    finish.map_err(|error| after_attempt(error, &push, &answer))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the recovery fixture builds a private Git checkout and its native run records"
)]
mod tests {
    use super::*;

    /// Git 2.56.1's `merge-tree --write-tree --name-only -z` output, as
    /// recorded: a clean merge, and a merge whose directory rename split
    /// has a message record and no index stage, beside a content conflict.
    #[test]
    fn a_trial_merge_reads_every_conflict_git_records() {
        let tree = "70047bde8753a9344c1dec76c2c0b0ce49b53087";
        let split = "1\0a\0CONFLICT(directory rename unclear split)\0CONFLICT (directory rename split): Unclear where to rename a to; it was renamed to multiple other directories, with no destination getting a majority of the files.\n\0";
        // A record that names two affected paths and holds one.
        let truncated = "2\0a\0";
        let content = "1\0c.txt\0Auto-merging\0Auto-merging c.txt\n\x001\0c.txt\0CONFLICT (contents)\0CONFLICT (content): Merge conflict in c.txt\n\0";
        // (output, conflicts; `None` unreadable)
        for (output, conflicts) in [
            (format!("{tree}\0"), Some(vec![])),
            (
                format!("{tree}\0c.txt\0\0{split}{content}"),
                Some(vec!["a", "c.txt"]),
            ),
            (format!("{tree}\0c.txt\0\0{truncated}"), None),
            ("".to_owned(), None),
        ] {
            let read = trial_merge(output.as_bytes());
            assert_eq!(
                read.as_ref().map(|trial| trial.tree),
                conflicts.as_ref().map(|_| tree),
                "{output:?}"
            );
            assert_eq!(
                read.map(|trial| trial.conflicts.into_iter().collect::<Vec<_>>()),
                conflicts,
                "{output:?}"
            );
        }
    }

    #[test]
    fn conflict_recovery_distinguishes_owed_worker_checks_from_unproved_runs() {
        const CHILD_ROOT: &str = "ORCH_RESTACK_RECOVERY_TEST_ROOT";
        const ROW: &str = "ops::push::tests::conflict_recovery_distinguishes_owed_worker_checks_from_unproved_runs";
        let Some(worktree) = std::env::var_os(CHILD_ROOT).map(PathBuf::from) else {
            let scratch = tempfile::tempdir().unwrap();
            let worktree = scratch.path().canonicalize().unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", ROW])
                .env(CHILD_ROOT, &worktree)
                .env_remove("GIT_DIR")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
            let stdout = host::stdout_text(&out);
            assert!(
                out.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "{ROW} in its isolated child:\n{stdout}\n{}",
                host::stderr_text(&out)
            );
            return;
        };
        let git_fixture = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(&worktree)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", host::stderr_text(&output));
        };
        git_fixture(&["init", "-q", "-b", "ken-1"]);
        git_fixture(&["config", "gc.auto", "0"]);
        git_fixture(&["config", "maintenance.auto", "false"]);
        git_fixture(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=empty-hooks",
            "commit",
            "-qm",
            "resolved",
            "--allow-empty",
        ]);
        let head = head(&worktree).unwrap();
        let doc = serde_json::from_value(json!({
            "issue_id": "KEN-1",
            "branch": "ken-1",
            "worktree": worktree,
            "restack_landing": {"original": head, "head": head, "at": 1, "round": null}
        }))
        .unwrap();
        let scratch_runs = worktree.join("tmp");
        let ordinary = scratch_runs.join("dev-validate-ordinary");
        fs::create_dir_all(&ordinary).unwrap();
        fs::write(scratch_runs.join("restack-conflict-KEN-1"), "conflict\n").unwrap();
        fs::write(
            ordinary.join("start"),
            format!("head={head}\nstart=3\nvalidate-mode=ci\n"),
        )
        .unwrap();
        let ended = "at=2026-12-04T00:00:00Z";
        fs::write(ordinary.join("exit"), format!("guard-exit=0 {ended}\n")).unwrap();
        let open = || open_restack(&doc, "KEN-1", &worktree);
        assert_eq!(open().unwrap().as_deref(), Some(head.as_str()));

        let worker = scratch_runs.join("dev-validate-worker");
        fs::create_dir(&worker).unwrap();
        fs::write(
            worker.join("start"),
            format!("head={head}\nstart=2\nvalidate-mode=ci\nrestack-conflict-base={head}\n"),
        )
        .unwrap();
        assert_eq!(open().unwrap(), None);
        fs::write(
            worker.join("timing"),
            "started-at=2026-12-04T00:00:00Z\nended-at=2026-12-04T00:00:00Z\nseconds=0\n",
        )
        .unwrap();
        fs::write(worker.join("exit"), format!("guard-exit=1 {ended}\n")).unwrap();
        assert_eq!(open().unwrap(), None);
        fs::write(worker.join("exit"), "unreadable\n").unwrap();
        assert!(open().is_err());
    }
}
