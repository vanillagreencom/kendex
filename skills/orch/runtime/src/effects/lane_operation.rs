//! The lane operation: orch's one opener of the effect engine's handle and
//! the owner of what a lane's close owes beside what the engine holds.
//!
//! The engine's set holds the generic kinds alone (processes, panes,
//! windows, receipts, jobs). A close also owes the worktree's validation
//! runs and the lane's local worktree: those are this module's own set,
//! [`LaneObligations`], private to it, recorded as the intent's
//! `lane_obligations` member and discharged only by this module's own reads
//! and answers. [`LaneOperation`] owns the engine handle by value: an effect
//! file borrows it through [`LaneOperation::engine`] for every generic act
//! and read and can never move it out, so a terminal is reached only
//! through [`LaneOperation::settle`], [`LaneOperation::hold`] or
//! [`LaneOperation::refuse`], and a settlement needs both sets settled. A
//! lane act writes the engine's `signalled` first and discharges its own
//! obligation with that receipt in hand, so the engine's revision and owner
//! checks cover it and no refusal is expressible after it. The lane's wake
//! is the engine's auxiliary process, named from the lane record.
//!
//! The lane intents' recording boundary is here too: a lane outcome is
//! applied with the lane set's remainder beside the engine's and the keys
//! the store's moved-lane judgement takes.

mod worktree;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::harness::Harness;
use agent_runtime::reading::Reading;
use serde_json::{Map, Value, json};

use super::{HostedLaunchAnswer, Run, lane_for_intent, read_intent};
use crate::error::{Error, Result};
use crate::mailbox::Mailbox;
use crate::ops::{
    self, Applied, CLOUD_KIND, LaneObligation, LaneObligationRecord, LaunchLane,
    RecordLaneProgress, Report, Request,
};
use crate::protocol::{self, Reply};
use crate::settings::Settings;
use crate::state::{CloseGround, Lane, LaneMembers};
use crate::watch::hosted;
pub(super) use crate::watch::hosted::Unread;
use agent_runtime::effects::{
    Bootstrap, EffectOutcome, Identity, JobHandle, Operation, SidecarRead, Signalled, Word, job,
};
use agent_runtime::intent::{EffectOp, Intent, LaunchIdentity, Owner, PrincipalKeys, Role};
use agent_runtime::journal::{OutcomeWritten, Progress, RecordOutcome};
use agent_runtime::protocol::Outcome;
use agent_runtime::record::{self, Locking};

pub(super) use worktree::{BranchKept, BranchRelease, KeptBranch, ViewCheckout, WorktreeRelease};

use lane_obligations::{LaneDischarge, LaneObligations, ValidationEnd, WorktreeEnd};

mod lane_obligations {
    use super::worktree::{KeptReason, WorktreeRelease};
    use crate::ops::{
        LaneDischarged, LaneObligation, LaneObligationRecord, WORKTREE_KEPT, WORKTREE_MAIL_KEPT,
    };

    /// What ended the worktree's validation obligation: the stop's answer
    /// that every run is ended, or the lane moved under the close, so the
    /// worktree's runs belong to the session that now holds the lane.
    pub(super) enum ValidationEnd {
        Stopped,
        LaneMoved,
    }

    /// What ended the lane's worktree obligation, by the release's own
    /// reads: the path read gone before any removal, the removal succeeded
    /// and the path read gone after it, or the worktree kept for a recorded
    /// reason; a path or a read that failed leaves the obligation standing.
    /// Under a lane that moved, the worktree is the new session's, released
    /// to it as the validation stop is.
    pub(super) enum WorktreeEnd {
        Gone,
        Released { kept_mail: Option<String> },
        Kept(KeptReason),
        LaneMoved,
        Unreadable { cause: String },
    }

    impl From<&WorktreeRelease> for WorktreeEnd {
        fn from(release: &WorktreeRelease) -> WorktreeEnd {
            match release {
                WorktreeRelease::Gone => WorktreeEnd::Gone,
                WorktreeRelease::Released { kept_mail } => WorktreeEnd::Released {
                    kept_mail: kept_mail.clone(),
                },
                WorktreeRelease::Kept { reason } => WorktreeEnd::Kept(reason.clone()),
                WorktreeRelease::Held { cause } => WorktreeEnd::Unreadable {
                    cause: cause.clone(),
                },
            }
        }
    }

    /// Evidence that settles one named lane obligation.
    pub(super) enum LaneDischarge {
        Validation(ValidationEnd),
        Worktree { path: String, end: WorktreeEnd },
    }

    impl LaneDischarge {
        fn names(&self) -> LaneObligation {
            match self {
                LaneDischarge::Validation(_) => LaneObligation::Validation,
                LaneDischarge::Worktree { path, .. } => {
                    LaneObligation::Worktree { path: path.clone() }
                }
            }
        }
    }

    /// Every lane obligation discharged: minted by [`LaneObligations::settled`]
    /// alone.
    pub(super) struct LaneSettled(());

    /// The lane set as this operation read it, with the store's revision of
    /// that read, and why each discharge that settled nothing left its
    /// obligation standing on this run.
    pub(super) struct LaneObligations {
        record: LaneObligationRecord,
        held: Vec<String>,
    }

    impl LaneObligations {
        pub(super) fn of(record: LaneObligationRecord) -> LaneObligations {
            LaneObligations {
                record,
                held: Vec::new(),
            }
        }

        /// `obligation` acquired, where the record does not hold it yet,
        /// standing or discharged: whether it was added.
        pub(super) fn add(&mut self, obligation: LaneObligation) -> bool {
            let held = self.record.standing.contains(&obligation)
                || self
                    .record
                    .discharged
                    .iter()
                    .any(|d| d.obligation == obligation);
            if !held {
                self.record.standing.push(obligation);
            }
            !held
        }

        pub(super) fn stands(&self, obligation: &LaneObligation) -> bool {
            self.record.standing.contains(obligation)
        }

        /// The standing worktree path: what a close releases or keeps.
        pub(super) fn worktree(&self) -> Option<String> {
            self.record.standing.iter().find_map(|o| match o {
                LaneObligation::Worktree { path } => Some(path.clone()),
                LaneObligation::Validation => None,
            })
        }

        /// Settle the obligation `evidence` names, where it stands: a read or
        /// an answer that does not settle leaves it standing with the cause.
        /// Whether the set changed.
        pub(super) fn discharge(&mut self, evidence: LaneDischarge) -> bool {
            let named = evidence.names();
            if !self.stands(&named) {
                return false;
            }
            let judged = match evidence {
                LaneDischarge::Validation(ValidationEnd::Stopped) => {
                    Ok("validation-stopped".to_owned())
                }
                LaneDischarge::Validation(ValidationEnd::LaneMoved)
                | LaneDischarge::Worktree {
                    end: WorktreeEnd::LaneMoved,
                    ..
                } => Ok("lane-moved".to_owned()),
                LaneDischarge::Worktree { end, .. } => match end {
                    WorktreeEnd::Gone => Ok("worktree-gone".to_owned()),
                    WorktreeEnd::Released { kept_mail: None } => Ok("released".to_owned()),
                    WorktreeEnd::Released {
                        kept_mail: Some(mail),
                    } => Ok(format!("{WORKTREE_MAIL_KEPT}{mail}")),
                    WorktreeEnd::Kept(reason) => Ok(format!("{WORKTREE_KEPT}{}", reason.word())),
                    WorktreeEnd::LaneMoved => Ok("lane-moved".to_owned()),
                    WorktreeEnd::Unreadable { cause } => {
                        Err(format!("worktree-unreadable:{cause}"))
                    }
                },
            };
            match judged {
                Ok(by) => {
                    self.record.standing.retain(|o| *o != named);
                    self.record.discharged.push(LaneDischarged {
                        obligation: named,
                        by,
                    });
                    true
                }
                Err(cause) => {
                    self.held.push(cause);
                    false
                }
            }
        }

        pub(super) fn settled(&self) -> Option<LaneSettled> {
            (self.record.standing.is_empty() && self.record.mail_power.is_none())
                .then_some(LaneSettled(()))
        }

        pub(super) fn mail_power(&mut self, sandbox: Option<String>) {
            self.record.mail_power = sandbox;
        }

        /// The first reason a discharge left its obligation standing.
        pub(super) fn cause(&self) -> Option<&str> {
            self.held.first().map(String::as_str)
        }

        pub(super) fn record(&self) -> &LaneObligationRecord {
            &self.record
        }

        pub(super) fn set_revision(&mut self, revision: u64) {
            self.record.revision = revision;
        }
    }
}

/// Open the engine's handle on a launch or a controller operation, with the
/// start each names: a lane launch's phase under the harness role with the
/// harness its selection names, a controller operation's own. A close opens
/// through [`LaneOperation::open_close`].
pub(super) fn open<'a>(run: &'a Run<'a>, intent: &Intent) -> Result<Operation<'a>> {
    let bootstrap = match intent.op {
        EffectOp::LaunchSession => Bootstrap::Phase {
            principal: Role::Harness,
            harness: LaneMembers::of(run.engine.path, intent)?
                .selection
                .and_then(|s| Harness::parse(&s.harness)),
        },
        EffectOp::RequestTransfer | EffectOp::StartController | EffectOp::StopController => {
            let Some(bootstrap) = Bootstrap::controller(intent.op) else {
                unreachable!("a controller operation has its own start")
            };
            bootstrap
        }
        EffectOp::CloseResources => {
            let (lane, _) = lane_for_intent(run.engine.path, &intent.id)?;
            return Operation::open(&run.engine, intent, close_bootstrap(&lane))
                .map_err(Error::from);
        }
    };
    Operation::open(&run.engine, intent, bootstrap).map_err(Error::from)
}

const HOSTED_POLL: Duration = Duration::from_millis(200);

pub(super) fn start_hosted_job(
    run: &Run<'_>,
    intent: &Intent,
    request: &LaunchLane,
) -> Result<HostedLaunchAnswer> {
    let io = |op, path, error| Error::from(agent_runtime::Error::io(op, path, error));
    let state = std::path::absolute(&run.engine.state_dir)
        .map_err(|e| io("job-state", run.engine.state_dir.clone(), e))?;
    let fleet = std::path::absolute(run.engine.path)
        .map_err(|e| io("job-target", run.engine.path.to_path_buf(), e))?;
    let exe = std::env::current_exe().map_err(|e| io("current-exe", fleet.clone(), e))?;
    let request_path = record::job_request_path(&state, &intent.id);
    let runner = record::job_record_path(&state, &intent.id);
    let claim_bound = run.settings.engine.claim.get()?;
    job::write_request(&request_path, request).map_err(|e| io("job-request", request_path, e))?;

    let exe = exe.to_string_lossy();
    let state = state.to_string_lossy();
    let fleet = fleet.to_string_lossy();
    let mut argv = vec![exe.as_ref(), "--state-dir", state.as_ref()];
    if !run.settings.private_env {
        argv.push("--no-private-env");
    }
    argv.extend([
        "hosted-launch-job",
        "--file",
        fleet.as_ref(),
        "--intent",
        &intent.id,
    ]);
    let launched = job::launch_recorded(
        "launch-lane",
        &intent.id,
        &runner,
        &argv,
        Some(&runner.with_extension("err")),
        job::Bounds::default(),
        run.engine.clock,
    );
    if let job::Launch::Refused { cause } = launched.answer() {
        return Err(agent_runtime::Error::JobLaunchFailed {
            intent: intent.id.clone(),
            cause,
        }
        .into());
    }
    wait_hosted_job(run, intent, &runner, claim_bound)
}

fn wait_hosted_job(
    run: &Run<'_>,
    caller: &Intent,
    runner: &Path,
    claim_bound: Duration,
) -> Result<HostedLaunchAnswer> {
    let clock = run.engine.clock;
    let answer = runner.with_extension("answer");
    let stderr = runner.with_extension("err");
    let deadline = clock.now() + claim_bound;
    let mut claimant = None;
    let mut ended = false;
    loop {
        match std::fs::read(&answer) {
            Ok(bytes) => {
                let reply = serde_json::from_slice(&bytes)?;
                if let Err(error) = job::finish_caller_bound(runner) {
                    let _ = writeln!(
                        std::io::stderr(),
                        "{}",
                        agent_runtime::protocol::diagnostic_line(&error)
                    );
                }
                let diagnostics = std::fs::File::open(&stderr).ok();
                let _ = std::fs::remove_file(runner.with_extension("request"));
                let _ = std::fs::remove_file(&answer);
                let _ = std::fs::remove_file(&stderr);
                return Ok(HostedLaunchAnswer {
                    reply,
                    stderr: diagnostics,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(agent_runtime::Error::io("job-answer", &answer, e).into()),
        }
        if ended {
            job::finish_caller_bound(runner)?;
            return Err(agent_runtime::Error::JobLaunchFailed {
                intent: caller.id.clone(),
                cause: "job exited before answering".to_owned(),
            }
            .into());
        }
        if claimant.is_none() {
            let current = read_intent(run.engine.path, &caller.id)?;
            if current.owner != caller.owner {
                claimant = Some(current);
            } else if clock.now() >= deadline {
                job::finish_caller_bound(runner)?;
                return Err(agent_runtime::Error::JobUnclaimed {
                    intent: caller.id.clone(),
                }
                .into());
            }
        }
        ended = claimant
            .as_ref()
            .is_some_and(|intent| matches!(agent_runtime::effects::owner(intent), Reading::Gone));
        if !ended {
            clock.sleep(HOSTED_POLL);
        }
    }
}

pub(super) fn run_hosted_job(run: &Run<'_>, caller: &Intent) -> Result<()> {
    let runner = record::job_record_path(&run.engine.state_dir, &caller.id);
    with_hosted_caller(run, caller, &runner, || {
        let path = record::job_request_path(&run.engine.state_dir, &caller.id);
        let bytes =
            std::fs::read(&path).map_err(|e| agent_runtime::Error::io("job-request", path, e))?;
        let request: LaunchLane = serde_json::from_slice(&bytes)?;
        job::claim(&run.engine, &caller.id)?;
        let intent = read_intent(run.engine.path, &caller.id)?;
        let outcome = super::launch::launch_effect(run, &intent, &request)?;
        run.apply_outcome(outcome)
    })
}

fn publish_hosted_answer(caller: &Intent, runner: &Path, result: Result<Applied>) -> Result<()> {
    let reply = match result {
        Ok(applied) => Reply::ok(applied),
        Err(error) => {
            let error = Error::Persisted {
                intent: caller.id.clone(),
                error: Box::new(error),
            };
            let _ = writeln!(
                std::io::stderr(),
                "{}\n{error}",
                protocol::diagnostic_line(&error)
            );
            Reply::refused(&error)
        }
    };
    let part = runner.with_extension("answer.part");
    job::write_request(&part, &reply)
        .and_then(|()| std::fs::rename(&part, runner.with_extension("answer")))
        .map_err(|e| agent_runtime::Error::io("job-answer", part, e).into())
}

fn with_hosted_caller(
    run: &Run<'_>,
    caller: &Intent,
    runner: &Path,
    effect: impl FnOnce() -> Result<Applied>,
) -> Result<()> {
    let clock = run.engine.clock;
    let deadline = clock.now() + run.settings.engine.claim.get()?;
    loop {
        let live = matches!(agent_runtime::effects::owner(caller), Reading::Live(_));
        if !live || clock.now() >= deadline {
            return publish_hosted_answer(
                caller,
                runner,
                Err(agent_runtime::Error::JobUnclaimed {
                    intent: caller.id.clone(),
                }
                .into()),
            );
        }
        // The setsid child cannot start provider work until the caller has
        // recorded the identity by which the whole group can be stopped.
        match job::read_handle(runner) {
            SidecarRead::Present(JobHandle::Unit { .. }) => break,
            SidecarRead::Present(JobHandle::Group(identity))
                if run.engine.env.owner.as_ref().is_some_and(|owner| {
                    owner.pid == u64::from(identity.pid) && owner.start == identity.start
                }) =>
            {
                break;
            }
            SidecarRead::Present(_)
            | SidecarRead::Failed { .. }
            | SidecarRead::Absent
            | SidecarRead::Unreadable { .. } => {}
        }
        clock.sleep(HOSTED_POLL);
    }
    let exe =
        std::env::current_exe().map_err(|e| agent_runtime::Error::io("current-exe", runner, e))?;
    let (done, completion) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            loop {
                let published = completion.recv_timeout(HOSTED_POLL)
                    != Err(std::sync::mpsc::RecvTimeoutError::Timeout);
                if matches!(agent_runtime::effects::owner(caller), Reading::Gone) {
                    let record = runner.to_string_lossy();
                    match job::stop_from_worker(runner, &exe, &["stop-job", "--record", &record]) {
                        Ok(()) => break,
                        Err(e) => {
                            let _ = writeln!(
                                std::io::stderr(),
                                "{}\n{e}",
                                agent_runtime::protocol::diagnostic_line(&e)
                            );
                            clock.sleep(HOSTED_POLL);
                        }
                    }
                } else if published {
                    break;
                }
            }
        });
        let result = publish_hosted_answer(caller, runner, effect());
        drop(done);
        result
    })
}

pub(super) fn finish_abandoned_hosted_job(run: &Run<'_>, intent: &Intent) -> Result<bool> {
    if intent.op != EffectOp::LaunchSession {
        return Ok(false);
    }
    let Some(caller) = intent.handed_from.as_ref().or(intent.owner.as_ref()) else {
        return Ok(false);
    };
    let runner = record::job_record_path(&run.engine.state_dir, &intent.id);
    if runner
        .try_exists()
        .map_err(|e| agent_runtime::Error::io("job-record", &runner, e))?
        && let Ok(pid) = u32::try_from(caller.pid)
        && matches!(
            agent_runtime::process::still_runs(&Identity {
                pid,
                start: caller.start.clone()
            }),
            Reading::Gone
        )
    {
        job::finish_caller_bound(&runner)?;
        for extension in ["request", "answer.part", "answer", "err"] {
            let _ = std::fs::remove_file(runner.with_extension(extension));
        }
        return Ok(true);
    }
    Ok(false)
}

/// A close's start in the engine's set: the lane's launch record under the
/// harness role with the harness kind the lane runs, and its current wake
/// as the auxiliary process.
fn close_bootstrap(lane: &Lane) -> Bootstrap<'_> {
    Bootstrap::Launch {
        launch: lane.launch.as_ref(),
        harness: lane.harness.as_deref().and_then(Harness::parse),
        auxiliary: ops::wake::wake_identity(lane),
    }
}

/// The provider evidence this operation can reuse until an act changes it.
#[derive(Clone, Debug, Default)]
pub(super) struct CloseReads {
    preflight_lane: Option<CloseReadLane>,
    caps: Option<std::result::Result<hosted::Capabilities, String>>,
    pub(super) sandbox: Option<std::result::Result<Option<hosted::ListedSandbox>, String>>,
    stopped_ask: Option<(PathBuf, Unread)>,
}

#[derive(Clone, Debug)]
struct CloseReadLane {
    item: String,
    host: String,
    repo: Option<String>,
    since: Option<String>,
    launch: Option<LaunchIdentity>,
}

impl CloseReads {
    pub(super) fn preflight(lane: &Lane, caps: hosted::Capabilities) -> Self {
        Self {
            preflight_lane: Some(CloseReadLane {
                item: lane.item.clone(),
                host: hosted::host_of(lane).to_owned(),
                repo: lane.repo.clone(),
                since: lane.session_since.clone(),
                launch: lane.launch.clone(),
            }),
            caps: Some(Ok(caps)),
            sandbox: None,
            stopped_ask: None,
        }
    }

    /// The close transition can reread a changed lane after preflight.
    pub(super) fn for_lane(&self, lane: &Lane) -> Self {
        if self.preflight_lane.as_ref().is_some_and(|read| {
            read.item == lane.item
                && read.host == hosted::host_of(lane)
                && read.repo == lane.repo
                && read.since == lane.session_since
                && read.launch == lane.launch
        }) {
            self.clone()
        } else {
            Self::default()
        }
    }

    pub(super) fn sandbox(
        &mut self,
        scripts: &Path,
        lane: &Lane,
    ) -> std::result::Result<Option<hosted::ListedSandbox>, String> {
        self.sandbox
            .get_or_insert_with(|| {
                hosted::listing(scripts, hosted::host_of(lane))
                    .and_then(|rows| hosted::lane_sandbox(&rows, lane))
            })
            .clone()
    }

    /// Keep the stopped answer only for the mailbox the preflight read.
    pub(super) fn defer_ask(&mut self, lane: &Lane, root: Option<&str>, stopped: Unread) {
        if let Ok(root) = mail_root(lane, root) {
            self.stopped_ask = Some((root.to_owned(), stopped));
        }
    }

    fn invalidate_sandbox(&mut self) {
        self.sandbox = None;
        self.stopped_ask = None;
    }
}

/// A receipt changes only when its own step answers or discharges its duty.
/// The order chooses the legacy cause when a held close has no fresh answer.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub(super) enum CloseStep {
    Ask,
    Mail,
    Stop,
    Ownership,
    Preserve,
    ProviderClose,
    List,
}

#[derive(Default)]
struct CloseFailures(BTreeMap<CloseStep, Map<String, Value>>);

/// This request member is carried in memory from the freshly failed step to
/// the fleet outcome arm. It must never enter the saved observation.
pub(crate) const FRESH_PRESERVE_REFUSAL: &str = "fresh_preserve_refusal";

fn preservation_failure(item: &str, step: CloseStep, fields: &Map<String, Value>) -> bool {
    if step == CloseStep::Preserve {
        return true;
    }
    if step != CloseStep::ProviderClose || provider_close_unanswered(fields) {
        return false;
    }
    let Some(cause) = fields.get("cause").and_then(Value::as_str) else {
        return false;
    };
    let cause = cause
        .strip_prefix("lane-host-")
        .and_then(|line| line.split_once(": "))
        .map_or(cause, |(_, diagnostic)| diagnostic);
    let mut words = cause.split_whitespace();
    match words.next() {
        Some("close-preserve-failed" | "close-preserve-branch-failed") => {
            words.next().and_then(|word| word.strip_prefix("item=")) == Some(item)
        }
        // The checkout protection refusal is the provider's answer for the
        // requested item without repeating the item key in the cause.
        Some("close-unpushed") => {
            fields.get("host_close").and_then(Value::as_str) == Some("refused")
        }
        _ => false,
    }
}

/// A keep can replace a full close held solely on preservation. Read the
/// same normalized steps as the close effect, including older flat replies.
pub(crate) fn preservation_held(item: &str, observation: Option<&Value>) -> Result<bool> {
    if observation.is_some_and(|prior| prior.get("mail_power_restore").is_some()) {
        return Ok(false);
    }
    let CloseFailures(failures) = CloseFailures::read(observation, false)?;
    Ok(failures.len() == 1
        && failures
            .iter()
            .any(|(&step, fields)| preservation_failure(item, step, fields)))
}

/// A retry retires all earlier preservation failures and their flat
/// projections. Reconcile reads the cleaned step map before dispatch.
pub(crate) fn retire_preserve_refusal(item: &str, observation: &mut Value) -> Result<bool> {
    let mut failures = CloseFailures::read(Some(observation), false)?;
    let Some(observation) = observation.as_object_mut() else {
        return Ok(false);
    };
    let mut retired = false;
    failures.0.retain(|&step, fields| {
        if !preservation_failure(item, step, fields) {
            return true;
        }
        retired = true;
        for (field, value) in fields {
            if observation.get(field) == Some(value) {
                observation.remove(field);
            }
        }
        false
    });
    if retired {
        observation.insert(
            "close_failures".to_owned(),
            serde_json::to_value(failures.0)?,
        );
    }
    Ok(retired)
}

fn provider_close_unanswered(fields: &Map<String, Value>) -> bool {
    fields.get("host_close").and_then(Value::as_str) == Some("unanswered")
}

/// Whether a provider teardown could still be in progress across retries.
pub(crate) fn provider_close_pending(observation: Option<&Value>) -> Result<bool> {
    Ok(CloseFailures::read(observation, false)?.provider_close_pending())
}

impl CloseFailures {
    fn provider_close_pending(&self) -> bool {
        self.0
            .get(&CloseStep::ProviderClose)
            .is_some_and(provider_close_unanswered)
    }

    fn read(prior: Option<&Value>, done: bool) -> Result<Self> {
        let Some(prior) = prior else {
            return Ok(Self::default());
        };
        if let Some(failures) = prior.get("close_failures") {
            return Ok(Self(serde_json::from_value(failures.clone())?));
        }
        let cause = prior["cause"].as_str();
        let ask_refused = match cause {
            Some("ask-unanswered") => prior["ask"].is_string(),
            Some("ask-check-failed") => prior["detail"].is_string(),
            _ => false,
        };
        let ask = prior["mail_guard_refusal"].is_string() || ask_refused;
        let unread = prior["mail"] == "unread" || prior["mail_read"] == "unread";
        let done_stop = done
            && matches!(
                cause,
                Some("harness-unrecorded" | "host-status-unsupported" | "host-stop-unsupported")
            );
        let stop = done_stop
            || matches!(
                prior["host_stop"].as_str(),
                Some(
                    "stop-failed"
                        | "host-busy"
                        | "exit-timeout"
                        | "pane-read-failed"
                        | "harness-unreadable"
                )
            );
        let close = match prior["host_close"].as_str() {
            Some("refused" | "failed" | "unanswered") => Some(CloseStep::ProviderClose),
            Some("capabilities-unread" | "ownership-unread") => Some(CloseStep::Ownership),
            _ => None,
        };
        // Shipped replies could keep a provider marker and path while a
        // failed drain supplied the one flat cause. Recover only the cause
        // whose producer the record identifies.
        let cause_owner = match cause {
            Some(_) if prior["host_close"] == "list-unread" => None,
            Some(_) if ask && matches!(cause, Some("ask-unanswered" | "ask-check-failed")) => {
                Some(CloseStep::Ask)
            }
            Some(cause)
                if unread
                    && (cause.starts_with("mail-read-failed ")
                        || cause.starts_with("host-busy step=")) =>
            {
                Some(if ask { CloseStep::Ask } else { CloseStep::Mail })
            }
            Some(_) if done_stop => Some(CloseStep::Stop),
            Some(cause)
                if prior["host_close"] == "failed"
                    && (cause.starts_with("host-preserve-branch-unsupported ")
                        || cause.starts_with("host-preserve-branch-unread ")
                        || cause.starts_with("host-capabilities-unread ")) =>
            {
                Some(CloseStep::Preserve)
            }
            Some(_)
                if !(ask
                    || unread
                    || stop
                    || prior["reconcile"] == "close" && prior["observed"].is_string()) =>
            {
                close
            }
            Some(_)
                if stop
                    && !ask
                    && !unread
                    && close.is_none()
                    && prior["host_stop"] != "host-busy" =>
            {
                Some(CloseStep::Stop)
            }
            _ => None,
        };
        let mut failures: BTreeMap<CloseStep, Map<String, Value>> = BTreeMap::new();
        let mut copy = |step, keys: &[&str]| {
            let mut fields: Map<_, _> = keys
                .iter()
                .filter_map(|&key| {
                    prior
                        .get(key)
                        .filter(|value| !value.is_null())
                        .map(|value| (key.to_owned(), value.clone()))
                })
                .collect();
            if cause_owner == Some(step)
                && let Some(cause) = cause
            {
                fields.insert("cause".to_owned(), json!(cause));
            }
            failures.insert(step, fields);
        };
        if ask {
            let keys: &[&str] = if cause == Some("ask-check-failed") {
                &["detail"]
            } else {
                &["mail_guard_refusal", "ask", "mail_step", "mail_detail"]
            };
            copy(CloseStep::Ask, keys);
        } else if unread {
            copy(CloseStep::Mail, &[]);
        }
        if stop {
            let keys: &[&str] = if cause == Some("ask-check-failed") {
                &["host_stop", "status", "step", "processes"]
            } else {
                &["host_stop", "status", "detail", "step", "processes"]
            };
            copy(CloseStep::Stop, keys);
        }
        if cause_owner == Some(CloseStep::Preserve) {
            copy(CloseStep::Preserve, &["host_close"]);
        } else if let Some(step) = close {
            copy(step, &["host_close", "path"]);
        }
        if prior["host_list_read"].is_string() {
            copy(CloseStep::List, &["host_list_read"]);
        }
        if unread
            && let Some(fields) =
                failures.get_mut(&if ask { CloseStep::Ask } else { CloseStep::Mail })
        {
            fields.insert("mail".to_owned(), json!("unread"));
        }
        Ok(Self(failures))
    }

    /// The flat reply can carry a step only if all its diagnostic fields
    /// belong together. A saved mailbox is payload and can accompany an
    /// unread marker. Engine and lane causes are already on the outcome.
    fn project(&self, observation: &Value, outcome: &mut EffectOutcome) {
        if self.0.is_empty() || observation["lane"] == "moved" {
            return;
        }
        let reconcile_cause = observation
            .get("cause")
            .and_then(Value::as_str)
            .filter(|_| observation["reconcile"] == "close");
        let saved_mail = observation["mail"].is_object();
        let mut cause_taken = outcome.notes("cause") && reconcile_cause.is_none();
        for (step, fields) in &self.0 {
            let coupled_cause = match step {
                CloseStep::List => false,
                CloseStep::Stop => {
                    fields.get("host_stop").and_then(Value::as_str) != Some(hosted::BUSY)
                }
                CloseStep::Ask
                | CloseStep::Mail
                | CloseStep::Ownership
                | CloseStep::Preserve
                | CloseStep::ProviderClose => true,
            };
            if (coupled_cause
                && (cause_taken || (reconcile_cause.is_some() && !fields.contains_key("cause"))))
                || fields.keys().any(|key| {
                    key != "cause" && !(key == "mail" && saved_mail) && outcome.notes(key)
                })
            {
                continue;
            }
            cause_taken |= coupled_cause;
            for (key, value) in fields {
                if key == "cause"
                    && let Some(cause) = reconcile_cause
                {
                    outcome.annotate("reconcile_cause", json!(cause));
                }
                if key == "mail" && saved_mail {
                    outcome.annotate("mail_read", value.clone());
                } else {
                    outcome.annotate(key, value.clone());
                }
            }
        }
        if !cause_taken
            && !outcome.notes("cause")
            && !outcome.notes("host_close")
            && let Some(cause) = self
                .0
                .get(&CloseStep::List)
                .and_then(|list| list.get("host_list_read"))
        {
            outcome.annotate("cause", cause.clone());
            outcome.annotate("host_close", json!("list-unread"));
        }
        outcome.annotate("close_failures", json!(self.0));
    }
}

pub(super) enum HostCloseDispatch {
    PreserveBlocked(String),
    Provider(std::result::Result<hosted::HostClosed, hosted::Asked>),
}

/// A lane's close: the engine handle, owned by value, and the lane set.
pub(super) struct LaneOperation<'a> {
    run: &'a Run<'a>,
    engine: Operation<'a>,
    lane: LaneObligations,
    item: String,
    /// The lane's stamp the intent was written at: the keys' stamp for the
    /// moved-lane judgement.
    lane_since: Option<String>,
    /// The owner every lane write is made under, as the engine's are.
    while_owner: Option<Owner>,
    reads: CloseReads,
    prior: Option<Value>,
    failures: CloseFailures,
}

impl<'a> LaneOperation<'a> {
    /// Open a close on `lane`: the engine's set where the intent records
    /// one, else bootstrapped from the lane's launch record and its wake; the
    /// lane set where the intent records one, else the validation stop a
    /// last outcome recorded `validate: stop-failed` for, written at once.
    pub(super) fn open_close(
        run: &'a Run<'a>,
        intent: &Intent,
        lane: &Lane,
    ) -> Result<LaneOperation<'a>> {
        let members = LaneMembers::of(run.engine.path, intent)?;
        let done = members
            .close
            .as_ref()
            .and_then(CloseGround::done_sandbox)
            .is_some();
        let bootstrap = if done {
            // The settled lane no longer owes a window or any local process.
            Bootstrap::Launch {
                launch: None,
                harness: None,
                auxiliary: None,
            }
        } else {
            close_bootstrap(lane)
        };
        let engine = Operation::open(&run.engine, intent, bootstrap)?;
        let recorded = LaneObligationRecord::of(run.engine.path, intent)?;
        let owed = recorded.is_none()
            && intent.observation.as_ref().is_some_and(|prior| {
                prior.get("validate").and_then(Value::as_str) == Some("stop-failed")
            });
        let mut operation = LaneOperation {
            run,
            engine,
            lane: LaneObligations::of(recorded.unwrap_or_default()),
            item: intent.target.clone(),
            lane_since: members.lane_since,
            while_owner: intent.owner.clone(),
            reads: CloseReads::default(),
            prior: intent.observation.clone(),
            failures: CloseFailures::read(intent.observation.as_ref(), done)?,
        };
        if owed {
            operation.add(LaneObligation::Validation)?;
        }
        Ok(operation)
    }

    /// The engine, borrowed for its acts and reads.
    pub(super) fn engine(&mut self) -> &mut Operation<'a> {
        &mut self.engine
    }

    /// The engine, read.
    pub(super) fn engine_ref(&self) -> &Operation<'a> {
        &self.engine
    }

    /// Whether `lane` moved under this intent: its stamp is not the
    /// intent's, or its launch names a key the engine's set did not record
    /// under the harness role. The one judgement the store's lane arm
    /// applies too, on the same keys.
    pub(super) fn lane_moved(&self, lane: &Lane) -> bool {
        ops::lane_moved(lane, &self.keys())
    }

    fn keys(&self) -> PrincipalKeys {
        PrincipalKeys {
            since: self.lane_since.clone(),
            keys: self.engine.principal_keys(),
        }
    }

    /// Write the lane set before the act or the wait that follows, under
    /// the owner the intent recorded at open; the revision the store
    /// assigned is mirrored.
    fn write(&mut self) -> Result<()> {
        let applied = apply_lane_store(
            self.run,
            &Request::RecordLaneProgress(Box::new(RecordLaneProgress {
                intent_id: self.engine.intent_id().to_owned(),
                lane_obligations: self.lane.record().clone(),
                while_owner: self.while_owner.clone(),
            })),
        )?;
        let Report::RecordLaneProgress(r) = &applied.report else {
            unreachable!("record-lane-progress returns its own report")
        };
        match &r.progress {
            Progress::Recorded => {
                if let Some(record) = LaneObligationRecord::of(self.run.engine.path, &r.intent)? {
                    self.lane.set_revision(record.revision);
                }
                Ok(())
            }
            Progress::Unchanged => Ok(()),
            Progress::Yielded { owner } => Err(Error::Runtime(agent_runtime::Error::Yielded {
                id: self.engine.intent_id().to_owned(),
                owner: owner.clone(),
            })),
        }
    }

    fn add(&mut self, obligation: LaneObligation) -> Result<()> {
        if self.lane.add(obligation) {
            self.write()?;
        }
        Ok(())
    }

    /// A discharge by a read, with nothing signalled.
    fn discharge_read(&mut self, evidence: LaneDischarge) -> Result<()> {
        if self.lane.discharge(evidence) {
            self.write()?;
        }
        Ok(())
    }

    /// A discharge by the answer of an act made after the engine's
    /// `signalled` write, whose receipt the act holds.
    fn discharge_act(&mut self, evidence: LaneDischarge, _signalled: &Signalled) -> Result<()> {
        self.discharge_read(evidence)
    }

    /// Whether neither set ever acquired anything: nothing stands and
    /// nothing was ever discharged in the engine's set or the lane set. Such
    /// a record, with neither identity nor pane, stays `unconfirmed` and is
    /// closed by hand.
    pub(super) fn recorded_nothing(&self) -> bool {
        let lane = self.lane.record();
        self.engine.recorded_nothing() && lane.standing.is_empty() && lane.discharged.is_empty()
    }

    pub(super) fn owes_validation(&self) -> bool {
        self.lane.stands(&LaneObligation::Validation)
    }

    /// A close about to run owes the worktree's validation runs to their
    /// stop: acquired before the first signal.
    pub(super) fn owe_validation(&mut self) -> Result<()> {
        self.add(LaneObligation::Validation)
    }

    /// A close about to run owes the lane's local worktree, the record's
    /// `mail_root` (a local lane's mail root is its worktree),
    /// to its own release or keep: acquired before the
    /// first signal. A hosted lane's worktree is its host's,
    /// except a `claude-cloud` lane's, whose `mail_root` is the item's
    /// worktree on this machine (the `lanes` row of the schema), the one
    /// worktree the close removes for a hosted lane; a record naming
    /// none owes nothing.
    pub(super) fn owe_worktree(&mut self, lane: &Lane) -> Result<()> {
        if lane.host.is_some() && lane.kind.as_deref() != Some(CLOUD_KIND) {
            return Ok(());
        }
        let Some(root) = lane.mail_root.as_deref() else {
            return Ok(());
        };
        self.add(LaneObligation::Worktree {
            path: root.to_owned(),
        })
    }

    /// Stop the lane's detached wake turn and every other process the
    /// engine's set still holds. The lane's current wake is acquired as the
    /// engine's auxiliary process, written, before its stop; a wake whose pid
    /// a later process holds is a turn already over, read again through the
    /// one identity reader. `Some(cause)` where one outlived its grace or
    /// could not be read: a handle still standing, which the repeated close
    /// stops again.
    pub(super) fn stop_wake(
        &mut self,
        lane: &Lane,
        owns: &dyn Fn(&str) -> bool,
    ) -> Result<Option<String>> {
        let wake = ops::wake::wake_identity(lane);
        if let Some(id) = &wake {
            self.engine.acquire_auxiliary(id.clone())?;
        }
        self.engine
            .stop_standing_processes(owns, wake.as_ref())
            .map_err(Error::from)
    }

    /// Acquire the lane's current wake as the engine's auxiliary process,
    /// written, and read it through the one identity reader, signalling
    /// nothing: a reconcile's read.
    pub(super) fn read_wake(&mut self, lane: &Lane) -> Result<Option<Reading<Identity>>> {
        let Some(id) = ops::wake::wake_identity(lane) else {
            return Ok(None);
        };
        self.engine.acquire_auxiliary(id.clone())?;
        Ok(Some(self.engine.read_process_end(&id)?))
    }

    /// A full provider close can answer a failed mailbox read by proving its sandbox absent.
    pub(super) fn unanswered_ask(
        &mut self,
        lane: &Lane,
        full_hosted_close: bool,
    ) -> std::result::Result<Option<String>, String> {
        let run = self.run;
        let read = || pending_ask(&run.engine.reach.mail_program, lane, None);
        let answer = if full_hosted_close {
            match hosted::read_close_mail(|| self.sandbox(lane), read) {
                Err(Unread::Gone { .. }) => Ok(None),
                other => other,
            }
        } else {
            read()
        };
        answer.map_err(|unread| unread.to_string())
    }

    pub(super) fn seed_close_reads(&mut self, reads: CloseReads) {
        self.reads = reads;
    }

    pub(super) fn host_capabilities(
        &mut self,
        lane: &Lane,
    ) -> std::result::Result<hosted::Capabilities, String> {
        self.reads
            .caps
            .get_or_insert_with(|| {
                let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
                hosted::capabilities(&scripts, hosted::host_of(lane))
            })
            .clone()
    }

    fn sandbox(
        &mut self,
        lane: &Lane,
    ) -> std::result::Result<Option<hosted::ListedSandbox>, String> {
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        self.reads.sandbox(&scripts, lane)
    }

    /// A step that owns the listing records its answer. The ask guard owns
    /// its fallback under `Ask`, so it reads the cache directly.
    pub(super) fn observe_sandbox(
        &mut self,
        lane: &Lane,
    ) -> std::result::Result<Option<hosted::ListedSandbox>, String> {
        let read = self.sandbox(lane);
        self.observe_list(&read);
        read
    }

    pub(super) fn observe_list(
        &mut self,
        read: &std::result::Result<Option<hosted::ListedSandbox>, String>,
    ) {
        match read {
            Ok(_) => self.close_step_answered(CloseStep::List),
            Err(cause) => {
                self.record_close_failure(CloseStep::List, json!({"host_list_read": cause}));
            }
        }
    }

    pub(super) fn close_step_answered(&mut self, step: CloseStep) {
        self.failures.0.remove(&step);
    }

    pub(super) fn close_step_failed(
        &mut self,
        step: CloseStep,
        observation: &mut Value,
        mut fields: Value,
    ) {
        // The engine's signal also covers earlier archival and stopping.
        // Only an unanswered provider close can still tear down the disk.
        let pending = self.failures.provider_close_pending();
        if matches!(step, CloseStep::Preserve | CloseStep::ProviderClose) && !pending {
            observation[FRESH_PRESERVE_REFUSAL] = json!(true);
        }
        for (key, value) in fields.as_object().expect("close step fields are an object") {
            observation[key] = value.clone();
        }
        if step == CloseStep::ProviderClose && pending {
            fields["host_close"] = json!("unanswered");
        }
        self.record_close_failure(step, fields);
    }

    pub(super) fn record_close_failure(&mut self, step: CloseStep, fields: Value) {
        let Value::Object(fields) = fields else {
            unreachable!("close step fields are an object");
        };
        self.failures.0.insert(step, fields);
    }

    fn resolve_mail_root_failure(&mut self, lane: &Lane, unread: Unread) -> Unread {
        unread.listed(|| {
            self.observe_sandbox(lane)
                .map(|row| row.map(|sandbox| sandbox.state))
        })
    }

    /// Read a hosted box before teardown, with one recovery start under this
    /// operation. The persisted power duty is still outstanding after a
    /// successful read until the close or a compensating stop confirms.
    fn close_mail<T>(
        &mut self,
        lane: &Lane,
        stopped_ask: Option<Unread>,
        mut read: impl FnMut() -> std::result::Result<T, Unread>,
    ) -> Result<std::result::Result<T, Unread>> {
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        let host = hosted::host_of(lane);
        let answer = match stopped_ask {
            Some(stopped) => Err(stopped),
            None => hosted::read_close_mail(|| self.observe_sandbox(lane), &mut read),
        };
        let Err(Unread::Stopped { sandbox, .. }) = &answer else {
            return Ok(answer);
        };
        if sandbox.is_empty() || self.owes_mail_power() {
            return Ok(answer);
        }
        let failed = |cause| Unread::Failed { cause };
        let caps = match self.host_capabilities(lane) {
            Ok(caps) => caps,
            Err(cause) => return Ok(Err(failed(cause))),
        };
        if caps.park != hosted::ParkKind::Verb {
            return Ok(answer);
        }
        self.set_mail_power(Some(sandbox.to_owned()))?;
        let _signalled = self.engine.signal()?;
        self.reads.invalidate_sandbox();
        Ok(match hosted::start(&scripts, host, &lane.item) {
            Ok(hosted::Started::Up) => read(),
            Ok(hosted::Started::Unknown) => {
                self.set_mail_power(None)?;
                Err(failed(format!("start item-unknown item={}", lane.item)))
            }
            Err(hosted::Asked::Failed(cause)) if cause.starts_with(hosted::BUSY) => {
                self.set_mail_power(None)?;
                Err(Unread::Busy { step: "start" })
            }
            Err(hosted::Asked::Failed(cause) | hosted::Asked::Unknown(cause)) => {
                Err(failed(format!("start: {cause}")))
            }
        })
    }

    pub(super) fn owes_mail_power(&self) -> bool {
        self.lane.record().mail_power.is_some()
    }

    pub(super) fn set_mail_power(&mut self, sandbox: Option<String>) -> Result<()> {
        if self.lane.record().mail_power != sandbox {
            self.lane.mail_power(sandbox);
            self.write()?;
        }
        Ok(())
    }

    /// Return compute we may have started to its previous stopped state.
    /// A changed provider instance, or an unread state, leaves the duty owed.
    pub(super) fn restore_mail_power(
        &mut self,
        lane: &Lane,
    ) -> Result<std::result::Result<(), String>> {
        let Some(sandbox) = self.lane.record().mail_power.clone() else {
            return Ok(Ok(()));
        };
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        let host = hosted::host_of(lane);
        match self.observe_sandbox(lane) {
            Ok(None) => {}
            Ok(Some(current)) if current.name != sandbox => {
                return Ok(Err("mail-sandbox-replaced".to_owned()));
            }
            Ok(Some(current)) if current.state == "stopped" => {}
            Ok(Some(_)) => {
                let _signalled = self.engine.signal()?;
                self.reads.invalidate_sandbox();
                if let Err(answer) =
                    hosted::stop_sandbox(&scripts, host, &lane.item, false, hosted::READ_BOUND)
                {
                    let (hosted::Asked::Failed(cause) | hosted::Asked::Unknown(cause)) = answer;
                    return Ok(Err(cause));
                }
            }
            Err(cause) => return Ok(Err(cause)),
        }
        self.set_mail_power(None)?;
        Ok(Ok(()))
    }

    pub(super) fn close_ask(
        &mut self,
        lane: &Lane,
        root: Option<&str>,
    ) -> Result<std::result::Result<Option<String>, Unread>> {
        let stopped_ask = match mail_root(lane, root) {
            Ok(root) => self
                .reads
                .stopped_ask
                .take()
                .filter(|(read_root, _)| read_root == root)
                .map(|(_, stopped)| stopped),
            Err(unread) => return Ok(Err(self.resolve_mail_root_failure(lane, unread))),
        };
        let program = self.run.engine.reach.mail_program.clone();
        self.close_mail(lane, stopped_ask, || pending_ask(&program, lane, root))
    }

    /// Read the hosted box past the watch's cursor before the provider
    /// takes it. An absent sandbox has no box to read.
    pub(super) fn last_mail(
        &mut self,
        lane: &Lane,
        journal_root: Option<&str>,
    ) -> Result<std::result::Result<Option<crate::watch::mail::ClosingMail>, Unread>> {
        let Some(host) = lane.mail_host() else {
            return Ok(Ok(None));
        };
        let root = match mail_root(lane, journal_root) {
            Ok(root) => root,
            Err(unread) => return Ok(Err(self.resolve_mail_root_failure(lane, unread))),
        };
        let mailbox = Mailbox::new(self.run.engine.reach.mail_program.clone());
        let path = self.run.engine.path;
        self.close_mail(lane, None, || {
            crate::watch::mail::last_mail(&mailbox, path, &lane.item, root, host)
                .map_err(|refusal| Unread::of(&refusal))
        })
    }

    pub(super) fn failed_launch_close(
        &mut self,
        lane: &Lane,
    ) -> std::result::Result<super::close::FailedLaunchClose, Unread> {
        if !lane.pending_host_ownership() {
            return Ok(super::close::FailedLaunchClose::Ordinary(None));
        }
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        let host = hosted::host_of(lane);
        let caps = self
            .host_capabilities(lane)
            .map_err(|cause| super::close::root_pending(&cause))?;
        let journal_root = if caps.admission {
            let path = self.run.engine.path;
            let fleet = super::load(path)
                .and_then(|snapshot| {
                    snapshot.into_fleet_matching(path, |intent| {
                        intent.target == lane.item
                            && intent.op == agent_runtime::intent::EffectOp::LaunchSession
                    })
                })
                .map_err(|cause| super::close::root_pending(&cause.to_string()))?;
            hosted::confirmed_session_root(lane, &fleet.intents).map(str::to_owned)
        } else {
            None
        };
        super::close::failed_launch_close(&scripts, host, lane, caps, journal_root.as_deref())
    }

    /// End every validation run in a local lane's worktree before the
    /// window closes, by the validation runner's own worktree stop, and
    /// discharge the validation obligation by its answer. A hosted lane's
    /// runs are its host's; a worktree that is gone has none. The inner `Err`
    /// names why the stop did not confirm, the obligation standing.
    pub(super) fn stop_validations(
        &mut self,
        lane: &Lane,
    ) -> Result<std::result::Result<(), String>> {
        // Nothing to stop discharges the obligation with no signal: a hosted
        // lane's runs are its host's, and a worktree with no recorded root
        // or one read gone has none.
        let root = match &lane.host {
            Some(_) => None,
            None => lane.mail_root.as_deref(),
        };
        let Some(root) = root else {
            self.discharge_read(LaneDischarge::Validation(ValidationEnd::Stopped))?;
            return Ok(Ok(()));
        };
        match std::fs::metadata(root) {
            Ok(meta) if meta.is_dir() => {}
            // A worktree gone, or a path that is not a directory, has no runs.
            Ok(_) => {
                self.discharge_read(LaneDischarge::Validation(ValidationEnd::Stopped))?;
                return Ok(Ok(()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.discharge_read(LaneDischarge::Validation(ValidationEnd::Stopped))?;
                return Ok(Ok(()));
            }
            // A root that cannot be read is no proof of absence: the
            // obligation stands, with the cause, and nothing is signalled.
            Err(e) => return Ok(Err(format!("validation-unreadable:{}", e.kind()))),
        }
        // A real stop is the first signal of the close as often as not:
        // recorded before the stop runs, and the obligation discharged only
        // by the stop's own answer.
        let signalled = self.engine.signal()?;
        // Every unfinished run of the worktree ends, an admitted one through
        // its item's stage: the close keeps no stage's job running.
        let answer = crate::validate::run::stop_worktree(
            self.run.settings,
            &self.run.engine.reach,
            Path::new(root),
            None,
            self.run.engine.env,
            self.run.engine.locking,
        )
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", e.key()));
        if answer.is_ok() {
            self.discharge_act(
                LaneDischarge::Validation(ValidationEnd::Stopped),
                &signalled,
            )?;
        }
        Ok(answer)
    }

    /// The worktree's validation runs under a lane that moved belong to the
    /// session that now holds the lane, which owes its own stop: the
    /// obligation is discharged `lane-moved` where it stands;
    /// nothing of this close touches that worktree.
    pub(super) fn release_validation_moved(&mut self) -> Result<()> {
        self.discharge_read(LaneDischarge::Validation(ValidationEnd::LaneMoved))
    }

    fn checkout_common(&self, lane: &Lane) -> PathBuf {
        lane.extra
            .get(ops::lane::CHECKOUT_COMMON)
            .and_then(Value::as_str)
            .map_or_else(
                || self.run.settings.roots.common.join(".git"),
                PathBuf::from,
            )
    }

    pub(super) fn mailbox_main<'common>(
        common: &'common Path,
        view: &Path,
    ) -> Result<Option<&'common Path>> {
        worktree::mailbox_main(common)
            .map_err(|cause| super::grants::view_remove_failed(view, &cause))
    }

    pub(super) fn view_checkout(root: &Path, view: &Path) -> Result<ViewCheckout> {
        worktree::view_checkout(root)
            .map_err(|cause| super::grants::view_remove_failed(view, &cause))
    }

    pub(super) fn view_mailbox_destination<'common>(
        root: &Path,
        common: Option<&'common Path>,
        git: &ViewCheckout,
        view: &Path,
    ) -> Result<Option<&'common Path>> {
        worktree::mailbox_destination(root, common, git)
            .map_err(|cause| super::grants::view_remove_failed(view, &cause))
    }

    pub(super) fn recover_view_mailbox(
        &mut self,
        main: &Path,
        item: &str,
        view: &Path,
    ) -> Result<()> {
        let _signalled = self.engine.signal()?;
        worktree::recover_mailbox(&self.run.settings.worktree_cli, main, item).map_err(|e| {
            super::grants::view_remove_failed(e.held.as_deref().unwrap_or(view), &e.cause)
        })
    }

    /// Release the lane's worktree the set records, or keep it with its
    /// reason, by this operation's own reads: the path gone discharges
    /// `worktree-gone`; a linked worktree (its `.git` a file,
    /// git-worktree(1) § DETAILS) with a dirty tree or commits whose landing
    /// is unproved is kept `dirty` or `unmerged`; a clean, merged one is
    /// removed, after the engine's signal is written, by the worktree
    /// package's `remove`, the one owner of what a removal must preserve (it
    /// moves every lane mailbox under the worktree to the main checkout's
    /// `tmp/lane-mail/` before git deletes the tree, and refuses a locked
    /// worktree, an unreconciled rebase map or an unregistered target before
    /// anything is removed), discharged `released` once the path reads gone,
    /// `kept:mail-unmoved` where the package moved no mailbox and removed
    /// nothing, or kept with the package's refusal; a path with no `.git`,
    /// or the main worktree, is kept as such. A path or a read that fails
    /// leaves the obligation standing `worktree-unreadable`: never released,
    /// never kept. Nothing to release where the set records no worktree.
    /// The reads trust one common git folder: the one the lane's
    /// registration recorded (`checkout_common`), which no lane can write,
    /// else the overseer's own checkout's.
    pub(super) fn release_worktree(&mut self, lane: &Lane) -> Result<Option<WorktreeRelease>> {
        let Some(path) = self.lane.worktree() else {
            return Ok(None);
        };
        let common = self.checkout_common(lane);
        let release = match worktree::plan(&path, &common, &self.run.settings.worktree_cli) {
            worktree::Plan::Answered(release) => {
                self.discharge_read(LaneDischarge::Worktree {
                    path,
                    end: WorktreeEnd::from(&release),
                })?;
                release
            }
            worktree::Plan::Remove { main } => {
                // The removal is an action: recorded before it runs.
                let signalled = self.engine.signal()?;
                let release = worktree::remove(&self.run.settings.worktree_cli, &main, &path);
                self.discharge_act(
                    LaneDischarge::Worktree {
                        path,
                        end: WorktreeEnd::from(&release),
                    },
                    &signalled,
                )?;
                release
            }
        };
        Ok(Some(release))
    }

    /// The worktree under a lane that moved belongs to the session that now
    /// holds the lane: the obligation is discharged `lane-moved` where it
    /// stands, as the validation stop is, and nothing of this close touches
    /// that worktree.
    pub(super) fn release_worktree_moved(&mut self) -> Result<()> {
        if let Some(path) = self.lane.worktree() {
            self.discharge_read(LaneDischarge::Worktree {
                path,
                end: WorktreeEnd::LaneMoved,
            })?;
        }
        Ok(())
    }

    /// The item's files out of the state directory once their archive
    /// stands (`archive::close_out`), the close of an item its tracker
    /// ended, before the provider's close, signalled before it runs: a
    /// removal that fails is the cause, and nothing past it runs.
    pub(super) fn close_out_files(
        &mut self,
        lane: &Lane,
        archive: bool,
        delivered: Option<&str>,
    ) -> Result<std::result::Result<Option<PathBuf>, String>> {
        let _signalled = self.engine.signal()?;
        let settings = self.run.settings;
        if lane.host.is_none()
            && let Some((path, commit)) = self.lane.worktree().zip(delivered)
            && let Err(cause) = worktree::reconcile_landed_map(
                &path,
                &self.checkout_common(lane),
                commit,
                &lane.item,
                settings,
                self.run.engine.locking,
            )
        {
            return Ok(Err(cause));
        }
        if !archive {
            return Ok(Ok(None));
        }
        Ok(crate::archive::close_out(
            &settings.archive_root,
            &settings.roots.project,
            &settings.state_dir,
            &lane.item,
            &[],
            self.run.engine.locking,
            self.run.engine.env.now_secs,
        )
        .map(|closed| closed.archive)
        .map_err(|e| format!("{}: {e}", e.key())))
    }

    /// The provider's close of a hosted lane's sandbox (its `close --item
    /// ITEM [--merged]`), signalled before it runs. The preservation
    /// prerequisite can refuse before the provider close is dispatched.
    pub(super) fn host_close(
        &mut self,
        lane: &Lane,
        merged: bool,
        landed: bool,
        proof: Option<&crate::watch::hosted::SandboxProof>,
        observation: &mut Value,
    ) -> Result<HostCloseDispatch> {
        use crate::watch::hosted;
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        let host = hosted::host_of(lane);
        // The close effect reaches this point only after its harness-end
        // proof. A still-running fleet row can be the exit it just judged.
        // A landed close-out for this attempt takes ordinary removal.
        // Other closes check this checkout's tip under provider ownership.
        let branch = !landed
            && !lane.read_only
            && matches!(
                lane.status,
                crate::state::LaneStatus::Running
                    | crate::state::LaneStatus::Stopped
                    | crate::state::LaneStatus::Done
            );
        let caps = self.host_capabilities(lane);
        let file = caps.as_ref().is_ok_and(|caps| caps.preserve_file);
        let recorded = ops::private::recorded(lane);
        let mark = if !recorded && (file || !branch && !lane.park_unresumed()) {
            ops::private::park_mark(lane)
        } else {
            Ok(recorded)
        };
        let preserve = if !matches!(mark, Ok(false)) {
            if !file {
                return Ok(HostCloseDispatch::PreserveBlocked(format!(
                    "hosted-close-unsupported item={} requires=preserve-file=verb",
                    lane.item
                )));
            }
            if !recorded && matches!(mark, Ok(true)) {
                ops::private::record_mark(
                    self.run.engine.path,
                    &lane.item,
                    self.run.engine.locking,
                )?;
            }
            Some("--preserve-file")
        } else if branch {
            match proof {
                Some(_) => Some("--preserve-branch"),
                None => match caps {
                    Ok(caps) if caps.preserve_branch => Some("--preserve-branch"),
                    Ok(_) => match self.observe_sandbox(lane) {
                        Ok(None) => None,
                        Ok(Some(sandbox)) => {
                            return Ok(HostCloseDispatch::PreserveBlocked(format!(
                                "host-preserve-branch-unsupported item={} sandbox={}",
                                lane.item, sandbox.state
                            )));
                        }
                        Err(cause) => {
                            return Ok(HostCloseDispatch::PreserveBlocked(format!(
                                "host-preserve-branch-unread item={} cause={cause}",
                                lane.item
                            )));
                        }
                    },
                    Err(cause) => return Ok(HostCloseDispatch::PreserveBlocked(cause)),
                },
            }
        } else {
            None
        };
        self.close_step_answered(CloseStep::Preserve);
        let _signalled = self.engine.signal()?;
        let pending = self.failures.provider_close_pending();
        self.record_provider_close_dispatch()?;
        self.reads.invalidate_sandbox();
        let answer = hosted::close(&scripts, host, &lane.item, merged, preserve, proof).map(
            |(answer, files)| {
                if let Some(files) = files {
                    observation["preserve_file"] = json!(files);
                }
                answer
            },
        );
        match &answer {
            Ok(hosted::HostClosed::Closed { .. }) => {
                self.close_step_answered(CloseStep::ProviderClose)
            }
            // An answered refusal clears this dispatch. An earlier close
            // with no answer can still run after this provider answers.
            Ok(hosted::HostClosed::Refused { .. }) | Err(hosted::Asked::Failed(_)) if !pending => {
                self.close_step_answered(CloseStep::ProviderClose);
            }
            Ok(hosted::HostClosed::Refused { .. }) | Err(_) => {}
        }
        Ok(HostCloseDispatch::Provider(answer))
    }

    /// Save the unanswered receipt under this owner before sending the
    /// command. An interrupted caller may leave its provider running.
    fn record_provider_close_dispatch(&mut self) -> Result<()> {
        let intent = read_intent(self.run.engine.path, self.engine.intent_id())?;
        let mut observation = match intent.observation {
            Some(Value::Object(fields)) => fields,
            _ => Map::new(),
        };
        self.record_close_failure(
            CloseStep::ProviderClose,
            json!({"host_close": "unanswered"}),
        );
        observation.insert(
            "close_failures".to_owned(),
            serde_json::to_value(&self.failures.0)?,
        );
        let applied = apply_lane_store(
            self.run,
            &Request::RecordOutcome(Box::new(RecordOutcome {
                intent_id: intent.id.clone(),
                outcome: Outcome::Unconfirmed,
                observation: Some(Value::Object(observation)),
                while_owner: self.while_owner.clone(),
                principal_keys: Some(self.keys()),
                set_revision: intent.obligations.as_ref().map(|set| set.revision),
                launch: None,
                session_id: None,
                server_start: None,
                server_socket: None,
                window: None,
                home: None,
                watch: None,
                members: Map::new(),
                notice: None,
            })),
        )?;
        let Report::RecordOutcome(recorded) = applied.report else {
            unreachable!("record-outcome returns its own report")
        };
        if recorded.intent.owner != self.while_owner
            || recorded.intent.outcome != Outcome::Unconfirmed
        {
            return Err(agent_runtime::Error::IntentOpen {
                intent: intent.id,
                op: intent.op.word(),
                target: intent.target,
            }
            .into());
        }
        Ok(())
    }

    pub(super) fn host_status(
        &self,
        lane: &Lane,
        harness: &str,
    ) -> std::result::Result<hosted::HostStatus, String> {
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        hosted::status(&scripts, hosted::host_of(lane), &lane.item, harness)
    }

    /// Ask the hosted Copilot harness to save its totals and exit.
    pub(super) fn host_copilot_exit(&mut self, lane: &Lane) -> Result<bool> {
        let _signalled = self.engine.signal()?;
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        Ok(hosted::send_copilot_exit(
            &scripts,
            hosted::host_of(lane),
            &lane.item,
            &self.run.settings.state_dir,
        ))
    }

    /// The provider's stop of a hosted lane's harness (its `stop --item
    /// ITEM --harness H`), signalled before it runs: what it answered, or
    /// `Err` with the cause of a stop that refused at the dispatcher or gave
    /// no answer.
    pub(super) fn host_stop(
        &mut self,
        lane: &Lane,
        harness: &str,
    ) -> Result<std::result::Result<crate::watch::hosted::HostStopped, crate::watch::hosted::Asked>>
    {
        let _signalled = self.engine.signal()?;
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        Ok(crate::watch::hosted::stop_answer(
            &scripts,
            crate::watch::hosted::host_of(lane),
            &lane.item,
            harness,
        ))
    }

    /// Whether the provider's status reads the hosted harness exited within
    /// the close bound (`ORCH_LANE_CLOSE_SECS`) after its stop: `Ok(false)`
    /// still running past it, `Err` the cause of a status read that failed.
    pub(super) fn host_exited(
        &self,
        lane: &Lane,
        harness: &str,
    ) -> Result<std::result::Result<bool, String>> {
        let scripts = crate::watch::overseer::scripts_dir(&self.run.settings.roots.project);
        let read = || match crate::watch::hosted::status(
            &scripts,
            crate::watch::hosted::host_of(lane),
            &lane.item,
            harness,
        ) {
            Ok(crate::watch::hosted::HostStatus::Exited) => Some(Ok(true)),
            Ok(crate::watch::hosted::HostStatus::Running) => None,
            Err(cause) => Some(Err(cause)),
        };
        Ok(agent_runtime::effects::poll_until(
            self.run.engine.clock,
            self.run.settings.close_grace.get()?,
            super::close::EXIT_POLL,
            read,
        )
        .unwrap_or(Ok(false)))
    }

    /// The close's base follow ([`follow_base`]), as its observation
    /// spells it: `followed branch=B`, or `refused cause=C`.
    pub(super) fn follow_base(&self) -> String {
        match follow_base(&self.run.settings.roots.project, "close") {
            Ok(branch) => format!("followed branch={branch}"),
            Err(reason) => format!("refused cause={reason}"),
        }
    }

    /// Whether `worktree merged ITEM`, asked from the project checkout,
    /// shows the item's branch merged: `Ok(true)` on 0, `Ok(false)` on 1,
    /// `Err` with the status on any other answer.
    pub(super) fn worktree_merged(&self, item: &str) -> std::result::Result<bool, String> {
        worktree::merged(
            &self.run.settings.worktree_cli,
            &self.run.settings.roots.project,
            item,
        )
    }

    /// The origin branches named for the lane's item, released once its
    /// work ended by the worktree package's `release-branches`, the owner
    /// of which branch the base holds and of its delete, asked from the
    /// main checkout of the lane's trusted common git folder and signalled
    /// before it runs. `Err` names a read that judged nothing: no branch is
    /// deleted.
    pub(super) fn release_branches(
        &mut self,
        lane: &Lane,
    ) -> Result<std::result::Result<BranchRelease, String>> {
        let common = self.checkout_common(lane);
        let main = match (common.file_name(), common.parent()) {
            (Some(name), Some(main)) if name == ".git" => main.to_path_buf(),
            _ => return Ok(Err(format!("checkout-unread common={}", common.display()))),
        };
        let project = &self.run.settings.roots.project;
        // A lane in another repository than the checkout's pushed nothing to
        // this origin, whose branches named for its key are not its own.
        if let Some(repo) = lane.repo.as_deref().filter(|r| !r.is_empty()) {
            match crate::repo::origin(&crate::repo::resolver(project), &main) {
                Ok(origin) if origin.eq_ignore_ascii_case(repo) => {}
                Ok(origin) => return Ok(Err(format!("repo-other origin={origin} lane={repo}"))),
                Err(unread) => return Ok(Err(format!("origin-unread {unread}"))),
            }
        }
        let _signalled = self.engine.signal()?;
        Ok(worktree::release_branches(
            &self.run.settings.worktree_cli,
            &main,
            &lane.item,
        ))
    }

    fn retain_close_observation(
        self,
        mut observation: Value,
        close: impl FnOnce(Operation<'a>, Value) -> EffectOutcome,
    ) -> EffectOutcome {
        if let Some(prior) = &self.prior {
            for key in ["archive", "mail"] {
                if let Some(value) = prior
                    .get(key)
                    .filter(|value| key == "archive" || value.is_object())
                    && (observation[key].is_null()
                        || (key == "mail" && observation[key] == "unread"))
                {
                    if key == "mail" && observation[key] == "unread" {
                        observation["mail_read"] = json!("unread");
                    }
                    observation[key] = value.clone();
                }
            }
            if let Some(receipt) = retained_provider_receipt(
                &self.item,
                &prior["host_close"],
                &observation["host_close"],
            ) {
                observation["host_close"] = json!(receipt);
            }
            if self.owes_mail_power()
                && observation.get("mail_power_restore").is_none()
                && let Some(cause) = prior.get("mail_power_restore")
            {
                observation["mail_power_restore"] = cause.clone();
            }
        }
        let LaneOperation {
            engine,
            lane,
            failures,
            ..
        } = self;
        let mut outcome = close(engine, observation.clone());
        note_cause(&mut outcome, lane.cause());
        if !outcome.ended() {
            failures.project(&observation, &mut outcome);
        }
        outcome
    }

    pub(super) fn settle(self, word: Word, observation: Value) -> EffectOutcome {
        if self.lane.settled().is_none() {
            return self.hold(observation);
        }
        self.retain_close_observation(observation, |engine, observation| {
            engine.settle(word, observation)
        })
    }

    pub(super) fn hold(self, observation: Value) -> EffectOutcome {
        self.retain_close_observation(observation, Operation::hold)
    }

    pub(super) fn refuse(self, cause: &str, observation: Value) -> EffectOutcome {
        self.retain_close_observation(observation, |engine, observation| {
            engine.refuse(cause, observation)
        })
    }
}

fn retained_provider_receipt<'a>(item: &str, prior: &'a Value, current: &Value) -> Option<&'a str> {
    let receipt = prior
        .as_str()
        .filter(|line| hosted::close_receipt(item, line))?;
    // Absence cannot tell us where the provider put the archive.
    (current.is_null()
        || receipt.starts_with("kept=")
            && current
                .as_str()
                .and_then(|line| line.strip_prefix("closed=absent item="))
                == Some(item))
    .then_some(receipt)
}

/// The checkout at `project` brought to the landed base by the orch
/// package's `sync-base`, which judges whether it may move (a checkout with
/// tracked changes refuses), run for the duty `tag` names: `Ok` the branch
/// it followed, `Err` the reason its `sync-base: REASON` line leads with,
/// `exit-N` where it printed none, `unstarted` where it could not start and
/// `timeout` for a fetch past the read bound.
#[allow(
    clippy::disallowed_methods,
    reason = "orch's one run of the orch package's base sync through the one runner, its repository named, for a close and a controller resume"
)]
pub fn follow_base(project: &Path, tag: &'static str) -> std::result::Result<String, String> {
    let script = crate::watch::overseer::scripts_dir(project).join("sync-base");
    let repository = project.display().to_string();
    match agent_runtime::host::run_tagged_in(
        tag,
        "sync-base",
        &script,
        "base-follow",
        &[repository.as_str()],
        agent_runtime::host::Place {
            cwd: Some(project),
            env: &[],
        },
        crate::watch::hosted::READ_BOUND,
    ) {
        Ok(out) if out.status.success() => {
            Ok(agent_runtime::host::stdout_text(&out).trim().to_owned())
        }
        Ok(out) => {
            let stderr = agent_runtime::host::stderr_text(&out);
            Err(stderr
                .lines()
                .find_map(|l| l.strip_prefix("sync-base: "))
                .and_then(|rest| rest.split_whitespace().next())
                .map_or_else(
                    || format!("exit-{}", out.status.code().unwrap_or(-1)),
                    str::to_owned,
                ))
        }
        Err(agent_runtime::Error::NotStarted { .. }) => Err("unstarted".to_owned()),
        Err(_) => Err("timeout".to_owned()),
    }
}

/// `cause` written as the outcome's `cause` where its observation names
/// none.
fn note_cause(outcome: &mut EffectOutcome, cause: Option<&str>) {
    if let Some(cause) = cause
        && !outcome.notes("cause")
    {
        outcome.annotate("cause", json!(cause));
    }
}

/// The lane intents' recording boundary: the engine's outcome applied with
/// the lane set's standing rows beside the engine's in `remaining` or
/// `untouched`, and the keys the store's moved-lane judgement takes, the
/// lane's stamp the intent was written at with the keys the engine's set
/// recorded under the harness role.
pub(super) fn apply_outcome(run: &Run, outcome: EffectOutcome) -> Result<OutcomeWritten> {
    let intent = read_intent(run.engine.path, outcome.intent_id())?;
    let rows: Vec<Value> = LaneObligationRecord::of(run.engine.path, &intent)?
        .map(|record| record.standing.iter().map(standing_value).collect())
        .unwrap_or_default();
    let keys = PrincipalKeys {
        since: LaneMembers::of(run.engine.path, &intent)?.lane_since,
        keys: outcome.principal_keys().to_vec(),
    };
    let copy = |mut written: OutcomeWritten| {
        let host = written
            .target
            .get("lane")
            .and_then(|lane| lane["host"].as_str());
        if written.recorded_now
            && written.intent.outcome == Outcome::Confirmed
            && let Some(host) = host
            && let Some(observation) = written.intent.observation.as_mut()
            && let Some(receipt) = observation.get("preserve_file")
        {
            observation["preserve_copy"] = ops::private::copy_close(run.settings, host, &intent.target, receipt)
                .unwrap_or_else(|cause| json!({"cause": cause.to_string(), "retry": format!("orch-runtime private copy --item {}", intent.target)}));
        }
        written
    };
    Ok(copy(agent_runtime::effects::apply_outcome_with(
        &run.engine,
        outcome,
        |wire| {
            wire.principal_keys = Some(keys);
            if let Some(observation) = wire.observation.as_mut() {
                if let Some(fields) = observation.as_object_mut()
                    && let Some(fresh) = fields.remove(FRESH_PRESERVE_REFUSAL)
                {
                    wire.members
                        .insert(FRESH_PRESERVE_REFUSAL.to_owned(), fresh);
                }
                for key in ["remaining", "untouched"] {
                    if let Some(Value::Array(held)) = observation.get_mut(key) {
                        held.extend(rows.iter().cloned());
                    }
                }
            }
        },
    )?))
}

/// One standing lane obligation as a reconcile's `remaining` carries it.
fn standing_value(obligation: &LaneObligation) -> Value {
    match obligation {
        LaneObligation::Validation => json!({"kind": "validation"}),
        LaneObligation::Worktree { path } => json!({"kind": "worktree", "path": path}),
    }
}

/// Persist the close the dispatcher found over a superseded launch, once the
/// launch intent is closed, judged against the host as the command's entry
/// is. It takes the typed close alone, never a request.
pub(super) fn persist_close(run: &Run, close: &ops::CloseOwnedResources) -> Result<Applied> {
    ops::apply_on(
        run.engine.path,
        &Request::CloseOwnedResources(Box::new(close.clone())),
        run.engine.env,
        run.engine.locking,
        &ops::Host::kernel(),
    )
}

/// The lane's recorded session read ended with the kernel's readers, as the
/// close transition judges a close with no stated ground.
pub(super) fn session_ended(lane: &Lane) -> Result<()> {
    ops::lane::ended(lane, &ops::Host::kernel())
}

/// The close verb's transitions, its one close and its park record, applied
/// as the command applies a request: with the kernel's readers.
pub(super) fn apply_request(
    path: &Path,
    request: &Request,
    env: &agent_runtime::journal::Env,
    locking: Locking,
) -> Result<Applied> {
    let host = ops::Host::kernel();
    ops::apply_on(path, request, env, locking, &host)
}

/// The accounts judge over this fleet's charges for one request, read with
/// the kernel's readers (`agent-runtime accounts pick` in process).
pub(super) fn pick_account<'a>(
    settings: &Settings,
    path: &Path,
    lane_host: &str,
    replaces: Option<&str>,
    request: &agent_runtime::accounts::PickRequest,
    time: impl Into<agent_runtime::accounts::ReadTime<'a>>,
) -> agent_runtime::accounts::PickAnswer {
    let host = ops::Host::kernel();
    ops::accounts::pick_fleet(
        settings,
        path,
        &host,
        Some(lane_host),
        replaces,
        request,
        agent_runtime::accounts::Naming::Judge,
        time,
    )
}

/// The lane set's store transition, applied as the engine's progress
/// writes are.
fn apply_lane_store(run: &Run, request: &Request) -> Result<Applied> {
    ops::apply(run.engine.path, request, run.engine.env, run.engine.locking)
}

/// The oldest unanswered ask the lane's mailbox holds, read through the
/// mailbox client (`lane-mail pending --item ITEM --root ROOT [--host]`): the
/// first envelope of kind `ask`. A hosted lane's mailbox is read under its
/// record's host, never the caller's. `Err` is a read that did not answer
/// ([`Unread::of`]), or a lane with no recorded root.
pub(super) fn pending_ask(
    cli: &Path,
    lane: &Lane,
    journal_root: Option<&str>,
) -> std::result::Result<Option<String>, Unread> {
    let root = mail_root(lane, journal_root)?;
    let hosted = lane.host.as_deref().filter(|h| !h.is_empty());
    let envelopes = Mailbox::new(cli.to_path_buf())
        .pending(&lane.item, root, hosted)
        .map_err(|refusal| Unread::of(&refusal))?;
    Ok(envelopes
        .iter()
        .find(|e| e.kind() == "ask")
        .map(|e| e.id().to_owned()))
}

fn mail_root<'a>(
    lane: &'a Lane,
    journal_root: Option<&'a str>,
) -> std::result::Result<&'a Path, Unread> {
    journal_root
        .map_or_else(|| hosted::mail_root(lane), Ok)
        .map(Path::new)
        .map_err(|cause| Unread::Failed {
            cause: cause.into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_runtime::intent::{LaunchIdentity, Obligation};

    fn identity(pid: u32) -> Identity {
        Identity {
            pid,
            start: format!("ticks:{pid}"),
        }
    }

    fn launch(
        pane: Option<&str>,
        server: Option<u64>,
        pid: Option<u64>,
        start: Option<&str>,
    ) -> LaunchIdentity {
        LaunchIdentity {
            pane: pane.map(str::to_owned),
            server,
            server_start: None,
            pid,
            start: start.map(str::to_owned),
        }
    }

    /// The set records a role per obligation, so a lane's launch record that
    /// names the recorded wake does not make the wake the principal harness.
    /// The harness is selected from the set by role, and a launch naming any
    /// other key is a moved lane under the one judgement the store applies
    /// too.
    #[test]
    fn a_launch_naming_the_recorded_wake_does_not_make_the_wake_the_harness() {
        let dir = tempfile::tempdir().unwrap();
        let roots = agent_runtime::settings::Roots {
            project: dir.path().into(),
            common: dir.path().into(),
        };
        let settings = crate::settings::load(
            &roots,
            &[],
            &crate::settings::Flags {
                state_dir: Some(dir.path().into()),
                private_env: false,
            },
        )
        .unwrap();
        let env = agent_runtime::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        };
        let path = dir.path().join(agent_runtime::record::FLEET_FILE_NAME);
        let intent: Intent = serde_json::from_value(json!({
            "id": "close-resources:KEN-1:1-1", "op": "close-resources",
            "target": "KEN-1", "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started"
        }))
        .unwrap();
        let mut fleet: Value = serde_json::from_str(crate::state::fixtures::FLEET).unwrap();
        fleet["intents"] = json!([intent]);
        std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
        let run = super::super::engine_run(
            &path,
            &settings,
            super::super::fleet_reach(&settings).unwrap(),
            &env,
            Locking::FLOCK,
            &agent_runtime::clock::SystemClock,
        );
        let harness = identity(11);
        let wake = identity(12);
        let set = Operation::open(
            &run,
            &intent,
            Bootstrap::Launch {
                launch: Some(&launch(Some("%7"), Some(4242), Some(11), Some("ticks:11"))),
                harness: None,
                auxiliary: Some(wake.clone()),
            },
        )
        .unwrap();
        assert_eq!(set.harness_identity(), Some(harness.clone()));
        let keys = PrincipalKeys {
            since: Some("2026-01-29T15:20:00Z".to_owned()),
            keys: set.principal_keys(),
        };
        assert_eq!(
            keys.keys,
            vec![
                Obligation::Pane {
                    pane: "%7".to_owned(),
                    server: 4242,
                    server_start: None
                },
                Obligation::Process(harness),
            ],
            "the keys are the harness role's alone, never the wake"
        );
        let mut lane: Lane =
            serde_json::from_value(json!({"item": "KEN-1", "status": "running"})).unwrap();
        lane.session_since = Some("2026-01-29T15:20:00Z".to_owned());
        lane.launch = Some(launch(Some("%7"), Some(4242), Some(12), Some("ticks:12")));
        assert!(
            crate::ops::lane_moved(&lane, &keys),
            "a launch naming the wake under the same stamp is a moved lane"
        );
        lane.launch = Some(launch(Some("%7"), Some(4242), Some(11), Some("ticks:11")));
        assert!(!crate::ops::lane_moved(&lane, &keys));
        lane.session_since = Some("2026-01-29T16:00:00Z".to_owned());
        assert!(
            crate::ops::lane_moved(&lane, &keys),
            "another stamp alone moves it"
        );
    }

    const ITEM: &str = "KEN-4687";
    const ROUND: &str = "1769600000123456789-1837";

    /// A detached close's world: two checkouts under one temporary root,
    /// each with a mailbox program at the install path that records the
    /// directory it ran in and its words, and answers nothing. `named` is
    /// the checkout the run's reach names (the start's); `own` is the one
    /// the process's settings were read in (the directory a detached job
    /// inherits), the fleet and the item under its state directory. A send
    /// through any other mailbox program or directory lands in `own`'s
    /// record, never outside the root.
    struct Detached {
        _dir: tempfile::TempDir,
        named: PathBuf,
        own: PathBuf,
        lane: PathBuf,
        settings: Settings,
        path: PathBuf,
    }

    fn recorder(checkout: &Path) -> PathBuf {
        let program = checkout.join(crate::settings::LANE_MAIL_CLI_DEFAULT);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        crate::write_executable(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s %s\\n' \"$(pwd -P)\" \"$*\" >> '{}'\nexit 2\n",
                checkout.join("mail.log").display()
            ),
        );
        program
    }

    impl Detached {
        fn new() -> Detached {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (named, own, lane) = (root.join("named"), root.join("own"), root.join("lane"));
            for checkout in [&named, &own] {
                recorder(checkout);
            }
            std::fs::create_dir_all(lane.join("tmp")).unwrap();
            let state = own.join("state");
            std::fs::create_dir_all(&state).unwrap();
            let settings = crate::settings::load(
                &agent_runtime::settings::Roots {
                    project: own.clone(),
                    common: own.clone(),
                },
                &[],
                &crate::settings::Flags {
                    state_dir: Some(state.clone()),
                    private_env: false,
                },
            )
            .unwrap();
            // What a mutant that reads the checkout's settings reaches.
            assert_eq!(
                settings.lane_mail_cli,
                own.join(crate::settings::LANE_MAIL_CLI_DEFAULT)
            );
            let path = state.join(agent_runtime::record::FLEET_FILE_NAME);
            let mut fleet: Value = serde_json::from_str(crate::state::fixtures::FLEET).unwrap();
            fleet["intents"] = json!([{
                "id": format!("close-resources:{ITEM}:1-1"), "op": "close-resources",
                "target": ITEM, "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started"
            }]);
            std::fs::write(&path, serde_json::to_vec(&fleet).unwrap()).unwrap();
            Detached {
                _dir: dir,
                named,
                own,
                lane,
                settings,
                path,
            }
        }

        fn reach(&self) -> agent_runtime::effects::Reach {
            agent_runtime::effects::Reach {
                mail_program: self.named.join(crate::settings::LANE_MAIL_CLI_DEFAULT),
                mail_root: self.named.clone(),
                notice_to: agent_runtime::effects::NoticeAudience::Owner,
                socket: None,
            }
        }

        fn lane(&self) -> Lane {
            serde_json::from_value(json!({
                "item": ITEM, "status": "running", "host": null,
                "mail_root": self.lane.display().to_string(),
            }))
            .unwrap()
        }

        fn intent(&self) -> Intent {
            serde_json::from_value(json!({
                "id": format!("close-resources:{ITEM}:1-1"), "op": "close-resources",
                "target": ITEM, "created_at": "2026-01-29T15:20:00Z", "outcome": "not-started"
            }))
            .unwrap()
        }

        /// The calls `checkout`'s program recorded: its directory, then its words.
        fn calls(checkout: &Path) -> Vec<String> {
            std::fs::read_to_string(checkout.join("mail.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    fn env() -> agent_runtime::journal::Env {
        agent_runtime::journal::Env {
            now_secs: 1_769_700_000,
            now_nanos: 1_769_700_000_000_000_000,
            nonce: 77,
            owner: None,
        }
    }

    #[test]
    fn a_terminal_close_can_archive_then_give_way_after_a_preserve_prerequisite_refusal() {
        let mut w = Detached::new();
        assert!(
            crate::validate::git(
                &w.own,
                "fixture-init",
                &["init", "--quiet"],
                &mut String::new()
            )
            .unwrap()
            .is_some()
        );
        w.settings.archive_root =
            crate::archive::ArchiveRoot::Configured(w._dir.path().join("archives"));
        let item_path = crate::state::item_path(&w.settings.state_dir, ITEM);
        std::fs::create_dir_all(item_path.parent().unwrap()).unwrap();
        std::fs::write(&item_path, crate::state::fixtures::ITEM).unwrap();
        let provider = w.own.join("provider");
        let dispatched = w.own.join("dispatched");
        crate::write_executable(
            &provider,
            format!(
                "#!/bin/sh\ncase $1 in\n  capabilities) printf '%s\\n' 'kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=none\tpool=plan\tland=lane\tpane=local';;\n  list) printf 'owner/repo/{ITEM}\\tstopped\\tfixture\\tfixture\\n';;\n  close) touch '{}'; exit 1;;\n  *) exit 2;;\nesac\n",
                dispatched.display()
            ),
        );
        crate::write_executable(
            &w.reach().mail_program,
            "#!/bin/sh\n[ \"$1\" = drain ] || exit 2\nprintf '%s\\n' 'count=0 first=none' 'receipts cursor=0 count=0 first=none'\n",
        );
        std::fs::write(
            &w.path,
            serde_json::to_vec(&json!({
                "intents": [],
                "fleet_log": [],
                "lanes": [{
                    "item": ITEM, "status": "stopped", "sandbox": "standing", "harness": "claude",
                    "kind": "ssh", "host": provider, "mail_root": w.lane, "viewer": false,
                    "session_since": "2026-01-29T15:00:00Z", "touched": [],
                }],
            }))
            .unwrap(),
        )
        .unwrap();

        let watch = agent_runtime::journal::Env::system().unwrap();
        let live_owner = watch.owner.clone().expect("the watch process is live");
        let close = |request: Value, env: &agent_runtime::journal::Env| {
            let request = serde_json::from_value(request).unwrap();
            let applied = apply_request(&w.path, &request, env, Locking::FLOCK).unwrap();
            let effect = super::super::live_effect(&applied.report).unwrap();
            let run = super::super::Run {
                close_reads: CloseReads::default(),
                engine: super::super::engine_run(
                    &w.path,
                    &w.settings,
                    w.reach(),
                    env,
                    Locking::FLOCK,
                    &agent_runtime::clock::SystemClock,
                ),
                settings: &w.settings,
            };
            let super::super::Effected::Recorded(result) =
                super::super::run_effect(&run, &request, effect).unwrap()
            else {
                panic!("the close ran in the requester");
            };
            let Report::RecordOutcome(recorded) = result.report else {
                panic!("the close recorded an outcome");
            };
            recorded.intent
        };

        let full = close(
            json!({
                "op": "close-owned-resources", "item": ITEM,
                "terminal": {"verdict": "canceled", "source": "tracker"},
            }),
            &watch,
        );
        assert_eq!(full.outcome, Outcome::Unconfirmed);
        assert!(full.obligations.as_ref().unwrap().signalled);
        let observation = full.observation.as_ref().unwrap();
        assert_eq!(observation["item_files"], "removed", "{observation}");
        assert!(Path::new(observation["archive"].as_str().unwrap()).is_file());
        assert!(!item_path.exists());
        assert_eq!(
            observation["cause"],
            format!("host-preserve-branch-unsupported item={ITEM} sandbox=stopped")
        );
        assert!(!dispatched.exists());

        let overseer = agent_runtime::journal::Env {
            owner: Some(Owner {
                pid: u64::MAX,
                start: live_owner.start.clone(),
            }),
            nonce: watch.nonce + 1,
            ..watch
        };
        assert!(matches!(
            agent_runtime::effects::owner(&Intent {
                owner: Some(live_owner),
                ..full
            }),
            Reading::Live(_)
        ));
        let kept = close(
            json!({
                "op": "close-owned-resources", "item": ITEM,
                "no_landing": {"reason": "restart-recovery", "source": "overseer"},
            }),
            &overseer,
        );
        assert_eq!(kept.outcome, Outcome::Confirmed);
        assert!(w.lane.is_dir());
        assert!(!dispatched.exists());
    }

    #[test]
    fn a_provider_archive_receipt_survives_only_missing_or_less_informative_answers() {
        let kept = "kept=/archives/KEN-H.bundle";
        let absent = "closed=absent item=KEN-H";
        for (prior, current, expected) in [
            (kept, None, Some(kept)),
            (kept, Some(absent), Some(kept)),
            (kept, Some("kept=/archives/new.bundle"), None),
            (kept, Some("refused"), None),
            (absent, None, Some(absent)),
            ("closed=absent item=KEN-OTHER", None, None),
            ("unanswered", None, None),
        ] {
            assert_eq!(
                retained_provider_receipt("KEN-H", &json!(prior), &json!(current)),
                expected,
                "{prior}, {current:?}"
            );
        }
    }

    #[test]
    fn a_held_window_close_keeps_its_engine_cause_beside_a_previous_list_failure() {
        let w = Detached::new();
        let env = env();
        let run = super::super::Run {
            close_reads: CloseReads::default(),
            engine: super::super::engine_run(
                &w.path,
                &w.settings,
                w.reach(),
                &env,
                Locking::FLOCK,
                &agent_runtime::clock::SystemClock,
            ),
            settings: &w.settings,
        };
        let mut lane = w.lane();
        // The test's own process is alive but does not answer as a pane server.
        lane.launch = Some(launch(
            Some("%1"),
            Some(u64::from(std::process::id())),
            None,
            None,
        ));
        let mut intent = w.intent();
        intent.observation = Some(json!({"host_list_read": "list exit=1 prior failure"}));
        let mut close = LaneOperation::open_close(&run, &intent, &lane).unwrap();
        assert!(matches!(
            close.engine().close_target_window(None).unwrap(),
            agent_runtime::effects::WindowClose::Unobservable {
                cause: "server-unreachable"
            }
        ));
        let outcome = close.settle(Word::Confirmed, json!({}));
        assert!(!outcome.ended());
        let observation = outcome.wire("orch-runtime").observation.unwrap();
        assert_eq!(observation["cause"], "pane-close:server-unreachable");
        assert_eq!(
            observation["close_failures"]["list"]["host_list_read"],
            "list exit=1 prior failure"
        );
        assert!(observation["host_close"].is_null());
    }

    /// A detached close reads the lane's pending asks through the mailbox
    /// program its start named, never the one the checkout it inherited
    /// would name.
    #[test]
    fn a_close_reads_the_lanes_asks_through_its_runs_reach_never_the_inherited_checkouts() {
        let w = Detached::new();
        let env = env();
        let run = super::super::Run {
            close_reads: CloseReads::default(),
            engine: super::super::engine_run(
                &w.path,
                &w.settings,
                w.reach(),
                &env,
                Locking::FLOCK,
                &agent_runtime::clock::SystemClock,
            ),
            settings: &w.settings,
        };
        let lane = w.lane();
        let mut close = LaneOperation::open_close(&run, &w.intent(), &lane).unwrap();
        let _ = close.unanswered_ask(&lane, false);
        let calls = Detached::calls(&w.named);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(
            calls[0].contains(&format!(" pending --item {ITEM} ")),
            "{calls:?}"
        );
        assert_eq!(Detached::calls(&w.own), Vec::<String>::new());
    }

    /// A detached close's validation stop sends the end notices its stop
    /// owes through its run's reach: the program the start named, run in
    /// the root the start named, never the inherited checkout's program or
    /// directory.
    #[test]
    fn a_close_sends_its_validation_stops_notices_through_its_runs_reach_in_its_root() {
        let w = Detached::new();
        let open = w.lane.join("tmp/dev-validate-open");
        let done = w.lane.join("tmp/dev-validate-done");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::create_dir_all(&done).unwrap();
        std::fs::write(open.join("start"), "start=1\n").unwrap();
        std::fs::write(done.join("start"), "start=1\n").unwrap();
        std::fs::write(done.join("exit"), "guard-exit=0 at=1769600002\n").unwrap();
        let mut item: Value = serde_json::from_str(crate::state::fixtures::ITEM).unwrap();
        item["worktree"] = json!(w.lane.display().to_string());
        let stages = item["stages"].as_array_mut().unwrap();
        stages.push(json!({
            "kind": "validate", "round_id": ROUND, "start": 1769600001, "end": null,
            "run_dir": open.display().to_string(),
            "job": {"record": open.join("runner").display().to_string()}
        }));
        stages.push(json!({
            "kind": "validate", "round_id": ROUND, "start": 1769600001, "end": 1769600002,
            "run_dir": done.display().to_string(), "outcome": "pass",
            "job": {"record": done.join("runner").display().to_string(), "runner": "attached"},
            "notice": {"to": ITEM, "key": "validate-done", "owner": "owed",
                       "text": format!("validation-end run=done state=pass run-dir={}", done.display())}
        }));
        let record = crate::state::item_path(&w.settings.state_dir, ITEM);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, serde_json::to_vec(&item).unwrap()).unwrap();
        let env = env();
        let run = super::super::Run {
            close_reads: CloseReads::default(),
            engine: super::super::engine_run(
                &w.path,
                &w.settings,
                w.reach(),
                &env,
                Locking::FLOCK,
                &agent_runtime::clock::SystemClock,
            ),
            settings: &w.settings,
        };
        let lane = w.lane();
        let mut close = LaneOperation::open_close(&run, &w.intent(), &lane).unwrap();
        close.stop_validations(&lane).unwrap().unwrap();
        let closed: Value = serde_json::from_slice(&std::fs::read(record).unwrap()).unwrap();
        let stopped = closed["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|stage| stage["run_dir"] == open.display().to_string())
            .unwrap();
        assert_eq!(stopped["outcome"], "stopped");
        let calls = Detached::calls(&w.named);
        assert!(
            calls.iter().any(|c| c.starts_with(&format!(
                "{} send --item {ITEM} --data validate ",
                w.named.display()
            ))),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|c| c.starts_with(&format!("{} ", w.named.display()))),
            "{calls:?}"
        );
        assert_eq!(Detached::calls(&w.own), Vec::<String>::new());
    }
}
