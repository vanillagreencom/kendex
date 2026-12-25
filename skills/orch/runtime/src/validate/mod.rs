//! Validation admission, mode resolution and run records.

pub mod entry;
pub mod files;
pub mod run;

use agent_runtime::record::{self, Locking};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host::{self, Place};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::ops::validate::{
    RecordEnd, RecordLaunch, RecordRefusal, RecordStart, SettleRound, Validate, Validated,
};
use crate::ops::{self, Report, Request, RunState};
use crate::settings::Settings;
use crate::state::{
    self, ItemState, Proof, Reused, Stage, StageKind, StageOutcome, ValidateJob, ValidateMode,
};
use crate::verify::Gh;
use agent_runtime::effects::job::Launch;
use agent_runtime::journal::Env;

/// The poll interval a start records when the caller names none.
pub const POLL_DEFAULT: u64 = 30;
/// The seconds between a stop's SIGTERM and its SIGKILL, the job
/// launcher's grace.
pub const KILL_GRACE: u64 = 10;
/// How long a run may show no work before its executor ends it as stalled:
/// ten times the longest quiet stretch measured over this repository's own
/// full and range validation, in whole minutes. A working run is never
/// ended, whatever its length.
pub const QUIET_SECS: u64 = 660;
/// How long a git read, a classifier read or a sibling script may take.
const READ_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the selector's preview may take.
const SELECTION_TIMEOUT: Duration = Duration::from_secs(600);
/// The run directory's name prefix.
const RUN_DIR_PREFIX: &str = "dev-validate-";
/// The run inventory the lane facts and the report read.
const RUN_INDEX: &str = "validation-runs";
pub(super) const MERGE_GROUP_CONTEXT_FILE: &str = "merge-group-context.json";
pub(super) const EXCUSED_FILE: &str = "excused";
pub(super) const MERGE_GROUP_CONTEXT_ENV: &str = "DEV_VALIDATE_MERGE_GROUP_CONTEXT";

/// The directory of run `id` in `worktree`: the start that runs it and a
/// wait that follows it from before it starts read the one path.
pub fn run_dir_of(worktree: &Path, id: &str) -> PathBuf {
    worktree.join("tmp").join(format!("{RUN_DIR_PREFIX}{id}"))
}

/// What the caller asks for.
#[derive(Debug, Clone)]
pub struct StartRequest {
    /// The item and round the run is for; or `run_dir`, the admitted
    /// directory a forward names, which the item is found by.
    pub item: Option<String>,
    pub round: Option<String>,
    pub run_dir: Option<String>,
    /// The base commit of a fix round; none for an implement round.
    pub base: Option<String>,
    pub mode: Option<ValidateMode>,
    pub cause: Option<String>,
    pub caller: String,
    pub poll: u64,
    /// Run the command whatever earlier row would answer it.
    pub fresh: bool,
    pub foreground: bool,
    pub reproduce: bool,
    pub restack: bool,
    pub restack_conflict: bool,
}

#[derive(Clone, Copy)]
enum StartPurpose<'a> {
    Round,
    FinalPublication {
        head: &'a str,
        target: Option<&'a str>,
    },
}

const FINAL_PUBLICATION: &str = "final-publication";

/// The start's reply: the fields of the `state=started` line, the
/// mode that resolved, and the job the launcher answered for, or the
/// outcome a run that ran nothing closed with.
#[derive(Debug, Clone, Serialize)]
pub struct StartReply {
    pub item: String,
    pub round_id: String,
    pub run_id: String,
    pub run_dir: String,
    pub log: String,
    pub sentinel: String,
    pub poll_secs: u64,
    pub class: String,
    pub docs_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_fallback: Option<String>,
    pub mode: ValidateMode,
    pub base: String,
    /// The `state=started` line, byte for byte as printed.
    pub started_line: String,
    pub launched: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<ValidateJob>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<StageOutcome>,
}

/// The one store write of this module: every transition goes through the
/// dispatcher, which the compiler boundary names.
#[allow(
    clippy::disallowed_methods,
    reason = "the validation start's transitions: the proof and the job on the stage, the launcher's answer, the close of a run that ran nothing"
)]
fn apply(path: &Path, request: Validate, env: &Env, locking: Locking) -> Result<Validated> {
    let applied = ops::apply(path, &Request::Validate(request), env, locking)?;
    match applied.report {
        Report::Validate(v) => Ok(*v),
        other => unreachable!("a validate request reports its step, not {other:?}"),
    }
}

/// The one read of a state file here, which the compiler boundary names.
#[allow(
    clippy::disallowed_methods,
    reason = "the validation start's one read of the item record before its transitions, and the item lookup by run directory"
)]
pub(crate) fn load(path: &Path) -> Result<Option<state::Snapshot>> {
    state::load(path)
}

/// `DEV_VALIDATE_TEXT_CMD` as the docs mode reads it: a blank value
/// declares no command.
pub(crate) fn text_cmd(settings: &crate::settings::ValidateSettings) -> Option<String> {
    settings.text_cmd.clone().filter(|c| !c.trim().is_empty())
}

/// The item whose admitted run stands under `run_dir`: the state files of
/// the directory are read for a validate stage naming it. The forwards,
/// the start's and the stop's, name the directory alone.
pub(crate) fn item_of_run_dir(state_dir: &Path, run_dir: &str) -> Result<(String, String)> {
    let (item, stage) = admitted_stage(state_dir, run_dir)?;
    Ok((item, stage.round_id.unwrap_or_default()))
}

/// The item and the validate stage that admitted the run under `run_dir`,
/// or `run-unadmitted` where no stage names it.
pub(crate) fn admitted_stage(state_dir: &Path, run_dir: &str) -> Result<(String, Stage)> {
    // A state directory that does not stand holds no item, so nothing
    // admitted the run; any other failed read is no answer.
    let entries = match fs::read_dir(state::items_dir(state_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(Error::RunUnadmitted {
                run_dir: run_dir.to_owned(),
            });
        }
        Err(e) => {
            return Err(Error::ValidateUnreadable {
                read: "state-dir",
                cause: e.to_string(),
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::ValidateUnreadable {
            read: "state-dir",
            cause: e.to_string(),
        })?;
        let name = entry.file_name();
        let Some(item) = name.to_str() else {
            continue;
        };
        let path = state::item_path(state_dir, item);
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || state::Kind::of_path(&path) != state::Kind::Item
        {
            continue;
        }
        let Some(snapshot) = load(&path)? else {
            continue;
        };
        let stages = snapshot.view::<ItemState>(&path)?.stages;
        if let Some(stage) = stages
            .into_iter()
            .find(|s| s.kind == StageKind::Validate && s.run_dir.as_deref() == Some(run_dir))
        {
            return Ok((item.to_owned(), stage));
        }
    }
    Err(Error::RunUnadmitted {
        run_dir: run_dir.to_owned(),
    })
}

// --- The reads: git, the classifier, the sibling scripts, gh ------------------------

/// One program run in the worktree through the one runner: its stdout on
/// success, `None` on a non-zero exit, its stderr appended to `log` either
/// way, an error where it could not run at all.
#[allow(
    clippy::disallowed_methods,
    reason = "the validation start's reads of the worktree: git, the classifier, the sibling scripts and gh, each a read before the record and never an effect on a lane or a controller"
)]
fn run_in(
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    timeout: Duration,
    log: &mut String,
) -> Result<Option<String>> {
    match host::run_tagged_in(
        "validate", program, executable, operation, args, place, timeout,
    ) {
        Ok(out) => {
            // The stderr travels on the log either way: the classifier's
            // records ride on it.
            let err = host::stderr_text(&out);
            if !err.is_empty() {
                log.push_str(&err);
                log.push('\n');
            }
            Ok(out.status.success().then(|| host::stdout_text(&out)))
        }
        Err(e) => Err(Error::ValidateUnreadable {
            read: operation,
            cause: e.to_string(),
        }),
    }
}

/// Where a read runs: the worktree, with `env` added.
fn at<'a>(worktree: &'a Path, env: &'a [(&'a str, &'a OsStr)]) -> Place<'a> {
    Place {
        cwd: Some(worktree),
        env,
    }
}

pub(crate) fn git(
    worktree: &Path,
    operation: &'static str,
    args: &[&str],
    log: &mut String,
) -> Result<Option<String>> {
    run_in(
        "git",
        Path::new("git"),
        operation,
        args,
        at(worktree, &[]),
        READ_TIMEOUT,
        log,
    )
}

fn git_objects(worktree: &Path, log: &mut String) -> Result<Option<String>> {
    git(
        worktree,
        "git-path-objects",
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        log,
    )
}

/// What the snapshot and the two classifier reads of it found.
#[derive(Debug, Clone, Default)]
struct Classified {
    class: String,
    docs_only: bool,
    paths: Vec<String>,
    paths_read: bool,
    empty_diff: bool,
    fallback: Option<String>,
    tree: String,
    base: Option<String>,
    /// The named landing branch when classification resolved its default.
    landing_branch: Option<String>,
    measured: bool,
    /// The word of the classifier's last `queue-only:` line: `None` where
    /// it printed none or another word. Only `false` proves pull-request CI
    /// covers the work.
    queue_only: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct MergeGroupContext {
    version: u8,
    pub(super) base: String,
    pub(super) tree: String,
    pub(super) paths: Vec<String>,
    pub(super) change_class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purpose: Option<SelectorPurpose>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum SelectorPurpose {
    FinalPublication,
}

fn full_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl MergeGroupContext {
    fn from_class(class: &Classified) -> std::result::Result<Self, String> {
        if let Some(cause) = &class.fallback {
            return Err(format!("classification {cause}"));
        }
        let base = class
            .base
            .as_ref()
            .filter(|base| full_object_id(base))
            .ok_or("comparison base missing")?;
        if !class.paths_read || (class.paths.is_empty() && !class.empty_diff) {
            return Err("changed paths unreadable".to_owned());
        }
        let context = Self {
            version: 1,
            base: base.clone(),
            tree: class.tree.clone(),
            paths: class.paths.clone(),
            change_class: class.class.clone(),
            purpose: None,
        };
        context.check()?;
        Ok(context)
    }

    fn check(&self) -> std::result::Result<(), &'static str> {
        if self.version != 1
            || !full_object_id(&self.base)
            || !full_object_id(&self.tree)
            || !matches!(
                self.change_class.as_str(),
                "render" | "trivial" | "micro" | "small" | "standard"
            )
        {
            return Err("invalid version, object ID or change class");
        }
        let mut paths = std::collections::HashSet::new();
        if self.paths.iter().any(|path| {
            path.starts_with('"')
                || path.contains(['\0', '\r', '\n'])
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
                || !paths.insert(path)
        }) {
            return Err("changed paths are quoted, duplicate or not repository-relative");
        }
        Ok(())
    }

    pub(super) fn read(path: &Path) -> std::result::Result<Self, String> {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let context: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        context.check()?;
        Ok(context)
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the selector preview reads the captured context from the classification's private scratch directory"
    )]
    fn prepare_preview(self, path: &Path) -> std::result::Result<Self, String> {
        let bytes = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
        fs::write(path, bytes).map_err(|e| e.to_string())?;
        Ok(self)
    }
}

/// The scratch directory a classification writes its objects, index and
/// paths into: removed with the start.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    #[allow(
        clippy::disallowed_methods,
        reason = "the classification's scratch store, a private object directory beside a copied index for snapshot classification; removed when the start ends"
    )]
    pub(crate) fn new(env: &Env) -> Result<Scratch> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let parent = std::path::absolute(std::env::temp_dir())
            .map_err(|e| files::unreadable("scratch", e))?;
        let dir = parent.join(format!(
            "orch-validate-{}-{}-{}",
            std::process::id(),
            env.nonce,
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&dir).map_err(|e| Error::ValidateUnreadable {
            read: "scratch",
            cause: e.to_string(),
        })?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    #[allow(
        clippy::disallowed_methods,
        reason = "the scratch store's removal when the start ends"
    )]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The script `name`, relative to the orch scripts directory.
fn sibling(settings: &Settings, name: &str) -> PathBuf {
    crate::watch::overseer::scripts_dir(&settings.roots.project).join(name)
}

fn group_leader(settings: &Settings) -> PathBuf {
    sibling(settings, "../../github/scripts/lib/group-leader.sh")
}

/// The classifier: harness-ci's wrapper where that sibling is installed,
/// else change-scope's own.
fn classifier(settings: &Settings) -> (PathBuf, Vec<&'static str>) {
    let scripts = settings
        .scope_paths_cli
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let wrapper = scripts.join("../../harness-ci/scripts/change-class");
    if fs::metadata(&wrapper).is_ok_and(|m| m.is_file()) {
        return (wrapper, vec!["--output", "/dev/null"]);
    }
    (scripts.join("change-scope"), Vec::new())
}

/// The base branch `resolve-base-branch` names for the worktree.
fn base_branch(settings: &Settings, worktree: &Path, log: &mut String) -> Result<Option<String>> {
    let script = sibling(settings, "resolve-base-branch");
    let wt = worktree.display().to_string();
    Ok(run_in(
        "resolve-base-branch",
        &script,
        "base-branch",
        &[&wt],
        at(worktree, &[]),
        READ_TIMEOUT,
        log,
    )?
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty()))
}

/// The worktree as it stands, committed on `parent` and classified against
/// `base` (a commit, or the origin base branch where none): the snapshot's
/// tree, the class, the docs verdict and the changed paths, as `classify`
/// reads them. A read that fails is standard, docs-only false, no paths,
/// with the cause; a narrow class on no evidence would skip lanes the diff
/// needs.
#[allow(
    clippy::disallowed_methods,
    reason = "the classification copies the worktree's index into the scratch store, for snapshot classification, so the snapshot leaves HEAD, the index and the tree as they were"
)]
fn classify(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    base: Option<&str>,
    parent: &str,
    log: &mut String,
) -> Result<Classified> {
    let mut out = Classified {
        class: "standard".to_owned(),
        ..Classified::default()
    };
    let (base, landing_branch) = match base {
        Some(base) => (base.to_owned(), None),
        None => match base_branch(settings, worktree, log)? {
            Some(branch) => (format!("origin/{branch}"), Some(branch)),
            None => {
                out.fallback = Some("base-unresolved".to_owned());
                return Ok(out);
            }
        },
    };
    // A fetch in another worktree can move a symbolic endpoint between
    // the class and path reads. Keep the trusted settings endpoint fixed.
    let base = if full_object_id(&base) {
        base
    } else {
        git(
            worktree,
            "rev-parse-class-base",
            &["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")],
            log,
        )?
        .map(|resolved| resolved.trim().to_owned())
        .unwrap_or(base)
    };
    let unrecorded = |mut out: Classified| {
        out.fallback = Some("worktree-unrecorded".to_owned());
        out
    };
    let (Some(index), Some(objects)) = (
        git(
            worktree,
            "git-path-index",
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            log,
        )?,
        git_objects(worktree, log)?,
    ) else {
        return Ok(unrecorded(out));
    };
    let scratch_objects = scratch.0.join("objects");
    let scratch_index = scratch.0.join("index");
    if fs::create_dir_all(&scratch_objects).is_err() {
        return Ok(unrecorded(out));
    }
    match fs::copy(&index, &scratch_index) {
        Ok(_) => {
            let restored = fs::metadata(&index)
                .and_then(|m| m.modified())
                .and_then(|modified| {
                    fs::File::open(&scratch_index)?
                        .set_times(fs::FileTimes::new().set_modified(modified))
                });
            if restored.is_err() {
                return Ok(unrecorded(out));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Ok(unrecorded(out)),
    }
    let store: Vec<(&str, &OsStr)> = vec![
        ("GIT_OBJECT_DIRECTORY", scratch_objects.as_os_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", OsStr::new(&objects)),
    ];
    let mut with_index = store.clone();
    with_index.push(("GIT_INDEX_FILE", scratch_index.as_os_str()));
    let added = run_in(
        "git",
        Path::new("git"),
        "add",
        &["add", "-A"],
        at(worktree, &with_index),
        READ_TIMEOUT,
        log,
    )?;
    let tree = added.and_then(|_| {
        run_in(
            "git",
            Path::new("git"),
            "write-tree",
            &["write-tree"],
            at(worktree, &with_index),
            READ_TIMEOUT,
            log,
        )
        .ok()
        .flatten()
    });
    let Some(tree) = tree else {
        return Ok(unrecorded(out));
    };
    let mut author = store.clone();
    for (name, value) in [
        ("GIT_AUTHOR_NAME", "dev-validate-run"),
        ("GIT_AUTHOR_EMAIL", "dev-validate-run@localhost"),
        ("GIT_COMMITTER_NAME", "dev-validate-run"),
        ("GIT_COMMITTER_EMAIL", "dev-validate-run@localhost"),
    ] {
        author.push((name, OsStr::new(value)));
    }
    let Some(head) = run_in(
        "git",
        Path::new("git"),
        "commit-tree",
        &[
            "commit-tree",
            &tree,
            "-p",
            parent,
            "-m",
            "dev-validate-run: worktree",
        ],
        at(worktree, &author),
        READ_TIMEOUT,
        log,
    )?
    else {
        return Ok(unrecorded(out));
    };
    let mut class = classify_tree(
        settings,
        scratch,
        worktree,
        (&base, &head, tree),
        &store,
        log,
    )?;
    class.landing_branch = landing_branch;
    Ok(class)
}

/// Read the class, docs verdict and paths of pinned trees, with an object
/// store override only when a worker captured its uncommitted work.
#[allow(
    clippy::disallowed_methods,
    reason = "the class and docs readers invoke git and the trusted classifier on pinned endpoints"
)]
fn classify_tree(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    (base, head, tree): (&str, &str, String),
    store: &[(&str, &OsStr)],
    log: &mut String,
) -> Result<Classified> {
    let mut out = Classified {
        class: "standard".to_owned(),
        tree,
        ..Classified::default()
    };
    let wt = worktree.display().to_string();
    // The classifier: one `change_class=<word>` line on stdout; its stderr
    // carries `class: class=X measured=Y` and the change's queue-only record.
    let (program, extra) = classifier(settings);
    let mut args: Vec<&str> = extra;
    args.extend([
        "--event",
        "pull_request",
        "--base",
        base,
        "--head",
        head,
        "--repo",
        &wt,
    ]);
    let answer = match host::run_tagged_in(
        "validate",
        "change-scope",
        &program,
        "class",
        &args,
        at(worktree, store),
        READ_TIMEOUT,
    ) {
        Ok(answer) => answer,
        Err(_) => {
            out.fallback = Some("classifier-absent".to_owned());
            return Ok(out);
        }
    };
    let class_log = host::stderr_text(&answer);
    if !class_log.is_empty() {
        log.push_str(&class_log);
        log.push('\n');
    }
    if !answer.status.success() {
        out.fallback = Some(format!(
            "classifier-exit-{}",
            answer.status.code().unwrap_or(1)
        ));
        return Ok(out);
    }
    let answer = host::stdout_text(&answer);
    let class = answer
        .lines()
        .find_map(|l| l.strip_prefix("change_class="))
        .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_lowercase()));
    let Some(class) = class else {
        out.fallback = Some("classifier-unreadable".to_owned());
        return Ok(out);
    };
    // The docs verdict and the paths for the same range.
    let paths_file = scratch.0.join("paths");
    match fs::remove_file(&paths_file) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(files::unreadable("paths-scratch", error)),
    }
    let paths_text = paths_file.display().to_string();
    let range = [
        "--event",
        "pull_request",
        "--base",
        base,
        "--head",
        head,
        "--paths-output",
        &paths_text,
    ];
    let docs = match docs_verdict(settings, worktree, store, &range, log) {
        Ok(verdict) => verdict,
        Err(cause) => {
            out.fallback = Some(cause);
            return Ok(out);
        }
    };
    out.class = class.to_owned();
    out.docs_only = matches!(docs, DocsVerdict::DocsOnly);
    if let Ok(paths) = fs::read_to_string(&paths_file) {
        out.paths = paths.lines().map(str::to_owned).collect();
        out.paths_read = true;
    }
    out.base = class_log
        .lines()
        .filter_map(|line| line.strip_prefix("base-rev: "))
        .next_back()
        .map(str::to_owned);
    out.empty_diff = matches!(docs, DocsVerdict::EmptyDiff)
        && class_log
            .lines()
            .any(|line| line.starts_with("harness-note: cause=empty-diff "));
    if out.base.is_none() && out.empty_diff && out.paths_read && out.paths.is_empty() {
        // The classifier prints no base revision for an empty diff.
        // Read only the range's comparison base against the same snapshot.
        out.base = run_in(
            "git",
            Path::new("git"),
            "merge-base-empty-diff",
            &["merge-base", base, head],
            at(worktree, store),
            READ_TIMEOUT,
            log,
        )?
        .map(|sha| sha.trim().to_owned());
    }
    out.measured = class_log
        .lines()
        .filter_map(|l| l.strip_prefix("class: class="))
        .filter_map(|l| l.split(' ').find_map(|w| w.strip_prefix("measured=")))
        .next_back()
        == Some("true");
    out.queue_only = class_log
        .lines()
        .rfind(|l| l.starts_with("queue-only:"))
        .and_then(|l| l.strip_prefix("queue-only: queue_only="))
        .and_then(|w| match w.split(' ').next() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        });
    Ok(out)
}

enum DocsVerdict {
    DocsOnly,
    OutsideDocs,
    EmptyDiff,
}

/// harness-only's docs verdict over `range`, its event, endpoints and any
/// paths file: the one docs reading a validation start classifies with and
/// a proof read judges a docs pass by. `Err` is the class fallback's cause
/// where no verdict was read.
fn docs_verdict(
    settings: &Settings,
    worktree: &Path,
    env: &[(&str, &OsStr)],
    range: &[&str],
    log: &mut String,
) -> std::result::Result<DocsVerdict, String> {
    let wt = worktree.display().to_string();
    let mut args = vec!["--mode", "docs"];
    args.extend(range);
    args.extend(["--repo", &wt, "--output", "/dev/null"]);
    let log_at = log.len();
    let answer = match run_in(
        "harness-only",
        &settings.scope_paths_cli,
        "docs",
        &args,
        at(worktree, env),
        READ_TIMEOUT,
        log,
    ) {
        Ok(Some(answer)) => answer,
        Ok(None) => return Err("docs-reader-exit".to_owned()),
        Err(e) => return Err(format!("docs-reader-absent:{e}")),
    };
    // harness-only names failed reads with unreadable or unresolved causes,
    // even when it exits zero with a false verdict.
    let cause = log[log_at..]
        .lines()
        .find_map(|line| line.strip_prefix("fallback: cause="))
        .and_then(|fields| fields.split_whitespace().next());
    match (answer.trim(), cause) {
        ("docs_only=true", _) => Ok(DocsVerdict::DocsOnly),
        ("docs_only=false", Some(cause))
            if cause.starts_with("unreadable-")
                || cause.ends_with("-unreadable")
                || cause.starts_with("unresolved-") =>
        {
            Err(cause.to_owned())
        }
        ("docs_only=false", Some("empty-diff")) => Ok(DocsVerdict::EmptyDiff),
        ("docs_only=false", _) => Ok(DocsVerdict::OutsideDocs),
        _ => Err("docs-reader-unreadable".to_owned()),
    }
}

/// Whether `head`'s committed tree, compared with `base`'s, is docs-only by
/// the docs reading a validation start classifies with; `None` where no
/// verdict was read. The endpoints are compared directly, never through
/// their merge base: a head that does not descend from `base`, such as a
/// commit from before a restack, would otherwise be measured from a merge
/// base that lacks the base's own code changes.
pub(crate) fn docs_only(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &str,
) -> Option<bool> {
    docs_proof(settings, worktree, (head, base)).ok()
}

pub(crate) fn docs_proof(settings: &Settings, worktree: &Path, refs: (&str, &str)) -> Result<bool> {
    let (head, base) = refs;
    let range = ["--event", "push", "--base", base, "--head", head];
    let mut log = String::new();
    docs_verdict(settings, worktree, &[], &range, &mut log)
        .map(|verdict| matches!(verdict, DocsVerdict::DocsOnly))
        .map_err(|cause| files::unreadable("docs", format!("{cause} {}", log.trim_end())))
}

/// The settings files `commit` tracks, as its tree holds them. Under
/// `--no-private-env` the settings ladder takes no validation key from
/// files, so none is read and only the environment declares.
fn committed_files(
    settings: &Settings,
    worktree: &Path,
    commit: &str,
    unreadable: &'static str,
) -> Result<std::collections::BTreeMap<String, String>> {
    if !settings.private_env {
        return Ok(Default::default());
    }
    Ok(crate::ops::artifact::committed_rung(worktree, commit, unreadable)?.values)
}

/// The rungs a candidate `commit` is judged from: the publisher's user
/// settings, candidate's tracked settings, publisher's untracked
/// .kendex/settings.toml and private env file, and caller's environment.
struct Rungs {
    user: std::collections::BTreeMap<String, String>,
    files: std::collections::BTreeMap<String, String>,
    local: Vec<(String, String)>,
    private: Vec<(String, String)>,
    environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl Rungs {
    fn read(settings: &Settings, worktree: &Path, commit: &str) -> Result<Rungs> {
        let environment: Vec<_> = std::env::vars_os().collect();
        Ok(Rungs {
            user: if settings.private_env {
                agent_runtime::settings::user_settings(&environment)?
            } else {
                Default::default()
            },
            files: committed_files(settings, worktree, commit, "candidate-settings-unreadable")?,
            local: publisher_settings_override(settings)?,
            private: settings.private_env_values()?,
            environment,
        })
    }

    fn effective(&self) -> crate::settings::ValidateSettings {
        let mut files = self.user.clone();
        files.extend(
            self.files
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        files.extend(self.local.iter().cloned());
        crate::settings::ValidateSettings::judged(&files, &self.private, &self.environment)
    }

    /// The publisher's settings under the judged declaration. The
    /// candidate supplies only its validation commands; every program the
    /// judgement runs, such as the docs classifier, and the delivery, order
    /// and memory cap stay the publisher's: a candidate tree or settings
    /// file that names another never runs under the publisher.
    fn declaration(&self, settings: &Settings) -> Settings {
        let publisher = &settings.validate;
        let mut judged = settings.clone();
        judged.validate = crate::settings::ValidateSettings {
            delivery: publisher.delivery.clone(),
            memory_max: publisher.memory_max.clone(),
            pr_order: publisher.pr_order.clone(),
            order_unread: publisher.order_unread.clone(),
            ..self.effective()
        };
        judged
    }
}

/// The launch's inherited settings at `base`, with the checkout's local overrides.
pub(crate) fn launch_base_settings(
    settings: &Settings,
    base: &str,
) -> Result<crate::settings::ValidateSettings> {
    let mut effective = Rungs::read(settings, &settings.roots.project, base)?.effective();
    effective
        .order_unread
        .clone_from(&settings.validate.order_unread);
    Ok(effective)
}

/// The publisher's untracked project override. A tracked file supplies
/// validation settings through the candidate commit.
fn publisher_settings_override(settings: &Settings) -> Result<Vec<(String, String)>> {
    use agent_runtime::settings::{read_text, settings_text};

    const NAME: &str = ".kendex/settings.toml";
    let publisher = &settings.roots.project;
    let path = publisher.join(NAME);
    if !settings.private_env {
        return Ok(Vec::new());
    }
    let Some(text) = read_text(&path)? else {
        return Ok(Vec::new());
    };
    let read = "publisher-settings-unreadable";
    let mut diagnostic = String::new();
    let listed = git(publisher, read, &["ls-files", "--", NAME], &mut diagnostic)?.ok_or(
        Error::ValidateUnreadable {
            read,
            cause: diagnostic,
        },
    )?;
    if listed.is_empty() {
        Ok(settings_text(&path, &text)?)
    } else {
        Ok(Vec::new())
    }
}

/// The publisher's settings judging the candidate `commit` checked out at
/// `worktree` ([`Rungs`]). Local overrides come from the checkout
/// `settings` were read in. A gated branch publication from the
/// candidate's own checkout refuses `publisher-is-candidate`.
pub(crate) fn candidate_settings(
    settings: &Settings,
    worktree: &Path,
    commit: &str,
) -> Result<Settings> {
    Ok(Rungs::read(settings, worktree, commit)?.declaration(settings))
}

/// Whether a candidate's publication waits on its worker's proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Nothing declares the gate.
    Open,
    /// The judged declaration gates: its worker's proof decides.
    Held,
    /// The candidate's commit, the publisher's settings or the base's
    /// settings files gate, and the judged declaration does not, so no
    /// proof under it answers the gate.
    Conflict,
}

/// One publication request's answer to whether the gate holds, which
/// declaration judges the candidate and how the change is delivered, so
/// that the gate, its proof read and the delivery check cannot disagree.
pub(crate) struct Judgement {
    /// The candidate commit judged, the one a gated publication sends.
    pub commit: String,
    /// The publisher's settings under the judged declaration.
    pub declaration: Settings,
    /// The publisher's alone: the candidate's checkout never chooses
    /// whether its change bypasses the gate onto the base.
    pub delivery: crate::settings::Delivery,
    /// Whether the judged declaration gates.
    judged: bool,
    /// Whether the candidate commit's own settings files or the
    /// publisher's settings declare the gate.
    declared: bool,
    environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl Judgement {
    /// Whether publishing the candidate over `base`, the tip of the base
    /// it lands on as its checkout last read it, waits on its worker's
    /// proof. The gate is held wherever the candidate commit's settings
    /// files, the publisher's settings or the settings files `base` tracks
    /// declare it, so no private env line and no untracked settings file
    /// in the candidate's checkout opens a gate any of them declares. Sent
    /// from the candidate's checkout, the publisher's settings are the
    /// worker's: there the commit's and the base's settings files hold the
    /// gate against it, and a gate its own files add refuses
    /// `publisher-is-candidate` as any held gate does.
    pub(crate) fn gate(&self, settings: &Settings, worktree: &Path, base: &str) -> Result<Gate> {
        use crate::ops::proof::Declaration;
        let declared = self.declared || {
            let files = committed_files(settings, worktree, base, "base-settings-unreadable")?;
            let tracked = crate::settings::ValidateSettings::judged(&files, &[], &self.environment);
            Declaration::of(&tracked).gates_publication()
        };
        Ok(match (self.judged, declared) {
            (true, _) => Gate::Held,
            (false, true) => Gate::Conflict,
            (false, false) => Gate::Open,
        })
    }
}

/// The [`Judgement`] of publishing `commit` from `worktree` under the
/// publisher's `settings`.
pub(crate) fn publication_judgement(
    settings: &Settings,
    worktree: &Path,
    commit: &str,
) -> Result<Judgement> {
    use crate::ops::proof::Declaration;
    let rungs = Rungs::read(settings, worktree, commit)?;
    let declaration = rungs.declaration(settings);
    let committed =
        crate::settings::ValidateSettings::judged(&rungs.files, &[], &rungs.environment);
    Ok(Judgement {
        commit: commit.to_owned(),
        delivery: settings.validate.delivery()?,
        judged: Declaration::of(&declaration.validate).gates_publication(),
        declared: Declaration::of(&committed).gates_publication()
            || Declaration::of(&settings.validate).gates_publication(),
        declaration,
        environment: rungs.environment,
    })
}

/// Whether `worktree` is the checkout `settings` were read in.
pub(crate) fn publisher_is(settings: &Settings, worktree: &Path) -> Result<bool> {
    let resolve = |path: &Path| {
        fs::canonicalize(path)
            .map_err(|e| Error::Runtime(agent_runtime::Error::io("resolve", path.to_path_buf(), e)))
    };
    Ok(resolve(&settings.roots.project)? == resolve(worktree)?)
}

/// A conflict restack's selection narrowed to what its resolution changed.
struct Narrowed {
    source: String,
    /// Only a comparison borrowed from a prior run depends on its pass.
    requires_pass: bool,
    /// The comparison commit, in the repository's own store.
    comparison: String,
    unchanged_tree: bool,
    class: Classified,
}

/// The newest head other than `head` whose own conflict validation in
/// `worktree` passes and stands under `declaration`: any such head serves,
/// since the diff from its trial merge to the resolved tree holds every
/// change its pass did not test.
fn conflict_source(
    worktree: &Path,
    head: &str,
    declaration: &crate::ops::proof::Declaration,
    stages: &[Stage],
) -> Result<Option<String>> {
    let runs = files::runs(worktree)?;
    let mut judged = std::collections::BTreeSet::new();
    for run in runs.iter().rev() {
        let candidate = run.get("head");
        if candidate.is_empty()
            || candidate == head
            || run.get("restack-conflict-base").is_empty()
            || !judged.insert(candidate)
        {
            continue;
        }
        if crate::ops::push::conflict_source_passed(worktree, candidate, declaration, stages)? {
            return Ok(Some(candidate.to_owned()));
        }
    }
    Ok(None)
}

/// Why a conflict run keeps the whole branch: the source it read, if any,
/// and a stable cause.
struct Whole {
    source: String,
    cause: String,
}

/// A narrowing read can decline without failing the validation start.
fn narrow_conflict(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    base: &str,
    branch: &Classified,
    stages: &[Stage],
    log: &mut String,
) -> Option<Narrowed> {
    match comparison(settings, scratch, worktree, base, branch, stages, log) {
        Ok(narrowed) => {
            log.push_str(&format!(
                "restack-conflict-source: head={} narrowed=true comparison={}\n",
                narrowed.source, narrowed.comparison
            ));
            Some(narrowed)
        }
        Err(Whole { source, cause }) => {
            log.push_str(&format!(
                "restack-conflict-source: head={source} narrowed=false cause={cause}\n"
            ));
            None
        }
    }
}

/// The comparison a conflict narrows from: the tree `git merge-tree
/// --write-tree` writes for the conflict source merged onto the restack
/// base `base`, unchanged, committed on `base` into the repository's own
/// store, since the selector reads it as `DEV_VALIDATE_BASE` once the
/// start's scratch store is gone.
///
/// The comparison holds the source's own settings and code, so it
/// supplies only a diff endpoint. The pinned base's policy still applies.
///
/// A conflicted path holds conflict markers or one side's version there,
/// so the selection holds it only where the resolution wrote something
/// else. The run narrows only when every conflicted path is among the
/// changed paths: a resolution equal to git's pick, or a conflict on a
/// directory, keeps the whole branch. So does every read that fails or
/// disagrees with itself.
#[allow(
    clippy::disallowed_methods,
    reason = "the comparison reads merge-tree's conflict exit, whose trial merge it writes into the repository's store with its commit, which the selector reads after the start"
)]
fn comparison(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    base: &str,
    branch: &Classified,
    stages: &[Stage],
    log: &mut String,
) -> std::result::Result<Narrowed, Whole> {
    let whole = |source: &str, cause: String| Whole {
        source: source.to_owned(),
        cause,
    };
    // An error's own text rides on the log; the cause keeps a stable key.
    let unread = |log: &mut String, source: &str, read: &str, error: Error| {
        log.push_str(&format!("{error}\n"));
        whole(source, format!("{read}-unread:{}", error.key()))
    };
    if !full_object_id(base) {
        return Err(whole("", "base-unpinned".to_owned()));
    }
    let head = match git(
        worktree,
        "rev-parse-conflict-head",
        &["rev-parse", "--verify", "-q", "HEAD^{commit}"],
        log,
    ) {
        Ok(Some(sha)) => sha.trim().to_owned(),
        Ok(None) => return Err(whole("", "head-unread".to_owned())),
        Err(error) => return Err(unread(log, "", "head", error)),
    };
    let declaration = crate::ops::proof::Declaration::of(&settings.validate);
    let (source, requires_pass) = match conflict_source(worktree, &head, &declaration, stages) {
        Ok(Some(source)) => (source, true),
        // The queue checks the whole tree even when the pre-restack head
        // has no worker pass.
        Ok(None) => match crate::ops::push::pre_restack_head(worktree, &head) {
            Ok(Some(source)) => (source, false),
            Ok(None) => return Err(whole("", "no-source".to_owned())),
            Err(error) => return Err(unread(log, "", "pre-restack-head", error)),
        },
        Err(error) => return Err(unread(log, "", "source", error)),
    };
    // Exit 1 is a merge with conflicts, whose tree merge-tree still writes.
    let merged = match host::run_tagged_in(
        "validate",
        "git",
        Path::new("git"),
        "merge-tree-conflict-source",
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            "--",
            base,
            &source,
        ],
        at(worktree, &[]),
        READ_TIMEOUT,
    ) {
        Ok(merged) => merged,
        Err(e) => {
            let error = Error::ValidateUnreadable {
                read: "merge-tree-conflict-source",
                cause: e.to_string(),
            };
            return Err(unread(log, &source, "merge", error));
        }
    };
    let err = host::stderr_text(&merged);
    if !err.is_empty() {
        log.push_str(&err);
        log.push('\n');
    }
    let conflicted = match merged.status.code() {
        Some(0) => false,
        Some(1) => true,
        _ => return Err(whole(&source, "merge-failed".to_owned())),
    };
    let Some(trial) = crate::ops::push::trial_merge(&merged.stdout)
        .filter(|trial| trial.conflicts.is_empty() != conflicted)
    else {
        return Err(whole(&source, "merge-unreadable".to_owned()));
    };
    let author: Vec<(&str, &OsStr)> = [
        ("GIT_AUTHOR_NAME", "dev-validate-run"),
        ("GIT_AUTHOR_EMAIL", "dev-validate-run@localhost"),
        ("GIT_COMMITTER_NAME", "dev-validate-run"),
        ("GIT_COMMITTER_EMAIL", "dev-validate-run@localhost"),
    ]
    .into_iter()
    .map(|(name, value)| (name, OsStr::new(value)))
    .collect();
    let comparison = match run_in(
        "git",
        Path::new("git"),
        "commit-tree-comparison",
        &[
            "commit-tree",
            trial.tree,
            "-p",
            base,
            "-m",
            "dev-validate-run: restack comparison",
        ],
        at(worktree, &author),
        READ_TIMEOUT,
        log,
    ) {
        Ok(Some(sha)) => sha.trim().to_owned(),
        Ok(None) => return Err(whole(&source, "comparison-unwritten".to_owned())),
        Err(error) => return Err(unread(log, &source, "comparison", error)),
    };
    let paths = trial_paths(scratch, worktree, &comparison, &branch.tree, log)
        .map_err(|error| unread(log, &source, "paths", error))?;
    if let Some(path) = trial
        .conflicts
        .iter()
        .find(|path| !paths.iter().any(|changed| changed == *path))
    {
        return Err(whole(&source, format!("conflict-unchanged:{path:?}")));
    }
    Ok(Narrowed {
        source,
        requires_pass,
        unchanged_tree: trial.tree == branch.tree,
        class: Classified {
            empty_diff: paths.is_empty(),
            paths,
            paths_read: true,
            base: Some(comparison.clone()),
            ..branch.clone()
        },
        comparison,
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the diff reads raw NUL-delimited paths without executing policy from the trial commit"
)]
fn trial_paths(
    scratch: &Scratch,
    worktree: &Path,
    comparison: &str,
    tree: &str,
    log: &mut String,
) -> Result<Vec<String>> {
    let unread = |cause| files::unreadable("trial-diff", cause);
    let objects = git_objects(worktree, log)?.ok_or_else(|| unread("object store missing"))?;
    let scratch_objects = scratch.0.join("objects");
    let out = host::run_tagged_in(
        "validate",
        "git",
        Path::new("git"),
        "diff-trial",
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
            comparison,
            tree,
            "--",
        ],
        at(
            worktree,
            &[
                ("GIT_OBJECT_DIRECTORY", scratch_objects.as_os_str()),
                ("GIT_ALTERNATE_OBJECT_DIRECTORIES", OsStr::new(&objects)),
            ],
        ),
        READ_TIMEOUT,
    )
    .map_err(|error| files::unreadable("trial-diff", error))?;
    if !out.status.success() {
        return Err(files::unreadable("trial-diff", host::stderr_text(&out)));
    }
    if out.stdout.is_empty() {
        return Ok(Vec::new());
    }
    let text =
        std::str::from_utf8(&out.stdout).map_err(|error| files::unreadable("trial-diff", error))?;
    let text = text
        .strip_suffix('\0')
        .ok_or_else(|| unread("missing final NUL"))?;
    if text.contains(['\r', '\n']) {
        return Err(unread(
            "path does not fit the line-delimited selector input",
        ));
    }
    Ok(text.split('\0').map(str::to_owned).collect())
}

/// The selector's preview: its `selection=` and `expected-secs=` lines.
#[derive(Debug, Clone, Default)]
struct Preview {
    selection: Option<String>,
    expected_secs: Option<u64>,
}

/// The CI admission the selector reads in its preview and in its run alike,
/// so it can tell which of its checks the admitted CI run covers:
/// `DEV_VALIDATE_CI_EVENT` the event CI proves the head on, empty where CI
/// does not take the run, and `DEV_VALIDATE_CI_ADMISSION` `admitted` or the
/// fallback's cause, empty where no admission was read.
fn ci_env<'a>(event: &'a str, fallback: &'a str) -> [(&'static str, &'a str); 2] {
    [
        ("DEV_VALIDATE_CI_EVENT", event),
        (
            "DEV_VALIDATE_CI_ADMISSION",
            if event.is_empty() {
                fallback
            } else {
                "admitted"
            },
        ),
    ]
}

/// Run the selector once over the classification, as `preview_selection`
/// does; a failed or ambiguous preview grants no permission to skip.
#[allow(
    clippy::too_many_arguments,
    reason = "each argument is a separate input of the selector's environment"
)]
fn preview_selection(
    settings: &Settings,
    worktree: &Path,
    class: &Classified,
    paths_file: &Path,
    merge_group_context: Option<&Path>,
    base: &str,
    requested: ValidateMode,
    ci: [(&'static str, &str); 2],
    log: &mut String,
) -> Result<Preview> {
    let Some(cmd) = &settings.validate.selection_cmd else {
        return Ok(Preview::default());
    };
    let docs = if class.docs_only { "true" } else { "false" };
    let mut env: Vec<(&str, &OsStr)> = vec![
        ("DEV_VALIDATE_CLASS", OsStr::new(&class.class)),
        ("DEV_VALIDATE_DOCS_ONLY", OsStr::new(docs)),
        ("DEV_VALIDATE_PATHS", paths_file.as_os_str()),
        (
            MERGE_GROUP_CONTEXT_ENV,
            merge_group_context.map_or(OsStr::new(""), Path::as_os_str),
        ),
        ("DEV_VALIDATE_BASE", OsStr::new(base)),
        ("DEV_VALIDATE_MODE", OsStr::new(requested.word())),
        ("DEV_VALIDATE_SCOPED", OsStr::new("false")),
    ];
    env.extend(ci.map(|(name, value)| (name, OsStr::new(value))));
    let answer = run_in(
        "bash",
        Path::new("/bin/bash"),
        "selection",
        &["-c", cmd],
        at(worktree, &env),
        SELECTION_TIMEOUT,
        log,
    )?;
    let Some(answer) = answer else {
        return Ok(Preview::default());
    };
    let selections: Vec<_> = answer
        .lines()
        .filter(|l| l.starts_with("selection="))
        .collect();
    let estimates: Vec<_> = answer
        .lines()
        .filter_map(|l| l.strip_prefix("expected-secs="))
        .collect();
    Ok(Preview {
        selection: (selections.len() == 1).then(|| selections[0].to_owned()),
        expected_secs: match estimates[..] {
            [secs] if secs.bytes().all(|b| b.is_ascii_digit()) => secs.parse().ok(),
            _ => None,
        },
    })
}

/// Why a ci request ran locally, or that it may defer to CI.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CiAdmission {
    /// The base requires the context: the event CI proves the head on.
    Admitted {
        event: String,
        preview_only: bool,
        target_sha: String,
    },
    Fallback(CiFallback),
}

pub(crate) const QUEUE_PUBLICATION_BASE_MOVED: &str = "selector-worker-queue-base-moved";

pub(crate) struct QueueTarget<'a> {
    pub checkout: &'a Path,
    pub branch: &'a str,
    pub tip: &'a str,
    /// The caller already verified the numbered open pull request's base.
    pub pull_bound: bool,
}

/// Why a request that could defer to CI ran locally: the word its start
/// records as `ci-fallback=` and the selector reads as
/// `DEV_VALIDATE_CI_ADMISSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CiFallback {
    PushBase,
    SettingEmpty,
    BaseUnresolved,
    ClassUncovered,
    /// No start writes it: released starts recorded it for a closed or
    /// merged pull request, and such a record still reads as a decline
    /// until the next major release.
    PrNotOpen,
    RulesUnread,
    ContextUnrequired,
    /// Released conflict restack records can name a range worker.
    SelectionUndeclared,
    /// Required CI takes the head; the worker selection ran locally.
    SelectionUnread,
}

impl CiFallback {
    const ALL: [CiFallback; 9] = [
        CiFallback::PushBase,
        CiFallback::SettingEmpty,
        CiFallback::BaseUnresolved,
        CiFallback::ClassUncovered,
        CiFallback::PrNotOpen,
        CiFallback::RulesUnread,
        CiFallback::ContextUnrequired,
        CiFallback::SelectionUndeclared,
        CiFallback::SelectionUnread,
    ];

    fn word(self) -> &'static str {
        match self {
            CiFallback::PushBase => "push-base",
            CiFallback::SettingEmpty => "setting-empty",
            CiFallback::BaseUnresolved => "base-unresolved",
            CiFallback::ClassUncovered => "class-uncovered",
            CiFallback::PrNotOpen => "pr-not-open",
            CiFallback::RulesUnread => "rules-unread",
            CiFallback::ContextUnrequired => "context-unrequired",
            CiFallback::SelectionUndeclared => RANGE_WORKER,
            CiFallback::SelectionUnread => SELECTION_UNREAD,
        }
    }

    /// Whether the run read the admission and required CI declined the
    /// snapshot. An unread admission, a run that declared no context, and
    /// a snapshot CI admitted are not declines.
    fn declined(self) -> bool {
        match self {
            CiFallback::PushBase
            | CiFallback::ClassUncovered
            | CiFallback::PrNotOpen
            | CiFallback::ContextUnrequired => true,
            CiFallback::SettingEmpty
            | CiFallback::BaseUnresolved
            | CiFallback::RulesUnread
            | CiFallback::SelectionUndeclared
            | CiFallback::SelectionUnread => false,
        }
    }
}

/// On a scoped CI record this marks the range command in place of the selector.
pub(crate) const RANGE_WORKER: &str = "selection-undeclared";
pub(crate) const SELECTION_UNREAD: &str = "selection-unread";

/// Whether a recorded `ci-fallback` cause says required CI declined the
/// snapshot its run validated. A word this table does not hold is no
/// decline.
pub(crate) fn ci_declined(cause: &str) -> bool {
    CiFallback::ALL
        .into_iter()
        .find(|c| c.word() == cause)
        .is_some_and(CiFallback::declined)
}

/// The worktree's pull request: open on its base, or none that stands for
/// the round.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PrView {
    Open { base: String },
    None,
}

/// The worktree's pull request read under `gh`; `None` where the read
/// failed or an open pull request names no base, the cause in the log.
fn pr_view(gh: &Gh<'_>, log: &mut String) -> Option<PrView> {
    let printed = match crate::verify::pull_request_view(gh, None, "baseRefName,state") {
        Ok(crate::verify::PullRequestRead::Missing) => return Some(PrView::None),
        Ok(crate::verify::PullRequestRead::Printed(bytes)) => bytes,
        Err(unread) => {
            log.push_str(&unread.reason);
            if let Some(detail) = unread.detail {
                log.push_str(": ");
                log.push_str(&detail);
            }
            log.push('\n');
            return None;
        }
    };
    let Ok(view) = serde_json::from_slice::<crate::verify::wire::PullRequestBase>(&printed) else {
        log.push_str("pull-request-response-invalid\n");
        return None;
    };
    match view.state {
        crate::verify::wire::PullRequestState::Open => {
            (!view.base.is_empty()).then_some(PrView::Open { base: view.base })
        }
        // A closed or merged one is an earlier landing's on the same branch
        // name: the round publishes through a new pull request, which
        // required CI runs on, as it does where the branch has none.
        _ => Some(PrView::None),
    }
}

/// The checkout's own pull request, or pull request `number`, as `gh pr
/// view [N] --json FIELDS` prints it, read under the credential pair
/// gh-auth-ladder selects, `GH_REPO` emptied so the worktree's branch and
/// repository decide; the cause where the ladder or the read gave no
/// answer.
pub fn pull_request(
    settings: &Settings,
    worktree: &Path,
    number: Option<u64>,
    fields: &str,
) -> std::result::Result<crate::verify::PullRequestRead, String> {
    let mut log = String::new();
    let Some(gh) = ladder_gh(settings, worktree, &mut log) else {
        return Err(format!("credentials-unread {}", log.trim()));
    };
    crate::verify::pull_request_view(&checkout_gh(&gh), number, fields).map_err(|unread| {
        match unread.detail {
            Some(detail) => format!("{} {detail}", unread.reason),
            None => unread.reason,
        }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicationPull {
    pub number: u64,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub base_ref_oid: String,
    state: crate::verify::wire::PullRequestState,
}

pub(crate) fn publication_pull(
    settings: &Settings,
    worktree: &Path,
    number: Option<u64>,
) -> std::result::Result<Option<PublicationPull>, String> {
    match pull_request(
        settings,
        worktree,
        number,
        "number,headRefOid,baseRefName,baseRefOid,state",
    )? {
        crate::verify::PullRequestRead::Missing => Ok(None),
        crate::verify::PullRequestRead::Printed(bytes) => {
            let pull: PublicationPull =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            if number.is_some_and(|number| pull.number != number)
                || pull.number == 0
                || !full_object_id(&pull.head_ref_oid)
                || !full_object_id(&pull.base_ref_oid)
                || pull.base_ref_name.is_empty()
            {
                return Err("invalid pull request identity".to_owned());
            }
            Ok(matches!(pull.state, crate::verify::wire::PullRequestState::Open).then_some(pull))
        }
    }
}

pub(crate) fn publication_pull_base(
    settings: &Settings,
    worktree: &Path,
    number: Option<u64>,
) -> std::result::Result<Option<String>, String> {
    match pull_request(settings, worktree, number, "baseRefName,state")? {
        crate::verify::PullRequestRead::Missing => Ok(None),
        crate::verify::PullRequestRead::Printed(bytes) => {
            let pull: crate::verify::wire::PullRequestBase =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            if matches!(pull.state, crate::verify::wire::PullRequestState::Open) {
                if pull.base.is_empty() {
                    return Err("open pull request base absent".to_owned());
                }
                Ok(Some(pull.base))
            } else {
                Ok(None)
            }
        }
    }
}

pub(crate) fn publication_pull_unarmed(
    settings: &Settings,
    worktree: &Path,
    number: u64,
) -> std::result::Result<bool, String> {
    use crate::verify::{Answer, wire::Nullable};

    #[derive(Deserialize)]
    struct Envelope {
        data: crate::verify::wire::ParkPullData,
    }
    let mut log = String::new();
    let gh = ladder_gh(settings, worktree, &mut log)
        .ok_or_else(|| format!("credentials unread {}", log.trim()))?;
    let resolver = crate::repo::resolver(&settings.roots.project);
    let origin = crate::repo::forge_origin(&resolver, worktree).map_err(|e| e.to_string())?;
    let repo = origin
        .strip_prefix("github.com/")
        .ok_or("unsupported forge")?;
    let (owner, name) = repo.split_once('/').ok_or("invalid repository")?;
    let query = "query=query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { state headRefOid headRefName autoMergeRequest { enabledAt } mergeStateStatus isInMergeQueue mergeQueueEntry { position } } } }";
    let args = [
        "api",
        "graphql",
        "-f",
        query,
        "-F",
        &format!("owner={owner}"),
        "-F",
        &format!("name={name}"),
        "-F",
        &format!("number={number}"),
    ];
    let stdout = match gh.run("publication-pull-arm", &args, None) {
        Ok(Answer::Printed { stdout, .. }) => stdout,
        Ok(Answer::Failed(call)) => return Err(call.detail()),
        Err(unrun) => return Err(unrun.detail()),
    };
    let answer: Envelope = serde_json::from_slice(&stdout).map_err(|error| error.to_string())?;
    let Nullable::Present(repo) = answer.data.repository else {
        return Err("repository absent".to_owned());
    };
    let Nullable::Present(pull) = repo.pull_request else {
        return Err("pull request absent".to_owned());
    };
    Ok(matches!(pull.auto_merge_request, Nullable::Null)
        && matches!(pull.merge_queue_entry, Nullable::Null)
        && !pull.is_in_merge_queue)
}

/// `gh` with `GH_REPO` and `GITHUB_REPOSITORY` set empty, so a read that
/// names no repository answers the checkout it runs in.
fn checkout_gh<'a>(gh: &Gh<'a>) -> Gh<'a> {
    gh.adding_env(vec![
        ("GH_REPO".into(), "".into()),
        ("GITHUB_REPOSITORY".into(), "".into()),
    ])
}

/// The publication order: direct delivery reviews first; an explicit
/// `ORCH_PR_ORDER` wins with no GitHub read; unset, a private repository
/// opens first and any other reviews first, as does a repository or
/// visibility that cannot be read, its cause in the log. A delivery or
/// order key the load could not read, or a delivery or order outside its
/// words, refuses: a consumer's choice is never replaced by a default.
pub fn pr_order(settings: &Settings, worktree: &Path, log: &mut String) -> Result<&'static str> {
    let validate = &settings.validate;
    let unread = |key: &str| -> Result<()> {
        match validate.order_unread.iter().any(|k| k == key) {
            true => Err(agent_runtime::Error::refused("setting-unread", &[("key", key)]).into()),
            false => Ok(()),
        }
    };
    if validate.delivery()? == crate::settings::Delivery::PushBase {
        return Ok("review-first");
    }
    unread(crate::settings::PR_ORDER_KEY)?;
    if let Some(word) = validate.pr_order.as_deref() {
        return ["review-first", "open-first", "push-first"]
            .into_iter()
            .find(|order| *order == word)
            .ok_or_else(|| {
                agent_runtime::settings::value_refusal(crate::settings::PR_ORDER_KEY, word).into()
            });
    }
    let repo = match crate::repo::of(&crate::repo::resolver(&settings.roots.project), worktree) {
        Ok(repo) => repo,
        Err(unread) => {
            log.push_str(&format!(
                "pr-order-visibility-unread cause=repo-unresolved {unread}\n"
            ));
            return Ok("review-first");
        }
    };
    let gh = Gh::new(Path::new("gh"))
        .tagged("validate")
        .in_dir(worktree)
        .bounded(READ_TIMEOUT);
    Ok(match crate::verify::visibility(&gh, &repo) {
        Ok(crate::verify::wire::Visibility::Private) => "open-first",
        Ok(_) => "review-first",
        Err(unread) => {
            log.push_str(&format!(
                "pr-order-visibility-unread cause={} repo={repo}\n",
                unread.reason
            ));
            "review-first"
        }
    })
}

/// `gh` in the worktree under the credential pair gh-auth-ladder selects;
/// `None` where the ladder gave no pair, its words in the log.
fn ladder_gh(settings: &Settings, worktree: &Path, log: &mut String) -> Option<Gh<'static>> {
    let ladder = sibling(settings, "../../github/scripts/gh-auth-ladder");
    let wt = worktree.display().to_string();
    let selected = match run_in(
        "gh-auth-ladder",
        &ladder,
        "credentials",
        &["--project", &wt],
        at(worktree, &[]),
        READ_TIMEOUT,
        log,
    ) {
        Ok(Some(selected)) => selected,
        Ok(None) => return None,
        Err(error) => {
            log.push_str(&error.to_string());
            return None;
        }
    };
    let mut credentials = Vec::<(String, std::ffi::OsString)>::new();
    for line in selected.lines() {
        let (name, value) = line.split_once('=')?;
        if !matches!(name, "GH_TOKEN" | "GITHUB_TOKEN")
            || credentials.iter().any(|(key, _)| key == name)
        {
            return None;
        }
        credentials.push((name.into(), value.into()));
    }
    if credentials.len() != 2 {
        return None;
    }
    Some(
        Gh::with_env(Path::new("gh"), credentials)
            .tagged("validate")
            .in_dir(worktree)
            .bounded(READ_TIMEOUT),
    )
}

/// The base's required contexts, merge queue rule and observed tip from
/// `verify::required_contexts`; `None` where the read gave no answer, its
/// cause in the log.
fn required_contexts_under(
    settings: &Settings,
    worktree: &Path,
    gh: &Gh<'_>,
    base: &str,
    bind_origin: bool,
    log: &mut String,
) -> Option<(Vec<String>, bool, String)> {
    let resolver = crate::repo::resolver(&settings.roots.project);
    let repo = match crate::repo::of(&resolver, worktree) {
        Ok(repo) => repo,
        Err(unread) => {
            log.push_str(&format!("repo-unresolved {unread}\n"));
            return None;
        }
    };
    if bind_origin
        && !crate::repo::forge_origin(&resolver, worktree).is_ok_and(|origin| {
            origin
                .strip_prefix("github.com/")
                .is_some_and(|slug| slug.eq_ignore_ascii_case(&repo))
        })
    {
        return None;
    }
    match crate::verify::required_contexts(gh, &repo, base) {
        Ok(read) => Some(read),
        Err(unread) => {
            log.push_str(&unread.reason);
            if let Some(detail) = unread.detail {
                log.push_str(": ");
                log.push_str(&detail);
            }
            log.push('\n');
            None
        }
    }
}

/// Whether CI may cover the class: standard or measured trivial, micro,
/// or small. Docs-only changes and classification fallbacks are ineligible.
fn class_covered(class: &Classified) -> bool {
    if class.fallback.is_some() || class.docs_only {
        return false;
    }
    match class.class.as_str() {
        "standard" => true,
        "trivial" | "micro" | "small" => class.measured,
        _ => false,
    }
}

/// `class-uncovered` for a queue-only change whose base cannot prove it,
/// its class not in question: class.log names which base rule is missing.
fn queue_uncovered(cause: &str, base: &str, log: &mut String) -> CiAdmission {
    log.push_str(&format!("class-uncovered: cause={cause} base={base}\n"));
    CiAdmission::Fallback(CiFallback::ClassUncovered)
}

// The harness-ci change-class wrapper emits per-push state from its base
// endpoint's settings even on an empty diff. Pin both ends to the same commit
// so the policy read neither classifies the worker's diff nor runs a queue selector.
fn queue_policy_at(
    settings: &Settings,
    worktree: &Path,
    sha: &str,
    log: &mut String,
) -> Result<Option<bool>> {
    let (program, mut args) = classifier(settings);
    let wt = worktree.display().to_string();
    args.extend([
        "--event",
        "pull_request",
        "--base",
        sha,
        "--head",
        sha,
        "--repo",
        &wt,
    ]);
    let log_start = log.len();
    let verdict = run_in(
        "change-scope",
        &program,
        "ci-target-policy",
        &args,
        at(worktree, &[]),
        READ_TIMEOUT,
        log,
    )?;
    let policy = if verdict.is_some() {
        match log[log_start..]
            .lines()
            .rfind(|line| line.starts_with("per-push:"))
        {
            Some("per-push: state=unset") => Some(true),
            Some("per-push: state=set") => Some(false),
            _ => None,
        }
    } else {
        None
    };
    if policy.is_none() {
        log.push_str(&format!("queue-policy-unread: commit={sha}\n"));
    }
    Ok(policy)
}

fn target_queue_only(
    settings: &Settings,
    worktree: &Path,
    target: &str,
    target_sha: &str,
    log: &mut String,
) -> Result<bool> {
    let commit = |rev: &str, log: &mut String| {
        git(
            worktree,
            "rev-parse-ci-target",
            &["rev-parse", "--verify", "-q", "--end-of-options", rev],
            log,
        )
    };
    if commit(&format!("{target_sha}^{{commit}}"), log)?.is_none_or(|sha| sha.trim() != target_sha)
    {
        log.push_str(&format!(
            "queue-policy-unread: target={target} commit={target_sha}\n"
        ));
        return Ok(false);
    }
    let Some(live) = queue_policy_at(settings, worktree, target_sha, log)? else {
        return Ok(false);
    };
    // Base freshness may have fetched a different branch. A policy change
    // since the cached target was read cannot stand down the selector.
    let Some(cached) = commit(&format!("refs/remotes/origin/{target}^{{commit}}"), log)? else {
        log.push_str(&format!("queue-policy-unread: target=origin/{target}\n"));
        return Ok(false);
    };
    let cached = cached.trim();
    if cached == target_sha {
        return Ok(live);
    }
    match queue_policy_at(settings, worktree, cached, log)? {
        Some(policy) if policy == live => Ok(live),
        Some(_) => {
            log.push_str(&format!(
                "queue-policy-mismatch: target={target} live={target_sha} cached={cached}\n"
            ));
            Ok(false)
        }
        None => Ok(false),
    }
}

/// Whether required CI validates the change: the context is declared,
/// delivery is not direct, an open pull request names the base (or the
/// resolved base branch where none stands for the round: no pull request,
/// or only an earlier closed or merged one), and that base requires the
/// context. `branch_class` is the whole branch's. The
/// publication order is no input: whenever the pull request opens, the
/// same required CI runs on it before it merges.
fn ci_admission(
    settings: &Settings,
    worktree: &Path,
    branch_class: &Classified,
    may_defer_selector: bool,
    publication_target: Option<&QueueTarget<'_>>,
    log: &mut String,
) -> Result<CiAdmission> {
    if settings.validate.delivery()? == crate::settings::Delivery::PushBase {
        return Ok(CiAdmission::Fallback(CiFallback::PushBase));
    }
    let Some(context) = &settings.validate.ci_context else {
        return Ok(CiAdmission::Fallback(CiFallback::SettingEmpty));
    };
    let policy_checkout = publication_target.map_or(worktree, |target| target.checkout);
    let Some(gh) = ladder_gh(settings, policy_checkout, log) else {
        return Ok(CiAdmission::Fallback(CiFallback::BaseUnresolved));
    };
    let view = if let Some(target) = publication_target.filter(|target| target.pull_bound) {
        PrView::Open {
            base: target.branch.to_owned(),
        }
    } else {
        let Some(view) = pr_view(&checkout_gh(&gh).in_dir(worktree), log) else {
            return Ok(CiAdmission::Fallback(CiFallback::BaseUnresolved));
        };
        view
    };
    // An open pull request's base, or the resolved base where none stands
    // for the round (no pull request, or only an earlier closed or merged
    // one), is read for its rules.
    let base = match view {
        PrView::Open { base } => base,
        PrView::None => {
            if let Some(target) = publication_target {
                target.branch.to_owned()
            } else {
                match base_branch(settings, worktree, log)? {
                    Some(branch) => branch,
                    None => return Ok(CiAdmission::Fallback(CiFallback::BaseUnresolved)),
                }
            }
        }
    };
    if publication_target.is_some_and(|target| target.branch != base) {
        return Ok(CiAdmission::Fallback(CiFallback::BaseUnresolved));
    }
    let Some((contexts, queue, target_sha)) = required_contexts_under(
        settings,
        policy_checkout,
        &gh,
        &base,
        publication_target.is_some(),
        log,
    ) else {
        return Ok(CiAdmission::Fallback(CiFallback::RulesUnread));
    };
    if let Some(target) = publication_target
        && target_sha != target.tip
    {
        return Err(agent_runtime::Error::refused(
            QUEUE_PUBLICATION_BASE_MOVED,
            &[("fetched", target.tip), ("live", &target_sha)],
        )
        .into());
    }
    // Queue-only work is proved only by the merge queue's required run.
    let merge_group = branch_class.queue_only != Some(false);
    if !contexts.iter().any(|c| c == context) {
        if merge_group {
            return Ok(queue_uncovered("context-unrequired", &base, log));
        }
        return Ok(CiAdmission::Fallback(CiFallback::ContextUnrequired));
    }
    if !class_covered(branch_class) {
        return Ok(CiAdmission::Fallback(CiFallback::ClassUncovered));
    }
    if merge_group && !queue {
        return Ok(queue_uncovered("merge-queue-unrequired", &base, log));
    }
    // The ordinary classification's named landing branch must agree
    // with the CI target and the guarded publisher's landing reference.
    // A different target may have the same fork commit.
    let matches_landing = |landing: &str, log: &mut String| {
        if landing != base {
            log.push_str(&format!(
                "queue-target-mismatch: landing={landing} ci={base}\n"
            ));
            return false;
        }
        let publication = agent_runtime::settings::roots(worktree)
            .map_err(|error| error.to_string())
            .and_then(|roots| {
                crate::repo::publication_base(&settings.roots.project, &roots.common)
                    .map_err(|error| error.to_string())
            });
        match publication {
            Ok(reference) if reference == format!("refs/remotes/origin/{landing}") => true,
            Ok(reference) => {
                log.push_str(&format!(
                    "queue-target-mismatch: landing={landing} publication={reference}\n"
                ));
                false
            }
            Err(error) => {
                log.push_str(&format!("queue-target-unread: landing={landing} {error}\n"));
                false
            }
        }
    };
    // Missing or changed target policy cannot stand down worker checks,
    // but it does not change the CI event already selected above.
    let preview_only = merge_group
        && may_defer_selector
        && branch_class
            .landing_branch
            .as_deref()
            .is_none_or(|landing| matches_landing(landing, log))
        && if publication_target.is_some_and(|target| target.pull_bound) {
            queue_policy_at(settings, policy_checkout, &target_sha, log)? == Some(true)
        } else {
            target_queue_only(settings, policy_checkout, &base, &target_sha, log).unwrap_or_else(
                |error| {
                    log.push_str(&format!("{error}\n"));
                    false
                },
            )
        };
    Ok(CiAdmission::Admitted {
        event: if merge_group {
            "merge_group"
        } else {
            "pull_request"
        }
        .to_owned(),
        preview_only,
        target_sha,
    })
}

/// Recheck the current whole branch and target policy without running its
/// validation selector. The branch comparison is its fork even when the
/// fetched target has moved. The transport pins the target tip separately.
pub(crate) fn queue_publication_admitted(
    settings: &Settings,
    worktree: &Path,
    (head, tree, comparison): (&str, &str, &str),
    target: QueueTarget<'_>,
    env: &Env,
) -> Result<bool> {
    queue_publication_class(
        settings,
        worktree,
        (head, tree, comparison),
        target,
        false,
        env,
    )
    .map(|class| class.is_some())
}

fn queue_publication_class(
    settings: &Settings,
    worktree: &Path,
    (head, tree, comparison): (&str, &str, &str),
    target: QueueTarget<'_>,
    final_proof: bool,
    env: &Env,
) -> Result<Option<Classified>> {
    let mut log = String::new();
    let Some(committed_tree) = git(
        target.checkout,
        "queue-publication-tree",
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{head}^{{tree}}"),
        ],
        &mut log,
    )?
    else {
        return Ok(None);
    };
    if committed_tree.trim() != tree {
        return Ok(None);
    }
    let class = classify_tree(
        settings,
        &Scratch::new(env)?,
        target.checkout,
        (target.tip, head, tree.to_owned()),
        &[],
        &mut log,
    )?;
    if class.queue_only != Some(true) || class.base.as_deref() != Some(comparison) {
        if final_proof
            && (class.fallback.is_some()
                || class.queue_only == Some(true)
                || class.queue_only.is_none())
            && queue_policy_at(settings, target.checkout, target.tip, &mut log)? == Some(true)
        {
            let cause = class
                .fallback
                .as_deref()
                .unwrap_or("classification or comparison disagreement");
            return Err(files::unreadable(
                "final-publication-comparison",
                format!("{cause} {}", log.trim_end()),
            ));
        }
        return Ok(None);
    }
    let admission = ci_admission(settings, worktree, &class, true, Some(&target), &mut log)?;
    if final_proof
        && matches!(
            admission,
            CiAdmission::Fallback(CiFallback::RulesUnread | CiFallback::BaseUnresolved)
                | CiAdmission::Admitted {
                    preview_only: false,
                    ..
                }
        )
        && queue_policy_at(settings, target.checkout, target.tip, &mut log)? != Some(false)
    {
        return Err(files::unreadable("final-publication-admission", log.trim()));
    }
    Ok((conflict_queue(&admission) == Some((target.tip, true))).then_some(class))
}

impl MergeGroupContext {
    pub(crate) fn final_pass(
        &self,
        settings: &Settings,
        stages: &[Stage],
        head: &str,
    ) -> Option<String> {
        let context = self;
        let paths_hash = crate::ops::validate::paths_hash(&context.paths);
        crate::ops::proof::scoped_pass(stages, &context.tree, |stage| {
            stage.round_id.is_some()
                && stage.job.as_ref().is_some_and(|job| {
                    matches!(
                        job.runner.as_deref(),
                        Some("attached" | "setsid" | "systemd")
                    )
                })
                && stage.proof.as_ref().is_some_and(|proof| {
                    proof.caller == FINAL_PUBLICATION
                        && proof.head == head
                        && proof.base == context.base
                        && proof.class_base.as_deref() == Some(&context.base)
                        && proof.ci_event.as_deref() == Some("merge_group")
                        && proof.class == context.change_class
                        && proof.paths_hash == paths_hash
                        && !proof.docs_only
                        && proof.finding_prefix
                            == settings
                                .validate
                                .finding_prefix
                                .as_deref()
                                .unwrap_or_default()
                        && settings.validate.selection_cmd.as_deref() == Some(&proof.cmd)
                })
        })
    }
}

pub(crate) fn final_delta(
    settings: &Settings,
    worktree: &Path,
    candidate: (&str, &str, &str),
    target: QueueTarget<'_>,
    env: &Env,
) -> Result<Option<MergeGroupContext>> {
    if settings.validate.selection_cmd.is_none() || settings.validate.ci_context.is_none() {
        return Ok(None);
    }
    queue_publication_class(settings, worktree, candidate, target, true, env)?
        .map(|class| {
            let mut context = MergeGroupContext::from_class(&class)
                .map_err(|cause| files::unreadable("merge-group-context", cause))?;
            context.purpose = Some(SelectorPurpose::FinalPublication);
            Ok(context)
        })
        .transpose()
}

fn conflict_queue(admission: &CiAdmission) -> Option<(&str, bool)> {
    match admission {
        CiAdmission::Admitted {
            event,
            preview_only,
            target_sha,
        } if event == "merge_group" => Some((target_sha, *preview_only)),
        CiAdmission::Admitted { .. } | CiAdmission::Fallback(_) => None,
    }
}

/// A pending conflict run authorizes its exact candidate only while the
/// whole branch still qualifies for the target's required CI event.
pub(crate) fn conflict_deferral_admitted(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &str,
    expected_event: &str,
    env: &Env,
) -> Result<bool> {
    let has_selector = settings.validate.selection_cmd.is_some();
    let (admission, class) =
        conflict_ci_admission(settings, worktree, head, base, env, has_selector)?;
    Ok(matches!(
        admission,
        CiAdmission::Admitted { event, target_sha, preview_only }
            if event == expected_event && target_sha == base && (!has_selector || preview_only)
    ) && conflict_snapshot_matches(worktree, head, base, &class)?)
}

fn conflict_snapshot_matches(
    worktree: &Path,
    head: &str,
    base: &str,
    class: &Classified,
) -> Result<bool> {
    let tree = git(
        worktree,
        "restack-tree",
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{head}^{{tree}}"),
        ],
        &mut String::new(),
    )?;
    // The classifier snapshots the checkout. Only the committed candidate
    // will reach transport, so its tree must be the one admitted.
    Ok(class.base.as_deref() == Some(base)
        && tree.as_deref().map(str::trim) == Some(class.tree.as_str()))
}

fn conflict_ci_admission(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &str,
    env: &Env,
    may_defer_selector: bool,
) -> Result<(CiAdmission, Classified)> {
    let mut log = String::new();
    let class = classify(
        settings,
        &Scratch::new(env)?,
        worktree,
        Some(base),
        head,
        &mut log,
    )?;
    let admission = ci_admission(
        settings,
        worktree,
        &class,
        may_defer_selector,
        None,
        &mut log,
    )?;
    Ok((admission, class))
}

/// A recorded range worker pass still needs admission at its pinned base.
pub(crate) fn conflict_range_admitted(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &str,
    env: &Env,
) -> Result<bool> {
    if settings.validate.selection_cmd.is_some() || settings.validate.range_cmd.is_none() {
        return Ok(false);
    }
    conflict_queue_worker_admitted(settings, worktree, head, base, env)
}

/// A standalone merge-group worker can carry a narrowed comparison. Its
/// own record cannot move a pull-request branch onto that legacy route.
pub(crate) fn conflict_queue_worker_admitted(
    settings: &Settings,
    worktree: &Path,
    head: &str,
    base: &str,
    env: &Env,
) -> Result<bool> {
    let (admission, class) = conflict_ci_admission(settings, worktree, head, base, env, false)?;
    Ok(
        conflict_queue(&admission).is_some_and(|(target, _)| target == base)
            && conflict_snapshot_matches(worktree, head, base, &class)?,
    )
}

// --- The resolved run ------------------------------------------------------------

/// Everything the start read before it records: the proof facts, the files
/// the run directory takes, and whether a command runs at all.
struct Resolved {
    proof: Proof,
    excused: Option<String>,
    conflict_base: Option<String>,
    /// The head whose standing conflict pass a narrowed conflict run
    /// selects from: publication holds the run's pass to that source.
    conflict_source: Option<String>,
    class_log: String,
    paths: Vec<String>,
    merge_group: Option<MergeGroupContext>,
    /// The sentinel and log a run that runs nothing records at once.
    ran_nothing: Option<RanNothing>,
}

/// A start that launches no command and records its result immediately.
struct RanNothing {
    log: String,
    sentinel: String,
}

/// The narrowest mode the declaration admits for a fix round, before the
/// CI admission is read: the word a `full` request's cause is owed to.
fn narrowest_declared(settings: &Settings) -> Option<&'static str> {
    if settings.validate.range_cmd.is_some() {
        Some("range")
    } else if settings.validate.ci_context.is_some() {
        Some("ci")
    } else {
        None
    }
}

/// What a request's mode resolves to, read before the bound, the reuse and
/// the launch checks a start adds: what `--resolve-mode` and the proof read
/// answer from.
struct Settled {
    mode: ValidateMode,
    /// The CI admission's fallback cause, where one was read.
    ci_fallback: Option<CiFallback>,
    ci_event: String,
    cause: Option<String>,
    base_sha: String,
    conflict_base: Option<String>,
    conflict_source: Option<String>,
    empty_narrowed_conflict: bool,
    class: Classified,
    class_base: String,
    scoped: bool,
    /// The comparison whose validation the start left to required merge-group CI.
    queue_deferred: Option<String>,
    cmd: String,
    preview: Preview,
    merge_group: Option<std::result::Result<MergeGroupContext, String>>,
    log: String,
}

/// Resolve the request's mode from the declaration and the worktree,
/// reading everything and recording nothing.
fn settle(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    req: &StartRequest,
    source: RunSource,
) -> Result<Settled> {
    let mut log = String::new();
    let fix_round = req.base.is_some();
    let requested = match req.mode {
        Some(mode) => mode,
        None if fix_round => ValidateMode::Range,
        None => ValidateMode::Full,
    };
    if matches!(requested, ValidateMode::Range | ValidateMode::Ci) && !fix_round {
        return Err(Error::ModeBaseRequired {
            mode: requested.word(),
        });
    }
    // A `full` on a fix round of a project declaring a narrower mode needs
    // its cause; on an implement round the whole battery is the narrowest.
    if req.mode == Some(ValidateMode::Full)
        && fix_round
        && let Some(narrower) = narrowest_declared(settings)
        && req.cause.is_none()
    {
        return Err(Error::ModeCauseMissing {
            mode: "full",
            narrower,
        });
    }
    let cause = req
        .cause
        .clone()
        .filter(|_| req.mode == Some(ValidateMode::Full));
    let mut mode = requested;
    // Resolve the requested comparison before admission. Local work keeps
    // that comparison, including the conflict resolutions after a restack.
    // A queue deferral instead previews the whole branch it hands to CI.
    let mut base_sha = String::new();
    // A full request validates the whole tree from no base, ignoring a
    // carried base; the round's base still names a fix round, so the cause
    // rule above applies.
    if let Some(base) = req
        .base
        .as_ref()
        .filter(|_| requested != ValidateMode::Full)
    {
        let Some(sha) = git(
            worktree,
            "rev-parse-base",
            &["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")],
            &mut log,
        )?
        else {
            return Err(Error::BaseInvalid { base: base.clone() });
        };
        base_sha = sha.trim().to_owned();
    }
    let conflict_base = req.restack_conflict.then(|| base_sha.clone());
    let round_class_base = if requested == ValidateMode::Full {
        String::new()
    } else {
        base_sha.clone()
    };
    let pinned_comparison = req.restack_conflict || matches!(source, RunSource::Publication { .. });
    let mut class_base = if mode == ValidateMode::Range || pinned_comparison {
        round_class_base.clone()
    } else {
        String::new()
    };
    let read = |base: &str, log: &mut String| -> Result<Classified> {
        classify(
            settings,
            scratch,
            worktree,
            (!base.is_empty()).then_some(base),
            "HEAD",
            log,
        )
    };
    // A later remote ref read may disagree with a restack or publication's
    // prepared base. Use the pinned comparison throughout classification.
    let branch_base = if pinned_comparison {
        round_class_base.as_str()
    } else {
        ""
    };
    let branch_docs = read(branch_base, &mut log)?;
    let mut class = if pinned_comparison {
        branch_docs.clone()
    } else {
        read(&class_base, &mut log)?
    };
    let docs_mode = !req.reproduce
        && branch_docs.docs_only
        && branch_docs.fallback.is_none()
        && (settings.validate.selection_cmd.is_some() || text_cmd(&settings.validate).is_some());
    // A publication's docs run keeps the prepared base: its selector and
    // command compare from the commit the push confirms, not from whatever
    // an empty base makes them resolve.
    let publication_docs = docs_mode && matches!(source, RunSource::Publication { .. });
    if docs_mode && !pinned_comparison {
        class = read("", &mut log)?;
        class_base.clear();
        base_sha.clear();
    }
    let mut ci_fallback: Option<CiFallback> = None;
    let mut ci_event = String::new();
    let mut previewed = false;
    let mut deferred = false;
    let mut merge_group_conflict = false;
    let mut preview = Preview::default();
    let mut merge_group = None;
    let mut conflict_source = None;
    let mut empty_narrowed_conflict = false;
    let paths_file = scratch.0.join("paths");
    let preview_context = scratch.0.join(MERGE_GROUP_CONTEXT_FILE);
    let worker_selection = !req.restack || req.restack_conflict;
    // CI admission decides where the published head's required checks run.
    // The selector decides which worker checks this tree needs.
    if !docs_mode && !req.reproduce {
        let branch = if pinned_comparison {
            branch_docs
        } else {
            read("", &mut log)?
        };
        if requested != ValidateMode::Full {
            mode = ValidateMode::Range;
        }
        let has_selector = settings.validate.selection_cmd.is_some();
        let may_defer_selector = has_selector
            && (req.restack_conflict
                || (!req.restack && matches!(source, RunSource::Admitted { .. })));
        // A start no round admitted asks whether the queue would defer it,
        // only to refuse below where it would.
        let unadmitted = matches!(source, RunSource::Standalone);
        let admission = ci_admission(
            settings,
            worktree,
            &branch,
            may_defer_selector || unadmitted,
            None,
            &mut log,
        )?;
        // With `preview_only`, the queue's run is the change's proof: CI
        // admission has checked the target's queue policy and, when named,
        // the landing branch against the CI and publication targets. Only
        // the round's admitted start records that deferral.
        if unadmitted
            && matches!(
                admission,
                CiAdmission::Admitted {
                    preview_only: true,
                    ..
                }
            )
        {
            return Err(agent_runtime::Error::refused(
                "queue-only-unadmitted",
                &[("route", "--run-id")],
            )
            .into());
        }
        if req.restack_conflict
            && let CiAdmission::Admitted {
                event,
                target_sha,
                preview_only,
            } = &admission
        {
            merge_group_conflict = event == "merge_group";
            if (merge_group_conflict || !has_selector)
                && (target_sha != &round_class_base
                    || ((!has_selector || *preview_only)
                        && branch.base.as_deref() != Some(target_sha.as_str())))
            {
                return Err(Error::ValidateUnreadable {
                    read: "restack-ci-base",
                    cause: format!(
                        "pinned={round_class_base} target={target_sha} comparison={}",
                        branch.base.as_deref().unwrap_or("unreadable")
                    ),
                });
            }
        }
        match admission {
            CiAdmission::Admitted {
                event,
                preview_only: defer_selector,
                target_sha,
            } => {
                deferred = defer_selector || (merge_group_conflict && !has_selector);
                ci_event = event;
                if !worker_selection || merge_group_conflict || !has_selector {
                    mode = ValidateMode::Ci;
                    // A merge-group conflict may narrow because the queue
                    // still checks the whole combined tree.
                    if merge_group_conflict
                        && has_selector
                        && let Some(narrowed) = narrow_conflict(
                            settings,
                            scratch,
                            worktree,
                            &round_class_base,
                            &class,
                            match source {
                                RunSource::Admitted { stages, .. } => stages,
                                RunSource::Standalone
                                | RunSource::ModeRead
                                | RunSource::Publication { .. } => &[],
                            },
                            &mut log,
                        )
                    {
                        base_sha.clone_from(&narrowed.comparison);
                        class_base = narrowed.comparison;
                        empty_narrowed_conflict =
                            narrowed.unchanged_tree && narrowed.class.empty_diff;
                        class = narrowed.class;
                        conflict_source = narrowed.requires_pass.then_some(narrowed.source);
                    }
                    if merge_group_conflict {
                        merge_group = Some(MergeGroupContext::from_class(&class));
                    }
                } else {
                    previewed = true;
                    ci_fallback = Some(CiFallback::SelectionUnread);
                    class_base = round_class_base.clone();
                    // A request naming the observed live landing tip
                    // already pins the whole branch. Cached origin may
                    // still point at an older tip.
                    let branch_preview = deferred && class_base != target_sha;
                    if branch_preview {
                        class = branch;
                    } else if !pinned_comparison {
                        class = read(&class_base, &mut log)?;
                    }
                    loop {
                        if ci_event == "merge_group" {
                            merge_group = Some(
                                MergeGroupContext::from_class(&class)
                                    .and_then(|context| context.prepare_preview(&preview_context)),
                            );
                        }
                        let context_failed = matches!(merge_group, Some(Err(_)));
                        let preview_base = if deferred && !base_sha.is_empty() {
                            class.base.as_deref().unwrap_or(&base_sha)
                        } else {
                            &base_sha
                        };
                        if class.fallback.is_none() && !context_failed {
                            preview = preview_selection(
                                settings,
                                worktree,
                                &class,
                                &paths_file,
                                merge_group.as_ref().map(|_| preview_context.as_path()),
                                preview_base,
                                requested,
                                ci_env(&ci_event, ""),
                                &mut log,
                            )?;
                        }
                        if context_failed
                            || matches!(
                                preview.selection.as_deref(),
                                Some("selection=all" | "selection=subset")
                            )
                        {
                            mode = ValidateMode::Ci;
                            ci_fallback = None;
                            if deferred
                                && !base_sha.is_empty()
                                && let Some(base) = &class.base
                            {
                                base_sha.clone_from(base);
                            }
                            break;
                        }
                        // A narrower stamped comparison may have a readable
                        // selector where the branch-wide queue preview did
                        // not. It must execute locally and owns its paths
                        // and context. An identical or unreadable comparison
                        // keeps the range/full fallback.
                        if !deferred
                            || !branch_preview
                            || class_base.is_empty()
                            || class.base.as_deref() == Some(class_base.as_str())
                        {
                            break;
                        }
                        deferred = false;
                        class = read(&class_base, &mut log)?;
                        preview = Preview::default();
                    }
                }
            }
            CiAdmission::Fallback(cause) => ci_fallback = Some(cause),
        }
        if mode != ValidateMode::Ci && !pinned_comparison {
            class = read(&class_base, &mut log)?;
        }
    }
    if mode != ValidateMode::Full && mode != ValidateMode::Ci {
        // The range command where declared, else the whole battery.
        mode = if settings.validate.range_cmd.is_some() {
            ValidateMode::Range
        } else {
            ValidateMode::Full
        };
        if mode == ValidateMode::Full && !publication_docs {
            base_sha.clear();
        }
    }
    if docs_mode {
        mode = ValidateMode::Docs;
    }
    let mut cmd = match mode {
        ValidateMode::Full => settings
            .validate
            .cmd
            .clone()
            .ok_or(Error::ValidateCmdEmpty {
                setting: "DEV_VALIDATE_CMD",
            })?,
        ValidateMode::Range => settings.validate.range_cmd.clone().unwrap_or_default(),
        ValidateMode::Ci => String::new(),
        ValidateMode::Docs => text_cmd(&settings.validate).unwrap_or_default(),
    };
    if mode != ValidateMode::Ci {
        merge_group = None;
    }
    let context_failed = matches!(merge_group, Some(Err(_)));
    let conflict_pr_pending = req.restack_conflict
        && ci_event == "pull_request"
        && settings.validate.selection_cmd.is_none();
    // Only an admitted queue deferral previews without executing the
    // selector. An unreadable context still fails validation.
    let mut scoped = mode == ValidateMode::Ci
        && worker_selection
        && if merge_group_conflict {
            !deferred
        } else {
            !deferred || context_failed
        }
        && settings.validate.selection_cmd.is_some();
    // The selector's own preview for a local run, and the scoped start
    // where CI cannot see the head yet.
    if !docs_mode
        && !req.reproduce
        && worker_selection
        && mode != ValidateMode::Ci
        && !previewed
        && settings.validate.selection_cmd.is_some()
    {
        let preview_base = if req.restack_conflict {
            &round_class_base
        } else {
            &base_sha
        };
        preview = preview_selection(
            settings,
            worktree,
            &class,
            &paths_file,
            None,
            preview_base,
            requested,
            ci_env(
                &ci_event,
                ci_fallback.map(CiFallback::word).unwrap_or_default(),
            ),
            &mut log,
        )?;
        // An all selection CI does not take runs scoped where its class is
        // uncovered: the selector's own suites, not the whole battery to
        // its bound.
        if preview.selection.as_deref() == Some("selection=all")
            && ci_fallback == Some(CiFallback::ClassUncovered)
        {
            scoped = true;
            // A selector still compares the pinned base when it replaces the full battery.
            if req.restack_conflict {
                base_sha.clone_from(&round_class_base);
            }
        }
    }
    if scoped {
        cmd = settings.validate.selection_cmd.clone().unwrap_or_default();
        if mode == ValidateMode::Ci && !merge_group_conflict {
            // Keep the comparison that the captured paths actually used.
            // A second merge-base read can observe a moved remote ref.
            class_base = class
                .base
                .as_deref()
                .filter(|base| class.paths_read && full_object_id(base))
                .unwrap_or_default()
                .to_owned();
        } else if class_base.is_empty() && !context_failed {
            let Some(branch) = base_branch(settings, worktree, &mut log)? else {
                return Err(Error::ValidateUnreadable {
                    read: "scoped-base",
                    cause: "the base branch could not be resolved".to_owned(),
                });
            };
            let Some(mb) = git(
                worktree,
                "merge-base-scoped",
                &["merge-base", "HEAD", &format!("origin/{branch}")],
                &mut log,
            )?
            else {
                return Err(Error::ValidateUnreadable {
                    read: "scoped-base",
                    cause: format!("no merge base with origin/{branch}"),
                });
            };
            class_base = mb.trim().to_owned();
        }
    } else if mode == ValidateMode::Ci
        && !(merge_group_conflict && deferred)
        && !conflict_pr_pending
    {
        class_base.clear();
    }
    if docs_mode {
        mode = ValidateMode::Docs;
        scoped = settings.validate.selection_cmd.is_some();
        cmd = settings
            .validate
            .selection_cmd
            .clone()
            .or_else(|| text_cmd(&settings.validate))
            .unwrap_or_default();
        preview = if scoped {
            preview_selection(
                settings,
                worktree,
                &class,
                &paths_file,
                None,
                &base_sha,
                ValidateMode::Docs,
                ci_env("", ""),
                &mut log,
            )?
        } else {
            Preview::default()
        };
        ci_fallback = None;
    }
    // Deferral records the captured comparison. A default dev request may
    // carry no base, and a conflict restack may narrow from its pinned base.
    let queue_deferred = if deferred
        && mode == ValidateMode::Ci
        && !scoped
        && let Some(Ok(context)) = &merge_group
    {
        Some(context.base.clone())
    } else {
        None
    };
    Ok(Settled {
        mode,
        ci_fallback,
        ci_event,
        cause,
        base_sha,
        conflict_base,
        conflict_source,
        empty_narrowed_conflict,
        class,
        class_base,
        scoped,
        queue_deferred,
        cmd,
        preview,
        merge_group,
        log,
    })
}

/// A scoped CI pass answers only the same selector invocation on the
/// exact tree. Required CI still owes its own result after publication.
fn scoped_pass(
    stages: &[Stage],
    proof: &Proof,
    paths: &[String],
    merge_group: Option<&MergeGroupContext>,
    source: RunSource,
) -> Option<String> {
    crate::ops::proof::scoped_pass(stages, &proof.tree, |stage| {
        let Some(prior) = stage.proof.as_ref() else {
            return false;
        };
        if matches!(source, RunSource::Admitted { .. })
            && (stage.round_id.is_none()
                || !stage.job.as_ref().is_some_and(|job| {
                    matches!(
                        job.runner.as_deref(),
                        Some("attached" | "setsid" | "systemd")
                    )
                })
                || prior.ci_event != proof.ci_event
                || prior.paths_hash != proof.paths_hash)
        {
            return false;
        }
        let Some(run) = stage
            .run_dir
            .as_deref()
            .and_then(|dir| files::RunFile::read(Path::new(dir)).ok())
        else {
            return false;
        };
        prior.base == proof.base
            && prior.class_base == proof.class_base
            && run.get("ci-event") == proof.ci_event.as_deref().unwrap_or_default()
            && prior.class == proof.class
            && prior.docs_only == proof.docs_only
            && prior.finding_prefix == proof.finding_prefix
            && (proof.selection == "unreported"
                || run.get("selection").is_empty()
                || run.get("selection") == proof.selection)
            && prior.cmd == proof.cmd
            && fs::read_to_string(run.dir.join("paths"))
                .is_ok_and(|text| text.lines().eq(paths.iter().map(String::as_str)))
            && merge_group.is_none_or(|context| {
                MergeGroupContext::read(&run.dir.join(MERGE_GROUP_CONTEXT_FILE))
                    .is_ok_and(|prior| prior == *context)
            })
            && scoped_executed(&run)
    })
}

/// A host returns the executor's sentinel and timing. Its execution
/// marker stays in the host's copy of the run.
fn scoped_executed(run: &files::RunFile) -> bool {
    !run.get("host").is_empty() || executed_locally(&run.dir).is_ok_and(|attempted| attempted)
}

pub(crate) fn executed_locally(run_dir: &Path) -> std::io::Result<bool> {
    fs::read_to_string(run_dir.join("execution")).map(|mark| mark == "attempted\n")
}

#[derive(Clone, Copy)]
enum RunSource<'a> {
    /// A start no round admitted.
    Standalone,
    /// `--resolve-mode`'s read of the mode a standalone start resolves,
    /// which starts nothing and so refuses nothing a start would.
    ModeRead,
    Publication {
        head: &'a str,
    },
    Admitted {
        stages: &'a [Stage],
        purpose: StartPurpose<'a>,
    },
}

fn settle_final(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    req: &StartRequest,
    (head, target): (&str, Option<&str>),
    env: &Env,
) -> Result<Settled> {
    let mut log = String::new();
    let base = req
        .base
        .as_deref()
        .filter(|base| full_object_id(base))
        .ok_or_else(|| files::unreadable("final-comparison", "expected a full commit ID"))?;
    let commit = |rev: &str, log: &mut String| {
        git(
            worktree,
            "final-publication-revision",
            &["rev-parse", "--verify", "--end-of-options", rev],
            log,
        )
        .and_then(|found| found.ok_or_else(|| files::unreadable("final-publication-revision", rev)))
    };
    if commit("HEAD^{commit}", &mut log)?.trim() != head {
        return Err(files::unread_value(
            "publication-snapshot",
            "expected-head",
            head,
        ));
    }
    let tree = commit(&format!("{head}^{{tree}}"), &mut log)?
        .trim()
        .to_owned();
    let class = classify(settings, scratch, worktree, Some(base), head, &mut log)?;
    if class.tree != tree || class.base.as_deref() != Some(base) {
        return Err(files::unread_value(
            "publication-snapshot",
            "expected-head",
            head,
        ));
    }
    let roots = agent_runtime::settings::roots(worktree)?;
    let reference = match target {
        Some(target) => {
            let reference = format!("refs/remotes/origin/{target}");
            if git(
                worktree,
                "final-publication-target",
                &["check-ref-format", &reference],
                &mut log,
            )?
            .is_none()
            {
                return Err(files::unreadable("final-publication-target", target));
            }
            reference
        }
        None => crate::repo::publication_base(&settings.roots.project, &roots.common)
            .map_err(|cause| files::unreadable("final-publication-target", cause))?,
    };
    let branch = reference
        .strip_prefix("refs/remotes/origin/")
        .ok_or_else(|| files::unreadable("final-publication-target", &reference))?;
    let cached = commit(&format!("{reference}^{{commit}}"), &mut log)?;
    let delta = |tip: &str| {
        final_delta(
            settings,
            worktree,
            (head, &tree, base),
            QueueTarget {
                checkout: worktree,
                branch,
                tip,
                pull_bound: false,
            },
            env,
        )
    };
    let final_delta = match delta(cached.trim()) {
        Err(error) if error.key() == QUEUE_PUBLICATION_BASE_MOVED => {
            let live = error
                .fields()
                .into_iter()
                .find(|(key, _)| key == "live")
                .map(|(_, value)| value)
                .ok_or(error)?;
            delta(&live)?
        }
        answer => answer?,
    }
    .ok_or_else(|| files::unread_value("final-publication-unadmitted", "head", head))?;
    Ok(Settled {
        mode: ValidateMode::Ci,
        ci_fallback: None,
        ci_event: "merge_group".to_owned(),
        cause: None,
        base_sha: base.to_owned(),
        conflict_base: None,
        conflict_source: None,
        empty_narrowed_conflict: false,
        class,
        class_base: base.to_owned(),
        scoped: true,
        queue_deferred: None,
        cmd: settings.validate.selection_cmd.clone().unwrap_or_default(),
        preview: Preview::default(),
        merge_group: Some(Ok(final_delta)),
        log,
    })
}

fn final_checkout(worktree: &Path, head: &str, tree: &str) -> std::result::Result<(), String> {
    let mut log = String::new();
    let mut read = |args: &[&str]| {
        git(worktree, "final-publication-snapshot", args, &mut log)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| log.trim().to_owned())
    };
    let state = read(&[
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ])?;
    if !state.is_empty() {
        return Err("worktree dirty".to_owned());
    }
    let actual = read(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    let actual_tree = read(&["rev-parse", "--verify", "HEAD^{tree}"])?;
    if actual.trim() != head || actual_tree.trim() != tree {
        return Err(format!(
            "head={} tree={}",
            actual.trim(),
            actual_tree.trim()
        ));
    }
    Ok(())
}

/// Resolve the run from the declaration and the worktree, reading
/// everything and recording nothing.
fn resolve(
    settings: &Settings,
    scratch: &Scratch,
    worktree: &Path,
    stages: &[Stage],
    req: &StartRequest,
    source: RunSource,
    env: &Env,
) -> Result<Resolved> {
    let final_candidate = match source {
        RunSource::Admitted {
            purpose: StartPurpose::FinalPublication { head, target },
            ..
        } => Some((head, target)),
        _ => None,
    };
    let final_head = final_candidate.map(|(head, _)| head);
    let Settled {
        mode,
        ci_fallback,
        ci_event,
        cause,
        base_sha,
        conflict_base,
        conflict_source,
        empty_narrowed_conflict,
        class,
        class_base,
        scoped,
        queue_deferred,
        cmd,
        preview,
        merge_group,
        mut log,
    } = match final_candidate {
        Some(candidate) => settle_final(settings, scratch, worktree, req, candidate, env)?,
        None => settle(settings, scratch, worktree, req, source)?,
    };
    let finding_prefix = settings.validate.finding_prefix.clone().unwrap_or_default();
    let head = git(
        worktree,
        "rev-parse-head",
        &["rev-parse", "--verify", "-q", "HEAD^{commit}"],
        &mut log,
    )?
    .map(|s| s.trim().to_owned())
    .unwrap_or_default();
    if let Some(prepared) = final_head.or(match source {
        RunSource::Publication { head } => Some(head),
        _ => None,
    }) {
        let spec = format!("{prepared}^{{tree}}");
        let tree = git(
            worktree,
            "rev-parse-prepared-tree",
            &["rev-parse", "--verify", "--end-of-options", &spec],
            &mut log,
        )?;
        if head != prepared || tree.as_deref().map(str::trim) != Some(class.tree.as_str()) {
            return Err(files::unread_value("publication-snapshot", "head", &head));
        }
    }
    let selection = match preview.selection.as_deref() {
        Some("selection=all") => "all",
        Some("selection=subset") => "subset",
        _ => "unreported",
    }
    .to_owned();
    let mut proof = Proof {
        tree: class.tree.clone(),
        head,
        base: base_sha,
        mode,
        cause,
        caller: match final_head {
            Some(_) => FINAL_PUBLICATION.to_owned(),
            None => req.caller.clone(),
        },
        cmd,
        class: class.class.clone(),
        docs_only: class.docs_only,
        paths_hash: crate::ops::validate::paths_hash(&class.paths),
        scoped,
        selection,
        finding_prefix,
        poll_secs: req.poll,
        expected_secs: preview.expected_secs,
        class_base: (!class_base.is_empty()).then_some(class_base),
        ci_fallback: ci_fallback
            .filter(|_| mode != ValidateMode::Ci)
            .map(|cause| cause.word().to_owned()),
        ci_event: (mode == ValidateMode::Ci).then_some(ci_event),
        queue_deferred,
        class_fallback: class.fallback.clone(),
        reused: None,
    };
    let (merge_group, context_failure) = match merge_group {
        Some(Ok(context)) => (Some(context), None),
        Some(Err(reason)) => (None, Some(reason)),
        None => (None, None),
    };
    if !req.fresh
        && !req.reproduce
        && context_failure.is_none()
        && class.fallback.is_none()
        && !proof.tree.is_empty()
    {
        let pass = match mode {
            ValidateMode::Ci if final_head.is_some() => merge_group
                .as_ref()
                .and_then(|context| context.final_pass(settings, stages, &proof.head)),
            ValidateMode::Ci if scoped && !req.restack => {
                scoped_pass(stages, &proof, &class.paths, merge_group.as_ref(), source)
            }
            ValidateMode::Ci => None,
            _ if req.restack_conflict => None,
            _ => {
                let declaration = crate::ops::proof::Declaration::of(&settings.validate);
                crate::ops::validate::reuse(stages, &proof.tree, &proof.base, &declaration)
            }
        };
        proof.reused = pass.map(|run_dir| Reused::PassRun { run_dir });
    }
    let at = env.iso();
    let ran_nothing = match (&proof.reused, context_failure) {
        (_, Some(reason)) => Some(RanNothing {
            log: format!("runner=none merge-group-context: cause={reason}\n"),
            sentinel: format!("guard-exit=1 at={at}\n"),
        }),
        // An empty paths file can also mean classification fell back;
        // only a successful narrowing proves there are no paths to check.
        (None, None) if scoped && empty_narrowed_conflict => Some(RanNothing {
            log: "runner=none restack-conflict: no changed paths after narrowing\n".to_owned(),
            sentinel: format!("guard-exit=0 at={at}\n"),
        }),
        (None, None) if mode == ValidateMode::Ci && !scoped => Some(RanNothing {
            log: format!(
                "runner=none class={} ci-event={ci_event}: required CI validates this change\n",
                class.class,
                ci_event = proof.ci_event.as_deref().unwrap_or_default(),
            ),
            sentinel: format!("guard-exit=0 at={at}\n"),
        }),
        (Some(Reused::PassRun { run_dir }), None) => {
            let last = fs::read_to_string(Path::new(run_dir).join("log"))
                .ok()
                .and_then(|log| files::selection_line(&log).map(str::to_owned));
            let mut text = format!(
                "runner=none pass-run={run_dir}: that run passed this command over the same tree\n"
            );
            if let Some(last) = last {
                text.push_str(&last);
                text.push('\n');
            }
            Some(RanNothing {
                log: text,
                sentinel: format!("guard-exit=0 at={at}\n"),
            })
        }
        (None, None) => None,
    };
    // A foreground command forks through the github skill's group-leader
    // prefix, which runs perl; a detached one needs neither.
    if ran_nothing.is_none() && req.foreground {
        if !fs::metadata(group_leader(settings)).is_ok_and(|m| m.is_file()) {
            return Err(files::unreadable(
                "group-leader-missing",
                group_leader(settings).display(),
            ));
        }
        if crate::ready::on_path("perl").is_none() {
            return Err(files::unread_value("missing-command", "commands", "perl"));
        }
    }
    Ok(Resolved {
        proof,
        excused: None,
        conflict_base,
        conflict_source,
        class_log: log,
        paths: class.paths,
        merge_group,
        ran_nothing,
    })
}

// --- The run directory ------------------------------------------------------------

/// Why the executor may have only log growth as evidence of work.
fn quiet_clock_unavailable() -> Option<&'static str> {
    agent_runtime::process::tree(std::process::id())
        .err()
        .map(|unread| unread.cause)
}

/// The run's `start` record, line for line in the form the executor reads.
/// A host run records its host's kind and its item, the facts its stop
/// reads; never the provider's path, which the stop resolves from its own
/// settings.
fn start_record(
    worktree: &Path,
    proof: &Proof,
    start: u64,
    memory: &MemoryBound,
    host: Option<HostRun<'_>>,
) -> String {
    let mut text = String::new();
    let mut line = |l: String| {
        text.push_str(&l);
        text.push('\n');
    };
    line(format!("worktree={}", worktree.display()));
    line(format!("start={start}"));
    line(format!("poll-secs={}", proof.poll_secs));
    line(format!("quiet-secs={QUIET_SECS}"));
    if let Some(secs) = proof.expected_secs {
        line(format!("expected-secs={secs}"));
    }
    if let Some(cause) = quiet_clock_unavailable() {
        line(format!("quiet-clock=log-only cause={cause}"));
    }
    match memory {
        MemoryBound::Held { bytes, rule } => {
            line(format!("memory-bound={bytes}"));
            line(format!("rule={}", rule.word()));
        }
        MemoryBound::Unread { cause } => line(format!("memory-cap=unavailable cause={cause}")),
    }
    line(format!("class={}", proof.class));
    line(format!("docs-only={}", proof.docs_only));
    line(format!("validate-mode={}", proof.mode.word()));
    if matches!(proof.selection.as_str(), "all" | "subset") {
        line(format!("selection={}", proof.selection));
    }
    if proof.scoped {
        line("scoped=true".to_owned());
    }
    line(format!("validate-base={}", proof.base));
    if let Some(cause) = &proof.ci_fallback {
        line(format!("ci-fallback={cause}"));
    }
    if let Some(class_base) = &proof.class_base {
        line(format!("class-base={class_base}"));
    }
    if let Some(event) = &proof.ci_event {
        line(format!("ci-event={event}"));
    }
    if proof.caller == FINAL_PUBLICATION {
        line(format!("purpose={FINAL_PUBLICATION}"));
    }
    if let Some(Reused::PassRun { run_dir }) = &proof.reused {
        line(format!("pass-run={run_dir}"));
    }
    // A prefix holding a newline begins no log line: the record names none,
    // so the run is never reuse evidence.
    if !proof.finding_prefix.is_empty() && !proof.finding_prefix.contains('\n') {
        line(format!("finding-prefix={}", proof.finding_prefix));
    }
    line(format!("head={}", proof.head));
    if !proof.tree.is_empty() {
        line(format!("tree={}", proof.tree));
    }
    if let Some(HostRun { kind, item }) = host {
        line(format!("host={kind}"));
        line(format!("item={item}"));
    }
    text
}

/// What a host run's start records of its host: the kind its capability
/// line declares, and the item that admitted it.
#[derive(Clone, Copy)]
pub(super) struct HostRun<'a> {
    pub(super) kind: &'a str,
    pub(super) item: &'a str,
}

/// Write the run directory the executor reads: refused `run-exists` where
/// it stands already, since a poll would read its records as this run's,
/// and `run-dir-unwritable` with the file where a write fails. The refusal
/// opens with its key, which a wait on the run reports.
#[allow(
    clippy::disallowed_methods,
    reason = "the run directory's files are the executor's inputs, each written whole; the inventory is replaced by rename"
)]
fn write_run_dir(
    worktree: &Path,
    run_dir: &Path,
    resolved: &Resolved,
    start: u64,
    locking: Locking,
    memory: &MemoryBound,
    host: Option<HostRun<'_>>,
) -> std::result::Result<(), String> {
    let unwritable =
        |name: &str, e: &dyn std::fmt::Display| format!("run-dir-unwritable file={name} cause={e}");
    fs::create_dir_all(worktree.join("tmp")).map_err(|e| unwritable("tmp", &e))?;
    match fs::create_dir(run_dir) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err("run-exists".to_owned()),
        Err(e) => return Err(unwritable("run-dir", &e)),
    }
    let write = |name: &str, text: &str| {
        fs::write(run_dir.join(name), text).map_err(|e| unwritable(name, &e))
    };
    // The job's error log stands before any other record, so a directory
    // holding neither it nor an executor's claim is a start whose child
    // never ran (`files::unstarted`).
    write("job.err", "")?;
    write("class.log", &resolved.class_log)?;
    let mut paths = resolved.paths.join("\n");
    if !resolved.paths.is_empty() {
        paths.push('\n');
    }
    write("paths", &paths)?;
    write("cmd", &resolved.proof.cmd)?;
    if let Some(excused) = &resolved.excused {
        write(EXCUSED_FILE, excused)?;
    }
    if let Some(context) = &resolved.merge_group {
        let json = serde_json::to_string(context).map_err(|error| {
            format!("run-dir-unwritable file={MERGE_GROUP_CONTEXT_FILE} cause={error}")
        })?;
        write(MERGE_GROUP_CONTEXT_FILE, &json)?;
    }
    // A wait on a queued run reads the run as started once `start` exists,
    // so the record lands whole by a rename, never seen half written.
    let mut start_text = start_record(worktree, &resolved.proof, start, memory, host);
    // record-push requires this base even when validation falls back to a
    // full or docs check that carries no comparison base of its own.
    if let Some(base) = &resolved.conflict_base {
        start_text.push_str(&format!("restack-conflict-base={base}\n"));
    }
    if let Some(source) = &resolved.conflict_source {
        start_text.push_str(&format!("restack-conflict-source={source}\n"));
    }
    if let Some(comparison) = &resolved.proof.queue_deferred
        && resolved.conflict_base.is_some()
    {
        start_text.push_str(&format!("queue-deferred={comparison}\n"));
    }
    write(".start", &start_text)?;
    fs::rename(run_dir.join(".start"), run_dir.join("start"))
        .map_err(|e| unwritable("start", &e))?;
    record::locked(&worktree.join("tmp").join(RUN_INDEX), locking, || {
        let dirs = files::run_dirs(worktree)?;
        let mut names: Vec<_> = dirs
            .iter()
            .filter_map(|dir| dir.file_name()?.to_str())
            .collect();
        names.sort();
        let mut index = String::from("dev-validate-runs-v1\n");
        for name in names {
            index.push_str(name);
            index.push('\n');
        }
        let scratch = worktree
            .join("tmp")
            .join(format!(".{RUN_INDEX}.{}", std::process::id()));
        fs::write(&scratch, index)
            .and_then(|_| fs::rename(&scratch, worktree.join("tmp").join(RUN_INDEX)))
            .map_err(|e| files::unreadable("run-index", e))
    })
    .map_err(|e| unwritable(RUN_INDEX, &e))?;
    if let Some(ran_nothing) = &resolved.ran_nothing {
        write("log", &ran_nothing.log)?;
        let at = ran_nothing
            .sentinel
            .split(' ')
            .find_map(|f| f.strip_prefix("at="))
            .unwrap_or_default()
            .trim_end()
            .to_owned();
        write(
            "timing",
            &format!("started-at={at}\nended-at={at}\nseconds=0\n"),
        )?;
        write("exit", &ran_nothing.sentinel)?;
    }
    Ok(())
}

/// The `state=started` line, with the CI fallback cause appended where the
/// rules read fell back to a local run, so the dev agent sees why CI did
/// not take the change.
fn started_line(run_dir: &Path, proof: &Proof, memory: &MemoryBound) -> String {
    let class_fallback = proof
        .class_fallback
        .as_ref()
        .map(|c| format!(" class-fallback={c}"))
        .unwrap_or_default();
    let ci_fallback = proof
        .ci_fallback
        .as_ref()
        .map(|c| format!(" ci-fallback={c}"))
        .unwrap_or_default();
    let quiet_clock = quiet_clock_unavailable()
        .map(|cause| format!(" quiet-clock=log-only cause={cause}"))
        .unwrap_or_default();
    let expected = proof
        .expected_secs
        .map(|secs| format!("expected-secs={secs} "))
        .unwrap_or_default();
    format!(
        "state=started run-dir={rd} log={rd}/log sentinel={rd}/exit {expected}quiet-secs={QUIET_SECS}{quiet_clock} poll-secs={} {} class={} docs-only={}{class_fallback}{ci_fallback}",
        proof.poll_secs,
        memory.words(),
        proof.class,
        proof.docs_only,
        rd = run_dir.display(),
    )
}

/// The least memory bound a start takes: a cgroup starved by a smaller one
/// can fail a kernel allocation and leave the host's root volume read-only.
const MEMORY_FLOOR: u64 = 1 << 30;

/// What set a run's memory bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// The room the host gave the start.
    Host,
    /// A consumer's `ORCH_VALIDATE_MEMORY_MAX`, at or under that room.
    Consumer,
}

impl Rule {
    fn word(self) -> &'static str {
        match self {
            Rule::Host => "host",
            Rule::Consumer => "consumer",
        }
    }
}

/// The memory a run's whole tree is held to, set once at its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemoryBound {
    Held {
        bytes: u64,
        rule: Rule,
    },
    /// The host's room could not be read: the run starts with no bound and
    /// its start says so.
    Unread {
        cause: &'static str,
    },
}

impl MemoryBound {
    /// The bound a launch hands its runner, where one is held.
    pub(crate) fn bytes(self) -> Option<u64> {
        match self {
            MemoryBound::Held { bytes, .. } => Some(bytes),
            MemoryBound::Unread { .. } => None,
        }
    }

    /// The start line's words for the bound.
    fn words(self) -> String {
        match self {
            MemoryBound::Held { bytes, rule } => {
                format!("memory-bound={bytes} rule={}", rule.word())
            }
            MemoryBound::Unread { cause } => format!("memory-cap=unavailable cause={cause}"),
        }
    }
}

/// The bound a start holds its run to, from the room this process's tree can
/// take now (`process::room`, read once per start).
pub(crate) fn memory_bound(settings: &crate::settings::ValidateSettings) -> Result<MemoryBound> {
    bound_of(
        consumer_value(settings)?,
        agent_runtime::process::room(
            Path::new("/proc"),
            Path::new("/sys/fs/cgroup"),
            std::process::id(),
        ),
    )
}

/// The bound from the room read and the consumer's value: the value where
/// one is set, which narrows the room and is the run's need, else the room.
/// A need over the room, the value or the [`MEMORY_FLOOR`], refuses the
/// start `memory-short need=<bytes> room=<bytes>` before the run is
/// recorded or launched: a run the host cannot hold is refused, never
/// widened past the host.
fn bound_of(
    value: Option<u64>,
    room: std::result::Result<u64, agent_runtime::reading::Unreadable>,
) -> Result<MemoryBound> {
    let room = match room {
        Ok(room) => room,
        Err(unread) => {
            return Ok(MemoryBound::Unread {
                cause: unread.cause,
            });
        }
    };
    let need = value.unwrap_or(MEMORY_FLOOR);
    if room < need {
        return Err(Error::Runtime(agent_runtime::Error::refused(
            "memory-short",
            &[("need", &need.to_string()), ("room", &room.to_string())],
        )));
    }
    Ok(match value {
        Some(bytes) => MemoryBound::Held {
            bytes,
            rule: Rule::Consumer,
        },
        None => MemoryBound::Held {
            bytes: room,
            rule: Rule::Host,
        },
    })
}

/// `ORCH_VALIDATE_MEMORY_MAX` as a start reads it: a whole number of bytes,
/// or of K, M, G or T in base 1024 as `systemd.resource-control(5)` spells
/// `MemoryMax=`, at least [`MEMORY_FLOOR`]; unset is none.
fn consumer_value(settings: &crate::settings::ValidateSettings) -> Result<Option<u64>> {
    let Some(text) = &settings.memory_max else {
        return Ok(None);
    };
    let (digits, shift) = match text.as_bytes().last() {
        Some(b'K') => (&text[..text.len() - 1], 10),
        Some(b'M') => (&text[..text.len() - 1], 20),
        Some(b'G') => (&text[..text.len() - 1], 30),
        Some(b'T') => (&text[..text.len() - 1], 40),
        _ => (text.as_str(), 0),
    };
    let bytes = (!digits.is_empty()
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| digits.parse::<u64>().ok())
    .flatten()
    .and_then(|n| n.checked_mul(1 << shift));
    match bytes {
        Some(bytes) if bytes >= MEMORY_FLOOR => Ok(Some(bytes)),
        Some(_) | None => Err(Error::Runtime(agent_runtime::Error::refused(
            "setting-invalid",
            &[
                ("key", crate::settings::VALIDATE_MEMORY_MAX_KEY),
                ("value", text),
                ("floor", "1G"),
            ],
        ))),
    }
}

/// Re-enter the starter's install so the detached job can resolve the
/// cache when it runs. The private prefix carries the starter key in case
/// setup has yet to place the current key's binary.
fn launcher_command(host_checkout: Option<&Path>) -> std::io::Result<Vec<String>> {
    use crate::watch::program::key_of;

    let through_wrapper = |wrapper: &Path, key: &str| {
        vec![
            wrapper.display().to_string(),
            "--validation-starter-key".into(),
            key.into(),
        ]
    };
    // A job can inherit the marker, but only the process the wrapper
    // exec'd can use its origin. The worktree and cwd never supply it.
    if let Ok(origin) = std::env::var("ORCH_RUNTIME_WRAPPER")
        && let Some((pid, wrapper)) = origin.split_once(':')
        && pid.parse::<u32>().ok() == Some(std::process::id())
        && let Some(argv0) = std::env::args_os().next()
        && let Some(key) = key_of(Path::new(&argv0))
    {
        let wrapper = Path::new(wrapper);
        if wrapper.is_absolute() && wrapper.file_name() == Some(OsStr::new("orch-runtime")) {
            return Ok(through_wrapper(wrapper, key));
        }
    }
    let exe = std::env::current_exe()?;
    // The host provider runs the keyed binary from the unit checkout's
    // setup directly. Linux appends " (deleted)" after an unlink.
    if let Some(checkout) = host_checkout
        && let Some(name) = exe.file_name().and_then(OsStr::to_str)
        && let Some(key) = key_of(Path::new(name.strip_suffix(" (deleted)").unwrap_or(name)))
    {
        let wrapper = crate::watch::overseer::scripts_dir(checkout).join("orch-runtime");
        if crate::ready::executable(&wrapper).is_none() {
            return Ok(through_wrapper(&wrapper, key));
        }
    }
    Ok(vec![exe.display().to_string()])
}

#[allow(
    clippy::disallowed_methods,
    reason = "the admitted validation launch uses the shared recorded launcher"
)]
fn ask_launcher(
    settings: &Settings,
    worktree: &Path,
    run_dir: &Path,
    item: &str,
    round: &str,
    bounds: agent_runtime::effects::job::Bounds,
) -> Launch {
    let command = match launcher_command(None) {
        Ok(command) => command,
        Err(e) => {
            return Launch::Refused {
                cause: format!("exe-unreadable cause={e}"),
            };
        }
    };
    // The job inherits this process's directory, which may stand in
    // another checkout than the one these settings were read for: it
    // reaches only the mailbox named on its command line, and asks no
    // server.
    let reach =
        agent_runtime::controller::run::reach_words(&crate::effects::fleet_mailbox(settings));
    let state = settings.state_dir.display().to_string();
    let rd = run_dir.display().to_string();
    let mut args: Vec<&str> = command.iter().map(String::as_str).collect();
    args.extend([
        "--state-dir",
        &state,
        "validate",
        "run",
        "--item",
        item,
        "--round",
        round,
        "--run-dir",
        &rd,
    ]);
    args.extend(reach.iter().map(String::as_str));
    let name = format!(
        "validate-{}",
        worktree.file_name().unwrap_or_default().to_string_lossy()
    );
    // The unit name takes the key whole, and a unit name is bounded at 255
    // characters (`systemd.unit(5)`): the run directory's own name keys it,
    // never its path.
    let key = run_dir.file_name().unwrap_or_default().to_string_lossy();
    let answer = agent_runtime::effects::job::launch_recorded(
        &name,
        &key,
        &run_dir.join("runner"),
        &args,
        Some(&run_dir.join("job.err")),
        bounds,
        &agent_runtime::clock::SystemClock,
    );
    answer.answer()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the foreground executor records its owner before it starts a command"
)]
fn attached(run_dir: &Path, env: &Env) -> Launch {
    let Some(owner) = &env.owner else {
        return Launch::Refused {
            cause: "owner-unreadable".to_owned(),
        };
    };
    let line = "runner=attached".to_owned();
    if let Err(e) = fs::write(
        run_dir.join("runner"),
        format!(
            "runner=attached\npid={}\nstart={}\nline={line}\n",
            owner.pid, owner.start
        ),
    ) {
        return Launch::Refused {
            cause: format!("runner-unwritable cause={e}"),
        };
    }
    Launch::Started {
        runner: "attached".to_owned(),
        unit: None,
        pid: u32::try_from(owner.pid).ok(),
        start: Some(owner.start.clone()),
        line,
    }
}

/// The refusal a start answers for a launch that did not start its run:
/// `launch-failed` for a refused one, `launch-unanswered` for one that may
/// run, whose handle the error's text keeps.
pub(super) fn launch_refusal(run_dir: String, launch: Launch) -> Result<()> {
    match launch {
        Launch::Started { .. } => Ok(()),
        Launch::Refused { cause } => Err(Error::ValidateLaunchFailed { run_dir, cause }),
        Launch::Unanswered { cause } => Err(Error::ValidateLaunchUnanswered { run_dir, cause }),
    }
}

/// Start a validation run: read, record, launch. A start refused before it
/// records the run, other than `run-live`, leaves the refusal's key on the
/// run's admitted stage, the named one or the round's open admission, which
/// stays open for the next start under the same id. A refusal that cannot
/// be written refuses `refusal-unrecorded`, holding the refusal, since a
/// wait on the run would read it as queued; a write refused because the
/// record cannot be read leaves the refusal as it stood.
pub fn start(
    settings: &Settings,
    req: &StartRequest,
    env: &Env,
    locking: Locking,
) -> Result<StartReply> {
    start_on(
        settings,
        req,
        (None, StartPurpose::Round),
        None,
        env,
        locking,
    )
}

/// The text entry supplies its canonical `--worktree` and, where set, the
/// provider `--host` resolved from its settings. The JSON start names only
/// the admission and takes its checkout from the item record.
fn start_on(
    settings: &Settings,
    req: &StartRequest,
    (requested_worktree, purpose): (Option<&Path>, StartPurpose<'_>),
    host: Option<&str>,
    env: &Env,
    locking: Locking,
) -> Result<StartReply> {
    if req.caller == FINAL_PUBLICATION {
        return Err(files::unread_value(
            "reserved-caller",
            "caller",
            &req.caller,
        ));
    }
    let (item, round) = match (&req.item, &req.round, &req.run_dir) {
        (Some(item), Some(round), _) => (item.clone(), round.clone()),
        (_, _, Some(run_dir)) => item_of_run_dir(&settings.state_dir, run_dir)?,
        (_, _, None) => {
            return Err(Error::RunUnadmitted {
                run_dir: String::new(),
            });
        }
    };
    let path = state::item_path(&settings.state_dir, &item);
    let recorded = std::cell::Cell::new(false);
    let error = match start_admitted(
        settings,
        req,
        (requested_worktree, purpose),
        host,
        env,
        locking,
        item,
        round.clone(),
        &recorded,
    ) {
        Ok(reply) => return Ok(reply),
        Err(error) => error,
    };
    // A `run-live` refusal ends no wait on the run: its seat waits for the
    // live run and starts again under the same id, so the run stays queued.
    if recorded.get() || matches!(error, Error::RunLive { .. }) {
        return Err(error);
    }
    let write = apply(
        &path,
        Validate::Refuse(RecordRefusal {
            round_id: round.clone(),
            run_dir: req.run_dir.clone(),
            cause: error.key().to_owned(),
        }),
        env,
        locking,
    );
    match write {
        // A missing record holds no admission for a wait to follow, and a
        // wait's own read of a record that will not parse refuses as the
        // write did, so neither leaves a wait reading the run as queued. A
        // write-side failure, I/O or the lock, leaves the record reading.
        Err(write)
            if !matches!(
                write,
                Error::Runtime(
                    agent_runtime::Error::RecordMissing { .. }
                        | agent_runtime::Error::Json { .. }
                        | agent_runtime::Error::RecordShape { .. }
                )
            ) =>
        {
            Err(Error::RefusalUnrecorded {
                round_id: round,
                run_dir: req.run_dir.clone(),
                refused: Box::new(error),
                write: Box::new(write),
            })
        }
        _ => Err(error),
    }
}

/// The start of an admitted run; `recorded` turns true once the run's stage
/// holds its record.
#[allow(
    clippy::disallowed_methods,
    reason = "validation admission serializes the host check, stage record and launch under the worktree lock"
)]
#[allow(
    clippy::too_many_arguments,
    reason = "the start's settings, request, host, store and identity, each read once here"
)]
fn start_admitted(
    settings: &Settings,
    req: &StartRequest,
    (requested_worktree, purpose): (Option<&Path>, StartPurpose<'_>),
    host: Option<&str>,
    env: &Env,
    locking: Locking,
    item: String,
    round: String,
    recorded: &std::cell::Cell<bool>,
) -> Result<StartReply> {
    let path = state::item_path(&settings.state_dir, &item);
    let snapshot = load(&path)?.ok_or_else(|| {
        Error::Runtime(agent_runtime::Error::RecordMissing { path: path.clone() })
    })?;
    let worktree: Option<String> = record::field(&path, &snapshot.doc, "worktree")?;
    let worktree = worktree
        .filter(|w| !w.is_empty())
        .ok_or_else(|| Error::WorktreeUnrecorded { path: path.clone() })?;
    let worktree = fs::canonicalize(&worktree)
        .map_err(|e| files::unreadable("registered-worktree", format!("{worktree}: {e}")))?;
    let metadata = fs::metadata(&worktree).map_err(|e| {
        files::unreadable(
            "registered-worktree",
            format!("{}: {e}", worktree.display()),
        )
    })?;
    if !metadata.is_dir() {
        return Err(files::unreadable("registered-worktree", worktree.display()));
    }
    // The entry builds its run directory from --worktree. An explicitly
    // admitted run directory can name another checkout than the item's.
    if let Some(requested) = requested_worktree
        && requested != worktree
    {
        return Err(agent_runtime::Error::refused(
            "worktree-mismatch",
            &[
                ("requested", &requested.to_string_lossy()),
                ("registered", &worktree.to_string_lossy()),
            ],
        )
        .into());
    }
    fs::create_dir_all(worktree.join("tmp")).map_err(|e| files::unreadable("tmp", e))?;
    let memory = memory_bound(&settings.validate)?;
    record::locked(&worktree.join("tmp/validation-start"), locking, || {
        let snapshot = load(&path)?.ok_or_else(|| {
            Error::Runtime(agent_runtime::Error::RecordMissing { path: path.clone() })
        })?;
        let mut stages = snapshot.view::<ItemState>(&path)?.stages;
        if let Some((dir, _)) = files::live(&worktree)? {
            return Err(Error::RunLive {
                round_id: round,
                run_dir: dir.display().to_string(),
            });
        }
        // One run at a time per round, judged before the worktree is read.
        // The settle reads each open started run once: a live or unreadable
        // one refuses, and one whose job is gone closes in its own
        // transition whatever the start then answers, its end notice sent
        // by the owed walk before the next run launches.
        if stages
            .iter()
            .any(|s| crate::ops::validate::open_started(s, &round))
        {
            let settled = apply(
                &path,
                Validate::Settle(SettleRound {
                    round_id: round.clone(),
                }),
                env,
                locking,
            )?;
            let Validated::Settle(settled) = settled else {
                unreachable!("a settle reports its settle")
            };
            for run in settled.runs {
                match run.state {
                    RunState::Live { .. } | RunState::LiveUnit { .. } => {
                        return Err(Error::RunLive {
                            round_id: round,
                            run_dir: run.run_dir,
                        });
                    }
                    RunState::Unreadable { cause } => {
                        return Err(Error::ValidateUnreadable {
                            read: "run-job",
                            cause: format!("{}: {cause}", run.run_dir),
                        });
                    }
                    RunState::Closed { .. } => {}
                }
            }
            run::deliver_owed(
                settings,
                &crate::effects::fleet_mailbox(settings),
                &path,
                env,
                locking,
            )?;
            stages = load(&path)?
                .ok_or_else(|| {
                    Error::Runtime(agent_runtime::Error::RecordMissing { path: path.clone() })
                })?
                .view::<ItemState>(&path)?
                .stages;
        }
        // A host runs the lane's commit, so the worktree must stand at it,
        // and the host must declare that it runs a unit.
        let kind = host
            .map(|host| run::host_ready(&worktree, host))
            .transpose()?;
        let scratch = Scratch::new(env)?;
        let round_stage = state::round_stage(&stages, &round);
        if matches!(purpose, StartPurpose::FinalPublication { .. })
            && round_stage.is_some_and(|stage| stage.exception.is_some())
        {
            return Err(files::unread_value(
                "final-publication-exception",
                "round",
                &round,
            ));
        }
        let mut resolved = resolve(
            settings,
            &scratch,
            &worktree,
            &stages,
            req,
            RunSource::Admitted {
                stages: &stages,
                purpose,
            },
            env,
        )?;
        resolved.excused = round_stage
            .and_then(|stage| stage.exception.as_ref())
            .map(|exception| exception.excused.csv());
        let run_dir_given = req.run_dir.clone().or_else(|| {
            stages
                .iter()
                .rev()
                .find(|s| {
                    s.kind == StageKind::Validate
                        && s.round_id.as_deref() == Some(&round)
                        && s.end.is_none()
                })
                .and_then(|s| s.run_dir.clone())
        });
        // The record: the proof and the launcher's record path on the stage,
        // before the run directory exists and before the launcher is asked.
        let started = apply(
            &path,
            Validate::Start(Box::new(RecordStart {
                round_id: round.clone(),
                run_dir: run_dir_given,
                proof: resolved.proof.clone(),
            })),
            env,
            locking,
        )?;
        let Validated::Start(started) = started else {
            unreachable!("a start reports its start")
        };
        recorded.set(true);
        let (run_id, run_dir, start_secs) = (started.run_id, started.run_dir, started.start);
        let run_dir_path = PathBuf::from(&run_dir);
        let launched = match write_run_dir(
            &worktree,
            &run_dir_path,
            &resolved,
            start_secs,
            locking,
            &memory,
            kind.map(|kind| HostRun { kind, item: &item }),
        ) {
            Err(cause) => Launch::Refused { cause },
            Ok(()) => match &resolved.ran_nothing {
                Some(_) => Launch::Started {
                    runner: "none".to_owned(),
                    unit: None,
                    pid: None,
                    start: None,
                    line: "runner=none".to_owned(),
                },
                // A host run's executor asks its host from the caller's
                // process tree, as a foreground run executes there.
                None if req.foreground || host.is_some() => attached(&run_dir_path, env),
                None => ask_launcher(
                    settings,
                    &worktree,
                    &run_dir_path,
                    &item,
                    &round,
                    agent_runtime::effects::job::Bounds {
                        memory: memory.bytes(),
                        outlives_oom: false,
                    },
                ),
            },
        };
        let recorded = apply(
            &path,
            Validate::Launch(RecordLaunch {
                round_id: round.clone(),
                run_dir: run_dir.clone(),
                launch: launched.clone(),
            }),
            env,
            locking,
        )?;
        let Validated::Launch(recorded) = recorded else {
            unreachable!("a launch reports its launch")
        };
        launch_refusal(run_dir.clone(), launched)?;
        let mut outcome = recorded.outcome;
        if resolved.ran_nothing.is_some() {
            // The run ran nothing and its sentinel stands: the stage closes now,
            // and the caller holds the verdict, so no notice is owed.
            let sentinel = fs::read_to_string(run_dir_path.join("exit")).unwrap_or_default();
            let word = crate::ops::validate::sentinel_outcome(sentinel.trim_end())
                .unwrap_or(StageOutcome::Lost);
            let ended = apply(
                &path,
                Validate::End(RecordEnd {
                    round_id: round.clone(),
                    run_dir: run_dir.clone(),
                    outcome: word,
                    end: None,
                    seconds: None,
                    selection: None,
                    notify: false,
                }),
                env,
                locking,
            )?;
            if let Validated::End(ended) = ended {
                outcome = ended.outcome;
            }
        }
        let job = load(&path)?
            .and_then(|s| s.view::<ItemState>(&path).ok())
            .and_then(|item| {
                item.stages.into_iter().find(|s| {
                    s.kind == StageKind::Validate && s.run_dir.as_deref() == Some(&run_dir)
                })
            })
            .and_then(|s| s.job);
        let proof = &resolved.proof;
        Ok(StartReply {
            item,
            round_id: round,
            run_id,
            log: format!("{run_dir}/log"),
            sentinel: format!("{run_dir}/exit"),
            poll_secs: proof.poll_secs,
            class: proof.class.clone(),
            docs_only: proof.docs_only,
            class_fallback: proof.class_fallback.clone(),
            mode: proof.mode,
            base: proof.base.clone(),
            started_line: started_line(&run_dir_path, proof, &memory),
            launched: resolved.ran_nothing.is_none(),
            job,
            outcome,
            run_dir,
        })
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the start rows create and inspect isolated admission and checkout fixtures"
)]
mod tests {
    use super::*;
    use agent_runtime::reading::Unreadable;
    use agent_runtime::settings::Roots;
    use serde_json::json;

    #[test]
    fn an_admitted_start_refuses_an_unreadable_registered_worktree() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let requested = root.join("requested");
        let missing = root.join("missing");
        let run_dir = run_dir_of(&requested, "20261129T000000Z-1");
        fs::create_dir_all(run_dir.parent().unwrap()).unwrap();

        let settings = crate::settings::load(
            &Roots {
                project: requested.clone(),
                common: root.clone(),
            },
            &[],
            &crate::settings::Flags {
                state_dir: Some(root.join("state")),
                private_env: false,
            },
        )
        .unwrap();
        let path = state::item_path(&settings.state_dir, "KEN-1");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let req = StartRequest {
            item: None,
            round: None,
            run_dir: Some(run_dir.to_str().unwrap().to_owned()),
            base: None,
            mode: None,
            cause: None,
            caller: "dev".into(),
            poll: POLL_DEFAULT,
            fresh: false,
            foreground: false,
            reproduce: false,
            restack: false,
            restack_conflict: false,
        };
        let env = Env {
            now_secs: 2,
            now_nanos: 2_000_000_000,
            nonce: 1,
            owner: None,
        };
        fs::write(
            &path,
            json!({
                "issue_id": "KEN-1",
                "worktree": missing,
                "dev_round_id": "round",
                "stages": [
                    {"kind": "dev", "round_id": "round", "start": 1},
                    {"kind": "validate", "round_id": "round", "start": 1, "run_dir": run_dir}
                ]
            })
            .to_string(),
        )
        .unwrap();

        let error = start_on(
            &settings,
            &req,
            (Some(&requested), StartPurpose::Round),
            None,
            &env,
            Locking::FLOCK,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            Error::ValidateUnreadable {
                read: "registered-worktree",
                ..
            }
        ));
        let (_, stage) = admitted_stage(&settings.state_dir, run_dir.to_str().unwrap()).unwrap();
        assert_eq!(stage.refused.as_deref(), Some("validate-unreadable"));
        assert!(stage.proof.is_none() && stage.job.is_none());
        assert!(!run_dir.exists());
    }

    /// The bound is the room where no consumer value is set, the value
    /// where the room holds it; a room under the floor or under the value
    /// refuses the start with both figures; an unread room bounds nothing
    /// and names its cause.
    #[test]
    fn a_start_is_bounded_at_its_room_narrowed_by_a_consumer_and_refused_short_of_its_need() {
        const GIB: u64 = 1 << 30;
        let held = |bytes, rule| Ok(MemoryBound::Held { bytes, rule });
        let short = |need: u64, room: u64| Err(format!("memory-short need={need} room={room}",));
        let cases = [
            (
                "the host's room",
                None,
                Ok(97 * GIB),
                held(97 * GIB, Rule::Host),
            ),
            (
                "the room at the floor",
                None,
                Ok(GIB),
                held(GIB, Rule::Host),
            ),
            (
                "a room under the floor",
                None,
                Ok(GIB - 1),
                short(GIB, GIB - 1),
            ),
            (
                "a value under the room",
                Some(2 * GIB),
                Ok(97 * GIB),
                held(2 * GIB, Rule::Consumer),
            ),
            (
                "a value at the room",
                Some(4 * GIB),
                Ok(4 * GIB),
                held(4 * GIB, Rule::Consumer),
            ),
            (
                "a value over the room",
                Some(8 * GIB),
                Ok(4 * GIB),
                short(8 * GIB, 4 * GIB),
            ),
            (
                "an unread room",
                Some(2 * GIB),
                Err(Unreadable {
                    cause: "host-room-unread",
                }),
                Ok(MemoryBound::Unread {
                    cause: "host-room-unread",
                }),
            ),
        ];
        for (case, value, room, want) in cases {
            let got = bound_of(value, room).map_err(|e| match e {
                Error::Runtime(agent_runtime::Error::Refused { key, fields }) => format!(
                    "{key}{}",
                    fields
                        .iter()
                        .map(|(k, v)| format!(" {k}={v}"))
                        .collect::<String>()
                ),
                other => panic!("{case}: {other}"),
            });
            assert_eq!(got, want, "{case}");
        }
    }

    /// A range row proves publication under CI only where CI declined the
    /// snapshot, so a cause that flips arms lets a local run stand in for
    /// a CI the head still owes, or refuses one CI never takes.
    #[test]
    fn each_ci_fallback_cause_word_reads_as_a_decline_only_where_ci_declined() {
        let rows = [
            (CiFallback::PushBase, "push-base", true),
            (CiFallback::SettingEmpty, "setting-empty", false),
            (CiFallback::BaseUnresolved, "base-unresolved", false),
            (CiFallback::ClassUncovered, "class-uncovered", true),
            (CiFallback::PrNotOpen, "pr-not-open", true),
            (CiFallback::RulesUnread, "rules-unread", false),
            (CiFallback::ContextUnrequired, "context-unrequired", true),
            (
                CiFallback::SelectionUndeclared,
                "selection-undeclared",
                false,
            ),
            (CiFallback::SelectionUnread, "selection-unread", false),
        ];
        for cause in CiFallback::ALL {
            assert!(
                rows.iter().any(|(c, _, _)| *c == cause),
                "{cause:?} has no row"
            );
        }
        for (cause, word, want) in rows {
            assert_eq!(cause.word(), word, "{cause:?}");
            assert_eq!(cause.declined(), want, "{word}");
            assert_eq!(ci_declined(word), want, "{word}");
        }
        assert!(!ci_declined("base-unread"));
    }
}
