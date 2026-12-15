//! A delegation token binds a completion receipt to its round.
//! Validation belongs to the tree it proves, independent of delegation time.

use agent_runtime::record::{self, Locking};
use agent_runtime::settings as shared_settings;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use agent_runtime::clock;
use agent_runtime::host::{self, Place};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::proof;
use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::{
    self, Exception, ItemState, Record, Stage, StageKind, StageOutcome, ValidateMode,
};
use crate::validate::files::{self, RunFile};
use agent_runtime::clock::Clock;
use agent_runtime::journal::Env;

/// The word every refusal of `dev-return write|check` opens with under
/// `--text`.
pub const DEV_RETURN: &str = "dev-return";

#[derive(Debug, Subcommand)]
pub enum DevReturn {
    Write(Box<WriteReturn>),
    Check(CheckReturn),
    /// Read the accepted dev result when starting the standard tier after small.
    Resume(ResumeReturn),
}

#[derive(Debug, Args)]
pub struct ResumeReturn {
    #[arg(long)]
    pub worktree: PathBuf,
    #[arg(long)]
    pub issue: String,
}

/// The word every refusal of `round stamp|cut|recover` under `--text`, and
/// every text answer of `round recover`, opens with.
pub const ROUND: &str = "round";

#[derive(Debug, Subcommand)]
pub enum Round {
    Stamp(StampRound),
    Cut(StampRound),
    Recover(RecoverRound),
}

#[derive(Debug, Clone, Args)]
pub struct Identity {
    #[arg(long)]
    pub worktree: PathBuf,
    #[arg(long)]
    pub issue: String,
    #[arg(long)]
    pub round_id: String,
}

#[derive(Debug, Args)]
pub struct StampRound {
    #[command(flatten)]
    pub id: Identity,
    #[arg(long, num_args = 3, action = clap::ArgAction::Append, conflicts_with = "items_file", allow_hyphen_values = true)]
    pub item: Vec<String>,
    #[arg(long)]
    pub items_file: Option<PathBuf>,
    #[arg(long)]
    pub adds: Option<String>,
    #[arg(long)]
    pub cut: bool,
    #[arg(long)]
    pub source: Option<String>,
    #[arg(long)]
    pub finding_occurrences_file: Option<PathBuf>,
    /// Validate an approved existing HEAD from the original fix round's base.
    #[arg(long, num_args = 2, value_names = ["FIX_ROUND", "HEAD"], conflicts_with_all = ["adds", "cut"])]
    pub validation_only_from: Vec<String>,
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "A foreground record has validate-mode=full|range, head=40-hex, started-at=UTC, ended-at=UTC, exit=0..999 and selection=all|subset|battery|unreported. A reported selection also has lanes=NAME,...; an unreported selection has none. verdict=no-verdict records a run that reached no verdict.\nThe Apple gate reads ORCH_APPLE_WORKFLOW (.github/workflows/mac-run.yml) on the base branch. Declare the item's labels with --label or --no-labels. ios/macOS paths, Xcode projects, Apple Package.swift platforms or labels ios/macos require a validate-note line: mac run test: pass run=ID.\n--validate not-run ends a round whose item permits ending with no change: --no-change TEXT quotes the item's sentence that permits it, and the round names a summary, no run and no record, at the HEAD it was delegated at with a clean tree.\n--validate handed-over passes a group's committed work to the group after it, which validates: the round began with a group that is not the last, the commit moved past the round's base, the receipt is a fix or names its items, and it names no run. A fix receipt must come from an ordinary fix round.\n--exception-file cites, beside a FAILING run, the exception {by, id, excused} the round began with; the receipt keeps its FAILING line.\n--validate FAILING with one --failing NAME per failing check names each check whole, a comma included: a name is nonempty and unpadded. --validate 'FAILING: a,b' splits its text on commas."
)]
pub struct WriteReturn {
    #[command(flatten)]
    pub id: Identity,
    #[arg(long, value_parser = ["implement", "fix"])]
    pub kind: String,
    #[arg(long)]
    pub branch: String,
    #[arg(long)]
    pub commit: String,
    #[arg(long)]
    pub validate: String,
    #[arg(long, allow_hyphen_values = true)]
    pub failing: Vec<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub validate_note: Option<String>,
    #[arg(long, conflicts_with = "validate_record")]
    pub validate_run_dir: Option<PathBuf>,
    #[arg(long)]
    pub validate_record: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["summary_file", "recovered_text"], allow_hyphen_values = true)]
    pub summary: Option<String>,
    #[arg(long, conflicts_with = "recovered_text")]
    pub summary_file: Option<PathBuf>,
    #[arg(long)]
    pub recovered_text: Option<PathBuf>,
    #[arg(long)]
    pub qa_label: Vec<String>,
    #[arg(long, conflicts_with = "no_labels")]
    pub label: Vec<String>,
    #[arg(long)]
    pub no_labels: bool,
    #[arg(long)]
    pub screenshot: Vec<PathBuf>,
    #[arg(long)]
    pub near_ceiling_base: Option<String>,
    #[arg(long)]
    pub bundled: bool,
    #[arg(long)]
    pub no_summary: bool,
    #[arg(long, num_args = 3, action = clap::ArgAction::Append, allow_hyphen_values = true)]
    pub item: Vec<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub no_change: Option<String>,
    #[arg(long)]
    pub exception_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct CheckReturn {
    #[arg(long, conflicts_with_all = ["worktree", "issue", "expect_items_from_round"])]
    pub file: Option<PathBuf>,
    #[arg(long, required_unless_present = "file")]
    pub worktree: Option<PathBuf>,
    #[arg(long, required_unless_present = "file")]
    pub issue: Option<String>,
    #[arg(long, required_unless_present = "file")]
    pub round_id: Option<String>,
    #[arg(long)]
    pub expect_items: Option<String>,
    #[arg(long)]
    pub expect_items_from_round: bool,
    #[arg(long, default_value_t = 0)]
    pub wait: u64,
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..))]
    pub interval: u64,
}

#[derive(Debug, Args)]
pub struct RecoverRound {
    #[command(flatten)]
    pub id: Identity,
    #[arg(long, conflicts_with = "directive_unconfirmed")]
    pub transcript: Option<PathBuf>,
    #[arg(long)]
    pub directive_unconfirmed: bool,
}

pub struct Answer {
    pub value: Value,
    pub text: String,
    pub status: i32,
}

impl Answer {
    fn path(path: &Path) -> Self {
        Self {
            value: json!({"path": path}),
            text: path.display().to_string(),
            status: 0,
        }
    }
}

fn refuse(key: &'static str, cause: impl ToString) -> Error {
    Error::Artifact {
        key,
        cause: cause.to_string(),
    }
}

pub(super) fn token(value: &str) -> Result<()> {
    if value.is_empty()
        || value.contains("..")
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(refuse("invalid-id", value));
    }
    Ok(())
}

pub(super) fn sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn nonempty(value: &str) -> bool {
    !value.trim().is_empty()
}

fn text(path: &Path, key: &'static str) -> Result<String> {
    fs::read_to_string(path).map_err(|e| refuse(key, format!("{}: {e}", path.display())))
}

fn optional_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(refuse(
            "artifact-unreadable",
            format!("{}: {e}", path.display()),
        )),
    }
}

fn json_file(path: &Path, key: &'static str) -> Result<Value> {
    serde_json::from_str(&text(path, key)?)
        .map_err(|e| refuse(key, format!("{}: {e}", path.display())))
}

fn fields(s: &str) -> BTreeMap<&str, &str> {
    s.lines().filter_map(|l| l.split_once('=')).collect()
}

#[allow(
    clippy::disallowed_methods,
    reason = "bounded read-only git and shared catalog measurements before the artifact's write"
)]
fn call(
    worktree: &Path,
    program: &Path,
    operation: &'static str,
    args: &[&str],
    env: &[(&str, &OsStr)],
) -> Result<std::process::Output> {
    host::run_tagged_in(
        "artifact",
        "artifact-read",
        program,
        operation,
        args,
        Place {
            cwd: Some(worktree),
            env,
        },
        Duration::from_secs(120),
    )
    .map_err(|e| refuse("artifact-read", e))
}

/// Git answers in C-locale text under the user's own configuration, as the
/// worktree's other git reads do: the clean check honours the user's
/// excludes file, which validation's snapshot honours, and a checkout another
/// account owns reads only under the user's `safe.directory`. No read here
/// prints a form that configuration changes: object names, porcelain status
/// and `-z` path lists.
const GIT_ENV: [(&str, &str); 1] = [("LC_ALL", "C")];

fn git_call(
    worktree: &Path,
    operation: &'static str,
    args: &[&str],
) -> Result<std::process::Output> {
    let env: Vec<(&str, &OsStr)> = GIT_ENV
        .iter()
        .map(|(name, value)| (*name, OsStr::new(*value)))
        .collect();
    call(worktree, Path::new("git"), operation, args, &env)
}

pub(super) fn git(worktree: &Path, args: &[&str]) -> Result<String> {
    let out = git_call(worktree, "git", args)?;
    if !out.status.success() {
        return Err(refuse("git-failed", host::stderr_text(&out)));
    }
    Ok(host::stdout_text(&out).trim_end().to_owned())
}

fn ancestor(worktree: &Path, base: &str, head: &str) -> Result<bool> {
    let out = git_call(
        worktree,
        "ancestor",
        &["merge-base", "--is-ancestor", base, head],
    )?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(refuse("ancestry-unreadable", host::stderr_text(&out))),
    }
}

fn committed_tree(worktree: &Path, head: &str) -> Result<String> {
    if !sha(head) {
        return Err(refuse("run-headless", head));
    }
    git(
        worktree,
        &["rev-parse", "--verify", &format!("{head}^{{tree}}")],
    )
}

fn shared_script(root: &Path, name: &str) -> PathBuf {
    crate::watch::overseer::scripts_dir(root).join(name)
}

fn shared_measure(
    script_root: &Path,
    cwd: &Path,
    worktree: &Path,
    commit: Option<&str>,
) -> Result<String> {
    let lib = shared_script(
        script_root,
        "../../change-scope/scripts/lib/branch-growth.sh",
    );
    let resolver = shared_script(script_root, "resolve-base-branch");
    let repo = std::path::absolute(worktree)
        .map_err(|e| refuse("baseline-read", format!("{}: {e}", worktree.display())))?;
    let code = r#"
set -euo pipefail
. "$1"
[ "${BRANCH_GROWTH_CONTRACT:-0}" -ge 1 ] || exit 2
if [ "$#" -eq 4 ]; then
    branch_baseline_lines "$2" "$3" "$4" value
else
    branch_growth_base_ref "$2" "$3" value || {
        status=$?
        printf '%s\n' "${BRANCH_GROWTH_ERROR:-}" >&2
        exit "$status"
    }
fi
printf '%s\n' "$value"
"#;
    let operation = if commit.is_some() {
        "branch-baseline"
    } else {
        "base-ref"
    };
    let (lib, repo, resolver) = (
        lib.to_string_lossy(),
        repo.to_string_lossy(),
        resolver.to_string_lossy(),
    );
    let mut args = vec!["-c", code, "artifact", &lib, &repo, &resolver];
    args.extend(commit);
    let out = call(
        cwd,
        Path::new("/bin/bash"),
        operation,
        &args,
        &[("BASH_ENV", OsStr::new(""))],
    )?;
    if !out.status.success() {
        let mut cause = host::stderr_text(&out);
        if cause.is_empty() {
            cause = format!("{operation} for {repo}: {} ({lib})", out.status);
        }
        return Err(refuse("baseline-read", cause));
    }
    Ok(host::stdout_text(&out).trim().to_owned())
}

fn base_ref(settings: &Settings, worktree: &Path) -> Result<String> {
    shared_measure(&settings.roots.project, worktree, worktree, None)
}

fn round_path(id: &Identity) -> PathBuf {
    id.worktree
        .join(format!("tmp/dev-round-{}-{}.json", id.issue, id.round_id))
}

fn bare_path(id: &Identity) -> PathBuf {
    id.worktree
        .join(format!("tmp/dev-return-{}-{}.json", id.issue, id.round_id))
}

fn run_key(path: &Path) -> Result<&str> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| refuse("invalid-id", path.display()))?;
    let key = name.strip_prefix("dev-validate-").unwrap_or(name);
    token(key)?;
    Ok(key)
}

fn keyed_path(id: &Identity, run: &Path) -> Result<PathBuf> {
    Ok(id.worktree.join(format!(
        "tmp/dev-return-{}-{}-{}.json",
        id.issue,
        id.round_id,
        run_key(run)?
    )))
}

fn identity(id: &Identity) -> Result<()> {
    token(&id.issue)?;
    token(&id.round_id)?;
    let _ = fs::read_dir(&id.worktree).map_err(|e| refuse("not-directory", e))?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedNoChangeProof {
    pub issue: String,
    pub round_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_attempt: Option<String>,
    pub commit: String,
    pub branch: String,
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Box<HostedSandbox>>,
    pub clause: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedRoundRead {
    pub issue: String,
    pub round_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_attempt: Option<String>,
    pub commit: String,
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Box<HostedSandbox>>,
}

/// Filesystem observations distinguish a kept checkout from a new one at its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedSandbox {
    root: FileIdentity,
    git: FileIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIdentity {
    device: u64,
    inode: u64,
    created: SystemTime,
}

impl FileIdentity {
    fn read(path: &Path, directory_only: bool) -> Result<Self> {
        let unread = |cause: &dyn std::fmt::Display| {
            refuse(
                "hosted-no-change-sandbox-unread",
                format!("{}: {cause}", path.display()),
            )
        };
        let metadata = fs::symlink_metadata(path).map_err(|error| unread(&error))?;
        if !(metadata.is_dir() || !directory_only && metadata.is_file()) {
            return Err(unread(&"unexpected file type"));
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created: metadata.created().map_err(|error| unread(&error))?,
        })
    }
}

impl HostedSandbox {
    fn read(worktree: &Path) -> Result<Self> {
        Ok(Self {
            root: FileIdentity::read(worktree, true)?,
            git: FileIdentity::read(&worktree.join(".git"), false)?,
        })
    }
}

impl HostedNoChangeProof {
    pub(super) fn matches_delegation(&self, delegation: &HostedRoundRead) -> bool {
        self.issue == delegation.issue
            && self.round_id == delegation.round_id
            && self.launch_attempt == delegation.launch_attempt
            && self.commit == delegation.commit
            && self.start == delegation.start
    }
}

fn hosted_no_change_stage(path: &Path, doc: &record::Document, id: &Identity) -> Result<Stage> {
    identity(id)?;
    if doc.get("dev_round_id").and_then(Value::as_str) != Some(&id.round_id)
        || doc.get("worktree").and_then(Value::as_str).map(Path::new) != Some(&id.worktree)
    {
        return Err(refuse("hosted-no-change-round-mismatch", &id.round_id));
    }
    let state = ItemState::view(path, doc)?;
    let mut rows = state
        .stages
        .into_iter()
        .filter(|stage| stage.round_id.as_deref() == Some(&id.round_id));
    rows.next()
        .filter(|stage| {
            matches!(stage.kind, StageKind::Dev | StageKind::Implement)
                && stage.superseded != Some(true)
                && stage.group.is_none()
                && stage.run_dir.is_none()
                && stage.checkpoint_base.is_none()
                && stage.exception.is_none()
                && stage.authorization.is_none()
                && matches!(
                    (stage.end, stage.outcome),
                    (None, None) | (Some(_), Some(StageOutcome::NoChange))
                )
        })
        .filter(|_| rows.next().is_none())
        .ok_or_else(|| refuse("hosted-no-change-stage-mismatch", &id.round_id))
}

pub(super) fn hosted_open_round(
    path: &Path,
    doc: &record::Document,
    id: &Identity,
) -> Result<HostedRoundRead> {
    let stage = hosted_no_change_stage(path, doc, id)?;
    if stage.end.is_some()
        || stage.delegated_at.is_some()
        || stage.kind != StageKind::Dev
        || doc
            .get("dev_delegated_at")
            .and_then(Value::as_u64)
            .is_some_and(|time| time >= stage.start)
    {
        return Err(refuse(
            "hosted-no-change-delegation-already-started",
            &id.round_id,
        ));
    }
    let commit = no_change_checkout(&id.worktree, &id.issue, doc, None)?;
    Ok(HostedRoundRead {
        issue: id.issue.clone(),
        round_id: id.round_id.clone(),
        launch_attempt: record::field(path, doc, "dev_round_attempt")?,
        commit,
        start: stage.start,
        sandbox: Some(Box::new(HostedSandbox::read(&id.worktree)?)),
    })
}

pub(super) fn hosted_no_change_proof(
    path: &Path,
    doc: &record::Document,
    id: &Identity,
) -> Result<(HostedNoChangeProof, Option<u64>)> {
    let stage = hosted_no_change_stage(path, doc, id)?;
    let file = bare_path(id);
    let receipt: Value = serde_json::from_str(&text(&file, "hosted-no-change-receipt-unread")?)
        .map_err(|error| refuse("hosted-no-change-receipt-invalid", error))?;
    if !scalars(&receipt)
        || receipt["schema_version"] != 1
        || receipt["issue"] != id.issue
        || receipt["round_id"] != id.round_id
        || receipt["validate"] != "not-run"
        || !receipt["validate_time"].is_null()
        || receipt["bundled"] != false
        || !receipt["items"].as_array().is_some_and(Vec::is_empty)
        || !receipt["exception"].is_null()
        || !receipt["screenshots"].is_null()
    {
        return Err(refuse("hosted-no-change-receipt-invalid", file.display()));
    }
    let text = |field: &str| receipt[field].as_str().expect("checked receipt").to_owned();
    let commit = text("commit");
    let branch = git(&id.worktree, &["symbolic-ref", "--short", "HEAD"])?;
    if branch != text("branch") {
        return Err(refuse("hosted-no-change-branch-mismatch", branch));
    }
    no_change_checkout(&id.worktree, &id.issue, doc, Some(&commit))?;
    Ok((
        HostedNoChangeProof {
            issue: id.issue.clone(),
            round_id: id.round_id.clone(),
            launch_attempt: record::field(path, doc, "dev_round_attempt")?,
            commit,
            branch,
            start: stage.start,
            sandbox: Some(Box::new(HostedSandbox::read(&id.worktree)?)),
            clause: text("no_change"),
            summary: text("summary"),
        },
        stage.end,
    ))
}

fn relative(path: &str) -> bool {
    nonempty(path)
        && !path.starts_with(['/', '-'])
        && !path.bytes().any(|b| b.is_ascii_whitespace())
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

fn reach(value: &str) -> bool {
    let lower = value.to_lowercase();
    nonempty(value)
        && !lower.contains("prrt_")
        && ![
            "copilot thread",
            "the finding",
            "a name containing a quote",
            "an empty pi_coding_agent_dir",
        ]
        .contains(&lower.as_str())
}

fn unique_numbers(items: &Value, round: bool) -> bool {
    let Some(items) = items.as_array() else {
        return false;
    };
    let mut seen = BTreeSet::new();
    !items.is_empty()
        && items.iter().all(|i| {
            i["n"].as_u64().is_some_and(|n| seen.insert(n))
                && if round {
                    i["text"].as_str().is_some_and(nonempty)
                } else {
                    i["decision"]
                        .as_str()
                        .is_some_and(|s| ["Applied", "Skipped", "Blocked"].contains(&s))
                        && i["reasoning"].as_str().is_some_and(nonempty)
                }
        })
}

fn round_record(id: &Identity) -> Result<Value> {
    let path = round_path(id);
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        return Err(refuse("round-missing", path.display()));
    }
    let r = json_file(&path, "round-json")?;
    if r["round_id"] != id.round_id {
        return Err(refuse("round-mismatch", path.display()));
    }
    let adds = r["adds"].as_array();
    if r["schema_version"] != 2
        || r["issue"] != id.issue
        || !r["base_sha"].as_str().is_some_and(sha)
        || !unique_numbers(&r["items"], true)
        || !adds.is_some_and(|a| {
            a.iter().all(|p| p.as_str().is_some_and(relative))
                && a.iter()
                    .filter_map(Value::as_str)
                    .collect::<BTreeSet<_>>()
                    .len()
                    == a.len()
        })
        || !(r["cut"].is_null() || r["cut"].is_boolean())
        || !(r["validation_only"].is_null()
            || (r["validation_only"]["head"].as_str().is_some_and(sha)
                && r["validation_only"]["from_round"]
                    .as_str()
                    .is_some_and(|source| source != id.round_id && token(source).is_ok())))
    {
        return Err(refuse("round-schema", path.display()));
    }
    Ok(r)
}

#[allow(
    clippy::disallowed_methods,
    reason = "exclusive same-directory scratch and atomic artifact publication; immutable rounds use create-if-absent hard links"
)]
fn publish(path: &Path, value: &Value, immutable: bool) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| refuse("artifact-write", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| refuse("artifact-write", e))?;
    let mut lock = agent_runtime::record::lock(path)?;
    lock.with(|| Ok(publish_locked(path, value, immutable)))?
}

#[allow(
    clippy::disallowed_methods,
    reason = "publication holds the artifact lock and owns its exclusive scratch file"
)]
fn publish_locked(path: &Path, value: &Value, immutable: bool) -> Result<()> {
    static SCRATCH: AtomicU64 = AtomicU64::new(0);
    let scratch = path.with_extension(format!(
        "json.{}-{}.tmp",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&scratch)
        .map_err(|e| refuse("artifact-write", e))?;
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")
            .map_err(|e| refuse("artifact-write", e))?;
        file.sync_all().map_err(|e| refuse("artifact-write", e))?;
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse("record-symlink", path.display()));
        }
        if immutable {
            match fs::hard_link(&scratch, path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let mut old = json_file(path, "record-conflict")?;
                    let mut new = value.clone();
                    old.as_object_mut()
                        .ok_or_else(|| refuse("record-conflict", path.display()))?
                        .remove("delegated_at");
                    new.as_object_mut()
                        .expect("an artifact is an object")
                        .remove("delegated_at");
                    if old == new {
                        Ok(())
                    } else {
                        Err(refuse("record-conflict", path.display()))
                    }
                }
                Err(e) => Err(refuse("artifact-write", e)),
            }
        } else {
            if let Some(old) = optional_text(path)?
                && serde_json::from_str::<Value>(&old).is_ok_and(|v| {
                    v["validate"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("FAILING:"))
                })
            {
                return Err(refuse("receipt-exists", path.display()));
            }
            fs::rename(&scratch, path).map_err(|e| refuse("artifact-write", e))
        }
    })();
    let removed = fs::remove_file(&scratch);
    match removed {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) if result.is_ok() => return Err(refuse("artifact-cleanup", e)),
        Err(_) => {}
    }
    result
}

pub fn stamp(r: &StampRound, cut: bool, env: &Env) -> Result<Answer> {
    identity(&r.id)?;
    let items = match &r.items_file {
        Some(path) => json_file(path, "invalid-json")?,
        None => Value::Array(
            r.item
                .chunks_exact(3)
                .map(|i| {
                    let n = i[0].parse::<u64>().ok().filter(|n| n.to_string() == i[0]);
                    json!({"n": n, "text": i[1], "reach": i[2]})
                })
                .collect(),
        ),
    };
    if !unique_numbers(&items, true) {
        return Err(refuse(
            "invalid-items",
            "unique item numbers and nonempty text required",
        ));
    }
    if !items
        .as_array()
        .expect("validated array")
        .iter()
        .all(|i| i["reach"].as_str().is_some_and(reach))
    {
        return Err(refuse(
            "reach-refused",
            "each item needs a shipped producer, user action or fixture",
        ));
    }
    let items: Vec<Value> = items
        .as_array()
        .expect("validated array")
        .iter()
        .map(|i| json!({"n": i["n"], "text": i["text"], "reach": i["reach"]}))
        .collect();
    let adds: Vec<&str> = r
        .adds
        .as_deref()
        .unwrap_or_default()
        .split_ascii_whitespace()
        .collect();
    if (r.adds.is_some() && adds.is_empty())
        || !adds.iter().all(|a| relative(a))
        || adds.iter().collect::<BTreeSet<_>>().len() != adds.len()
    {
        return Err(refuse(
            "invalid-adds",
            r.adds.as_deref().unwrap_or_default(),
        ));
    }
    if let Some(source) = &r.source {
        token(source)?;
    }
    let head = git(&r.id.worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let mut record = json!({"schema_version": 2, "round_id": r.id.round_id, "issue": r.id.issue, "base_sha": head, "delegated_at": env.now_secs, "adds": adds, "cut": cut || r.cut, "source": r.source, "items": items});
    if let [from_round, approved_head] = r.validation_only_from.as_slice() {
        if cut {
            return Err(refuse("validation-only-source", "a cut edits the worktree"));
        }
        token(from_round)?;
        if from_round == &r.id.round_id {
            return Err(refuse("validation-only-source", from_round));
        }
        let prior = round_record(&Identity {
            worktree: r.id.worktree.clone(),
            issue: r.id.issue.clone(),
            round_id: from_round.clone(),
        })?;
        if !prior["validation_only"].is_null() || prior["items"] != record["items"] {
            return Err(refuse("validation-only-source", from_round));
        }
        if approved_head != &head
            || !git(
                &r.id.worktree,
                &["status", "--porcelain", "--untracked-files=all"],
            )?
            .is_empty()
        {
            return Err(refuse(
                "validation-only-head",
                format!(
                    "approved={approved_head} HEAD={head}; requires the approved commit and a clean worktree"
                ),
            ));
        }
        let base = prior["base_sha"].as_str().expect("round schema");
        if base == head || !ancestor(&r.id.worktree, base, &head)? {
            return Err(refuse(
                "validation-only-base",
                format!("round={from_round} base={base} HEAD={head}; requires a strict ancestor"),
            ));
        }
        record["base_sha"] = prior["base_sha"].clone();
        record["adds"] = prior["adds"].clone();
        record["validation_only"] = json!({"from_round": from_round, "head": head});
    }
    if let Some(path) = &r.finding_occurrences_file {
        let findings = json_file(path, "findings-input")?;
        if !["none", "unknown"].contains(&findings["prior"].as_str().unwrap_or_default())
            || !findings["classes"].is_array()
        {
            return Err(refuse("findings-input", path.display()));
        }
        record["finding_occurrences"] = findings;
    }
    let path = round_path(&r.id);
    publish(&path, &record, true)?;
    Ok(Answer::path(
        &fs::canonicalize(&path).map_err(|e| refuse("artifact-write", e))?,
    ))
}

#[derive(Default)]
struct Run {
    mode: String,
    head: String,
    tree: String,
    base: Option<String>,
    /// The start's `validate-base`: a run that compared from the round's base
    /// belongs to that round whatever a restack later did to the branch.
    compared_from: Option<String>,
    start: u64,
    verdict: String,
    lost_result: bool,
    time: Value,
    lanes: Option<String>,
    selection: String,
}

/// A run directory read as the validation entry's `--record` reads it: the
/// run file's mode, selection and verdict, refused with the reader's own
/// diagnostic where that record could not be read.
fn run_record(path: &Path) -> Result<Run> {
    let unreadable = |e: Error| {
        let cause = match e {
            Error::ValidateUnreadable { read, cause } => format!("{read} cause={cause}"),
            other => other.to_string(),
        };
        refuse(
            "run-record-unreadable",
            format!("path={} cause={cause}", path.display()),
        )
    };
    let file = RunFile::read(path).map_err(unreadable)?;
    file.record().map_err(unreadable)?;
    let (lanes, selection) = file.selection().map_err(unreadable)?;
    let field = |key: &str| Some(file.get(key)).filter(|s| !s.is_empty());
    // A concurrent stop can determine the stage's ending, but cannot make
    // a lost result eligible for a receipt claiming no verdict.
    let lost_result = file
        .sentinel
        .as_deref()
        .and_then(super::validate::sentinel_outcome)
        == Some(StageOutcome::Lost);
    let mut run = Run {
        mode: file.get("validate-mode").to_owned(),
        head: file.get("head").to_owned(),
        tree: file.get("tree").to_owned(),
        base: field("class-base").map(str::to_owned),
        compared_from: field("validate-base").map(str::to_owned),
        start: file.get("start").parse().unwrap_or_default(),
        verdict: if lost_result {
            "FAILING"
        } else {
            file.verdict().map_err(unreadable)?
        }
        .to_owned(),
        lost_result,
        lanes,
        selection,
        ..Run::default()
    };
    if let Some(t) = file.timing().map_err(unreadable)? {
        run.time =
            json!({"started_at": t.started_at, "ended_at": t.ended_at, "seconds": t.seconds});
        if !span_holds(&run.time) {
            return Err(refuse("timing-unreadable", path.display()));
        }
    }
    Ok(run)
}

fn valid_lanes(s: &str) -> bool {
    !s.is_empty()
        && s.split(',').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

fn foreground(path: &Path) -> Result<Run> {
    let record = text(path, "validate-record-unreadable")?;
    let rows: Vec<_> = record.lines().collect();
    let f = fields(&record);
    if rows.len() != f.len()
        || f.keys().any(|k| {
            ![
                "validate-mode",
                "head",
                "started-at",
                "ended-at",
                "exit",
                "selection",
                "lanes",
                "verdict",
            ]
            .contains(k)
        })
    {
        return Err(refuse("validate-record-line", path.display()));
    }
    for key in [
        "validate-mode",
        "head",
        "started-at",
        "ended-at",
        "exit",
        "selection",
    ] {
        if !f.contains_key(key) {
            return Err(refuse("validate-record-missing", key));
        }
    }
    let mode = f["validate-mode"];
    let selection = f["selection"];
    if !["full", "range"].contains(&mode)
        || !sha(f["head"])
        || !["all", "subset", "battery", "unreported"].contains(&selection)
    {
        return Err(refuse("validate-record-value", path.display()));
    }
    let lanes = f.get("lanes").copied();
    if (selection == "unreported") != lanes.is_none() || lanes.is_some_and(|s| !valid_lanes(s)) {
        return Err(refuse("validate-record-lanes", path.display()));
    }
    let start = clock::epoch_secs(f["started-at"])
        .ok_or_else(|| refuse("validate-record-value", path.display()))?;
    let end = clock::epoch_secs(f["ended-at"])
        .filter(|e| *e >= start)
        .ok_or_else(|| refuse("validate-record-time", path.display()))?;
    let status = f["exit"]
        .parse::<u16>()
        .ok()
        .filter(|n| *n <= 999)
        .ok_or_else(|| refuse("validate-record-value", path.display()))?;
    if f.get("verdict").is_some_and(|s| *s != "no-verdict") {
        return Err(refuse("validate-record-value", path.display()));
    }
    Ok(Run {
        mode: mode.into(),
        head: f["head"].into(),
        start,
        verdict: if f.contains_key("verdict") {
            "no-verdict"
        } else if status == 0 {
            "pass"
        } else {
            "FAILING"
        }
        .into(),
        time: json!({"started_at": f["started-at"], "ended_at": f["ended-at"], "seconds": end - start}),
        lanes: lanes.map(str::to_owned),
        selection: selection.into(),
        ..Run::default()
    })
}

fn stages(settings: &Settings, issue: &str) -> Result<Vec<Stage>> {
    let path = state::item_path(&settings.state_dir, issue);
    match crate::validate::load(&path)? {
        Some(s) => Ok(s.view::<ItemState>(&path)?.stages),
        None => Ok(Vec::new()),
    }
}

fn mode(word: &str) -> Result<ValidateMode> {
    files::mode(word).map_err(|_| refuse("mode-unresolved", word))
}

fn run_tree(id: &Identity, run: &Run) -> Result<String> {
    if sha(&run.tree) {
        return Ok(run.tree.clone());
    }
    let head = git(&id.worktree, &["rev-parse", "HEAD"])?;
    if head != run.head
        || !git(
            &id.worktree,
            &["status", "--porcelain", "--untracked-files=all"],
        )?
        .is_empty()
    {
        return Err(refuse(
            "run-off-round",
            "a run without a snapshot needs its clean recorded HEAD",
        ));
    }
    committed_tree(&id.worktree, &run.head)
}

/// Whether the round's base carries to the run: the run's HEAD contains it,
/// its tree is the run's, the run compared from it, or a recorded rewrite
/// maps it into the run's HEAD.
fn carries(settings: &Settings, id: &Identity, run: &Run, base: &str, tree: &str) -> Result<bool> {
    if ancestor(&id.worktree, base, &run.head)?
        || committed_tree(&id.worktree, base)? == tree
        || run.compared_from.as_deref() == Some(base)
    {
        return Ok(true);
    }
    match projected_base(settings, &id.issue, &id.worktree, base)? {
        Some((mapped, _)) => ancestor(&id.worktree, &mapped, &run.head),
        None => Ok(false),
    }
}

/// The commit's merge base with the base branch on origin: the newest
/// commit that holds none of the branch's work, wherever a rebase, fold or
/// restack moved the branch. A local base branch names none, since it can
/// lag or lead what has landed.
fn merge_base(settings: &Settings, worktree: &Path, commit: &str) -> Result<Option<String>> {
    let base = base_ref(settings, worktree)?;
    if !base.starts_with("refs/remotes/origin/") {
        return Ok(None);
    }
    let out = git_call(worktree, "merge-base", &["merge-base", &base, commit])?;
    match out.status.code() {
        Some(0) => Ok(Some(host::stdout_text(&out).trim().to_owned())),
        Some(1) => Ok(None),
        _ => Err(refuse("merge-base-unreadable", host::stderr_text(&out))),
    }
}

/// Whether the cited run proves the tree from `base` using range
/// passes. The caller can supply the tree of the changed run's base on the
/// recorded rebased line, allowing one prior range pass. The proof reader
/// handles admission and voiding, and the proof must start with the cited run.
fn range_pass_from(
    rows: &[Stage],
    request: &proof::ReadProof,
    declared: &proof::Declaration,
    cited: usize,
    base: &str,
    tree_of: &mut dyn FnMut(&str) -> Option<String>,
) -> bool {
    let request = proof::ReadProof {
        base: Some(base.to_owned()),
        ..request.clone()
    };
    let answer = proof::read(rows, &[], &request, declared, tree_of, &mut |_| None);
    answer.proof == proof::Verdict::Complete
        && answer.rows.first().is_some_and(|row| row.index == cited)
        && answer.rows.last().is_some_and(|row| row.base == base)
        && answer.rows.iter().all(|row| {
            row.mode == ValidateMode::Range
                && rows[row.index].proof.as_ref().is_some_and(|p| !p.docs_only)
        })
}

/// A replacement round can retain commits beyond the last proved commit.
/// Read that ancestor's proof independently of the replacement's range run.
fn earlier_pass(
    settings: &Settings,
    worktree: &Path,
    rows: &[Stage],
    declared: &proof::Declaration,
    from: &str,
    cited: usize,
) -> Result<bool> {
    let base = merge_base(settings, worktree, from)?;
    let request = proof::ReadProof {
        need: proof::Need::Round,
        tree: committed_tree(worktree, from)?,
        head: Some(from.to_owned()),
        base: base.clone(),
        round: None,
        exception: None,
    };
    let answer = proof::read(
        rows,
        &[],
        &request,
        declared,
        &mut |head| committed_tree(worktree, head).ok(),
        &mut |head| crate::validate::docs_only(settings, worktree, head, base.as_deref()?),
    );
    Ok(answer.proof == proof::Verdict::Complete
        && answer
            .rows
            .iter()
            .all(|row| row.index < cited && row.end.is_some_and(|end| end <= rows[cited].start)))
}

/// The paths the round changed from `base` to `tree` that a range from
/// `from` to `tree` does not hold, in path order. A rename reads as its two
/// paths.
fn uncovered_paths(worktree: &Path, base: &str, from: &str, tree: &str) -> Result<Vec<String>> {
    let changed = |from: &str| -> Result<BTreeSet<Vec<u8>>> {
        let out = git_call(
            worktree,
            "changed-paths",
            &[
                "diff",
                "--no-renames",
                "--name-only",
                "-z",
                from,
                tree,
                "--",
            ],
        )?;
        if !out.status.success() {
            return Err(refuse("changed-paths-unreadable", host::stderr_text(&out)));
        }
        Ok(out
            .stdout
            .split(|&byte| byte == 0)
            .filter(|path| !path.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    };
    let range = changed(from)?;
    Ok(changed(base)?
        .difference(&range)
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

fn require_selected_run(settings: &Settings, r: &WriteReturn) -> Result<()> {
    let run_dir = r
        .validate_run_dir
        .as_deref()
        .expect("a recorded range base needs a run directory");
    let keyed = keyed_path(&r.id, run_dir)?;
    let (selected, _) = select_receipt(settings, &r.id, Some(&keyed))?;
    if selected != keyed {
        return Err(refuse(
            "run-off-round",
            format!(
                "the round selects another validation receipt: {}",
                selected.display()
            ),
        ));
    }
    Ok(())
}

const OFF_BASE: &str = "the run head does not contain the round base";

/// Binds a fix receipt's run to its round and answers the tree the run
/// validated.
fn bind_run(settings: &Settings, r: &WriteReturn, run: &Run, commit: &str) -> Result<String> {
    let round = round_record(&r.id)?;
    if let Some(head) = round["validation_only"]["head"].as_str()
        && commit != head
    {
        return Err(refuse(
            "run-off-round",
            format!("validation-only HEAD={head} receipt commit={commit}"),
        ));
    }
    let base = round["base_sha"].as_str().expect("round schema");
    let tree = run_tree(&r.id, run)?;
    let carried = carries(settings, &r.id, run, base, &tree)?;
    // A completed range pass of a round whose base the receipt commit no
    // longer contains may still bind from the projected round base or
    // from the merge base, either directly or through a range proof on
    // the round's recorded rebased line.
    // With the round base still in place, an earlier comparison needs
    // admission to this round and either proof of the ancestor or, from the
    // merge base, a range holding every path the round changed: that range
    // omits a path the round restored to the base branch's content.
    let range_pass = r.validate == "pass" && run.verdict == "pass" && run.mode == "range";
    let rewritten_range = range_pass && !ancestor(&r.id.worktree, base, commit)?;
    if !carried && !rewritten_range {
        return Err(refuse("run-off-round", OFF_BASE));
    }
    // A failure is reported over the tree that ran, staged work included,
    // and asks for no proof of it.
    if r.validate.starts_with("FAILING:") {
        return Ok(tree);
    }
    if tree != committed_tree(&r.id.worktree, commit)? {
        return Err(refuse(
            "run-off-round",
            "the run did not validate the receipt's tree",
        ));
    }
    let declared = proof::Declaration::of(&settings.validate);
    let mut rows = stages(settings, &r.id.issue)?;
    let recorded = r.validate_run_dir.as_ref().and_then(|dir| {
        rows.iter()
            .position(|s| s.run_dir.as_deref() == dir.to_str())
            .filter(|&index| rows[index].proof.is_some())
    });
    // The base the cited run recorded, before an unrecorded one is read
    // from the round's; a foreground record names none.
    let (bound_run, run_base) = if let Some(index) = recorded {
        (index, rows[index].proof.as_ref().map(|p| p.base.clone()))
    } else {
        let mut stage = match &r.validate_run_dir {
            // An unrecorded run directory is the proof row its run file
            // reads as, the row the validation entry's own proof reads.
            Some(dir) => RunFile::read(dir)
                .and_then(|file| file.stage())
                .map_err(|e| refuse("run-record-unreadable", e))?,
            None => {
                let cmd = match run.mode.as_str() {
                    "full" => settings.validate.cmd.clone(),
                    "range" => settings.validate.range_cmd.clone(),
                    _ => None,
                }
                .unwrap_or_default();
                let row = json!({"kind":"validate", "start":run.start, "end":run.start,
                    "outcome": if run.verdict == "pass" { "pass" } else if run.verdict == "no-verdict" { "no-verdict" } else { "fail" },
                    "run_dir":r.validate_record,
                    "proof":{"tree":"","head":run.head,"base":base,"mode":run.mode,"caller":"dev","cmd":cmd,"class":"standard","docs_only":false,"paths_hash":"","scoped":false,"selection":run.selection,"finding_prefix":declared.finding_prefix,"poll_secs":1}});
                serde_json::from_value::<Stage>(row)?
            }
        };
        stage.round_id = Some(r.id.round_id.clone());
        // A standalone CI receipt needs the run's actual close. The
        // released scoped selector can also close with no verdict.
        let completed = stage.end.and(stage.outcome);
        let Some(proof) = stage.proof.as_mut().filter(|p| match p.mode {
            ValidateMode::Ci => match (r.validate.as_str(), run.verdict.as_str(), completed) {
                ("pass", "pending", Some(StageOutcome::Pass)) => true,
                (
                    "no-verdict",
                    "no-verdict",
                    Some(StageOutcome::NoVerdict | StageOutcome::Stopped),
                ) => !p.cmd.is_empty(),
                _ => false,
            },
            ValidateMode::Full | ValidateMode::Range | ValidateMode::Docs => !p.cmd.is_empty(),
        }) else {
            return Err(refuse(
                "run-off-round",
                "the run carries no applicable validation proof",
            ));
        };
        if stage.end.is_none() && stage.outcome.is_some() {
            stage.end = Some(stage.start);
        }
        proof.tree = tree.clone();
        let run_base = r.validate_run_dir.is_some().then(|| proof.base.clone());
        if proof.base.is_empty() {
            proof.base = base.to_owned();
        }
        rows.insert(0, stage);
        (0, run_base)
    };
    let request = proof::ReadProof {
        need: proof::Need::Round,
        tree: tree.clone(),
        head: Some(commit.to_owned()),
        base: Some(base.to_owned()),
        round: None,
        exception: None,
    };
    let mut cause = if carried {
        let mut tree_of = |head: &str| committed_tree(&r.id.worktree, head).ok();
        // The round's base is the branch's head at delegation, which no docs
        // run classified against: a docs run reads the branch from its merge
        // base with the base branch, so its pass is judged from there.
        let docs_rows = rows.iter().any(|s| {
            s.proof
                .as_ref()
                .is_some_and(|p| p.mode == ValidateMode::Docs)
        });
        let docs_base = if docs_rows {
            merge_base(settings, &r.id.worktree, commit)?
        } else {
            None
        };
        let mut docs_only = |head: &str| {
            let base = docs_base.as_deref()?;
            crate::validate::docs_only(settings, &r.id.worktree, head, base)
        };
        let (answer, unproved_range_base) = proof::read_with_bound_run(
            &rows,
            &[],
            &request,
            &declared,
            &mut tree_of,
            &mut docs_only,
            Some(bound_run),
        );
        match (r.validate.as_str(), answer.proof) {
            ("pass", proof::Verdict::Complete | proof::Verdict::Pending) => return Ok(tree),
            ("no-verdict", _) if run.verdict == "no-verdict" => return Ok(tree),
            _ => {}
        }
        // The reader identifies the cited row only if its declaration and
        // verdict qualify and no later run voided it.
        let mut uncovered = Vec::new();
        if range_pass
            && !rewritten_range
            && let (Some(index), Some(from)) = (recorded, unproved_range_base.as_deref())
            && rows[index].round_id.as_deref() == Some(&r.id.round_id)
            && rows[index]
                .proof
                .as_ref()
                .is_some_and(|proof| proof.tree == tree)
            && run.compared_from.as_deref() == Some(from)
            && sha(from)
            && from != base
            && ancestor(&r.id.worktree, from, base)?
            && ancestor(&r.id.worktree, from, &run.head)?
        {
            if earlier_pass(settings, &r.id.worktree, &rows, &declared, from, index)? {
                require_selected_run(settings, r)?;
                return Ok(tree);
            }
            // The branch holds no work before its merge base, so a range from
            // there reaches every path the round changed except one the round
            // put back to the base branch's content.
            if merge_base(settings, &r.id.worktree, commit)?.as_deref() == Some(from) {
                uncovered = uncovered_paths(&r.id.worktree, base, from, &tree)?;
                if uncovered.is_empty() {
                    require_selected_run(settings, r)?;
                    return Ok(tree);
                }
            }
        }
        match unproved_range_base {
            Some(from) => {
                let mut cause = format!(
                    "the range base differs from the round base and its tree has no applicable proof. range-base={from} round-base={base}"
                );
                for path in &uncovered {
                    cause.push_str(&format!(" uncovered={path}"));
                }
                cause
            }
            None => "Need::Round has no applicable proof of the tree".to_owned(),
        }
    } else {
        OFF_BASE.to_owned()
    };
    if rewritten_range {
        let worktree = &r.id.worktree;
        let merge_base = merge_base(settings, worktree, commit)?;
        let run_base = run_base.filter(|b| !b.is_empty());
        if let Some(from) = run_base.as_deref() {
            let projection = if Some(from) != merge_base.as_deref()
                && carried
                && let Some((mapped, before_fold)) =
                    projected_base(settings, &r.id.issue, worktree, base)?
                && ancestor(worktree, &mapped, from)?
                && ancestor(worktree, from, &run.head)?
                && ancestor(worktree, from, commit)?
            {
                Some((mapped, before_fold))
            } else {
                None
            };
            // Only an exact mapping without a fold marks where the round began.
            // A later or folded image can leave edits outside the cited run.
            let (boundary, chained) = match projection.as_ref() {
                Some((mapped, None)) if mapped == from => (Some(from), false),
                Some(_) => (merge_base.as_deref(), true),
                None => (merge_base.as_deref().filter(|&base| base == from), false),
            };
            if let Some(boundary) = boundary
                && range_pass_from(
                    &rows,
                    &request,
                    &declared,
                    bound_run,
                    boundary,
                    &mut |head| {
                        if chained && head == from {
                            committed_tree(worktree, head).ok()
                        } else {
                            None
                        }
                    },
                )
            {
                // A later validation can own receipt selection even when it
                // compares from a different boundary on the same tree.
                if Some(boundary) != merge_base.as_deref() {
                    require_selected_run(settings, r)?;
                }
                return Ok(tree);
            }
        }
        cause.push_str(&format!(
            " run-base={} merge-base={}",
            run_base.as_deref().unwrap_or("none"),
            merge_base.as_deref().unwrap_or("none")
        ));
    }
    Err(refuse("run-off-round", cause))
}

/// A project file's lexical token: a quoted string whose escape the reader
/// cannot decode stays a token, and matters only where a member's name needs it.
enum Token {
    Punct(char),
    Text(String),
    Undecodable,
}

fn apple_names(manifest: &str) -> Option<BTreeSet<String>> {
    let mut tokens = Vec::new();
    let mut it = manifest.chars().peekable();
    while let Some(c) = it.next() {
        if c.is_whitespace() {
            continue;
        }
        if c == '/' && it.peek() == Some(&'*') {
            it.next();
            let mut prev = ' ';
            for c in it.by_ref() {
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
        } else if c == '/' && it.peek() == Some(&'/') {
            for c in it.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if c == '"' {
            let mut s = String::new();
            let mut decoded = true;
            let mut closed = false;
            while let Some(c) = it.next() {
                if c == '"' {
                    closed = true;
                    break;
                }
                if c == '\\' {
                    let e = it.next()?;
                    decoded &= e == '"' || e == '\\';
                    s.push(e);
                } else {
                    s.push(c);
                }
            }
            if !closed {
                return None;
            }
            tokens.push(if decoded {
                Token::Text(s)
            } else {
                Token::Undecodable
            });
        } else if "{}=;()".contains(c) {
            tokens.push(Token::Punct(c));
        } else {
            let mut s = c.to_string();
            while it
                .peek()
                .is_some_and(|c| !c.is_whitespace() && !"{}=;()".contains(*c))
            {
                s.push(it.next()?);
            }
            tokens.push(Token::Text(s));
        }
    }
    // A value is `None` where its quoted text could not be decoded.
    let mut stack: Vec<BTreeMap<String, Option<String>>> = Vec::new();
    let mut statement: Vec<Token> = Vec::new();
    let mut names = BTreeSet::new();
    for token in tokens {
        match token {
            Token::Punct('{') => {
                stack.push(BTreeMap::new());
                statement.clear();
            }
            Token::Punct('}') => {
                let object = stack.pop()?;
                if object.get("isa").is_some_and(|s| {
                    s.as_deref().is_some_and(|s| {
                        ["PBXFileReference", "PBXFileSystemSynchronizedRootGroup"].contains(&s)
                    })
                }) {
                    for k in ["path", "name"] {
                        if let Some(value) = object.get(k) {
                            names.extend(
                                value
                                    .as_deref()?
                                    .split('/')
                                    .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                                    .map(str::to_owned),
                            );
                        }
                    }
                }
                statement.clear();
            }
            Token::Punct(';') => {
                if let [Token::Text(key), Token::Punct('='), value] = &statement[..]
                    && let Some(object) = stack.last_mut()
                {
                    let value = match value {
                        Token::Text(s) => Some(s.clone()),
                        Token::Punct(c) => Some(c.to_string()),
                        Token::Undecodable => None,
                    };
                    object.insert(key.clone(), value);
                }
                statement.clear();
            }
            token => statement.push(token),
        }
    }
    stack.is_empty().then_some(names)
}

fn apple_gate(settings: &Settings, r: &WriteReturn) -> Result<()> {
    if r.validate.starts_with("FAILING:") || r.validate == "not-run" {
        return Ok(());
    }
    let base = base_ref(settings, &r.id.worktree)?;
    let workflow = &settings.apple_workflow;
    if git(
        &r.id.worktree,
        &[
            "ls-tree",
            "--full-tree",
            "--name-only",
            &base,
            "--",
            workflow,
        ],
    )?
    .is_empty()
    {
        return Ok(());
    }
    if !r.no_labels && r.label.is_empty() {
        return Err(refuse("labels-undeclared", &r.id.issue));
    }
    let changed = git(
        &r.id.worktree,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &format!("{base}...{}", r.commit),
            "--",
        ],
    )?;
    let paths: Vec<_> = changed.split('\0').filter(|p| !p.is_empty()).collect();
    let mut triggered = r.label.iter().any(|s| settings.apple_labels.contains(s));
    for path in &paths {
        let parts: Vec<_> = path.split('/').collect();
        triggered |= parts[..parts.len() - 1].iter().any(|p| {
            *p == "ios" || *p == "macos" || p.ends_with(".xcodeproj") || p.ends_with(".xcworkspace")
        });
        if path.ends_with("Package.swift") {
            let out = git_call(
                &r.id.worktree,
                "apple-manifest",
                &["cat-file", "blob", &format!("{}:{path}", r.commit)],
            )?;
            if out.status.success() {
                let t = host::stdout_text(&out);
                triggered |= t.contains(".iOS") || t.contains(".macOS");
            }
        }
    }
    if !triggered {
        let merge = git(&r.id.worktree, &["merge-base", &base, &r.commit])?;
        for revision in [&merge, &r.commit] {
            let projects = git(
                &r.id.worktree,
                &[
                    "ls-tree",
                    "-r",
                    "--full-tree",
                    "--name-only",
                    "-z",
                    revision,
                ],
            )?;
            for project in projects
                .split('\0')
                .filter(|p| p.ends_with(".xcodeproj/project.pbxproj"))
            {
                // A listed project that cannot be read cannot rule out Mac work.
                let manifest = git(
                    &r.id.worktree,
                    &["cat-file", "blob", &format!("{revision}:{project}")],
                );
                match manifest.ok().as_deref().and_then(apple_names) {
                    None => triggered = true,
                    Some(names) => {
                        triggered |= paths
                            .iter()
                            .any(|p| p.split('/').any(|part| names.contains(part)))
                    }
                }
            }
        }
    }
    let passed = r
        .validate_note
        .as_deref()
        .unwrap_or_default()
        .lines()
        .any(|l| {
            l.strip_prefix("mac run test: pass run=")
                .is_some_and(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        });
    if triggered && !passed {
        return Err(refuse("mac-run-missing", &r.id.issue));
    }
    Ok(())
}

fn near_ceiling(r: &WriteReturn) -> (Value, Value) {
    let Some(base) = &r.near_ceiling_base else {
        return (
            Value::Null,
            json!("byte-ceiling not probed: no --near-ceiling-base"),
        );
    };
    let lane =
        r.id.worktree
            .join(".agents/skills/commit-guards/scripts/byte-ceiling");
    let mut ancestor = lane.parent();
    while let Some(path) = ancestor.filter(|p| *p != r.id.worktree) {
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
            && fs::metadata(path).is_err()
        {
            return (
                Value::Null,
                json!(format!("byte-ceiling broken link: {}", path.display())),
            );
        }
        ancestor = path.parent();
    }
    match fs::symlink_metadata(&lane) {
        Err(e) if e.kind() == ErrorKind::NotFound => (json!([]), Value::Null),
        Err(e) => (Value::Null, json!(e.to_string())),
        Ok(_) if !fs::metadata(&lane).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) => (
            Value::Null,
            json!(format!("byte-ceiling not executable: {}", lane.display())),
        ),
        Ok(_) => match call(
            &r.id.worktree,
            &lane,
            "byte-ceiling",
            &["--base", base],
            &[],
        ) {
            Ok(out) if matches!(out.status.code(), Some(0 | 1)) => (
                json!(
                    host::stdout_text(&out)
                        .lines()
                        .filter(|l| l.starts_with("byte-ceiling: near-ceiling="))
                        .collect::<Vec<_>>()
                ),
                Value::Null,
            ),
            Ok(out) => (
                Value::Null,
                json!(format!(
                    "byte-ceiling exit {}: {}",
                    out.status.code().unwrap_or(-1),
                    host::stderr_text(&out).lines().next().unwrap_or_default()
                )),
            ),
            Err(e) => (Value::Null, json!(e.to_string())),
        },
    }
}

/// The worker quotes the item's sentence; the item's live description,
/// read as the launch gate reads it, proves the sentence is the item's.
/// Whether it permits the end is the acceptance's judgement, never the
/// worker's. `Some` is the quoted sentence, which the receipt records.
fn no_change<'a>(settings: &Settings, r: &'a WriteReturn, commit: &str) -> Result<Option<&'a str>> {
    let clause = match (r.validate.as_str(), r.no_change.as_deref()) {
        ("not-run", Some(clause)) if nonempty(clause) => clause,
        ("not-run", _) => return Err(refuse("required", "no-change")),
        (validate, Some(_)) => {
            return Err(refuse("no-change-run", format!("validate={validate}")));
        }
        (_, None) => return Ok(None),
    };
    if r.kind != "implement" || r.bundled || !r.item.is_empty() {
        return Err(refuse(
            "no-change-kind",
            format!(
                "kind={} bundled={}",
                r.kind,
                r.bundled || !r.item.is_empty()
            ),
        ));
    }
    if r.validate_run_dir.is_some() || r.validate_record.is_some() {
        return Err(refuse("no-change-run", "an evidence source names a run"));
    }
    let issue = r.id.issue.as_str();
    // The item key is the tracker's own: a Linear identifier, or `issue-N`
    // for a GitHub issue, which the acceptance closes.
    let github = super::accept::issue_number(issue).is_some();
    let linear = linear_id(issue);
    if !github && !linear {
        return Err(refuse("no-change-unverifiable", format!("item={issue}")));
    }
    let worktree = &r.id.worktree;
    let path = state::item_path(&settings.state_dir, issue);
    let doc = crate::validate::load(&path)?
        .map(|snapshot| snapshot.doc)
        .unwrap_or_default();
    no_change_checkout(worktree, issue, &doc, Some(commit))?;
    let item = no_change_item(settings, issue, github.then_some(worktree))?;
    let approved = if linear {
        super::boxes::approved_checklist(settings, issue)
            .map_err(|cause| refuse("no-change-unverifiable", cause))?
    } else {
        None
    };
    let mut body = item.body;
    if let Some(approved) = approved {
        if item.uuid.as_deref() != Some(&approved.uuid) {
            return Err(refuse(
                "no-change-unverifiable",
                "approved Triage UUID changed",
            ));
        }
        body = approved.body;
    } else if linear && let Some(scope) = triage_scope(worktree, issue)? {
        if !hosted_checkout(worktree, issue)? {
            return Err(refuse(
                "no-change-unverifiable",
                "approved Triage fleet binding unread",
            ));
        }
        // The lane only produces a candidate. The controller compares its
        // quote with the fleet approval independently of this file.
        let scope: Value = serde_json::from_str(&text(&scope, "no-change-unverifiable")?)
            .map_err(|error| refuse("no-change-unverifiable", error))?;
        if item
            .uuid
            .as_deref()
            .is_none_or(|uuid| scope["uuid"] != uuid)
        {
            return Err(refuse(
                "no-change-unverifiable",
                "approved Triage UUID changed",
            ));
        }
        body = scope["body"]
            .as_str()
            .filter(|body| nonempty(body))
            .ok_or_else(|| {
                refuse(
                    "no-change-unverifiable",
                    "approved Triage scope body unread",
                )
            })?
            .to_owned();
    }
    quote_no_change(issue, &body, clause)?;
    Ok(Some(clause))
}

pub(super) fn linear_id(issue: &str) -> bool {
    issue.split_once('-').is_some_and(|(team, n)| {
        team.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
            && team
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

pub(super) fn triage_scope(worktree: &Path, issue: &str) -> Result<Option<PathBuf>> {
    let path = worktree.join(format!("tmp/approved-triage-scope-{issue}.json"));
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(refuse("no-change-unverifiable", error)),
    }
}

/// The worker needs a local hint when writing its receipt. The documented
/// provider interface (`no-change-round` in lane-host.md) checks ownership
/// under the provider lock, using controller inventory and SSH access that
/// the worker's receipt writer lacks. Read the clone marker for routing.
/// The fleet approval remains the authority for settlement.
pub(super) fn hosted_checkout(worktree: &Path, issue: &str) -> Result<bool> {
    let common = git(worktree, &["rev-parse", "--git-common-dir"])?;
    let marker = worktree.join(common).join("lane-host-item");
    match fs::read_to_string(&marker) {
        Ok(owner) => Ok(owner.trim_end() == issue),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(refuse("hosted-no-change-owner-unread", error)),
    }
}

fn no_change_checkout(
    worktree: &Path,
    issue: &str,
    doc: &record::Document,
    commit: Option<&str>,
) -> Result<String> {
    let head = git(worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let commit = commit.unwrap_or(&head);
    let delegated = doc
        .get("pre_delegate_sha")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            refuse(
                "no-change-unverifiable",
                format!("item={issue} pre_delegate_sha=unrecorded"),
            )
        })?;
    if commit != head || head != delegated {
        return Err(refuse(
            "no-change-moved",
            format!("commit={commit} head={head} delegated={delegated}"),
        ));
    }
    let status = git(worktree, &["status", "--porcelain"])?;
    if !status.is_empty() {
        return Err(refuse(
            "no-change-dirty",
            status.lines().next().unwrap_or_default(),
        ));
    }
    Ok(head)
}

pub(super) fn no_change_item(
    settings: &Settings,
    issue: &str,
    github_worktree: Option<&Path>,
) -> Result<super::admission::ItemRead> {
    let clis = super::Clis {
        tracker: settings.reads.tracker_cli.clone(),
        gh: PathBuf::from("gh"),
        scope_paths: settings.scope_paths_cli.clone(),
        resolver: crate::repo::resolver(&settings.roots.project),
        scripts: crate::watch::overseer::scripts_dir(&settings.roots.project),
    };
    if let Some(worktree) = github_worktree {
        // The issue's repository, which the item key does not carry, is the
        // checkout's own: the one repository identity.
        let repo = crate::repo::of(&clis.resolver, worktree)
            .map_err(|unread| refuse("repo-unresolved", format!("item={issue} cause={unread}")))?;
        super::admission::read_item(&clis, "github", issue, Some(&repo))
    } else {
        super::admission::read_item(&clis, "linear", issue, None)
    }
    .map_err(|cause| refuse("item-unread", format!("cause={cause}")))
}

pub(super) fn quote_no_change(issue: &str, body: &str, clause: &str) -> Result<()> {
    let folded = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    if !nonempty(clause) || !folded(body).contains(&folded(clause)) {
        return Err(refuse("no-change-unpermitted", format!("item={issue}")));
    }
    Ok(())
}

/// A group that is not the last passes its committed work and its item
/// decisions to the group after it, which owns validation: the receipt
/// claims no acceptance, so it names no run. The group is the one the
/// delegating side recorded when the round began, never the worker's word.
fn hand_over(settings: &Settings, r: &WriteReturn, commit: &str) -> Result<bool> {
    if r.validate != "handed-over" {
        return Ok(false);
    }
    if r.kind != "fix" && !r.bundled && r.item.is_empty() {
        return Err(refuse(
            "handover-kind",
            format!("kind={} bundled=false", r.kind),
        ));
    }
    let path = state::item_path(&settings.state_dir, &r.id.issue);
    let snapshot = crate::validate::load(&path)?;
    let group = match &snapshot {
        Some(s) => s
            .view::<ItemState>(&path)?
            .stages
            .into_iter()
            .find(|s| {
                s.kind != StageKind::Validate && s.round_id.as_deref() == Some(&r.id.round_id)
            })
            .and_then(|s| s.group),
        None => None,
    };
    match group {
        Some(group) if group.n < group.of => {}
        Some(group) => {
            return Err(refuse(
                "handover-final",
                format!("group={}/{}", group.n, group.of),
            ));
        }
        None => return Err(refuse("handover-final", "group=unrecorded")),
    }
    let delegated = if r.kind == "fix" {
        let round = round_record(&r.id)?;
        if !round["validation_only"].is_null() {
            return Err(refuse("handover-unmoved", "validation-only round"));
        }
        Some(round["base_sha"].as_str().expect("round schema").to_owned())
    } else {
        snapshot.as_ref().and_then(|s| {
            s.doc
                .get("pre_delegate_sha")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    };
    let Some(delegated) = delegated else {
        return Err(refuse("handover-unmoved", "pre_delegate_sha=unrecorded"));
    };
    if commit == delegated || !ancestor(&r.id.worktree, &delegated, commit)? {
        return Err(refuse(
            "handover-unmoved",
            format!("commit={commit} delegated={delegated}"),
        ));
    }
    Ok(true)
}

/// The round's own stage: the one `begin-round` opened, whatever kind a
/// check later set on it.
fn round_stage(settings: &Settings, issue: &str, round_id: &str) -> Result<Option<Stage>> {
    Ok(state::round_stage(&stages(settings, issue)?, round_id).cloned())
}

/// The exception a FAILING receipt cites beside its run: the one its round
/// began with, never one the worker names on its own.
fn cited_exception(settings: &Settings, r: &WriteReturn) -> Result<Option<Exception>> {
    let Some(file) = &r.exception_file else {
        return Ok(None);
    };
    if !r.validate.starts_with("FAILING:") {
        return Err(refuse("exception-run", format!("validate={}", r.validate)));
    }
    if r.validate_run_dir.is_none() && r.validate_record.is_none() {
        return Err(refuse("exception-run", "run=none"));
    }
    let cited = Exception::read(file)?;
    let begun = round_stage(settings, &r.id.issue, &r.id.round_id)?.and_then(|s| s.exception);
    if begun.as_ref() != Some(&cited) {
        return Err(refuse(
            "exception-unbegun",
            format!(
                "by={} id={}",
                serde_json::to_value(cited.authorization.by)?
                    .as_str()
                    .unwrap_or_default(),
                cited.authorization.id
            ),
        ));
    }
    Ok(Some(cited))
}

/// The checks a FAILING receipt names: its `failing` list where it was
/// written with one, otherwise its `FAILING:` text split on commas. An empty
/// name is a failure the receipt could not name.
fn failing_names(receipt: &Value) -> Option<BTreeSet<&str>> {
    match receipt.get("failing") {
        Some(list) => list
            .as_array()
            .map(|names| names.iter().filter_map(Value::as_str).collect()),
        None => receipt["validate"]
            .as_str()?
            .strip_prefix("FAILING:")
            .map(|names| names.split(',').map(str::trim).collect()),
    }
}

/// The `FAILING:` line a receipt with a `failing` list carries: the writer
/// composes it and the check refuses any other, so a reader of either form
/// reads the same failures.
fn failing_line<S: AsRef<str>>(names: &[S]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    format!("FAILING: {}", names.join(", "))
}

/// The receipt of `--validate FAILING` with its `--failing` names, whose
/// `FAILING:` line lists them for a reader; the names themselves stay whole
/// in the receipt's `failing` list.
fn listed_failure(r: &WriteReturn) -> Result<WriteReturn> {
    for name in &r.failing {
        state::check_name(name)
            .map_err(|name| refuse("invalid-validate", format!("failing={name}")))?;
    }
    Ok(WriteReturn {
        validate: failing_line(&r.failing),
        ..r.clone()
    })
}

pub fn write(settings: &Settings, r: &WriteReturn) -> Result<Answer> {
    identity(&r.id)?;
    if !nonempty(&r.branch)
        || r.commit.is_empty()
        || !r.commit.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(refuse("required", "branch and commit"));
    }
    // The check compares the stored commit with HEAD by its full name, so
    // every route judges and stores the one commit the given text names.
    let commit = git(
        &r.id.worktree,
        &["rev-parse", "--verify", &format!("{}^{{commit}}", r.commit)],
    )
    .map_err(|e| match e {
        Error::Artifact {
            key: "git-failed", ..
        } => refuse("commit-unresolvable", format!("commit={}", r.commit)),
        other => other,
    })?;
    let listed;
    let r = match (r.validate.as_str(), r.failing.is_empty()) {
        (_, true) => r,
        ("FAILING", false) => {
            listed = listed_failure(r)?;
            &listed
        }
        (validate, false) => {
            return Err(refuse(
                "invalid-validate",
                format!("validate={validate} beside --failing, which takes --validate FAILING"),
            ));
        }
    };
    if !["pass", "no-verdict", "not-run", "handed-over"].contains(&r.validate.as_str())
        && !r.validate.starts_with("FAILING:")
    {
        return Err(refuse("invalid-validate", &r.validate));
    }
    // `failing_names` splits the text on commas alone: a semicolon would
    // store two failed checks as one name.
    if r.failing.is_empty() && r.validate.starts_with("FAILING:") && r.validate.contains(';') {
        return Err(refuse(
            "invalid-validate",
            "separator=; a FAILING: list separates its checks with commas",
        ));
    }
    if r.validate_note.as_deref().is_some_and(|s| !nonempty(s))
        || r.summary.as_deref().is_some_and(|s| !nonempty(s))
    {
        return Err(refuse("empty-text", "summary or validate-note"));
    }
    if r.validate == "no-verdict" && r.validate_note.is_none() {
        return Err(refuse("required", "validate-note"));
    }
    if r.near_ceiling_base.as_deref() == Some("") {
        return Err(refuse("required", "near-ceiling-base"));
    }
    let no_change = no_change(settings, r, &commit)?;
    let handed_over = hand_over(settings, r, &commit)?;
    let exception = cited_exception(settings, r)?;
    let run = match (&r.validate_run_dir, &r.validate_record) {
        (Some(dir), None) => Some(run_record(dir)?),
        (None, Some(file)) => Some(foreground(file)?),
        (None, None)
            if r.validate.starts_with("FAILING:") || no_change.is_some() || handed_over =>
        {
            None
        }
        _ => return Err(refuse("required", "one validation evidence source")),
    };
    if let Some(run) = &run {
        if run.lost_result && exception.is_some() {
            return Err(refuse("exception-run", "outcome=lost"));
        }
        if !r.validate.starts_with("FAILING:")
            && r.validate != run.verdict
            && !(r.validate == "pass" && run.mode == "ci" && run.verdict == "pending")
        {
            return Err(refuse(
                "validate-disagrees",
                format!("validate={} run={}", r.validate, run.verdict),
            ));
        }
        // The receipt of a verdict carries the run's timing, which a run a
        // stop ended before its sentinel never wrote.
        if !timing_holds(&r.validate, &run.time) {
            return Err(refuse(
                "timing-unreadable",
                format!(
                    "{} verdict={} timing=none",
                    r.validate_run_dir
                        .as_deref()
                        .unwrap_or(Path::new(""))
                        .display(),
                    run.verdict
                ),
            ));
        }
        // A ci pass leaves the run to CI, which runs the commit: the contents
        // it compared must be that commit's tree.
        if run.mode == "ci" && r.validate == "pass" {
            let mismatch = |_| refuse("ci-contents-mismatch", &r.commit);
            if run.tree != committed_tree(&r.id.worktree, &commit).map_err(mismatch)? {
                return Err(refuse("ci-contents-mismatch", &r.commit));
            }
        }
    }
    let items: Value = Value::Array(
        r.item
            .chunks_exact(3)
            .map(|i| json!({"n":i[0].parse::<u64>().ok(), "decision":i[1], "reasoning":i[2]}))
            .collect(),
    );
    if (r.kind == "fix" || r.bundled || !r.item.is_empty()) && !unique_numbers(&items, false) {
        return Err(refuse(
            "missing-items",
            "unique item decisions and reasoning required",
        ));
    }
    // A failing run's tree may hold staged work the commit does not, so the
    // receipt names it.
    let failed_tree = match &run {
        Some(run) if r.kind == "fix" => Some(bind_run(settings, r, run, &commit)?),
        _ => None,
    }
    .filter(|_| r.validate.starts_with("FAILING:"));
    let summary = match (&r.summary, &r.summary_file, &r.recovered_text) {
        (Some(s), None, None) => json!(s),
        (None, Some(file), None) | (None, None, Some(file)) => json!(text(file, "missing-file")?),
        (None, None, None) => Value::Null,
        _ => return Err(refuse("summary-conflict", "one summary source")),
    };
    if no_change.is_some() && !summary.as_str().is_some_and(nonempty) {
        return Err(refuse("required", "summary"));
    }
    let mut screenshots = Vec::new();
    for path in &r.screenshot {
        let _ = fs::File::open(path).map_err(|e| refuse("screenshot-unreadable", e))?;
        if !fs::metadata(path).is_ok_and(|m| m.is_file()) {
            return Err(refuse("screenshot-unreadable", path.display()));
        }
        screenshots.push(fs::canonicalize(path).map_err(|e| refuse("screenshot-unreadable", e))?);
    }
    apple_gate(settings, r)?;
    let (near, near_error) = near_ceiling(r);
    let mut record = json!({"schema_version":1,"round_id":r.id.round_id,"kind":r.kind,"issue":r.id.issue,"branch":r.branch,"commit":commit,
        "validate":r.validate,"validate_mode":run.as_ref().map(|r| &r.mode),"validate_time":run.as_ref().map(|r| &r.time),"validate_note":r.validate_note,
        "qa_labels":r.qa_label,"near_ceiling":near,"near_ceiling_error":near_error,"summary_posted":!r.no_summary,"summary":summary,
        "recovered_from":r.recovered_text.as_ref().map(|_| "transcript"),"bundled":r.bundled,"items":items});
    if let Some(run) = &run {
        record["validate_selection"] = json!(run.selection);
        if let Some(lanes) = &run.lanes {
            record["validate_lanes"] = json!(lanes);
        }
        if let Some(base) = &run.base {
            record["validate_class_base"] = json!(base);
        }
    }
    if let Some(tree) = failed_tree {
        record["validate_tree"] = json!(tree);
    }
    if !screenshots.is_empty() {
        record["screenshots"] = json!(screenshots);
    }
    if let Some(clause) = no_change {
        record["no_change"] = json!(clause);
    }
    if !r.failing.is_empty() {
        record["failing"] = json!(r.failing);
    }
    if let Some(exception) = &exception {
        record["exception"] = serde_json::to_value(exception)?;
    }
    if r.kind == "implement" {
        let measured = shared_measure(
            &settings.roots.project,
            &r.id.worktree,
            &r.id.worktree,
            Some(&commit),
        )?;
        let n = measured
            .parse::<u64>()
            .map_err(|e| refuse("baseline-read", e))?
            .max(1);
        record["baseline_lines"] = json!(n);
    }
    let path = match &r.validate_run_dir {
        Some(dir) => keyed_path(&r.id, dir)?,
        None => bare_path(&r.id),
    };
    publish(&path, &record, false)?;
    Ok(Answer::path(
        &fs::canonicalize(&path).map_err(|e| refuse("artifact-write", e))?,
    ))
}

/// The words whose receipt may carry no run timing: a failure, whose run may
/// have ended before its sentinel, and the words no run backs.
fn untimed(validate: &str) -> bool {
    validate.starts_with("FAILING:") || matches!(validate, "not-run" | "handed-over")
}

/// Whether a run's timing record is one span: its seconds are the
/// difference of its two ends.
fn span_holds(time: &Value) -> bool {
    let at = |key: &str| time[key].as_str().and_then(clock::epoch_secs);
    matches!((at("started_at"), at("ended_at"), time["seconds"].as_u64()), (Some(s), Some(e), Some(n)) if e.checked_sub(s) == Some(n))
}

/// Whether a receipt's `validate_time` holds for its `validate` word: a
/// span, or null for an [`untimed`] word.
fn timing_holds(validate: &str, time: &Value) -> bool {
    if time.is_null() {
        untimed(validate)
    } else {
        span_holds(time)
    }
}

fn scalars(v: &Value) -> bool {
    let kind = v["kind"].as_str().unwrap_or_default();
    let validate = v["validate"].as_str().unwrap_or_default();
    let not_run = validate == "not-run";
    let unrun = untimed(validate);
    let timing = &v["validate_time"];
    let time_ok = v.get("validate_time").is_some()
        && timing_holds(validate, timing)
        && (timing.is_null() || !v["validate_mode"].is_null());
    v["issue"].as_str().is_some_and(|s| token(s).is_ok())
        && ["implement", "fix"].contains(&kind)
        && ["issue", "branch", "round_id", "commit", "validate"]
            .iter()
            .all(|k| v[*k].as_str().is_some_and(nonempty))
        && v["schema_version"].is_number()
        && time_ok
        && (v["validate_mode"]
            .as_str()
            .is_some_and(|s| files::mode(s).is_ok())
            || (unrun && v.get("validate_mode") == Some(&Value::Null)))
        && (v["validate_note"].is_null() || v["validate_note"].as_str().is_some_and(nonempty))
        && (validate != "no-verdict" || v["validate_note"].as_str().is_some_and(nonempty))
        && v.get("failing").is_none_or(|names| {
            names
                .as_array()
                .and_then(|names| names.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
                .is_some_and(|names| {
                    !names.is_empty()
                        && names.iter().all(|n| state::check_name(n).is_ok())
                        && validate == failing_line(&names)
                })
        })
        && (!not_run
            || (kind == "implement"
                && v["validate_mode"].is_null()
                && v["no_change"].as_str().is_some_and(nonempty)
                && v["summary"].as_str().is_some_and(nonempty)))
        && if kind == "implement" {
            v["baseline_lines"].as_u64().is_some_and(|n| n > 0)
        } else {
            v.get("baseline_lines").is_none()
        }
}

fn protected(path: &str) -> bool {
    if ["test-helper", "test_helper", "test-util", "test_util"]
        .iter()
        .any(|p| path.contains(p))
    {
        return true;
    }
    let components: Vec<_> = path.split('/').collect();
    if path.starts_with("crates/")
        || path.starts_with("tools/")
        || (path.starts_with("skills/") || path.starts_with(".agents/skills/"))
            && components.contains(&"scripts")
    {
        return true;
    }
    if components.windows(2).any(|p| p == ["src", "test"])
        || components[..components.len().saturating_sub(1)]
            .iter()
            .any(|p| ["helper", "helpers"].contains(p))
    {
        return true;
    }
    let mut in_tests = false;
    for part in &components[..components.len().saturating_sub(1)] {
        if in_tests && ["support", "lib", "util", "utils"].contains(part) {
            return true;
        }
        in_tests |= ["test", "tests", "__tests__"].contains(part);
    }
    let stem = components
        .last()
        .unwrap_or(&"")
        .trim_start_matches('.')
        .split('.')
        .next()
        .unwrap_or_default();
    in_tests
        && (stem.contains("helper") || stem.contains("test-util") || stem.contains("test_util"))
}

fn protected_policy(
    settings: &Settings,
    worktree: &Path,
) -> Result<(String, shared_settings::FileRung)> {
    const KEY: &str = "WORKTREE_DEFAULT_BRANCH";
    let configured = match std::env::var(KEY) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => {
            let resolve = |path: &Path| {
                fs::canonicalize(path).map_err(|e| {
                    refuse("base-branch-unreadable", format!("{}: {e}", path.display()))
                })
            };
            let common = resolve(&settings.roots.common)?;
            if common.starts_with(resolve(worktree)?) {
                // The default commit anchors standalone settings even when the worktree is on a lane branch.
                let branch = default_policy_branch(worktree)?;
                let anchored = policy_branch_data(worktree, &branch, true)?;
                return match anchored.1.values.get(KEY).filter(|v| !v.is_empty()) {
                    Some(value) if policy_branch_name(value) != branch => {
                        policy_branch_data(worktree, policy_branch_name(value), true)
                    }
                    _ => Ok(anchored),
                };
            }
            let environment: Vec<_> = [
                shared_settings::ENV_FILE_KEY,
                shared_settings::HOME_KEY,
                shared_settings::CONFIG_HOME_KEY,
                shared_settings::REAL_HOME_KEY,
                agent_runtime::confine::CONFINED_VAR,
                shared_settings::LANE_USER_SETTINGS_FILE_KEY,
            ]
            .into_iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (key.into(), value)))
            .collect();
            let keys = shared_settings::Keys {
                read: &[],
                load: &[KEY],
            };
            shared_settings::layered(&common, &environment, settings.private_env, &keys)?
                .get(KEY)
                .unwrap_or_default()
                .to_owned()
        }
        Err(error) => return Err(refuse("base-branch-unreadable", format!("{KEY}: {error}"))),
    };
    let branch = if configured.is_empty() {
        default_policy_branch(worktree)?
    } else {
        policy_branch_name(&configured).to_owned()
    };
    policy_branch_data(worktree, &branch, false)
}

fn default_policy_branch(worktree: &Path) -> Result<String> {
    let result = git_call(
        worktree,
        "policy-remote-head",
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )?;
    match result.status.code() {
        Some(0) => Ok(host::stdout_text(&result)
            .strip_prefix("refs/remotes/origin/")
            .filter(|branch| !branch.is_empty())
            .unwrap_or("main")
            .to_owned()),
        Some(1) => Ok("main".to_owned()),
        _ => Err(refuse("base-branch-unreadable", host::stderr_text(&result))),
    }
}

fn policy_branch_name(name: &str) -> &str {
    let name = name.strip_prefix("origin/").unwrap_or(name);
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    if name.is_empty() { "main" } else { name }
}

fn policy_commit(worktree: &Path, branch: &str, standalone: bool) -> Result<String> {
    for prefix in ["refs/remotes/origin/", "refs/heads/"] {
        let reference = format!("{prefix}{branch}");
        let found = git_call(
            worktree,
            "policy-base-ref",
            &["show-ref", "--verify", "--quiet", &reference],
        )?;
        match found.status.code() {
            Some(0) => {
                if standalone && prefix == "refs/heads/" {
                    let head = git_call(
                        worktree,
                        "policy-local-head",
                        &["symbolic-ref", "--quiet", "HEAD"],
                    )?;
                    match head.status.code() {
                        Some(0) if host::stdout_text(&head) == reference => {
                            return Err(refuse(
                                "base-branch-unreadable",
                                format!(
                                    "{reference} is checked out in {}. Supply WORKTREE_DEFAULT_BRANCH or fetch the base ref",
                                    worktree.display()
                                ),
                            ));
                        }
                        Some(0 | 1) => {}
                        _ => {
                            return Err(refuse("base-branch-unreadable", host::stderr_text(&head)));
                        }
                    }
                }
                return git(
                    worktree,
                    &[
                        "--no-replace-objects",
                        "rev-parse",
                        "--verify",
                        &format!("{reference}^{{commit}}"),
                    ],
                );
            }
            Some(1) => {}
            _ => {
                return Err(refuse(
                    "base-branch-unreadable",
                    format!(
                        "{reference} in {}: {}",
                        worktree.display(),
                        host::stderr_text(&found)
                    ),
                ));
            }
        }
    }
    Err(refuse(
        "base-branch-unreadable",
        format!(
            "base branch '{branch}' has no local or origin ref in {}",
            worktree.display()
        ),
    ))
}

fn policy_branch_data(
    worktree: &Path,
    branch: &str,
    standalone: bool,
) -> Result<(String, shared_settings::FileRung)> {
    let base = policy_commit(worktree, branch, standalone)?;
    let rung = committed_rung(worktree, &base, "base-settings-unreadable")?;
    Ok((base, rung))
}

/// The settings files' `[env]` values as `commit` holds them in its tree,
/// never as the checkout's files on disk stand: an untracked settings file
/// and the private env file are no part of a commit. An unreadable file
/// refuses `unreadable`, the key naming whose commit it is.
pub(crate) fn committed_rung(
    worktree: &Path,
    commit: &str,
    unreadable: &'static str,
) -> Result<shared_settings::FileRung> {
    let root = Path::new(commit);
    let read = |path: &Path| {
        let name = path.strip_prefix(root).expect("settings root");
        policy_blob(worktree, commit, &name.to_string_lossy(), unreadable)
    };
    let keys = shared_settings::Keys {
        read: &[],
        load: &[],
    };
    Ok(shared_settings::file_rung(root, &read, None, false, &keys)?)
}

fn policy_blob(
    worktree: &Path,
    base: &str,
    name: &str,
    unreadable: &'static str,
) -> agent_runtime::Result<Option<String>> {
    let path = format!("{base}:{name}");
    let failure = |cause: &str| {
        agent_runtime::Error::refused(unreadable, &[("source", &path), ("cause", cause)])
    };
    let listed = git(
        worktree,
        &[
            "--no-replace-objects",
            "ls-tree",
            "--full-tree",
            base,
            "--",
            name,
        ],
    )
    .map_err(|e| failure(&e.to_string()))?;
    if listed.is_empty() {
        return Ok(None);
    }
    if !(listed.starts_with("100644 blob ") || listed.starts_with("100755 blob ")) {
        return Err(failure("settings are not a regular blob"));
    }
    let output = git_call(
        worktree,
        "policy-blob",
        &["--no-replace-objects", "cat-file", "blob", &path],
    )
    .map_err(|e| failure(&e.to_string()))?;
    if !output.status.success() {
        return Err(failure(&host::stderr_text(&output)));
    }
    let text = String::from_utf8(output.stdout).map_err(|e| failure(&e.to_string()))?;
    if text.starts_with('\u{feff}') || text.contains('\0') {
        return Err(failure("settings contain a byte-order mark or NUL"));
    }
    Ok(Some(text))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the fixed matcher reads Git's NUL-separated paths on stdin"
)]
fn declared_protected(
    settings: &Settings,
    worktree: &Path,
    paths: &[u8],
) -> std::result::Result<Vec<u8>, String> {
    let (base, rung) = protected_policy(settings, worktree).map_err(|e| e.to_string())?;
    let Some(globs) = rung
        .values
        .get("HARNESS_CI_STANDARD_PATHS")
        .filter(|value| !value.is_empty())
    else {
        return Ok(Vec::new());
    };
    // Same whole-path Bash patterns as change-scope. Neither input is shell source.
    let code = r#"
set -efu
shopt -s extglob
globs=($1)
while IFS= read -r -d '' path; do
    for glob in ${globs[@]+"${globs[@]}"}; do
        case "$path" in
            $glob) printf '%s\0' "$path"; break ;;
        esac
    done
done
"#;
    let out = host::run_tagged_fed(
        "artifact",
        "artifact-read",
        Path::new("/bin/bash"),
        "protected-paths",
        &["-p", "-c", code, "artifact", globs],
        Place {
            cwd: None,
            env: &[("BASH_ENV", OsStr::new(""))],
        },
        paths,
        Duration::from_secs(120),
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let mut cause = host::stderr_text(&out);
        if cause.is_empty() {
            cause = format!(
                "match protected paths from {base} in {}: {}",
                worktree.display(),
                out.status
            );
        }
        return Err(cause);
    }
    Ok(out.stdout)
}

/// The commits `from` became through the item record's `rebase_map`, one
/// per recorded rewrite in order, each with the image the chain had just
/// before the first rewrite up to it that folded it ([`proof::folds`]): a
/// push consumes the worktree's temporary map into that record, which then
/// holds every rewrite of the work in order. A dropped commit or a loop ends
/// the chain.
fn rewrites(settings: &Settings, issue: &str, from: &str) -> Result<Vec<(String, Option<String>)>> {
    let path = state::item_path(&settings.state_dir, issue);
    let Some(snapshot) = crate::validate::load(&path)? else {
        return Ok(Vec::new());
    };
    let Some(Value::Object(map)) = snapshot.doc.get("rebase_map") else {
        return Ok(Vec::new());
    };
    let mut chain: Vec<(String, Option<String>)> = Vec::new();
    let mut before: Option<String> = None;
    let mut at = from;
    while let Some(next) = map.get(at).and_then(Value::as_str).filter(|n| sha(n)) {
        if next == from || chain.iter().any(|(seen, _)| seen == next) {
            break;
        }
        let entries = map
            .iter()
            .filter_map(|(old, new)| Some((old.as_str(), new.as_str()?)));
        if before.is_none() && proof::folds(entries, at) {
            before = Some(at.to_owned());
        }
        chain.push((next.to_owned(), before.clone()));
        at = next;
    }
    Ok(chain)
}

/// The commit HEAD contains that `base` became, and, where a fold merged it
/// with later work on the way, the image it had just before that fold.
fn projected_base(
    settings: &Settings,
    issue: &str,
    worktree: &Path,
    base: &str,
) -> Result<Option<(String, Option<String>)>> {
    if ancestor(worktree, base, "HEAD")? {
        return Ok(Some((base.to_owned(), None)));
    }
    let map = git(worktree, &["rev-parse", "--git-path", "kendex-rebase-map"])?;
    let map = PathBuf::from(map);
    let map = if map.is_absolute() {
        map
    } else {
        worktree.join(map)
    };
    let Some(text) = optional_text(&map).map_err(|e| refuse("rebase-map-unreadable", e))? else {
        for (mapped, before) in rewrites(settings, issue, base)? {
            if ancestor(worktree, &mapped, "HEAD")? {
                return Ok(Some((mapped, before)));
            }
        }
        return Ok(None);
    };
    // An unmapped rewrite or a map outside the grammar projects nothing.
    let Ok((mapped, before)) = proof::project_rebase(&text, base) else {
        return Ok(None);
    };
    if sha(&mapped) && ancestor(worktree, &mapped, "HEAD")? {
        Ok(Some((mapped, before)))
    } else {
        Ok(None)
    }
}

enum AdditionRefusal {
    ComparisonFailed,
    Unattributable,
    PolicyUnreadable(String),
}

fn additions(
    settings: &Settings,
    id: &Identity,
    round: &Value,
) -> std::result::Result<Vec<String>, AdditionRefusal> {
    let base = round["base_sha"].as_str().expect("round schema");
    if git(&id.worktree, &["cat-file", "-t", base]).ok().as_deref() != Some("commit") {
        return Err(AdditionRefusal::ComparisonFailed);
    }
    // A fold leaves no commit in HEAD's history where the round began, so
    // the round starts at the base's last image before the fold: the fold's
    // parent can hold a file the branch deleted and the round restored. That
    // image's tree can differ from HEAD by more than the round's work, so a
    // protected addition read from it, with no rename pairing to clear a
    // destination, is not the round's alone.
    let (base, folded) = match projected_base(settings, &id.issue, &id.worktree, base) {
        Ok(Some((_, Some(start)))) => {
            if git(&id.worktree, &["cat-file", "-t", &start])
                .ok()
                .as_deref()
                != Some("commit")
            {
                return Err(AdditionRefusal::ComparisonFailed);
            }
            (start, true)
        }
        Ok(Some((base, None))) => (base, false),
        Ok(None) => return Err(AdditionRefusal::Unattributable),
        Err(_) => return Err(AdditionRefusal::ComparisonFailed),
    };
    let renames = if folded {
        "--no-renames"
    } else {
        "--find-renames"
    };
    let changed = match git_call(
        &id.worktree,
        "git",
        &[
            "diff",
            renames,
            "--diff-filter=A",
            "--name-only",
            "-z",
            &base,
            "HEAD",
        ],
    ) {
        Ok(out) if out.status.success() => out.stdout,
        _ => return Err(AdditionRefusal::ComparisonFailed),
    };
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    let declared = declared_protected(settings, &id.worktree, &changed)
        .map_err(AdditionRefusal::PolicyUnreadable)?;
    let declared: BTreeSet<_> = declared.split(|&byte| byte == 0).collect();
    let authorized: BTreeSet<_> = round["adds"]
        .as_array()
        .expect("round schema")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let unapproved: Vec<_> = changed
        .split(|&byte| byte == 0)
        .filter(|path| !path.is_empty())
        .filter_map(|path| {
            let text = String::from_utf8_lossy(path);
            ((protected(&text) || declared.contains(path)) && !authorized.contains(text.as_ref()))
                .then(|| text.into_owned())
        })
        .collect();
    if folded && !unapproved.is_empty() {
        return Err(AdditionRefusal::Unattributable);
    }
    Ok(unapproved)
}

fn check_answer(
    file: Option<&Path>,
    v: &Value,
    reason: &str,
    warning: Option<&str>,
    hint: Option<String>,
    files: &[String],
) -> Answer {
    let ok = reason == "valid";
    // Every failing check must be one the exception names: a check it does
    // not name keeps the failure a failure.
    let excused = serde_json::from_value::<Exception>(v["exception"].clone())
        .ok()
        .zip(failing_names(v))
        .is_some_and(|(exception, failing)| {
            failing.iter().all(|name| exception.excused.contains(*name))
        });
    let verdict = if ok && (v["validate"] == "pass" || v["validate"] == "no-verdict") {
        "accept"
    } else if ok && excused {
        "accept-excused"
    } else if ok && v["validate"] == "not-run" {
        "no-change"
    } else if ok && v["validate"] == "handed-over" {
        "hand-over"
    } else if reason == "missing" {
        "wait"
    } else {
        "retry"
    };
    let mut value = json!({"ok":ok,"verdict":verdict,"path":file,"reason":reason,"warning":warning,"hint":hint,"files":files});
    for k in [
        "branch",
        "commit",
        "validate",
        "validate_mode",
        "validate_time",
        "validate_note",
        "validate_lanes",
        "validate_selection",
        "validate_class_base",
        "near_ceiling",
        "near_ceiling_error",
        "screenshots",
        "no_change",
        "failing",
        "exception",
    ] {
        let raw = &v[k];
        value[k] = match k {
            "near_ceiling" if raw.is_null() && v.get(k).is_some() => Value::Null,
            "near_ceiling" | "screenshots" => json!(
                raw.as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                    .unwrap_or_default()
            ),
            "validate" | "validate_mode" | "validate_note" | "near_ceiling_error" | "no_change" => {
                raw.as_str().map(|s| json!(s)).unwrap_or(Value::Null)
            }
            "validate_time" => {
                if raw.is_object() {
                    raw.clone()
                } else {
                    Value::Null
                }
            }
            _ => raw.clone(),
        };
    }
    Answer {
        text: value.to_string(),
        value,
        status: i32::from(!ok),
    }
}

fn select_receipt(
    settings: &Settings,
    id: &Identity,
    prospective: Option<&Path>,
) -> Result<(PathBuf, Option<ValidateMode>)> {
    let bare = bare_path(id);
    let rows = stages(settings, &id.issue)?;
    let present = |path: &Path| prospective == Some(path) || fs::symlink_metadata(path).is_ok();
    // The round's runs are its own validate rows, and any other row whose
    // run this round's receipt is keyed to. The writer binds a recorded run
    // by its directory whatever round the row names, and a restack import
    // names none.
    let mut runs = Vec::new();
    for (index, s) in rows.iter().enumerate() {
        let Some(dir) = s
            .run_dir
            .as_deref()
            .filter(|_| s.kind == StageKind::Validate)
        else {
            continue;
        };
        if s.round_id.as_deref() == Some(&id.round_id) {
            runs.push((index, s, keyed_path(id, Path::new(dir))?));
        } else if let Ok(keyed) = keyed_path(id, Path::new(dir))
            && present(&keyed)
        {
            runs.push((index, s, keyed));
        }
    }
    if let Some((_, row, keyed)) = runs
        .into_iter()
        .max_by_key(|(index, s, _)| (s.start, *index))
    {
        let mode = row.proof.as_ref().map(|p| p.mode);
        if mode.is_some() || present(&keyed) || !present(&bare) {
            return Ok((keyed, mode));
        }
        return Ok((bare, None));
    }
    let prefix = format!("dev-return-{}-{}-", id.issue, id.round_id);
    let mut candidates = Vec::new();
    if present(&bare) {
        candidates.push(bare.clone());
    }
    match fs::read_dir(id.worktree.join("tmp")) {
        Ok(entries) => {
            for e in entries {
                let e = e.map_err(|e| refuse("artifact-unreadable", e))?;
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.starts_with(&prefix) && name.ends_with(".json") {
                    candidates.push(e.path());
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(refuse("artifact-unreadable", e)),
    }
    if let Some(path) = prospective
        && !candidates.iter().any(|candidate| candidate == path)
    {
        candidates.push(path.to_owned());
    }
    match candidates.len() {
        0 => Ok((bare, None)),
        1 => Ok((candidates.remove(0), None)),
        _ => Err(refuse("receipt-ambiguous", format!("{candidates:?}"))),
    }
}

/// Whether the round's dev return stands: the receipt `checkpoint_head`
/// reads.
pub(super) fn returned(settings: &Settings, id: &Identity) -> Result<bool> {
    identity(id)?;
    let (file, _) = select_receipt(settings, id, None)?;
    match fs::symlink_metadata(&file) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refuse(
            "checkpoint-receipt",
            format!("{}: {e}", file.display()),
        )),
    }
}

pub(super) fn checkpoint_head(settings: &Settings, id: &Identity) -> Result<String> {
    identity(id)?;
    let (file, _) = select_receipt(settings, id, None)?;
    let receipt = json_file(&file, "checkpoint-receipt")?;
    let commit = receipt["commit"].as_str().filter(|commit| sha(commit));
    if receipt["issue"] != id.issue
        || receipt["round_id"] != id.round_id
        || receipt["kind"] != "fix"
        || !scalars(&receipt)
        || commit.is_none()
    {
        return Err(refuse("checkpoint-receipt", file.display()));
    }
    Ok(commit.expect("validated receipt commit").to_owned())
}

#[allow(
    clippy::disallowed_methods,
    reason = "receipt cost and finding rows are one advisory item update behind the store's compare-and-write lock"
)]
fn record_check(
    settings: &Settings,
    id: &Identity,
    file: &Path,
    receipt: &Value,
    answer: &Answer,
) -> Result<()> {
    let path = state::item_path(&settings.state_dir, &id.issue);
    record::reread(
        || {
            let Some(snapshot) = crate::validate::load(&path)? else {
                return Ok(());
            };
            let mut doc = snapshot.doc.clone();
            if let Some(rows) = doc.get_mut("stages").and_then(Value::as_array_mut) {
                for row in rows {
                    if row["round_id"] == id.round_id && row["kind"] != "validate" {
                        row["kind"] = receipt["kind"].clone();
                    }
                }
            }
            let name = file
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| refuse("artifact-unreadable", file.display()))?;
            let mut batch = json!({"records":[]});
            if let Some(checks) = failing_names(receipt) {
                if checks.contains("") {
                    batch["unknown"] = json!(true);
                } else {
                    batch["records"] = json!(checks.iter().map(|check| json!({"kind":"validation","check":check,"source":{"round_id":id.round_id,"receipt":name,"identity":["receipt",id.round_id,name,check]}})).collect::<Vec<_>>());
                }
            }
            super::store::findings_record_batch(&mut doc, batch, file)?;
            if !answer.value["validate_time"].is_null() {
                let mut rows = doc
                    .get("validate_rounds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let original = format!("dev-return-{}-{}.json", id.issue, id.round_id);
                rows.retain(|r| {
                    r["round_id"] != id.round_id
                        || r["receipt"].as_str().unwrap_or(&original) != name
                });
                let mut row = json!({"round_id":id.round_id,"receipt":name,"kind":receipt["kind"],"mode":receipt["validate_mode"],"seconds":receipt["validate_time"]["seconds"]});
                for (key, field) in [
                    ("lanes", "validate_lanes"),
                    ("selection", "validate_selection"),
                ] {
                    if let Some(value) = receipt.get(field) {
                        row[key] = value.clone();
                    }
                }
                rows.push(row);
                doc.insert("validate_rounds".into(), json!(rows));
            }
            Ok(record::store(&path, &snapshot.doc, &doc, Locking::FLOCK)?)
        },
        Error::key,
    )
}

fn check_evaluate(settings: &Settings, r: &CheckReturn) -> Result<Answer> {
    let id = r.worktree.as_ref().map(|w| Identity {
        worktree: w.clone(),
        issue: r.issue.clone().unwrap_or_default(),
        round_id: r.round_id.clone().unwrap_or_default(),
    });
    if let Some(id) = &id {
        identity(id)?;
    }
    if r.expect_items.is_some() && r.file.is_none() {
        return Err(refuse("file-mode-required", "--expect-items"));
    }
    if let Some(round) = &r.round_id {
        token(round)?;
    }
    let round = if r.expect_items_from_round {
        Some(round_record(id.as_ref().expect("round arguments"))?)
    } else {
        None
    };
    let expected = match (&r.expect_items, &round) {
        (Some(s), None) => Some(
            s.split(',')
                .map(|s| {
                    s.parse::<u64>()
                        .map_err(|_| refuse("invalid-item-numbers", s))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        (None, Some(round)) => Some(
            round["items"]
                .as_array()
                .expect("round schema")
                .iter()
                .map(|i| i["n"].as_u64().expect("round schema"))
                .collect(),
        ),
        _ => None,
    };
    let (file, stage_mode) = match (&r.file, &id) {
        (Some(file), _) => (file.clone(), None),
        (None, Some(id)) => select_receipt(settings, id, None)?,
        _ => return Err(refuse("required", "file or round")),
    };
    let Some(raw) = optional_text(&file)? else {
        return Ok(check_answer(None, &Value::Null, "missing", None, None, &[]));
    };
    let v = serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null);
    let emit = |reason, warning, hint, files: &[String]| {
        check_answer(Some(&file), &v, reason, warning, hint, files)
    };
    if r.round_id.as_ref().is_some_and(|rid| v["round_id"] != *rid)
        || id.as_ref().is_some_and(|id| v["issue"] != id.issue)
        || !scalars(&v)
    {
        return Ok(emit("invalid", None, None, &[]));
    }
    if !v["exception"].is_null() {
        let Ok(cited) = serde_json::from_value::<Exception>(v["exception"].clone()) else {
            return Ok(emit("invalid", None, None, &[]));
        };
        let issue = v["issue"].as_str().expect("receipt schema");
        let round_id = v["round_id"].as_str().expect("receipt schema");
        if round_stage(settings, issue, round_id)?.and_then(|s| s.exception) != Some(cited) {
            return Ok(emit("exception_unbegun", None, None, &[]));
        }
    }
    if id.is_some() && v["kind"] == "fix" && round.is_none() {
        return Err(refuse("expected-round-required", file.display()));
    }
    // A run no stage admitted keeps the mode its start recorded: a foreground
    // record cannot record ci, and an ad-hoc start records it only where the
    // CI admission took the change, so the check does not answer that again.
    if round.is_some()
        && v["kind"] == "fix"
        && let (Some(wanted), Some(recorded)) = (stage_mode, v["validate_mode"].as_str())
        && mode(recorded)? != wanted
    {
        return Ok(emit("mode_mismatch", None, None, &[]));
    }
    let repo = id.as_ref().map(|id| id.worktree.clone()).or_else(|| {
        file.parent()
            .filter(|p| p.file_name().is_some_and(|n| n == "tmp"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    });
    let Some(repo) = repo else {
        return Ok(emit("commit_unverifiable", None, None, &[]));
    };
    if git(&repo, &["rev-parse", "--show-toplevel"])
        .ok()
        .and_then(|p| fs::canonicalize(p).ok())
        != fs::canonicalize(&repo).ok()
    {
        return Ok(emit("commit_unverifiable", None, None, &[]));
    }
    let commit = v["commit"].as_str().expect("receipt schema");
    if !commit.bytes().all(|b| b.is_ascii_hexdigit())
        || git(&repo, &["cat-file", "-t", commit]).ok().as_deref() != Some("commit")
    {
        return Ok(emit("commit_unresolvable", None, None, &[]));
    }
    if v["validate_mode"] == "ci" && commit != git(&repo, &["rev-parse", "HEAD"])? {
        return Ok(emit("ci_head_mismatch", None, None, &[]));
    }
    // A no-change answer ends the item, so it holds only at the HEAD the
    // round left unmoved.
    if v["validate"] == "not-run" && commit != git(&repo, &["rev-parse", "HEAD"])? {
        return Ok(emit("head_moved", None, None, &[]));
    }
    if let Some(head) = round
        .as_ref()
        .and_then(|round| round["validation_only"]["head"].as_str())
        && (commit != head || git(&repo, &["rev-parse", "HEAD"])? != head)
    {
        return Ok(emit("head_moved", None, None, &[]));
    }
    let warning = if ancestor(&repo, commit, "HEAD")? {
        None
    } else {
        Some("commit_unreachable")
    };
    let policy_failure = if let Some(round) = &round {
        match additions(settings, id.as_ref().expect("round arguments"), round) {
            Err(AdditionRefusal::ComparisonFailed) => {
                return Ok(emit("comparison_failed", None, None, &[]));
            }
            Err(AdditionRefusal::Unattributable) => {
                return Ok(emit("additions_unattributable", None, None, &[]));
            }
            Err(AdditionRefusal::PolicyUnreadable(cause)) => Some(cause),
            Ok(files) if !files.is_empty() => {
                return Ok(emit("unapproved_additions", None, None, &files));
            }
            Ok(_) => None,
        }
    } else {
        None
    };
    let needs_items = expected.is_some() || v["kind"] == "fix" || v["bundled"] == true;
    let actual = v["items"]
        .as_array()
        .map(|i| {
            i.iter()
                .filter_map(|i| i["n"].as_u64())
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    if needs_items
        && (!unique_numbers(&v["items"], false)
            || expected
                .as_ref()
                .is_some_and(|e| actual != e.iter().copied().collect()))
    {
        let hint = expected
            .as_ref()
            .filter(|e| {
                round.is_none() && e.len() == 1 && e[0] > 1 && actual == (1..=e[0]).collect()
            })
            .map(|_| "--expect-items takes item numbers, not a count".to_owned());
        return Ok(emit("incomplete", None, hint, &[]));
    }
    // Recovery can settle an incomplete receipt even while policy is unreadable.
    if let Some(cause) = policy_failure {
        return Ok(emit("protected_paths_unreadable", None, Some(cause), &[]));
    }
    Ok(emit("valid", warning, None, &[]))
}

pub fn resume(settings: &Settings, r: &ResumeReturn) -> Result<Answer> {
    let emit = |value: Value| Answer {
        text: value.to_string(),
        value,
        status: 0,
    };
    let delegate = || emit(json!({"action": "delegate"}));
    let path = state::item_path(&settings.state_dir, &r.issue);
    let Some(snapshot) = crate::validate::load(&path)? else {
        return Ok(delegate());
    };
    if snapshot.doc.get("tier") != Some(&json!("standard")) {
        return Ok(delegate());
    }
    let item = snapshot.view::<ItemState>(&path)?;
    let Some((_, stage)) = item
        .accepted_dev()
        .filter(|(_, s)| s.tier.as_deref() == Some("small"))
    else {
        return Ok(delegate());
    };
    let verdict = if stage.outcome == Some(StageOutcome::PassExcused) {
        "accept-excused"
    } else {
        "accept"
    };
    let checked = check_evaluate(
        settings,
        &CheckReturn {
            file: None,
            worktree: Some(r.worktree.clone()),
            issue: Some(r.issue.clone()),
            round_id: stage.round_id.clone(),
            expect_items: None,
            expect_items_from_round: stage.kind == StageKind::Fix,
            wait: 0,
            interval: 1,
        },
    )?
    .value;
    if checked["reason"] == "protected_paths_unreadable" {
        return Err(refuse(
            "protected_paths_unreadable",
            checked["hint"].as_str().expect("policy read cause"),
        ));
    }
    if checked["verdict"] != verdict
        || checked["branch"] != git(&r.worktree, &["branch", "--show-current"])?
        || checked["branch"].as_str() != snapshot.doc.get("branch").and_then(Value::as_str)
        || checked["commit"] != git(&r.worktree, &["rev-parse", "HEAD"])?
        || !git(&r.worktree, &["status", "--porcelain"])?.is_empty()
    {
        return Ok(delegate());
    }
    Ok(emit(
        json!({"action": "continue", "round_id": stage.round_id,
        "outcome": stage.outcome, "receipt": checked}),
    ))
}

fn check_once(settings: &Settings, r: &CheckReturn) -> Result<Answer> {
    let mut answer = check_evaluate(settings, r)?;
    if answer.value["reason"] != "missing"
        && answer.value["reason"] != "invalid"
        && let (Some(worktree), Some(issue), Some(round), Some(path)) = (
            &r.worktree,
            &r.issue,
            &r.round_id,
            answer.value["path"].as_str(),
        )
    {
        let id = Identity {
            worktree: worktree.clone(),
            issue: issue.clone(),
            round_id: round.clone(),
        };
        let path = PathBuf::from(path);
        let value = json_file(&path, "artifact-unreadable")?;
        if let Err(error) = record_check(settings, &id, &path, &value, &answer) {
            answer.value["record_warning"] = json!(error.to_string());
            answer.text = answer.value.to_string();
        }
    }
    Ok(answer)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the receipt wait owns its one injected deadline and bounded polls"
)]
pub fn check(settings: &Settings, r: &CheckReturn, clock: &dyn Clock) -> Result<Answer> {
    let began = clock.now();
    loop {
        let answer = check_once(settings, r)?;
        let elapsed = clock.now().duration_since(began).as_secs();
        if answer.value["verdict"] != "wait" || elapsed >= r.wait {
            return Ok(answer);
        }
        clock.sleep(Duration::from_secs(r.interval.min(r.wait - elapsed)));
    }
}

fn transcript_report(raw: &str, round: &str) -> Option<String> {
    let marker = format!("Round ID: {round}");
    let mut entered = false;
    let mut sent = None;
    let mut said = None;
    for line in raw.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let turn = line
            .get("message")
            .or_else(|| line.get("payload"))
            .unwrap_or(&Value::Null);
        let content = |v: &Value| -> String {
            if let Some(s) = v.as_str() {
                return s.to_owned();
            }
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter(|v| {
                            ["text", "input_text", "output_text"]
                                .iter()
                                .any(|t| v["type"] == *t)
                        })
                        .filter_map(|v| v["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default()
        };
        let user = if turn["role"] == "user" {
            Some(content(&turn["content"]))
        } else if turn["type"] == "user_message" {
            Some(content(&turn["message"]))
        } else {
            None
        };
        if let Some(user) = user
            && user.match_indices(&marker).any(|(i, _)| {
                user[i + marker.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && !"._-".contains(c))
            })
        {
            entered = true;
            sent = None;
            said = None;
        }
        if !entered {
            continue;
        }
        if turn["role"] == "assistant" {
            if let Some(parts) = turn["content"].as_array() {
                for part in parts {
                    if part["type"] == "tool_use" && part["name"] == "SendMessage" {
                        if let Some(s) = part["input"]["message"].as_str().filter(|s| nonempty(s)) {
                            sent = Some(s.to_owned());
                        }
                    } else if ["text", "output_text"].iter().any(|t| part["type"] == *t)
                        && let Some(s) = part["text"].as_str().filter(|s| nonempty(s))
                    {
                        said = Some(s.to_owned());
                    }
                }
            }
        } else if turn["type"] == "function_call"
            && turn["name"] == "send_input"
            && let Some(args) = turn["arguments"]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            && let Some(s) = args["message"].as_str().filter(|s| nonempty(s))
        {
            sent = Some(s.to_owned());
        }
    }
    sent.or(said)
}

fn report_field<'a>(report: &'a str, key: &str) -> Option<&'a str> {
    report
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix(key)
                .and_then(|s| s.strip_prefix(':'))
                .map(str::trim)
        })
        .next_back()
}

fn recovery_answer(state: &str, round: &str, from: &str, reason: &str) -> Answer {
    let text = match state {
        "exhausted" => format!("{ROUND}: exhausted round-id={round} reason={reason}"),
        "redelegate" => {
            format!("{ROUND}: redelegate round-id={round} from={from} reason={reason}")
        }
        _ => unreachable!("a replacement is redelegated or exhausted"),
    };
    Answer {
        value: json!({"state":state,"round_id":round,"from":from,"reason":reason}),
        text,
        status: if state == "exhausted" { 1 } else { 3 },
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the replacement token, its stage and its recovery allowance are one locked item update"
)]
fn redelegate(settings: &Settings, r: &RecoverRound, reason: &str, env: &Env) -> Result<Answer> {
    let path = state::item_path(&settings.state_dir, &r.id.issue);
    record::reread(
        || {
            let snapshot = crate::validate::load(&path)?.ok_or_else(|| {
                Error::Runtime(agent_runtime::Error::RecordMissing { path: path.clone() })
            })?;
            let mut doc = snapshot.doc.clone();
            if let Some(previous) = doc.get("round_recovery")
                && previous["from"] == r.id.round_id
            {
                return Ok(recovery_answer(
                    "redelegate",
                    previous["to"]
                        .as_str()
                        .ok_or_else(|| refuse("state-failed", "round_recovery.to"))?,
                    &r.id.round_id,
                    previous["reason"].as_str().unwrap_or(reason),
                ));
            }
            if !r.directive_unconfirmed
                && doc
                    .get("recovery_round_id")
                    .is_some_and(|v| *v == r.id.round_id)
            {
                return Ok(recovery_answer(
                    "exhausted",
                    &r.id.round_id,
                    &r.id.round_id,
                    reason,
                ));
            }
            if doc.get("dev_round_id").is_some_and(|v| *v != r.id.round_id) {
                return Err(refuse("round-superseded", &r.id.round_id));
            }
            // The replacement is the same delegation and inherits the
            // checkpoint base even if the interrupted attempt committed.
            let replaced = snapshot
                .view::<ItemState>(&path)?
                .stages
                .into_iter()
                .find(|s| {
                    s.kind != StageKind::Validate && s.round_id.as_deref() == Some(&r.id.round_id)
                });
            let begun = super::item::begin_round(
                &path,
                &mut doc,
                &super::BeginRound {
                    kind: super::RoundKind::Dev,
                    body_revision: None,
                    group: replaced.as_ref().and_then(|s| s.group),
                    checkpoint_base: replaced.as_ref().and_then(|s| s.checkpoint_base.clone()),
                    exception: replaced.and_then(|s| s.exception),
                },
                env,
            )?;
            if !r.directive_unconfirmed {
                doc.insert("recovery_round_id".into(), json!(begun.round_id));
            }
            doc.insert(
                "round_recovery".into(),
                json!({"from":r.id.round_id,"to":begun.round_id,"reason":reason}),
            );
            record::store(&path, &snapshot.doc, &doc, Locking::FLOCK)?;
            Ok(recovery_answer(
                "redelegate",
                &begun.round_id,
                &r.id.round_id,
                reason,
            ))
        },
        Error::key,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "recovery asks the validation owner to reconcile or stop the round's recorded runs before replacing it"
)]
fn reconcile_recovery(settings: &Settings, r: &RecoverRound, env: &Env) -> Result<Option<Answer>> {
    let path = state::item_path(&settings.state_dir, &r.id.issue);
    let rows = stages(settings, &r.id.issue)?;
    if r.directive_unconfirmed {
        // The stops' owed notices go through the fleet's mailbox.
        let reach = crate::effects::fleet_mailbox(settings);
        stop_worktree_runs(settings, &reach, &r.id.issue, &r.id.worktree, env)?;
        for row in rows
            .iter()
            .filter(|s| s.kind == StageKind::Validate && s.end.is_none() && s.job.is_some())
        {
            let dir = row
                .run_dir
                .as_deref()
                .ok_or_else(|| refuse("stop-failed", "started run has no directory"))?;
            let stopped = crate::validate::run::stop(
                settings,
                &reach,
                Some(&r.id.issue),
                dir,
                env,
                Locking::FLOCK,
            )?;
            if stopped.job != crate::validate::run::JobState::Gone {
                return Err(refuse("stop-failed", dir));
            }
        }
        return Ok(None);
    }
    if rows
        .iter()
        .any(|s| s.kind != StageKind::Validate && s.round_id.as_deref() == Some(&r.id.round_id))
    {
        let result = super::apply(
            &path,
            &super::Request::ReconcileRound(super::ReconcileRound {
                round_id: r.id.round_id.clone(),
            }),
            env,
            Locking::FLOCK,
        )?;
        if let super::Report::ReconcileRound(result) = result.report {
            for run in result.runs {
                match run.state {
                    super::RunState::Live { .. } | super::RunState::LiveUnit { .. } => {
                        return Ok(Some(Answer {
                            value: json!({"state":"round-live","run_dir":run.run_dir}),
                            text: format!("{ROUND}: round-live run-dir={}", run.run_dir),
                            status: 4,
                        }));
                    }
                    super::RunState::Unreadable { cause } => {
                        return Err(refuse("run-unreadable", cause));
                    }
                    super::RunState::Closed { .. } => {}
                }
            }
        }
    }
    Ok(None)
}

fn recovery_run(settings: &Settings, id: &Identity) -> Result<Option<(PathBuf, Run)>> {
    let rows = stages(settings, &id.issue)?;
    let mut runs: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.kind == StageKind::Validate && s.round_id.as_deref() == Some(&id.round_id)
        })
        .filter_map(|(i, s)| {
            s.run_dir
                .as_ref()
                .map(|dir| (s.start, i, PathBuf::from(dir)))
        })
        .collect();
    if runs.is_empty() {
        match fs::read_dir(id.worktree.join("tmp")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|e| refuse("run-unreadable", e))?;
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|s| s.starts_with("dev-validate-"))
                        && entry
                            .file_type()
                            .map_err(|e| refuse("run-unreadable", e))?
                            .is_dir()
                    {
                        let run = run_record(&entry.path())?;
                        let target = git(&id.worktree, &["rev-parse", "HEAD^{tree}"])?;
                        if run_tree(id, &run).is_ok_and(|tree| tree == target) {
                            runs.push((run.start, 0, entry.path()));
                        }
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(refuse("run-unreadable", e)),
        }
    }
    runs.sort();
    runs.pop()
        .map(|(_, _, dir)| run_record(&dir).map(|run| (dir, run)))
        .transpose()
}

/// The worktree's unfinished runs ended by the validation entry's
/// `--stop --worktree` stop, before a replacement round is minted. The
/// started jobs of the item's own open stages are its stage loop's.
fn stop_worktree_runs(
    settings: &Settings,
    reach: &agent_runtime::effects::Reach,
    issue: &str,
    worktree: &Path,
    env: &Env,
) -> Result<()> {
    crate::validate::run::stop_worktree(settings, reach, worktree, Some(issue), env, Locking::FLOCK)
        .map(|_| ())
        .map_err(|e| refuse("stop-failed", e))
}

pub fn recover(settings: &Settings, r: &RecoverRound, env: &Env) -> Result<Answer> {
    identity(&r.id)?;
    if let Some(file) = &r.transcript {
        let _ = text(file, "transcript-unreadable")?;
    }
    if let Some(answer) = reconcile_recovery(settings, r, env)? {
        return Ok(answer);
    }
    if r.directive_unconfirmed {
        return redelegate(settings, r, "directive-unconfirmed", env);
    }
    let Some(file) = &r.transcript else {
        return redelegate(settings, r, "no-transcript", env);
    };
    let Some(mut report) = transcript_report(&text(file, "transcript-unreadable")?, &r.id.round_id)
    else {
        return redelegate(settings, r, "no-report", env);
    };
    let validate = report_field(&report, "Validate").unwrap_or_default();
    let (validate, note) = if let Some(note) = validate
        .strip_prefix("no-verdict:")
        .map(str::trim)
        .filter(|s| nonempty(s))
    {
        ("no-verdict".to_owned(), Some(note.to_owned()))
    } else if validate == "pass" || validate.starts_with("FAILING:") {
        (validate.to_owned(), None)
    } else {
        return redelegate(
            settings,
            r,
            if validate.starts_with("no-verdict") {
                "validate-unproven"
            } else {
                "unparsed"
            },
            env,
        );
    };
    let head = git(&r.id.worktree, &["rev-parse", "HEAD"])?;
    let fix = fs::symlink_metadata(round_path(&r.id)).is_ok();
    let mut items = Vec::new();
    let mut qa = Vec::new();
    let branch;
    if fix {
        let round = round_record(&r.id)?;
        branch = git(&r.id.worktree, &["branch", "--show-current"])?;
        for line in report.lines() {
            let columns: Vec<_> = line.trim().split('|').map(str::trim).collect();
            if columns.len() == 5
                && columns[0].is_empty()
                && columns[4].is_empty()
                && columns[1].parse::<u64>().is_ok()
                && ["Applied", "Skipped", "Blocked"].contains(&columns[2])
                && nonempty(columns[3])
            {
                items.extend(columns[1..4].iter().map(|s| (*s).to_owned()));
            }
        }
        if items.is_empty() {
            return redelegate(settings, r, "unparsed", env);
        }
        let base = round["base_sha"].as_str().expect("round schema");
        let Some(commits) = report_field(&report, "Commits").filter(|s| nonempty(s)) else {
            return redelegate(settings, r, "unparsed", env);
        };
        let mut at_head = false;
        if commits == "none" {
            at_head = head == round["validation_only"]["head"].as_str().unwrap_or(base);
        } else {
            for commit in commits
                .split([',', ' ', '\t'])
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_matches('`'))
            {
                if !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return redelegate(settings, r, "commit-mismatch", env);
                }
                let resolved = match git(
                    &r.id.worktree,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("{commit}^{{commit}}"),
                    ],
                ) {
                    Ok(s) => s,
                    Err(_) => return redelegate(settings, r, "commit-mismatch", env),
                };
                if resolved == base
                    || !ancestor(&r.id.worktree, base, &resolved)?
                    || !ancestor(&r.id.worktree, &resolved, &head)?
                {
                    return redelegate(settings, r, "commit-mismatch", env);
                }
                at_head |= resolved == head;
            }
        }
        if !at_head {
            return redelegate(settings, r, "commit-mismatch", env);
        }
    } else {
        branch = report_field(&report, "Branch")
            .unwrap_or_default()
            .to_owned();
        let commit = report_field(&report, "Commit")
            .unwrap_or_default()
            .trim_matches('`');
        let Some(labels) = report_field(&report, "QA").filter(|s| nonempty(s)) else {
            return redelegate(settings, r, "unparsed", env);
        };
        if branch.is_empty() || commit.is_empty() {
            return redelegate(settings, r, "unparsed", env);
        }
        if !commit.bytes().all(|b| b.is_ascii_hexdigit())
            || git(
                &r.id.worktree,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{commit}^{{commit}}"),
                ],
            )
            .ok()
            .as_deref()
                != Some(head.as_str())
        {
            return redelegate(settings, r, "commit-mismatch", env);
        }
        if labels != "none" {
            qa = labels
                .split([',', ' ', '\t'])
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }
    // A verdict's receipt cites a run, which `write` alone judges; a round
    // that left none has nothing to cite.
    let run = recovery_run(settings, &r.id)?;
    if !validate.starts_with("FAILING:") && run.is_none() {
        return redelegate(settings, r, "validate-unproven", env);
    }
    if let Some(rule) =
        report_field(&report, "Proposed rule").filter(|s| nonempty(s) && *s != "none")
    {
        let suffix = format!("\n\n### Proposed Rules\n\n- {rule}\n");
        report.push_str(&suffix);
    }
    let report_path = r.id.worktree.join(format!(
        "tmp/round-recovered-{}-{}.md",
        r.id.issue, r.id.round_id
    ));
    write_report(&report_path, &report)?;
    let receipt = WriteReturn {
        id: Identity {
            worktree: r.id.worktree.clone(),
            issue: r.id.issue.clone(),
            round_id: r.id.round_id.clone(),
        },
        kind: if fix { "fix" } else { "implement" }.into(),
        branch,
        commit: head,
        validate,
        failing: Vec::new(),
        validate_note: note,
        validate_run_dir: run.map(|(dir, _)| dir),
        validate_record: None,
        summary: None,
        summary_file: None,
        recovered_text: Some(report_path),
        qa_label: qa,
        label: Vec::new(),
        no_labels: false,
        screenshot: Vec::new(),
        near_ceiling_base: None,
        bundled: false,
        no_summary: true,
        item: items,
        no_change: None,
        exception_file: None,
    };
    let artifact = match write(settings, &receipt) {
        Ok(answer) => PathBuf::from(answer.text),
        // The writer's refusals that the cited run does not back the
        // receipt: a replacement round validates the commit again.
        Err(Error::Artifact {
            key:
                "validate-disagrees" | "timing-unreadable" | "ci-contents-mismatch" | "run-off-round",
            ..
        }) => return redelegate(settings, r, "validate-unproven", env),
        Err(Error::Artifact {
            key: "labels-undeclared" | "mac-run-missing",
            ..
        }) => return redelegate(settings, r, "mac-run-unproven", env),
        Err(Error::Artifact {
            key: "missing-items" | "invalid-items",
            ..
        }) => return redelegate(settings, r, "unparsed", env),
        Err(error) => return Err(error),
    };
    let answer = check_once(
        settings,
        &CheckReturn {
            file: None,
            worktree: Some(r.id.worktree.clone()),
            issue: Some(r.id.issue.clone()),
            round_id: Some(r.id.round_id.clone()),
            expect_items: None,
            expect_items_from_round: fix,
            wait: 0,
            interval: 1,
        },
    )?;
    if answer.value["reason"] == "invalid" || answer.value["reason"] == "incomplete" {
        remove_unparsed(&artifact)?;
        return redelegate(settings, r, "unparsed", env);
    }
    Ok(Answer {
        value: json!({"state":"recovered","artifact":artifact}),
        text: format!("{ROUND}: recovered artifact={}", artifact.display()),
        status: 0,
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the extracted report is an atomic artifact beside the receipt that consumes it"
)]
fn write_report(path: &Path, report: &str) -> Result<()> {
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| refuse("artifact-write", path.display()))?,
    )
    .map_err(|e| refuse("artifact-write", e))?;
    let scratch = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&scratch)
        .map_err(|e| refuse("artifact-write", e))?;
    let result = file
        .write_all(report.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&scratch, path));
    if let Err(e) = fs::remove_file(&scratch)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(refuse("artifact-cleanup", e));
    }
    result.map_err(|e| refuse("artifact-write", e))
}

#[allow(
    clippy::disallowed_methods,
    reason = "recovery removes only the receipt its own write produced when its report cannot close the delegated items"
)]
fn remove_unparsed(path: &Path) -> Result<()> {
    fs::remove_file(path).map_err(|e| refuse("artifact-write", e))
}
