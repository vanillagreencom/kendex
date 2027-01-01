//! `record-push`: an item's push through the worktree skill's `push`, run by
//! the one runner in its own process group, with the commits the item
//! records reconciled from the worktree's `kendex-rebase-map` in one
//! transition per read of the map: the hops a restack left before the push,
//! then the hop the push itself wrote. The modes are the branch push, the
//! round checkpoint (a fix round's review checkpoint, or a save of an open
//! round), the push-base delivery's preparation and publication,
//! the live-round check, the conflict proof read, and the post-push record
//! of a restack run.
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
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host::{self, Place};
use agent_runtime::reading::Reading;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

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
use crate::validate::Gate;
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

/// One mode of the push, tagged by `mode`. `args` are the worktree skill's
/// own push flags, forwarded verbatim and in order: its `push --help` is
/// their one vocabulary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecordPush {
    Branch {
        worktree: PathBuf,
        #[serde(default)]
        args: Vec<String>,
        /// Existing pull request selected by a fix or retirement workflow.
        #[serde(default)]
        pr_number: Option<NonZeroU64>,
        /// Save the current item branch to origin without rewriting it.
        /// A lane retiring its attempt or closing its stopped disk uses this.
        #[serde(default)]
        preserve: bool,
        /// Require a live merge-queue deferral for this exact branch send.
        #[serde(default)]
        queue_only: bool,
        /// A review update may defer while its pull request is unarmed and unqueued.
        #[serde(default)]
        intermediate: bool,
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
    /// Read the final selector proof before arm, or before a raw micro send.
    CheckFinalHead {
        worktree: PathBuf,
        head: String,
        #[serde(default)]
        pr_number: Option<NonZeroU64>,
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

#[derive(Debug, Deserialize, Serialize)]
struct BranchPull {
    number: NonZeroU64,
    worktree: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSend {
    head: String,
    #[serde(rename = "ref")]
    reference: String,
    repositories: Vec<String>,
    destination: SharedDestination,
    transport: PublicationTransport,
    #[serde(default)]
    numbered_pr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SharedDestination {
    Origin,
    Other,
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundCheckpoint {
    id: String,
    head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoundSave {
    id: String,
    head: String,
    /// Empty where the record confirmed no save on the ref: the send can
    /// then only create it.
    lease: String,
}

/// The attempt mode of a save, kept apart from `checkpoint` so readers
/// that select a round's review checkpoint never take a save for it.
const SAVE: &str = "save";

/// A round's publish to its own recovery ref on origin. A fix round's
/// review checkpoint creates its ref once, at its receipt's commit. A save
/// moves its ref only from the head this item's record last confirmed
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RoundSend {
    Review(RoundCheckpoint),
    Save(RoundSave),
}

impl RoundSend {
    /// The round an attempt names, read by the mode it was sent under.
    fn of(attempt: &Value) -> Option<Result<Self>> {
        let round = attempt.get("round")?.clone();
        let mismatch = |_| unsettled("checkpoint-identity-mismatch");
        Some(match attempt["mode"].as_str() {
            Some("checkpoint") => serde_json::from_value(round)
                .map(Self::Review)
                .map_err(mismatch),
            Some(SAVE) => serde_json::from_value(round)
                .map(Self::Save)
                .map_err(mismatch),
            _ => Err(unsettled("checkpoint-identity-mismatch")),
        })
    }

    fn id(&self) -> &str {
        match self {
            Self::Review(round) => &round.id,
            Self::Save(round) => &round.id,
        }
    }

    fn head(&self) -> &str {
        match self {
            Self::Review(round) => &round.head,
            Self::Save(round) => &round.head,
        }
    }

    fn mode(&self) -> &'static str {
        match self {
            Self::Review(_) => "checkpoint",
            Self::Save(_) => SAVE,
        }
    }

    fn lease(&self) -> &str {
        match self {
            Self::Review(_) => "",
            Self::Save(round) => &round.lease,
        }
    }

    fn reference(&self, item: &str) -> String {
        let kind = match self {
            Self::Review(_) => "review",
            Self::Save(_) => SAVE,
        };
        format!(
            "refs/heads/recovery/{}-{kind}-{}",
            item.to_ascii_lowercase(),
            self.id()
        )
    }

    fn matches(&self, item: &str, send: &SendIdentity) -> bool {
        send.version == ATTEMPT_VERSION
            && self.head() == send.head
            && self.reference(item) == send.reference
            && send.before.is_empty()
            && send.lease.as_deref() == Some(self.lease())
    }

    /// The worktree transport's flags for this send.
    fn args(&self, item: &str) -> Vec<String> {
        let mut args = vec![
            "--checkpoint-ref".to_owned(),
            self.reference(item),
            self.head().to_owned(),
        ];
        if !self.lease().is_empty() {
            args.extend(["--checkpoint-lease".to_owned(), self.lease().to_owned()]);
        }
        args
    }

    fn record(&self) -> Result<Value> {
        Ok(match self {
            Self::Review(round) => serde_json::to_value(round)?,
            Self::Save(round) => serde_json::to_value(round)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub(crate) struct CheckpointSend {
    pub reference: String,
    pub head: String,
    pub destination: String,
    pub sent_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub(crate) enum CheckpointRelease {
    Pending,
    Deleted,
    Absent,
    Kept {
        cause: String,
    },
    Unconfirmed {
        cause: String,
    },
    /// A later save moved the ref, so this send's lease could match a
    /// commit the later save left there.
    Superseded,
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

fn attempts(doc: &Document) -> impl Iterator<Item = &Value> {
    doc.get("push_attempt").into_iter().chain(
        doc.get("push_attempt_history")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|history| history.values()),
    )
}

/// A round send the record names that may have reached origin, before
/// its identity and destination are judged.
struct Sent {
    round: RoundSend,
    send: std::result::Result<SendIdentity, &'static str>,
    at: Option<u64>,
}

/// The round sends that may have reached origin: every review checkpoint,
/// and for each save ref only its newest send by `at`, then `id`. A save
/// moves its ref, so an older send no longer names what origin holds
/// there, and releasing or leasing on it would act on a commit the ref
/// left. A save ref with a send this cannot order yields that ref unread.
/// An attempt prepared but never sent, or one that failed or did not land,
/// reached nothing.
fn sent_rounds(record: &Path, doc: &Document) -> Vec<Sent> {
    let mut sent = Vec::new();
    let mut saves = BTreeMap::<String, Vec<_>>::new();
    for attempt in attempts(doc) {
        let Some(Ok(round)) = RoundSend::of(attempt) else {
            continue;
        };
        if !valid_item(round.id()) || !publication_oid(round.head()) {
            continue;
        }
        let send = match attempt["state"].as_str() {
            Some("confirmed" | "attempted") if attempt.get("send").is_some() => {
                inline_send(attempt)
                    .and_then(|send| send.ok_or_else(|| unsettled("invalid-record")))
            }
            Some("attempted") => match attempt_receipt(record, attempt) {
                Ok(AttemptReceipt::Preparing { .. }) => continue,
                Ok(AttemptReceipt::Sending(send)) => Ok(send),
                Err(error) => Err(error),
            },
            Some("confirmed") => Err(unsettled("missing-receipt")),
            _ => continue,
        };
        let at = attempt["at"].as_u64();
        let entry = Sent {
            round,
            send: send.map_err(|_| "send-unread"),
            at,
        };
        match &entry.round {
            RoundSend::Review(_) => sent.push(entry),
            RoundSend::Save(save) => saves
                .entry(save.id.clone())
                .or_default()
                .push((at.zip(attempt_id(attempt)), entry)),
        }
    }
    for group in saves.into_values() {
        let newest = if group.iter().all(|(key, _)| key.is_some()) {
            group
                .into_iter()
                .max_by(|(left, _), (right, _)| left.cmp(right))
        } else {
            group.into_iter().next().map(|(key, mut entry)| {
                entry.send = Err("send-time-unread");
                (key, entry)
            })
        };
        sent.extend(newest.map(|(_, entry)| entry));
    }
    sent
}

/// The head the newest send of round `id`'s save ref left there; empty
/// where none reached origin. An unreadable newest send also leaves the
/// lease empty, so the transport refuses the existing ref rather than
/// overwrite a commit there.
fn save_lease(record: &Path, doc: &Document, id: &str) -> String {
    sent_rounds(record, doc)
        .into_iter()
        .find_map(|sent| match sent.round {
            RoundSend::Save(round) if round.id == id => Some(if sent.send.is_ok() {
                round.head
            } else {
                String::new()
            }),
            _ => None,
        })
        .unwrap_or_default()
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

/// One send [`round_sends`] selects for a round's ref.
pub(crate) struct RoundRef {
    pub reference: String,
    /// A save ref, which a later save moves: the selected send is the only
    /// one that names what origin holds there.
    pub moves: bool,
    pub send: std::result::Result<CheckpointSend, &'static str>,
}

/// Each review checkpoint and save ref the record names, by its ref, with
/// the send [`sent_rounds`] selects for it. An unconfirmed push can have
/// reached origin before its answer was lost.
pub(crate) fn round_sends(
    record: &Path,
    doc: &Document,
    item: &str,
) -> impl Iterator<Item = RoundRef> {
    sent_rounds(record, doc)
        .into_iter()
        .map(move |Sent { round, send, at }| {
            let send = send.and_then(|send| {
                if !round.matches(item, &send) {
                    return Err("send-identity-mismatch");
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
                    sent_at: at.ok_or("send-time-unread")?,
                })
            });
            RoundRef {
                reference: round.reference(item),
                moves: matches!(round, RoundSend::Save(_)),
                send,
            }
        })
}

impl CheckpointSend {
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
        if !credential_free_checkpoint_url(&self.destination) {
            return CheckpointRelease::kept("destination-url-refused");
        }
        let out = host::run_tagged_in(
            "close",
            "worktree",
            worktree_cli,
            "_orch-checkpoint-transport",
            &[
                "_orch-checkpoint-transport",
                item,
                &delivery.repo,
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
    fn worktree(&self) -> &Path {
        match self {
            RecordPush::Branch { worktree, .. }
            | RecordPush::Checkpoint { worktree, .. }
            | RecordPush::Prepare { worktree }
            | RecordPush::Publish { worktree, .. }
            | RecordPush::CheckShared { worktree, .. }
            | RecordPush::Retry { worktree, .. }
            | RecordPush::CheckLiveRound { worktree, .. }
            | RecordPush::CheckFinalHead { worktree, .. }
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
            RecordPush::CheckShared { .. } => "check-shared",
            RecordPush::Retry { .. } => "retry",
            RecordPush::CheckLiveRound { .. } => "check-live-round",
            RecordPush::CheckFinalHead { .. } => "check-final-head",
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
            | RecordPush::CheckShared { .. }
            | RecordPush::CheckLiveRound { .. }
            | RecordPush::CheckFinalHead { .. }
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub base: String,
    pub before: String,
    pub commit: String,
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
    /// A private item's stopped save, held by its file or by the base.
    Filed,
}

impl AttemptOutcome {
    fn word(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::NotLanded => "not-landed",
            Self::Unresolved => "unresolved",
            Self::Held => "held",
            Self::Filed => "filed",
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
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<SavedFile>,
}

/// The Git bundle of a private item's stopped save. Origin never held it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedFile {
    pub path: PathBuf,
    pub sha256: String,
    pub head: String,
}

impl SavedFile {
    /// The file a `filed` attempt names, `None` where the base held its head.
    pub(super) fn of(attempt: &Value) -> Result<Option<SavedFile>> {
        Ok(serde_json::from_value(attempt["file"].clone())?)
    }

    /// Write the commits `base` lacks. `None` where it holds every one.
    fn write(worktree: &Path, id: &str, head: &str, base: &str) -> Result<Option<SavedFile>> {
        let path = worktree.join(format!("tmp/private-{id}.bundle"));
        let (file, base) = (path.display().to_string(), format!("^{base}"));
        let failed = |e: String| refuse("private-save", &[("path", &file), ("cause", &e)]);
        let run = |args: &[&str]| git(worktree, "private-save", args).map_err(failed);
        if run(&["rev-list", "--count", "HEAD", &base])? == "0" {
            return Ok(None);
        }
        run(&["bundle", "create", "--quiet", &file, "HEAD", &base])?;
        if !bundled(worktree, &path, head).map_err(failed)? {
            return Err(failed("head-moved".into()));
        }
        let sha256 = sha256(&fs::read(&path).map_err(|e| failed(e.to_string()))?);
        let head = head.to_owned();
        Ok(Some(SavedFile { path, sha256, head }))
    }
}

/// Whether the base published from `project` holds `head`.
pub(super) fn based(project: &Path, head: &str) -> bool {
    let holds = |base: String| {
        git(
            project,
            "private-base",
            &["merge-base", "--is-ancestor", head, &base],
        )
    };
    publication_base(project, project).and_then(holds).is_ok()
}

/// Whether the bundle at `path` holds `head`, once Git verifies it in `repo`.
pub(super) fn bundled(repo: &Path, path: &Path, head: &str) -> std::result::Result<bool, String> {
    let path = path.display().to_string();
    let refs = git(repo, "bundle-verify", &["bundle", "verify", &path])?;
    Ok(refs.lines().any(|line| line == format!("{head} HEAD")))
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The reply: what each step did, and the exit the command answers with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pushed {
    pub mode: &'static str,
    pub exit: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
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
    #[serde(skip)]
    queue_retry_head: Option<String>,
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

pub(super) fn head(worktree: &Path) -> Result<String> {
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

/// Worktree transport reads the shared checkout's settings from the
/// physical parent of the common Git directory.
fn publication_common(worktree: &Path) -> std::result::Result<PathBuf, String> {
    let common = git(
        worktree,
        "publication-common-dir",
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = fs::canonicalize(&common).map_err(|e| format!("{common}: {e}"))?;
    common
        .parent()
        .map(Path::to_owned)
        .ok_or_else(|| format!("common Git directory has no parent: {}", common.display()))
}

fn publication_base(publisher: &Path, worktree: &Path) -> std::result::Result<String, String> {
    crate::repo::publication_base(publisher, &publication_common(worktree)?)
        .map_err(|cause| cause.to_string())
}

/// Bind the clean-worktree report to the ref and commit the push sent.
fn clean_hold_base(
    project: &Path,
    worktree: &Path,
    send: &SendIdentity,
) -> std::result::Result<Option<String>, String> {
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
    let base = publication_base(project, worktree)
        .map_err(|cause| format!("publication-base: {cause}"))?;
    let base = read_git(
        "publication-base",
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    Ok(matches_branch_tip(worktree, &send.reference, &send.head)?.then_some(base))
}

/// Use the same evidence owner when Git confirms a send or a retry
/// observes it. The proof is advisory to the transport result.
fn record_hold_evidence(
    attempt: &mut Value,
    project: &Path,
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
    match clean_hold_base(project, worktree, send) {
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
    if crate::marker::read_only_record(&record)? != crate::marker::ReadOnlyRecord::Clear {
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

fn hosted_publisher_common(worktree: &Path, item: &str) -> Result<Option<PathBuf>> {
    let checkout = crate::marker::checkout(worktree)?;
    let path = crate::marker::launch_path(&checkout.common, item);
    path.try_exists()
        .map(|exists| exists.then_some(checkout.common))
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
    worktree: &Path,
    item: &str,
    required: bool,
) -> Result<bool> {
    if !required
        && !record::fleet_path(&settings.state_dir)
            .try_exists()
            .map_err(|e| shared_unread(item, &e.to_string()))?
        && hosted_publisher_common(worktree, item)?.is_none()
    {
        return Ok(false);
    }
    let state_dir = std::path::absolute(&settings.state_dir)
        .map_err(|e| shared_unread(item, &e.to_string()))?;
    let item_file = std::path::absolute(path).map_err(|e| shared_unread(item, &e.to_string()))?;
    let context = json!({
        "phase": "preparing",
        "version": ATTEMPT_VERSION,
        "publisher": std::process::id(),
        "shared_check": {"state_dir": state_dir, "item_file": item_file, "private_env": flags.private_env},
    });
    let doc = serde_json::from_value(context)?;
    record::create_document(attempt, &doc)?;
    Ok(true)
}

#[allow(
    clippy::disallowed_methods,
    reason = "reads the publication's remote refs and fetches pinned objects only"
)]
fn shared_git(
    settings: &Settings,
    worktree: &Path,
    operation: &'static str,
    args: &[&str],
) -> std::result::Result<Vec<u8>, String> {
    let auth = settings
        .roots
        .project
        .join(".agents/skills/github/scripts/git-https-auth");
    let (label, program) = if auth.is_file() {
        ("git-https-auth", auth.as_path())
    } else {
        ("git", Path::new("git"))
    };
    let out = host::run_tagged_in(
        TAG,
        label,
        program,
        operation,
        args,
        Place {
            cwd: Some(worktree),
            env: &[("LC_ALL", std::ffi::OsStr::new("C"))],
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

fn pushed_shared_tip(
    settings: &Settings,
    worktree: &Path,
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
    let bytes = shared_git(
        settings,
        worktree,
        "shared-ref",
        &["ls-remote", "--refs", "origin", &reference],
    )?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let row = std::str::from_utf8(&bytes).map_err(|_| "invalid-shared-ref".to_owned())?;
    let (oid, actual) = row
        .trim_end_matches('\n')
        .split_once('\t')
        .ok_or("invalid-shared-ref")?;
    if actual != reference || !publication_oid(oid) {
        return Err("invalid-shared-ref".to_owned());
    }
    Ok(Some((reference, oid.to_owned())))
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
    head: &str,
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
    fetch_object(settings, worktree, &holder.head).map_err(|cause| unread(&cause))?;
    let range = format!("{head}...{}", holder.head);
    let changed = shared_git(
        settings,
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
            env: &[("LC_ALL", std::ffi::OsStr::new("C"))],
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
    let resolver = crate::repo::resolver(&settings.roots.project);
    let origin = || crate::repo::origin(&resolver, worktree);
    let evidence = if let Some(common) = hosted_publisher_common(worktree, item)? {
        // The watch reads the mailbox in the worktree the hosted launch marked.
        let recorded = match crate::marker::read_in(&common, item) {
            Reading::Live(root) => root,
            Reading::Gone => return Err(shared_unread(item, "marker-missing")),
            Reading::Unreadable { cause } => return Err(shared_unread(item, cause)),
        };
        let recorded = fs::canonicalize(recorded)
            .map_err(|_| shared_unread(item, "marker-worktree-unread"))?;
        if recorded != worktree {
            return Err(refuse(
                "push-shared-evidence-unread",
                &[
                    ("item", item),
                    ("cause", "publisher-worktree-mismatch"),
                    ("recorded", &recorded.display().to_string()),
                    ("worktree", &worktree.display().to_string()),
                ],
            ));
        }
        let repo = origin().map_err(|e| shared_unread(item, &e.to_string()))?;
        crate::mailbox::Mailbox::new(settings.lane_mail_cli.clone()).request_shared_publication(
            worktree,
            &PublicationRequest::new(
                item,
                &repo,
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
                pushed_shared_tip(settings, worktree, lane, reference, intents)
            },
        )?;
        let Some(evidence) = evidence else {
            return Ok(());
        };
        evidence
    };
    if !evidence.scope.is_empty() {
        match send.destination {
            SharedDestination::Origin => {}
            SharedDestination::Unread => {
                return Err(shared_unread(item, "read-publication-destination-identity"));
            }
            SharedDestination::Other => {
                let repo = origin().map_err(|cause| match cause {
                    crate::repo::Unread::Unresolved => {
                        shared_unread(item, "push-destination-unbound")
                    }
                    _ => shared_unread(item, "read-publication-destination-identity"),
                })?;
                for endpoint in &send.repositories {
                    match crate::repo::public_endpoint(
                        &resolver,
                        endpoint,
                        crate::repo::EndpointHost::Checkout,
                    ) {
                        Ok(candidate) if candidate.eq_ignore_ascii_case(&repo) => {}
                        Ok(_) | Err(crate::repo::Unread::Unresolved) => {
                            return Err(shared_unread(item, "push-destination-unbound"));
                        }
                        Err(_) => {
                            return Err(shared_unread(
                                item,
                                "read-publication-destination-identity",
                            ));
                        }
                    }
                }
            }
        }
    }
    for holder in &evidence.holders {
        check_shared_trial(settings, worktree, item, &send.head, &evidence, holder)?;
    }
    Ok(())
}

fn check_branch_pull(
    settings: &Settings,
    worktree: &Path,
    send: &SharedSend,
    pull: &BranchPull,
) -> Result<bool> {
    let number = pull.number.to_string();
    let refused = |cause: &str| refuse("push-pr-binding", &[("pr", &number), ("cause", cause)]);
    if pull.worktree != worktree {
        return Err(refused("worktree-mismatch"));
    }
    if send.transport != PublicationTransport::Branch {
        return Err(refused("branch-transport-required"));
    }
    let publisher = &settings.roots.common;
    let resolver = crate::repo::resolver(publisher);
    let forge = crate::repo::forge_origin(&resolver, publisher)
        .map_err(|_| refused("publisher-repo-unread"))?;
    let (hostname, repo) = forge
        .split_once('/')
        .ok_or_else(|| refused("publisher-repo-invalid"))?;
    crate::verify::validate_repo(repo).map_err(|_| refused("publisher-repo-invalid"))?;
    let scope = [
        ("GH_HOST".into(), hostname.into()),
        ("GH_REPO".into(), "".into()),
        ("GITHUB_REPOSITORY".into(), "".into()),
    ];
    let mut credentials = crate::watch::github::select_sign_in_for_host(
        publisher, &scope, hostname,
    )
    .map_err(|error| match error {
        Error::Runtime(ref error) if host::reached_deadline(error) => {
            refused("credentials-timeout")
        }
        error => {
            let fields = error.fields();
            let cause = fields
                .iter()
                .find_map(|(key, value)| (key == "auth-cause").then_some(value.as_str()));
            refused(match cause {
                Some("server_failure") => "credentials-server-failure",
                Some("timeout") => "credentials-timeout",
                Some("unavailable") => "credentials-unavailable",
                _ => "credentials-unread",
            })
        }
    })?;
    credentials.extend(scope);
    let gh = crate::verify::Gh::with_env(Path::new("gh"), credentials)
        .tagged(TAG)
        .in_dir(publisher);
    let head = crate::verify::publication_pull_head(&gh, hostname, repo, pull.number.get())
        .map_err(refused)?;
    let crate::verify::wire::Nullable::Present(head_repo) = head.repo else {
        return Err(refused("pr-head-repo-missing"));
    };
    if !head_repo.full_name.eq_ignore_ascii_case(repo) {
        return Err(refused("pr-head-repo-mismatch"));
    }
    let branch = git(worktree, "current-branch", &["branch", "--show-current"])
        .map_err(|_| refused("branch-unread"))?;
    if head.branch != branch || publication_branch(&send.reference) != Some(branch.as_str()) {
        return Err(refused("pr-branch-mismatch"));
    }
    for endpoint in &send.repositories {
        let actual = crate::repo::forge_endpoint(&resolver, endpoint)
            .map_err(|_| refused("push-destination-unread"))?;
        if !actual.eq_ignore_ascii_case(&forge) {
            return Err(refused("push-destination-mismatch"));
        }
    }
    if !crate::validate::publication_judgement(settings, worktree, &send.head)?.declares_gate() {
        return Ok(true);
    }
    crate::validate::pull_unarmed(&gh, repo, pull.number.get())
        .map_err(|cause| final_pull_unread(&cause))
}

fn active_attempt(doc: &Document) -> Option<&Value> {
    doc.get("push_attempt")
        .filter(|attempt| attempt["state"] == "attempted")
}

fn branch_recovery(attempt: &Value) -> bool {
    attempt["preserve"] == true
        || attempt["intermediate"] == true
        || (attempt["mode"] == "checkpoint" && attempt.get("round").is_none())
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

fn round_identity(worktree: &Path, item: &str, id: &str) -> super::artifact::Identity {
    super::artifact::Identity {
        worktree: worktree.to_path_buf(),
        issue: item.to_owned(),
        round_id: id.to_owned(),
    }
}

fn current_checkpoint(
    settings: &Settings,
    worktree: &Path,
    item: &str,
    id: &str,
) -> Result<RoundCheckpoint> {
    let receipt = super::artifact::checkpoint_head(settings, &round_identity(worktree, item, id))?;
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

/// What a round checkpoint request publishes for the open dev round it
/// names. A fix round, one begun with `checkpoint_base`, publishes its
/// review checkpoint once its dev return stands. Before that, and in a
/// build round, the request saves the checkout's head, so the round's
/// commits reach origin while the pull request and the item branch stay
/// where they are.
fn round_request(
    path: &Path,
    doc: Option<&Document>,
    settings: &Settings,
    worktree: &Path,
    item: &str,
    round: &RoundCheckpoint,
) -> Result<RoundSend> {
    let inactive = || refuse("checkpoint-round", &[("round", &round.id)]);
    let doc = doc.ok_or_else(inactive)?;
    if doc.get("dev_round_id").and_then(Value::as_str) != Some(&round.id) {
        return Err(inactive());
    }
    let stage = state::ItemState::view(path, doc)?
        .stages
        .into_iter()
        .find(|stage| {
            stage.kind != state::StageKind::Validate
                && stage.end.is_none()
                && stage.round_id.as_deref() == Some(&round.id)
        })
        .ok_or_else(inactive)?;
    if checkpoint_worktree(doc, item)? != worktree {
        return Err(refuse("checkpoint-worktree", &[("issue", item)]));
    }
    if let Some(base) = stage.checkpoint_base
        && super::artifact::returned(settings, &round_identity(worktree, item, &round.id))?
    {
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
        return Ok(RoundSend::Review(current));
    }
    let current = head(worktree)?;
    if round.head != current {
        return Err(refuse(
            "checkpoint-head",
            &[
                ("round", &round.id),
                ("head", &round.head),
                ("checkout", &current),
            ],
        ));
    }
    Ok(RoundSend::Save(RoundSave {
        id: round.id.clone(),
        lease: save_lease(path, doc, &round.id),
        head: current,
    }))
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
    let round = RoundSend::Review(current_checkpoint(settings, &worktree, item, id)?);
    if round.head() == base {
        return Ok(());
    }
    let filed = |attempt: &Value| {
        attempt["state"] == "filed"
            && matches!(RoundSend::of(attempt), Some(Ok(saved)) if saved == round)
            && SavedFile::of(attempt).is_ok_and(|file| {
                file.is_none_or(|file| {
                    fs::read(&file.path).is_ok_and(|bytes| sha256(&bytes) == file.sha256)
                })
            })
    };
    if attempts(doc).any(filed) {
        return Ok(());
    }
    let send = attempts(doc)
        .filter(|attempt| attempt["state"] == "confirmed")
        .filter_map(|attempt| {
            let recorded = RoundSend::of(attempt)?.ok()?;
            let send: SendIdentity = serde_json::from_value(attempt["send"].clone()).ok()?;
            (recorded == round && round.matches(item, &send)).then_some(send)
        })
        .next()
        .ok_or_else(|| {
            refuse(
                "checkpoint-unconfirmed",
                &[
                    ("round", id),
                    ("head", round.head()),
                    ("ref", &round.reference(item)),
                ],
            )
        })?;
    send.confirm_live(&worktree, settings, false, Some("origin"))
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

/// A rebase would move commits out from under an agent in an active round.
/// A build round can resume on its open stage with a failed receipt still
/// present. Stamped fix rounds release the guard when their receipt stands.
fn live_round(path: &Path, doc: &Document, item: &str, worktree: &Path) -> Result<Option<String>> {
    let round = doc
        .get("dev_round_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if round.is_empty() {
        return Ok(None);
    }
    let stages = validate::stages(path, doc)?;
    let stage = state::round_stage(&stages, round);
    if stage.is_some_and(|s| s.end.is_some()) {
        return Ok(None);
    }
    let tmp = worktree.join("tmp");
    let stamped = stands(&tmp.join(format!("dev-round-{item}-{round}.json")))?;
    let build_stage = stage.is_some_and(|s| {
        matches!(s.kind, state::StageKind::Dev | state::StageKind::Implement)
            && s.checkpoint_base.is_none()
    });
    if !stamped && !build_stage {
        return Ok(None);
    }
    if (stamped && stands(&tmp.join(format!("dev-return-{item}-{round}.json")))?)
        || stands(&tmp.join(format!("paths-ask-{item}-{round}.md")))?
    {
        return Ok(None);
    }
    if !stamped {
        return Ok(Some(round.to_owned()));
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
    Ok((!receipt).then(|| round.to_owned()))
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
    fn ready(&self, worktree: &Path, item: &str, head: &str, doc: &Document) -> Result<bool> {
        if conflict_marker(worktree, item)?.is_some() {
            let stages = validate::stages(worktree, doc)?;
            return Ok(!matches!(
                conflict_validation(
                    worktree,
                    &files::runs(worktree)?,
                    head,
                    ConflictNeed {
                        // Recovery recognizes a finished pending run. The
                        // candidate's publication rechecks live admission.
                        queue_deferred: Some(true),
                        stages: &stages,
                        ..ConflictNeed::default()
                    }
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
    /// Exact candidates can use deferral while admission stands. A source
    /// or a clean retry needs an actual worker pass.
    queue_deferred: Option<bool>,
    /// Only a publication of this exact candidate can use required PR CI.
    pending_pr_admitted: bool,
    queue_worker_admitted: bool,
    stages: &'a [state::Stage],
    /// The heads whose narrowed runs cite this one: a source among them
    /// closes a cycle, which proves nothing.
    citing: &'a [&'a str],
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
    stages: &[state::Stage],
) -> Result<bool> {
    let need = ConflictNeed {
        admission: ConflictAdmission::Exact(declaration),
        stages,
        ..ConflictNeed::default()
    };
    source_passed(worktree, &files::runs(worktree)?, head, need)
}

/// Whether `head`'s conflict validation passed and stands as a narrowing
/// source after judging subsequent local runs at its tree.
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
    no_contrary_conflict_run(runs, pass.get("tree"), pass.stage()?.start)
}

fn no_contrary_conflict_run(runs: &[RunFile], tree: &str, start: u64) -> Result<bool> {
    let stages = runs
        .iter()
        .filter(|run| run.get("tree") == tree)
        .map(RunFile::stage)
        .collect::<Result<Vec<_>>>()?;
    Ok(!proof::contrary_conflict_run(&stages, tree, start))
}

fn deferred_conflict_proved(
    worktree: &Path,
    run: &RunFile,
    stage: &state::Stage,
    base: &str,
    tree: &str,
) -> Result<bool> {
    let Some(proof) = stage.proof.as_ref() else {
        return Ok(false);
    };
    let Some(comparison) = proof.queue_deferred.as_deref() else {
        return Ok(false);
    };
    if stage.end.is_none()
        || stage.outcome != Some(state::StageOutcome::Pass)
        || proof.mode != state::ValidateMode::Ci
        || proof.scoped
        || !proof.cmd.is_empty()
        || proof.reused.is_some()
        || proof.ci_fallback.is_some()
        || proof.ci_event.as_deref() != Some("merge_group")
        || proof.tree != tree
        || proof.base != comparison
        || proof.class_base.as_deref() != Some(comparison)
    {
        return Ok(false);
    }
    if !conflict_context_matches(run, proof, comparison) {
        return Ok(false);
    }
    // A narrowed comparison is a trial-merge commit with the pinned
    // whole-branch base as its sole parent.
    if comparison == base {
        return Ok(true);
    }
    let parents = git(
        worktree,
        "restack-comparison",
        &["rev-list", "--parents", "-n1", comparison, "--"],
    )
    .map_err(|cause| refuse("restack-comparison", &[("cause", &cause)]))?;
    Ok(parents == format!("{comparison} {base}"))
}

fn conflict_context_matches(run: &RunFile, proof: &state::Proof, comparison: &str) -> bool {
    crate::validate::MergeGroupContext::read(
        &run.dir.join(crate::validate::MERGE_GROUP_CONTEXT_FILE),
    )
    .is_ok_and(|context| {
        context.base == comparison
            && context.tree == proof.tree
            && context.change_class == proof.class
            && super::validate::paths_hash(&context.paths) == proof.paths_hash
    })
}

fn conflict_start(run: &RunFile) -> u64 {
    run.get("start").parse().unwrap_or(u64::MAX)
}

fn pending_pr_run(run: &RunFile) -> bool {
    run.get("ci-event") == "pull_request"
        && run.get("validate-mode") == "ci"
        && run.get("scoped").is_empty()
}

fn scoped_pr_run(run: &RunFile) -> bool {
    run.get("ci-event") == "pull_request"
        && run.get("validate-mode") == "ci"
        && run.get("scoped") == "true"
}

fn pinned_conflict_passed(run: &RunFile, stage: &state::Stage, tree: &str, base: &str) -> bool {
    let pinned = |proof: &state::Proof| {
        full_base_oid(base)
            && proof.tree == tree
            && proof.base == base
            && proof.class_base.as_deref() == Some(base)
            && run.get("restack-conflict-source").is_empty()
    };
    if pending_pr_run(run) {
        stage.end.is_some()
            && stage.outcome == Some(state::StageOutcome::Pass)
            && stage.proof.as_ref().is_some_and(|proof| {
                pinned(proof)
                    && proof.cmd.is_empty()
                    && proof.reused.is_none()
                    && proof.ci_fallback.is_none()
            })
    } else {
        (scoped_pr_run(run) || proof::is_conflict_local_selection(stage))
            && proof::conflict_attempt(stage).is_some_and(pinned)
    }
}

fn committed_conflict_tree(worktree: &Path, head: &str) -> Result<String> {
    git(
        worktree,
        "restack-tree",
        &["rev-parse", &format!("{head}^{{tree}}")],
    )
    .map_err(|cause| refuse("restack-tree", &[("cause", &cause)]))
}

fn admitted_conflict_attempt<'a>(
    stages: &'a [state::Stage],
    run: &RunFile,
) -> Option<&'a state::Stage> {
    let dir = run.dir.to_str()?;
    stages.iter().find(|stage| {
        stage.kind == state::StageKind::Validate
            && stage.round_id.is_some()
            && stage.run_dir.as_deref() == Some(dir)
    })
}

fn failed_recorded_conflict(stages: &[state::Stage], head: &str, since: u64) -> bool {
    stages.iter().any(|stage| {
        stage.kind == state::StageKind::Validate
            && proof::starts_at_or_after(stage.start, since)
            && stage
                .proof
                .as_ref()
                .is_some_and(|proof| proof.caller == "restack" && proof.head == head)
            && (stage.end.is_none() || stage.outcome != Some(state::StageOutcome::Pass))
    })
}

/// Only the newest conflict attempts count. Directory order can choose a
/// record once every attempt in that recorded second proves the candidate.
fn latest_conflict_attempts<'a>(
    runs: &'a [RunFile],
    head: &str,
) -> impl Iterator<Item = &'a RunFile> {
    let mut latest_start = None;
    runs.iter()
        .rev()
        .filter(move |run| run.get("head") == head && !run.get("restack-conflict-base").is_empty())
        .take_while(move |run| {
            let start = conflict_start(run);
            start == *latest_start.get_or_insert(start)
        })
}

fn conflict_validation<'a>(
    worktree: &Path,
    all_runs: &'a [RunFile],
    head: &str,
    need: ConflictNeed<'_>,
) -> Result<Option<ConflictValidation<'a>>> {
    let mut runs = latest_conflict_attempts(all_runs, head);
    let Some(latest) = runs.next() else {
        let since = need
            .stages
            .iter()
            .filter(|stage| {
                stage
                    .proof
                    .as_ref()
                    .is_some_and(|proof| proof.caller == "restack" && proof.head == head)
            })
            .map(|stage| stage.start)
            .max()
            .unwrap_or_default();
        if failed_recorded_conflict(need.stages, head, since) {
            return Ok(Some(ConflictValidation::Unproved));
        }
        return Ok(None);
    };
    let required_base = need
        .base
        .unwrap_or_else(|| latest.get("restack-conflict-base"));
    let latest_start = conflict_start(latest);
    if failed_recorded_conflict(need.stages, head, latest_start) {
        return Ok(Some(ConflictValidation::Unproved));
    }
    let tree = committed_conflict_tree(worktree, head)?;
    let mut declared = true;
    for run in std::iter::once(latest).chain(runs) {
        if required_base != run.get("restack-conflict-base") {
            return Ok(Some(ConflictValidation::Unproved));
        }
        run.record()?;
        let stage = run.stage()?;
        let admitted = admitted_conflict_attempt(need.stages, run);
        if let Some(admitted) = admitted
            && (admitted.end.is_none()
                || admitted.outcome != Some(state::StageOutcome::Pass)
                || !admitted
                    .proof
                    .as_ref()
                    .zip(stage.proof.as_ref())
                    .is_some_and(|(trusted, native)| {
                        trusted.head == native.head
                            && trusted.tree == native.tree
                            && trusted.mode == native.mode
                            && trusted.scoped == native.scoped
                            && trusted.base == native.base
                            && trusted.class_base == native.class_base
                            && trusted.cmd == native.cmd
                            && trusted.ci_fallback == native.ci_fallback
                            && trusted.ci_event.as_deref().unwrap_or_default()
                                == run.get("ci-event")
                    }))
        {
            return Ok(Some(ConflictValidation::Unproved));
        }
        if !run.get("queue-deferred").is_empty() {
            if !deferred_conflict_proved(worktree, run, &stage, required_base, &tree)?
                || !no_contrary_conflict_run(all_runs, &tree, latest_start)?
            {
                return Ok(Some(ConflictValidation::Unproved));
            }
            declared &= need.queue_deferred.unwrap_or(false);
            // The queue covers the whole candidate. A prior worker pass
            // can supply the comparison without supplying validation.
            continue;
        }
        if pending_pr_run(run) || scoped_pr_run(run) || proof::is_conflict_local_selection(&stage) {
            if !pinned_conflict_passed(run, &stage, &tree, required_base)
                || !no_contrary_conflict_run(all_runs, &tree, latest_start)?
            {
                return Ok(Some(ConflictValidation::Unproved));
            }
            declared &= if pending_pr_run(run) {
                need.pending_pr_admitted
            } else {
                let declaration = if scoped_pr_run(run) {
                    // A covered PR selector can serve an equivalent clean replay.
                    need.admission.source().head()
                } else {
                    need.base.and(need.admission.head())
                };
                declaration
                    .zip(admitted)
                    .is_some_and(|(declaration, worker)| {
                        declaration.exact_conflict_selection(
                            worker,
                            need.stages,
                            (head, &tree, required_base),
                        )
                    })
            };
            continue;
        }
        let Some(pass) = proof::conflict_pass(&stage).filter(|pass| pass.tree == tree) else {
            return Ok(Some(ConflictValidation::Unproved));
        };
        if pass.ci_fallback.as_deref() == Some(crate::validate::SELECTION_UNREAD)
            && let Some(declaration) = need.admission.source().head()
        {
            declared &= admitted.is_some_and(|worker| {
                declaration.complete_conflict_fallback(
                    worker,
                    need.stages,
                    (head, &tree, required_base),
                )
            });
        }
        if let Some(declaration) = need.admission.head() {
            if need.base.is_some()
                && pass.mode == state::ValidateMode::Ci
                && admitted.is_none()
                && run.get("ci-fallback") != crate::validate::RANGE_WORKER
            {
                declared &= run.get("ci-event") == "merge_group"
                    && need.queue_worker_admitted
                    && pass.class_base.as_deref().is_some_and(|comparison| {
                        pass.base == comparison && conflict_context_matches(run, pass, comparison)
                    });
            }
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
                        stages: need.stages,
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

struct ConflictSettings<'a> {
    publisher: &'a Settings,
    declaration: &'a Settings,
    stages: &'a [state::Stage],
}

fn conflict_candidate<'a>(
    worktree: &Path,
    runs: &'a [RunFile],
    marker: &ConflictMarker,
    candidate: &str,
    base: &str,
    ConflictSettings {
        publisher,
        declaration: settings,
        stages,
    }: ConflictSettings<'_>,
    env: &Env,
) -> Result<ConflictValidation<'a>> {
    let declaration = proof::Declaration::of(&settings.validate);
    let queued_range =
        latest_conflict_attempts(runs, candidate).any(|run| {
            run.get("restack-conflict-base") == base
                && run.get("validate-mode") == "ci"
                && run.get("ci-fallback") == crate::validate::RANGE_WORKER
        }) && crate::validate::conflict_range_admitted(settings, worktree, candidate, base, env)?;
    let queue_pending = latest_conflict_attempts(runs, candidate).any(|run| {
        run.get("restack-conflict-base") == base && !run.get("queue-deferred").is_empty()
    });
    let queue_worker_admitted = latest_conflict_attempts(runs, candidate).any(|run| {
        run.get("restack-conflict-base") == base
            && run.get("ci-event") == "merge_group"
            && run.get("scoped") == "true"
            && run.get("ci-fallback") != crate::validate::RANGE_WORKER
            && admitted_conflict_attempt(stages, run).is_none()
    }) && crate::validate::conflict_queue_worker_admitted(
        settings, worktree, candidate, base, env,
    )?;
    let pr_pending = settings.validate.selection_cmd.is_none()
        && latest_conflict_attempts(runs, candidate)
            .any(|run| run.get("restack-conflict-base") == base && pending_pr_run(run));
    let mut queue_deferred = false;
    let mut pending_pr_admitted = false;
    if queue_pending || pr_pending {
        let judgement = crate::validate::publication_judgement(publisher, worktree, candidate)?;
        if judgement.gate(publisher, worktree, base)? == crate::validate::Gate::Conflict {
            return Ok(ConflictValidation::Unproved);
        }
        let admitted = |event| {
            crate::validate::conflict_deferral_admitted(
                &judgement.declaration,
                worktree,
                candidate,
                base,
                event,
                env,
            )
        };
        queue_deferred = queue_pending && admitted("merge_group")?;
        pending_pr_admitted = pr_pending && admitted("pull_request")?;
    }
    // Any exact attempt has priority, including a pass whose declaration
    // now owes a new run.
    let exact = ConflictNeed {
        base: Some(base),
        admission: ConflictAdmission::Exact(&declaration),
        queued_range,
        queue_deferred: Some(queue_deferred),
        pending_pr_admitted,
        queue_worker_admitted,
        stages,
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
        stages,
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
    let mut needs_exact = false;
    for stage in stages
        .iter()
        .filter(|stage| proof::starts_at_or_after(stage.start, start))
    {
        if [validated_tree, tree.as_str()]
            .into_iter()
            .any(|tree| proof::unpassed_at(tree, stage, &[]))
        {
            return Ok(ConflictValidation::Unproved);
        }
        if stage
            .proof
            .as_ref()
            .is_some_and(|proof| proof.caller == "restack" && proof.head != previous)
        {
            if stage.end.is_none() || stage.outcome != Some(state::StageOutcome::Pass) {
                return Ok(ConflictValidation::Unproved);
            }
            needs_exact = true;
        }
    }
    for other in runs {
        if other.get("start").parse::<u64>().is_ok_and(|at| at < start) {
            continue;
        }
        if !other.get("restack-conflict-base").is_empty() && other.get("head") != previous {
            let stage = other.stage()?;
            let other_tree = committed_conflict_tree(worktree, other.get("head"))?;
            let other_base = other.get("restack-conflict-base");
            if !pinned_conflict_passed(other, &stage, &other_tree, other_base)
                && !deferred_conflict_proved(worktree, other, &stage, other_base, &other_tree)?
            {
                return Ok(ConflictValidation::Unproved);
            }
            // A finished exact attempt supplies no worker pass for this clean
            // retry. Keep looking for any other attempt that failed.
            needs_exact = true;
        }
        let other_tree = other.get("tree");
        if [validated_tree, tree.as_str()].contains(&other_tree) {
            let stage = other.stage()?;
            if proof::unpassed_at(other_tree, &stage, &[]) {
                return Ok(ConflictValidation::Unproved);
            }
        }
    }
    if needs_exact
        || !proof::matches_clean_restack(
            worktree,
            &proof::RestackTrees {
                base,
                head: candidate,
                validated_head: previous,
                validated_tree,
            },
        )?
    {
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
        || !landing.ready(worktree, item, &current, doc)?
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
fn require_push_checks(
    cli: &Path,
    cwd: &Path,
    item: &str,
    git_dir: &Path,
    shared: Option<bool>,
) -> Result<()> {
    let mark = crate::marker::private_path(git_dir);
    let private = match fs::symlink_metadata(&mark) {
        Ok(info) => !info.is_file() || info.len() != 0 || fs::File::open(&mark).is_err(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    if !private && shared.is_none() {
        return Ok(());
    }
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
    let help = host::stdout_text(&help);
    let supports = |capability| help.lines().any(|line| line == capability);
    if private && !supports(super::private::CAPABILITY.trim()) {
        return Err(shared_unread(item, "worktree-private-check-unsupported"));
    }
    let capability = match shared {
        Some(true) => "Managed attempt capability: numbered-pr-v1.",
        Some(false) => "Managed attempt capability: shared-check-v1.",
        None => return Ok(()),
    };
    if !supports(capability) {
        return Err(shared_unread(item, "worktree-shared-check-unsupported"));
    }
    Ok(())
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
    (preserve, target): (bool, Option<&str>),
) -> Result<PushRun> {
    let wt = worktree.display().to_string();
    let mut argv = vec!["push", wt.as_str()];
    argv.extend(args.iter().map(String::as_str));
    let mut env = settings::worktree_env().to_vec();
    if preserve {
        env.push(("BOT_REMOTE_NAME", std::ffi::OsStr::new("origin")));
    }
    if let Some(target) = target {
        env.push(("WORKTREE_DEFAULT_BRANCH", std::ffi::OsStr::new(target)));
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
/// The folded commits are the ones no branch of origin holds but the item's
/// own and its recovery refs: those can already hold its unfinished commits.
/// The item's own header is the first folded one whose scope names the item
/// by the lane-own rule: the implementation round commits the item's change
/// under it and each later round refines it, while a bundled child's header
/// names one part. With no such header the item's change has no name here,
/// and the preparation refuses before it folds.
fn fold_message(worktree: &Path, item: &str) -> Result<Option<String>> {
    let unread = |cause: String| refuse("delivery-message", &[("item", item), ("cause", &cause)]);
    let branch = git(worktree, "branch", &["branch", "--show-current"]).map_err(unread)?;
    let own = format!("--exclude=origin/{branch}");
    let log = git(
        worktree,
        "log",
        &[
            "log",
            "--reverse",
            "--format=%H %s",
            "HEAD",
            "--not",
            &own,
            "--exclude=origin/recovery/*",
            "--remotes=origin",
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
fn prepare_once(settings: &Settings, worktree: &Path, item: &str, file: &Path) -> Result<PushRun> {
    let mut args = vec!["--prepare-base".to_owned()];
    if let Some(message) = fold_message(worktree, item)? {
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
    let push = push_once(
        &settings.worktree_cli,
        worktree,
        worktree,
        &args,
        (false, None),
    );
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

fn attempt_id(value: &Value) -> Option<&str> {
    value["id"]
        .as_str()
        .or_else(|| value["receipt"].as_str())
        .or_else(|| (value["state"] == "attempted").then_some("legacy"))
}

pub(super) fn newest_filed(doc: &Document) -> Option<&Value> {
    attempts(doc)
        .filter(|attempt| attempt["state"] == "filed")
        .max_by_key(|attempt| (attempt["at"].as_u64(), attempt_id(attempt)))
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

/// Pending CI belongs to one queue send. Recovery may report it only
/// after the ordinary receipt checks confirm that send at its endpoints.
fn confirmed_queue_validation(attempt: &Value, send: &SendIdentity) -> Option<Value> {
    let validation = attempt.get("queue_validation")?;
    (attempt["mode"] == "branch"
        && matches!(attempt["state"].as_str(), Some("attempted" | "confirmed"))
        && validation["required_ci"] == "pending"
        && validation["head"].as_str() == Some(send.head.as_str())
        && validation["run_dir"]
            .as_str()
            .is_some_and(|dir| !dir.is_empty()))
    .then(|| validation.clone())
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
}

#[derive(Deserialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
enum AttemptReceipt {
    Preparing { version: u32, publisher: u32 },
    Sending(SendIdentity),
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
    trusted_remote: Option<&str>,
) -> Result<Vec<String>> {
    let worktree = worktree.display().to_string();
    let command = if !send.before.is_empty() {
        "push-read-base"
    } else if trusted_remote.is_some() {
        "push-read-trusted"
    } else {
        "push-read"
    };
    let mut args: Vec<&str> = vec![command, &worktree, &send.reference];
    args.extend(trusted_remote);
    args.extend(send.repositories.iter().map(String::as_str));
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
            .any(|line| line.starts_with("worktree-push-target-mismatch: "))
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
        trusted_remote: Option<&str>,
    ) -> Result<()> {
        if self.repositories.is_empty() {
            return Err(unsettled("missing-repository"));
        }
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
        let oids = observed_refs(cli, cwd, worktree, self, trusted_remote)?;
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
            file: None,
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
        return Ok(AttemptReceipt::Sending(send));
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
        if attempt["state"] == "filed" {
            let file = SavedFile::of(attempt)?;
            if let Some(saved) = &file {
                let bytes = fs::read(&saved.path).map_err(|_| unsettled("file-unread"))?;
                if sha256(&bytes) != saved.sha256 {
                    return Err(unsettled("hash-mismatch"));
                }
            }
            if attempt["preserve"] == true && file.is_some() {
                result.hold("overseer-copy-required", path, &settings.roots.common);
            }
            result.file = file;
            return Ok(AttemptOutcome::Filed);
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
        let round = RoundSend::of(attempt).transpose()?;
        if let Some(round) = &round
            && (!round.matches(state::item_of(path).unwrap_or_default(), &send)
                || expected_ref.is_some_and(|reference| reference != send.reference))
        {
            return Err(unsettled("checkpoint-identity-mismatch"));
        }
        let lane_local = !base_attempt
            && round.is_none()
            && attempt.get("queue_validation").is_none()
            && confined
            && settings.roots.project == worktree
            && settings.reads.lane_origin.as_ref().is_some_and(|origin| {
                fs::canonicalize(origin).is_ok_and(|origin| origin == worktree)
            });
        let mut trusted_remote = None;
        if round.is_some() {
            trusted_remote = Some("origin");
        } else if !base_attempt && !lane_local {
            let item_ref = format!(
                "refs/heads/{}",
                state::item_of(path)
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            );
            if expected_ref.unwrap_or(&item_ref) != send.reference {
                return Err(unsettled("branch-ref-mismatch"));
            }
            trusted_remote = Some(if attempt["preserve"] == true {
                "origin"
            } else {
                "auto"
            });
        }
        match send.confirm_live(worktree, settings, lane_local, trusted_remote) {
            Ok(()) if base_attempt => Ok(AttemptOutcome::Held),
            Ok(()) => {
                confirmed_send = Some(send);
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

/// The `prefix` receipt line of `stdout`, as `base= before= commit= [at=]`.
fn receipt(stdout: &str, prefix: &str) -> Option<Receipt> {
    let line = stdout.lines().find_map(|l| l.strip_prefix(prefix))?;
    let fields = words(line);
    let get = |k: &str| fields.get(k).and_then(Value::as_str).map(str::to_owned);
    let full = |s: &str| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let r = Receipt {
        base: get("base").filter(|b| !b.is_empty())?,
        before: get("before").filter(|s| full(s))?,
        commit: get("commit").filter(|s| full(s))?,
        at: get("at"),
    };
    Some(r)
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

struct WorkerPublication {
    args: Vec<String>,
    queue_run: Option<String>,
    target: Option<String>,
}

fn final_pull_unread(cause: &str) -> Error {
    refuse("final-head-pr-unread", &[("cause", cause)])
}

fn final_target_unread(cause: &str) -> Error {
    refuse("final-publication-target-unread", &[("cause", cause)])
}

pub(crate) fn fetch_object(
    settings: &Settings,
    checkout: &Path,
    oid: &str,
) -> std::result::Result<(), String> {
    if !publication_oid(oid) {
        return Err("invalid publication commit".to_owned());
    }
    let args = ["cat-file", "-e", &format!("{oid}^{{commit}}")];
    if git(checkout, "publication-object", &args).is_err() {
        shared_git(
            settings,
            checkout,
            "publication-fetch",
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                "origin",
                oid,
            ],
        )?;
        git(checkout, "publication-object", &args)?;
    }
    Ok(())
}

fn publication_forge(settings: &Settings, common: &Path) -> Result<bool> {
    let installed = crate::repo::resolver(common);
    let resolver = if installed
        .try_exists()
        .map_err(|cause| final_target_unread(&cause.to_string()))?
    {
        installed
    } else {
        // Use the GitHub library the configured worktree transport loads.
        settings
            .worktree_cli
            .with_file_name("../../github/scripts/lib/gh-repo.sh")
    };
    match crate::repo::forge_origin(&resolver, common) {
        Ok(origin) => Ok(origin.starts_with("github.com/")),
        Err(crate::repo::Unread::Unresolved) => Ok(false),
        Err(cause) => Err(final_target_unread(&cause.to_string())),
    }
}

struct WorkerBase {
    tip: String,
    live: Option<crate::validate::LiveTarget>,
    pr: Option<u64>,
}

fn worker_base(
    settings: &Settings,
    judgement: &crate::validate::Judgement,
    (worktree, common): (&Path, &Path),
    number: Option<u64>,
    checked_pull: Option<Option<crate::validate::PublicationPull>>,
    unread_base: impl Fn(&str) -> Error,
    local_only: bool,
) -> Result<WorkerBase> {
    let hosted = !local_only
        && judgement.delivery != crate::settings::Delivery::PushBase
        && (settings.private_env || judgement.declares_gate())
        && publication_forge(settings, common)?;
    let pull = match checked_pull {
        Some(pull) => pull,
        None if hosted => crate::validate::publication_pull(
            settings,
            if number.is_some() { common } else { worktree },
            number,
        )
        .map_err(|cause| final_pull_unread(&cause))?,
        None => None,
    };
    let reference = || {
        crate::repo::publication_base(&settings.roots.project, common)
            .map_err(|cause| unread_base(&cause.to_string()))
    };
    if hosted {
        let branch = match &pull {
            Some(pull) => pull.base_ref_name.clone(),
            None => reference()?
                .strip_prefix("refs/remotes/origin/")
                .ok_or_else(|| unread_base("origin target missing"))?
                .to_owned(),
        };
        let live = crate::validate::live_target(settings, common, branch, number.is_some())?;
        fetch_object(settings, common, &live.tip).map_err(|cause| final_target_unread(&cause))?;
        return Ok(WorkerBase {
            tip: live.tip.clone(),
            live: Some(live),
            pr: pull.and_then(|pull| pull.number),
        });
    }
    let tip = git(
        worktree,
        "publication-base",
        &[
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", reference()?),
        ],
    )
    .map_err(|cause| unread_base(&cause))?;
    Ok(WorkerBase {
        tip,
        live: None,
        pr: None,
    })
}

enum PublicationPolicy {
    Queue(crate::validate::MergeGroupContext),
    Ordinary,
    Open,
}

fn publication_policy(
    gate: Gate,
    worktree: &Path,
    judgement: &crate::validate::Judgement,
    base: &WorkerBase,
    (item, record, stages): (&str, Option<&Document>, &[state::Stage]),
    ordinary_gate: bool,
    env: &Env,
) -> Result<PublicationPolicy> {
    let head = &judgement.commit;
    if gate == Gate::Conflict {
        return Err(declaration_conflict(item, head));
    }
    if gate == Gate::Held
        && let Some(target) = &base.live
        && let Some(context) = crate::validate::publication_context(
            &judgement.declaration,
            worktree,
            head,
            target,
            env,
        )?
    {
        return Ok(PublicationPolicy::Queue(context));
    }
    if (gate == Gate::Held && ordinary_gate) || queue_proof_history(worktree, head, record, stages)?
    {
        return Ok(PublicationPolicy::Ordinary);
    }
    Ok(PublicationPolicy::Open)
}

fn declaration_conflict(item: &str, head: &str) -> Error {
    refuse(
        "selector-worker-unproved",
        &[
            ("issue", item),
            ("cause", "declaration-conflict"),
            ("head", head),
        ],
    )
}

fn publication_tree(worktree: &Path, head: &str) -> Result<String> {
    git(
        worktree,
        "publication-tree",
        &["rev-parse", "--verify", &format!("{head}^{{tree}}")],
    )
    .map_err(|cause| final_pull_unread(&cause))
}

fn queue_proof_history(
    worktree: &Path,
    head: &str,
    record: Option<&Document>,
    stages: &[state::Stage],
) -> Result<bool> {
    if record.is_some_and(|doc| {
        attempts(doc).any(|attempt| {
            matches!(attempt["state"].as_str(), Some("attempted" | "confirmed"))
                && attempt["queue_validation"]["head"].as_str() == Some(head)
        })
    }) {
        return Ok(true);
    }
    let mut tree = None;
    for stage in stages {
        // Explicit restack runs have their own pinned conflict-proof path.
        // A guarded queue send records its publication evidence separately.
        if let Some((proof, _)) = proof::queue_deferral(stage)
            && proof.caller != "restack"
        {
            if tree.is_none() {
                tree = Some(publication_tree(worktree, head)?);
            }
            // A dev round may validate the staged tree before committing it.
            if tree.as_deref() == Some(&proof.tree) {
                return Ok(true);
            }
        }
        if stage.kind == state::StageKind::Validate
            && stage.round_id.is_some()
            && stage.end.is_some()
            && stage.outcome == Some(state::StageOutcome::Pass)
            && stage.proof.as_ref().is_some_and(|proof| {
                proof.caller == crate::validate::FINAL_PUBLICATION && proof.head == head
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn require_final_proof(
    item: &str,
    judgement: &crate::validate::Judgement,
    base: &WorkerBase,
    stages: &[state::Stage],
    context: &crate::validate::MergeGroupContext,
) -> Result<String> {
    if let Some(run) = context.final_pass(&judgement.declaration, stages, &judgement.commit) {
        return Ok(run);
    }
    let target = base
        .live
        .as_ref()
        .expect("queue admission binds a live target");
    let mut fields = vec![
        ("issue", item),
        ("cause", "missing-final-proof"),
        ("head", &judgement.commit),
        ("tree", &context.tree),
        ("base", &context.base),
        ("target", &target.branch),
        ("tip", &target.tip),
    ];
    let pr = base.pr.map(|pr| pr.to_string());
    if let Some(pr) = &pr {
        fields.push(("pr", pr));
    }
    Err(refuse("selector-worker-unproved", &fields))
}

fn queue_only_ineligible(item: &str) -> Error {
    refuse(
        "selector-worker-unproved",
        &[("issue", item), ("cause", "queue-only-ineligible")],
    )
}

/// A gated publication sends the exact head authorized by a local proof or
/// a live queue deferral. A local proof requires the current base in the
/// candidate. A queue deferral requires the same branch delta and a clean
/// merge onto the policy's fetched tip.
///
/// The proof is read from the item's controller-owned record, never from a
/// run directory the worker can write, by this publisher's executable, in
/// a checkout apart from the candidate's: run in the candidate worktree,
/// its private env file and programs would be the worker's.
#[allow(
    clippy::too_many_arguments,
    reason = "candidate authorization uses the same request, item and settings as the send"
)]
fn worker_candidate(
    path: &Path,
    settings: &Settings,
    judgement: &crate::validate::Judgement,
    item: &str,
    worktree: &Path,
    record: Option<&Document>,
    (args, queue_only): (&[String], bool),
    (number, intermediate, manual_conflict): (Option<u64>, bool, bool),
    env: &Env,
) -> Result<Option<WorkerPublication>> {
    let open_gate = || {
        if queue_only {
            Err(queue_only_ineligible(item))
        } else {
            Ok(None)
        }
    };
    if manual_conflict && !judgement.declares_gate() {
        return open_gate();
    }
    let unproved = |fields: &[(&str, &str)]| {
        refuse(
            "selector-worker-unproved",
            &[&[("issue", item)], fields].concat(),
        )
    };
    let unread = |cause: String| unproved(&[("cause", "unread"), ("read", &cause)]);
    let common = publication_common(worktree)
        .map_err(|cause| unread(format!("publication-base: {cause}")))?;
    let publisher_is_candidate = crate::validate::publisher_is(settings, worktree)?;
    let publisher_refusal = || {
        unproved(&[
            ("cause", "publisher-is-candidate"),
            ("publisher-root", &common.display().to_string()),
        ])
    };
    let target = worker_base(
        settings,
        judgement,
        (worktree, &common),
        number,
        None,
        |cause| unread(format!("publication-base: {cause}")),
        publisher_is_candidate && !manual_conflict,
    )?;
    let tip = target.tip.clone();
    let stages = record
        .map(|doc| validate::stages(path, doc))
        .transpose()?
        .unwrap_or_default();
    let gate = judgement.gate(settings, worktree, &tip)?;
    if publisher_is_candidate && !manual_conflict && gate != Gate::Open {
        return Err(publisher_refusal());
    }
    let policy = if gate == Gate::Conflict {
        PublicationPolicy::Ordinary
    } else {
        publication_policy(
            gate,
            &common,
            judgement,
            &target,
            (item, record, &stages),
            !manual_conflict,
            env,
        )?
    };
    let conflict_publication = || {
        target.live.as_ref().map(|live| WorkerPublication {
            args: args.to_vec(),
            queue_run: None,
            target: Some(live.branch.clone()),
        })
    };
    // The pinned conflict proof already judged the candidate outside the queue gate.
    if matches!(policy, PublicationPolicy::Open)
        || (manual_conflict && !matches!(policy, PublicationPolicy::Queue(_)))
    {
        return if manual_conflict && !queue_only {
            Ok(conflict_publication())
        } else {
            open_gate()
        };
    }
    if publisher_is_candidate {
        return Err(publisher_refusal());
    }
    if judgement.delivery == crate::settings::Delivery::PushBase {
        return open_gate();
    }
    let candidate = &judgement.commit;
    let publication = |flag: &str, base, queue_run, target| {
        let mut publication = vec![flag.to_owned(), candidate.clone(), base];
        if !manual_conflict {
            publication.extend(args.iter().filter(|arg| *arg != "--no-rebase").cloned());
        }
        Some(WorkerPublication {
            args: publication,
            queue_run,
            target,
        })
    };
    if let PublicationPolicy::Queue(context) = policy {
        let run = if intermediate {
            intermediate_queue_run(judgement, &target, &common, &stages, &context)?
        } else {
            Some(require_final_proof(
                item, judgement, &target, &stages, &context,
            )?)
        };
        if let Some(run) = run {
            let live = target
                .live
                .as_ref()
                .expect("queue admission binds a live target");
            return Ok(publication(
                "--publish-queue-candidate",
                tip,
                Some(run),
                Some(live.branch.clone()),
            ));
        }
        if manual_conflict && !queue_only {
            return Ok(conflict_publication());
        }
    }
    if queue_only {
        return Err(queue_only_ineligible(item));
    }
    let Some(doc) = record else {
        return Err(unproved(&[("cause", "unrecorded")]));
    };
    let base = git(
        worktree,
        "publication-merge-base",
        &["merge-base", candidate, &tip],
    )
    .map_err(|cause| unread(format!("publication-merge-base: {cause}")))?;
    if base != tip {
        return Err(unproved(&[
            ("cause", "base-behind"),
            ("head", candidate),
            ("base", &tip),
        ]));
    }
    if gate == Gate::Conflict {
        return Err(declaration_conflict(item, candidate));
    }
    require_ordinary_proof(
        item,
        &judgement.declaration,
        worktree,
        &stages,
        send_proof_need(item, worktree, Some(doc))?,
        (candidate, &publication_tree(worktree, candidate)?, &base),
    )?;
    Ok(publication(
        "--publish-candidate",
        base,
        None,
        target.live.map(|live| live.branch),
    ))
}

fn send_proof_need(item: &str, worktree: &Path, record: Option<&Document>) -> Result<proof::Need> {
    Ok(match record {
        Some(doc) if RestackLanding::read(doc, item, worktree)?.is_some() => proof::Need::Restack,
        _ => proof::Need::Submit,
    })
}

fn intermediate_queue_run(
    judgement: &crate::validate::Judgement,
    target: &WorkerBase,
    worktree: &Path,
    stages: &[state::Stage],
    context: &crate::validate::MergeGroupContext,
) -> Result<Option<String>> {
    if let Some(run) = context.final_pass(&judgement.declaration, stages, &judgement.commit) {
        return Ok(Some(run));
    }
    crate::proof::queue_deferral_run(
        stages,
        worktree,
        &judgement.commit,
        &context.tree,
        &context.base,
        &target.tip,
    )
}

fn require_ordinary_head(
    item: &str,
    judgement: &crate::validate::Judgement,
    worktree: &Path,
    target: &WorkerBase,
    stages: &[state::Stage],
    need: proof::Need,
) -> Result<()> {
    let head = &judgement.commit;
    let tree = publication_tree(worktree, head)?;
    let comparison = git(
        worktree,
        "publication-merge-base",
        &["merge-base", head, &target.tip],
    )
    .map_err(|cause| final_pull_unread(&cause))?;
    require_ordinary_proof(
        item,
        &judgement.declaration,
        worktree,
        stages,
        need,
        (head, &tree, &comparison),
    )
}

fn require_ordinary_proof(
    item: &str,
    declaration: &Settings,
    worktree: &Path,
    stages: &[state::Stage],
    need: proof::Need,
    (candidate, tree, base): (&str, &str, &str),
) -> Result<()> {
    // The round an overseer let close `pass-excused` proves its tree under
    // that exception, as the submit read names it.
    let exception = stages
        .iter()
        .rev()
        .find(|stage| {
            stage.kind != state::StageKind::Validate
                && stage.outcome == Some(state::StageOutcome::PassExcused)
        })
        .and_then(|stage| stage.exception.clone());
    let read = crate::proof::run_at(
        declaration,
        item,
        &proof::ReadProof {
            need,
            tree: tree.to_owned(),
            head: Some(candidate.to_owned()),
            base: Some(base.to_owned()),
            round: None,
            exception,
        },
        worktree,
    )?;
    if !read.authorizes_publication() {
        let verdict = serde_json::to_value(read.proof)?;
        return Err(refuse(
            "selector-worker-unproved",
            &[
                ("issue", item),
                ("cause", "unproved"),
                ("need", need.word()),
                ("proof", verdict.as_str().unwrap_or_default()),
                ("head", candidate),
                ("tree", tree),
                ("base", base),
            ],
        ));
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
    let run = |env: &Env, pinned: Option<&str>| {
        run_resolved(
            path,
            r,
            settings,
            flags,
            env,
            locking,
            confined,
            (worktree.clone(), git_dir.clone()),
            pinned,
        )
    };
    if r.publishes() {
        not_read_only(state::item_of(path).unwrap_or_default(), &git_dir)?;
    }
    let reply = if r.publishes() || matches!(r, RecordPush::Retry { .. }) {
        record::locked(&lock, Locking::FLOCK, || {
            let mut reply = run(env, None)?;
            // A pinned queue transport can observe another advance before
            // it records a send. Refresh its policy and proof once under
            // the same lock, with a separate attempt. An uncertain send
            // always goes through the ordinary receipt retry.
            if let Some(candidate) = reply.queue_retry_head.as_deref()
                && reply.attempt.as_ref().is_some_and(|attempt| {
                    attempt.outcome == AttemptOutcome::NotLanded && attempt.commit.is_none()
                })
                && reply.push.as_ref().is_some_and(|push| {
                    push.stderr
                        .lines()
                        .any(|line| line.starts_with("worktree-push-queue-candidate-base-moved: "))
                })
            {
                let mut retried = run(&Env::system()?, Some(candidate))?;
                reply.reconciled.append(&mut retried.reconciled);
                retried.reconciled = reply.reconciled;
                return Ok(retried);
            }
            Ok(reply)
        })
    } else {
        run(env, None)
    }?;
    // Retirement consumes the structured attempt and its captured diagnostic.
    if !matches!(r, RecordPush::Branch { preserve: true, .. })
        && let Some(push) = reply
            .push
            .as_ref()
            .filter(|push| push.status == PushStatus::Failed)
    {
        let mut stderr = std::io::stderr().lock();
        let diagnostic = push
            .stderr
            .lines()
            .find(|line| line.starts_with("orch-runtime: "));
        if let Some(line) = diagnostic {
            let _ = writeln!(stderr, "{line}");
        } else {
            let _ = writeln!(
                stderr,
                "orch-runtime: push-transport-refused cause=worktree-exit exit={}",
                reply.exit
            );
        }
    }
    Ok(reply)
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
    pinned: Option<&str>,
) -> Result<Pushed> {
    let item = state::item_of(path).unwrap_or_default().to_owned();
    if !valid_item(&item) {
        return Err(refuse("invalid-issue", &[("issue", &item)]));
    }
    let preserve = matches!(r, RecordPush::Branch { preserve: true, .. });
    let queue_only = matches!(
        r,
        RecordPush::Branch {
            queue_only: true,
            ..
        }
    );
    if queue_only && preserve {
        return Err(queue_only_ineligible(&item));
    }
    let pr_number = match r {
        RecordPush::Branch { pr_number, .. } => *pr_number,
        _ => None,
    };
    let worktree_roots = agent_runtime::settings::roots(&worktree)?;
    if pr_number.is_some() && worktree_roots.common != settings.roots.common {
        return Err(refuse(
            "push-pr-binding",
            &[
                ("cause", "worktree-unowned"),
                ("worktree", &worktree.display().to_string()),
            ],
        ));
    }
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
        live_round: None,
        attempt: None,
        reconciled: Vec::new(),
        push: None,
        stage: None,
        prepared: None,
        validation: None,
        delivery: None,
        hold_evidence_unread: None,
        queue_retry_head: None,
    };
    let record = state::load(path)?.map(|s| s.doc);
    if let RecordPush::CheckFinalHead {
        head: candidate,
        pr_number,
        ..
    } = r
    {
        if !full_base_oid(candidate) {
            return Err(refuse("invalid-final-head", &[("head", candidate)]));
        }
        let pull = if let Some(number) = pr_number {
            if worktree_roots.common != settings.roots.common {
                return Err(final_pull_unread("worktree-unowned"));
            }
            let pull = crate::validate::publication_pull(
                settings,
                &settings.roots.project,
                Some(number.get()),
            )
            .map_err(|cause| final_pull_unread(&cause))?
            .ok_or_else(|| final_pull_unread("pull-request-not-open"))?;
            let observed = pull.head_ref_oid.as_deref().unwrap_or_default();
            if observed != candidate {
                return Err(refuse(
                    "final-head-moved",
                    &[("expected", candidate), ("head", observed)],
                ));
            }
            fetch_object(settings, &settings.roots.common, candidate).map_err(|cause| {
                refuse(
                    "final-head-object-unread",
                    &[("commit", candidate), ("cause", &cause)],
                )
            })?;
            Some(pull)
        } else {
            let current = head(&worktree)?;
            if current != *candidate {
                return Err(refuse(
                    "final-head-moved",
                    &[("expected", candidate), ("head", &current)],
                ));
            }
            None
        };
        let judgement = crate::validate::publication_judgement(settings, &worktree, candidate)?;
        let stages = record
            .as_ref()
            .map(|doc| validate::stages(path, doc))
            .transpose()?
            .unwrap_or_default();
        let base = worker_base(
            settings,
            &judgement,
            (&worktree, &worktree_roots.common),
            pr_number.map(NonZeroU64::get),
            pr_number.map(|_| pull),
            final_target_unread,
            false,
        )?;
        reply.validation = Some(
            match publication_policy(
                judgement.gate(settings, &worktree_roots.common, &base.tip)?,
                &worktree_roots.common,
                &judgement,
                &base,
                (&item, record.as_ref(), &stages),
                false,
                env,
            )? {
                PublicationPolicy::Queue(context) => json!({
                    "status": "passed", "run_dir": require_final_proof(&item, &judgement, &base, &stages, &context)?
                }),
                PublicationPolicy::Ordinary => {
                    require_ordinary_head(
                        &item,
                        &judgement,
                        &worktree,
                        &base,
                        &stages,
                        proof::Need::Submit,
                    )?;
                    json!({"status": "not-required"})
                }
                PublicationPolicy::Open => json!({"status": "not-required"}),
            },
        );
        reply.head = Some(candidate.clone());
        return Ok(reply);
    }
    if let Some(doc) = &record {
        bind(doc, &item, &worktree)?;
    }
    // A caller without an item record keeps its attempt in the Git directory.
    let standalone_path = state::item_path(&git_dir.join("kendex-push-recovery"), &item);
    if let RecordPush::CheckShared { send, .. } = r {
        let standalone;
        let attempt = if let Some(attempt) = record.as_ref().and_then(active_attempt) {
            Some(attempt)
        } else {
            standalone = state::load(&standalone_path)?;
            standalone
                .as_ref()
                .and_then(|snapshot| active_attempt(&snapshot.doc))
        };
        let pull = attempt
            .and_then(|attempt| attempt.get("branch_pull"))
            .map(|value| serde_json::from_value::<BranchPull>(value.clone()))
            .transpose()?;
        if send.numbered_pr != pull.is_some() {
            return Err(refuse("push-pr-binding", &[("cause", "attempt-mismatch")]));
        }
        let preserve = attempt.is_some_and(|attempt| attempt["preserve"] == true);
        // Retirement's mailbox may already be closed. Its branch still
        // needs the same destination check before transport.
        if !preserve {
            check_shared(settings, &worktree, &item, send, env)?;
        }
        let numbered_allows_unproved = pull
            .as_ref()
            .map(|pull| check_branch_pull(settings, &worktree, send, pull))
            .transpose()?;
        let number = pull.as_ref().map(|pull| pull.number.get());
        if matches!(send.transport, PublicationTransport::Branch)
            && let Some(attempt) = attempt.filter(|a| a.get("round").is_none())
            && (number.is_some()
                || ((attempt["final_target"].is_string() || branch_recovery(attempt))
                    && publication_forge(settings, &worktree_roots.common)?))
        {
            let target = attempt["final_target"].as_str();
            let pull = if number.is_none() || target.is_some() {
                crate::validate::publication_pull(
                    settings,
                    if number.is_some() {
                        &settings.roots.common
                    } else {
                        &worktree
                    },
                    number,
                )
                .map_err(|cause| final_pull_unread(&cause))?
            } else {
                None
            };
            if let (Some(target), Some(pull)) = (target, &pull)
                && pull.base_ref_name != target
            {
                return Err(refuse(
                    "final-publication-target-moved",
                    &[("target", target)],
                ));
            }
            let pr = pull
                .as_ref()
                .map(|pull| {
                    pull.number
                        .ok_or_else(|| final_pull_unread("pull-request-number-missing"))
                })
                .transpose()?;
            // A confirmed unarmed PR relies on the proof judged before transport.
            if let Some(pr) = number.or(pr)
                && !match numbered_allows_unproved {
                    Some(allows) => allows,
                    None => crate::validate::publication_pull_unarmed(
                        settings,
                        &worktree_roots.common,
                        pr,
                    )
                    .map_err(|cause| final_pull_unread(&cause))?,
                }
            {
                let refused = || {
                    refuse(
                        "selector-worker-unproved",
                        &[
                            ("cause", "pr-armed-or-queued"),
                            ("pr", &pr.to_string()),
                            ("head", &send.head),
                        ],
                    )
                };
                if attempt["intermediate"] == true || attempt.get("queue_validation").is_none() {
                    return Err(refused());
                }
                let judgement =
                    crate::validate::publication_judgement(settings, &worktree, &send.head)?;
                let stages = record
                    .as_ref()
                    .map(|doc| validate::stages(path, doc))
                    .transpose()?
                    .unwrap_or_default();
                let base = worker_base(
                    settings,
                    &judgement,
                    (&worktree, &worktree_roots.common),
                    number,
                    Some(pull),
                    final_target_unread,
                    false,
                )?;
                let PublicationPolicy::Queue(context) = publication_policy(
                    judgement.gate(settings, &worktree_roots.common, &base.tip)?,
                    &worktree_roots.common,
                    &judgement,
                    &base,
                    (&item, record.as_ref(), &stages),
                    false,
                    env,
                )?
                else {
                    return Err(refused());
                };
                require_final_proof(&item, &judgement, &base, &stages, &context)
                    .map_err(|_| refused())?;
            }
        }
        reply.head = Some(send.head.clone());
        return Ok(reply);
    }
    let requested = match r {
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
        RecordPush::Branch { args, .. } | RecordPush::Checkpoint { args, .. }
            if args.iter().any(|arg| arg == "--publish-queue-candidate") =>
        {
            return Err(queue_only_ineligible(&item));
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
            (Some(base), Some(head)) if full_base_oid(base) && full_base_oid(head) => {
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
            && let Some(send) = &confirmed_send
        {
            reply.validation = confirmed_queue_validation(attempt, send);
        }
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
            AttemptOutcome::Filed => {
                if result.cause.is_some() {
                    reply.exit = 1;
                } else if attempt["preserve"] == true {
                    reply.head.clone_from(&result.commit);
                }
                None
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
                reply.hold_evidence_unread =
                    record_hold_evidence(&mut updated, &settings.roots.project, &worktree, &send);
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
    let checkpoint = if let Some(round) = requested {
        Some(round_request(
            path,
            record.as_ref(),
            settings,
            &worktree,
            &item,
            round,
        )?)
    } else {
        // Preservation leaves the stopped round's commit identities intact.
        if let Some(doc) = &record
            && !preserve
            && let Some(round) = live_round(path, doc, &item, &worktree)?
        {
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
        None
    };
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
        let publisher = if pr_number.is_some() {
            &settings.roots.common
        } else {
            &settings.roots.project
        };
        let base = publication_base(publisher, &worktree)
            .map_err(|cause| refuse("preserve-base-unread", &[("cause", &cause)]))?;
        if base == format!("refs/remotes/origin/{branch}") {
            return Err(refuse("preserve-branch-base", &[("branch", &branch)]));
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
            if *candidate != head(&worktree)? || !full_base_oid(base) {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            }
            let runs = files::runs(&worktree)?;
            let stages = record
                .as_ref()
                .map(|doc| validate::stages(path, doc))
                .transpose()?
                .unwrap_or_default();
            let judged = crate::validate::candidate_settings(settings, &worktree, candidate)?;
            let validation = match conflict_candidate(
                &worktree,
                &runs,
                &marker,
                candidate,
                base,
                ConflictSettings {
                    publisher: settings,
                    declaration: &judged,
                    stages: &stages,
                },
                env,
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
        && (!full_base_oid(base) || !full_base_oid(head))
    {
        return Err(refuse("delivery-phase", &[("mode", "publish")]));
    }
    let candidate = match r {
        RecordPush::Publish { head: prepared, .. } => prepared.clone(),
        _ => head(&worktree)?,
    };
    if let Some(pinned) = pinned
        && pinned != candidate
    {
        return Err(refuse(
            "selector-worker-unproved",
            &[
                ("issue", &item),
                ("cause", "queue-candidate-moved"),
                ("head", &candidate),
                ("candidate", pinned),
            ],
        ));
    }
    let judgement = crate::validate::publication_judgement(settings, &worktree, &candidate)?;
    let intermediate = matches!(
        r,
        RecordPush::Branch {
            intermediate: true,
            ..
        }
    );
    let map = map_file(&worktree)?;
    let pending = map.with_file_name(PENDING);
    let marker = match r {
        RecordPush::Branch { .. } | RecordPush::Checkpoint { round: None, .. } => {
            conflict_marker(&worktree, &item)?
        }
        _ => None,
    };
    let conflict = match r {
        RecordPush::Branch { args, .. } if let Some(marker) = &marker => {
            if queue_only {
                return Err(queue_only_ineligible(&item));
            }
            let [flag, candidate, base] = args.as_slice() else {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            };
            if flag != "--publish-candidate"
                || *candidate != judgement.commit
                || !full_base_oid(base)
                || preserve
            {
                return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
            }
            let runs = files::runs(&worktree)?;
            let stages = record
                .as_ref()
                .map(|doc| validate::stages(path, doc))
                .transpose()?
                .unwrap_or_default();
            let ConflictValidation::Passed(run) = conflict_candidate(
                &worktree,
                &runs,
                marker,
                candidate,
                base,
                ConflictSettings {
                    publisher: settings,
                    declaration: &judgement.declaration,
                    stages: &stages,
                },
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
        RecordPush::Checkpoint { round: None, .. } if marker.is_some() => {
            return Err(refuse("restack-conflict-validation", &[("issue", &item)]));
        }
        _ => None,
    };
    let worker = match r {
        RecordPush::Branch {
            args,
            preserve: false,
            ..
        } => worker_candidate(
            path,
            settings,
            &judgement,
            &item,
            &worktree,
            record.as_ref(),
            (args, queue_only),
            (
                pr_number.map(NonZeroU64::get),
                intermediate,
                marker.is_some(),
            ),
            env,
        )?,
        _ => None,
    };
    if pinned.is_some() && worker.is_none() {
        return Err(refuse(
            "selector-worker-unproved",
            &[("issue", &item), ("cause", "queue-candidate-gate-moved")],
        ));
    }
    if worker
        .as_ref()
        .is_some_and(|worker| worker.queue_run.is_some())
    {
        reply.queue_retry_head = Some(candidate.clone());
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
    let base_delivery = judgement.delivery == crate::settings::Delivery::PushBase;
    match r {
        RecordPush::Branch { .. } if base_delivery && !preserve => {
            return Err(refuse("delivery-phase", &[("phase", "missing")]));
        }
        RecordPush::Prepare { .. } | RecordPush::Publish { .. } if !base_delivery => {
            return Err(refuse("delivery-phase", &[("delivery", "pr")]));
        }
        _ => {}
    }
    let common = &settings.roots.common;
    let cli = &settings.worktree_cli;
    if let RecordPush::Prepare { .. } = r {
        require_push_checks(cli, &worktree, &item, &git_dir, None)?;
        let push = prepare_once(
            settings,
            &worktree,
            &item,
            &map.with_file_name(FOLD_MESSAGE),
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
                reply.prepared = Some(receipt(&stdout, "prepared-base: ").ok_or_else(|| {
                    refuse(
                        "delivery-prepare",
                        &[("worktree", &worktree.display().to_string())],
                    )
                })?);
            }
        }
        return Ok(reply);
    }
    let mut args = match (r, &checkpoint) {
        (_, Some(round)) => round.args(&item),
        (RecordPush::Branch { .. }, None) if preserve => vec!["--preserve-head".to_owned()],
        (RecordPush::Branch { args, .. } | RecordPush::Checkpoint { args, .. }, None) => worker
            .as_ref()
            .map_or_else(|| args.clone(), |worker| worker.args.clone()),
        (
            RecordPush::Publish {
                base,
                head: prepared,
                ..
            },
            None,
        ) => {
            let at = head(&worktree)?;
            if at != *prepared {
                return Err(refuse(
                    "delivery-validate",
                    &[("commit", prepared), ("head", &at)],
                ));
            }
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
            if !chain_proves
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
            let after = head(&worktree)?;
            if after != *prepared {
                return Err(refuse(
                    "delivery-validate",
                    &[("commit", prepared), ("head", &after)],
                ));
            }
            vec!["--to-base".to_owned(), base.clone()]
        }
        _ => unreachable!("the read-only modes answered above"),
    };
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
        "id": name, "state": "attempted", "receipt": name, "at": env.now_secs,
        "mode": checkpoint.as_ref().map_or(r.word(), RoundSend::mode),
        "preserve": preserve,
    });
    if let Some(run_dir) = worker
        .as_ref()
        .and_then(|worker| worker.queue_run.as_deref())
    {
        attempt["queue_validation"] = json!({
            "required_ci": "pending",
            "head": judgement.commit,
            "run_dir": run_dir,
        });
    }
    if let Some(round) = &checkpoint {
        attempt["round"] = round.record()?;
    }
    if intermediate {
        attempt["intermediate"] = json!(true);
    }
    let target = worker.as_ref().and_then(|worker| worker.target.as_deref());
    if let Some(target) = target {
        attempt["final_target"] = json!(target);
    }
    if let Some(number) = pr_number {
        attempt["branch_pull"] = serde_json::to_value(BranchPull {
            number,
            worktree: worktree.clone(),
        })?;
        args.push("--numbered-pr".into());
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
    let recovery = branch_recovery(&attempt);
    let cwd = if recovery || pr_number.is_some() || target.is_some() {
        common
    } else {
        &worktree
    };
    // A retiring lane can save its branch after its watch has stopped
    // reading that mailbox. Preservation does not deliver the change.
    let shared_check = (|| {
        let required = pr_number.is_some()
            || target.is_some()
            || (recovery && publication_forge(settings, common)?);
        if preserve && !required {
            return Ok(false);
        }
        seed_shared_check(
            &attempt_path,
            path,
            settings,
            flags,
            &worktree,
            &item,
            required,
        )
    })();
    let mut filed = None;
    let mut push = match shared_check.and_then(|seeded| {
        let pushed = require_push_checks(
            cli,
            cwd,
            &item,
            &git_dir,
            seeded.then_some(pr_number.is_some()),
        )
        .and_then(|()| push_once(cli, cwd, &worktree, &args, (preserve, target)));
        if seeded && pushed.is_err() {
            fs::remove_file(&attempt_path)
                .map_err(|e| agent_runtime::Error::io("push-attempt-remove", &attempt_path, e))?;
        }
        let pushed = pushed?;
        // A save the mark stopped goes into a file. For any other push the
        // stop is the answer.
        let private = |line: &str| line.starts_with("worktree-push-private: ");
        if (preserve || checkpoint.is_some()) && pushed.stderr.lines().any(private) {
            let base = publication_base(&settings.roots.project, &worktree)
                .map_err(|cause| refuse("private-save", &[("cause", &cause)]))?;
            filed = Some(SavedFile::write(&worktree, &name, &current, &base)?);
        }
        Ok(pushed)
    }) {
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
                attempt["head"] = json!(send.head);
                attempt["send"] = serde_json::to_value(send)?;
                if (push.status == PushStatus::Failed && !definitive_rejection(&push, send))
                    || checkpoint
                        .as_ref()
                        .is_some_and(|round| !round.matches(&item, send))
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
            if let Some(delivery) = receipt(&push.stdout, "pushed-base: ")
                .filter(|d| d.at.is_some() && d.before == *base && d.commit == *head)
            {
                reply.delivery = Some(delivery);
            } else {
                push.status = PushStatus::Unknown;
            }
        }
        if push.status == PushStatus::Confirmed && attempt.get("queue_validation").is_some() {
            reply.validation = send.and_then(|send| confirmed_queue_validation(&attempt, send));
            if reply.validation.is_none() {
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
        // A preserved head must outlive the checkout, which its file does not.
        let owed = preserve && matches!(filed, Some(Some(_)));
        if let Some(file) = filed.clone() {
            attempt["state"] = json!("filed");
            attempt["head"] = json!(current);
            attempt["file"] = json!(file);
            answer.outcome = AttemptOutcome::Filed;
            answer.commit = Some(current.clone());
            answer.file = file;
            reply.head = (preserve && !owed).then(|| current.clone());
        }
        if owed {
            answer.hold("overseer-copy-required", path, common);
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
            reply.hold_evidence_unread =
                record_hold_evidence(&mut attempt, &settings.roots.project, &worktree, send);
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
            PushStatus::Failed if filed.is_some() && !owed => 0,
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

    /// The lease a save sends is the head the save ref's newest send left
    /// there, the same send the merged close-out releases.
    #[test]
    fn a_save_leases_on_the_newest_send_of_its_own_round() {
        const OLD: &str = "1111111111111111111111111111111111111111";
        const NEW: &str = "2222222222222222222222222222222222222222";
        const OTHER: &str = "3333333333333333333333333333333333333333";
        let save = |id: &str, round: &str, head: &str, at: Value, state: &str| {
            json!({
                "id": id, "mode": SAVE, "state": state, "at": at,
                "round": {"id": round, "head": head, "lease": ""},
                "send": {"version": ATTEMPT_VERSION, "publisher": 1, "head": head,
                         "ref": format!("refs/heads/recovery/ken-1-save-{round}"),
                         "repositories": [], "observations": [], "lease": "", "before": ""},
            })
        };
        let old = save("a", "1-1", OLD, json!(10), "confirmed");
        let new = save("b", "1-1", NEW, json!(20), "confirmed");
        let mut unreadable = save("c", "1-1", OTHER, json!(30), "confirmed");
        unreadable["round"] = json!({"id": "1-1"});
        // (attempts, lease)
        for (rows, lease) in [
            (vec![], ""),
            (vec![old.clone(), new.clone()], NEW),
            (vec![new.clone(), old.clone()], NEW),
            (
                vec![old.clone(), save("c", "0-0", OTHER, json!(30), "confirmed")],
                OLD,
            ),
            (
                vec![old.clone(), save("c", "1-1", OTHER, json!(30), "failed")],
                OLD,
            ),
            (
                vec![
                    old.clone(),
                    save("c", "1-1", OTHER, json!(30), "not-landed"),
                ],
                OLD,
            ),
            (vec![old.clone(), unreadable], OLD),
            (
                vec![old.clone(), save("c", "1-1", OTHER, json!(30), "attempted")],
                OTHER,
            ),
            (
                vec![new.clone(), save("c", "1-1", OLD, Value::Null, "confirmed")],
                "",
            ),
        ] {
            let mut doc = Document::new();
            let mut history = serde_json::Map::new();
            for row in &rows {
                history.insert(row["id"].as_str().unwrap().to_owned(), row.clone());
            }
            doc.insert("push_attempt_history".to_owned(), Value::Object(history));
            assert_eq!(save_lease(Path::new(""), &doc, "1-1"), lease, "{rows:?}");
        }
    }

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

        let tree = git(&worktree, "fixture-tree", &["rev-parse", "HEAD^{tree}"]).unwrap();
        fs::write(worker.join("paths"), "").unwrap();
        for (mode, fields, cmd, outcome) in [
            ("ci", "ci-event=pull_request\n", "", None),
            (
                "range",
                "scoped=true\nci-fallback=class-uncovered\n",
                "exit 1",
                Some(1),
            ),
        ] {
            fs::write(worker.join("start"), format!("head={head}\nstart=2\nvalidate-mode={mode}\nrestack-conflict-base={head}\nvalidate-base={head}\nclass-base={head}\ntree={tree}\n{fields}")).unwrap();
            fs::write(worker.join("cmd"), cmd).unwrap();
            if let Some(exit) = outcome {
                fs::write(worker.join("exit"), format!("guard-exit={exit} {ended}\n")).unwrap();
            } else {
                fs::remove_file(worker.join("exit")).unwrap();
            }
            assert_eq!(open().unwrap(), None, "{mode}");
        }
    }
}
