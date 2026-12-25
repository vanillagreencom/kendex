//! The catalog validation entry and its text protocol.
use super::{StartPurpose, StartRequest, files, run};
use crate::error::{Error, Result};
use crate::settings::{self, Settings};
use crate::state::ValidateMode;
use agent_runtime::clock::SystemClock;
use agent_runtime::journal::Env;
use agent_runtime::record::Locking;
use clap::Args as ClapArgs;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The word every refusal and notice of `validate entry` opens with.
const VALIDATE: &str = "validate";

#[derive(ClapArgs)]
#[command(
    long_about = "Run the project's declared validation, or inspect a recorded run. A start prints state=started with its run directory before waiting, then state=done with validate=pass, FAILING or no-verdict. Exit 3 is a detached start or a --wait call whose budget expired while the run continues or before it started: it prints state=running with the run directory, which --wait --run-dir follows on, or, for a run not yet started, state=queued, which the next paragraph routes.

--wait --worktree W --run-id ID follows an admitted run another seat starts, from before its run directory exists. While the run's start record is absent the run is queued; once it stands, the call follows the run as --wait --run-dir does, under the one budget. A budget that ends before the start prints state=queued waited-secs=N run-dir=DIR and exits 3, and the same call follows the run on. An id no round admitted refuses run-unadmitted; a run whose admission closed with no start record, such as a start refused after the admission, refuses run-ended-unstarted with the admission's outcome and, as its cause, the key of the refusal that kept the run from starting where one stood, else the close's word; and a run whose last start was refused before it recorded the run refuses start-refused with that start's key as its cause, the admission staying open for the next start under the same id.

A run has no time limit: its executor ends it as stalled only after the start's quiet-secs with no output, no new process and no CPU work, and a wait then prints validate=FAILING cause=stalled step=STEP last-line=LINE. Poll defaults to 30 seconds; a detached start or a --wait call defaults to a 540-second budget, so one call fits under a harness's foreground call limit. --foreground (also --attached) keeps execution inside the caller's process tree and waits for the run's end; it takes no --budget.

An admitted --run-id uses the runtime's declaration and base to resolve the mode. An ad-hoc start defaults to full. An ad-hoc start, one with no --run-id and no --reproduce, refuses queue-only-unadmitted route=--run-id before it records a run, whatever --validate-mode it names, where required merge-group CI covers the change, the CI target matches the classified landing and publication targets, and the classifier confirms queue-only policy there: the merge queue's run is the proof, and the round's admitted --run-id start defers to it (a clean restack starts --run-id ID --validate-mode ci --base origin/BASE, with no --restack). A docs-only snapshot keeps its route. Every start but --reproduce and a docs-only snapshot asks whether required CI takes the change, at an open pull request's base or, before one opens, the resolved base branch; ORCH_PR_ORDER is no input. Range and ci requests require --base; full ignores a carried base with a notice. --reproduce forces fresh local work without CI admission or selector preview. --restack is a ci request for a clean restack. Add --restack-conflict to validate a restack after conflict resolution. See the Conflict resolution section in merge-pr-restack.md for local validation and handback.

Use --final-head HEAD with --run-id ID, --validate-mode ci and --base COMPARISON to run the declared selector locally for an exact clean commit and its whole-branch comparison. Use --final-target and --final-pr from the publication refusal when present. Final execution requires a covered, non-docs-only comparison on a live queue-only target with the declared CI check required for merge_group. Other changes use the ordinary admitted route. An ordinary queue deferral leaves proof to required CI and cannot satisfy the final-head check.

--resolve-mode with --base can execute the configured validate.selection_cmd for a preview and build repository tools before any validation run is recorded. With no selector configured, there is no selector command to run. Without --base, --resolve-mode reports the declared mode (range or full) without resolving a base or running the selector. The orch-runtime wrapper can build a missing matching runtime before it handles either form.

When preparing a prescribed cold-cache acceptance run, skip a separate mode probe with --base in the acceptance target. If the declaration alone suffices, read it directly or use an already-built matching runtime to run --resolve-mode without --base. Set up the approved caches and start measurement and accounting before any invocation that can build in the acceptance target. Include runtime bootstrap and tool builds in the single validation launch's measurement or handle them as the approved protocol specifies.

A dev start that resolves to ci prints validate-mode=ci local-checks=targeted-only after state=started. A start admitted by the orchestrator (--run-id) runs only the selector preview when a selector is declared, required merge-group CI covers the change, the CI target agrees with the classified landing and publication targets, and the classifier confirms queue-only policy there. With a usable preview and required CI coverage, standalone publication starts and those with per-push or unreadable target policy run the selector or reuse a qualifying pass. Review checkpoints follow the same rule. An admitted fix that defers to required merge-group CI previews the whole branch comparison. If the whole-branch deferred preview cannot establish a selection, a distinct stamped comparison can still run its selector locally. An unreadable selection keeps the local fallback; an unreadable merge-group context fails validation. A successful CI-covered run leaves required CI pending.

A docs-only snapshot runs the declared selector scoped, else DEV_VALIDATE_TEXT_CMD. Without either declaration it uses the range/full command and records that mode. A scoped docs pass proves that snapshot. Required CI records pending, never a local CI pass.

--record reads mode, selection, verdict, identity, scope, fallback, wall time and the host kind and any reported host-target of a --host run. A run whose executor and command are gone with no sentinel reads verdict=FAILING state=lost there, as --wait reads it state=lost validate=FAILING; one a stop ended reads verdict=no-verdict, as --wait reads it state=done stopped validate=no-verdict. The last valid command line of the form 'validate: lanes=NAME[,NAME...] selection=all|subset|battery' supplies selection; a malformed last candidate supplies no lanes. --last-pass refuses a later red or unordered run.

A live or unreadable start obligation refuses a second run. A started run whose job is gone closes at the next start as the round's reconcile closes it, and its end notice is sent, before that start judges its own admission, so the close stands whatever the start answers; a start under the gone run's own admission then refuses run-ended. --stop ends only the recorded unit or command identities. A command exit 3 without a separate failure cause fails ordinary worker scoped CI validation and records no-verdict for other runs. A command's own 124 or 137 is a failure.

--host runs an admitted --run-id's executor on a second host at the lane's commit, through the provider ORCH_VALIDATE_HOST names (a path, as ORCH_LANE_HOST names one). With ORCH_VALIDATE_HOST unset, host runs are off: a --host start takes the local route a start without it takes, and no host step runs. The start is the admitted start: it resolves the proof here, records it on the admitted stage and writes the run directory, with host=KIND, the kind the host's capability line declares, and item=ITEM in its start record; --record prints the host. A worktree that holds anything its HEAD lacks, the commit the host runs (a change to a tracked file, or an untracked file the project does not ignore), refuses host-tree-uncommitted; a host whose capability line does not declare validate=verb refuses host-validate-undeclared, and an unreadable line host-capabilities-unreadable. The executor then asks the provider's validate verb, one long-pool call per step of the unit, waiting --poll seconds (default 30) outside any slot after a call that read the run running, found its tree's runtime still building or found the pool full, and hands the host's log, warning, timing and sentinel back into the run directory; the stage then closes and the end notice is sent as for a local run. The call holds the caller's process tree for the run's length, as --foreground does, and takes no --budget, --foreground, --fresh, --reproduce or --restack. When the executor cannot read the host, the log records validate-host: host-call-failed. Ordinary worker scoped CI fails validation and other runs record no-verdict. A host run that ended with no sentinel fails with validate-host: host-run-lost. A stop of a host run (validate stop by its run directory, closed stage included, or a lane close's or a round recovery's stop of its worktree) asks the provider the stopping process's ORCH_VALIDATE_HOST names for validate --stop, whether or not the run's caller still runs, and refuses stop-failed with host-stop-failed until the host answers stopped. The SSH provider records cancellation before cleanup and answers stopped only after the unit is gone. A stop that finds a live build claim or fails to remove the unit leaves cleanup owed for a later stop or preparation. --stop reads its settings from the worktree, which the lane writes, so it asks no provider and refuses stop-failed with host-stop-failed for a host run its host may still hold. --stop --release-host first releases each ended such run of the worktree: host-released released=operator with the cause, which its log also names; a run with no sentinel keeps the refusal."
)]
pub struct Args {
    #[arg(long)]
    pub worktree: Option<PathBuf>,
    #[arg(long)]
    pub run_dir: Option<PathBuf>,
    #[arg(long)]
    pub run_id: Option<String>,
    /// Execute the whole-branch selector for this admitted publication head.
    #[arg(long, requires_all = ["run_id", "base", "validate_mode"], conflicts_with_all = ["reproduce", "restack", "host"])]
    pub final_head: Option<String>,
    /// The publication target branch reported by the proof refusal.
    #[arg(long, requires = "final_head")]
    pub final_target: Option<String>,
    /// The numbered pull request named by the proof refusal.
    #[arg(long, requires = "final_head", value_parser=clap::value_parser!(u64).range(1..))]
    pub final_pr: Option<u64>,
    #[arg(long)]
    pub wait: bool,
    #[arg(long)]
    pub stop: bool,
    #[arg(long)]
    pub child: bool,
    #[arg(long, hide = true, requires = "child")]
    group_leader: Option<PathBuf>,
    #[arg(long)]
    pub record: bool,
    #[arg(long)]
    pub resolve_mode: bool,
    #[arg(long)]
    pub last_pass: bool,
    #[arg(long)]
    pub live: bool,
    #[arg(long)]
    pub validate_mode: Option<String>,
    #[arg(long)]
    pub base: Option<String>,
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
    pub poll: Option<u64>,
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
    pub budget: Option<u64>,
    #[arg(long, alias = "attached")]
    pub foreground: bool,
    #[arg(long)]
    pub fresh: bool,
    #[arg(long)]
    pub reproduce: bool,
    #[arg(long)]
    pub restack: bool,
    #[arg(long, requires = "restack")]
    pub restack_conflict: bool,
    #[arg(long, hide = true)]
    pub restack_check: bool,
    #[arg(long)]
    pub host: bool,
    #[arg(long)]
    pub release_host: bool,
    #[arg(long, hide = true)]
    pub host_child: bool,
}

/// How long one start or `--wait` call follows a run: under the 600-second
/// ceiling of one Claude Code foreground call, so the call returns to its
/// caller's turn rather than being cut off or moved to the harness
/// background, where nothing wakes the caller when the run ends.
pub(crate) const WAIT_BUDGET_SECS: u64 = 540;

pub struct TextReply {
    pub text: String,
    pub exit: i32,
}
impl TextReply {
    fn new(text: String, exit: i32) -> Self {
        Self { text, exit }
    }
}

pub fn resolve_at(worktree: &Path, flags: &settings::Flags) -> Result<Settings> {
    let settings = settings::load(
        &agent_runtime::settings::roots(worktree)?,
        &std::env::vars_os().collect::<Vec<_>>(),
        flags,
    )?;
    settings.tell_skipped();
    Ok(settings)
}

fn request(base: Option<String>) -> StartRequest {
    StartRequest {
        item: None,
        round: None,
        run_dir: None,
        base,
        mode: None,
        cause: None,
        caller: "dev".into(),
        poll: 30,
        fresh: false,
        foreground: false,
        reproduce: false,
        restack: false,
        restack_conflict: false,
    }
}

pub fn mode(
    settings: &Settings,
    worktree: &Path,
    base: Option<String>,
    env: &Env,
) -> Result<ValidateMode> {
    if base.is_none() {
        return Ok(if settings.validate.range_cmd.is_some() {
            ValidateMode::Range
        } else {
            ValidateMode::Full
        });
    }
    let scratch = super::Scratch::new(env)?;
    Ok(super::settle(
        settings,
        &scratch,
        worktree,
        &request(base),
        super::RunSource::ModeRead,
    )?
    .mode)
}

fn arguments(args: &Args) -> Result<()> {
    let actions = [
        args.wait,
        args.stop,
        args.child,
        args.record,
        args.resolve_mode,
        args.last_pass,
        args.live,
        args.restack_check,
        args.host_child,
    ];
    if actions.into_iter().filter(|v| *v).count() > 1 {
        return Err(files::unreadable("mode-conflict", "one action required"));
    }
    let file_read = args.wait || args.child || args.record;
    let start = !actions.into_iter().any(|v| v);
    // A wait on a run another seat starts names the run as its start does.
    let queued = args.wait && args.run_id.is_some();
    let unused = if file_read && !queued && args.worktree.is_some() {
        Some("--worktree")
    } else if (!file_read || queued) && !args.host_child && args.run_dir.is_some() {
        Some("--run-dir")
    } else if !(args.wait || (start && !args.foreground)) && args.budget.is_some() {
        Some("--budget")
    } else if !start && args.poll.is_some() {
        Some("--poll")
    } else if !start && args.validate_mode.is_some() {
        Some("--validate-mode")
    } else if !start
        && (args.foreground
            || args.fresh
            || args.reproduce
            || args.restack
            || (args.run_id.is_some() && !queued))
    {
        return Err(files::unreadable("option-unused", "start options"));
    } else if !start && !args.resolve_mode && !args.restack_check && args.base.is_some() {
        Some("--base")
    } else {
        None
    };
    if let Some(option) = unused {
        return Err(files::unread_value("option-unused", "cause", option));
    }
    if let Some(head) = &args.final_head {
        if args.validate_mode.as_deref() != Some("ci") {
            return Err(files::unread_value(
                "required",
                "cause",
                "--validate-mode ci",
            ));
        }
        if !super::full_object_id(head) {
            return Err(files::unread_value("invalid-final-head", "head", head));
        }
    }
    if args.release_host && !args.stop {
        return Err(files::unread_value(
            "option-unused",
            "cause",
            "--release-host",
        ));
    }
    if args.host {
        // A host run is an admitted start held in the caller's process
        // tree, run fresh on the host's own executor.
        let unused = [
            (!start, "--host"),
            (args.foreground, "--foreground"),
            (args.fresh, "--fresh"),
            (args.reproduce, "--reproduce"),
            (args.restack, "--restack"),
            (args.budget.is_some(), "--budget"),
        ];
        if let Some((_, option)) = unused.into_iter().find(|(set, _)| *set) {
            return Err(files::unread_value("option-unused", "cause", option));
        }
        if args.run_id.is_none() {
            return Err(files::unread_value("required", "cause", "--run-id"));
        }
    }
    if let Some(id) = &args.run_id {
        let bytes = id.as_bytes();
        if bytes.len() <= 17
            || bytes[8] != b'T'
            || bytes[15] != b'Z'
            || bytes[16] != b'-'
            || !bytes[..8]
                .iter()
                .chain(&bytes[9..15])
                .all(u8::is_ascii_digit)
            || !bytes[17..].iter().all(u8::is_ascii_alphanumeric)
        {
            return Err(files::unreadable("invalid-run-id", id));
        }
    }
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "the catalog entry loads the named project's settings and publishes its text answer"
)]
pub fn dispatch(args: &Args, flags: &settings::Flags, env: &Env, locking: Locking) -> i32 {
    match entry(args, flags, env, locking) {
        Ok(answer) => {
            if !answer.text.is_empty() && writeln!(std::io::stdout(), "{}", answer.text).is_err() {
                return 1;
            }
            answer.exit
        }
        Err(Failure { error, exit }) => {
            let diagnostic = crate::protocol::diagnostic_line(&error).replacen(
                "orch-runtime:",
                &format!("{VALIDATE}:"),
                1,
            );
            // The text carries a cause's own words and comes first, so the
            // keyed line ends stderr: `lane-host-ssh` records the last line
            // of a report whose lines open with none of the prefixes it keys.
            let _ = writeln!(std::io::stderr(), "{error}\n{diagnostic}");
            exit
        }
    }
}

/// A refusal and the status it exits with: 2 for a refused request, 1
/// where a stop could not end a run or the restack check could not read a
/// fact it needs.
struct Failure {
    error: Box<Error>,
    exit: i32,
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure {
            error: Box::new(error),
            exit: 2,
        }
    }
}
fn unanswered_refusal(error: Error) -> Failure {
    Failure {
        error: Box::new(error),
        exit: 1,
    }
}

/// The dev validation step reads the CI answer before running local checks.
fn write_started(line: &str, mode: ValidateMode, restack: bool) -> Result<()> {
    let advice = if mode == ValidateMode::Ci && !restack {
        "\nvalidate-mode=ci local-checks=targeted-only \
         Outside this entry, run only targeted rows (fixtures and must-fail controls). Required CI stays pending."
    } else {
        ""
    };
    writeln!(std::io::stdout(), "{line}{advice}").map_err(|e| files::unreadable("stdout", e))
}

#[allow(
    clippy::disallowed_methods,
    reason = "the catalog entry owns standalone admission, and publishes the directory before waiting for its executor"
)]
fn entry(
    args: &Args,
    flags: &settings::Flags,
    env: &Env,
    locking: Locking,
) -> std::result::Result<TextReply, Failure> {
    arguments(args)?;
    let budget = args.budget.unwrap_or(WAIT_BUDGET_SECS);
    let dir = || {
        args.run_dir
            .as_deref()
            .ok_or_else(|| files::unread_value("required", "cause", "--run-dir"))
    };
    if args.child {
        let dir = dir()?;
        let group_leader = match &args.group_leader {
            Some(path) => path.clone(),
            None => {
                let start = files::fields(&dir.join("start"))?;
                let worktree = start
                    .get("worktree")
                    .ok_or_else(|| files::unread_value("no-run", "cause", "worktree"))?;
                let settings = resolve_at(Path::new(worktree), flags)?;
                super::group_leader(&settings)
            }
        };
        run::execute(dir, &SystemClock, &group_leader)?;
        return Ok(TextReply::new(String::new(), 0));
    }
    if args.record {
        return Ok(TextReply::new(files::RunFile::read(dir()?)?.record()?, 0));
    }
    let worktree = || -> Result<PathBuf> {
        let worktree = args
            .worktree
            .as_deref()
            .ok_or_else(|| files::unread_value("required", "cause", "--worktree"))?;
        let worktree =
            fs::canonicalize(worktree).map_err(|e| files::unreadable("not-directory", e))?;
        if !worktree.is_dir() {
            return Err(files::unreadable("not-directory", worktree.display()));
        }
        Ok(worktree)
    };
    if args.wait {
        let (text, exit) = match &args.run_id {
            Some(id) => {
                let worktree = worktree()?;
                files::wait_queued(
                    &resolve_at(&worktree, flags)?.state_dir,
                    &super::run_dir_of(&worktree, id),
                    budget,
                    super::POLL_DEFAULT,
                    &SystemClock,
                )?
            }
            None => files::wait(dir()?, budget, &SystemClock)?,
        };
        return Ok(TextReply::new(text, exit));
    }
    let worktree = worktree()?;
    if args.host_child {
        // A host's half of a run the lane's start sent it: the copy at
        // --run-dir runs in this tree, under this host's bound.
        let dir = dir()?;
        let settings = resolve_at(&worktree, flags)?;
        let memory = super::memory_bound(&settings.validate)?;
        run::host_copy(dir, &worktree, &memory)?;
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        launch_child(dir, name, &memory, Some(&settings.roots.project), None)?;
        return Ok(TextReply::new(
            format!("state=started run-dir={}", dir.display()),
            0,
        ));
    }
    if args.live {
        return Ok(match files::live(&worktree)? {
            Some((dir, pid)) => TextReply::new(format!("run-dir={} pid={pid}", dir.display()), 0),
            None => TextReply::new("live=none".into(), 1),
        });
    }
    if args.last_pass {
        let (text, exit) = files::last_pass(&worktree)?.line();
        return Ok(TextReply::new(text, exit));
    }
    if args.restack_check {
        let base = args
            .base
            .as_deref()
            .ok_or_else(|| files::unread_value("required", "cause", "--base"))?;
        let settings = resolve_at(&worktree, flags).map_err(unanswered_refusal)?;
        let declaration = crate::ops::proof::Declaration::of(&settings.validate);
        let (text, exit) = crate::ops::proof::restack(&worktree, base, &declaration, env)
            .map_err(unanswered_refusal)?;
        return Ok(TextReply::new(text, exit));
    }
    let settings = resolve_at(&worktree, flags)?;
    if args.stop {
        // No dispatch is installed: these settings are the worktree's, which
        // the lane writes, so they never name a provider this stop runs.
        if args.release_host {
            run::release_ended_hosts(&worktree).map_err(unanswered_refusal)?;
        }
        let reach = crate::effects::fleet_mailbox(&settings);
        let run::WorktreeStop { units, groups } =
            run::stop_worktree(&settings, &reach, &worktree, None, env, locking)
                .map_err(unanswered_refusal)?;
        return Ok(TextReply::new(
            format!("state=stopped units={units} groups={groups}"),
            0,
        ));
    }
    if args.resolve_mode {
        return Ok(TextReply::new(
            format!(
                "validate-mode={}",
                mode(&settings, &worktree, args.base.clone(), env)?.word()
            ),
            0,
        ));
    }
    let explicit_mode = args.validate_mode.as_deref().map(files::mode).transpose()?;
    let mode = explicit_mode.unwrap_or(if args.run_id.is_some() && args.base.is_some() {
        ValidateMode::Range
    } else {
        ValidateMode::Full
    });
    if mode == ValidateMode::Docs {
        return Err(
            files::unreadable("invalid-mode", "docs is resolved from classification").into(),
        );
    }
    if args.reproduce && mode == ValidateMode::Ci {
        return Err(files::unread_value("reproduce-ci", "cause", "ci").into());
    }
    if args.restack && mode != ValidateMode::Ci {
        return Err(files::unread_value("option-unused", "cause", "--restack").into());
    }
    let base = if mode == ValidateMode::Full {
        if args.base.is_some() {
            let _ = writeln!(
                std::io::stderr(),
                "{VALIDATE}: option-ignored option=--base validate-mode=full"
            );
        }
        None
    } else {
        args.base.clone()
    };
    let mut req = request(base);
    req.mode = if args.run_id.is_some() {
        explicit_mode
    } else {
        Some(mode)
    };
    req.poll = args.poll.unwrap_or(30);
    req.fresh = args.fresh;
    req.foreground = args.foreground;
    req.reproduce = args.reproduce;
    req.restack = args.restack;
    req.restack_conflict = args.restack_conflict;
    req.caller = if args.restack { "restack" } else { "dev" }.into();
    if let Some(id) = &args.run_id {
        req.run_dir = Some(super::run_dir_of(&worktree, id).display().to_string());
        // Host runs are off unless the settings name their provider: a
        // `--host` start then takes the local route, and no host step runs.
        let host = settings
            .dispatch
            .validate_host()
            .filter(|_| args.host)
            .map(str::to_owned);
        if host.is_some() {
            // The entry loads its own settings, apart from the binary's
            // other verbs: a provider call takes its pool's slot only once
            // they are installed.
            crate::provider::install(settings.dispatch.clone());
        }
        let started = super::start_on(
            &settings,
            &req,
            (
                Some(&worktree),
                args.final_head
                    .as_deref()
                    .map_or(StartPurpose::Round, |head| StartPurpose::FinalPublication {
                        head,
                        target: args.final_target.as_deref(),
                        pr: args.final_pr,
                    }),
            ),
            host.as_deref(),
            env,
            locking,
        )?;
        write_started(&started.started_line, started.mode, req.restack)?;
        let reach = crate::effects::fleet_mailbox(&settings);
        match &host {
            Some(host) if started.launched => {
                run::run_on(
                    &settings,
                    &reach,
                    &started.item,
                    &started.round_id,
                    &started.run_dir,
                    env,
                    locking,
                    &|dir| run::execute_on_host(dir, host, &started.item, &SystemClock),
                )?;
            }
            None if req.foreground && started.launched => {
                run::run(
                    &settings,
                    &reach,
                    &started.item,
                    &started.round_id,
                    &started.run_dir,
                    env,
                    locking,
                )?;
            }
            Some(_) | None => {}
        }
        // An attached run has ended by now; a detached one is followed for
        // one call's budget.
        let (text, exit) = files::wait(Path::new(&started.run_dir), budget, &SystemClock)?;
        return Ok(TextReply::new(text, exit));
    }
    let started = standalone(
        &settings,
        &worktree,
        &req,
        super::RunSource::Standalone,
        env,
        locking,
    )?;
    write_started(&started.line, started.proof.mode, req.restack)?;
    if req.foreground && started.executes {
        run::execute(&started.dir, &SystemClock, &super::group_leader(&settings))?;
    }
    let (text, exit) = files::wait(&started.dir, budget, &SystemClock)?;
    Ok(TextReply::new(text, exit))
}

pub(crate) struct StandaloneStart {
    pub(crate) dir: PathBuf,
    pub(crate) proof: crate::state::Proof,
    pub(crate) line: String,
    executes: bool,
}

/// Start fresh local validation over the publisher's prepared comparison.
pub(crate) fn start_publication(
    settings: &Settings,
    worktree: &Path,
    base: &str,
    head: &str,
    env: &Env,
    locking: Locking,
) -> Result<StandaloneStart> {
    let mut req = request(Some(base.into()));
    req.poll = 1;
    req.fresh = true;
    standalone(
        settings,
        worktree,
        &req,
        super::RunSource::Publication { head },
        env,
        locking,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the standalone entry owns its start lock, run directory and detached executor"
)]
fn standalone(
    settings: &Settings,
    worktree: &Path,
    req: &StartRequest,
    source: super::RunSource,
    env: &Env,
    locking: Locking,
) -> Result<StandaloneStart> {
    let publisher_leader = matches!(source, super::RunSource::Publication { .. })
        .then(|| super::group_leader(settings));
    fs::create_dir_all(worktree.join("tmp")).map_err(|e| files::unreadable("tmp", e))?;
    let memory = super::memory_bound(&settings.validate)?;
    agent_runtime::record::locked(&worktree.join("tmp/validation-start"), locking, || {
        if let Some((dir, pid)) = files::live(worktree)? {
            return Err(Error::Runtime(agent_runtime::Error::refused(
                "run-live",
                &[
                    ("run-dir", &dir.display().to_string()),
                    ("pid", &pid.to_string()),
                ],
            )));
        }
        let scratch = super::Scratch::new(env)?;
        let stages = files::stages(worktree)?;
        let resolved = super::resolve(settings, &scratch, worktree, &stages, req, source, env)?;
        let id = format!(
            "{}-{}-{}",
            env.iso().replace(['-', ':'], ""),
            std::process::id(),
            env.nonce
        );
        let run_dir = super::run_dir_of(worktree, &id);
        super::write_run_dir(
            worktree,
            &run_dir,
            &resolved,
            env.now_secs,
            locking,
            &memory,
            None,
        )
        .map_err(|e| files::unreadable("run-dir", e))?;
        if resolved.ran_nothing.is_none() && !req.foreground {
            launch_child(&run_dir, &id, &memory, None, publisher_leader.as_deref())?;
        }
        if resolved.ran_nothing.is_some() {
            fs::write(run_dir.join("runner"), "runner=none\nline=runner=none\n")
                .map_err(|e| files::unreadable("runner", e))?;
        } else if req.foreground {
            fs::write(
                run_dir.join("runner"),
                format!(
                    "runner=attached\npid={}\nstart={}\nline=runner=attached\n",
                    env.owner
                        .as_ref()
                        .ok_or_else(|| files::unread_value("owner", "cause", "absent"))?
                        .pid,
                    env.owner.as_ref().unwrap().start,
                ),
            )
            .map_err(|e| files::unreadable("runner", e))?;
        }
        Ok(StandaloneStart {
            line: super::started_line(&run_dir, &resolved.proof, &memory),
            dir: run_dir,
            proof: resolved.proof,
            executes: resolved.ran_nothing.is_none(),
        })
    })
}

/// Launch the detached executor of the run directory `run_dir` under the
/// job launcher, its record at `runner`, keyed `id`.
#[allow(
    clippy::disallowed_methods,
    reason = "the detached executor's one launch, through the shared recorded launcher"
)]
fn launch_child(
    run_dir: &Path,
    id: &str,
    memory: &super::MemoryBound,
    host_checkout: Option<&Path>,
    publisher_leader: Option<&Path>,
) -> Result<()> {
    let command =
        super::launcher_command(host_checkout).map_err(|e| files::unreadable("exe", e))?;
    let mut argv: Vec<&str> = command.iter().map(String::as_str).collect();
    let rd = run_dir.display().to_string();
    argv.extend(["validate", "entry", "--child", "--run-dir", &rd]);
    let leader = publisher_leader.map(|path| path.display().to_string());
    if let Some(leader) = &leader {
        argv.extend(["--group-leader", leader]);
    }
    let launch = agent_runtime::effects::job::launch_recorded(
        "validate",
        id,
        &run_dir.join("runner"),
        &argv,
        Some(&run_dir.join("job.err")),
        agent_runtime::effects::job::Bounds {
            memory: memory.bytes(),
            outlives_oom: false,
        },
        &SystemClock,
    );
    super::launch_refusal(rd, launch.answer())
}
