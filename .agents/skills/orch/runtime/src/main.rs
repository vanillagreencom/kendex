//! The `orch-runtime` command: the versioned boundary scripts and hosts
//! speak to the library through. Every verb prints one JSON reply on stdout;
//! a refusal also prints one keyed line on stderr and exits 1. A usage error
//! prints `orch-runtime: usage` and clap's message on stderr and exits 2,
//! clap's own convention and agent-runtime's, with no reply: there was no
//! request to answer.
use agent_runtime::record::{self, Locking};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use clap::error::ErrorKind;
use clap::{Args, Parser, Subcommand};

use agent_runtime::clock::SystemClock;
use agent_runtime::confine;
use agent_runtime::controller::run as controller_run;
use agent_runtime::controller::transition::{PreLaunch, StartController};
use agent_runtime::journal::Env;
use orch_runtime::effects;
use orch_runtime::error::{Error, Result};
use orch_runtime::ops::{self, Request};
use orch_runtime::protocol::{self, Reply};
use orch_runtime::ready;
use orch_runtime::schedule;
use orch_runtime::settings::{self, Flags, Settings};
use orch_runtime::state;
use orch_runtime::verify;
use orch_runtime::watch;

// agent-runtime's scripts/lib/key.sh also reads this declaration. Change it
// when the fleet state path command or its settings resolution is incompatible.
const READ_COMPATIBILITY: &str = "1";

#[derive(Parser)]
#[command(
    name = "orch-runtime",
    version,
    about = "One repository's workflow records, their operations and the standing scheduler"
)]
struct Cli {
    /// The state directory for `--item` and `--fleet`, over every settings
    /// source.
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    /// Keep the settings reader off the project's private env file.
    #[arg(long, global = true)]
    no_private_env: bool,
    #[command(subcommand)]
    verb: Verb,
}

#[derive(Subcommand)]
enum Verb {
    /// Print the protocol and crate version.
    Version,
    /// Whether what each duty needs is ready on this computer, one line per
    /// duty on stdout: `ready duty=D`, or `unready duty=D program=P cause=C
    /// fix=F` per program it lacks, with ` build=B` to the line's end where
    /// a runtime's wrapper built first and its setup refused B, and `unready
    /// duty=D setting=K cause=unset fix=set-K` per key its settings leave
    /// unset; exit 1 where a duty asked about is unready.
    Ready {
        /// A duty asked about (repeatable; default every duty).
        #[arg(long = "duty")]
        duties: Vec<String>,
    },
    /// One provider call on a lane host, for a program outside the runtime:
    /// `resolve` prints the host (`ORCH_LANE_HOST`, else `local`),
    /// `capabilities` the host kind's line, and every other provider verb
    /// runs the provider with its arguments, stdin, output and status
    /// unchanged once a slot of its pool is free: `create`, `wait`,
    /// `start`, `close`, `stop`, `stop-sandbox` and `validate` take the long
    /// pool (`ORCH_LANE_HOST_MAX_CALLS`, `ORCH_LANE_HOST_BUSY_WAIT_SECS`), 4
    /// calls by default, every other verb the short one
    /// (`ORCH_LANE_HOST_SHORT_MAX_CALLS`,
    /// `ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS`), 8 calls by default, each
    /// waiting 30 seconds by default, the count shared by every checkout and
    /// overseer of this home. A pool still full past its wait refuses `host-busy`, exit 1,
    /// and runs nothing; a local host refuses provider verbs `host-local`
    /// and `claude-cloud` refuses them `host-kind-verb`, exit 2.
    Host {
        /// The host to call, over `ORCH_LANE_HOST`.
        #[arg(long)]
        host: Option<String>,
        /// The verb and its arguments.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The grants of a session a controller starts beside itself for one
    /// task, from the JSON request at REQUEST: `confinement` reads
    /// `confined`, with the `grants`, `program`, `home`, `env` and the
    /// folder of its launch `inputs`, or `unconfined` with its `cause`. It
    /// writes what the grants stand on and starts nothing. An `added`
    /// folder that cannot be granted, or a closed network that cannot be
    /// made, answers `refused`, with its `key`.
    TaskLaunch { request: PathBuf },
    DevReturn {
        #[arg(long)]
        text: bool,
        #[command(subcommand)]
        op: ops::artifact::DevReturn,
    },
    Round {
        #[arg(long)]
        text: bool,
        #[command(subcommand)]
        op: ops::artifact::Round,
    },
    /// Mint a reviewer's artifact path, or check its artifact for review
    /// acceptance; `--text` prints the result object alone and exits 0
    /// accepted, 1 rejected, 2 refused.
    ReviewArtifact {
        #[arg(long)]
        text: bool,
        #[command(subcommand)]
        op: ops::review_artifact::ReviewArtifact,
    },
    /// Read or initialize one state file.
    State {
        #[command(subcommand)]
        op: StateOp,
    },
    /// Archive what a caller removes outside the state verbs, or name the
    /// archive root it files under.
    Archive {
        #[command(subcommand)]
        op: orch_runtime::archive::Verb,
    },
    /// Apply one operation request to a state file, run the live effect its
    /// intent names, and print the committed transition.
    ///
    /// A local `launch-lane` can report `checkout-registration`,
    /// `grant-git-commondir` or `grant-git-mount-alias`. A claim that still
    /// needs host setup reports `worktree-claim-needs-host-setup` in the
    /// failed outcome. A local `recover-lane-model` can refuse
    /// `checkout-registration` or `model-recovery-unprepared` with
    /// `cause=checkout-unrecorded` or `cause=checkout-unavailable`.
    Op {
        #[command(flatten)]
        target: Target,
        /// A JSON request tagged by `op`, read from this file.
        #[arg(
            long,
            required_unless_present = "request_json",
            conflicts_with = "request_json"
        )]
        request: Option<PathBuf>,
        /// The JSON request itself. A request carrying a finding's or a
        /// reviewer's own text names the file holding it.
        #[arg(long)]
        request_json: Option<String>,
        /// Exit by the live effect's outcome, the reply printed as ever:
        /// 0 confirmed, 3 failed, 75 unconfirmed with its intent left open.
        /// A transfer's or a stop's job is waited for within twice the
        /// verify bound and a minute; its runner up under a recorded
        /// identity is 0, the predecessor's retirement then the job's. The
        /// intent read last is the reply's `settled`.
        #[arg(long)]
        effect_exit: bool,
    },
    /// Read the tracker inventory and report lifecycle findings and verification boxes.
    ReconcileItems {
        #[arg(long)]
        stale_hours: Option<u64>,
        #[arg(long, value_name = "PATH")]
        inventory: Option<String>,
        /// `ITEM=OWNER/REPO#N`, repeatable: a merged pull request the item's
        /// boxes are judged from in place of its branch's own, read from
        /// GitHub. A malformed value refuses `merged-invalid`; an item the
        /// inventory holds no Verifying or container record of refuses
        /// `merged-unjudged`.
        #[arg(long, value_name = "ITEM=OWNER/REPO#N")]
        merged: Vec<String>,
    },
    /// Re-observe every open intent by its recorded identity and complete or
    /// mark each, starting no new effect.
    Reconcile {
        #[command(flatten)]
        target: Target,
    },
    /// The detached job a transfer runs in: claim the open intent, run its
    /// effect from the request written beside the record, record the outcome.
    Job {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        intent: String,
        /// The mailbox program the launcher named for the owner notice.
        #[arg(long)]
        mail_program: Option<PathBuf>,
        /// The mailbox root the launcher named.
        #[arg(long)]
        mail_root: Option<PathBuf>,
        /// The tmux server the launcher named.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    #[command(hide = true)]
    HostedLaunchJob {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        intent: String,
    },
    /// Start a command detached as a recorded job: a transient user unit
    /// where the user manager lingers, else a `setsid` group, the record
    /// `PATH.runner` written whole before the start. The job writes the
    /// runner line and the command's output to `PATH.log` and its exit code
    /// to `PATH.exit`; with `--owner`, it then sends that lane a `job-end`
    /// note and writes how the send went as the log's last line.
    /// An unconfined launch without an owner reports the exit to the watch
    /// from the main checkout when its log stands, or when `--state-dir`
    /// names the watch directory. Exit 0 started, 75 possibly started
    /// (keep the record and start nothing again), 1 `job-launch-failed`
    /// with nothing started.
    LaunchJob {
        /// The job's name, which names its unit.
        #[arg(long)]
        name: String,
        /// The run's path, which its files extend.
        #[arg(long)]
        run: PathBuf,
        /// The lane item told of the job's end.
        #[arg(long)]
        owner: Option<String>,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// The job `launch-job` starts: run the command, write its exit, then
    /// tell the owner.
    #[command(hide = true)]
    RunJob {
        #[arg(long)]
        name: String,
        #[arg(long)]
        run: PathBuf,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long, conflicts_with = "owner")]
        watch_log: Option<PathBuf>,
        #[command(flatten)]
        reach: WatchReach,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Stop the job a `launch-job` record names, by its unit or its recorded
    /// group identity: `stopped` is the runner it stopped, null where the
    /// job had already ended. Reads no settings.
    StopJob {
        #[arg(long, required_unless_present = "review_run")]
        record: Option<PathBuf>,
        /// At a process-owned review deadline, close this run after stopping
        /// the job named by PATH.runner. Keep any existing PATH.exit.
        #[arg(long, conflicts_with = "record")]
        review_run: Option<PathBuf>,
    },
    /// Judge, render or publish the owner progress report.
    Report {
        /// `due` answers `line`, the due report's event or null. For a
        /// caller that holds the answer, such as the Jarvis watch, it adds
        /// `inputs`, each path it read, and `next`, the epoch second the
        /// clock alone can next change it, or null where it names none.
        ///
        /// `render` previews the report's Numbers and provider headroom.
        /// It counts issues opened, marked done and cancelled across every
        /// Linear team in the window and names the cause of each failed read.
        ///
        /// `write` saves the supplied Markdown summary with those sections.
        /// Outside quiet hours it delivers the file with a one-sentence caption.
        ///
        /// `quiet` answers `{"quiet": bool}`: whether the owner's quiet
        /// hours cover `--at`. The Jarvis watch holds its controller
        /// notices on it, judging its own pass time rather than this
        /// process's clock.
        #[arg(value_parser = ["due", "quiet", "render", "write"])]
        action: String,
        /// The instant `quiet` judges, in seconds since the epoch.
        #[arg(long)]
        at: Option<u64>,
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long)]
        session_start: Option<u64>,
        #[arg(long)]
        repo: Vec<String>,
        #[arg(long)]
        summary_file: Option<PathBuf>,
        #[arg(long)]
        succession: bool,
        /// The credential ladder ran and this process was started again
        /// under its selection.
        #[arg(long, hide = true)]
        credential_selected: bool,
    },
    /// The standing scheduler over one fleet state.
    Watch {
        #[command(subcommand)]
        op: WatchOp,
    },
    /// One lane's state as the observation duty judges it, and the account
    /// a lane of this fleet launches on: each a read, printed; nothing is
    /// written.
    Lane {
        #[command(subcommand)]
        op: LaneOp,
    },
    /// Close a Linear container once its last child is Done or Canceled:
    /// one stdout line, `closed ID`, `deferred [ID...]` or `held ID RESET`,
    /// the diagnostics on stderr, a refusal `container-close: KEY ...` on
    /// stderr at exit 1 (2 for a malformed parent id).
    ContainerClose {
        /// A checkout of the repository: the shared main checkout it is a
        /// worktree of holds the closers' one lock.
        checkout: PathBuf,
        /// The container's item id; one that leads with `-` is a malformed
        /// id, refused as such, never a flag.
        #[arg(allow_hyphen_values = true)]
        parent: String,
    },
    /// The change classifier's render proof for a consumer refresh pull
    /// request, read from GitHub in the project checkout and judged, writing
    /// no approval: one stdout line `ci-proof: head=SHA class=render
    /// measured=true version=VERSION job=ID` at exit 0, else one stderr line
    /// `ci-proof: cause=WORD` at exit 1.
    CiProof {
        /// The pull request's number.
        #[arg(allow_hyphen_values = true)]
        pr: String,
        /// The pull request's full lowercase head SHA.
        #[arg(allow_hyphen_values = true)]
        head: String,
        /// OWNER/REPO.
        #[arg(long, allow_hyphen_values = true)]
        repo: String,
    },
    /// The turn-end check a harness hook runs: the harness payload on
    /// stdin, the harness's answer on stdout and stderr, its exit status the
    /// harness's. Reads no settings.
    TurnEnd {
        /// The directory the hook is installed in, which names the harness.
        #[arg(long)]
        hook_dir: PathBuf,
        /// The event judged: none for a turn end, or deliver, halt, start,
        /// prompt, compact, usage, row or lane. Any other word is refused by
        /// the check itself, in the harness's own shape.
        #[arg(allow_hyphen_values = true)]
        arm: Option<String>,
        /// The event a row is written under where the payload names none.
        #[arg(allow_hyphen_values = true)]
        event: Option<String>,
    },
    /// The overseer mailbox's acknowledgement a turn end hands a caller
    /// that sends the lines on itself, the Pi wake's `kendex_ack`: the
    /// reader's `inbox --ack` run under the fleet record's lock, only while
    /// that record binds the controller member the lines were handed to with
    /// no transfer open. Reads no settings. Exit 0 when the cursor moved or
    /// the acknowledgement was held, the held line on stderr; exit 1 with the
    /// cause on stderr when the lock, the record or the reader failed, and
    /// the lines stay unread.
    MailAck {
        #[arg(long)]
        fleet: PathBuf,
        /// The controller member, as JSON.
        #[arg(long, allow_hyphen_values = true)]
        controller: String,
        #[arg(long)]
        reader: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        item: String,
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        count: u64,
    },
    /// Review admission reads the session and transcript bound at the lane's
    /// pane. Outside a lane, it reads a JSON object on stdin with `harness`,
    /// `session_id` and `transcript_path`. In a lane, run it from the lane's
    /// own shell before an attached panel or a process-owned reviewer starts.
    /// It judges the inputs as a turn end does. One JSON line `verdict`
    /// (`room`, `due` or, for a Codex attached launch the reserve alone refuses,
    /// `alternate-review`), `decision`, `source` at exit 0; a keyed refusal
    /// on stderr at exit 2.
    #[command(group = clap::ArgGroup::new("launch").required(true))]
    Admission {
        #[arg(long)]
        item: String,
        /// An attached launch, judged with the attached-agent reserve.
        #[arg(long, group = "launch")]
        attached_launch: bool,
        /// A process launch, judged on the plain mark.
        #[arg(long, group = "launch")]
        checkpoint: bool,
    },
    /// The model, effort and name of the caller's bound lane or controller
    /// session. Prints the three lines of `agent-runtime session model` and
    /// uses the launch's recorded effort when the session names none.
    /// An unbound caller gets `session-unnamed` at exit 2.
    Session,
    /// The merge cycles the fleet record holds, printed as text lines: the
    /// per-class totals, or a running lane's stage rows. No fleet record
    /// prints nothing.
    Cycle {
        #[command(subcommand)]
        op: CycleOp,
    },
    /// Judge the recorded controller's own marks: the context reading handed
    /// in, its account at the headroom trigger, the rate to its wall, and its
    /// process's memory against its cgroup cap where a mark is set. The reply
    /// names one mark reached, one figure unmeasured, or every mark read and
    /// none reached; nothing is launched or written.
    Marks {
        #[command(flatten)]
        target: Target,
        /// `TOKENS:WINDOW`, or `TOKENS:WINDOW:COMPACTION_LIMIT` for Codex.
        /// Leave unknown bounds empty. Required with --item. On a controller
        /// target, omit this to skip the context mark.
        #[arg(long)]
        context: Option<String>,
        /// The controller's harness where its record names none.
        #[arg(long)]
        harness: Option<String>,
        /// The controller's account directory where its record names none.
        #[arg(long)]
        account: Option<String>,
        /// With `--item`, the tokens an attached launch keeps for the
        /// returns still to come: the reply carries that reserve's answer
        /// beside the plain one. Without `--item` it refuses
        /// `reserve-unpaired`.
        #[arg(long, value_parser = parse_reserve)]
        agent_reserve: Option<u64>,
    },
    /// The controller an overseer launch opens: the overseer walk's choice
    /// for the fleet's first controller, or for the successor of the
    /// recorded one, as the pending a `start-controller` or
    /// `request-transfer` request carries, with the walk's own reply and,
    /// for a succession, the record's compare-and-swap set. Nothing is
    /// launched or written.
    Successor {
        #[command(flatten)]
        target: Target,
        /// The pane of the recorded controller this launch replaces; left
        /// out, the fleet's first controller is chosen.
        #[arg(long)]
        predecessor: Option<String>,
        /// The directory a first controller starts in, and a successor
        /// whose predecessor's record names none.
        #[arg(long)]
        cwd: PathBuf,
        /// The handoff the controller's brief names; left out, the
        /// predecessor record's own, else the default.
        #[arg(long)]
        handoff: Option<String>,
        /// The mark that sent the succession (`context`, `headroom`, `rate`
        /// or `memory`), which decides whether the predecessor's own account
        /// is left or kept.
        #[arg(long, requires = "predecessor", value_parser = |word: &str| {
            agent_runtime::controller::views::MarkKind::parse(word)
                .ok_or_else(|| format!("{word}: not context, headroom, rate or memory"))
        })]
        mark: Option<agent_runtime::controller::views::MarkKind>,
        /// The model recovery's successor: the predecessor's own launch on
        /// the model it was launched with, and the recovery's binding; no
        /// walk.
        #[arg(long, requires = "predecessor", conflicts_with = "mark")]
        recover: bool,
    },
    /// An item's private mark, which keeps its commits off every remote.
    Private {
        action: ops::private::Action,
        #[arg(long)]
        item: String,
    },
    /// Recheck the original Claude account of a saved headroom reset wait.
    HeadroomReset {
        #[command(flatten)]
        target: Target,
        /// The complete reply from the successor command that admitted the wait.
        #[arg(long)]
        choice: PathBuf,
    },
    /// The overseer handoff: with `--body`, the snapshot written over the
    /// handoff, its `Start here` header naming the fleet record's
    /// generation and its State line every open lane ask the running lanes'
    /// mailboxes hold; with `--asks`, those asks read and printed, nothing
    /// written.
    Handoff {
        #[command(flatten)]
        target: Target,
        /// The prepared body below the header, a separate nonempty regular
        /// file.
        #[arg(long, required_unless_present = "asks")]
        body: Option<PathBuf>,
        /// The handoff the snapshot replaces.
        #[arg(long, default_value = ops::successor::HANDOFF)]
        handoff: PathBuf,
        /// Keep the installed snapshot's content ahead of the body.
        #[arg(long, requires = "body")]
        keep_prior: bool,
        /// Print the open lane asks alone.
        #[arg(long, conflicts_with = "body")]
        asks: bool,
    },
    /// Register the controller a person opened by hand, run from its own
    /// tmux pane (`$TMUX_PANE`): its launch identity from the SessionStart
    /// row its harness wrote, else read off the pane, and what the running
    /// harness process was started with (the account its environment names,
    /// the model, effort and permission words on its command line), so its
    /// next hand-over launches the same session; then the one
    /// `adopt-controller` transition, with the notices the session's
    /// coverage needs. An absent fleet state is made first.
    Register {
        #[command(flatten)]
        target: Target,
        /// The account the session spends, where its rows and environment
        /// do not say.
        #[arg(long)]
        account: Option<String>,
    },
    /// Resume the recorded controller's own native session once its terminal
    /// ended, as after a restart: the start's transition, then the checkout
    /// brought to the landed base by `sync-base` once the start's effect
    /// judges its predecessor gone, then the record's own launch with
    /// `resume` set to its `session_id`. A tmux controller resumes on its
    /// `server_socket`, restarting a missing server. A Herdr controller
    /// resumes on the recorded core. The companion watch gets the
    /// flags the last claimed runner recorded beside the fleet state. A
    /// base sync that refuses leaves the checkout where it stood, and the
    /// start still runs. A predecessor the start reads running or cannot
    /// prove gone keeps its checkout as it stands, and the start refuses
    /// it; a reconciled start moves nothing either. One stdout line, the
    /// effect's outcome:
    /// `controller-resumed intent=ID generation=N pane=%P session=ID
    /// socket=PATH` at exit 0, `controller-resume-failed intent=ID
    /// note=NOTE cause=CAUSE` at 3, `controller-resume-unconfirmed
    /// intent=ID` at 75 with the intent left for its reconcile. Where the
    /// start was refused, `note` is the refusal's key and `cause` its own
    /// cause; otherwise `note` names the failure and `cause` its cause, `-`
    /// where it carries none. Where the checkout did not follow, a resumed
    /// controller's line leads `sync-base-REASON` in place of
    /// `controller-resumed`, at exit 4, and a failed or unconfirmed one
    /// carries `base=sync-base-REASON` after its `intent`. REASON is the
    /// word `sync-base`'s own `sync-base: REASON` line leads with, `exit-N`
    /// where it printed none, `unstarted` where it could not start,
    /// `timeout` past the read bound, and `not-run` for a start that never
    /// reached the sync: it ended before judging its predecessor gone, or
    /// it reconciled an earlier open start. A
    /// refusal, with nothing started or synced, at exit 1:
    /// `server-socket-unrecorded field=server_socket`, `session-unrecorded
    /// field=session_id`, `harness-unnamed`, `session-missing`,
    /// `watch-flags-unrecorded`, `watch-repo-unresolved`, and the start
    /// transition's own, such as `intent-open`.
    ResumeController {
        #[command(flatten)]
        target: Target,
    },
    /// Judge path additions or release named paths under the launch lock.
    /// Release applies to a running lane or a stopped or parked lane whose
    /// execution has yielded.
    Admit {
        #[command(flatten)]
        target: Target,
        /// A JSON `admit-paths` request. For widening, send the item and
        /// paths to add or their sources, such as the brief and checkout
        /// range. For narrowing, send the item and `remove_paths`. A named
        /// file under an admitted directory is released from that directory.
        /// To hand an item the lane carries back to the launch queue, send
        /// the item and `unjoin` naming the carried item.
        #[arg(long)]
        request: PathBuf,
    },
    /// The cycle a work item runs at, through change-scope's launch arm:
    /// one stdout line `tier=CLASS brief=VERB cause=CAUSE[ DETAIL]
    /// estimate=N|- delta=N|- paths=N` at exit 0, none under `--filing`,
    /// else one keyed stderr line at exit 1 for a body to refile or 2 for an
    /// environment failure.
    Tier(ops::tier::Args),
    /// A worktree's publication order and pull request, read with the
    /// worktree's settings.
    Pr {
        #[command(subcommand)]
        op: PrOp,
    },
    /// Wait while Copilot's work on a pull request's current head is in
    /// flight, bounded by `ORCH_COPILOT_HOLD_SECS` from the wait's start:
    /// `none`, `settled` or `expired`, a read that requests and writes
    /// nothing.
    CopilotWait {
        /// `owner/name`.
        #[arg(long)]
        repo: String,
        #[arg(long)]
        pr: u64,
    },
    /// Wait for a pull request's merge-queue outcome: its state and queue
    /// entry polled under a budget, what earlier polls saw recorded on the
    /// item before each next poll, an unresolved review thread while queued
    /// or armed disarmed and dequeued, a failed required check read through
    /// `verify-pr`. The reply is the result object the merge workflow routes.
    QueueWatch {
        /// The item whose record keeps the memory.
        #[arg(long)]
        item: String,
        /// `owner/name`.
        #[arg(long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        /// Seconds between polls.
        #[arg(long, default_value_t = 180)]
        poll: u64,
        /// The budget in seconds, an upper bound.
        #[arg(long, default_value_t = 2400)]
        max_wait: u64,
        /// Read no check rollup for an armed, unenqueued pull request.
        #[arg(long)]
        no_check_probe: bool,
        /// Read no review threads and pull no arm.
        #[arg(long)]
        no_guard: bool,
    },
    /// Send a directive to a cloud session lane of the fleet: the send
    /// recorded owed on the lane first, made once through `lane-mail`, and its
    /// receipt stamped after.
    Send {
        /// The lane's item.
        #[arg(long)]
        item: String,
        /// The file holding the directive's text.
        #[arg(long)]
        file: PathBuf,
    },
    /// A validation run, started for a round and run as its detached job.
    Validate {
        #[command(subcommand)]
        op: ValidateOp,
    },
    /// Read an item's proof rows for a need: complete with the rows that prove
    /// the tree, pending on a ci row, or missing naming the tree and the
    /// narrowest declared mode it lacks. The read records nothing.
    ReadProof {
        #[arg(long)]
        item: String,
        /// The tree the need asks about: the worktree's snapshot tree.
        #[arg(long)]
        tree: String,
        /// The head the tree is committed at; a restack's recorded skip is
        /// read by it.
        #[arg(long)]
        head: Option<String>,
        /// The base the need judges from; a row over exactly it covers the
        /// need.
        #[arg(long)]
        base: Option<String>,
        /// The round whose own rows a recovery reads, or the open round
        /// whose begun exception a `--need round` read cites.
        #[arg(long, required_if_eq("need", "recovery"))]
        round: Option<String>,
        /// round, submit, restack or recovery.
        #[arg(long, value_parser = parse_need)]
        need: orch_runtime::ops::proof::Need,
        /// The exception {by, id, excused} the round began with. For an
        /// open round, use `--need round --round ID` to read its selected
        /// ended failure at the current committed tree. Publication
        /// requires the round to close `pass-excused`.
        #[arg(long)]
        exception_file: Option<std::path::PathBuf>,
    },
}

/// The need word a `--need` carries.
/// `ORCH_HANDOFF_AGENT_RESERVE_TOKENS`'s spelling: a whole count with no
/// leading zero. A count past `u64` reserves past every mark, so it is held
/// at `u64::MAX`.
fn parse_reserve(word: &str) -> std::result::Result<u64, String> {
    let canonical = !word.is_empty()
        && word.bytes().all(|b| b.is_ascii_digit())
        && (word == "0" || !word.starts_with('0'));
    if !canonical {
        return Err(format!("{word}: not a whole token count"));
    }
    Ok(word.parse::<u64>().unwrap_or(u64::MAX))
}

fn parse_need(word: &str) -> std::result::Result<orch_runtime::ops::proof::Need, String> {
    use orch_runtime::ops::proof::Need;
    match word {
        "round" => Ok(Need::Round),
        "submit" => Ok(Need::Submit),
        "restack" => Ok(Need::Restack),
        "recovery" => Ok(Need::Recovery),
        other => Err(format!("{other}: not round, submit, restack or recovery")),
    }
}

/// The validation run's verbs.
#[derive(Subcommand)]
enum ValidateOp {
    // A doc comment here would replace the arguments' long help, the
    // entry's contract, with its one line.
    #[command(about = "Run or inspect validation through the catalog command entry.")]
    Entry(Box<orch_runtime::validate::entry::Args>),
    /// Read the project validation mode without starting a command.
    Mode {
        #[arg(long)]
        worktree: PathBuf,
        #[arg(long)]
        base: Option<String>,
    },
    /// Read which optional stages the main checkout's committed policy
    /// runs, without probing any tool.
    Policy {
        #[arg(long)]
        base_checkout: PathBuf,
        #[arg(long, value_parser = parse_stage)]
        stage: Option<orch_runtime::policy::Stage>,
    },
    /// Resolve the mode from the project's declaration, classify the
    /// worktree, judge reuse over the item's proof rows, record the proof
    /// and the job on the round's admitted run, write the run directory
    /// the executor reads, and launch the run's job detached.
    Start {
        /// The item and round, or the admitted run directory the start
        /// forwards.
        #[arg(long, requires = "round", conflicts_with = "run_dir")]
        item: Option<String>,
        #[arg(long, requires = "item")]
        round: Option<String>,
        #[arg(long, required_unless_present = "item")]
        run_dir: Option<String>,
        /// The base commit of a fix round; none for an implement round.
        #[arg(long)]
        base: Option<String>,
        /// A mode other than the narrowest the declaration admits.
        #[arg(long, value_parser = parse_mode)]
        mode: Option<orch_runtime::state::ValidateMode>,
        /// Why a wider mode than the narrowest is run; recorded with it.
        #[arg(long, requires = "mode")]
        cause: Option<String>,
        /// The caller's word: dev, submit or restack.
        #[arg(long, default_value = "dev")]
        caller: String,
        /// The poll interval the run records.
        #[arg(long, default_value_t = orch_runtime::validate::POLL_DEFAULT, value_parser = clap::value_parser!(u64).range(1..))]
        poll: u64,
        /// Run the command whatever earlier row would answer it.
        #[arg(long)]
        fresh: bool,
        #[arg(long)]
        foreground: bool,
        #[arg(long)]
        reproduce: bool,
        #[arg(long)]
        restack: bool,
    },
    /// The run's job: run the kept executor as the bounded child, close
    /// the stage once with the lane's end notice owed, send it through the
    /// mailbox its start named and mark it.
    Run {
        #[arg(long)]
        item: String,
        #[arg(long)]
        round: String,
        #[arg(long)]
        run_dir: String,
        #[command(flatten)]
        reach: WatchReach,
    },
    /// Stop a started run: the stop recorded on its open stage, the job ended
    /// by its recorded identity through the launcher, the stage closed
    /// `stopped` with the lane's end notice.
    Stop {
        /// The item; without it the run directory names it, as the stop
        /// forwards.
        #[arg(long)]
        item: Option<String>,
        #[arg(long)]
        run_dir: String,
    },
}

fn parse_stage(word: &str) -> std::result::Result<orch_runtime::policy::Stage, String> {
    orch_runtime::policy::Stage::parse(word).ok_or_else(|| format!("{word}: not an optional stage"))
}

/// The mode word a `--mode` carries.
fn parse_mode(word: &str) -> std::result::Result<orch_runtime::state::ValidateMode, String> {
    use orch_runtime::state::ValidateMode;
    match word {
        "full" => Ok(ValidateMode::Full),
        "range" => Ok(ValidateMode::Range),
        "ci" => Ok(ValidateMode::Ci),
        other => Err(format!("{other}: not full, range or ci")),
    }
}

#[derive(Subcommand)]
enum LaneOp {
    /// What the item's in-flight lane is doing: the provider's status verb
    /// where its host declares one, else its recorded pane, foreground and
    /// screen (a Pi lane's rows), judged by the watch's classifier.
    Status {
        /// The lane's item key.
        #[arg(long)]
        item: String,
    },
    /// Press one key into a harness dialog the item's in-flight lane shows,
    /// on its recorded window here or a hosted lane's ssh window, through
    /// agent-runtime's `deliver --key`.
    Key {
        /// The lane's item key.
        #[arg(long)]
        item: String,
        /// Enter, Up, Down, C-c or a digit.
        #[arg(long)]
        key: String,
    },
    /// The listing a lane of this fleet launches under: the fleet's
    /// provider's rows beside this machine's, each row with its status
    /// word, and the roster lines the heartbeat prints.
    Roster,
    /// The workers' Linear token a static SSH lane's clone takes, read from
    /// a controller checkout as a confined local launch reads it: the
    /// private file its settings select, the caller's `KENDEX_ENV_FILE`
    /// first, an `op://` reference read through the `op` on the caller's
    /// `PATH`. The reply is `{"token": ...}`; a refusal is
    /// `linear-worker-credential-missing`, `-unreadable` or `-invalid`, or
    /// the settings refusal that kept the file unread. lane-host-ssh
    /// `create` is its caller.
    WorkerToken {
        /// The controller checkout.
        #[arg(long)]
        project: PathBuf,
    },
    /// Which account a lane of this fleet launches on: the listing under
    /// the fleet's provider judged with the fleet's seats, its live charges
    /// and the host's repository rule.
    Pick {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        harness: String,
        /// The selector the harness runs.
        #[arg(long)]
        native_model: Option<String>,
        /// Judge one named account instead of choosing.
        #[arg(long)]
        lane: Option<String>,
        /// Judge the named account on the projection.
        #[arg(long, requires = "lane")]
        projected: bool,
        /// A config dir the pick omits before judging.
        #[arg(long = "exclude-lane")]
        exclude: Vec<String>,
        /// The item of the lane a relaunch replaces: its charge is left
        /// out, so a replacement adds no lane, and an account whose usage
        /// read is refused (`rate_limited`) and whose kept figure would
        /// leave room is `unmeasured`.
        #[arg(long)]
        replaces: Option<String>,
        /// The bound in percent used; `AGENT_RUNTIME_ACCOUNT_MAX_PCT` where unset.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100), conflicts_with = "min_headroom_pct")]
        max_pct: Option<u32>,
        /// The headroom the caller's own judgement triggers at: the same
        /// bound as `--max-pct 100-T`.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100))]
        min_headroom_pct: Option<u32>,
        /// Hold the account's own binding bucket to the bound beside the
        /// model's window.
        #[arg(long)]
        binding_floor: bool,
    },
    /// The lane preference walk: `ORCH_LANE_PREFERENCE`'s entries in
    /// order, each entry's host read through its capability line and each
    /// judged by `pick`'s rule; the reply names the entry taken and every
    /// entry skipped with the judge's word.
    Walk {
        #[command(flatten)]
        target: Target,
        /// A named lane (a directory or a listed alias) every entry is
        /// judged on.
        #[arg(long)]
        lane: Option<String>,
        /// A config dir every pick omits before judging.
        #[arg(long = "exclude-lane")]
        exclude: Vec<String>,
        /// The item of the lane this launch replaces: its charge is left
        /// out, no cloud session is taken, and an account whose usage read
        /// is refused (`rate_limited`) and whose kept figure would leave
        /// room is `unmeasured`.
        #[arg(long)]
        replaces: Option<String>,
        /// The bound in percent used; `AGENT_RUNTIME_ACCOUNT_MAX_PCT` where unset.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100), conflicts_with = "min_headroom_pct")]
        max_pct: Option<u32>,
        /// The headroom the caller's own judgement triggers at.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100))]
        min_headroom_pct: Option<u32>,
        /// The harness of the session the walk is asked for, whose
        /// permission posture an entry of another harness must take.
        #[arg(long)]
        source_harness: Option<String>,
        /// That session's launch words; left out, the harness's row alone
        /// answers.
        #[arg(long, requires = "source_harness", allow_hyphen_values = true)]
        source_flags: Option<String>,
        /// The predecessor's harness: its own entry walks last.
        #[arg(long)]
        caller_harness: Option<String>,
        #[arg(long, requires = "caller_harness")]
        caller_lane: Option<String>,
        /// The model the successor runs; a numeric entry's model too.
        #[arg(long, requires = "caller_harness")]
        caller_model: Option<String>,
        #[arg(long, requires = "caller_harness")]
        caller_effort: Option<String>,
        /// The model the caller's account is judged on.
        #[arg(long, requires = "caller_harness")]
        caller_pick_model: Option<String>,
        /// Keep the caller's own lane without a pick.
        #[arg(long, requires = "caller_harness")]
        caller_keep: bool,
    },
    /// Relaunch a local lane from its record once its session ended, as
    /// after a restart: the record's own account judged by the launch's own
    /// judge with the lane's charge left out, and both the close and the
    /// `launch-lane` request a recovery relaunch composes from the record,
    /// on the start brief, closed by the interrupted sentence where no
    /// handoff stands, admitted before the close, with the tmux server and
    /// session the launch opens on resolved there too; then both applied in
    /// order on the lane's resolved server. A restart on the controller's
    /// recorded socket can start the server and make the fleet session.
    /// Exit 0 prints `resumed item=ITEM
    /// route=resume|fresh account=DIR|-`. A close that failed is
    /// `close-failed` on stderr at exit 3, one still open `close-unconfirmed`
    /// at 75, with nothing launched; a launch that failed or was refused
    /// after the close is `launch-failed ... close=ID` at 3, one still open
    /// `launch-unconfirmed ... close=ID` at 75. A lane whose relaunch close
    /// confirmed and whose launch failed reads stopped with
    /// `restart_closed`; its next relaunch sends the launch alone, its lines
    /// naming that close as `close=ID`. Every refusal at exit 1
    /// closes nothing: `server-socket-unrecorded`, `lane-missing`,
    /// `lane-hosted`, `lane-live` where the lane's session still runs,
    /// `handoff-unreadable` where a handoff place cannot be read,
    /// `harness-unreadable`, `harness-unrecorded`, `checkout-unrecorded`,
    /// `checkout-registration`, `relaunch-unprepared cause=CAUSE`,
    /// the launch's account refusals (`account-walled`,
    /// `account-reserved`, `account-retired`, `account-unmeasured`,
    /// `account-excluded`, `account-unjudged`), its admission refusals and, where its close is
    /// still to send, its tmux server and session refusals (the lane
    /// directive's § Tmux session).
    Relaunch {
        #[command(flatten)]
        target: Target,
        /// The lane's item key.
        #[arg(value_name = "ITEM")]
        lane: String,
    },
    /// The live charges per account of a fleet's lanes and of the workers
    /// `agent-runtime process lead --account` recorded, the count
    /// agent-runtime's account reading asks for: `{"fleet", "charges",
    /// "started"}`, each account by its canonical config dir.
    Charges {
        #[arg(long, conflicts_with = "file", required_unless_present = "file")]
        fleet: bool,
        #[arg(long)]
        file: Option<PathBuf>,
        /// The item of a lane a relaunch replaces, left out of the count.
        #[arg(long)]
        replaces: Option<String>,
    },
}

#[derive(Subcommand)]
enum PrOp {
    /// One stdout line `pr-order=review-first|open-first|push-first`. A
    /// visibility that cannot be read answers review-first, its cause on
    /// stderr; an `ORCH_DELIVERY` or `ORCH_PR_ORDER` the settings cannot
    /// read, or an order outside the three words, refuses.
    Order {
        #[arg(default_value = ".")]
        worktree: PathBuf,
    },
    /// The worktree's pull request, or pull request NUMBER, as `gh pr view
    /// --json FIELDS` prints it, at exit 0; no pull request for the branch
    /// prints `{"status":"no_pr","number":null}` at exit 0; a failed read
    /// prints `pr-view: cause=…` on stderr and nothing on stdout, exit 1.
    View {
        #[arg(default_value = ".")]
        worktree: PathBuf,
        number: Option<u64>,
        #[arg(long, value_name = "FIELDS")]
        json: String,
    },
}

#[derive(Subcommand)]
enum CycleOp {
    /// One `rollup class=` row per class with a record, in the target
    /// table's order then `unclassified`, and each recorded stage's
    /// `stage item=` row; nothing is written.
    ///
    /// `full_mode_runs` is the number of recorded validation runs in `full`
    /// mode (the `DEV_VALIDATE_CMD` run, which need not be the whole suite):
    /// each run a round's receipt cited at its check, whatever the verdict,
    /// and each restack run its push recorded, one per run; a started run no
    /// receipt and no push recorded is not counted.
    Report,
    /// The `rollup class=` rows, each appended to the fleet log as a
    /// `cycle` row under its class.
    ///
    /// `full_mode_runs` is the number of recorded validation runs in `full`
    /// mode (the `DEV_VALIDATE_CMD` run, which need not be the whole suite):
    /// each run a round's receipt cited at its check, whatever the verdict,
    /// and each restack run its push recorded, one per run; a started run no
    /// receipt and no push recorded is not counted.
    Rollup,
    /// A running lane's `stage item=` rows, by start, read without a cycle.
    Stages {
        /// The lane's item key.
        item: String,
    },
}

#[derive(Subcommand)]
enum WatchOp {
    /// Claim the fleet state and run the duties until `watch stop`.
    #[command(
        after_help = "EVENT triage <id> is emitted for each item in the team's Triage state without a held row."
    )]
    Run {
        #[command(flatten)]
        target: Target,
        /// Seconds between two runs of a long-pass duty.
        #[arg(long, default_value_t = 240, value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
        /// Long passes per heartbeat.
        #[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u32).range(1..))]
        max_loops: u32,
        /// The stamp the heartbeat's `since=` carries.
        #[arg(long)]
        since: Option<String>,
        /// A repository (`owner/repo`) the GitHub inventories read beside the
        /// lanes' own and the connected ones.
        #[arg(long = "repo")]
        repos: Vec<String>,
        /// The credential ladder ran and this process was started again
        /// under its selection.
        #[arg(long, hide = true)]
        credential_selected: bool,
        /// A fleet's first start: the log an earlier fleet left is emptied
        /// once the claim is taken.
        #[arg(long, hide = true)]
        fresh: bool,
        #[command(flatten)]
        reach: WatchReach,
    },
    /// Start `watch run` detached beside the fleet state with these flags,
    /// reaching the mailbox and tmux server this command reaches, named on
    /// its command line; `launch-job`'s answer and exits. With
    /// `--foreground`, become that `watch run` in place, with the flags the
    /// last claimed runner recorded beside the fleet state, so its exit
    /// status is this command's: the form fleet's service manager runs, and
    /// restarts when it ends. Refuses `watch-flags-unrecorded` where no
    /// runner has recorded any.
    Start {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        interval: Option<u64>,
        #[arg(long)]
        max_loops: Option<u32>,
        #[arg(long)]
        since: Option<String>,
        #[arg(long = "repo")]
        repos: Vec<String>,
        #[arg(long, conflicts_with_all = ["interval", "max_loops", "since", "repos"])]
        foreground: bool,
    },
    /// The claim and whether its identity runs, the due times the records
    /// imply, and the last event line's number.
    Status {
        #[command(flatten)]
        target: Target,
    },
    /// Read whether every live watch of an overseer mailbox keeps closed asks
    /// and their presentation bindings.
    Retention {
        #[arg(long)]
        mail_root: PathBuf,
    },
    /// Ask the claimed runner to stop and wait for its claim's release; a
    /// claim whose runner is gone is removed.
    Stop {
        #[command(flatten)]
        target: Target,
    },
    /// The event log's numbered lines from `--since` on.
    Log {
        #[command(flatten)]
        target: Target,
        #[arg(long, default_value_t = 1)]
        since: u64,
    },
    /// Read Jarvis's last session row and the reset it names.
    Wall {
        #[arg(long)]
        file: PathBuf,
        /// `codex` or `copilot`: `--file` is that harness's own session
        /// record, a Codex rollout or a file in a Copilot session's
        /// directory, whose last turn, where it ended on a failure, is
        /// judged as its row. Those harnesses write no failure row of their
        /// own.
        #[arg(long)]
        harness: Option<String>,
    },
    /// Check one tmux controller and its mailbox outside a fleet watch.
    /// An idle controller gets one wake per unread state. Pass again to
    /// confirm a pending turn or tell the owner if no turn follows.
    Wake {
        #[arg(long)]
        controller_record: PathBuf,
        /// The recorded pane key, "SERVER_PID %PANE_ID".
        #[arg(long)]
        pane: String,
        #[arg(long)]
        session_id: String,
        #[command(flatten)]
        reach: WatchReach,
    },
}

/// The mailbox a detached process reaches (a watch, a validation run) and
/// the tmux server a watch reaches, each named by its start: it inherits
/// its directory and environment from whatever started it, which may stand
/// in another checkout.
#[derive(Args)]
struct WatchReach {
    /// The mailbox program its notices, alerts and mail reads run.
    #[arg(long)]
    mail_program: Option<PathBuf>,
    /// The mailbox root they are delivered and read under, the directory a
    /// write runs in.
    #[arg(long)]
    mail_root: Option<PathBuf>,
    /// The tmux server it asks where a record names none.
    #[arg(long)]
    socket: Option<PathBuf>,
}

impl WatchReach {
    /// The mailbox the start named, refused before anything is read or
    /// run: `mailbox-unnamed` naming the missing flag; the server where the
    /// start named one.
    fn mailbox(&self) -> Result<agent_runtime::effects::Reach> {
        let missing = |field: &str| {
            Error::Runtime(agent_runtime::Error::refused(
                "mailbox-unnamed",
                &[("field", field)],
            ))
        };
        let mail_program = self
            .mail_program
            .clone()
            .ok_or_else(|| missing("mail_program"))?;
        let mail_root = self.mail_root.clone().ok_or_else(|| missing("mail_root"))?;
        Ok(agent_runtime::effects::Reach {
            mail_program,
            mail_root,
            notice_to: agent_runtime::effects::NoticeAudience::Owner,
            socket: self.socket.clone(),
        })
    }
}

/// Which state file a verb acts on: a path, or an item or fleet under the
/// resolved state directory.
#[derive(Args)]
#[group(required = true, multiple = false)]
struct Target {
    #[arg(long)]
    file: Option<PathBuf>,
    #[arg(long)]
    item: Option<String>,
    #[arg(long)]
    fleet: bool,
}

#[derive(Subcommand)]
enum StateOp {
    /// Return the fleet's approved checklist for this mirror, or null.
    ApprovedTriage {
        #[arg(long)]
        item: String,
    },
    /// A read-only snapshot with the file's version and revision.
    Inspect {
        #[command(flatten)]
        target: Target,
        /// The start-controller proof for this tmux pane.
        #[arg(long, requires_all = ["fleet", "server", "socket"])]
        start_controller_pane: Option<String>,
        #[arg(long, requires = "start_controller_pane")]
        server: Option<u64>,
        #[arg(long, requires = "start_controller_pane")]
        socket: Option<String>,
    },
    /// Close out an item. In a worker, record the launch's attempt identity
    /// along with the verified pull request supplied by --merged.
    /// A confined lane stamps its live state or writes its verified receipt.
    /// Elsewhere, archive and remove the item's state while keeping its
    /// mailbox, record lock and close-out receipt. With no fleet state,
    /// the directory's retention runs here.
    Remove {
        #[arg(long)]
        item: String,
        #[arg(long)]
        archive: Vec<PathBuf>,
        /// The verified merge, as OWNER/REPO#NUMBER.
        #[arg(long)]
        merged: Option<String>,
    },
    /// Select the single merged pull request on a close-out handoff's branch.
    CloseOutDelivery {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        branch: String,
        /// All PR numbers from the handoff's merged list.
        #[arg(required = true)]
        pulls: Vec<u64>,
    },
    /// Create a state file with the init object, refusing a standing file.
    Init {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        worktree: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        /// A JSON array; `[]` when unset.
        #[arg(long)]
        qa_labels: Option<String>,
        /// A JSON array; `[]` when unset.
        #[arg(long)]
        sub_issues: Option<String>,
    },
    /// The value at a JSON pointer; the whole record with none.
    Get {
        #[command(flatten)]
        target: Target,
        pointer: Option<String>,
        /// A bounded view of the fleet for overseer takeover.
        #[arg(long, value_enum, requires = "fleet", conflicts_with_all = ["pointer", "standing_id"])]
        view: Option<ops::store::FleetView>,
        /// The standing instruction with this source id.
        #[arg(long, requires = "fleet", conflicts_with = "pointer")]
        standing_id: Option<String>,
    },
    /// Whether the record stands, with its key and path.
    Exists {
        #[command(flatten)]
        target: Target,
    },
    /// The record's path.
    Path {
        #[command(flatten)]
        target: Target,
    },
    /// Set the value at each JSON pointer, every pair in one write. A `{`
    /// or `[` prefix, `null`, `true`, `false` and an all-digit word are
    /// JSON; anything else is the string itself, so a quoted word keeps its
    /// quotes.
    Set {
        #[command(flatten)]
        target: Target,
        /// POINTER VALUE, repeated.
        #[arg(required = true, num_args = 2.., value_names = ["POINTER", "VALUE"])]
        pairs: Vec<String>,
    },
    /// Set the value at a JSON pointer to the one JSON value a file holds.
    SetFile {
        #[command(flatten)]
        target: Target,
        pointer: String,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Append a value, judged as `set` judges it, to the array at each
    /// JSON pointer, created when absent, every pair in one write.
    Append {
        #[command(flatten)]
        target: Target,
        /// POINTER VALUE, repeated.
        #[arg(required = true, num_args = 2.., value_names = ["POINTER", "VALUE"])]
        pairs: Vec<String>,
    },
    /// Append the one JSON value a file holds to the array at a JSON
    /// pointer in place of every element whose `--key` field equals the
    /// value's; a value without that field refuses `upsert-key`.
    Upsert {
        #[command(flatten)]
        target: Target,
        pointer: String,
        #[arg(long)]
        key: String,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Move a finding into the array at `--into`, dropping every entry
    /// with its location and description from each `--drop` array first.
    /// The entry is the file's one value, or with `--element` the
    /// description and location of the element at that pointer in it, each
    /// `--field NAME=VALUE` beside them and an empty value left out.
    Bucket {
        #[arg(long)]
        item: String,
        #[arg(long)]
        into: String,
        #[arg(long)]
        drop: Vec<String>,
        #[arg(long)]
        element: Option<String>,
        #[arg(long = "field", value_name = "NAME=VALUE")]
        fields: Vec<String>,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Close every member of the map at a JSON pointer: its `status`
    /// `closed`.
    CloseAll {
        #[command(flatten)]
        target: Target,
        pointer: String,
    },
    /// A model switch's checks, as the turn-end hook records them.
    ModelCheck {
        #[command(subcommand)]
        op: ModelCheckOp,
    },
    /// Fill the controller record's server start, and its harness, home and
    /// native session where it names none, for the session it names;
    /// another session refuses `overseer-native-unbound`.
    Heal {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        server: String,
        #[arg(long)]
        pane: String,
        #[arg(long)]
        start: String,
        #[arg(long, default_value = "")]
        harness: String,
        #[arg(long, default_value = "")]
        home: String,
        #[arg(long, default_value = "")]
        session: String,
    },
    /// Append the one JSON value a file holds to the array at a JSON
    /// pointer, created when absent; under `--unique`, nothing where the
    /// array already holds that value.
    AppendFile {
        #[command(flatten)]
        target: Target,
        pointer: String,
        #[arg(value_name = "FILE")]
        source: PathBuf,
        #[arg(long)]
        unique: bool,
    },
    /// Merge the one JSON object a file holds into the fleet record's lane
    /// `--lane`: each field it names replaces the lane's, and its
    /// `obligation` binds only where the lane names none.
    Merge {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        lane: String,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Add one to the number at a JSON pointer; an absent field counts
    /// from 0.
    Increment {
        #[command(flatten)]
        target: Target,
        pointer: String,
    },
    /// Set the field at a JSON pointer to the current epoch seconds.
    SetNow {
        #[command(flatten)]
        target: Target,
        pointer: String,
    },
    /// Set the field at a JSON pointer to the commit a checkout's HEAD
    /// names.
    SetGitHead {
        #[command(flatten)]
        target: Target,
        pointer: String,
        /// The checkout; the working directory when unset.
        #[arg(long)]
        worktree: Option<PathBuf>,
    },
    /// A round cap: the resolved limit, or `below` or `at-cap` over the
    /// item's own count or a given one.
    Cap {
        /// REVIEW_MAX_CYCLES, REVIEW_MAX_EXTERNAL_ROUNDS or CI_FIX_MAX_CYCLES.
        setting: String,
        #[arg(long, conflicts_with = "count")]
        item: Option<String>,
        #[arg(long)]
        count: Option<u64>,
    },
    /// A pull request's automatic retry budget: spend one attempt, or
    /// restart it.
    HeadBudget {
        #[command(subcommand)]
        op: HeadBudgetOp,
    },
    /// The stop a pull request is told: record it and render its comment,
    /// or lift it.
    PostPrStop {
        #[command(subcommand)]
        op: StopOp,
    },
    /// The fleet log: its two reads and the row append.
    Log {
        #[command(subcommand)]
        op: LogOp,
    },
    /// The owner's standing instructions.
    Standing {
        #[command(subcommand)]
        op: StandingOp,
    },
    /// Mint a key for work with no issue id; writes nothing.
    NewLocalKey,
    /// Mint a round token, set it at a JSON pointer and report it.
    NewRoundId {
        #[command(flatten)]
        target: Target,
        pointer: String,
    },
    /// The owner progress report's path, its directory created.
    ProgressReportPath {
        /// The report a succession writes.
        #[arg(long)]
        succession: bool,
    },
    /// Whether the item's handoff record stands in any place it is read.
    HandoffStanding {
        #[arg(long)]
        item: String,
        /// The lane root whose `tmp` is read after the state directory.
        #[arg(long)]
        worktree: Option<PathBuf>,
    },
    /// Stamp the item's handoff record resumed in every place it stands.
    HandoffResume {
        #[arg(long)]
        item: String,
        /// The lane root whose `tmp` is read after the state directory.
        #[arg(long)]
        worktree: Option<PathBuf>,
    },
    /// The recorded finding occurrences.
    Findings {
        #[command(subcommand)]
        op: FindingsOp,
    },
}

#[derive(Args)]
struct CheckFields {
    #[arg(long)]
    session: String,
    #[arg(long)]
    outcome: String,
    #[arg(long, default_value = "")]
    cause: String,
    #[arg(long, default_value = "")]
    launched: String,
    #[arg(long, default_value = "")]
    observed: String,
    /// The record the check is bound to, as the caller read it.
    #[arg(long)]
    expected: PathBuf,
}

#[derive(Subcommand)]
enum ModelCheckOp {
    /// The item's once-only notice of an unavailable model for a session:
    /// `recorded` false where any check of the session stands.
    Slot {
        #[arg(long)]
        item: String,
        #[arg(long)]
        session: String,
        #[arg(long, default_value = "")]
        cause: String,
        #[arg(long, default_value = "")]
        observed: String,
    },
    /// The check of a switch on the item's own record (`--item`), or on the
    /// fleet record's lane (`--fleet --lane ITEM`) or controller
    /// (`--fleet`): `acquired`, `duplicate` or `stale`.
    Record {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        lane: Option<String>,
        #[command(flatten)]
        fields: CheckFields,
    },
    /// A replacement's first turn end: the lane's switched check `passed`.
    Reset {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        lane: String,
        #[arg(long)]
        session: String,
        #[arg(long)]
        expected: PathBuf,
    },
    /// Mark the session's standing switched check on the item's record
    /// (`--item`), the fleet record's lane (`--fleet --lane ITEM`) or
    /// controller (`--fleet`) started, before its recovery starts:
    /// `started_now` false on a repeat; no such check refuses
    /// `model-check-missing`.
    Start {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        lane: Option<String>,
        #[arg(long)]
        session: String,
    },
}

#[derive(Subcommand)]
enum HeadBudgetOp {
    /// `continue` with the attempt spent, or `at-cap` with nothing written.
    Take {
        #[arg(long)]
        item: String,
        /// `review-wait` restarts its count on a new head; `ci-fix` counts
        /// across heads.
        #[arg(long, value_parser = parse_budget_kind)]
        kind: orch_runtime::ops::store::BudgetKind,
        #[arg(long)]
        head: String,
    },
    /// Restart the budget: `reset`, or `none` where nothing was spent.
    Reset {
        #[arg(long)]
        item: String,
        #[arg(long, value_parser = parse_budget_kind)]
        kind: orch_runtime::ops::store::BudgetKind,
    },
}

/// The budget word a `--kind` carries.
fn parse_budget_kind(
    word: &str,
) -> std::result::Result<orch_runtime::ops::store::BudgetKind, String> {
    orch_runtime::ops::store::BudgetKind::parse(word)
        .ok_or_else(|| format!("{word}: not review-wait or ci-fix"))
}

#[derive(Args)]
struct StopFields {
    #[arg(long)]
    item: String,
    #[arg(long)]
    name: String,
    #[arg(long)]
    gate: String,
    #[arg(long)]
    remaining: String,
    /// The Markdown comment, rendered where this call records the stop.
    #[arg(long)]
    comment_file: PathBuf,
}

#[derive(Subcommand)]
enum StopOp {
    /// Record the stop, replacing a standing one.
    Record(StopFields),
    /// Record the stop where none stands; keep a standing one.
    RecordIfEmpty(StopFields),
    /// Lift the standing stop: `cleared`, or `none` where none stood.
    Clear {
        #[arg(long)]
        item: String,
    },
}

#[derive(Subcommand)]
enum LogOp {
    /// The last `ORCH_TAKEOVER_ROWS` rows but `cycle` and `token`; none
    /// where no fleet record stands.
    Takeover {
        #[command(flatten)]
        target: Target,
    },
    /// Every proposal and ruling row.
    Audit {
        #[command(flatten)]
        target: Target,
    },
    /// Append the row a file holds, its `at` stamped when absent and its
    /// text bounded by `ORCH_FLEET_LOG_ROW_BYTES`.
    Append {
        #[command(flatten)]
        target: Target,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
}

#[derive(Subcommand)]
enum StandingOp {
    /// Append the instruction a file holds, its `at` stamped when absent.
    Add {
        #[command(flatten)]
        target: Target,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Replace the array with the one a file holds and record the lift as
    /// one ruling row in the same write.
    Lift {
        #[command(flatten)]
        target: Target,
        #[arg(value_name = "FILE")]
        source: PathBuf,
    },
    /// Lift elapsed calendar instructions and return the remaining ids and ends.
    Expire {
        #[arg(long, required = true)]
        fleet: bool,
    },
}

#[derive(Subcommand)]
enum FindingsOp {
    /// `{prior, classes}` over the recorded occurrences, for the requests a
    /// file holds or for every known class.
    Query {
        #[arg(long)]
        item: String,
        file: Option<PathBuf>,
    },
    /// Record the verified findings a batch file holds: a new identity
    /// joins, a known identity under the same class adds nothing, another
    /// class refuses and leaves coverage unknown.
    Record {
        #[arg(long)]
        item: String,
        file: PathBuf,
    },
}

/// The checkout the runtime runs in and the settings it acts on, resolved once
/// per process from the command line, the project files and the environment.
fn load_settings(flags: &Flags) -> Result<Settings> {
    let cwd = std::env::current_dir()
        .map_err(|e| Error::Runtime(agent_runtime::Error::io("cwd", PathBuf::from("."), e)))?;
    let roots = agent_runtime::settings::roots(&cwd)?;
    let environment: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let settings = settings::load(&roots, &environment, flags)?;
    orch_runtime::provider::install(settings.dispatch.clone());
    Ok(settings)
}

fn resolve_settings(flags: &Flags) -> Result<Settings> {
    let settings = load_settings(flags)?;
    settings.tell_skipped();
    Ok(settings)
}

/// A plain waiter can launch outside any fleet. A confined lane has no
/// write to its fleet's watch log, and an owned job uses the lane's mailbox.
fn job_watch_log(flags: &Flags) -> Result<Option<PathBuf>> {
    if confine::confined() {
        return Ok(None);
    }
    let settings = match load_settings(flags) {
        Ok(settings) => settings,
        Err(e) if flags.state_dir.is_none() => {
            let _ = writeln!(std::io::stderr(), "job-watch-unavailable: {e}");
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if flags.state_dir.is_none() {
        if settings.roots.project != settings.roots.common {
            return Ok(None);
        }
        let log = settings.state_dir.join(watch::claim::LOG_FILE);
        if !log
            .try_exists()
            .map_err(|e| agent_runtime::Error::io("job-watch-log", &log, e))?
        {
            return Ok(None);
        }
    }
    settings.tell_skipped();
    let fleet = record::fleet_path(&settings.state_dir);
    Ok(Some(watch::Paths::of(&fleet)?.log))
}

#[allow(
    clippy::disallowed_methods,
    reason = "a worktree that is no directory is the owner's own `not-directory` refusal, never the settings root resolver's; the read only picks the settings root"
)]
fn artifact_settings(flags: &Flags, worktree: Option<&Path>) -> Result<Settings> {
    match worktree.filter(|w| w.is_dir()) {
        Some(worktree) => {
            let environment: Vec<(OsString, OsString)> = std::env::vars_os().collect();
            let settings = settings::load(
                &agent_runtime::settings::roots(worktree)?,
                &environment,
                flags,
            )?;
            settings.tell_skipped();
            Ok(settings)
        }
        None => resolve_settings(flags),
    }
}

fn artifact_reply(result: Result<ops::artifact::Answer>, text: bool, entry: &str) -> ! {
    let (value, status) = match result {
        Ok(answer) => {
            let value = if text {
                answer.text
            } else {
                serde_json::to_string(&Reply::ok(answer.value))
                    .expect("serializable artifact answer")
            };
            (value, answer.status)
        }
        Err(error) => {
            let prefix = if text { entry } else { "orch-runtime" };
            let cause = match &error {
                Error::Artifact { cause, .. } => cause.clone(),
                _ => error.to_string(),
            };
            let _ = writeln!(
                std::io::stderr().lock(),
                "{prefix}: {} {cause}",
                error.key()
            );
            if text {
                std::process::exit(2);
            }
            (
                serde_json::to_string(&Reply::<()>::refused(&error)).expect("serializable refusal"),
                1,
            )
        }
    };
    let _ = writeln!(std::io::stdout().lock(), "{value}");
    std::process::exit(status)
}

/// The file a target names: the path, or the item or fleet file under the
/// resolved state directory.
fn target_path(target: &Target, settings: &Settings) -> PathBuf {
    if let Some(file) = &target.file {
        return file.clone();
    }
    if target.fleet {
        return record::fleet_path(&settings.state_dir);
    }
    state::item_path(
        &settings.state_dir,
        target.item.as_deref().unwrap_or_default(),
    )
}

fn parse_array(text: Option<&str>) -> Result<Option<serde_json::Value>> {
    match text {
        None => Ok(None),
        Some(text) => serde_json::from_str(text)
            .map(Some)
            .map_err(|e| Error::Request {
                path: PathBuf::from("<argument>"),
                cause: e.to_string(),
            }),
    }
}

/// The JSON request at `path`, as `T`: an operation request, or the
/// `admit` verb's.
/// `value` as the reply, the process exiting `status` once it is printed
/// where the reply's outcome names a status of its own.
fn replied(value: serde_json::Value, status: i32) -> Result<serde_json::Value> {
    if status != 0 {
        let _ = writeln!(
            std::io::stdout().lock(),
            "{}",
            serde_json::to_string(&Reply::ok(value)).unwrap_or_default()
        );
        std::process::exit(status);
    }
    Ok(value)
}

/// The `ready` verb: the readiness lines of `duties` (every duty where
/// none is named) on stdout, the process exiting 1 where one is unready.
fn ready_verb(duties: &[String], flags: &Flags) -> Result<serde_json::Value> {
    let settings = resolve_settings(flags)?;
    let asked = if duties.is_empty() {
        ready::Duty::DUTIES.to_vec()
    } else {
        duties
            .iter()
            .map(|name| ready::Duty::from_word(name))
            .collect::<Result<Vec<_>>>()?
    };
    // A watch's controller is the default fleet's, as `watch run --fleet`
    // reads it.
    let watch_host = asked
        .contains(&ready::Duty::Watch)
        .then(|| effects::watch_controller(&record::fleet_path(&settings.state_dir), &settings))
        .transpose()?;
    let (lines, all_ready) = ready::report(&asked, &settings, watch_host.as_ref())?;
    let mut out = std::io::stdout().lock();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    drop(out);
    std::process::exit(if all_ready { 0 } else { 1 });
}

/// A detached job's launch as its verb answers it: exit 0 started, 75
/// possibly started, 1 `job-launch-failed` with nothing started.
fn launched(
    launch: &agent_runtime::effects::job::Launch,
    record: &Path,
) -> Result<serde_json::Value> {
    let status = match launch {
        agent_runtime::effects::job::Launch::Started { .. } => 0,
        agent_runtime::effects::job::Launch::Unanswered { .. } => {
            agent_runtime::effects::UNCONFIRMED_EXIT
        }
        agent_runtime::effects::job::Launch::Refused { cause } => {
            return Err(
                agent_runtime::Error::refused("job-launch-failed", &[("cause", cause)]).into(),
            );
        }
    };
    let mut value = serde_json::to_value(launch)?;
    value["record"] = serde_json::json!(record);
    replied(value, status)
}

fn read_request<T: serde::de::DeserializeOwned>(path: &PathBuf) -> Result<T> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::Runtime(agent_runtime::Error::io("read-request", path.clone(), e)))?;
    serde_json::from_slice(&bytes).map_err(|e| Error::Request {
        path: path.clone(),
        cause: e.to_string(),
    })
}

fn run(cli: Cli) -> Result<serde_json::Value> {
    let locking = host_locking(std::env::var_os("PATH").as_deref());
    let flags = Flags {
        state_dir: cli.state_dir.clone(),
        private_env: !cli.no_private_env,
    };
    let value = match cli.verb {
        Verb::Version => {
            let mut answer = serde_json::json!({
                "protocol": protocol::PROTOCOL,
                "crate": env!("CARGO_PKG_VERSION"),
                "agent_runtime_protocol": agent_runtime::protocol::PROTOCOL,
                "read_compatibility": READ_COMPATIBILITY,
            });
            answer[watch::program::RESUMES] = serde_json::Value::Bool(true);
            answer
        }
        Verb::Ready { duties } => ready_verb(&duties, &flags)?,
        Verb::Host { host, args } => {
            load_settings(&flags)?; // Mailbox reads the first stderr line.
            std::process::exit(orch_runtime::provider::verb(host.as_deref(), &args))
        }
        Verb::State { op } => state_verb(op, &flags, locking)?,
        Verb::TaskLaunch { request } => {
            effects::task_launch(&resolve_settings(&flags)?, &read_request(&request)?)
        }
        Verb::Archive { op } => orch_runtime::archive::verb(op, &resolve_settings(&flags)?)?,
        Verb::Report {
            action,
            at,
            state,
            session_start,
            repo,
            summary_file,
            succession,
            credential_selected,
        } => {
            let quiet = action == "quiet";
            let rejected = [
                (!quiet && at.is_some(), "--at"),
                (quiet && state.is_some(), "--state"),
                (quiet && !repo.is_empty(), "--repo"),
                (
                    action != "due" && session_start.is_some(),
                    "--session-start",
                ),
                (
                    action != "write" && summary_file.is_some(),
                    "--summary-file",
                ),
                (action != "write" && succession, "--succession"),
            ]
            .into_iter()
            .find_map(|(rejected, flag)| rejected.then_some(flag));
            if let Some(flag) = rejected {
                return Err(agent_runtime::Error::refused(
                    "report-args",
                    &[("action", &action), ("cause", flag)],
                )
                .into());
            }
            if quiet {
                let at = at.ok_or_else(|| {
                    agent_runtime::Error::refused(
                        "report-args",
                        &[("action", &action), ("cause", "missing-at")],
                    )
                })?;
                let settings = resolve_settings(&flags)?;
                return Ok(
                    serde_json::json!({"quiet": watch::report::Policy::of(&settings)?.quiet_at(at)?}),
                );
            }
            // A session's due names its start alone; every fleet request
            // names its fleet record and the repositories it reads.
            let missing = if session_start == Some(0) {
                Some("session-start")
            } else if session_start.is_some() {
                None
            } else if state.is_none() {
                Some("missing-state")
            } else if repo.is_empty() {
                Some("missing-repo")
            } else {
                None
            };
            if let Some(cause) = missing {
                return Err(agent_runtime::Error::refused(
                    "report-args",
                    &[("action", &action), ("cause", cause)],
                )
                .into());
            }
            let settings = resolve_settings(&flags)?;
            let now = Env::system()?.now_secs;
            let session = session_start.map(|start| watch::report::Session {
                start,
                fleet: state.clone(),
            });
            let fleet = state.unwrap_or_else(|| record::fleet_path(&settings.state_dir));
            let ctx = watch::report::Context::new(fleet, &settings, repo, Default::default());
            // Reports select a credential when their landed figure needs GitHub.
            let selected = |ctx: &watch::report::Context| -> Result<()> {
                if credential_selected {
                    Ok(())
                } else {
                    Err(reexec_with_github_auth(
                        &ctx.settings,
                        std::env::args_os().skip(1),
                    ))
                }
            };
            match action.as_str() {
                "due" => {
                    let mut basis = watch::report::Basis::default();
                    let session = session.as_ref();
                    let line = match watch::report::cadence(&ctx, now, session, &mut basis)? {
                        watch::report::Cadence::Answered(line) => line,
                        watch::report::Cadence::Count(owed) => {
                            selected(&ctx)?;
                            watch::report::landed(&ctx, now, owed)?
                        }
                    };
                    // The folder of this program is an input too: a newer
                    // build lands there. One path that is no JSON text
                    // leaves every input unnamed.
                    let inputs = std::env::current_exe().ok().and_then(|program| {
                        let read = basis.inputs.iter().map(PathBuf::as_path);
                        let all = program.ancestors().take(2).chain(read);
                        all.map(|path| Some(path.to_str()?.to_owned()))
                            .collect::<Option<Vec<_>>>()
                    });
                    serde_json::json!({"line": line, "inputs": inputs, "next": basis.next})
                }
                "render" => {
                    serde_json::json!({"body": watch::report::render(&ctx, now, || selected(&ctx))?})
                }
                "write" => {
                    let summary = summary_file.ok_or_else(|| {
                        agent_runtime::Error::refused("report-summary", &[("cause", "missing")])
                    })?;
                    watch::report::write(&ctx, now, &summary, succession, || selected(&ctx))?
                }
                _ => unreachable!("clap checks the report action"),
            }
        }
        Verb::Op {
            target,
            request,
            request_json,
            effect_exit,
        } => {
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            let origin = request
                .clone()
                .unwrap_or_else(|| PathBuf::from("<request-json>"));
            let decoded = |e: serde_json::Error| Error::Request {
                path: origin.clone(),
                cause: e.to_string(),
            };
            let value: serde_json::Value = match (&request, &request_json) {
                (Some(file), _) => read_request(file)?,
                (None, Some(text)) => serde_json::from_str(text).map_err(decoded)?,
                (None, None) => unreachable!("clap requires one of the two"),
            };
            // A named record write starts no effect: it is one validated
            // transition, answered with its report.
            if let Some(record) = ops::records::Record::decode(&value) {
                let record = record.map_err(decoded)?;
                return ops::records::apply_record(
                    &path,
                    &record,
                    &settings,
                    &Env::system()?,
                    locking,
                );
            }
            let mut request: Request = serde_json::from_value(value).map_err(decoded)?;
            // The target's kind is the precondition of every operation,
            // checked before anything is read: a verification must not
            // reach GitHub for a target it could never record on.
            ops::target_kind(&path, &request)?;
            let held_brief = prepared(&mut request, &path, &settings)?;
            let env = Env::system()?;
            // A push, a round's prune and a QA decision run their effects
            // between their own writes; a push or a prune answers with its
            // reply and the exit its outcome names.
            if let Request::RecordPush(r) = &request {
                let pushed = ops::push::run(
                    &path,
                    r,
                    &settings,
                    &flags,
                    &env,
                    locking,
                    confine::confined(),
                )?;
                return replied(serde_json::to_value(&pushed)?, pushed.exit);
            }
            if let Request::PruneRound(r) = &request {
                let pruned = ops::prune_round(&path, r, &settings, locking)?;
                return replied(serde_json::to_value(&pruned)?, pruned.exit);
            }
            if let Request::RecordQaDecision(r) = &request {
                return ops::qa::run(&path, r, &settings, locking);
            }
            // A lane's model recovery claims, composes and hands its relaunch
            // to a detached job, or writes that job's mark; a hosted lane's
            // predecessor stop hands the stop to a job, or is that job. Each
            // through its one entry, the turn end's too.
            if let Request::RecoverLaneModel(r) = &request {
                return effects::lane_model::run(&path, r, &settings, &env, locking);
            }
            if let Request::StopModelPredecessor(r) = &request {
                return effects::lane_model::stop_predecessor_run(
                    &path, r, &settings, &env, locking,
                );
            }
            // A verification reads GitHub first and makes its one
            // transition through record-verification itself.
            if let Request::VerifyHead(r) = &request {
                return Ok(serde_json::to_value(verify_head(&path, r, &env, locking)?)?);
            }
            // A pull request's verification reads its current head first, then
            // judges and records it as verify-head does.
            if let Request::VerifyPr(r) = &request {
                return Ok(serde_json::to_value(ops::verify_pr::run(
                    &path,
                    r,
                    Path::new("gh"),
                    &env,
                    locking,
                )?)?);
            }
            if let Request::ApproveHead(r) = &request {
                return Ok(serde_json::to_value(ops::approve::run(
                    &path,
                    r,
                    &settings,
                    locking,
                    &SystemClock,
                )?)?);
            }
            // The review gate reads the pull request first, makes the one
            // request its head owes and records the verdict.
            if let Request::VerifyReview(r) = &request {
                return Ok(serde_json::to_value(ops::verify_review::run(
                    &path, r, &settings, &env, locking,
                )?)?);
            }
            // A lane's close reads its record, its tracker and its host
            // first, stops a hosted harness through its provider, then makes
            // its one close transition.
            if let Request::CloseLane(r) = &request {
                return Ok(serde_json::to_value(effects::close_lane(
                    &path,
                    r,
                    &settings,
                    &env,
                    locking,
                    &SystemClock,
                    Path::new("gh"),
                )?)?);
            }
            // An acceptance makes its close, posts the round's summary through
            // the tracker CLI and records the comment's id; its reply is the
            // close's report. It has no live effect, so no notice is owed
            // before it.
            if let Request::AcceptResult(r) = &request {
                return Ok(serde_json::to_value(ops::accept(
                    &path, r, &settings, &env, locking,
                )?)?);
            }
            // A direct close takes the close's landing before its transition,
            // its notes answered beside the effect.
            let landing = if let Request::CloseOwnedResources(r) = &request {
                effects::owned_landing(
                    &path,
                    r,
                    &settings,
                    &env,
                    locking,
                    &SystemClock,
                    Path::new("gh"),
                )?
            } else {
                Vec::new()
            };
            let mut applied = applied_effect(
                &path,
                &request,
                held_brief,
                &settings,
                &env,
                locking,
                effect_exit,
            )?;
            if !landing.is_empty() {
                applied.reply["notes"] = serde_json::to_value(landing)?;
            }
            let status = applied
                .settled
                .as_ref()
                .map_or(0, controller_run::Settled::status);
            replied(applied.reply, status)?
        }
        Verb::Reconcile { target } => {
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            let env = Env::system()?;
            serde_json::to_value(effects::reconcile(
                &path,
                &settings,
                &env,
                locking,
                &SystemClock,
            )?)?
        }
        Verb::Job {
            target,
            intent,
            mail_program,
            mail_root,
            socket,
        } => {
            // The job reaches only what its launcher named: a mailbox found
            // from the directory it inherited may be another checkout's.
            let missing = |field: &str| {
                Error::Runtime(agent_runtime::Error::refused(
                    "mailbox-unnamed",
                    &[("field", field)],
                ))
            };
            let reach = agent_runtime::effects::Reach {
                mail_program: mail_program.ok_or_else(|| missing("mail_program"))?,
                mail_root: mail_root.ok_or_else(|| missing("mail_root"))?,
                notice_to: agent_runtime::effects::NoticeAudience::Owner,
                socket,
            };
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            let env = Env::system()?;
            serde_json::to_value(effects::run_job(
                &path,
                &intent,
                reach,
                &settings,
                &env,
                locking,
                &SystemClock,
            )?)?
        }
        Verb::HostedLaunchJob { file, intent } => {
            // The caller already reported skipped settings before admission.
            let settings = load_settings(&flags)?;
            effects::run_hosted_launch_job(
                &file,
                &intent,
                &settings,
                &Env::system()?,
                locking,
                &SystemClock,
            )?;
            serde_json::Value::Null
        }
        Verb::LaunchJob {
            name,
            run,
            owner,
            argv,
        } => {
            // The job and the notice name the run's files from wherever
            // their reader stands.
            let run = std::path::absolute(&run).map_err(|e| {
                Error::Runtime(agent_runtime::Error::io("run-path", run.clone(), e))
            })?;
            let exe = std::env::current_exe().map_err(|e| {
                Error::Runtime(agent_runtime::Error::io("current-exe", run.clone(), e))
            })?;
            let settings = owner
                .as_ref()
                .map(|_| resolve_settings(&flags))
                .transpose()?;
            let watch_log = if owner.is_none() {
                job_watch_log(&flags)?
            } else {
                None
            };
            let job = orch_runtime::job_end::argv(
                &exe,
                &name,
                &run,
                owner.as_deref().zip(settings.as_ref()),
                watch_log.as_deref(),
                &argv,
            );
            let job: Vec<&str> = job.iter().map(String::as_str).collect();
            let record = orch_runtime::job_end::file(&run, "runner");
            let launch = agent_runtime::effects::job::launch_command(
                &name,
                &record,
                &job,
                Some(&orch_runtime::job_end::file(&run, "err")),
            );
            launched(&launch, &record)?
        }
        Verb::RunJob {
            name,
            run,
            owner,
            watch_log,
            reach,
            argv,
        } => serde_json::to_value(orch_runtime::job_end::run(
            &name,
            &run,
            &argv,
            owner.as_deref(),
            watch_log.as_deref(),
            || Ok((resolve_settings(&flags)?, reach.mailbox()?, Env::system()?)),
            locking,
        )?)?,
        Verb::StopJob { record, review_run } => {
            let stopped = match (record, review_run) {
                (Some(record), None) => agent_runtime::effects::job::stop_recorded(&record)?,
                (None, Some(run)) => orch_runtime::job_end::stop_review(&run)?,
                _ => unreachable!("clap requires exactly one stop target"),
            };
            serde_json::json!({"stopped": stopped})
        }
        Verb::ReconcileItems {
            stale_hours,
            inventory,
            merged,
        } => {
            let settings = resolve_settings(&flags)?;
            ready::admit(ready::Duty::ReconcileItems, &settings)?;
            watch::tracker::reconcile_items::repository(&settings.roots.project)?;
            serde_json::to_value(watch::tracker::reconcile_items::run(
                &settings,
                stale_hours,
                &merged,
                inventory.as_deref(),
                None,
                Env::system()?.now_secs,
            )?)?
        }
        Verb::Watch { op } => watch_verb(op, &flags, locking)?,
        Verb::DevReturn { mut op, text } => {
            // The receipt's repository is read from its path, so a relative
            // --file answers as its absolute form does.
            if let ops::artifact::DevReturn::Check(r) = &mut op
                && let Some(file) = &r.file
            {
                r.file = Some(std::path::absolute(file).map_err(|e| {
                    Error::Runtime(agent_runtime::Error::io("receipt-path", file.clone(), e))
                })?);
            }
            let worktree = match &op {
                ops::artifact::DevReturn::Write(r) => Some(r.id.worktree.as_path()),
                ops::artifact::DevReturn::Check(r) => r.worktree.as_deref(),
                ops::artifact::DevReturn::Resume(r) => Some(r.worktree.as_path()),
            };
            let result = artifact_settings(&flags, worktree).and_then(|settings| match op {
                ops::artifact::DevReturn::Write(r) => ops::artifact::write(&settings, &r),
                ops::artifact::DevReturn::Check(r) => {
                    ops::artifact::check(&settings, &r, &SystemClock)
                }
                ops::artifact::DevReturn::Resume(r) => ops::artifact::resume(&settings, &r),
            });
            artifact_reply(result, text, ops::artifact::DEV_RETURN)
        }
        Verb::Round { op, text } => {
            let worktree = match &op {
                ops::artifact::Round::Stamp(r) | ops::artifact::Round::Cut(r) => &r.id.worktree,
                ops::artifact::Round::Recover(r) => &r.id.worktree,
            };
            let result = artifact_settings(&flags, Some(worktree)).and_then(|settings| {
                let env = Env::system()?;
                match op {
                    ops::artifact::Round::Stamp(r) => ops::artifact::stamp(&r, false, &env),
                    ops::artifact::Round::Cut(r) => ops::artifact::stamp(&r, true, &env),
                    ops::artifact::Round::Recover(r) => ops::artifact::recover(&settings, &r, &env),
                }
            });
            artifact_reply(result, text, ops::artifact::ROUND)
        }
        Verb::ReviewArtifact { op, text } => {
            use ops::review_artifact::{self as review, ReviewArtifact};
            let result = match op {
                ReviewArtifact::Path(r) => review::path(&r, &SystemClock),
                ReviewArtifact::Kept(r) => {
                    let caller = std::env::var("ORCH_STATE_DIR").ok();
                    review::state_dir(
                        &r.issue,
                        &r.worktree,
                        flags.state_dir.as_deref(),
                        caller.as_deref(),
                    )
                    .and_then(|dir| review::kept(&r, &dir))
                }
                ReviewArtifact::Check(r) => r
                    .issue
                    .as_deref()
                    .map(|issue| {
                        let caller = std::env::var("ORCH_STATE_DIR").ok();
                        review::state_dir(
                            issue,
                            &r.worktree,
                            flags.state_dir.as_deref(),
                            caller.as_deref(),
                        )
                        .map(|dir| (issue, dir))
                    })
                    .transpose()
                    .and_then(|state| {
                        let state = state.as_ref().map(|(issue, dir)| (*issue, dir.as_path()));
                        review::check_review(&r, state, &SystemClock)
                    }),
            };
            artifact_reply(result, text, review::REVIEW_ARTIFACT)
        }
        Verb::Lane { op } => lane_verb(op, &flags, locking)?,
        Verb::ResumeController { target } => resume_controller(&target, &flags, locking)?,
        Verb::ContainerClose { checkout, parent } => {
            step_aside("container-close");
            let settings = resolve_settings(&flags)?;
            let answer =
                ops::accept::container_close(&settings.reads.tracker_cli, &checkout, &parent);
            let mut err = std::io::stderr().lock();
            match answer {
                Ok(closed) => {
                    for note in &closed.notes {
                        let _ = writeln!(err, "{note}");
                    }
                    let _ = writeln!(std::io::stdout().lock(), "{}", closed.answer.line());
                    std::process::exit(0);
                }
                Err(refused) => {
                    for note in &refused.notes {
                        let _ = writeln!(err, "{note}");
                    }
                    let _ = writeln!(err, "{}", refused.line());
                    std::process::exit(refused.exit);
                }
            }
        }
        Verb::Tier(args) => {
            let settings = resolve_settings(&flags)?;
            std::process::exit(ops::tier::run(&settings.scope_paths_cli, &args, &flags));
        }
        Verb::Pr { op } => pr_verb(op, &flags)?,
        Verb::CiProof { pr, head, repo } => {
            let settings = resolve_settings(&flags)?;
            ready::admit(ready::Duty::CiProof, &settings)?;
            match verify::ci_proof::refresh_verb(&settings, &pr, &head, &repo) {
                Ok(line) => {
                    let _ = writeln!(std::io::stdout().lock(), "{line}");
                    std::process::exit(0);
                }
                Err(cause) => {
                    let _ = writeln!(std::io::stderr().lock(), "ci-proof: cause={cause}");
                    std::process::exit(1);
                }
            }
        }
        Verb::TurnEnd {
            hook_dir,
            arm,
            event,
        } => {
            let answer = orch_runtime::turnend::run(
                &hook_dir,
                arm.as_deref(),
                event.as_deref(),
                flags.private_env,
                &mut std::io::stdin().lock(),
            );
            std::process::exit(answer.write());
        }
        Verb::MailAck {
            fleet,
            controller,
            reader,
            item,
            root,
            count,
        } => {
            let recorded = match serde_json::from_str(&controller) {
                Ok(recorded) => recorded,
                Err(e) => {
                    let _ = writeln!(std::io::stderr().lock(), "mail-ack: controller={e}");
                    std::process::exit(1);
                }
            };
            let ack =
                orch_runtime::turnend::mail::Ack::gated(reader, item, root, count, fleet, recorded);
            let settled = ack.settle();
            let _ = std::io::stderr()
                .lock()
                .write_all(settled.stderr().as_bytes());
            let failed = matches!(settled, orch_runtime::turnend::mail::Settled::Failed(_));
            std::process::exit(i32::from(failed));
        }
        Verb::Admission {
            item,
            attached_launch: _,
            checkpoint,
        } => {
            let answer =
                orch_runtime::turnend::admission::run(&item, checkpoint, flags.private_env);
            std::process::exit(answer.write());
        }
        Verb::Session => {
            let answer = orch_runtime::turnend::admission::session(flags.private_env);
            std::process::exit(answer.write());
        }
        Verb::Cycle { op } => {
            let settings = resolve_settings(&flags)?;
            let fleet = record::fleet_path(&settings.state_dir);
            let lines = match &op {
                CycleOp::Report => ops::cycle::rollup(&settings, &fleet, true)?,
                CycleOp::Rollup => {
                    ops::cycle::rollup_logged(&settings, &fleet, locking, &Env::system()?)?
                }
                CycleOp::Stages { item } => ops::cycle::stages(&settings, &fleet, item)?,
            };
            // The text the report and the overseer's reads take, a line each.
            let mut out = std::io::stdout().lock();
            for line in &lines {
                let _ = writeln!(out, "{line}");
            }
            std::process::exit(0);
        }
        Verb::Marks {
            target,
            context,
            harness,
            account,
            agent_reserve,
        } => {
            if agent_reserve.is_some() && target.item.is_none() {
                return Err(agent_runtime::Error::refused("reserve-unpaired", &[]).into());
            }
            let settings = resolve_settings(&flags)?;
            // A lane's reading is judged alone: no record and no account.
            if target.item.is_some() {
                let Some(context) = context.as_deref() else {
                    return Err(agent_runtime::Error::refused("context-unnamed", &[]).into());
                };
                return watch::overseer::lane_marks(&settings, context, agent_reserve);
            }
            let path = target_path(&target, &settings);
            let now = Env::system()?.now_secs;
            watch::overseer::marks_verb(
                &settings,
                &path,
                context.as_deref(),
                harness.as_deref(),
                account.as_deref(),
                now,
            )?
        }
        Verb::Private { action, item } => {
            ops::private::run(action, &item, &resolve_settings(&flags)?, locking)?
        }
        Verb::Successor {
            target,
            predecessor,
            cwd,
            handoff,
            mark,
            recover,
        } => {
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            if let (true, Some(pane)) = (recover, predecessor.as_deref()) {
                ops::successor::recovery(&settings, &path, pane)?
            } else {
                let now = Env::system()?.now_secs;
                ops::successor::successor(
                    &settings,
                    &path,
                    predecessor.as_deref(),
                    mark,
                    &cwd,
                    handoff.as_deref(),
                    now,
                )?
            }
        }
        Verb::HeadroomReset { target, choice } => {
            let settings = resolve_settings(&flags)?;
            ops::successor::headroom_reset(
                &settings,
                &target_path(&target, &settings),
                &choice,
                Env::system()?.now_secs,
            )?
        }
        Verb::Handoff {
            target,
            body,
            handoff,
            keep_prior,
            asks: _,
        } => {
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            match body {
                Some(body) => ops::successor::write_handoff(
                    &settings,
                    &path,
                    &body,
                    &handoff,
                    keep_prior,
                    &Env::system()?,
                    locking,
                )?,
                None => serde_json::json!({"asks": ops::successor::open_asks(&settings, &path)?}),
            }
        }
        Verb::Register { target, account } => {
            let settings = resolve_settings(&flags)?;
            ready::admit(ready::Duty::Register, &settings)?;
            let path = target_path(&target, &settings);
            match std::fs::metadata(&path) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let fields = state::InitFields {
                        agent: String::new(),
                        worktree: String::new(),
                        branch: String::new(),
                        qa_labels: None,
                        sub_issues: None,
                    };
                    init_state(&path, &fields)?;
                }
                Err(e) => return Err(Error::Runtime(agent_runtime::Error::io("read", &path, e))),
            }
            effects::register_controller(&path, account.as_deref(), &settings, locking)?
        }
        Verb::Admit { target, request } => {
            let settings = resolve_settings(&flags)?;
            let path = target_path(&target, &settings);
            let request: ops::AdmitPaths = read_request(&request)?;
            let env = Env::system()?;
            serde_json::to_value(admit(&path, &request, &env, locking, &settings)?)?
        }
        Verb::Validate {
            op: ValidateOp::Entry(args),
        } => {
            std::process::exit(orch_runtime::validate::entry::dispatch(
                &args,
                &flags,
                &Env::system()?,
                locking,
            ));
        }
        Verb::Validate {
            op: ValidateOp::Mode { worktree, base },
        } => {
            let settings = orch_runtime::validate::entry::resolve_at(&worktree, &flags)?;
            let mode =
                orch_runtime::validate::entry::mode(&settings, &worktree, base, &Env::system()?)?;
            serde_json::json!({"mode": mode})
        }
        Verb::Validate {
            op:
                ValidateOp::Policy {
                    base_checkout,
                    stage,
                },
        } => orch_runtime::policy::reply(&base_checkout, stage, flags.private_env)?,
        Verb::Validate {
            op:
                ValidateOp::Start {
                    item,
                    round,
                    run_dir,
                    base,
                    mode,
                    cause,
                    caller,
                    poll,
                    fresh,
                    foreground,
                    reproduce,
                    restack,
                },
        } => {
            let settings = resolve_settings(&flags)?;
            let env = Env::system()?;
            let request = orch_runtime::validate::StartRequest {
                item,
                round,
                run_dir,
                base,
                mode,
                cause,
                caller,
                poll,
                fresh,
                foreground,
                reproduce,
                restack,
                restack_conflict: false,
            };
            let mut started = orch_runtime::validate::start(&settings, &request, &env, locking)?;
            if request.foreground && started.launched {
                started.outcome = orch_runtime::validate::run::run(
                    &settings,
                    &effects::fleet_mailbox(&settings),
                    &started.item,
                    &started.round_id,
                    &started.run_dir,
                    &env,
                    locking,
                )?
                .outcome;
            }
            serde_json::to_value(started)?
        }
        Verb::Validate {
            op:
                ValidateOp::Run {
                    item,
                    round,
                    run_dir,
                    reach,
                },
        } => {
            // The job reaches only the mailbox its start named, judged before
            // anything runs: one found from the directory it inherited may be
            // another checkout's.
            let reach = reach.mailbox()?;
            let settings = resolve_settings(&flags)?;
            let env = Env::system()?;
            serde_json::to_value(orch_runtime::validate::run::run(
                &settings, &reach, &item, &round, &run_dir, &env, locking,
            )?)?
        }
        Verb::Validate {
            op: ValidateOp::Stop { item, run_dir },
        } => {
            let settings = resolve_settings(&flags)?;
            let env = Env::system()?;
            serde_json::to_value(orch_runtime::validate::run::stop(
                &settings,
                &effects::fleet_mailbox(&settings),
                item.as_deref(),
                &run_dir,
                &env,
                locking,
            )?)?
        }
        Verb::ReadProof {
            item,
            tree,
            head,
            base,
            round,
            need,
            exception_file,
        } => {
            let settings = resolve_settings(&flags)?;
            let request = orch_runtime::ops::proof::ReadProof {
                need,
                tree,
                head,
                base,
                round,
                exception: exception_file
                    .as_deref()
                    .map(orch_runtime::state::Exception::read)
                    .transpose()?,
            };
            serde_json::to_value(orch_runtime::proof::run(&settings, &item, &request)?)?
        }
        Verb::CopilotWait { repo, pr } => {
            let settings = resolve_settings(&flags)?;
            let request = orch_runtime::ops::copilot_wait::CopilotWait {
                repo,
                pr,
                bound: orch_runtime::ops::copilot_wait::bound(&settings.review)?,
            };
            serde_json::to_value(orch_runtime::ops::copilot_wait::run(
                &request,
                Path::new("gh"),
                &SystemClock,
            )?)?
        }
        Verb::QueueWatch {
            item,
            repo,
            pr,
            poll,
            max_wait,
            no_check_probe,
            no_guard,
        } => {
            let settings = resolve_settings(&flags)?;
            let path = state::item_path(&settings.state_dir, &item);
            let env = Env::system()?;
            let request = orch_runtime::ops::queue_watch::QueueWatch {
                repo,
                pr,
                poll: std::time::Duration::from_secs(poll),
                max_wait: std::time::Duration::from_secs(max_wait),
                arm_grace: settings.queue_watch.arm_grace.get()?,
                confirm_polls: settings.queue_watch.confirm_polls.get()?,
                probe_interval: settings.queue_watch.probe_interval.get()?,
                check_probe: !no_check_probe,
                guard: !no_guard,
                reach_cmd: settings.queue_watch.reach_cmd.clone(),
            };
            let programs =
                orch_runtime::ops::queue_watch::Programs::installed(&settings.roots.project);
            serde_json::to_value(orch_runtime::ops::queue_watch::run(
                &path,
                &request,
                &programs,
                &settings,
                &SystemClock,
                &env,
                locking,
            )?)?
        }
        Verb::Send { item, file } => {
            let settings = resolve_settings(&flags)?;
            let path = record::fleet_path(&settings.state_dir);
            let env = Env::system()?;
            serde_json::to_value(orch_runtime::send::run(
                &path, &item, &file, &settings, &env, locking,
            )?)?
        }
    };
    Ok(value)
}

/// The word `watch run` is started again with once the ladder has run.
const CREDENTIAL_SELECTED: &str = "--credential-selected";

/// Select the GitHub credential this process and every program it starts
/// read with: before the claim, so a watch that cannot read GitHub never
/// stands as the fleet's watch, and before a report's GitHub reads, so a
/// stale inherited token leaves no window unread. The github skill's
/// ladder (`watch::github::select_sign_in`) prints the two token variables as it
/// leaves them, and this process starts itself again in place under that
/// environment with `--credential-selected`, which changes no running
/// thread's environment and keeps the pid and start the launcher recorded;
/// a watch renews the selection later through its handle
/// (`watch::github::install_sign_in`). A ladder with no working candidate refuses
/// `auth-failed`; one that cannot be run, and a restart that fails, refuse
/// with their cause. Returns only the refusal.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one restart of itself under the ladder's selection"
)]
fn reexec_with_github_auth(settings: &Settings, args: impl IntoIterator<Item = OsString>) -> Error {
    let selected = match watch::github::select_sign_in(&settings.roots.project, &[]) {
        Ok(selected) => selected,
        Err(e) => return e,
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return Error::Runtime(agent_runtime::Error::io("exe", PathBuf::from("."), e)),
    };
    let mut command = std::process::Command::new(&exe);
    command.args(args).arg(CREDENTIAL_SELECTED);
    for (name, value) in selected {
        if value.is_empty() {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
    let e = std::os::unix::process::CommandExt::exec(&mut command);
    Error::Runtime(agent_runtime::Error::io("exec", exe, e))
}

fn watch_wall(file: &Path, harness: Option<&str>) -> Result<serde_json::Value> {
    use agent_runtime::accounts::wall::{LimitReport, WallChannel, harness_own_limit};
    use agent_runtime::harness::Harness;
    use agent_runtime::observe::WallKind::Usage;
    use agent_runtime::reading::Reading;
    use agent_runtime::rows::{self, SessionVerdict};
    use agent_runtime::session;
    use agent_runtime::stop::reset;
    use serde_json::json;
    use watch::lanes::Readers;

    let last = match harness.map(Harness::named).transpose()? {
        None => rows::last_row(file),
        Some(harness @ (Harness::Codex | Harness::Copilot)) => {
            match session::last_failure(harness, file) {
                Reading::Live(Some(failure)) => Reading::Live(rows::failure_row(harness, &failure)),
                // A last turn that ended on no failure leaves no stop to judge.
                Reading::Live(None) => {
                    return Ok(json!({"reading": "live", "verdict": "live", "stop": null}));
                }
                Reading::Gone => Reading::Gone,
                Reading::Unreadable { cause } => Reading::Unreadable { cause },
            }
        }
        Some(harness @ (Harness::Claude | Harness::Pi)) => {
            return Err(agent_runtime::Error::refused(
                "wall-record-unsupported",
                &[("harness", harness.name())],
            )
            .into());
        }
    };
    Ok(match last {
        Reading::Live(row) => {
            let verdict = rows::judge_session(&row);
            let mut fields = serde_json::to_value(&verdict)?;
            fields["reading"] = "live".into();
            fields["stop"] = json!(rows::stop_of(&row));
            if let SessionVerdict::Walled { kind: Usage } = verdict {
                let text = row.message.as_deref().unwrap_or_default();
                let report = harness_own_limit(text, WallChannel::Row);
                let window = match report {
                    Some(LimitReport::FiveHour | LimitReport::Session) => Some("five-hour"),
                    Some(LimitReport::Weekly) => Some("weekly"),
                    None => None,
                };
                fields["at"] = json!(row.at);
                fields["window"] = json!(window);
                fields["reset"] = json!(row.at.and_then(|at| {
                    reset::reported_epoch(text, report, at, Readers::kernel().zone)
                }));
            }
            fields
        }
        Reading::Gone => json!({"reading": "gone"}),
        Reading::Unreadable { cause } => json!({"reading": "unreadable", "cause": cause}),
    })
}

/// The `watch` verbs. `run` runs the credential ladder, claims as this
/// process's identity, records the claim fields (the pane it serves, its
/// program and directory)
/// and registers every duty, one registration line each: the reconcile of
/// every open intent on the long cadence and the duties under `watch/`.
fn watch_verb(op: WatchOp, flags: &Flags, locking: Locking) -> Result<serde_json::Value> {
    // A run names its mailbox before settings. Its recorded or selected
    // host determines whether it also needs a tmux socket.
    let named = match &op {
        WatchOp::Wall { file, harness } => return watch_wall(file, harness.as_deref()),
        WatchOp::Retention { mail_root } => {
            return Ok(serde_json::to_value(watch::retention_inventory::read(
                mail_root,
                watch_launch,
            ))?);
        }
        WatchOp::Run { reach, .. } => Some(reach.mailbox()?),
        WatchOp::Start { .. }
        | WatchOp::Status { .. }
        | WatchOp::Stop { .. }
        | WatchOp::Log { .. }
        | WatchOp::Wake { .. } => None,
    };
    let mut settings = resolve_settings(flags)?;
    settings.reach = named;
    let clock = SystemClock;
    match op {
        WatchOp::Wall { .. } | WatchOp::Retention { .. } => {
            unreachable!("watch reads before settings")
        }
        WatchOp::Wake {
            controller_record,
            pane,
            session_id,
            mut reach,
        } => {
            reach
                .mail_program
                .get_or_insert_with(|| settings.lane_mail_cli.clone());
            reach
                .mail_root
                .get_or_insert_with(|| settings.roots.common.clone());
            settings.reach = Some(reach.mailbox()?);
            let events = watch::wake::controller_pass(
                &controller_record,
                &pane,
                &session_id,
                settings,
                locking,
            )?;
            Ok(serde_json::json!({
                "events": events.iter().map(watch::Event::render).collect::<Vec<_>>(),
            }))
        }
        WatchOp::Run {
            target,
            interval,
            max_loops,
            since,
            mut repos,
            credential_selected,
            fresh,
            reach: _,
        } => {
            let path = target_path(&target, &settings);
            let (reach, controller) = effects::watch_route(&path, &settings)?;
            settings.reach = Some(reach);
            let origin = repos
                .is_empty()
                .then(|| watch_origin(&settings))
                .transpose()?;
            if !credential_selected {
                ready::admit_watch(&settings, &controller)?;
            }
            let paths = watch::Paths::of(&path)?;
            // Expose the resolved state to readers on another checkout. A
            // fleet launched through --fleet can inherit its state directory
            // from the launcher's environment, which the readers do not have.
            if !credential_selected || target.file.as_ref() != Some(&paths.state) {
                let mut words = run_words(Some(interval), Some(max_loops), since, repos);
                if fresh {
                    words.push("--fresh".to_owned());
                }
                let mut argv =
                    effects::watch_argv(&paths.state, &settings, &watch_program(flags)?, &words)?;
                if credential_selected {
                    argv.push(CREDENTIAL_SELECTED.to_owned());
                    return Err(become_watch(&argv));
                }
                return Err(reexec_with_github_auth(
                    &settings,
                    argv.into_iter().skip(1).map(Into::into),
                ));
            }
            let recovery = origin.map(|repo| {
                let line = format!("watch-repo-recovered repo={repo} source=origin");
                let _ = writeln!(std::io::stderr(), "{line}");
                repos.push(repo);
                line
            });
            watch::github::install_sign_in(&settings.roots.project);
            let env = Env::system()?;
            let Some(owner) = env.owner.clone() else {
                return Err(orch_runtime::error::WatchError::IdentityUnreadable.into());
            };
            let identity = agent_runtime::process::Identity {
                pid: owner.pid as u32,
                start: owner.start.clone(),
            };
            let record = watch::Recorded {
                pane: std::env::var("TMUX_PANE").unwrap_or_else(|_| "none".to_owned()),
                script: std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .map_err(|e| {
                        Error::Runtime(agent_runtime::Error::io("exe", PathBuf::from("."), e))
                    })?,
                cwd: std::env::current_dir()
                    .map(|p| p.display().to_string())
                    .map_err(|e| {
                        Error::Runtime(agent_runtime::Error::io("cwd", PathBuf::from("."), e))
                    })?,
            };
            let program = watch::program::Program::of(
                Path::new(&record.script),
                &settings.roots.project,
                settings.engine.verify.get()?,
            );
            let mut runner = watch::Runner::new(
                paths,
                &clock,
                &settings,
                watch::Flags {
                    interval: std::time::Duration::from_secs(interval),
                    max_loops,
                    since: since.clone(),
                    repos: repos.clone(),
                    fresh,
                },
                identity,
                record,
            )?;
            if let Some(program) = program {
                runner.follow(program);
            }
            // Tracker reads the inventories that heartbeat uses and
            // handles terminal closes.
            let shared = watch::tracker::register(
                &mut runner,
                &path,
                &settings,
                &env,
                locking,
                since.clone(),
                repos.clone(),
            )?;
            // Verification follows GitHub's due time and runs after GitHub
            // so it can use that pass's merge inventory.
            let verifying = watch::verifying::register(&mut runner, &settings, shared.clone());
            watch::heartbeat::register(
                &mut runner,
                &path,
                &settings,
                std::time::Duration::from_secs(interval),
                max_loops,
                since.clone(),
                repos.clone(),
                shared.clone(),
                verifying,
                &env,
                locking,
                recovery,
            );
            watch::report::register(&mut runner, &path, &settings, repos.clone(), shared.clone());
            watch::retention::register(&mut runner, &path, &settings, locking)?;
            watch::github::register(
                &mut runner,
                &path,
                &settings,
                since.clone(),
                repos,
                shared,
                (locking, &env),
            )?;
            watch::mail::register(&mut runner, &path, &settings)?;
            let reconcile_settings = settings.clone();
            let nonce = env.nonce;
            watch::overseer::register(
                &mut runner,
                &path,
                &settings,
                &env,
                locking,
                watch::overseer::Slot::new(),
            );
            watch::wake::register(&mut runner, &path, &settings);
            runner.register(
                schedule::Duty::Reconcile,
                Box::new(move |tick: &watch::Tick| {
                    let env = Env {
                        now_secs: tick.wall,
                        now_nanos: u128::from(tick.wall) * 1_000_000_000,
                        nonce,
                        owner: Some(owner.clone()),
                    };
                    let run =
                        effects::reconcile(&path, &reconcile_settings, &env, locking, tick.clock)?;
                    let mut produced = reconcile_lines(&run, tick.baseline);
                    watch::hosted::close_reconciled(
                        &run,
                        &path,
                        &reconcile_settings,
                        tick,
                        &mut produced,
                    )?;
                    Ok(produced)
                }),
            );
            Ok(serde_json::to_value(runner.run()?)?)
        }
        WatchOp::Start {
            target,
            interval,
            max_loops,
            since,
            repos,
            foreground,
        } => {
            let path = target_path(&target, &settings);
            let program = watch_program(flags)?;
            if foreground {
                let words = recorded_run_words(&path, &settings)?;
                let argv = effects::watch_argv(&path, &settings, &program, &words)?;
                return Err(become_watch(&argv));
            }
            if repos.is_empty() {
                watch_origin(&settings)?;
            }
            let words = run_words(interval, max_loops, since, repos);
            let name = format!("watch-{}", Env::system()?.iso().replace(['-', ':'], ""));
            let (launch, record) = effects::start_watch(&path, &settings, &program, &words, &name)?;
            launched(&launch, &record)
        }
        WatchOp::Status { target } => {
            let paths = watch::Paths::of(&target_path(&target, &settings))?;
            Ok(serde_json::to_value(watch::status(&paths)?)?)
        }
        WatchOp::Stop { target } => {
            let paths = watch::Paths::of(&target_path(&target, &settings))?;
            Ok(serde_json::to_value(watch::claim::stop(&paths, &clock)?)?)
        }
        WatchOp::Log { target, since } => {
            let paths = watch::Paths::of(&target_path(&target, &settings))?;
            let lines = watch::events::read_since(&paths.log, since)?;
            Ok(serde_json::json!({ "lines": lines }))
        }
    }
}

/// Decode an observed watch command with the same parser the watch ran.
fn watch_launch(words: &[String]) -> Option<watch::retention_inventory::Launch> {
    use watch::retention_inventory::Launch;
    let Cli {
        state_dir,
        verb: Verb::Watch {
            op: WatchOp::Run { target, reach, .. },
        },
        ..
    } = (match Cli::try_parse_from(words.iter().map(String::as_str)) {
        Ok(cli) => cli,
        Err(_) => return Some(Launch::default()),
    })
    else {
        return None;
    };
    let state = match (target.file, state_dir) {
        (Some(file), _) => Some(file),
        (None, Some(dir)) if target.fleet => Some(record::fleet_path(&dir)),
        (None, Some(dir)) => target.item.map(|item| state::item_path(&dir, &item)),
        (None, None) => None,
    };
    Some(Launch {
        state,
        mail_root: reach.mail_root,
        mail_program: reach.mail_program,
    })
}

/// The program a watch this command starts runs: this executable, with the
/// state directory and environment flags it was itself given.
fn watch_program(flags: &Flags) -> Result<Vec<String>> {
    let exe = std::env::current_exe()
        .map_err(|e| Error::Runtime(agent_runtime::Error::io("exe", PathBuf::from("."), e)))?;
    let mut program = vec![exe.display().to_string()];
    if let Some(dir) = &flags.state_dir {
        program.extend(["--state-dir".to_owned(), dir.display().to_string()]);
    }
    if !flags.private_env {
        program.push("--no-private-env".to_owned());
    }
    Ok(program)
}

/// `watch run`'s flag words as the last claimed runner beside the fleet
/// state at `path` recorded them: what a restart's watch runs with.
/// Refuses `watch-flags-unrecorded` where no runner has recorded any.
fn recorded_run_words(path: &Path, settings: &Settings) -> Result<Vec<String>> {
    let paths = watch::Paths::of(path)?;
    let Some(recorded) = watch::claim::read_flags(&paths)? else {
        return Err(orch_runtime::error::WatchError::FlagsUnrecorded { path: paths.flags }.into());
    };
    if recorded.repos.is_empty() {
        // Refuse before launch while leaving the child to report its recovery.
        watch_origin(settings)?;
    }
    Ok(run_words(
        Some(recorded.interval),
        Some(recorded.max_loops),
        recorded.since,
        recorded.repos,
    ))
}

fn watch_origin(settings: &Settings) -> Result<String> {
    let project = &settings.roots.project;
    match orch_runtime::repo::origin(&orch_runtime::repo::resolver(project), project) {
        Ok(repo) => Ok(repo),
        Err(cause) => Err(agent_runtime::Error::refused(
            "watch-repo-unresolved",
            &[
                ("checkout", &project.display().to_string()),
                ("cause", &cause.to_string()),
                ("repair", "start with --repo OWNER/REPO"),
            ],
        )
        .into()),
    }
}

/// `watch run`'s flag words for the values a start names, in its own
/// spelling; a value left out is left to `watch run`'s default.
fn run_words(
    interval: Option<u64>,
    max_loops: Option<u32>,
    since: Option<String>,
    repos: Vec<String>,
) -> Vec<String> {
    let mut words = Vec::new();
    let pairs = [
        ("--interval", interval.map(|n| n.to_string())),
        ("--max-loops", max_loops.map(|n| n.to_string())),
        ("--since", since),
    ];
    for (flag, value) in pairs {
        if let Some(value) = value {
            words.extend([flag.to_owned(), value]);
        }
    }
    for repo in repos {
        words.extend(["--repo".to_owned(), repo]);
    }
    words
}

/// Replace this process with the watch `argv` names: the pid stays, so a
/// service manager's main process is the watch and its exit status is the
/// run's. Returns only where the exec failed, with its cause.
fn become_watch(argv: &[String]) -> Error {
    let (program, args) = argv
        .split_first()
        .expect("watch_argv starts with this program");
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let e = agent_runtime::host::exec(program.as_ref(), &args, false);
    Error::Runtime(agent_runtime::Error::io("exec", PathBuf::from(program), e))
}

/// The publication order and the pull request of a worktree, each read with
/// the worktree's own settings, the answer printed and the process ended.
fn pr_verb(op: PrOp, flags: &Flags) -> Result<serde_json::Value> {
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    match op {
        PrOp::Order { worktree } => {
            let settings = orch_runtime::validate::entry::resolve_at(&worktree, flags)?;
            let mut log = String::new();
            let order = orch_runtime::validate::pr_order(&settings, &worktree, &mut log)?;
            let _ = err.write_all(log.as_bytes());
            let _ = writeln!(out, "pr-order={order}");
            std::process::exit(0);
        }
        PrOp::View {
            worktree,
            number,
            json,
        } => {
            let settings = orch_runtime::validate::entry::resolve_at(&worktree, flags)?;
            match orch_runtime::validate::pull_request(&settings, &worktree, number, &json) {
                Ok(verify::PullRequestRead::Printed(bytes)) => {
                    let _ = out.write_all(&bytes);
                    if !bytes.ends_with(b"\n") {
                        let _ = writeln!(out);
                    }
                    std::process::exit(0);
                }
                Ok(verify::PullRequestRead::Missing) => {
                    let _ = writeln!(
                        out,
                        "{}",
                        serde_json::json!({"status": "no_pr", "number": null})
                    );
                    std::process::exit(0);
                }
                Err(cause) => {
                    let _ = writeln!(err, "pr-view: cause={cause}");
                    std::process::exit(1);
                }
            }
        }
    }
}

/// The lane reads: a lane's state, and the account a lane of this fleet
/// launches on, each account verb a read through agent-runtime's one judge
/// with what only the fleet holds: the provider's rows, the fleet's seats
/// and live charges, the replaced lane and the host's repository rule.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one construction of the kernel host for the occupancy read; the judge acts on nothing"
)]
fn lane_verb(op: LaneOp, flags: &Flags, locking: Locking) -> Result<serde_json::Value> {
    // The worker-token read runs in a controller checkout outside any fleet.
    if let LaneOp::WorkerToken { project } = &op {
        return lane_worker_token(project);
    }
    let settings = resolve_settings(flags)?;
    let now = Env::system()?.now_secs;
    let host = ops::Host::kernel();
    match op {
        LaneOp::Status { item } => Ok(watch::lanes::status(
            &settings,
            &record::fleet_path(&settings.state_dir),
            &item,
        )?),
        LaneOp::Key { item, key } => Ok(watch::wake::press_key(
            &settings,
            &record::fleet_path(&settings.state_dir),
            &item,
            &key,
        )?),
        LaneOp::Relaunch { target, lane: item } => {
            let path = target_path(&target, &settings);
            relaunch_lane(&path, &item, settings, &host, now, locking)
        }
        LaneOp::Charges {
            fleet: _,
            file,
            replaces,
        } => {
            let path = file.unwrap_or_else(|| record::fleet_path(&settings.state_dir));
            let account_state = settings.account_state.get()?;
            let facts = ops::accounts::fleet_facts(
                &path,
                &account_state,
                &[],
                replaces.as_deref(),
                &host,
                now,
            )
            .map_err(|cause| agent_runtime::Error::refused("fleet-unread", &[("cause", &cause)]))?;
            Ok(serde_json::json!({
                "fleet": path,
                "charges": facts.charges,
                "started": facts.started,
            }))
        }
        LaneOp::Roster => {
            settings.accounts_now()?;
            let today = agent_runtime::accounts::today(now);
            Ok(match ops::accounts::roster(&settings, None, now) {
                Ok(roster) => serde_json::json!({
                    "read": true,
                    "accounts": roster.rows.len(),
                    "lines": roster.lines(&today),
                    "rows": roster.rows.iter().map(|r| serde_json::json!({
                        "alias": r.alias,
                        "config_dir": r.config_dir,
                        "harness": r.harness,
                        "measured_through": r.measured_through,
                        "status": r.status,
                        "word": r.word().text(),
                        "ended": r.ended(&today),
                        "record": r.raw,
                    })).collect::<Vec<serde_json::Value>>(),
                }),
                Err(cause) => serde_json::json!({"read": false, "cause": cause}),
            })
        }
        LaneOp::Pick {
            target,
            harness,
            native_model,
            lane,
            projected,
            exclude,
            replaces,
            max_pct,
            min_headroom_pct,
            binding_floor,
        } => {
            settings.accounts_now()?;
            let request = agent_runtime::accounts::PickRequest {
                harness: agent_runtime::harness::Harness::named(&harness)?,
                model: native_model,
                exclude,
                for_overseer: false,
                lane,
                projected,
                max_pct,
                min_headroom_pct,
                binding_floor,
                provider_key: None,
                opens_here: false,
            };
            Ok(ops::accounts::pick_fleet(
                &settings,
                &target_path(&target, &settings),
                &host,
                None,
                replaces.as_deref(),
                &request,
                agent_runtime::accounts::Naming::Person,
                now,
            )
            .reply())
        }
        LaneOp::Walk {
            target,
            lane,
            exclude,
            replaces,
            max_pct,
            min_headroom_pct,
            source_harness,
            source_flags,
            caller_harness,
            caller_lane,
            caller_model,
            caller_effort,
            caller_pick_model,
            caller_keep,
        } => {
            settings.accounts_now()?;
            let request = agent_runtime::accounts::walk::WalkRequest {
                scope: agent_runtime::accounts::walk::Scope::Lane,
                preference: None,
                lane,
                exclude,
                max_pct,
                min_headroom_pct,
                source: source_harness
                    .map(|word| agent_runtime::harness::Harness::named(&word))
                    .transpose()?
                    .map(|harness| agent_runtime::accounts::walk::Source {
                        harness,
                        flags: source_flags
                            .map(|text| text.split_whitespace().map(str::to_owned).collect()),
                    }),
                caller: caller_harness
                    .map(|word| agent_runtime::harness::Harness::named(&word))
                    .transpose()?
                    .map(|harness| agent_runtime::accounts::walk::Caller {
                        harness,
                        lane: caller_lane,
                        model: caller_model,
                        effort: caller_effort,
                        pick_model: caller_pick_model,
                        keep: caller_keep,
                    }),
                // A lane walk keeps nothing unmeasured: only an overseer's
                // walk takes an account nothing measured.
                keep_unmeasured: false,
            };
            Ok(ops::accounts::walk(
                &settings,
                &target_path(&target, &settings),
                &host,
                replaces.as_deref(),
                &request,
                now,
            )?
            .reply())
        }
        LaneOp::WorkerToken { .. } => unreachable!("lane reads the worker token before settings"),
    }
}

/// `lane worker-token`: the token for the checkout `project`, with the
/// caller's private-file selection and home.
fn lane_worker_token(project: &Path) -> Result<serde_json::Value> {
    let named = std::env::var_os(agent_runtime::settings::ENV_FILE_KEY);
    let named = named
        .as_deref()
        .map(|named| {
            named.to_str().ok_or_else(|| {
                agent_runtime::Error::refused(
                    "private-env-path",
                    &[("path", &named.to_string_lossy())],
                )
            })
        })
        .transpose()?;
    let home = std::env::var(agent_runtime::settings::HOME_KEY).ok();
    let token = effects::hosted_worker_token(project, named, home.as_deref())?;
    Ok(serde_json::json!({ "token": token }))
}

/// The baseline row kind holding each intent the reconcile last refused,
/// by its refusal key.
const RECONCILE_REFUSED: &str = "reconcile-refused";

/// What the reconcile duty publishes of its report: a line per open intent it
/// could not complete or mark, printed when the refusal is new or its key
/// changed and cleared when the intent is no longer refused,; a line per owed
/// session send no kept receipt settles, keyed the same way by item and cause;
/// and a line per owed notice sent whose mark the store refused. A deferral to
/// a live or unreadable owner is a reconciled outcome, not a refusal, and
/// prints nothing.
fn reconcile_lines(run: &effects::ReconcileRun, baseline: &watch::Baseline) -> watch::Produced {
    let mut produced = watch::Produced::default();
    for refused in &run.refused {
        if baseline.get(RECONCILE_REFUSED, &refused.intent) != Some(refused.refusal.as_str()) {
            produced.events.push(watch::Event::ReconcileRefused {
                intent: refused.intent.clone(),
                refusal: refused.refusal.clone(),
            });
            produced.changes.push(watch::Change::Set {
                kind: RECONCILE_REFUSED.to_owned(),
                identity: refused.intent.clone(),
                value: refused.refusal.clone(),
            });
        }
    }
    for intent in baseline.identities(RECONCILE_REFUSED) {
        if !run.refused.iter().any(|r| r.intent == intent) {
            produced.changes.push(watch::Change::Clear {
                kind: RECONCILE_REFUSED.to_owned(),
                identity: intent,
            });
        }
    }
    // The baseline row kind holding each lane whose session send stands owed
    // with no receipt to settle it, by the settle's cause word; the line
    // prints once per cause.
    const DIRECTIVE_SEND_UNSETTLED: &str = "directive-send-unsettled";
    let unsettled = &run.directive_sends.sends_unsettled;
    for send in unsettled {
        if baseline.get(DIRECTIVE_SEND_UNSETTLED, &send.item) != Some(send.cause.as_str()) {
            produced.events.push(watch::Event::DirectiveSendUnsettled {
                item: send.item.clone(),
                cause: send.cause.clone(),
            });
            produced.changes.push(watch::Change::Set {
                kind: DIRECTIVE_SEND_UNSETTLED.to_owned(),
                identity: send.item.clone(),
                value: send.cause.clone(),
            });
        }
    }
    for item in baseline.identities(DIRECTIVE_SEND_UNSETTLED) {
        if !unsettled.iter().any(|s| s.item == item) {
            produced.changes.push(watch::Change::Clear {
                kind: DIRECTIVE_SEND_UNSETTLED.to_owned(),
                identity: item,
            });
        }
    }
    for notice in &run.notices_unmarked {
        produced.events.push(watch::Event::NoticeUnmarked {
            intent: notice.intent.clone(),
            cause: notice.refusal.clone(),
        });
    }
    produced
}

/// The lock policy for the host whose `PATH` is `path_var`: the wait, and the
/// mutex wherever `flock(1)` is not on that path. The one lookup of the lock
/// tool, which decides the locking every write of this process takes.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one lookup of the lock tool"
)]
fn host_locking(path_var: Option<&OsStr>) -> Locking {
    Locking {
        wait: agent_runtime::record::Wait::DEFAULT,
        mkdir_mutex: !agent_runtime::record::flock_on_path(path_var),
    }
}

/// The `state inspect` verb's one call of the inspection; the compiler
/// boundary names it, so this is its one caller.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one call of the state inspection"
)]
fn inspect_state(path: &Path) -> Result<state::Inspection> {
    state::inspect(path)
}

/// The `state init` verb's one call of the creation; the compiler boundary
/// names it, so this is its one caller.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one call of the state file's creation"
)]
fn init_state(path: &Path, fields: &state::InitFields) -> Result<state::Initialized> {
    state::init(path, fields)
}

/// An act the overseer's own route performs for a lane, left by a confined
/// lane's process, which the wrapper marks and whose grants the act's locks
/// and writes lie outside: its line, exit 0, before any lock or write. An
/// unconfined caller, the overseer or a lane run with no wrapper, goes on.
fn step_aside(act: &str) {
    if confine::confined() {
        left_to_overseer(act);
    }
}

fn left_to_overseer(act: &str) -> ! {
    let _ = writeln!(
        std::io::stdout().lock(),
        "{act}: left cause=confined owner=overseer"
    );
    std::process::exit(0);
}

/// The `state remove` verb: the item's close-out, then, where no fleet
/// state stands to run a watch, one retention pass over the directory. A
/// relative `--archive` path is the caller's working directory's.
fn remove_item(
    settings: &Settings,
    item: &str,
    archive: &[PathBuf],
    locking: Locking,
    now: u64,
    close: orch_runtime::archive::CloseOutDelivery,
) -> Result<serde_json::Value> {
    let project = &settings.roots.project;
    let cwd = std::env::current_dir()
        .map_err(|e| Error::Runtime(agent_runtime::Error::io("cwd", Path::new("."), e)))?;
    let archive: Vec<PathBuf> = archive.iter().map(|path| cwd.join(path)).collect();
    // The retention pass this verb runs where no fleet state stands reads
    // its days before anything is removed: a refusal after the removal
    // would answer refused over files already gone.
    if std::fs::metadata(record::fleet_path(&settings.state_dir)).is_err() {
        settings.retention_days.get()?;
    }
    let closed = orch_runtime::archive::close_out(
        &settings.archive_root,
        project,
        &settings.state_dir,
        item,
        &archive,
        locking,
        close,
    )?;
    let fleet = record::fleet_path(&settings.state_dir);
    let fleet_stands = match std::fs::metadata(&fleet) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::Runtime(agent_runtime::Error::io("read", &fleet, e))),
    };
    let dir_stands = std::fs::metadata(&settings.state_dir).is_ok();
    let pruned = if fleet_stands || !dir_stands {
        serde_json::Value::Null
    } else {
        let pruned =
            watch::retention::pass(&fleet, &watch::Paths::of(&fleet)?, settings, locking, now)?;
        serde_json::json!({
            "paths": pruned.paths,
            "kept": pruned.archive,
            "unlocked": pruned.unlocked,
        })
    };
    Ok(serde_json::json!({
        "removed": closed.removed,
        "kept": closed.archive,
        "pruned": pruned,
    }))
}

/// The `state` verbs: a workflow's reads and writes of a record through the
/// store module, under the settings resolved once per process.
fn state_verb(op: StateOp, flags: &Flags, locking: Locking) -> Result<serde_json::Value> {
    use agent_runtime::controller::model::Place;
    use orch_runtime::ops::store::{self, Cap, CapSource, LogReader, StopMode, Write};
    let settings = resolve_settings(flags)?;
    let store_settings = &settings.store;
    let path_of = |target: &Target| target_path(target, &settings);
    let write = |target: &Target, write: Write| -> Result<serde_json::Value> {
        let env = Env::system()?;
        store::run_write(&path_of(target), locking, store_settings, &env, &write)
    };
    let item_target = |item: String| Target {
        file: None,
        item: Some(item),
        fleet: false,
    };
    match op {
        StateOp::ApprovedTriage { item } => {
            let scope = orch_runtime::ops::boxes::approved_checklist(&settings, &item).map_err(
                |cause| {
                    Error::from(agent_runtime::Error::refused(
                        "approved-triage-checklist-unread",
                        &[("item", &item), ("cause", &cause)],
                    ))
                },
            )?;
            Ok(serde_json::json!({"item": item, "approval": scope}))
        }
        StateOp::Inspect {
            target,
            start_controller_pane,
            server,
            socket,
        } => {
            let path = path_of(&target);
            if let (Some(pane), Some(server), Some(socket)) =
                (start_controller_pane, server, socket)
            {
                return state::inspect_start(&path, &store::read(&path)?, server, &socket, &pane);
            }
            Ok(serde_json::to_value(inspect_state(&path)?)?)
        }
        StateOp::Init {
            target,
            agent,
            worktree,
            branch,
            qa_labels,
            sub_issues,
        } => {
            let fields = state::InitFields {
                agent: agent.unwrap_or_default(),
                worktree: worktree.unwrap_or_default(),
                branch: branch.unwrap_or_default(),
                qa_labels: parse_array(qa_labels.as_deref())?,
                sub_issues: parse_array(sub_issues.as_deref())?,
            };
            Ok(serde_json::to_value(init_state(
                &path_of(&target),
                &fields,
            )?)?)
        }
        StateOp::Get {
            target,
            pointer,
            view,
            standing_id,
        } => {
            let path = path_of(&target);
            let doc = store::read(&path)?;
            if let Some(view) = view {
                return Ok(serde_json::json!({"value": store::fleet_view(&path, &doc, view)?}));
            }
            if let Some(id) = standing_id {
                return Ok(serde_json::json!({"value": store::standing_rows(&path, &doc, &id)?}));
            }
            let pointer = pointer.unwrap_or_default();
            let value = store::get(&doc, &pointer)?;
            Ok(serde_json::json!({"pointer": pointer, "value": value}))
        }
        StateOp::Exists { target } => store::exists(&path_of(&target), &target_key(&target)),
        StateOp::Path { target } => Ok(serde_json::json!({
            "issue_id": target_key(&target),
            "path": path_of(&target).display().to_string(),
        })),
        StateOp::Set { target, pairs } => write(
            &target,
            paired(pairs, |pointer, value| Write::Set { pointer, value })?,
        ),
        StateOp::SetFile {
            target,
            pointer,
            source,
        } => write(
            &target,
            Write::SetFile {
                pointer,
                file: source,
            },
        ),
        StateOp::Append { target, pairs } => write(
            &target,
            paired(pairs, |pointer, value| Write::Append { pointer, value })?,
        ),
        StateOp::Upsert {
            target,
            pointer,
            key,
            source,
        } => write(
            &target,
            Write::Upsert {
                pointer,
                key,
                file: source,
            },
        ),
        StateOp::Bucket {
            item,
            into,
            drop,
            element,
            fields,
            source,
        } => {
            let fields = fields
                .iter()
                .map(|field| match field.split_once('=') {
                    Some((name, value)) if !name.is_empty() => {
                        Ok((name.to_owned(), value.to_owned()))
                    }
                    _ => Err(
                        agent_runtime::Error::refused("bucket-field", &[("field", field)]).into(),
                    ),
                })
                .collect::<Result<Vec<_>>>()?;
            write(
                &item_target(item),
                Write::Bucket(store::Bucket {
                    into,
                    drop,
                    file: source,
                    element,
                    fields,
                }),
            )
        }
        StateOp::CloseAll { target, pointer } => write(&target, Write::CloseAll { pointer }),
        StateOp::ModelCheck { op } => match op {
            ModelCheckOp::Slot {
                item,
                session,
                cause,
                observed,
            } => write(
                &item_target(item),
                Write::ModelSlot {
                    session,
                    cause,
                    observed,
                },
            ),
            ModelCheckOp::Record {
                target,
                lane,
                fields,
            } => {
                let place = match (target.fleet, lane) {
                    (false, _) => Place::Item,
                    (true, Some(lane)) => Place::Lane(lane),
                    (true, None) => Place::Controller,
                };
                write(
                    &target,
                    Write::ModelCheck(store::ModelCheck {
                        place,
                        check: agent_runtime::controller::model::Check {
                            session: fields.session,
                            outcome: fields.outcome,
                            cause: fields.cause,
                            launched: fields.launched,
                            observed: fields.observed,
                        },
                        expected: fields.expected,
                    }),
                )
            }
            ModelCheckOp::Reset {
                target,
                lane,
                session,
                expected,
            } => write(
                &target,
                Write::ModelReset {
                    lane,
                    session,
                    expected,
                },
            ),
            ModelCheckOp::Start {
                target,
                lane,
                session,
            } => {
                let place = match (target.fleet, lane) {
                    (false, _) => Place::Item,
                    (true, Some(lane)) => Place::Lane(lane),
                    (true, None) => Place::Controller,
                };
                write(&target, Write::ModelStart { place, session })
            }
        },
        StateOp::Heal {
            target,
            server,
            pane,
            start,
            harness,
            home,
            session,
        } => write(
            &target,
            Write::Heal(agent_runtime::controller::heal::Heal {
                server,
                pane,
                start,
                harness,
                home,
                session,
            }),
        ),
        StateOp::AppendFile {
            target,
            pointer,
            source,
            unique,
        } => write(
            &target,
            Write::AppendFile {
                pointer,
                file: source,
                unique,
            },
        ),
        StateOp::Merge {
            target,
            lane,
            source,
        } => write(&target, Write::LaneMerge { lane, file: source }),
        StateOp::Increment { target, pointer } => write(&target, Write::Increment { pointer }),
        StateOp::SetNow { target, pointer } => {
            let now = Env::system()?.now_secs;
            write(
                &target,
                Write::Set {
                    pointer,
                    value: serde_json::Value::from(now),
                },
            )
        }
        StateOp::SetGitHead {
            target,
            pointer,
            worktree,
        } => {
            let head = store::git_head(worktree.as_deref().unwrap_or(Path::new(".")))?;
            write(
                &target,
                Write::Set {
                    pointer,
                    value: serde_json::Value::String(head),
                },
            )
        }
        StateOp::Cap {
            setting,
            item,
            count,
        } => {
            let cap = Cap::parse(&setting)?;
            let path = state::item_path(&settings.state_dir, item.as_deref().unwrap_or_default());
            let doc = item.as_ref().map(|_| store::read(&path)).transpose()?;
            let source = match (&doc, count) {
                (Some(doc), _) => CapSource::Item(doc),
                (None, Some(count)) => CapSource::Count(count),
                (None, None) => CapSource::Bare,
            };
            store::cap(&path, store_settings, cap, &source)
        }
        StateOp::HeadBudget {
            op: HeadBudgetOp::Take { item, kind, head },
        } => write(&item_target(item), Write::HeadBudget { kind, head }),
        StateOp::HeadBudget {
            op: HeadBudgetOp::Reset { item, kind },
        } => write(&item_target(item), Write::HeadBudgetReset { kind }),
        StateOp::PostPrStop { op } => {
            let (mode, fields) = match op {
                StopOp::Record(fields) => (StopMode::Record, fields),
                StopOp::RecordIfEmpty(fields) => (StopMode::RecordIfEmpty, fields),
                StopOp::Clear { item } => {
                    return write(&item_target(item), Write::PostPrStopClear);
                }
            };
            let env = Env::system()?;
            let path = state::item_path(&settings.state_dir, &fields.item);
            let write = Write::PostPrStop {
                mode,
                name: fields.name,
                gate: fields.gate,
                remaining: fields.remaining,
            };
            store::post_pr_stop(
                &path,
                locking,
                store_settings,
                &env,
                &write,
                &fields.comment_file,
            )
        }
        StateOp::Log { op } => match op {
            LogOp::Takeover { target } => {
                let doc = store::read_if_standing(&path_of(&target))?;
                let rows = store::log_rows(doc.as_ref(), store_settings, LogReader::Takeover)?;
                Ok(serde_json::json!({"rows": rows}))
            }
            LogOp::Audit { target } => {
                let doc = store::read(&path_of(&target))?;
                let rows = store::log_rows(Some(&doc), store_settings, LogReader::Audit)?;
                Ok(serde_json::json!({"rows": rows}))
            }
            LogOp::Append { target, source } => write(&target, Write::LogAppend { file: source }),
        },
        StateOp::Standing { op } => match op {
            StandingOp::Add { target, source } => {
                write(&target, Write::StandingAdd { file: source })
            }
            StandingOp::Lift { target, source } => {
                write(&target, Write::StandingLift { file: source })
            }
            StandingOp::Expire { fleet } => write(
                &Target {
                    file: None,
                    item: None,
                    fleet,
                },
                Write::StandingExpire,
            ),
        },
        StateOp::CloseOutDelivery {
            repo,
            branch,
            pulls,
        } => watch::github::close_out_delivery(&settings.roots.project, &repo, &branch, &pulls),
        StateOp::Remove {
            item,
            archive,
            merged,
        } => {
            let env = Env::system()?;
            let delivery = merged
                .as_deref()
                .map(watch::github::parse_close_out_delivery)
                .transpose()?;
            let attempt = std::env::var(state::LANE_ATTEMPT_ENV).ok().filter(|id| {
                id.strip_prefix("launch-session:")
                    .and_then(|id| id.split_once(':'))
                    .is_some_and(|(target, nonce)| target == item && !nonce.is_empty())
            });
            let close = orch_runtime::archive::CloseOutDelivery::new(
                env.now_secs,
                delivery,
                attempt,
                settings.worktree_cli.clone(),
            );
            if confine::confined() {
                close.stamp_confined(
                    &settings.roots.project,
                    &state::item_path(&settings.state_dir, &item),
                    &item,
                    locking,
                )?;
                left_to_overseer("state-remove");
            }
            remove_item(&settings, &item, &archive, locking, env.now_secs, close)
        }
        StateOp::NewLocalKey => {
            let key = store::local_key(&Env::system()?, std::process::id());
            Ok(serde_json::json!({"key": key}))
        }
        StateOp::NewRoundId { target, pointer } => {
            let token = Env::system()?.round_id();
            write(
                &target,
                Write::Set {
                    pointer,
                    value: serde_json::Value::String(token),
                },
            )
        }
        StateOp::ProgressReportPath { succession } => {
            let now = Env::system()?.now_secs;
            let path =
                store::progress_report_path(&store_settings.progress_report_dir, now, succession)?;
            Ok(serde_json::json!({"path": path.display().to_string()}))
        }
        StateOp::HandoffStanding { item, worktree } => {
            let root = handoff_root(&settings, flags, worktree.as_deref());
            store::handoff_standing(&settings.state_dir, &item, root.as_deref())
        }
        StateOp::HandoffResume { item, worktree } => {
            handoff_resume(&settings, flags, locking, &item, worktree.as_deref())
        }
        StateOp::Findings {
            op: FindingsOp::Query { item, file },
        } => {
            let doc = store::read(&state::item_path(&settings.state_dir, &item))?;
            let requests = file.as_deref().map(store::finding_requests).transpose()?;
            store::findings_query(&doc, requests)
        }
        StateOp::Findings {
            op: FindingsOp::Record { item, file },
        } => {
            let env = Env::system()?;
            let path = state::item_path(&settings.state_dir, &item);
            store::findings_record(&path, locking, store_settings, &env, &file)
        }
    }
}

/// The writes POINTER VALUE pairs name, each value judged as `set` judges
/// it: one write for one pair, else every pair in one transition.
fn paired(
    pairs: Vec<String>,
    each: impl Fn(String, serde_json::Value) -> orch_runtime::ops::store::Write,
) -> Result<orch_runtime::ops::store::Write> {
    use orch_runtime::ops::store::{self, Write};
    if !pairs.len().is_multiple_of(2) {
        return Err(agent_runtime::Error::refused(
            "pair-unmatched",
            &[("pointer", &pairs[pairs.len() - 1])],
        )
        .into());
    }
    let mut writes = Vec::with_capacity(pairs.len() / 2);
    let mut pairs = pairs.into_iter();
    while let (Some(pointer), Some(value)) = (pairs.next(), pairs.next()) {
        writes.push(each(pointer, store::judge(&value)?));
    }
    Ok(if writes.len() == 1 {
        writes.remove(0)
    } else {
        Write::Many(writes)
    })
}

/// The key a target's record is kept under: the item, `oversee` for the
/// fleet, the item a file's name carries.
fn target_key(target: &Target) -> String {
    if let Some(item) = &target.item {
        return item.clone();
    }
    if target.fleet {
        return "oversee".to_owned();
    }
    target
        .file
        .as_deref()
        .and_then(state::item_of)
        .map(str::to_owned)
        .unwrap_or_default()
}

/// The lane root whose `tmp` is the handoff record's second place: the
/// named worktree, else, with no state directory named either, the linked
/// worktree the caller runs in, whose launch may forbid writing the main
/// checkout.
fn handoff_root(settings: &Settings, flags: &Flags, worktree: Option<&Path>) -> Option<PathBuf> {
    if let Some(root) = worktree {
        return Some(root.to_path_buf());
    }
    if flags.state_dir.is_none() && settings.roots.project != settings.roots.common {
        return Some(settings.roots.project.clone());
    }
    None
}

/// Stamp the handoff record resumed in every place it stands, through the
/// `resume-handoff` transition on each, so no place keeps a spent record
/// standing. A place that could not be read refuses after the standing ones
/// are stamped; none standing refuses.
fn handoff_resume(
    settings: &Settings,
    flags: &Flags,
    locking: Locking,
    item: &str,
    worktree: Option<&Path>,
) -> Result<serde_json::Value> {
    use orch_runtime::ops::store::{self, Write};
    use orch_runtime::watch::lanes::{HandoffReading, handoff_places, handoff_read};
    let root = handoff_root(settings, flags, worktree);
    let mut resumed = Vec::new();
    let mut unread = None;
    for place in handoff_places(&settings.state_dir, item, root.as_deref()) {
        match handoff_read(&place) {
            HandoffReading::Stands { .. } => {
                let env = Env::system()?;
                // The fleet record's handoff is the overseer's own, outside
                // the item transitions; its stamp is the pointer write.
                let resumed_at = if state::Kind::of_path(&place) == state::Kind::Fleet {
                    let write = Write::Set {
                        pointer: "/handoff/resumed_at".to_owned(),
                        value: serde_json::Value::from(env.now_secs),
                    };
                    store::run_write(&place, locking, &settings.store, &env, &write)?;
                    env.now_secs
                } else {
                    let request = Request::ResumeHandoff(ops::ResumeHandoff {});
                    let applied = persist(&place, &request, &env, locking, settings)?;
                    let ops::Report::ResumeHandoff(report) = applied.report else {
                        unreachable!("a resume-handoff request reports its resume")
                    };
                    report.resumed_at
                };
                resumed.push(serde_json::json!({
                    "file": place.display().to_string(),
                    "resumed_at": resumed_at,
                }));
            }
            HandoffReading::Unreadable { path } => {
                unread.get_or_insert(path);
            }
            HandoffReading::None => {}
        }
    }
    if let Some(path) = unread {
        return Err(agent_runtime::Error::refused(
            "handoff-unread",
            &[("state-file", &path.display().to_string())],
        )
        .into());
    }
    if resumed.is_empty() {
        return Err(agent_runtime::Error::refused("handoff-none", &[("issue", item)]).into());
    }
    Ok(serde_json::json!({"resumed": resumed}))
}

/// The `verify-head` request's one call of the verification, which reads
/// GitHub and records the verdict; the compiler boundary names the
/// verification, so this is its one caller.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one call of the verification"
)]
fn verify_head(
    path: &Path,
    r: &ops::VerifyHead,
    env: &Env,
    locking: Locking,
) -> Result<verify::Verified> {
    verify::run(
        path,
        r,
        Path::new("gh"),
        env,
        locking,
        verify::Caller::VerifyHead,
    )
}

/// The settings with the controller record's `server_socket` as the server
/// every effect reaches, over the caller's own `$TMUX`: a restart recovery
/// may run from a pane on any server, and the fleet's panes stand on the
/// recorded one. A record naming none refuses `server-socket-unrecorded`
/// before anything is asked.
fn on_recorded_server(
    mut settings: Settings,
    overseer: Option<&agent_runtime::controller::Overseer>,
) -> Result<Settings> {
    let socket = overseer
        .and_then(agent_runtime::effects::overseer_socket)
        .ok_or_else(|| {
            agent_runtime::Error::refused("server-socket-unrecorded", &[("field", "server_socket")])
        })?;
    settings.reach = Some(agent_runtime::effects::Reach {
        socket: Some(socket),
        ..effects::fleet_mailbox(&settings)
    });
    Ok(settings)
}

/// The recorded controller resumed on its own native session, its launch,
/// server and watch read from the record and the watch's recorded flags;
/// the one outcome line printed and the process ended by its status.
fn resume_controller(
    target: &Target,
    flags: &Flags,
    locking: Locking,
) -> Result<serde_json::Value> {
    use agent_runtime::settings::{Judged, LAUNCH_HOST_KEY, LaunchHost};

    let mut settings = resolve_settings(flags)?;
    let path = target_path(target, &settings);
    let view = agent_runtime::effects::fleet_view(&path)?;
    let launch_host = view
        .controller_reach()?
        .bound_host()
        .unwrap_or(LaunchHost::Tmux);
    settings.engine.launch_host = Judged::of(LAUNCH_HOST_KEY, Ok(launch_host));
    if launch_host == LaunchHost::Herdr {
        settings.reach = Some(effects::watch_reach(&path, &settings)?);
    } else {
        settings = on_recorded_server(settings, view.overseer.as_ref())?;
    }
    let choice = agent_runtime::controller::successor::resumed(&settings.launch, &path)?;
    // The start's companion reach adds the mailbox and server words.
    let recorded = recorded_run_words(&path, &settings)?;
    let words = effects::watch_words(&path, &watch_program(flags)?, &recorded);
    let mut start: StartController = serde_json::from_value(serde_json::json!({
        "controller": choice["successor"],
        "watch": words,
    }))
    .map_err(|e| Error::Request {
        path: PathBuf::from("<resume-controller>"),
        cause: e.to_string(),
    })?;
    // The base follows as the start's own pre-launch step, which its effect
    // runs only once it judges the predecessor gone: a start that never
    // reaches the step, ended before that judgment or reconciled from an
    // earlier open one, leaves the checkout unmoved. An unattended
    // restart must not leave the overseer down, so a follow that refuses
    // is reported and the start goes on.
    let base = Arc::new(Mutex::new(Some("sync-base-not-run".to_owned())));
    start.pre_launch = PreLaunch::new({
        let base = Arc::clone(&base);
        let project = settings.roots.project.clone();
        move || {
            let unfollowed = effects::follow_base(&project, "resume-controller")
                .err()
                .map(|reason| format!("sync-base-{reason}"));
            *base.lock().unwrap_or_else(PoisonError::into_inner) = unfollowed;
        }
    });
    let admitted = admitted(&path, Request::StartController(Box::new(start)), &settings)?;
    let applied = applied_live(&path, admitted, &settings, locking);
    let base = base.lock().unwrap_or_else(PoisonError::into_inner).take();
    let base_word = base
        .as_deref()
        .map_or_else(String::new, |key| format!(" base={key}"));
    let settled = match applied {
        Ok(settled) => settled,
        Err(Error::Persisted { intent, error }) => answered(
            true,
            &format!(
                "controller-resume-unconfirmed intent={intent}{base_word} {}",
                refusal_words(&error)
            ),
            agent_runtime::effects::UNCONFIRMED_EXIT,
        ),
        Err(e) => return Err(e),
    };
    let intent = settled.intent();
    match settled.status() {
        0 => {
            let overseer = agent_runtime::effects::read_overseer(&path)?;
            let text = |key: &str| {
                overseer
                    .extra
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("-")
                    .to_owned()
            };
            let (lead, status) = match &base {
                Some(key) => (key.as_str(), BASE_UNFOLLOWED_EXIT),
                None => ("controller-resumed", 0),
            };
            answered(
                true,
                &format!(
                    "{lead} intent={} generation={} pane={} session={} socket={}",
                    intent.id,
                    overseer
                        .generation
                        .map_or("-".to_owned(), |g| g.to_string()),
                    text("pane"),
                    overseer.session_id.as_deref().unwrap_or("-"),
                    text("server_socket"),
                ),
                status,
            )
        }
        3 => answered(
            true,
            &format!(
                "controller-resume-failed intent={}{base_word} {}",
                intent.id,
                observed(intent)
            ),
            3,
        ),
        status => answered(
            true,
            &format!(
                "controller-resume-unconfirmed intent={}{base_word}",
                intent.id
            ),
            status,
        ),
    }
}

/// A resumed controller's exit where its checkout did not follow: a
/// nonzero answer apart from a refusal's 1, a failed start's 3 and an
/// unconfirmed one's 75, so a caller that reads only a failed call's line
/// still reads the sync's key.
const BASE_UNFOLLOWED_EXIT: i32 = 4;

/// A request the command composed itself, admitted as `op` admits a
/// request file before its transition, with the brief it opens on held
/// for its intent.
struct Admitted {
    request: Request,
    held_brief: Option<ops::successor::HeldBrief>,
}

fn admitted(path: &Path, mut request: Request, settings: &Settings) -> Result<Admitted> {
    ops::target_kind(path, &request)?;
    let held_brief = prepared(&mut request, path, settings)?;
    Ok(Admitted {
        request,
        held_brief,
    })
}

/// An admitted request applied as `op --effect-exit` applies it: the
/// intent its live effect settled as.
fn applied_live(
    path: &Path,
    admitted: Admitted,
    settings: &Settings,
    locking: Locking,
) -> Result<controller_run::Settled> {
    let env = Env::system()?;
    let Admitted {
        request,
        held_brief,
    } = admitted;
    let answer = applied_effect(path, &request, held_brief, settings, &env, locking, true)?;
    let Some(settled) = answer.settled else {
        unreachable!("a start, close or launch runs its live effect and settles it")
    };
    Ok(settled)
}

/// The local lane `item` relaunched on its recorded server: both requests
/// composed and admitted, and the tmux
/// server and session the launch opens on resolved, before the close, so
/// every refusal at exit 1 leaves the lane as it stood; then the close,
/// and only after a confirmed close the launch. A lane an earlier
/// relaunch's close left stopped takes the launch alone, its server and
/// session resolved by that launch, so every line, a refusal there
/// included, names that close. Every answer after the close names its outcome, the line
/// printed and the process ended by its status.
fn relaunch_lane(
    path: &Path,
    item: &str,
    mut settings: Settings,
    host: &ops::Host,
    now: u64,
    locking: Locking,
) -> Result<serde_json::Value> {
    effects::relaunch::require_controller_socket(&settings, path)?;
    let relaunch = effects::relaunch::composed(&settings, path, item, host, now)?;
    let close = match relaunch.close {
        effects::relaunch::Close::Request(request) => {
            let close = admitted(path, read_request(&request)?, &settings)?;
            Retire::Send(Box::new(close))
        }
        effects::relaunch::Close::Confirmed(id) => Retire::Sent(id),
    };
    let launch = admitted(path, read_request(&relaunch.launch)?, &settings)?;
    let (close_id, preflight) = match close {
        Retire::Send(close) => {
            let preflight = ops::preflight_local_copilot(path, &launch.request, &settings)?;
            let server =
                effects::relaunch::launch_server(&settings, path, item, &launch.request, locking)?;
            let mut close_settings = settings.clone();
            close_settings.reach = Some(agent_runtime::effects::Reach {
                socket: Some(server.socket.clone()),
                ..effects::fleet_mailbox(&settings)
            });
            let id = relaunch_closed(path, item, *close, &close_settings, locking)?;
            settings.lane_relaunch = Some(effects::relaunch::LaunchReach::Preflight(server));
            (id, preflight)
        }
        // The lane is already closed: the launch resolves its own server and
        // session, so a refusal there is a failed launch naming that close.
        Retire::Sent(id) => {
            settings.lane_relaunch = Some(effects::relaunch::LaunchReach::AfterClose);
            (id, None)
        }
    };
    // The lane is closed: a refusal of its launch from here on is a failed
    // launch, never an exit 1 that reads as nothing done.
    let launched = match relaunch_live(path, launch, &settings, locking, preflight.as_ref()) {
        Ok(launched) => launched,
        Err(Error::Persisted { intent, error }) => answered(
            false,
            &format!(
                "orch-runtime: launch-unconfirmed item={item} intent={intent} close={close_id} {}",
                refusal_words(&error)
            ),
            agent_runtime::effects::UNCONFIRMED_EXIT,
        ),
        Err(e) => answered(
            false,
            &format!(
                "orch-runtime: launch-failed item={item} close={close_id} {}",
                refusal_words(&e)
            ),
            3,
        ),
    };
    let intent = launched.intent();
    match launched.status() {
        0 => {
            let route = intent
                .observation
                .as_ref()
                .and_then(|o| o.get("route"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            let account = relaunch.account.as_deref().unwrap_or("-");
            answered(
                true,
                &format!("resumed item={item} route={route} account={account}"),
                0,
            )
        }
        3 => answered(
            false,
            &format!(
                "orch-runtime: launch-failed item={item} intent={} close={close_id} {}",
                intent.id,
                observed(intent)
            ),
            3,
        ),
        status => answered(
            false,
            &format!(
                "orch-runtime: launch-unconfirmed item={item} intent={} close={close_id}",
                intent.id
            ),
            status,
        ),
    }
}

/// Run a fresh local Copilot replacement with the evidence already read
/// before its close. A relaunch has no detached launch job to wait for.
#[allow(
    clippy::disallowed_methods,
    reason = "the relaunch command commits the replacement with the capability read before it closed the predecessor"
)]
fn relaunch_live(
    path: &Path,
    launch: Admitted,
    settings: &Settings,
    locking: Locking,
    preflight: Option<&confine::CopilotLaunch>,
) -> Result<controller_run::Settled> {
    let Some(copilot) = preflight else {
        return applied_live(path, launch, settings, locking);
    };
    let env = Env::system()?;
    let Admitted {
        request,
        held_brief,
    } = launch;
    effects::send_owed_notices(path, &request, settings, &env, locking, &SystemClock)?;
    let host = kernel_host(settings);
    let applied = ops::apply_preflighted_launch(path, &request, &env, locking, &host, copilot)?;
    let effected = || -> Result<_> {
        if let Some(held) = &held_brief {
            held.write()?;
        }
        let Some(effects::Effected::Recorded(outcome)) = effects::run(
            path,
            &request,
            &applied.report,
            settings,
            &env,
            locking,
            &SystemClock,
        )?
        else {
            unreachable!("a local replacement settles its live launch effect")
        };
        let ops::Report::RecordOutcome(outcome) = outcome.report else {
            unreachable!("record-outcome returns its own report")
        };
        Ok(controller_run::Settled::Recorded(outcome.intent))
    };
    effected().map_err(|error| match effects::persisted_intent(&applied.report) {
        Some(intent) => Error::Persisted {
            intent: intent.to_owned(),
            error: Box::new(error),
        },
        None => error,
    })
}

/// A relaunch's close: one to send before its launch, or the confirmed
/// close, by its intent id, that already left the lane stopped.
enum Retire {
    Send(Box<Admitted>),
    Sent(String),
}

/// The relaunch's close applied, its intent id once confirmed. A close that
/// failed or stays open ends the process on its line, with nothing launched.
fn relaunch_closed(
    path: &Path,
    item: &str,
    close: Admitted,
    settings: &Settings,
    locking: Locking,
) -> Result<String> {
    let closed = match applied_live(path, close, settings, locking) {
        Ok(closed) => closed,
        Err(Error::Persisted { intent, error }) => answered(
            false,
            &format!(
                "orch-runtime: close-unconfirmed item={item} intent={intent} {}",
                refusal_words(&error)
            ),
            agent_runtime::effects::UNCONFIRMED_EXIT,
        ),
        Err(e) => return Err(e),
    };
    let close_id = &closed.intent().id;
    match closed.status() {
        0 => Ok(close_id.clone()),
        3 => answered(
            false,
            &format!(
                "orch-runtime: close-failed item={item} intent={close_id} {}",
                observed(closed.intent())
            ),
            3,
        ),
        status => answered(
            false,
            &format!("orch-runtime: close-unconfirmed item={item} intent={close_id}"),
            status,
        ),
    }
}

/// A refusal's key and fields, as the keyed line spells them after the
/// program's name.
fn refusal_words(error: &Error) -> String {
    let line = protocol::diagnostic_line(error);
    let words = line.strip_prefix("orch-runtime: ").unwrap_or(&line);
    format!("refusal={words}")
}

/// The observation's `note=` and `cause=` of a settled intent, `-` where it
/// names none, the text that may hold spaces last. A lane's observation
/// keeps a refusal's key as its `cause` and the refusal's own cause as
/// `detail`, which follows; a controller's keeps the key as `note` and the
/// refusal's own cause under `fields`, read where no `cause` stands.
fn observed(intent: &agent_runtime::intent::Intent) -> String {
    let observation = intent.observation.as_ref();
    let field = |key: &str| observation.and_then(|o| o.get(key));
    let text = |value: Option<&serde_json::Value>| {
        value
            .and_then(serde_json::Value::as_str)
            .unwrap_or("-")
            .to_owned()
    };
    let note = text(field("note"));
    match field("detail") {
        Some(detail) => format!(
            "note={note} cause={} detail={}",
            text(field("cause")),
            text(Some(detail))
        ),
        None => {
            let cause = field("cause").or_else(|| field("fields")?.get("cause"));
            format!("note={note} cause={}", text(cause))
        }
    }
}

/// Print `line`, on stdout or stderr, and end the process with `status`.
fn answered(stdout: bool, line: &str, status: i32) -> ! {
    let _ = if stdout {
        writeln!(std::io::stdout().lock(), "{line}")
    } else {
        writeln!(std::io::stderr().lock(), "{line}")
    };
    std::process::exit(status)
}

/// Before other requests take their own routes, give a start its handoff,
/// brief and watch reach, and admit the request against settings. Fleet
/// dispatch prepares transfers once it knows whether they are fresh.
fn prepared(
    request: &mut Request,
    path: &Path,
    settings: &Settings,
) -> Result<Option<ops::successor::HeldBrief>> {
    // Fleet dispatch prepares a fresh transfer only after resolving a
    // recorded one. A replay never needs a new brief or launch admission.
    if matches!(request, Request::RequestTransfer(_)) {
        return Ok(None);
    }
    let held_brief = ops::successor::overseer_defaults(request, path)?;
    effects::companion_reach(path, request, settings)?;
    ops::admit(request, settings)?;
    Ok(held_brief)
}

/// What `op` answers for a request past its own routes: the reply, and the
/// intent its live effect settled as where the caller waits for it.
struct OpAnswer {
    reply: serde_json::Value,
    settled: Option<controller_run::Settled>,
}

/// A request past its own routes, applied as `op` applies it: the notices
/// earlier outcomes still owe sent first (a round's reconcile also sends the
/// end notices its closed runs owe), the request's transition persisted,
/// then the live effect its intent names run and its outcome recorded.
/// Under `effect_exit`, a job's outcome is waited for and the intent read
/// last is the answer's `settled`. Every refusal after the transition names
/// the persisted intent, which stands for the reconcile, so no caller reads
/// it as nothing done.
fn applied_effect(
    path: &Path,
    request: &Request,
    held_brief: Option<ops::successor::HeldBrief>,
    settings: &Settings,
    env: &Env,
    locking: Locking,
    effect_exit: bool,
) -> Result<OpAnswer> {
    let notice_reach =
        matches!(request, Request::ReconcileRound(_)).then(|| effects::fleet_mailbox(settings));
    if let Some(reach) = &notice_reach {
        orch_runtime::validate::run::deliver_owed(settings, reach, path, env, locking)?;
    }
    // A transfer's fresh admission is inside persist. Its refusal must
    // precede notice delivery as well as new transfer effects.
    let notices_unmarked = if matches!(request, Request::RequestTransfer(_)) {
        None
    } else {
        Some(effects::send_owed_notices(
            path,
            request,
            settings,
            env,
            locking,
            &SystemClock,
        )?)
    };
    let applied = persist(path, request, env, locking, settings)?;
    let persisted = effects::persisted_intent(&applied.report).map(str::to_owned);
    let effected = || -> Result<OpAnswer> {
        let notices_unmarked = match notices_unmarked {
            Some(notices) => notices,
            None => {
                effects::send_owed_notices(path, request, settings, env, locking, &SystemClock)?
            }
        };
        if let Some(held) = &held_brief {
            held.write()?;
        }
        // The reconcile may have closed a runtime-started run and written its
        // end notice owed in that same transition; the owed walk runs after it
        // as well as before, so that notice is sent in this call.
        if let Some(reach) = &notice_reach {
            orch_runtime::validate::run::deliver_owed(settings, reach, path, env, locking)?;
        }
        let hosted = effects::start_hosted_launch(
            path,
            request,
            &applied.report,
            settings,
            env,
            locking,
            &SystemClock,
        )?;
        let outcome = if let Some(hosted) = hosted {
            if let Some(mut stderr) = hosted.stderr {
                let _ = std::io::copy(&mut stderr, &mut std::io::stderr().lock());
            }
            match hosted.reply.result {
                Some(applied) => Some(effects::Effected::Recorded(applied)),
                None => answered(true, &serde_json::to_string(&hosted.reply)?, 1),
            }
        } else {
            effects::run(
                path,
                request,
                &applied.report,
                settings,
                env,
                locking,
                &SystemClock,
            )?
        };
        let Some(outcome) = outcome else {
            return Ok(OpAnswer {
                reply: serde_json::to_value(applied)?,
                settled: None,
            });
        };
        // An admitted request is not its effect: a caller that reads the
        // status alone reads the effect's own outcome.
        let settled = if effect_exit {
            Some(match &outcome {
                effects::Effected::Recorded(applied) => {
                    let ops::Report::RecordOutcome(r) = &applied.report else {
                        unreachable!("record-outcome returns its own report")
                    };
                    controller_run::Settled::Recorded(r.intent.clone())
                }
                effects::Effected::Started(started) => {
                    controller_run::Settled::Job(controller_run::await_job(
                        path,
                        &started.intent,
                        controller_run::job_bound(&settings.engine)?,
                        &SystemClock,
                    )?)
                }
            })
        } else {
            None
        };
        let mut reply = serde_json::json!({
            "persisted": applied,
            "effect": outcome,
        });
        if !notices_unmarked.is_empty() {
            reply["notices_unmarked"] = serde_json::to_value(&notices_unmarked)?;
        }
        if let Some(settled) = &settled {
            reply["settled"] = serde_json::to_value(settled.intent())?;
        }
        Ok(OpAnswer { reply, settled })
    };
    effected().map_err(|error| match persisted {
        Some(intent) => Error::Persisted {
            intent,
            error: Box::new(error),
        },
        None => error,
    })
}

/// The command's one store entry: the request's transition committed, judged
/// against the host facts a lane transition needs, the cap setting, the claim
/// store and the kernel's own reads.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one store entry; every effect that follows runs through the operation handle"
)]
fn persist(
    path: &Path,
    request: &Request,
    env: &Env,
    locking: Locking,
    settings: &Settings,
) -> Result<ops::Applied> {
    let host = kernel_host(settings);
    ops::apply_on(path, request, env, locking, &host)
}

/// The host a fleet transition judges against: the caps a launch judges, the
/// kernel's reads, the programs the admission reads through and the settings
/// the accounts judge reads a launch's account under.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one construction of the kernel host, handed to the store entries alone"
)]
fn kernel_host(settings: &Settings) -> ops::Host<'_> {
    ops::Host::kernel()
        .caps(settings)
        .admitting(ops::Clis {
            tracker: settings.reads.tracker_cli.clone(),
            gh: PathBuf::from("gh"),
            scope_paths: settings.scope_paths_cli.clone(),
            resolver: orch_runtime::repo::resolver(&settings.roots.project),
            scripts: orch_runtime::watch::overseer::scripts_dir(&settings.roots.project),
        })
        .judging(settings)
}

/// The `admit` verb's one store entry: the judgement committed under the
/// launch lock through the one dispatcher.
#[allow(
    clippy::disallowed_methods,
    reason = "the command's one admission store entry; no effect runs after it"
)]
fn admit(
    path: &Path,
    request: &ops::AdmitPaths,
    env: &Env,
    locking: Locking,
    settings: &Settings,
) -> Result<ops::PathsAdmitted> {
    let host = kernel_host(settings);
    let request = ops::Request::AdmitPaths(Box::new(request.clone()));
    let applied = ops::apply_on(path, &request, env, locking, &host)?;
    match applied.report {
        ops::Report::AdmitPaths(admitted) => Ok(*admitted),
        other => unreachable!("an admit-paths request reports its admission, not {other:?}"),
    }
}

/// Exit status of a usage error, clap's convention.
const USAGE_EXIT: i32 = 2;

/// A confined launch re-executes this program for its step outside
/// Bubblewrap, which ends the process. The step makes namespaces, so it
/// runs while the process has its one thread.
#[cfg(target_os = "linux")]
#[allow(
    clippy::disallowed_methods,
    reason = "the native launch entry makes the lane's network and holds the database lock outside Bubblewrap until its child exits"
)]
fn launcher_step() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match agent_runtime::confine::run_with_shared_sqlite(&args) {
        None => {}
        Some(Ok(code)) => std::process::exit(code),
        Some(Err(error)) => {
            let error = Error::from(error);
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{}", protocol::diagnostic_line(&error));
            let _ = writeln!(stderr, "{error}");
            std::process::exit(1);
        }
    }
}

fn main() {
    // The account renewal re-executes this program for its step, apart
    // from the caller's process group.
    if agent_runtime::accounts::renewal_step(std::env::args_os().nth(1).as_deref()) {
        return;
    }
    #[cfg(target_os = "linux")]
    launcher_step();
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            return;
        }
        Err(e) => {
            let _ = writeln!(stderr.lock(), "orch-runtime: usage");
            let _ = writeln!(stderr.lock(), "{e}");
            std::process::exit(USAGE_EXIT);
        }
    };
    match run(cli) {
        Ok(value) => {
            let reply = Reply::ok(value);
            let _ = writeln!(
                stdout.lock(),
                "{}",
                serde_json::to_string(&reply).unwrap_or_default()
            );
        }
        Err(error) => {
            let _ = writeln!(stderr.lock(), "{}", protocol::diagnostic_line(&error));
            let _ = writeln!(stderr.lock(), "{error}");
            let reply: Reply<()> = Reply::refused(&error);
            let _ = writeln!(
                stdout.lock(),
                "{}",
                serde_json::to_string(&reply).unwrap_or_default()
            );
            std::process::exit(1);
        }
    }
}
