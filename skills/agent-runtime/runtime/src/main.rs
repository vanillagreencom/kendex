//! The `agent-runtime` command: the versioned boundary other languages and
//! hosts speak to the library through. Every verb but `session model`
//! (lines of its own) and `copilot-token` (the token alone) prints one JSON
//! reply on stdout; a refusal also
//! prints one keyed line on stderr and exits 1. A
//! usage error prints `agent-runtime: usage` and clap's message on stderr
//! and exits 2, clap's own convention, with no reply: there was no request
//! to answer.

// Every reading, close and stop outcome is matched variant by variant.
#![deny(clippy::wildcard_enum_match_arm)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use clap::error::ErrorKind;
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use agent_runtime::accounts::{self, walk};
use agent_runtime::clock;
use agent_runtime::controller::{self, views::MarkKind};
use agent_runtime::effects::{HerdrOpenedReceipt, HerdrReceipt, write_tmux_launch};
use agent_runtime::error::{Error, Result};
use agent_runtime::harness::{self, Harness};
use agent_runtime::host::{self, Close, PaneFields};
#[cfg(test)]
use agent_runtime::journal;
use agent_runtime::journal::Env;
use agent_runtime::launch::{self, LaunchIntent};
use agent_runtime::observe::{self, ProcessReading, State};
use agent_runtime::process::{self, Identity};
use agent_runtime::protocol::{self, Outcome, Reply};
use agent_runtime::reading::{Reading, Unreadable};
use agent_runtime::record::{self, Expect};
use agent_runtime::rows;
use agent_runtime::session;
use agent_runtime::settings;
use agent_runtime::stop;
use agent_runtime::subagent;
use agent_runtime::trust;

const RECORD_VERSION: u64 = 2;
// scripts/lib/key.sh also reads this declaration. Change it when the
// controller status command, record shape or identity proof is incompatible.
const READ_COMPATIBILITY: &str = "4";

#[derive(Parser)]
#[command(
    name = "agent-runtime",
    version,
    about = "Launch, observe, deliver to and stop one coding-harness session"
)]
struct Cli {
    #[command(subcommand)]
    verb: Verb,
}

#[derive(Subcommand)]
#[allow(
    clippy::large_enum_variant,
    reason = "the parsed command line, built once; `deliver` names a session by its facts in place of a record"
)]
enum Verb {
    /// Print the protocol and crate version.
    Version,
    /// Ask each installed harness its version.
    Probe {
        #[arg(long)]
        harness: Option<String>,
    },
    /// Print the context words Fleet's Ncopilot should add for this home and model.
    ///
    /// The JSON reply's result.words contains ["--context", "long_context"]
    /// if both tiers cost the same, or [] otherwise. If Copilot's model list
    /// cannot be read, exit 1 with copilot_model_list_unavailable and its cause.
    CopilotContextWords {
        /// The absolute path to the Copilot home used for sign-in.
        #[arg(long)]
        home: PathBuf,
        /// The Copilot model id.
        #[arg(long)]
        model: String,
    },
    /// Print the token the Copilot seat's login holds, alone on stdout, for
    /// a confined Copilot launch line to hand the harness as
    /// COPILOT_GITHUB_TOKEN outside the wrapper.
    ///
    /// The token is read from the seat's config.json or its keyring login.
    /// A seat whose login yields none prints `agent-runtime:
    /// copilot-token-unread` with its status and cause on stderr, nothing
    /// on stdout, and exits 1.
    CopilotToken {
        /// The absolute path to the Copilot home whose login is read.
        #[arg(long)]
        home: PathBuf,
    },
    /// Print the settings and question-tool arguments for an unattended launch.
    ///
    /// The JSON reply's result.words is an argv array and result.env is
    /// a map of child environment settings. This query starts no session
    /// and excludes model, account and session options.
    UnattendedWords {
        #[arg(long)]
        harness: String,
        /// Include the settings for a controller rather than a lane.
        #[arg(long)]
        controller: bool,
        /// The launch directory for a hand start. For Pi, include project
        /// approval only when its saved trust decision allows this directory.
        #[arg(long, value_name = "DIR")]
        hand_start: Option<PathBuf>,
        /// The Pi agent directory for a hand start. Use an absolute path or
        /// a path under ~. Defaults to PI_CODING_AGENT_DIR or ~/.pi/agent.
        #[arg(long, requires = "hand_start", value_name = "PI_ROOT")]
        home: Option<PathBuf>,
    },
    /// Open a terminal, start the harness the intent describes and write a launch record.
    /// An intent naming its account and no home runs under the home that
    /// account names, its trust record for the directory written first. A
    /// launch billing a named Claude home (a Claude intent's home or
    /// account, a Pi `pi-claude/` intent's account) signs in as that home
    /// alone: by the token file `AGENT_RUNTIME_ACCOUNT_TOKEN_FILES`
    /// declares for it, else its stored login, the inherited Claude
    /// credentials cleared; a home holding neither refuses
    /// `successor-not-signed-in` before any window opens.
    Launch {
        #[arg(long)]
        intent: PathBuf,
        #[arg(long)]
        record: PathBuf,
        /// The tmux socket; the caller's own, or the default, when omitted.
        #[arg(long)]
        socket: Option<PathBuf>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        window_name: String,
    },
    /// Read the recorded session: pane, process, native identity, state.
    Inspect {
        #[arg(long)]
        record: PathBuf,
    },
    /// Type text into the session's pane, only when the session is
    /// positively idle, and confirm it by a user turn the harness wrote to
    /// its own session file; or press one key into a dialog the session
    /// shows. The session is a launch record, or its facts on the line
    /// (`--harness` with the pane, the server and the session).
    Deliver {
        #[arg(long, conflicts_with = "harness")]
        record: Option<PathBuf>,
        /// The fleet record containing an adopted Herdr controller.
        #[arg(long, requires = "controller_generation", conflicts_with_all = ["harness", "record"])]
        controller_record: Option<PathBuf>,
        /// The controller generation that this delivery targets.
        #[arg(long, requires = "controller_record")]
        controller_generation: Option<u64>,
        /// The adopted binding captured with a wake receipt.
        #[arg(long, requires_all = ["controller_record", "session_id"])]
        controller_binding: Option<String>,
        /// The native transcript lookup captured with a wake receipt.
        #[arg(long, requires = "controller_binding")]
        controller_lookup: Option<String>,
        /// The text to type or match, from a file.
        #[arg(long, conflicts_with = "line")]
        file: Option<PathBuf>,
        /// The text to type or match, as given.
        #[arg(long)]
        line: Option<String>,
        /// The checksum of normalized text for a wake's stored receipt.
        #[arg(long, requires = "no_paste", conflicts_with_all = ["file", "line", "key"])]
        line_digest: Option<u32>,
        /// Press one key (Enter, Up, Down, C-c or a digit), only where the
        /// screen reads a dialog (`asking` or `rate-limit-switch`) and the
        /// pane's foreground is the harness, or the transport's client.
        #[arg(long, conflicts_with_all = ["file", "line", "no_paste", "force"])]
        key: Option<String>,
        /// Bypass the screen check for a tmux probe.
        #[arg(long)]
        force: bool,
        /// The caller read the session's account with room after its reset:
        /// a usage banner on the screen is judged past, every other rung of
        /// the judge kept.
        #[arg(long, requires = "harness")]
        account_room: bool,
        /// The pane holds a transport to a session on another machine whose
        /// harness the caller read running: its foreground is the transport,
        /// so the screen alone is judged, and no file here can confirm a
        /// turn, so a paste answers `pasted`.
        #[arg(
            long,
            requires = "harness",
            conflicts_with_all = ["record", "pid", "home", "session_id", "turns_before", "no_paste", "force"]
        )]
        transport: bool,
        /// The session's harness, with the facts below in place of a record.
        #[arg(long, requires_all = ["socket", "server_pid", "pane", "cwd"])]
        harness: Option<String>,
        /// The harness executable, where it runs from a configured path.
        #[arg(long)]
        program: Option<PathBuf>,
        /// The tmux socket and server pid the pane sits on, and the server's
        /// start where the caller recorded one; without it the server at
        /// the socket stands for the pid alone.
        #[arg(long)]
        socket: Option<PathBuf>,
        #[arg(long)]
        server_pid: Option<u32>,
        #[arg(long)]
        server_start: Option<u64>,
        #[arg(long)]
        pane: Option<String>,
        /// The harness process the session runs as; only that identity is
        /// the harness.
        #[arg(long, requires = "start")]
        pid: Option<u32>,
        #[arg(long)]
        start: Option<String>,
        /// The account home the session file is read under; the harness's
        /// default home when omitted.
        #[arg(long)]
        home: Option<PathBuf>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// The session id the file is named by; without one no delivery is
        /// confirmable, which the reply says as its limit.
        #[arg(long)]
        session_id: Option<String>,
        /// The file's user-turn count before the paste, as an earlier
        /// `--no-paste` read it; read now when omitted. The delivery is
        /// confirmed by matching text beyond it.
        #[arg(long)]
        turns_before: Option<u64>,
        /// Read the state and count, or match the supplied text after the
        /// cursor, without typing.
        #[arg(long)]
        no_paste: bool,
        /// How long the confirming turn is waited for after the paste.
        #[arg(long, default_value_t = 15)]
        bound_secs: u64,
    },
    /// End the recorded harness exactly, then close its window.
    Stop {
        #[arg(long)]
        record: PathBuf,
        #[arg(long, default_value_t = 10)]
        grace_secs: u64,
    },
    /// Judge a captured screen held in a file, drawn by the named harness: a
    /// sender asks it, over the provider's own capture of a lane's screen,
    /// whether the lane takes input, and input is allowed only for `idle`.
    /// An idle turn its provider stopped is named beside the state as
    /// `turn`: `capacity` or `api-error`.
    /// The screen alone is judged: `--process` is the caller's own reading of
    /// the pane (`harness-up` asserts the harness holds it), which a live
    /// `inspect` reads from the pane's foreground process instead.
    Judge {
        #[arg(long)]
        screen: PathBuf,
        #[arg(long)]
        harness: String,
        #[arg(long, default_value = "harness-up")]
        process: String,
    },
    /// The file a session's id names under the harness's home for the
    /// cwd, found by the id and never by its age, three-valued: `live`
    /// with the path, `gone` where no file carries the id yet, `unreadable`
    /// with the cause where the store could not be read.
    SessionFile {
        #[arg(long)]
        harness: String,
        #[arg(long)]
        home: PathBuf,
        #[arg(long)]
        cwd: PathBuf,
        #[arg(long)]
        id: String,
        /// Include the newest lead or subagent transcript write in epoch
        /// seconds, or null where the activity is unknown.
        #[arg(long)]
        activity: bool,
    },
    /// The verdict a session rows file's last row gives.
    Rows {
        #[command(subcommand)]
        op: RowsOp,
    },
    /// Process identity operations.
    Process {
        #[command(subcommand)]
        op: ProcessOp,
    },
    /// The account reading: this machine's accounts under the judge's
    /// statement, the account a launch spends, and the preference walk,
    /// each counting the lanes the project's orch runs on an account.
    Accounts {
        #[command(subcommand)]
        op: AccountsOp,
    },
    /// The controller's hand-over over the record `--record` names: the
    /// successor's choice, its start, transfer, adoption and stop, the
    /// reconcile of its open intents, and the job a transfer or a stop runs
    /// in.
    Controller {
        #[command(subcommand)]
        op: ControllerOp,
    },
    /// What the calling session runs on now, read from its own record, and
    /// the name its launch gave it.
    Session {
        #[command(subcommand)]
        op: SessionOp,
    },
    /// A subagent the calling session spawns inside its harness: the spawn
    /// parameters for a canonical agent name, and the thread room.
    Subagent {
        #[command(subcommand)]
        op: SubagentOp,
    },
}

#[derive(Subcommand)]
enum SubagentOp {
    /// The spawn parameters for the canonical hyphenated agent name `name`
    /// and the record keyed on it; `--fallback-reason` spawns the generic
    /// worker in its place and records why.
    Spawn {
        #[arg(long, value_parser = harness_word)]
        harness: Harness,
        name: String,
        #[arg(long)]
        fallback_reason: Option<String>,
    },
    /// The thread cap the harness home's config sets, read from the home
    /// its variable names, else the default one; the count in use is unread.
    Room {
        #[arg(long, value_parser = harness_word)]
        harness: Harness,
    },
}

#[derive(Subcommand)]
enum SessionOp {
    /// Print three lines, the model's, the effort's, then the name the
    /// launch gave the session: `<member>=<value> source=session|launch`,
    /// the session's own record first and, for the model and the name, the
    /// launch's declaration where it names none; else
    /// `session-<member>-unrecorded`, or the key of a read that failed. Exit
    /// 0 where all answer, 1 where one is unrecorded, 2 where a read failed.
    /// The record is `--transcript`, else the file `--session` names under
    /// the harness home (its variable, else under `HOME`) for the working
    /// directory; for Copilot CLI its status-line record there.
    Model {
        #[arg(long, value_parser = harness_word)]
        harness: Harness,
        #[arg(long)]
        session: String,
        #[arg(long)]
        transcript: Option<PathBuf>,
    },
    /// What a session loaded into its model's context, read from the file
    /// its harness writes for it: the tokens its Start (the first user
    /// turn) left, the context by source (`first-delivery`, `later-turns`,
    /// `rule-reads`, `tool-results`) and each rule section it read. Every
    /// figure names its `basis`: `measured`, `attributed`, `unclear` (a
    /// share the reader cannot settle to one owner, or an item whose text
    /// the record does not hold, such as a Copilot skill's body) or
    /// `unsupported` (no reading from the harness).
    /// Refuses `session-branched` for a Pi file holding a branch and
    /// `session-usage-unread` for a usage count that is no whole number.
    Load {
        #[arg(long, value_parser = harness_word)]
        harness: Harness,
        /// The session's own file: Copilot CLI's `events.jsonl`, every
        /// other harness's transcript.
        #[arg(long)]
        file: PathBuf,
    },
}

fn harness_word(word: &str) -> std::result::Result<Harness, String> {
    Harness::parse(word).ok_or_else(|| format!("harness-unknown harness={word}"))
}

/// `session model`: its three lines and its exit in place of the JSON reply,
/// since its reader binds a review's flags from the lines and stops on the
/// exit; `session load`: the JSON reply.
fn session_verb(op: SessionOp) -> Result<serde_json::Value> {
    let (harness, session, transcript) = match op {
        SessionOp::Model {
            harness,
            session,
            transcript,
        } => (harness, session, transcript),
        SessionOp::Load { harness, file } => {
            return Ok(
                serde_json::to_value(agent_runtime::load::read(harness, &file)?)
                    .unwrap_or_default(),
            );
        }
    };
    let answer = agent_runtime::context::calling_session(harness, &session, transcript.as_deref());
    let mut out = std::io::stdout().lock();
    for line in answer.lines(harness, &session) {
        let _ = writeln!(out, "{line}");
    }
    let _ = out.flush();
    std::process::exit(answer.exit_code());
}

/// `copilot-token`: the token alone on stdout in place of the JSON reply,
/// since the launch line takes the whole of stdout as the variable's value.
/// A refusal names the seat and why on stderr, never a value, and leaves
/// stdout empty, which the line's emptiness check stops on.
fn copilot_token(home: &Path) -> Result<serde_json::Value> {
    match accounts::listing::copilot_token(Harness::Copilot, &home.display().to_string()) {
        Ok(token) => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(token.as_bytes());
            let _ = out.flush();
            std::process::exit(0);
        }
        Err(unread) => {
            let error = Error::refused(
                launch::COPILOT_TOKEN_UNREAD,
                &[
                    ("home", &home.display().to_string()),
                    ("status", unread.status),
                    ("cause", &unread.why),
                ],
            );
            let _ = writeln!(
                std::io::stderr().lock(),
                "{}",
                protocol::diagnostic_line(&error)
            );
            std::process::exit(1);
        }
    }
}

/// The hand-over's verbs, each over the controller record `--record` names.
#[derive(Subcommand)]
enum ControllerOp {
    /// The controller walk's choice: the pending a start or transfer request
    /// carries, for a first controller in `--cwd`, or for the successor of
    /// the recorded controller whose terminal `--predecessor` names, walked as
    /// its `--mark` decides; `--recover` replays its own launch. `--stop`
    /// answers Jarvis's stop decision instead: the action, the episode that
    /// stands, and the successor a move takes or the reset a wait waits for.
    Successor {
        #[arg(long)]
        record: PathBuf,
        /// The first controller's working directory; a resume's is the
        /// record's.
        #[arg(long, required_unless_present = "resume", conflicts_with = "resume")]
        cwd: Option<PathBuf>,
        /// The recorded tmux pane or the Herdr core/local-terminal pair.
        #[arg(long)]
        predecessor: Option<String>,
        #[arg(long, requires = "predecessor", conflicts_with = "recover", value_parser = mark_kind)]
        mark: Option<MarkKind>,
        #[arg(long, requires = "predecessor")]
        recover: bool,
        /// The stop's kind: `usage` or `auth` as `rows verdict` names a
        /// wall, `provider` for a failed turn the provider made, which an
        /// idle `turn` from `judge` is.
        #[arg(
            long,
            requires = "predecessor",
            conflicts_with_all = ["mark", "recover"],
            value_parser = stop_kind
        )]
        stop: Option<stop::Kind>,
        /// The episode's start and its latest failure, epoch seconds, as an
        /// earlier `--stop` answer named them; left out, the stop opens one.
        #[arg(long, requires_all = ["stop", "last"])]
        since: Option<u64>,
        #[arg(long, requires_all = ["stop", "since"])]
        last: Option<u64>,
        /// The handoff the pending names; the recorded controller's own
        /// where left out.
        #[arg(long)]
        handoff: Option<String>,
        /// The preference the walk takes, in the setting's form, over
        /// `AGENT_RUNTIME_CONTROLLER_PREFERENCE`.
        #[arg(long, conflicts_with = "recover")]
        preference: Option<String>,
        /// Omit this account directory from this choice. Repeat for more.
        #[arg(long, conflicts_with_all = ["recover", "resume"])]
        omit_account: Vec<String>,
        /// The recorded controller's own launch continuing its native
        /// session, for a start once the session running it ended.
        #[arg(long, conflicts_with_all = ["predecessor", "handoff", "preference"])]
        resume: bool,
    },
    /// Open a controller where none runs, on the request file's
    /// `{controller, brief_file, session?, watch?}`.
    Start {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        request: PathBuf,
        /// Exit by the effect's outcome: 0 confirmed, 3 failed, 75 unknown.
        #[arg(long)]
        effect_exit: bool,
        #[command(flatten)]
        reach: ReachArgs,
    },
    /// The host `controller start` opens on for `--record` and `--socket`:
    /// `{"host": "tmux" | "hc"}`, read with nothing opened or written. An
    /// unfinished start's recorded host, else `AGENT_RUNTIME_HOST`; a named
    /// or recorded tmux server does not change it. Refuses as the start
    /// would: `setting-invalid`, `tmux-server-unnamed`. Read by Fleet's
    /// host preparation (FLT-1891) before it runs a controller start. For
    /// the move from tmux to Herdr: removed with tmux support.
    Host {
        #[arg(long)]
        record: PathBuf,
        /// The tmux server the start would be given; the record's where
        /// left out.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Ask for a succession on the request file's `{expected, successor,
    /// brief_file, cause, ...}`, run by its detached job.
    Transfer {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        request: PathBuf,
        /// Exit by the effect's outcome: 0 confirmed or the runner up, 3
        /// failed, 75 unknown.
        #[arg(long)]
        effect_exit: bool,
        #[command(flatten)]
        reach: ReachArgs,
    },
    /// Record the controller a person opened by hand in the caller's own
    /// pane, or the pane `--pane` names (on `--socket`, else the caller's own
    /// server) running `--harness`, or the pane an adoption request names.
    #[command(group(clap::ArgGroup::new("adopt_target").args(["pane", "terminal"])))]
    Adopt {
        #[arg(long)]
        record: PathBuf,
        /// The account the session spends, where its rows and its
        /// environment do not say.
        #[arg(long, conflicts_with = "request")]
        account: Option<String>,
        #[arg(long, conflicts_with_all = ["pane", "terminal"])]
        request: Option<PathBuf>,
        #[arg(long, requires = "harness")]
        pane: Option<String>,
        /// The canonical local id of a terminal on the selected Herdr core.
        #[arg(long, requires = "harness")]
        terminal: Option<String>,
        /// Report the harness identity adoption would bind without validating
        /// the terminal's working folder. A Herdr adoption without `--cwd`
        /// refuses if it cannot resolve a usable working folder.
        #[arg(long, requires = "adopt_target")]
        check: bool,
        #[command(flatten)]
        named: AdoptArgs,
    },
    /// Retire the recorded controller exactly and record `off`, run by its
    /// detached job.
    Stop {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        effect_exit: bool,
        #[command(flatten)]
        reach: ReachArgs,
    },
    /// The recorded controller, whether it still runs, the open controller
    /// intents. Name your tmux pane or Herdr terminal to check the binding.
    Status {
        #[arg(long)]
        record: PathBuf,
        /// The caller's Herdr core and local terminal address.
        #[arg(long, conflicts_with_all = ["server", "pane", "socket", "harness", "home", "session"])]
        herdr_terminal: Option<String>,
        /// The caller's tmux server pid.
        #[arg(long, requires = "pane")]
        server: Option<String>,
        /// The socket the caller's server answers on; the record's where
        /// left out.
        #[arg(long, requires = "server")]
        socket: Option<PathBuf>,
        #[arg(long, requires = "server")]
        pane: Option<String>,
        #[arg(long, requires = "server", default_value = "")]
        harness: String,
        /// The caller's launch home, empty where it could not be read.
        #[arg(long, requires = "server", default_value = "")]
        home: String,
        /// The caller's native session id.
        #[arg(long, requires = "server", default_value = "")]
        session: String,
    },
    /// Complete or mark every open controller intent from its recorded
    /// phase, send the notices closed ones owe, and heal the record from its
    /// pane.
    Reconcile {
        #[arg(long)]
        record: PathBuf,
        #[command(flatten)]
        reach: ReachArgs,
    },
    /// Write the handoff's snapshot at `--handoff` under its generation
    /// header, the record's controller generation, over the prepared body at
    /// `--body`; `--keep-prior` keeps the installed snapshot's content ahead
    /// of the body.
    Handoff {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        body: PathBuf,
        #[arg(long)]
        handoff: PathBuf,
        #[arg(long)]
        keep_prior: bool,
    },
    /// Write the facts the calling session knows of itself where the record
    /// names none: its server's start, its harness, home and native id, for
    /// the session the record names.
    Heal {
        #[arg(long)]
        record: PathBuf,
        /// The caller's tmux server pid.
        #[arg(long)]
        server: String,
        #[arg(long)]
        pane: String,
        /// The caller's tmux server's start.
        #[arg(long)]
        start: String,
        #[arg(long, default_value = "")]
        harness: String,
        /// The caller's launch home, empty where it could not be read.
        #[arg(long, default_value = "")]
        home: String,
        /// The caller's native session id.
        #[arg(long)]
        session: String,
    },
    /// The controller's model check: `record` a switch or an unavailable
    /// model bound to the launch the reader read, `start` mark a switch's
    /// recovery begun.
    ModelCheck {
        #[command(subcommand)]
        op: ModelCheckOp,
    },
    /// The detached job a transfer or a stop runs in.
    #[command(hide = true)]
    Job {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        intent: String,
        #[command(flatten)]
        reach: ReachArgs,
    },
}

/// The controller's model check, over the record `--record` names.
#[derive(Subcommand)]
enum ModelCheckOp {
    /// Record the check for `--session`: `acquired`, `duplicate` or `stale`
    /// against the record the reader read, the file `--expected` names.
    Record {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        session: String,
        /// `switched` or `unavailable`.
        #[arg(long)]
        outcome: String,
        #[arg(long, default_value = "")]
        cause: String,
        #[arg(long, default_value = "")]
        launched: String,
        #[arg(long, default_value = "")]
        observed: String,
        #[arg(long)]
        expected: PathBuf,
    },
    /// Mark the switched check of `--session` started before its recovery
    /// starts.
    Start {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        session: String,
    },
}

/// What an adoption of the pane `--pane` names records beside it.
#[derive(clap::Args)]
struct AdoptArgs {
    /// The tmux server the pane is on; the caller's own `$TMUX` where left
    /// out.
    #[arg(long, requires = "pane")]
    socket: Option<PathBuf>,
    #[arg(long, requires = "adopt_target")]
    harness: Option<String>,
    /// The harness's native session id.
    #[arg(long, requires = "adopt_target")]
    session_id: Option<String>,
    #[arg(long, requires = "adopt_target")]
    home: Option<String>,
    #[arg(long, requires = "adopt_target")]
    model: Option<String>,
    #[arg(long, requires = "adopt_target")]
    effort: Option<String>,
    #[arg(long, requires = "adopt_target")]
    cwd: Option<String>,
}

impl AdoptArgs {
    /// The adoption request the flags name for `pane`.
    fn request(
        self,
        pane: String,
        terminal: Option<host::HerdrAddress>,
        account: Option<String>,
    ) -> controller::AdoptController {
        controller::AdoptController {
            pane,
            terminal,
            socket: self.socket,
            harness: self.harness.unwrap_or_default(),
            session_id: self.session_id,
            account,
            home: self.home,
            model: self.model,
            effort: self.effort,
            cwd: self.cwd,
            session_rows: None,
            permission: None,
            extra_args: None,
        }
    }
}

/// The mailbox and the tmux server a verb that runs an effect reaches, each
/// named by the caller: nothing is found from the directory the command
/// runs in, which a detached job inherits from whatever started it.
#[derive(clap::Args)]
struct ReachArgs {
    /// The mailbox program a notice runs.
    #[arg(long)]
    mail_program: Option<PathBuf>,
    /// The mailbox root a notice is delivered under.
    #[arg(long)]
    mail_root: Option<PathBuf>,
    /// The audience for notices the controller owes.
    #[arg(long, value_enum, default_value = "owner")]
    notice_to: agent_runtime::effects::NoticeAudience,
    /// The tmux server a window opens on and a pane is read on; the record's
    /// recorded server where left out.
    #[arg(long)]
    socket: Option<PathBuf>,
}

impl ReachArgs {
    /// The reach the caller named for the record at `path`, refused before
    /// any intent, job or server: `mailbox-unnamed` naming the missing flag,
    /// else as [`controller_server`] refuses.
    fn named(
        self,
        path: &Path,
        opening: Option<(
            agent_runtime::intent::EffectOp,
            &agent_runtime::settings::Judged<agent_runtime::settings::LaunchHost>,
        )>,
    ) -> Result<agent_runtime::effects::Reach> {
        let missing = |field: &str| Error::refused("mailbox-unnamed", &[("field", field)]);
        let mail_program = self.mail_program.ok_or_else(|| missing("mail_program"))?;
        let mail_root = self.mail_root.ok_or_else(|| missing("mail_root"))?;
        let (socket, _) = controller_server(path, self.socket, opening)?;
        Ok(agent_runtime::effects::Reach {
            mail_program,
            mail_root,
            notice_to: self.notice_to,
            socket,
        })
    }
}

/// The tmux server a controller verb on the record at `path` reaches, and
/// for an `opening` the host it opens on: `controller start` and
/// `controller host` take both from here. The host is
/// `ControllerReach::launch_host`'s, whatever server is named or recorded;
/// an invalid host setting refuses with the setting's own key.
/// `tmux-server-unnamed` where neither the call nor the record names a
/// server and the verb does not reach Herdr.
fn controller_server(
    path: &Path,
    socket: Option<PathBuf>,
    opening: Option<(
        agent_runtime::intent::EffectOp,
        &agent_runtime::settings::Judged<agent_runtime::settings::LaunchHost>,
    )>,
) -> Result<(Option<PathBuf>, Option<agent_runtime::settings::LaunchHost>)> {
    use agent_runtime::effects::{ControllerReach, fleet_view};
    use agent_runtime::settings::LaunchHost;
    let reach = match fleet_view(path) {
        Ok(view) => view.controller_reach()?,
        Err(Error::RecordMissing { .. }) => ControllerReach::default(),
        Err(error) => return Err(error),
    };
    let opens = opening
        .map(|(op, preference)| reach.launch_host(op, preference))
        .transpose()?;
    let socket = match reach.transfer_socket().map(Path::to_path_buf).or(socket) {
        Some(socket) => Some(socket),
        None => {
            let (host, socket) = match opening {
                Some((op, _)) => (opens, reach.request_socket(op)),
                None => (reach.current_host(), reach.current_socket()),
            };
            if socket.is_none() && host != Some(LaunchHost::Herdr) {
                return Err(Error::refused("tmux-server-unnamed", &[]));
            }
            socket.map(Path::to_path_buf)
        }
    };
    Ok((socket, opens))
}

/// A stop's kind word as `stop::Kind` serializes it.
fn stop_kind(word: &str) -> std::result::Result<stop::Kind, String> {
    serde_json::from_value(serde_json::Value::from(word))
        .map_err(|_| format!("{word} is none of usage, auth, provider, exited"))
}

/// A mark word as the choice takes it.
fn mark_kind(word: &str) -> std::result::Result<MarkKind, String> {
    MarkKind::parse(word)
        .ok_or_else(|| format!("{word} is none of context, headroom, rate, memory, dead"))
}

/// The account reading's verbs.
#[derive(Subcommand)]
enum AccountsOp {
    /// The listing under the judge's statement: each row with its status
    /// word, and the roster lines.
    Roster,
    /// Which account a launch spends: the listing judged with the
    /// controller record's seat and the lanes' live charges; the reply
    /// carries the answer's exit by number and its record or counts.
    Pick {
        #[arg(long)]
        harness: String,
        /// The selector the harness runs.
        #[arg(long)]
        native_model: Option<String>,
        /// Judge one named account instead of choosing.
        #[arg(long)]
        account: Option<String>,
        /// Judge the named account on the projection.
        #[arg(long, requires = "account")]
        projected: bool,
        /// A config dir the pick omits before judging.
        #[arg(long)]
        exclude_account: Vec<String>,
        /// Judge seats as ordinary accounts: the controller's own pick.
        #[arg(long)]
        for_controller: bool,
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
        /// Take the named or default Pi root on a model naming a provider nothing
        /// bills where `pi auth check` reads its credential ready in the
        /// root, run in the environment ENV_FILE holds (a JSON object of
        /// names to values: the one the launch's window starts from) and
        /// nothing else, its record's `scope` `unmeasured`; refused
        /// `unmeasured` with `refusal.cause=provider-key` and Pi's `status`
        /// and `reason` where it does not. A model naming no provider stays
        /// refused unread.
        #[arg(long, value_name = "ENV_FILE")]
        admit_unbilled: Option<PathBuf>,
        /// The fleet record whose controller member is a seat and whose
        /// lanes are charged; orch's own fleet where unset.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Print the launch prefix, `VAR=<config dir>`, for the
        /// `SECOND_OPINION_<NAME>_ROOM_CMD` room check. Use exit 0 for
        /// ordinary room, exit 6 for paced room, and the answer's exit
        /// for refusals. An inherited Claude OAuth token uses the matching
        /// host room reading and needs no prefix.
        #[arg(long)]
        env: bool,
    },
    /// The preference walk: `--preference`'s entries, or for a
    /// controller's session `AGENT_RUNTIME_CONTROLLER_PREFERENCE`'s, in
    /// order, each judged by `pick`'s rule; the reply names the entry taken
    /// and every entry skipped with the judge's word.
    #[command(group = clap::ArgGroup::new("walked").required(true).multiple(true).args(["controller", "preference"]))]
    Walk {
        /// Walk the controller preference: seats judged as ordinary
        /// accounts, the headroom trigger as the bound, the caller's own
        /// entry last.
        #[arg(long, conflicts_with_all = ["account", "max_pct"])]
        controller: bool,
        /// The entries walked, in place of the controller preference.
        #[arg(long)]
        preference: Option<String>,
        /// The fleet record whose controller member is a seat and whose
        /// lanes are charged; orch's own fleet where unset.
        #[arg(long)]
        record: Option<PathBuf>,
        /// An account every entry is judged on (a directory or a listed
        /// alias).
        #[arg(long)]
        account: Option<String>,
        /// A config dir every pick omits before judging.
        #[arg(long)]
        exclude_account: Vec<String>,
        /// The bound in percent used; `AGENT_RUNTIME_ACCOUNT_MAX_PCT` where unset.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100), conflicts_with = "min_headroom_pct")]
        max_pct: Option<u32>,
        /// The headroom the caller's own judgement triggers at;
        /// `AGENT_RUNTIME_CONTROLLER_HEADROOM_PCT` for a controller where unset.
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
        caller_account: Option<String>,
        /// The model the successor runs; a numeric entry's model too.
        #[arg(long, requires = "caller_harness")]
        caller_model: Option<String>,
        #[arg(long, requires = "caller_harness")]
        caller_effort: Option<String>,
        /// The model the caller's account is judged on.
        #[arg(long, requires = "caller_harness")]
        caller_pick_model: Option<String>,
        /// Keep the caller's own account without a pick.
        #[arg(long, requires = "caller_harness")]
        caller_keep: bool,
        /// An overseer's walk at a mark: where no entry finds room, take the
        /// caller's own account where it is left in and still reads
        /// unmeasured, else an account whose usage query was refused with a
        /// 429, whose stored login reads held and whose 5-hour window is not
        /// spent.
        #[arg(long, requires = "caller_harness")]
        keep_unmeasured: bool,
    },
    /// Judge current usage from the provider `accounts` line format, with
    /// one reply entry per line in input order. For Claude, the 5-hour
    /// figure counts when supplied alongside a plan window.
    Judge {
        /// The batch's file; `-` reads it from stdin.
        #[arg(long)]
        rows: PathBuf,
        /// The bound in percent used; `AGENT_RUNTIME_ACCOUNT_MAX_PCT` where unset.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100), conflicts_with = "min_headroom_pct")]
        max_pct: Option<u32>,
        /// The headroom the caller's own judgement triggers at.
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100))]
        min_headroom_pct: Option<u32>,
        /// Judge seats as ordinary accounts: the controller's own question.
        #[arg(long)]
        for_controller: bool,
        /// The fleet record whose controller member is a seat and whose
        /// lanes are charged; orch's own fleet where unset.
        #[arg(long)]
        record: Option<PathBuf>,
    },
}

/// The settings a reading takes: the account keys, the records' root, the
/// homes, the controller preference, and the project whose orch counts the
/// lanes. Loaded from the checkout the command runs in; a directory in no
/// checkout is its own root, so a reading runs anywhere.
struct AccountSettings {
    project: PathBuf,
    accounts: settings::Judged<settings::AccountSettings>,
    state: settings::Judged<PathBuf>,
    home: Option<String>,
    copilot_home: Option<String>,
    pi_root: Option<String>,
    preference: String,
    tokens: settings::Judged<Vec<(String, PathBuf)>>,
    /// The notice of each private env file line the load passed over, for
    /// the verb to say ahead of its reply.
    skipped: Vec<String>,
}

/// The home a Copilot account directory is resolved under.
const COPILOT_HOME_KEY: &str = "COPILOT_HOME";

impl AccountSettings {
    fn load() -> Result<AccountSettings> {
        let cwd = std::env::current_dir().map_err(|e| Error::io("read", ".", e))?;
        let roots = settings::roots(&cwd)?;
        let environment: Vec<(std::ffi::OsString, std::ffi::OsString)> =
            std::env::vars_os().collect();
        let keys = settings::Keys {
            read: &[
                settings::ACCOUNT_KEYS,
                settings::ENGINE_KEYS,
                &[COPILOT_HOME_KEY, PI_ROOT_KEY],
            ],
            load: &[],
        };
        let values = settings::layered(&roots.project, &environment, true, &keys)?;
        let skipped = values.skipped();
        let controller = settings::ControllerSettings::read(&values);
        let loaded = AccountSettings {
            skipped,
            accounts: settings::AccountSettings::read_without_policy(&values),
            state: settings::account_state_dir(&values),
            home: values.get(settings::HOME_KEY).map(str::to_owned),
            copilot_home: values.get(COPILOT_HOME_KEY).map(str::to_owned),
            pi_root: values.get(PI_ROOT_KEY).map(str::to_owned).or_else(|| {
                session::default_home(Harness::Pi)?
                    .into_os_string()
                    .into_string()
                    .ok()
            }),
            preference: controller.preference,
            tokens: controller.account_tokens,
            project: roots.project,
        };
        loaded.state.get()?;
        Ok(loaded)
    }

    fn accounts_with_policy(&self) -> Result<settings::Judged<settings::AccountSettings>> {
        let environment: Vec<_> = std::env::vars_os().collect();
        let path = settings::account_policy_file(&environment);
        let values = settings::account_policy(path.as_deref(), &self.project, &environment, true)?;
        let accounts = self.accounts.get()?.with_policy(&values)?;
        Self::tell_settings_skipped(&values.skipped());
        Ok(settings::Judged { read: Ok(accounts) })
    }

    /// Says the load's notices on stderr.
    fn tell_skipped(&self) {
        Self::tell_settings_skipped(&self.skipped);
    }

    fn tell_settings_skipped(skipped: &[String]) {
        let mut stderr = std::io::stderr().lock();
        for line in skipped {
            let _ = writeln!(stderr, "{line}");
        }
    }

    fn env(&self) -> accounts::Env<'_> {
        accounts::Env {
            accounts: &self.accounts,
            account_state: &self.state,
            home: self.home.as_deref(),
            copilot_home: self.copilot_home.as_deref(),
            controller_preference: &self.preference,
            account_tokens: &self.tokens,
        }
    }
}

/// Refuses `group-file-uncounted` unless `file` sits in the one folder the
/// account picks count workers from: a worker led on an account under any
/// other path would run uncharged with no word said.
fn counted_worker_file(file: &Path) -> Result<()> {
    let loaded = AccountSettings::load()?;
    loaded.tell_skipped();
    let workers = agent_runtime::group::workers_dir(&loaded.state.get()?);
    std::fs::create_dir_all(&workers).map_err(|e| Error::io("create-dir", &workers, e))?;
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let resolved =
        std::fs::canonicalize(&workers).map_err(|e| Error::io("resolve", &workers, e))?;
    if std::fs::canonicalize(parent).is_ok_and(|p| p == resolved) {
        return Ok(());
    }
    Err(Error::refused(
        "group-file-uncounted",
        &[
            ("file", &file.display().to_string()),
            ("dir", &workers.display().to_string()),
        ],
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ClaudeTokenVerdict {
    Room,
    Walled,
    Unmeasured,
}

#[derive(Deserialize)]
struct ClaudeTokenReading {
    account: String,
    verdict: ClaudeTokenVerdict,
    headroom_pct: Option<f64>,
    max_pct: u32,
}

fn claude_token_reading(token: &OsStr) -> Option<ClaudeTokenReading> {
    let reading = std::env::var("AGENT_RUNTIME_CLAUDE_TOKEN_ROOM").ok()?;
    let reading: ClaudeTokenReading = serde_json::from_str(&reading).ok()?;
    // Fleet exports CLAUDE_TOKEN_<ACCOUNT> for each sandbox login. Its
    // attached account's token may have no local config directory.
    if !settings::account_name_valid(&reading.account)
        || std::env::var_os(format!(
            "CLAUDE_TOKEN_{}",
            reading.account.to_ascii_uppercase()
        ))
        .as_deref()
            != Some(token)
        || reading.max_pct > 100
    {
        return None;
    }
    Some(reading)
}

fn account_env_refusal(harness: Harness, answer: &str, exit: i32, cause: Option<&str>) -> ! {
    let cause = cause
        .map(|cause| format!(" cause={cause}"))
        .unwrap_or_default();
    let _ = writeln!(
        std::io::stderr().lock(),
        "agent-runtime: account-{answer} harness={harness} exit={exit}{cause}"
    );
    std::process::exit(exit);
}

fn accounts_verb(op: AccountsOp) -> Result<serde_json::Value> {
    let mut loaded = AccountSettings::load()?;
    loaded.tell_skipped();
    loaded.accounts = loaded.accounts_with_policy()?;
    let env = loaded.env();
    let now = clock::Clock::wall(&clock::SystemClock)
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match op {
        AccountsOp::Roster => {
            let today = accounts::today(now);
            Ok(match accounts::inventory(&env, now) {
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
        AccountsOp::Pick {
            harness,
            native_model,
            account,
            projected,
            exclude_account,
            for_controller,
            max_pct,
            min_headroom_pct,
            binding_floor,
            admit_unbilled,
            record,
            env: text,
        } => {
            let named = Harness::named(&harness)?;
            let admit_default = admit_unbilled.is_some()
                && named.checks_pi_root_key(native_model.as_deref().unwrap_or_default());
            // An account given names it at this entry point; the default
            // Pi root a request without one judges is the runtime's own
            // read (`accounts::Naming`).
            let naming = if account.is_some() {
                accounts::Naming::Person
            } else {
                accounts::Naming::Judge
            };
            let request = accounts::PickRequest {
                harness: named,
                model: native_model,
                exclude: exclude_account,
                for_overseer: for_controller,
                lane: account
                    .or_else(|| loaded.pi_root.as_ref().filter(|_| admit_default).cloned()),
                projected,
                max_pct,
                min_headroom_pct,
                binding_floor,
                provider_key: None,
                opens_here: false,
            };
            // The room check's prefix passes the caller's credentials through.
            // Claude Code ranks this token ahead of stored OAuth, so a named
            // home's usage cannot establish the review's room. Setup tokens
            // can only make model requests:
            // https://code.claude.com/docs/en/authentication#generate-a-long-lived-token
            if text
                && named == Harness::Claude
                && let Some(token) =
                    std::env::var_os(launch::CLAUDE_TOKEN_VAR).filter(|token| !token.is_empty())
            {
                let Some(reading) = claude_token_reading(&token) else {
                    account_env_refusal(
                        named,
                        "unjudged",
                        1,
                        Some("claude-oauth-token-room-unmeasured"),
                    );
                };
                let settings = loaded.accounts.get()?;
                if accounts::excluded(&settings, &reading.account, "") {
                    account_env_refusal(named, "excluded", 3, None);
                }
                let verdict = match reading.verdict {
                    ClaudeTokenVerdict::Room => {
                        let max_pct = request.bound().unwrap_or(settings.max_pct);
                        accounts::wall_verdict(
                            reading
                                .headroom_pct
                                .filter(|pct| (0.0..=100.0).contains(pct))
                                .map(|pct| 100.0 - pct),
                            f64::from(max_pct.min(reading.max_pct)),
                        )
                    }
                    ClaudeTokenVerdict::Walled => "walled",
                    ClaudeTokenVerdict::Unmeasured => "unmeasured",
                };
                match verdict {
                    "room" => std::process::exit(0),
                    "walled" => account_env_refusal(named, verdict, 3, None),
                    _ => account_env_refusal(named, verdict, 5, None),
                }
            }
            let answer = accounts::here::pick(
                &env,
                &loaded.project,
                record.as_deref(),
                &request,
                naming,
                admit_unbilled.as_deref(),
                now,
            )?;
            if text {
                // The room check reads the launch prefix for any picked lane.
                if let accounts::PickAnswer::Lane(judged) = &answer {
                    let model = request.model.as_deref();
                    let variable = if named.is_pi_codex_model(model.unwrap_or_default())
                        && judged.row.harness == Harness::Pi
                    {
                        named.home_var()
                    } else {
                        named.account_var(model)
                    };
                    let _ = writeln!(
                        std::io::stdout().lock(),
                        "{}={}",
                        variable,
                        judged.row.config_dir
                    );
                    std::process::exit(answer.env_exit());
                }
                let reply = answer.reply();
                account_env_refusal(
                    named,
                    reply["answer"].as_str().unwrap_or("unjudged"),
                    answer.exit(),
                    None,
                );
            }
            Ok(answer.reply())
        }
        AccountsOp::Walk {
            controller,
            preference,
            record,
            account,
            exclude_account,
            max_pct,
            min_headroom_pct,
            source_harness,
            source_flags,
            caller_harness,
            caller_account,
            caller_model,
            caller_effort,
            caller_pick_model,
            caller_keep,
            keep_unmeasured,
        } => {
            let request = walk::WalkRequest {
                scope: if controller {
                    walk::Scope::Overseer
                } else {
                    walk::Scope::Lane
                },
                preference,
                lane: account,
                exclude: exclude_account,
                max_pct,
                min_headroom_pct,
                source: source_harness
                    .map(|word| Harness::named(&word))
                    .transpose()?
                    .map(|harness| walk::Source {
                        harness,
                        flags: source_flags
                            .map(|text| text.split_whitespace().map(str::to_owned).collect()),
                    }),
                caller: caller_harness
                    .map(|word| Harness::named(&word))
                    .transpose()?
                    .map(|harness| walk::Caller {
                        harness,
                        lane: caller_account,
                        model: caller_model,
                        effort: caller_effort,
                        pick_model: caller_pick_model,
                        keep: caller_keep,
                    }),
                keep_unmeasured,
            };
            Ok(accounts::here::walk(
                &env,
                &loaded.project,
                record.as_deref(),
                &request,
                None,
                now,
            )?
            .reply())
        }
        AccountsOp::Judge {
            rows,
            max_pct,
            min_headroom_pct,
            for_controller,
            record,
        } => accounts::batch::judge(
            &env,
            &loaded.project,
            record.as_deref(),
            &rows,
            accounts::batch::Question {
                max_pct,
                min_headroom_pct,
                for_controller,
            },
            now,
        ),
    }
}

#[derive(Subcommand)]
enum RowsOp {
    /// What the last row of the rows file says, three-valued: `live` with
    /// the verdict, `gone` where the file is absent or holds no row,
    /// `unreadable` with the cause where the file or its last row could not
    /// be read or judged. `--kind lane` judges a Pi lane's rows, `session`
    /// an overseer session's.
    Verdict {
        #[arg(long)]
        kind: String,
        /// The rows file; `-` reads its text from stdin, so rows a provider
        /// fetched from the host they live on are judged where the runtime
        /// is set up.
        #[arg(long)]
        file: PathBuf,
    },
}

/// `rows verdict`: the reading, with the verdict's own fields beside it.
fn rows_verdict(kind: &str, file: &Path) -> Result<serde_json::Value> {
    let judge: fn(&rows::Row) -> Reading<serde_json::Value> = match kind {
        "lane" => |row| rows::judge_lane(row).map(|v| serde_json::to_value(v).unwrap_or_default()),
        "session" => {
            |row| Reading::Live(serde_json::to_value(rows::judge_session(row)).unwrap_or_default())
        }
        other => return Err(Error::refused("rows-kind-unknown", &[("kind", other)])),
    };
    let last = if file == Path::new("-") {
        let mut text = String::new();
        match std::io::Read::read_to_string(&mut std::io::stdin(), &mut text) {
            Ok(_) => rows::last_row_in(&text),
            Err(_) => Reading::Unreadable {
                cause: "rows-file-unreadable",
            },
        }
    } else {
        rows::last_row(file)
    };
    let verdict = match last {
        Reading::Live(row) => judge(&row),
        Reading::Gone => Reading::Gone,
        Reading::Unreadable { cause } => Reading::Unreadable { cause },
    };
    Ok(match verdict {
        Reading::Live(mut fields) => {
            fields["reading"] = "live".into();
            fields
        }
        Reading::Gone => serde_json::json!({"reading": "gone"}),
        Reading::Unreadable { cause } => {
            serde_json::json!({"reading": "unreadable", "cause": cause})
        }
    })
}

#[derive(Subcommand)]
#[expect(
    clippy::large_enum_variant,
    reason = "the parsed command line, built once; `lead` carries the worker network contract in place"
)]
enum ProcessOp {
    /// The identity of a live pid.
    Identity { pid: u32 },
    /// Whether an identity still runs.
    Live { pid: u32, start: String },
    /// Become PROGRAM as the leader of a process group recorded as
    /// `{"pid","start"}`: a new group where this process leads none and
    /// holds no terminal, the one it leads where no other process is in it.
    /// Prints nothing on success: this process is then PROGRAM. Refuses
    /// `group-live` where the recorded group still runs (`process stop`
    /// on the same record ends it), `group-shared`, `group-unmade
    /// cause=terminal` and `exec-failed` (the record removed).
    Lead {
        #[command(flatten)]
        record: GroupRecord,
        /// The account config dir PROGRAM spends on, recorded as `account`:
        /// every account pick then charges the account while the group runs.
        /// With `--file`, a retired form that warns `form-retired`: FILE must
        /// sit in `workers/` under the account records' root, else
        /// `group-file-uncounted` before anything is written or run.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        account: Option<String>,
        /// Run through an installed Bubblewrap and runtime image with only
        /// the assignment checkout visible. Requires a provider-owned record.
        #[arg(long, requires = "file", conflicts_with = "account", num_args = 3,
              value_names = ["BWRAP", "IMAGE", "CHECKOUT"])]
        worker_view: Option<Vec<PathBuf>>,
        /// Write startup refusals and Bubblewrap status to an inherited pipe.
        #[arg(long, requires = "worker_view", hide = true)]
        worker_status_fd: Option<i32>,
        /// The enrolled lane-host-worker's joined network and proof pipes.
        #[arg(
            long,
            requires = "worker_view",
            conflicts_with = "worker_status_fd",
            hide = true
        )]
        worker_network: Option<agent_runtime::confine::WorkerNetwork>,
        /// The grant lane-host-worker checked, applied only on its network route.
        #[arg(long, requires = "worker_network", hide = true)]
        worker_grant: Option<agent_runtime::confine::WorkerGrant>,
        /// PROGRAM and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<std::ffi::OsString>,
    },
    /// Enter an enrolled workload after its in-image proof and release.
    #[command(hide = true)]
    WorkerGate {
        // Read by the gate itself, so a contract it cannot read is
        // refused on the proof pipe, not as a usage error.
        contract: String,
        #[arg(last = true, required = true)]
        command: Vec<OsString>,
    },
    /// Stage HARNESS's native sign-in file, and no other file, from the
    /// config directory FROM into TO for lane-host-worker. Refuses
    /// `worker-seat-untrusted` with `seat-directory`, `sign-in-missing` or
    /// `sign-in-untrusted`.
    #[command(hide = true)]
    WorkerSeat {
        #[arg(long, value_parser = harness_word)]
        harness: Harness,
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        to: PathBuf,
        /// Stage only Claude's access fields in a read-only file.
        #[arg(long)]
        access_only: bool,
    },
    /// The recorded group: `live` with the leader and its member count,
    /// `gone` (no record included) or `unreadable`; with `--member PID`,
    /// whether PID is in that group.
    Group {
        #[command(flatten)]
        record: GroupRecord,
        #[arg(long)]
        member: Option<u32>,
    },
    /// Stop the recorded worker's group members and their descendants by identity.
    /// Send TERM, wait for the grace period, then send KILL to survivors.
    /// A missing record returns `already-gone`.
    /// With `--worker`, remove the record after `stopped` or `already-gone`.
    /// Keep it on `group-live` or `stop-unreadable`.
    /// The caller owns a `--file` record.
    Stop {
        #[command(flatten)]
        record: GroupRecord,
        #[arg(long, default_value_t = 10)]
        grace_secs: u64,
    },
}

#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "duplicate one inherited pipe without taking ownership of the supplied fd"
)]
fn worker_status_pipe(fd: i32) -> Result<File> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::FileTypeExt;

    let invalid = || Error::refused("worker-status-pipe", &[]);
    if fd <= 2 {
        return Err(invalid());
    }
    // SAFETY: fcntl takes only scalar values. A successful duplicate is a
    // fresh descriptor owned by this function, independent of the caller's fd.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(invalid());
    }
    // SAFETY: copy is the open, uniquely owned descriptor just returned by
    // fcntl, and File takes responsibility for closing it on every path.
    let pipe = unsafe { File::from_raw_fd(copy) };
    // SAFETY: pipe owns copy for the duration of this scalar flags read.
    let flags = unsafe { libc::fcntl(copy, libc::F_GETFL) };
    if flags < 0
        || flags & libc::O_ACCMODE != libc::O_WRONLY
        || !pipe
            .metadata()
            .is_ok_and(|entry| entry.file_type().is_fifo())
    {
        return Err(invalid());
    }
    Ok(pipe)
}

#[cfg(not(target_os = "linux"))]
fn worker_status_pipe(_fd: i32) -> Result<File> {
    Err(Error::refused(
        "confinement-unavailable",
        &[("cause", "worker-linux-required")],
    ))
}

#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "carry the validated Bubblewrap status pipe across this exec only"
)]
fn carry_worker_status(pipe: &File) -> Result<OsString> {
    use std::os::fd::AsRawFd;

    let fd = pipe.as_raw_fd();
    // SAFETY: pipe keeps this one validated descriptor live. The CLI marks
    // every other descriptor close-on-exec before clearing just this flag.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
        return Err(Error::refused("worker-status-pipe", &[]));
    }
    Ok(fd.to_string().into())
}

#[cfg(not(target_os = "linux"))]
fn carry_worker_status(_pipe: &File) -> Result<OsString> {
    Err(Error::refused(
        "confinement-unavailable",
        &[("cause", "worker-linux-required")],
    ))
}

fn lead_worker(
    file: &Path,
    paths: &[PathBuf],
    command: &[OsString],
    status_fd: Option<i32>,
    network: Option<agent_runtime::confine::WorkerNetwork>,
    grant: Option<&agent_runtime::confine::WorkerGrant>,
) -> Result<Value> {
    let mut status = status_fd.map(worker_status_pipe).transpose()?;
    let result = (|| {
        let [bwrap, image, checkout] = paths else {
            return Err(Error::refused("worker-view-arguments", &[]));
        };
        let view = agent_runtime::confine::WorkerView {
            bwrap,
            image,
            checkout,
        };
        let (mut args, _gate_pipes) = if let Some(network) = &network {
            let (args, pipes) = view.network_command(file, command, network, grant)?;
            (args, Some(pipes))
        } else {
            let args = view.command(file, command)?;
            agent_runtime::confine::worker_close_on_exec()?;
            (args, None)
        };
        if let Some(pipe) = &status {
            args.splice(..0, ["--json-status-fd".into(), carry_worker_status(pipe)?]);
        }
        Err(agent_runtime::group::lead(
            file,
            None,
            bwrap.as_os_str(),
            &args,
        ))
    })();
    if let (Err(error), Some(network)) = (&result, &network) {
        network.report_refusal(error);
    }
    if let (Err(error), Some(pipe)) = (&result, &mut status) {
        // On success the process became Bubblewrap. Only the runtime can
        // send this refusal before exec, and Bubblewrap owns later frames.
        if let Ok(reply) = serde_json::to_string(&Reply::<()>::refused(error)) {
            let _ = writeln!(pipe, "{reply}");
        }
    }
    result
}

/// The most a native sign-in file holds; a larger file is not one.
const SIGN_IN_LIMIT: u64 = 1024 * 1024;

fn claude_access_sign_in(data: &[u8]) -> Option<Vec<u8>> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SignIn {
        claude_ai_oauth: Access,
    }

    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Access {
        access_token: String,
        expires_at: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        scopes: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subscription_type: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rate_limit_tier: Option<String>,
    }

    let sign_in: SignIn = serde_json::from_slice(data).ok()?;
    let access = &sign_in.claude_ai_oauth;
    if access.access_token.is_empty() || access.expires_at == 0 {
        return None;
    }
    serde_json::to_vec(&sign_in).ok()
}

/// The copy runs as the worker on its own seat and assignment
/// directories. The assignment's workload can write FROM before a close,
/// so the source is read only as one private regular file of the caller's,
/// never through a link or a second name, and lands whole before its
/// rename.
#[allow(
    unsafe_code,
    reason = "read the effective uid both seat directories and the sign-in file must belong to"
)]
fn worker_seat(harness: Harness, from: &Path, to: &Path, access_only: bool) -> Result<Value> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    if access_only && harness != Harness::Claude {
        return Err(Error::refused("worker-seat-arguments", &[]));
    }
    let untrusted = |cause| Error::refused("worker-seat-untrusted", &[("cause", cause)]);
    // SAFETY: geteuid takes no arguments, touches no caller memory and
    // cannot fail.
    let owner = unsafe { libc::geteuid() };
    let sign_in = |dir: &Path| {
        let private = std::fs::symlink_metadata(dir).is_ok_and(|entry| {
            entry.is_dir() && entry.uid() == owner && entry.mode() & 0o7777 == 0o700
        });
        match dir.to_str() {
            Some(dir) if private => Ok(PathBuf::from(accounts::usage::credential_path(
                harness, dir,
            ))),
            _ => Err(untrusted("seat-directory")),
        }
    };
    let (source, target) = (sign_in(from)?, sign_in(to)?);
    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&source)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(untrusted("sign-in-missing"));
        }
        Err(_) => return Err(untrusted("sign-in-untrusted")),
    };
    let entry = file.metadata().map_err(|e| Error::io("stat", &source, e))?;
    if !entry.is_file() || entry.nlink() != 1 || entry.uid() != owner || entry.mode() & 0o077 != 0 {
        return Err(untrusted("sign-in-untrusted"));
    }
    let mut data = Vec::new();
    (&mut file)
        .take(SIGN_IN_LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| Error::io("read", &source, e))?;
    if data.len() as u64 > SIGN_IN_LIMIT {
        return Err(untrusted("sign-in-untrusted"));
    }
    if access_only {
        data = claude_access_sign_in(&data).ok_or_else(|| untrusted("sign-in-untrusted"))?;
    }
    let temp = to.join(format!(".sign-in.{}.tmp", std::process::id()));
    let mut staged = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if access_only { 0o400 } else { 0o600 })
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temp)
        .map_err(|e| Error::io("create-temp", &temp, e))?;
    let placed = staged
        .write_all(&data)
        .and_then(|()| staged.sync_all())
        .and_then(|()| std::fs::rename(&temp, &target));
    drop(staged);
    if let Err(e) = placed {
        // This call created the temporary file exclusively.
        let _ = std::fs::remove_file(&temp);
        return Err(Error::io("write-temp", &target, e));
    }
    File::open(to)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| Error::io("sync-dir", to, e))?;
    Ok(Value::Object(Map::new()))
}

/// Where a process group is recorded: a file the caller names, or a
/// worker's record in the folder the account picks count.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
struct GroupRecord {
    /// The record at FILE.
    #[arg(long)]
    file: Option<PathBuf>,
    /// The record `workers/NAME` under the account records' root, as this
    /// checkout's settings resolve it: one path component with no leading
    /// `.`, else `worker-name-invalid`.
    #[arg(long, value_name = "NAME")]
    worker: Option<String>,
}

impl GroupRecord {
    fn path(self) -> Result<PathBuf> {
        match (self.file, self.worker) {
            (Some(file), None) => Ok(file),
            (None, Some(name)) => {
                let loaded = AccountSettings::load()?;
                loaded.tell_skipped();
                agent_runtime::group::worker_file(&loaded.state.get()?, &name)
            }
            _ => unreachable!("clap takes exactly one of --file and --worker"),
        }
    }
}

/// What a launch records: the pane, the command, and the identities read
/// so far. Written at launch and healed by `inspect` as the harness comes up.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LaunchRecord<P = RecordedTarget, F = LaunchFields> {
    pane: P,
    #[serde(flatten)]
    fields: F,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HerdrOpening {
    core: host::HerdrCore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "kebab-case")]
enum PendingTarget {
    HerdrOpening(HerdrOpening),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum SavedTarget {
    Open(RecordedTarget),
    Pending(PendingTarget),
}

type SavedLaunch = record::Loaded<LaunchRecord<SavedTarget>>;
type OpenLaunch = (LaunchRecord, u64, Map<String, Value>);
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "lowercase")]
enum RecordedTarget {
    Tmux(host::Pane),
    Herdr {
        terminal: host::HerdrTerminal,
        original: Identity,
    },
}

impl RecordedTarget {
    fn id(&self) -> &str {
        match self {
            Self::Tmux(pane) => &pane.id,
            Self::Herdr { terminal, .. } => terminal.address.as_str(),
        }
    }

    fn present(&self) -> Reading<()> {
        match self {
            Self::Tmux(pane) => host::pane_fields(&pane.server, &pane.id).map(|_| ()),
            Self::Herdr { terminal, original } => match terminal.detail() {
                Reading::Live(detail) => match detail.program(original.pid) {
                    host::HerdrProgram::Live => process::still_runs(original).map(|_| ()),
                    host::HerdrProgram::Exited { .. }
                    | host::HerdrProgram::Stopped
                    | host::HerdrProgram::Lost => Reading::Gone,
                    host::HerdrProgram::Unreadable => Reading::Unreadable {
                        cause: "hc-program-unreadable",
                    },
                },
                Reading::Gone => Reading::Gone,
                Reading::Unreadable { cause } => Reading::Unreadable { cause },
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LaunchFields {
    harness: Harness,
    intent: LaunchIntent,
    command_line: String,
    launched_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    herdr_attempt: Option<String>,
    /// The harness process holding the pane, read once it is up and the
    /// only process a later read confirms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness_process: Option<Identity>,
    /// The native session the harness recorded for the cwd, bound once it
    /// is up: by the id the launch fixed, else as the one lead session for
    /// the cwd that appeared after the window opened and stood in no
    /// `baseline`. Never the newest file by its age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_session: Option<session::SessionRef>,
    /// The lead session ids for the cwd under the launch's home before the
    /// window opened, the floor `native_session` is bound above for a
    /// harness whose launch fixes no id. Three-valued:
    /// absent where no baseline was read (the launch fixed an id, named no
    /// home, or the record predates the field), when nothing binds by
    /// appearance; present and empty where the store held no lead for the
    /// cwd, when exactly one appeared lead binds; present and filled as
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baseline: Option<Vec<String>>,
    /// Whether an intent that named grants runs its harness confined, or
    /// the cause it runs without the wrapper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    confinement: Option<agent_runtime::confine::Answer>,
    /// Why the launch's Copilot model list could not be read, so the session
    /// started on Copilot's own tier setting
    /// (`LaunchCommand::copilot_model_list_unavailable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copilot_model_list_unavailable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stopped: Option<StopRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StopRecord {
    at: String,
    outcome: process::Stop,
    window: Close,
}

/// What `inspect` read: the pane by its exact id, the recorded harness and
/// whether it still runs, the native session and the judged state. Each
/// read is three-valued; an unreadable pane or process is
/// printed as such, never as absent.
#[derive(Debug, Serialize)]
struct Inspection {
    pane: Reading<ObservedPane>,
    #[serde(skip_serializing_if = "Option::is_none")]
    herdr_program: Option<host::HerdrProgram>,
    #[serde(skip)]
    reading: Option<ProcessReading>,
    harness_process: Option<Identity>,
    harness_live: Option<Reading<Identity>>,
    native_session: Option<session::SessionRef>,
    /// Why `native_session` is null though the store was asked: the cause
    /// word of the read that failed. Absent when the store was read whole,
    /// or not asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    native_session_unreadable: Option<&'static str>,
    state: State,
    screen_tail: Vec<String>,
}

fn saved_launch(path: &Path) -> Result<Option<SavedLaunch>> {
    match record::read::<LaunchRecord<SavedTarget>>(path, &[RECORD_VERSION]) {
        Err(Error::RecordVersion { found: 1, .. }) => Ok(record::read::<
            LaunchRecord<host::RecordedPane>,
        >(path, &[1])?
        .map(|legacy| record::Loaded {
            body: LaunchRecord {
                pane: SavedTarget::Open(RecordedTarget::Tmux(legacy.body.pane.into_pane())),
                fields: legacy.body.fields,
            },
            revision: legacy.revision,
            extra: legacy.extra,
        })),
        result => result,
    }
}

fn read_record(path: &Path) -> Result<OpenLaunch> {
    let missing = || Error::refused("record-missing", &[("path", &path.display().to_string())]);
    let saved = saved_launch(path)?.ok_or_else(missing)?;
    match saved.body.pane {
        SavedTarget::Open(pane) => Ok((
            LaunchRecord {
                pane,
                fields: saved.body.fields,
            },
            saved.revision,
            saved.extra,
        )),
        SavedTarget::Pending(PendingTarget::HerdrOpening(opening)) => {
            let attempt = saved
                .body
                .fields
                .herdr_attempt
                .as_deref()
                .ok_or_else(|| launch_held("record-changed"))?;
            finish_herdr_launch(path, &opening.core, attempt, saved.revision, None)
        }
    }
}

const HERDR_LAUNCH_HELD: &str = "hc-launch-unconfirmed";

fn launch_held(cause: &str) -> Error {
    Error::refused(HERDR_LAUNCH_HELD, &[("cause", cause)])
}

fn launch_held_after_run(error: Error) -> Error {
    let mut fields = vec![("cause".to_owned(), error.key().to_owned())];
    if let Error::Refused {
        fields: diagnostic, ..
    } = error
    {
        fields.extend(diagnostic.into_iter().map(|(name, value)| {
            (
                if name == "cause" {
                    "detail".to_owned()
                } else {
                    name
                },
                value,
            )
        }));
    } else if let Error::External {
        operation, cause, ..
    } = error
    {
        fields.push(("operation".to_owned(), operation.to_owned()));
        fields.push(("detail".to_owned(), cause));
    }
    Error::Refused {
        key: HERDR_LAUNCH_HELD,
        fields,
    }
}

fn herdr_launch_reply(mut record: LaunchRecord) -> Value {
    record.fields.herdr_attempt = None;
    serde_json::to_value(record).unwrap_or_default()
}

/// The revision alone cannot distinguish reservations after a file was
/// removed and recreated. Check the attempt under the same record lock.
fn settle_herdr_launch(
    path: &Path,
    core: &host::HerdrCore,
    attempt: &str,
    revision: u64,
    opened: Option<&RecordedTarget>,
) -> Result<()> {
    record::edit::<RECORD_VERSION, LaunchRecord<SavedTarget>, _>(path, |current| {
        if current.body.fields.herdr_attempt.as_deref() != Some(attempt) {
            return Err(launch_held("record-changed"));
        }
        match &current.body.pane {
            SavedTarget::Open(pane) if opened == Some(pane) => Ok(record::Edit::Keep),
            SavedTarget::Pending(PendingTarget::HerdrOpening(opening))
                if current.revision == revision && &opening.core == core =>
            {
                Ok(match opened {
                    Some(pane) => record::Edit::Replace(LaunchRecord {
                        pane: pane.clone(),
                        fields: current.body.fields.clone(),
                    }),
                    None => record::Edit::Remove,
                })
            }
            SavedTarget::Open(_) | SavedTarget::Pending(_) => Err(launch_held("record-changed")),
        }
    })
    .map_err(|error| {
        if matches!(
            error,
            Error::RecordMissing { .. } | Error::RecordVersion { .. }
        ) {
            launch_held("record-changed")
        } else {
            error
        }
    })
}

fn opened_herdr_attempt(
    path: &Path,
    core: &host::HerdrCore,
    attempt: &str,
    acknowledged: Option<&host::HerdrTerminal>,
) -> Result<Option<OpenLaunch>> {
    let Some(saved) = saved_launch(path)? else {
        return Ok(None);
    };
    if saved.body.fields.herdr_attempt.as_deref() != Some(attempt) {
        return Err(launch_held("record-changed"));
    }
    let SavedTarget::Open(pane) = saved.body.pane else {
        return Ok(None);
    };
    let RecordedTarget::Herdr { terminal, .. } = &pane else {
        return Err(launch_held("record-changed"));
    };
    if &terminal.core != core || acknowledged.is_some_and(|ack| ack != terminal) {
        return Err(launch_held("record-changed"));
    }
    Ok(Some((
        LaunchRecord {
            pane,
            fields: saved.body.fields,
        },
        saved.revision,
        saved.extra,
    )))
}

fn finish_herdr_launch(
    path: &Path,
    core: &host::HerdrCore,
    attempt: &str,
    revision: u64,
    acknowledged: Option<&host::HerdrTerminal>,
) -> Result<OpenLaunch> {
    let receipt = HerdrReceipt::for_record(path, attempt)?;
    let deadline = Instant::now() + host::HERDR_READ_TIMEOUT;
    let (terminal, original) = loop {
        match receipt.read_opened(core, acknowledged) {
            Ok(Some(HerdrOpenedReceipt::Live { terminal, original })) => {
                break (terminal, original);
            }
            Ok(Some(HerdrOpenedReceipt::Ended { cause })) => {
                settle_herdr_launch(path, core, attempt, revision, None)?;
                receipt.remove();
                return Err(Error::refused(cause, &[]));
            }
            Ok(None) => {}
            Err(error) if error.key() == agent_runtime::confine::HERDR_SOCKET_DIRECTORY_UNSAFE => {
                settle_herdr_launch(path, core, attempt, revision, None)?;
                receipt.remove();
                return Err(error);
            }
            Err(error) => return Err(launch_held(error.key())),
        }
        // A concurrent reader can resolve this attempt and clear its receipt.
        if let Some(opened) = opened_herdr_attempt(path, core, attempt, acknowledged)? {
            return Ok(opened);
        }
        if acknowledged.is_none() || Instant::now() >= deadline {
            return Err(launch_held("receipt-missing"));
        }
        std::thread::sleep(TURN_POLL);
    };
    let opened = RecordedTarget::Herdr { terminal, original };
    settle_herdr_launch(path, core, attempt, revision, Some(&opened))?;
    receipt.remove();
    opened_herdr_attempt(path, core, attempt, acknowledged)?
        .ok_or_else(|| launch_held("record-changed"))
}

fn start_herdr(
    path: &Path,
    command: &launch::LaunchCommand,
    mut fields: LaunchFields,
) -> Result<LaunchRecord> {
    if record::read_value(path)?.is_some() {
        return Err(Error::refused(
            "record-exists",
            &[("path", &path.display().to_string())],
        ));
    }
    let (core, start) = agent_runtime::effects::prepare::herdr_launch(command)?;
    let attempt = Env::system()?.round_id();
    let receipt = HerdrReceipt::for_record(path, &attempt)?;
    let argv = receipt.argv()?;
    let mut revision = None;
    let mut prepared = false;
    fields.herdr_attempt = Some(attempt.clone());
    fields.command_line.clone_from(&argv[2]);
    let pending = LaunchRecord {
        pane: PendingTarget::HerdrOpening(HerdrOpening { core: core.clone() }),
        fields,
    };
    let intent = &pending.fields.intent;
    let run = core.run_guarded(&intent.cwd, &argv, intent.repo.as_deref(), || {
        receipt.arm()?;
        revision = Some(record::write(
            path,
            RECORD_VERSION,
            &pending,
            &Map::new(),
            Expect::Absent,
        )?);
        receipt.publish_launch(&start)?;
        prepared = true;
        Ok(())
    });
    match (run, revision) {
        (Ok(terminal), Some(revision)) => {
            Ok(finish_herdr_launch(path, &core, &attempt, revision, Some(&terminal))?.0)
        }
        (Err(error), Some(revision)) if !prepared || error.key() == "hc-launch-refused" => {
            settle_herdr_launch(path, &core, &attempt, revision, None)?;
            receipt.remove();
            Err(error)
        }
        (Err(error), Some(_)) => Err(launch_held_after_run(error)),
        (Err(error), None) => Err(error),
        (Ok(_), None) => unreachable!("the host reserved the record before opening"),
    }
}

fn write_record(
    path: &Path,
    rec: &LaunchRecord,
    extra: &Map<String, Value>,
    expect: Expect,
) -> Result<()> {
    record::write(path, RECORD_VERSION, rec, extra, expect)?;
    Ok(())
}

/// The harness's process names for this record: its own, and the configured
/// program's where the intent names one.
fn owns(rec: &LaunchRecord) -> impl Fn(&str) -> bool + '_ {
    move |name| {
        rec.fields
            .harness
            .owns_process_of(rec.fields.intent.program.as_deref(), name)
    }
}

/// The harness holding the pane with no identity recorded: the nearest
/// harness-named process under the pane's own, by one table read. `Gone`
/// when no harness process runs under the pane.
fn harness_identity(rec: &LaunchRecord, pane: &host::Pane) -> Reading<Identity> {
    let fields = match host::pane_fields(&pane.server, &pane.id) {
        Reading::Live(fields) => fields,
        Reading::Gone => return Reading::Gone,
        Reading::Unreadable { cause } => return Reading::Unreadable { cause },
    };
    let rows = match process::table() {
        Ok(rows) => rows,
        Err(Unreadable { cause }) => return Reading::Unreadable { cause },
    };
    let below = process::below(&rows, fields.pid, &owns(rec));
    let Some((_, pid)) = below.first() else {
        return Reading::Gone;
    };
    process::identity(*pid)
}

/// The inspection of a pane that was not read live: nothing of it judged.
fn unjudged(
    rec: &LaunchRecord,
    pane: Reading<ObservedPane>,
    cause: &str,
    herdr_program: Option<host::HerdrProgram>,
) -> Inspection {
    Inspection {
        pane,
        herdr_program,
        reading: None,
        harness_process: rec.fields.harness_process.clone(),
        harness_live: None,
        native_session: rec.fields.native_session.clone(),
        native_session_unreadable: None,
        state: State::Unjudged {
            cause: cause.to_owned(),
        },
        screen_tail: Vec::new(),
    }
}

/// What the store answered when the record's native session was asked for.
enum Binding {
    Bound(session::SessionRef),
    /// Nothing binds yet: the fixed id's file is not written, no lead or
    /// several appeared, or no baseline was read to bind above.
    Unbound,
    /// A read failed; nothing is bound over an unread store.
    Unreadable(&'static str),
}

/// The record's native session, bound by its fixed id where the launch
/// fixed one (the file that id names under `home`, once written), else as
/// the one lead for the cwd that appeared at or after the launch and stood
/// in no baseline. None or several bind nothing; a record that predates
/// the baseline and fixed no id binds nothing either, since nothing tells
/// its session from a neighbour's.
fn bound_session(rec: &LaunchRecord, home: &Path) -> Binding {
    if let Some(id) = &rec.fields.intent.session_id {
        let file =
            match session::fixed_id_file(rec.fields.harness, home, &rec.fields.intent.cwd, id) {
                Reading::Live(file) => file,
                Reading::Gone => return Binding::Unbound,
                Reading::Unreadable { cause } => return Binding::Unreadable(cause),
            };
        return match session::identify(
            rec.fields.harness,
            &file,
            Some(&rec.fields.intent.cwd),
            session::Written::Opened,
        ) {
            Ok(Some(found)) => Binding::Bound(found),
            Ok(None) => Binding::Unbound,
            Err(_) => Binding::Unreadable("session-file-unreadable"),
        };
    }
    // A record with no baseline read binds nothing by appearance: nothing
    // tells its session from a neighbour's. An empty baseline
    // was read, and the one lead that appeared over it is the launch's.
    let Some(baseline) = &rec.fields.baseline else {
        return Binding::Unbound;
    };
    let Some(since) = clock::epoch_secs(&rec.fields.launched_at) else {
        return Binding::Unbound;
    };
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(since);
    match session::new_leads(
        rec.fields.harness,
        home,
        &rec.fields.intent.cwd,
        since,
        baseline,
    ) {
        Reading::Live(mut appeared) => match appeared.len() {
            1 => Binding::Bound(appeared.remove(0)),
            _ => Binding::Unbound,
        },
        Reading::Gone => Binding::Unbound,
        Reading::Unreadable { cause } => Binding::Unreadable(cause),
    }
}

/// A pane read and its screen judged once: the pane by its exact id, who
/// holds its terminal against the recorded identity, and the state.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ObservedPane {
    Tmux(PaneFields),
    Herdr {
        terminal: host::HerdrTerminal,
        pid: u32,
        command: String,
    },
}

struct Judged {
    pane: Reading<ObservedPane>,
    herdr_program: Option<host::HerdrProgram>,
    /// Who holds the terminal; none when the pane was not read live.
    reading: Option<ProcessReading>,
    state: State,
    screen_tail: Vec<String>,
}

/// Read `pane` and judge its screen for `harness`. Who holds the pane's
/// terminal is read against `recorded` where the caller has one: that
/// identity alone is the harness, and an ended one is read as other, never
/// replaced. With none, the harness-named process now in the
/// foreground is read, for the caller to record. `account_room` is the
/// caller's reading of the session's account, as the judge takes it. A
/// `transport` pane's foreground is its client, never the harness: the
/// caller's reading of the harness on the far machine stands for it.
fn judge_pane(
    harness: Harness,
    owns: &dyn Fn(&str) -> bool,
    pane: &host::Pane,
    recorded: Option<&Identity>,
    account_room: Option<bool>,
    transport: bool,
) -> Result<Judged> {
    let fields = match host::pane_fields(&pane.server, &pane.id) {
        Reading::Live(fields) => fields,
        Reading::Gone => {
            return Ok(Judged {
                pane: Reading::Gone,
                herdr_program: None,
                reading: None,
                state: State::Unjudged {
                    cause: "pane-gone".to_owned(),
                },
                screen_tail: Vec::new(),
            });
        }
        Reading::Unreadable { cause } => {
            return Ok(Judged {
                pane: Reading::Unreadable { cause },
                herdr_program: None,
                reading: None,
                state: State::Unjudged {
                    cause: "pane-unreadable".to_owned(),
                },
                screen_tail: Vec::new(),
            });
        }
    };
    let reading = if transport {
        ProcessReading::HarnessUp
    } else {
        observe::foreground(fields.pid, owns, recorded)
    };
    let screen = host::capture(pane)?;
    let state = observe::judge(&screen, harness, &reading, account_room);
    let screen_tail = observe::screen_tail(&screen);
    Ok(Judged {
        pane: Reading::Live(ObservedPane::Tmux(fields)),
        herdr_program: None,
        reading: Some(reading),
        state,
        screen_tail,
    })
}

fn judge_herdr(
    harness: Harness,
    owns: &dyn Fn(&str) -> bool,
    terminal: &host::HerdrTerminal,
    original: &Identity,
    recorded: Option<&Identity>,
) -> Judged {
    use host::HerdrProgram as Program;
    let unavailable = |pane, program, cause: &str| Judged {
        pane,
        herdr_program: Some(program),
        reading: None,
        state: State::Unjudged {
            cause: cause.to_owned(),
        },
        screen_tail: Vec::new(),
    };
    let detail = match terminal.detail() {
        Reading::Live(detail) => detail,
        Reading::Gone => return unavailable(Reading::Gone, Program::Lost, "pane-gone"),
        Reading::Unreadable { cause } => {
            return unavailable(Reading::Unreadable { cause }, Program::Unreadable, cause);
        }
    };
    match detail.program(original.pid) {
        program @ (Program::Exited { .. } | Program::Stopped | Program::Lost) => {
            return unavailable(Reading::Gone, program, "hc-program-ended");
        }
        Program::Unreadable => {
            return unavailable(
                Reading::Unreadable {
                    cause: "hc-program-unreadable",
                },
                Program::Unreadable,
                "hc-program-unreadable",
            );
        }
        Program::Live => {}
    }
    match process::still_runs(original) {
        Reading::Gone => return unavailable(Reading::Gone, Program::Lost, "hc-program-ended"),
        Reading::Unreadable { cause } => {
            return unavailable(Reading::Unreadable { cause }, Program::Unreadable, cause);
        }
        Reading::Live(_) => {}
    }
    let reading = observe::foreground(original.pid, owns, recorded);
    let screen = match terminal.capture() {
        Ok(screen) => screen,
        Err(error) => {
            return unavailable(
                Reading::Unreadable { cause: error.key() },
                Program::Live,
                error.key(),
            );
        }
    };
    let command = detail.foreground.map(|fg| fg.name).unwrap_or_default();
    Judged {
        pane: Reading::Live(ObservedPane::Herdr {
            terminal: terminal.clone(),
            pid: original.pid,
            command,
        }),
        herdr_program: Some(Program::Live),
        state: observe::judge(&screen, harness, &reading, None),
        screen_tail: observe::screen_tail(&screen),
        reading: Some(reading),
    }
}

fn inspect(rec: &mut LaunchRecord) -> Result<Inspection> {
    let judged = match &rec.pane {
        RecordedTarget::Tmux(pane) => judge_pane(
            rec.fields.harness,
            &owns(rec),
            pane,
            rec.fields.harness_process.as_ref(),
            None,
            false,
        )?,
        RecordedTarget::Herdr { terminal, original } => judge_herdr(
            rec.fields.harness,
            &owns(rec),
            terminal,
            original,
            rec.fields.harness_process.as_ref(),
        ),
    };
    let fields = match judged.pane {
        Reading::Live(fields) => fields,
        Reading::Gone => {
            return Ok(unjudged(
                rec,
                Reading::Gone,
                "pane-gone",
                judged.herdr_program,
            ));
        }
        Reading::Unreadable { cause } => {
            return Ok(unjudged(
                rec,
                Reading::Unreadable { cause },
                "pane-unreadable",
                judged.herdr_program,
            ));
        }
    };
    if let Some(ProcessReading::Harness { identity }) = &judged.reading
        && rec.fields.harness_process.is_none()
    {
        rec.fields.harness_process = Some(identity.clone());
    }
    let harness_live = rec.fields.harness_process.as_ref().map(process::still_runs);
    let mut native_session_unreadable = None;
    if rec.fields.native_session.is_none() {
        let home = rec
            .fields
            .intent
            .home
            .clone()
            .or_else(|| session::default_home(rec.fields.harness));
        if let Some(home) = home {
            match bound_session(rec, &home) {
                Binding::Bound(found) => rec.fields.native_session = Some(found),
                Binding::Unbound => {}
                Binding::Unreadable(cause) => native_session_unreadable = Some(cause),
            }
        }
    }
    Ok(Inspection {
        pane: Reading::Live(fields),
        herdr_program: judged.herdr_program,
        reading: judged.reading,
        harness_process: rec.fields.harness_process.clone(),
        harness_live,
        native_session: rec.fields.native_session.clone(),
        native_session_unreadable,
        state: judged.state,
        screen_tail: judged.screen_tail,
    })
}

/// What a delivery is confirmed by: the session file bound once (a launch
/// record's), or the id the file is found by, or nothing,
/// which no paste can be confirmed against. A transport's session file is
/// on another machine: the paste is typed and confirmed by nothing here.
enum SessionFile {
    Bound(PathBuf),
    ById(controller::NativeLookup),
    Unbound,
    Transport,
}

/// The session `deliver` types into: its pane, the harness and the identity
/// holding it, and the file its turn is confirmed in.
struct Session {
    harness: Harness,
    program: Option<PathBuf>,
    pane: RecordedTarget,
    recorded: Option<Identity>,
    file: SessionFile,
    controller: Option<ControllerDelivery>,
}

struct ControllerDelivery {
    path: PathBuf,
    generation: u64,
    binding: host::HerdrController,
    session_id: Option<String>,
}

impl Session {
    fn act(&self, send: impl FnOnce() -> Result<()>) -> Result<()> {
        let Some(controller) = &self.controller else {
            return send();
        };
        let lookup = match &self.file {
            SessionFile::ById(lookup) => Some(lookup),
            SessionFile::Bound(_) | SessionFile::Unbound | SessionFile::Transport => None,
        };
        // Only an error after the input call began can leave an unanswered
        // paste. The record lock covers the last binding read and the call.
        let mut started = false;
        let answer = record::locked(&controller.path, record::Locking::FLOCK, || {
            let (current, binding) = delivery_controller(&controller.path, controller.generation)?;
            if binding != controller.binding
                || current.session_id != controller.session_id
                || current.native_lookup().as_ref() != lookup
            {
                return Err(Error::refused("hc-adoption-binding-moved", &[]));
            }
            started = true;
            send()
        });
        if started {
            answer
        } else {
            answer.map_err(|error| Error::refused("paste-unsent", &[("cause", error.key())]))
        }
    }
}

/// The session a launch record names, inspected once and healed as
/// `inspect` heals it, with the pane judged by that same read.
fn recorded_session(path: &Path) -> Result<(Session, Judged)> {
    let (mut rec, revision, extra) = read_record(path)?;
    let inspection = inspect(&mut rec)?;
    write_record(path, &rec, &extra, Expect::Revision(revision))?;
    let judged = Judged {
        pane: inspection.pane,
        herdr_program: inspection.herdr_program,
        reading: inspection.reading,
        state: inspection.state,
        screen_tail: inspection.screen_tail,
    };
    let file = match rec.fields.native_session {
        Some(bound) => SessionFile::Bound(bound.file),
        None => SessionFile::Unbound,
    };
    Ok((
        Session {
            harness: rec.fields.harness,
            program: rec.fields.intent.program,
            pane: rec.pane,
            recorded: rec.fields.harness_process,
            file,
            controller: None,
        },
        judged,
    ))
}

fn delivery_controller(
    path: &Path,
    generation: u64,
) -> Result<(controller::Overseer, host::HerdrController)> {
    let view = agent_runtime::effects::fleet_view(path)?;
    let controller = view.overseer.ok_or_else(|| Error::OverseerMissing {
        path: path.to_path_buf(),
    })?;
    if controller.generation != Some(generation)
        || controller
            .extra
            .get("off")
            .is_some_and(|value| !value.is_null())
        || view
            .intents
            .iter()
            .any(|intent| intent.open() && intent.op.on_controller())
    {
        return Err(Error::refused("hc-adoption-binding-moved", &[]));
    }
    let binding = controller
        .herdr()?
        .ok_or_else(|| Error::refused("hc-adoption-binding-missing", &[]))?;
    Ok((controller, binding))
}

fn controller_session(
    path: &Path,
    generation: u64,
    expected: Option<(&host::HerdrController, &str)>,
    expected_lookup: Option<&controller::NativeLookup>,
) -> Result<(Session, Judged)> {
    let (controller, binding) = delivery_controller(path, generation)?;
    if expected.is_some_and(|(wanted, id)| {
        *wanted != binding || controller.session_id.as_deref() != Some(id)
    }) {
        return Err(Error::refused("hc-adoption-binding-moved", &[]));
    }
    let lookup = controller.native_lookup();
    if expected_lookup.is_some_and(|expected| Some(expected) != lookup.as_ref()) {
        return Err(Error::refused("hc-adoption-binding-moved", &[]));
    }
    if !binding.live()? {
        return Err(Error::refused("hc-program-mismatch", &[]));
    }
    let word = |field| controller.extra.get(field).and_then(Value::as_str);
    let harness = Harness::named(word("harness").unwrap_or_default())?;
    let file = lookup.map_or(SessionFile::Unbound, SessionFile::ById);
    let judged = judge_herdr(
        harness,
        &|_| false,
        &binding.terminal,
        &binding.original,
        Some(&binding.foreground),
    );
    Ok((
        Session {
            harness,
            program: None,
            pane: RecordedTarget::Herdr {
                terminal: binding.terminal.clone(),
                original: binding.original.clone(),
            },
            recorded: Some(binding.foreground.clone()),
            file,
            controller: Some(ControllerDelivery {
                path: path.to_path_buf(),
                generation,
                binding,
                session_id: controller.session_id,
            }),
        },
        judged,
    ))
}

/// How a delivery ended. A paste alone settles nothing: `confirmed` is a
/// matching text the harness wrote in a user turn after the cursor,
/// `unconfirmed` the bound passed with no such turn, `limit` a session with
/// no confirmable route, into which nothing is typed, `pasted` a line typed
/// into a transport's pane, which nothing here can confirm.
#[derive(Debug, Serialize)]
#[serde(tag = "delivery", rename_all = "kebab-case")]
enum Delivery {
    /// `--no-paste`: the state read and the bound file's turn count.
    Read {
        state: State,
        file: PathBuf,
        turns: u64,
    },
    Confirmed {
        outcome: Outcome,
        route: &'static str,
        pane: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        bytes: Option<usize>,
        file: PathBuf,
        turns_before: u64,
        turns_after: u64,
    },
    Unconfirmed {
        outcome: Outcome,
        cause: &'static str,
        pane: String,
        file: PathBuf,
        turns_before: u64,
    },
    Limit {
        harness: Harness,
        cause: &'static str,
    },
    /// `cause` is `transport` for a paste tmux answered, `paste-unanswered`
    /// for one it did not, which may still stand in the pane.
    Pasted {
        outcome: Outcome,
        cause: &'static str,
        pane: String,
        bytes: usize,
    },
    /// `--key`: the key pressed into the dialog the screen read.
    Pressed { pane: String, key: String },
}

/// How often the session file is read for the confirming turn.
const TURN_POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
enum DeliveryInput<'a> {
    Read,
    Paste(&'a str),
    Match(&'a str),
    Digest(u32),
}

struct PendingTranscript<'a> {
    home: &'a Path,
    cwd: &'a Path,
    id: &'a str,
}

struct DeliveryTranscript<'a> {
    file: PathBuf,
    pending: Option<PendingTranscript<'a>>,
}

impl DeliveryTranscript<'_> {
    fn texts_after(&mut self, harness: Harness, cursor: u64) -> Result<Vec<String>> {
        if let Some(pending) = &self.pending {
            match session::fixed_id_file(harness, pending.home, pending.cwd, pending.id) {
                Reading::Live(file) => {
                    self.file = file;
                    self.pending = None;
                }
                Reading::Gone => return Ok(Vec::new()),
                Reading::Unreadable { cause } => {
                    return Err(Error::refused(
                        "session-store-unreadable",
                        &[
                            ("home", &pending.home.display().to_string()),
                            ("cause", cause),
                        ],
                    ));
                }
            }
        }
        session::user_texts_after(harness, &self.file, cursor)
    }
}

/// A receipt matches text in the bound session after the cursor. Checking
/// a receipt needs no idle composer because it types nothing.
fn deliver(
    session: &Session,
    judged: Judged,
    input: DeliveryInput<'_>,
    force: bool,
    turns_before: Option<u64>,
    bound: Duration,
) -> Result<Delivery> {
    let pane_id = session.pane.id();
    if force && matches!(session.pane, RecordedTarget::Herdr { .. }) {
        return Err(Error::refused("hc-force-unsupported", &[]));
    }
    match &judged.pane {
        Reading::Live(_) => {}
        Reading::Gone => return Err(Error::refused("pane-gone", &[("pane", pane_id)])),
        Reading::Unreadable { cause } => {
            return Err(Error::refused(
                "pane-unreadable",
                &[("pane", pane_id), ("cause", cause)],
            ));
        }
    }
    if !force
        && matches!(input, DeliveryInput::Read | DeliveryInput::Paste(_))
        && judged.state != State::Idle
    {
        let word = serde_json::to_value(&judged.state)
            .ok()
            .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_owned))
            .unwrap_or_else(|| "unjudged".to_owned());
        return Err(Error::refused(
            "deliver-refused",
            &[("pane", pane_id), ("state", &word)],
        ));
    }
    let harness = session.harness;
    let text = match input {
        DeliveryInput::Paste(text) | DeliveryInput::Match(text) => {
            Some(text.trim_end_matches('\n'))
        }
        DeliveryInput::Read | DeliveryInput::Digest(_) => None,
    };
    // A line that never reached the pane is refused as unsent, so the
    // caller may type it again; a paste asked and not answered may stand in
    // the pane, and only its turn says whether it went in.
    let paste = |text: &str| match &session.pane {
        RecordedTarget::Tmux(pane) => host::load_line(pane, text)
            .map_err(|e| Error::refused("paste-unsent", &[("cause", e.key())]))?
            .paste(),
        RecordedTarget::Herdr { terminal, original } => {
            let Some(ProcessReading::Harness { identity }) = &judged.reading else {
                return Err(Error::refused("hc-foreground-mismatch", &[]));
            };
            session.act(|| terminal.send(original, identity, session.controller.is_some(), text))
        }
    };
    let mut pending = None;
    let file = match &session.file {
        SessionFile::Transport => {
            let Some(text) = text else {
                unreachable!("clap refuses --no-paste with --transport")
            };
            let text = text.trim_end_matches('\n');
            let cause = match paste(text) {
                Ok(()) => "transport",
                Err(error) if error.key() == "paste-unsent" => return Err(error),
                Err(_) => "paste-unanswered",
            };
            return Ok(Delivery::Pasted {
                outcome: Outcome::Unconfirmed,
                cause,
                pane: pane_id.to_owned(),
                bytes: text.len(),
            });
        }
        SessionFile::Bound(path) => path.clone(),
        SessionFile::Unbound => {
            return Ok(Delivery::Limit {
                harness,
                cause: "session-unbound",
            });
        }
        SessionFile::ById(controller::NativeLookup {
            home,
            cwd,
            session_id: id,
            ..
        }) => {
            let Some(home) = home else {
                return Ok(Delivery::Limit {
                    harness,
                    cause: "home-unknown",
                });
            };
            match session::fixed_id_file(harness, home, cwd, id) {
                Reading::Live(path) => path,
                // A fixed-id writer may create its file on the first
                // turn. Keep the legacy path in an absent-file receipt,
                // and locate the actual transcript as soon as it stands.
                Reading::Gone => match session::fixed_file(harness, home, cwd, id) {
                    Some(path) => {
                        pending = Some(PendingTranscript { home, cwd, id });
                        path
                    }
                    None => {
                        return Ok(Delivery::Limit {
                            harness,
                            cause: "session-file-absent",
                        });
                    }
                },
                Reading::Unreadable { cause } => {
                    return Err(Error::refused(
                        "session-store-unreadable",
                        &[("home", &home.display().to_string()), ("cause", cause)],
                    ));
                }
            }
        }
    };
    let before = match turns_before {
        Some(n) => n,
        None if pending.is_some() => 0,
        None => session::user_turns(harness, &file)? as u64,
    };
    if matches!(input, DeliveryInput::Read) {
        return Ok(Delivery::Read {
            state: judged.state,
            file,
            turns: before,
        });
    }
    let mut transcript = DeliveryTranscript { file, pending };
    let expected = text.map(session::normalize_user_text);
    let pasted = if let DeliveryInput::Paste(_) = input {
        paste(text.expect("a paste has text"))
    } else {
        Ok(())
    };
    let deadline = Instant::now() + bound;
    let unconfirmed = |file: &Path, cause: &'static str| Delivery::Unconfirmed {
        outcome: Outcome::Unconfirmed,
        cause,
        pane: pane_id.to_owned(),
        file: file.to_path_buf(),
        turns_before: before,
    };
    if let Err(error) = pasted {
        if host::paste_was_unsent(&error) {
            if error.key() == "paste-unsent" {
                return Err(error);
            }
            return Err(Error::refused("paste-unsent", &[("cause", error.key())]));
        }
        return Ok(unconfirmed(&transcript.file, "paste-unanswered"));
    }
    loop {
        let rows = match transcript.texts_after(harness, before) {
            Ok(rows) => rows,
            Err(_) if matches!(input, DeliveryInput::Paste(_)) => {
                return Ok(unconfirmed(&transcript.file, "session-turns-unreadable"));
            }
            Err(error) => return Err(error),
        };
        if rows.iter().any(|row| match input {
            DeliveryInput::Paste(_) | DeliveryInput::Match(_) => Some(row) == expected.as_ref(),
            DeliveryInput::Digest(digest) => session::text_digest(row) == digest,
            DeliveryInput::Read => unreachable!("a count read returns before matching"),
        }) {
            return Ok(Delivery::Confirmed {
                outcome: Outcome::Confirmed,
                route: if matches!(input, DeliveryInput::Paste(_)) {
                    "pane-paste"
                } else {
                    "session-read"
                },
                pane: pane_id.to_owned(),
                bytes: text.map(str::len),
                file: transcript.file,
                turns_before: before,
                turns_after: before + rows.len() as u64,
            });
        }
        match session.pane.present() {
            Reading::Live(_) => {}
            Reading::Gone => return Ok(unconfirmed(&transcript.file, "pane-gone")),
            Reading::Unreadable { .. } => {
                return Ok(unconfirmed(&transcript.file, "pane-unreadable"));
            }
        }
        if Instant::now() >= deadline {
            let cause = if rows.is_empty() {
                "turn-pending"
            } else {
                "turn-unmatched"
            };
            return Ok(unconfirmed(&transcript.file, cause));
        }
        std::thread::sleep(TURN_POLL);
    }
}

/// The client a transport's pane runs, the one foreground a key is pressed
/// through into a session on another machine.
const TRANSPORT_CLIENT: &str = "ssh";

/// Press `key` into the dialog `judged` read on the session's pane. The
/// pane is never the caller's own, its foreground is the harness (a
/// transport's client for a transport), and the screen reads a dialog:
/// a key into a composer or a turn lands in the harness's input as typing,
/// so every other state refuses, as a paste does. A refusal presses nothing.
#[allow(
    clippy::disallowed_methods,
    reason = "the session command's own delivery: one key into the dialog its judge read on the pane"
)]
fn press(session: &Session, judged: &Judged, key: &str) -> Result<Delivery> {
    let pane_id = session.pane.id();
    let fields = match &judged.pane {
        Reading::Live(fields) => fields,
        Reading::Gone => return Err(Error::refused("pane-gone", &[("pane", pane_id)])),
        Reading::Unreadable { cause } => {
            return Err(Error::refused(
                "pane-unreadable",
                &[("pane", pane_id), ("cause", cause)],
            ));
        }
    };
    let own = match &session.pane {
        RecordedTarget::Tmux(pane) => callers_pane(pane),
        RecordedTarget::Herdr { terminal, .. } => std::env::var(host::HERDR_TERMINAL_VAR)
            .is_ok_and(|value| value == format!("{}/{}", terminal.core.id(), pane_id)),
    };
    if own {
        return Err(Error::refused("pane-self", &[("pane", pane_id)]));
    }
    let transport = matches!(session.file, SessionFile::Transport);
    // A transport's judge took the caller's word for the far harness; the
    // client in its foreground is read here.
    let reading = if transport {
        let ObservedPane::Tmux(fields) = fields else {
            unreachable!("only tmux transports")
        };
        observe::foreground(fields.pid, &|name| name == TRANSPORT_CLIENT, None)
    } else {
        judged.reading.clone().unwrap_or(ProcessReading::Unread {
            cause: "pane-unread",
        })
    };
    let running = match &reading {
        ProcessReading::Harness { .. } => None,
        ProcessReading::ShellsOnly => Some("shells".to_owned()),
        ProcessReading::ForegroundShell { name } | ProcessReading::ForegroundOther { name, .. } => {
            Some(name.clone())
        }
        ProcessReading::HarnessUp | ProcessReading::Unread { .. } => Some("unread".to_owned()),
    };
    if let Some(running) = running {
        let expected = if transport {
            TRANSPORT_CLIENT
        } else {
            session.harness.name()
        };
        return Err(Error::refused(
            "process-mismatch",
            &[
                ("pane", pane_id),
                ("expected", expected),
                ("running", &running),
            ],
        ));
    }
    match &judged.state {
        State::Asking {
            dialog:
                dialog @ (observe::Dialog::AutoModeMigration | observe::Dialog::AutocompactDefault),
        } => {
            return Err(Error::refused(
                "deliver-refused",
                &[
                    ("pane", pane_id),
                    ("state", "asking"),
                    (
                        "dialog",
                        dialog.step().expect("protected dialog has a step"),
                    ),
                ],
            ));
        }
        State::Asking { .. } | State::RateLimitSwitch => {}
        State::Idle
        | State::Working
        | State::Walled { .. }
        | State::ManagedPolicyFailed
        | State::Exited
        | State::Unjudged { .. } => {
            let word = serde_json::to_value(&judged.state)
                .ok()
                .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_owned))
                .unwrap_or_else(|| "unjudged".to_owned());
            return Err(Error::refused(
                "deliver-refused",
                &[("pane", pane_id), ("state", &word)],
            ));
        }
    }
    match &session.pane {
        RecordedTarget::Tmux(pane) => host::send_key(pane, key),
        RecordedTarget::Herdr { terminal, original } => {
            let ProcessReading::Harness { identity } = reading else {
                unreachable!("foreground was judged above")
            };
            session.act(|| terminal.press(original, &identity, session.controller.is_some(), key))
        }
    }
    .map_err(|error| {
        if error.key() == "hc-key-unconfirmed" {
            Error::refused(
                "key-unconfirmed",
                &[
                    ("pane", pane_id),
                    ("next", "read the dialog before retrying"),
                ],
            )
        } else {
            Error::refused("key-unsent", &[("pane", pane_id), ("cause", error.key())])
        }
    })?;
    Ok(Delivery::Pressed {
        pane: pane_id.to_owned(),
        key: key.to_owned(),
    })
}

/// Whether `pane` is the one this command runs in: `$TMUX_PANE` on the
/// server whose pid `$TMUX` names.
fn callers_pane(pane: &host::Pane) -> bool {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let (Some(own), Some(tmux)) = (var("TMUX_PANE"), var("TMUX")) else {
        return false;
    };
    let server = tmux
        .split(',')
        .nth(1)
        .and_then(|pid| pid.parse::<u32>().ok());
    own == pane.id && server == Some(pane.server.pid)
}

fn copilot_context_words(home: PathBuf, model: String) -> Result<Value> {
    let mut intent = LaunchIntent {
        harness: Harness::Copilot,
        home: Some(home),
        account: None,
        cwd: std::env::current_dir().map_err(|e| Error::io("read", ".", e))?,
        model: Some(model),
        effort: None,
        agent: None,
        repo: None,
        permission: launch::Permission::Native,
        question_tool: launch::QuestionTool::Off,
        compaction: launch::Compaction::Native,
        brief: launch::Brief::None,
        resume: None,
        session_id: None,
        env: Default::default(),
        // The standalone query reads the named home's login. Both tokens
        // otherwise outrank the stored login.
        // https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/authenticate-copilot-cli#how-copilot-cli-stores-credentials
        env_remove: vec!["GH_TOKEN".to_owned(), "GITHUB_TOKEN".to_owned()],
        compaction_env: None,
        extra_args: Vec::new(),
        program: None,
        grants: None,
        claude_sign_in: None,
        context_tier: launch::ContextTier::Native,
    };
    launch::build_local(&mut intent)?;
    let words = intent.context_tier.copilot_words().map_err(|cause| {
        Error::refused(launch::COPILOT_MODEL_LIST_UNAVAILABLE, &[("cause", cause)])
    })?;
    Ok(serde_json::json!({ "words": words }))
}

fn pi_hand_start_root(home: Option<PathBuf>) -> Option<PathBuf> {
    let profile = home.or_else(|| {
        std::env::var_os(Harness::Pi.home_var())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    });
    let root = if let Some(profile) = profile {
        let name = profile.to_str()?;
        match name {
            "~" => PathBuf::from(std::env::var_os("HOME")?),
            name if name.starts_with("~/") => {
                PathBuf::from(std::env::var_os("HOME")?).join(name[2..].trim_start_matches('/'))
            }
            _ => profile,
        }
    } else {
        session::default_home(Harness::Pi)?
    };
    if !root.is_absolute() || root.to_str().is_none() {
        return None;
    }

    // Pi resolves the trust store's path lexically. Letting the filesystem
    // resolve a parent component after a symlink could read a different store.
    let mut normalized = PathBuf::from("/");
    for component in root.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
            Component::Prefix(_) => return None,
            Component::CurDir | Component::RootDir => {}
        }
    }
    Some(normalized)
}

fn launch_host(cwd: &Path) -> Result<settings::LaunchHost> {
    let roots = settings::roots(cwd)?;
    let environment: Vec<_> = std::env::vars_os().collect();
    let keys = settings::Keys {
        read: &[],
        load: &[settings::LAUNCH_HOST_KEY],
    };
    let values = settings::layered(&roots.project, &environment, true, &keys)?;
    settings::LaunchHost::read(&values)
}

fn stop_herdr(
    terminal: &host::HerdrTerminal,
    original: &Identity,
) -> Result<(process::Stop, Close)> {
    use host::HerdrProgram as Program;
    let program = match terminal.detail() {
        Reading::Live(detail) => detail.program(original.pid),
        Reading::Gone => return Ok((process::Stop::AlreadyGone, Close::AlreadyGone)),
        Reading::Unreadable { cause } => {
            return Err(Error::refused("pane-unreadable", &[("cause", cause)]));
        }
    };
    match program {
        Program::Live => {
            terminal.stop(original)?;
            Ok((process::Stop::Stopped { signaled: 1 }, Close::Closed))
        }
        Program::Exited { .. } | Program::Stopped => {
            Ok((process::Stop::AlreadyGone, Close::AlreadyGone))
        }
        Program::Lost => Ok((
            process::Stop::AlreadyGone,
            Close::Unreadable {
                cause: "hc-program-mismatch".to_owned(),
            },
        )),
        Program::Unreadable => Err(Error::refused("hc-program-unreadable", &[])),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the session command's own launch and exact stop of the one session its record names"
)]
fn run(cli: Cli) -> Result<serde_json::Value> {
    match cli.verb {
        Verb::Version => Ok(serde_json::json!({
            "protocol": protocol::PROTOCOL,
            "crate": env!("CARGO_PKG_VERSION"),
            "read_compatibility": READ_COMPATIBILITY,
        })),
        Verb::Probe { harness: name } => {
            let targets: Vec<Harness> = match name {
                Some(n) => vec![Harness::named(&n)?],
                None => Harness::ALL.to_vec(),
            };
            let mut rows = Vec::new();
            for h in targets {
                match harness::probe(h) {
                    Ok(installed) => rows.push(serde_json::to_value(installed).unwrap_or_default()),
                    Err(e) => rows.push(serde_json::json!({
                        "harness": h.name(),
                        "missing": protocol::diagnostic_line(&e),
                    })),
                }
            }
            Ok(serde_json::Value::Array(rows))
        }
        Verb::CopilotContextWords { home, model } => copilot_context_words(home, model),
        Verb::CopilotToken { home } => copilot_token(&home),
        Verb::UnattendedWords {
            harness,
            controller,
            hand_start,
            home,
        } => {
            let harness = Harness::named(&harness)?;
            let mut words = harness.settings_words_for(controller);
            if let Some(dir) = hand_start.filter(|_| harness == Harness::Pi)
                && !pi_hand_start_root(home)
                    .is_some_and(|root| trust::pi_is_preapproved(&root, &dir))
            {
                words.retain(|word| *word != harness::PI_APPROVE_WORD);
            }
            words.extend(harness.question_off_words());
            let env: BTreeMap<_, _> = harness.settings_env().iter().copied().collect();
            Ok(serde_json::json!({ "words": words, "env": env }))
        }
        Verb::Launch {
            intent,
            record: record_path,
            socket,
            session,
            window_name,
        } => {
            let tmux_selected = socket.is_some() || session.is_some();
            // A pending Herdr attempt owns its path even if the caller's
            // settings changed. The ordinary launch arms still decide
            // existing-file failures, including the legacy tmux unwind.
            if record::read_value(&record_path).is_ok_and(|value| {
                value.is_some_and(|value| value["pane"]["host"] == "herdr-opening")
            }) {
                if tmux_selected {
                    return Err(launch_held("tmux-selector-conflicts-with-pending-herdr"));
                }
                let (record, _, _) = read_record(&record_path)?;
                return Ok(herdr_launch_reply(record));
            }
            let text =
                std::fs::read_to_string(&intent).map_err(|e| Error::io("read", &intent, e))?;
            let mut intent: LaunchIntent =
                serde_json::from_str(&text).map_err(|source| Error::Json {
                    path: intent.clone(),
                    source,
                })?;
            let terminal_host = if tmux_selected {
                settings::LaunchHost::Tmux
            } else {
                if intent.cwd.is_relative() {
                    intent.cwd = std::fs::canonicalize(&intent.cwd).map_err(|error| {
                        Error::io("resolve launch directory", &intent.cwd, error)
                    })?;
                }
                launch_host(&intent.cwd)?
            };
            if terminal_host == settings::LaunchHost::Herdr
                && !std::fs::metadata(&intent.cwd)
                    .map_err(|error| Error::io("read launch directory", &intent.cwd, error))?
                    .is_dir()
            {
                return Err(Error::refused(
                    "launch-directory-invalid",
                    &[("path", &intent.cwd.display().to_string())],
                ));
            }
            intent.claude_sign_in = claude_sign_in(&intent)?;
            prepare_home(&mut intent)?;
            let mut command = launch::build_local(&mut intent)?;
            unset_in_wrapper(&mut command, &intent.env_remove);
            let confinement = command
                .confinement
                .as_ref()
                .map(agent_runtime::confine::Confinement::answer);
            agent_runtime::effects::admit_unconfined(
                intent.harness,
                confinement,
                &std::env::vars_os().collect::<Vec<_>>(),
            )?;
            if let Some(brief) = &command.brief_path
                && !brief.is_file()
            {
                return Err(Error::refused(
                    "brief-file-missing",
                    &[("path", &brief.display().to_string())],
                ));
            }
            // The leads that stand before the window opens, so the one that
            // appears after it is the launch's own. A store that cannot be
            // read is no baseline: the launch is refused before any window
            // opens rather than recording a floor it does not have.
            let baseline = match intent
                .home
                .clone()
                .or_else(|| session::default_home(intent.harness))
            {
                Some(home) if intent.session_id.is_none() => {
                    match session::lead_ids(intent.harness, &home, &intent.cwd) {
                        Reading::Live(ids) => Some(ids),
                        Reading::Gone => Some(Vec::new()),
                        Reading::Unreadable { cause } => {
                            return Err(Error::refused(
                                "baseline-unreadable",
                                &[("home", &home.display().to_string()), ("cause", cause)],
                            ));
                        }
                    }
                }
                Some(_) | None => None,
            };
            let launched_at = clock::now();
            let mut fields = LaunchFields {
                harness: intent.harness,
                intent,
                command_line: String::new(),
                launched_at,
                herdr_attempt: None,
                harness_process: None,
                native_session: None,
                baseline,
                confinement,
                copilot_model_list_unavailable: command.copilot_model_list_unavailable.clone(),
                stopped: None,
            };
            if terminal_host == settings::LaunchHost::Herdr {
                let rec = start_herdr(&record_path, &command, fields)?;
                return Ok(herdr_launch_reply(rec));
            }
            let session = session.ok_or_else(|| Error::refused("tmux-session-missing", &[]))?;
            let socket = match socket {
                Some(socket) => socket,
                None => host::ambient_socket()?,
            };
            let server = host::server(&socket)?;
            if !host::session_present(&server, &session)? {
                return Err(Error::refused(
                    "tmux-session-missing",
                    &[
                        ("session", &session),
                        ("socket", &socket.display().to_string()),
                    ],
                ));
            }
            let start = command.prepare_tmux()?;
            fields.command_line.clone_from(&start.line);
            let pane = match host::new_window(&server, &session, &window_name, &fields.intent.cwd) {
                Ok(pane) => pane,
                // A `new-window` that failed after its window opened named
                // the pane, which holds only its shell and no record names:
                // it is closed by its exact id, as a failed record write
                // closes it below.
                Err(host::WindowFailed {
                    error,
                    opened: Some(pane),
                }) => {
                    return Err(match host::kill_window(&pane) {
                        Close::Closed | Close::AlreadyGone => error,
                        Close::Unreadable { cause } => Error::refused(
                            "launch-window-unclosed",
                            &[
                                ("cause", error.key()),
                                ("close", &cause),
                                ("session", &pane.session),
                                ("window", &pane.window),
                                ("pane", &pane.id),
                            ],
                        ),
                    });
                }
                // A `new-window` that started and gave no answer may have
                // opened the window, and names no pane a record could hold:
                // the refusal says so, with the session and the window's name
                // to find it by.
                Err(host::WindowFailed {
                    error:
                        e @ Error::External {
                            operation: "new-window",
                            ..
                        },
                    opened: None,
                }) => {
                    return Err(Error::refused(
                        "launch-window-unanswered",
                        &[
                            ("cause", &e.to_string()),
                            ("session", &session),
                            ("window", &window_name),
                        ],
                    ));
                }
                Err(host::WindowFailed {
                    error,
                    opened: None,
                }) => return Err(error),
            };
            let rec = LaunchRecord {
                pane: RecordedTarget::Tmux(pane.clone()),
                fields,
            };
            // The record names the window before its line is typed, so an
            // `inspect` or a `stop` reads what the launch opened whatever
            // the answer to the line. A window nothing was typed into is
            // closed by its exact id where the record cannot stand or the
            // line never reached it.
            if let Err(e) = write_record(&record_path, &rec, &Map::new(), Expect::Absent) {
                // A window whose close cannot be read may stand holding only
                // its shell, which no record names: the refusal names it.
                return Err(match host::kill_window(&pane) {
                    Close::Closed | Close::AlreadyGone => e,
                    Close::Unreadable { cause } => Error::refused(
                        "launch-window-unclosed",
                        &[
                            ("cause", e.key()),
                            ("close", &cause),
                            ("session", &pane.session),
                            ("window", &pane.window),
                            ("pane", &pane.id),
                        ],
                    ),
                });
            }
            let script = record_path.with_added_extension("launch");
            let input = start.publish_inputs().map_err(|error| error.to_string());
            let loaded = match input.and_then(|()| {
                let line = write_tmux_launch(&script, &start.line, true)
                    .map_err(|error| error.to_string())?;
                host::load_line(&pane, &line).map_err(|error| {
                    let _ = std::fs::remove_file(&script);
                    error.key().to_owned()
                })
            }) {
                Ok(loaded) => loaded,
                Err(cause) => {
                    let record = record_path.display().to_string();
                    return Err(match host::kill_window(&pane) {
                        Close::Closed | Close::AlreadyGone => {
                            let _ = std::fs::remove_file(&record_path);
                            Error::refused("launch-line-unsent", &[("cause", &cause)])
                        }
                        Close::Unreadable { .. } => Error::refused(
                            "launch-line-unsent",
                            &[("cause", &cause), ("record", &record)],
                        ),
                    });
                }
            };
            if let Err(e) = loaded.paste() {
                if host::paste_was_unsent(&e) {
                    let _ = std::fs::remove_file(&script);
                }
                return Err(Error::refused(
                    "launch-line-unanswered",
                    &[
                        ("cause", e.key()),
                        ("record", &record_path.display().to_string()),
                    ],
                ));
            }
            Ok(serde_json::to_value(LaunchRecord {
                pane: &pane,
                fields: &rec.fields,
            })
            .unwrap_or_default())
        }
        Verb::Inspect {
            record: record_path,
        } => {
            let (mut rec, revision, extra) = read_record(&record_path)?;
            let inspection = inspect(&mut rec)?;
            write_record(&record_path, &rec, &extra, Expect::Revision(revision))?;
            Ok(serde_json::to_value(inspection).unwrap_or_default())
        }
        Verb::Deliver {
            record: record_path,
            controller_record,
            controller_generation,
            controller_binding,
            controller_lookup,
            file,
            line,
            line_digest,
            key,
            force,
            account_room,
            transport,
            harness,
            program,
            socket,
            server_pid,
            server_start,
            pane,
            pid,
            start,
            home,
            cwd,
            session_id,
            turns_before,
            no_paste,
            bound_secs,
        } => {
            // A key outside the set is refused before any pane is read.
            if let Some(key) = &key
                && !host::KEYS.contains(&key.as_str())
            {
                return Err(Error::refused("key-invalid", &[("key", key)]));
            }
            let text = match (&file, line) {
                _ if key.is_some() => None,
                (Some(file), None) => {
                    Some(std::fs::read_to_string(file).map_err(|e| Error::io("read", file, e))?)
                }
                (None, Some(line)) => Some(line),
                (None, None) if no_paste => None,
                (None, None) => {
                    return Err(Error::refused("deliver-text-missing", &[]));
                }
                (Some(_), Some(_)) => unreachable!("clap refuses --file with --line"),
            };
            let (session, judged) = if let Some(path) = controller_record {
                let expected = controller_binding
                    .as_deref()
                    .map(serde_json::from_str::<host::HerdrController>)
                    .transpose()
                    .map_err(|_| Error::refused("hc-adoption-binding-invalid", &[]))?;
                let lookup = controller_lookup
                    .as_deref()
                    .map(serde_json::from_str::<controller::NativeLookup>)
                    .transpose()
                    .map_err(|_| Error::refused("hc-adoption-lookup-invalid", &[]))?;
                controller_session(
                    &path,
                    controller_generation.expect("clap requires a generation"),
                    expected.as_ref().zip(session_id.as_deref()),
                    lookup.as_ref(),
                )?
            } else {
                match (record_path, harness) {
                    (Some(path), None) => recorded_session(&path)?,
                    (None, Some(name)) => {
                        let harness = Harness::named(&name)?;
                        let (Some(socket), Some(server_pid), Some(pane), Some(cwd)) =
                            (socket, server_pid, pane, cwd)
                        else {
                            unreachable!("clap requires the pane and session facts with --harness")
                        };
                        let recorded = match (pid, start) {
                            (Some(pid), Some(start)) => Some(Identity { pid, start }),
                            (None, _) => None,
                            (Some(_), None) => unreachable!("clap requires --start with --pid"),
                        };
                        let server = match server_start {
                            Some(start) => host::Server {
                                socket,
                                pid: server_pid,
                                start,
                            },
                            None => {
                                let live = host::recorded_server(&socket, server_pid.into())?;
                                if live.pid != server_pid {
                                    return Err(Error::refused(
                                        "server-unmatched",
                                        &[
                                            ("socket", &socket.display().to_string()),
                                            ("recorded", &server_pid.to_string()),
                                            ("live", &live.pid.to_string()),
                                        ],
                                    ));
                                }
                                live
                            }
                        };
                        let pane = host::Pane {
                            server,
                            id: pane,
                            window: String::new(),
                            session: String::new(),
                        };
                        let file = match (transport, session_id) {
                            (true, _) => SessionFile::Transport,
                            (false, Some(session_id)) => {
                                SessionFile::ById(controller::NativeLookup {
                                    harness,
                                    home: home.or_else(|| session::default_home(harness)),
                                    cwd,
                                    session_id,
                                })
                            }
                            (false, None) => SessionFile::Unbound,
                        };
                        let session = Session {
                            harness,
                            program,
                            pane: RecordedTarget::Tmux(pane.clone()),
                            recorded,
                            file,
                            controller: None,
                        };
                        let owns = |name: &str| {
                            session
                                .harness
                                .owns_process_of(session.program.as_deref(), name)
                        };
                        let judged = judge_pane(
                            session.harness,
                            &owns,
                            &pane,
                            session.recorded.as_ref(),
                            account_room.then_some(true),
                            transport,
                        )?;
                        (session, judged)
                    }
                    (None, None) => return Err(Error::refused("deliver-session-missing", &[])),
                    (Some(_), Some(_)) => unreachable!("clap refuses --record with --harness"),
                }
            };
            if let Some(key) = key {
                return Ok(
                    serde_json::to_value(press(&session, &judged, &key)?).unwrap_or_default()
                );
            }
            Ok(serde_json::to_value(deliver(
                &session,
                judged,
                match (text.as_deref(), no_paste, line_digest) {
                    (_, true, Some(digest)) => DeliveryInput::Digest(digest),
                    (Some(text), true, None) => DeliveryInput::Match(text),
                    (Some(text), false, None) => DeliveryInput::Paste(text),
                    (None, true, None) => DeliveryInput::Read,
                    _ => unreachable!("clap and the text read constrain the delivery input"),
                },
                force,
                turns_before,
                Duration::from_secs(bound_secs),
            )?)
            .unwrap_or_default())
        }
        Verb::Stop {
            record: record_path,
            grace_secs,
        } => {
            let (mut rec, revision, extra) = read_record(&record_path)?;
            let pane = match &rec.pane {
                RecordedTarget::Tmux(pane) => pane,
                RecordedTarget::Herdr { terminal, original } => {
                    let (outcome, window) = stop_herdr(terminal, original)?;
                    rec.fields.stopped = Some(StopRecord {
                        at: clock::now(),
                        outcome: outcome.clone(),
                        window: window.clone(),
                    });
                    write_record(&record_path, &rec, &extra, Expect::Revision(revision))?;
                    return Ok(serde_json::json!({"stop": outcome, "window": window}));
                }
            };
            let grace = Duration::from_secs(grace_secs);
            // The recorded harness, else the one read in the pane now; a
            // read that fails stops nothing and refuses with its cause.
            let identity = match rec.fields.harness_process.clone() {
                Some(id) => Reading::Live(id),
                None => harness_identity(&rec, pane),
            };
            let outcome = match identity {
                Reading::Live(id) => process::stop_tree(&id, &owns(&rec), grace)?,
                Reading::Gone => process::Stop::AlreadyGone,
                Reading::Unreadable { cause } => {
                    return Err(Error::refused(
                        "harness-unreadable",
                        &[("pane", &pane.id), ("cause", cause)],
                    ));
                }
            };
            // The window is the launch's own: closed whole, and only once
            // the stop confirmed every process it names ended.
            let window = match &outcome {
                process::Stop::Stopped { .. } | process::Stop::AlreadyGone => {
                    host::kill_window(pane)
                }
                process::Stop::IdentityStale
                | process::Stop::Timeout { .. }
                | process::Stop::Unreadable { .. } => Close::Unreadable {
                    cause: "stop-unconfirmed".to_owned(),
                },
            };
            if matches!(window, Close::Closed | Close::AlreadyGone) {
                let _ = std::fs::remove_file(record_path.with_added_extension("launch"));
            }
            rec.fields.stopped = Some(StopRecord {
                at: clock::now(),
                outcome: outcome.clone(),
                window: window.clone(),
            });
            write_record(&record_path, &rec, &extra, Expect::Revision(revision))?;
            Ok(serde_json::json!({
                "stop": outcome,
                "window": window,
            }))
        }
        Verb::Judge {
            screen,
            harness: name,
            process: reading,
        } => {
            let h = Harness::named(&name)?;
            let text =
                std::fs::read_to_string(&screen).map_err(|e| Error::io("read", &screen, e))?;
            let reading = match reading.as_str() {
                "shells-only" => ProcessReading::ShellsOnly,
                "harness-up" => ProcessReading::HarnessUp,
                "unread" => ProcessReading::Unread {
                    cause: "caller-asserted",
                },
                other => {
                    return Err(Error::refused(
                        "process-reading-unknown",
                        &[("value", other)],
                    ));
                }
            };
            Ok(observe::observe_pane(&text, h, &reading, None).reply())
        }
        Verb::SessionFile {
            harness: name,
            home,
            cwd,
            id,
            activity,
        } => {
            let h = Harness::named(&name)?;
            let mut last_activity = None;
            let mut reply = match session::fixed_id_file(h, &home, &cwd, &id) {
                Reading::Live(file) => {
                    if activity {
                        last_activity = session::last_activity(h, &home, &cwd, &id, &file);
                    }
                    serde_json::json!({"reading": "live", "file": file})
                }
                Reading::Gone => serde_json::json!({"reading": "gone"}),
                Reading::Unreadable { cause } => {
                    serde_json::json!({"reading": "unreadable", "cause": cause})
                }
            };
            if activity {
                reply["last_activity"] = serde_json::json!(last_activity);
            }
            Ok(reply)
        }
        Verb::Rows {
            op: RowsOp::Verdict { kind, file },
        } => rows_verdict(&kind, &file),
        // The readings print whole: `live` with the identity, `gone`, or
        // `unreadable` with its cause.
        Verb::Process { op } => match op {
            ProcessOp::Identity { pid } => {
                Ok(serde_json::to_value(process::identity(pid)).unwrap_or_default())
            }
            ProcessOp::Live { pid, start } => Ok(serde_json::to_value(process::still_runs(
                &Identity { pid, start },
            ))
            .unwrap_or_default()),
            ProcessOp::Lead {
                record,
                account,
                worker_view,
                worker_status_fd,
                worker_network,
                worker_grant,
                command,
            } => {
                let (program, args) = command
                    .split_first()
                    .expect("clap requires PROGRAM after --");
                let file = match record {
                    GroupRecord {
                        file: Some(file), ..
                    } if account.is_some() => {
                        // Retired for `--worker`, which places the record
                        // itself; it still leads until the next major
                        // release.
                        let _ = writeln!(
                            std::io::stderr().lock(),
                            "agent-runtime: form-retired form=--file+--account use=--worker+--account"
                        );
                        counted_worker_file(&file)?;
                        file
                    }
                    record => record.path()?,
                };
                if let Some(paths) = worker_view {
                    return lead_worker(
                        &file,
                        &paths,
                        &command,
                        worker_status_fd,
                        worker_network,
                        worker_grant.as_ref(),
                    );
                }
                Err(agent_runtime::group::lead(
                    &file,
                    account.as_deref(),
                    program,
                    args,
                ))
            }
            ProcessOp::WorkerGate { contract, command } => Err(
                agent_runtime::confine::WorkerGate::enter(&contract, &command),
            ),
            ProcessOp::WorkerSeat {
                harness,
                from,
                to,
                access_only,
            } => worker_seat(harness, &from, &to, access_only),
            ProcessOp::Group { record, member } => {
                agent_runtime::group::reading(&record.path()?, member)
            }
            ProcessOp::Stop { record, grace_secs } => {
                let grace = Duration::from_secs(grace_secs);
                let named = record.worker.is_some();
                let path = record.path()?;
                if named {
                    agent_runtime::group::stop_worker(&path, grace)
                } else {
                    agent_runtime::group::stop_worker_file(&path, grace)
                }
            }
        },
        Verb::Accounts { op } => accounts_verb(op),
        Verb::Controller { op } => controller_verb(op),
        Verb::Session { op } => session_verb(op),
        Verb::Subagent { op } => match op {
            SubagentOp::Spawn {
                harness,
                name,
                fallback_reason,
            } => Ok(serde_json::to_value(subagent::spawn(
                harness,
                &name,
                fallback_reason.as_deref(),
            )?)
            .unwrap_or_default()),
            SubagentOp::Room { harness } => {
                let home = std::env::var_os(harness.home_var())
                    .filter(|home| !home.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| session::default_home(harness));
                Ok(
                    serde_json::to_value(subagent::room(harness, home.as_deref())?)
                        .unwrap_or_default(),
                )
            }
        },
    }
}

/// What the hand-over's verbs read: the engine's, the launch's and the
/// hand-over's keys, the account keys the choice judges with, the homes an
/// accountless launch inherits, and the checkout the command runs in.
struct HandOverSettings {
    roots: settings::Roots,
    engine: settings::EngineSettings,
    launch: settings::LaunchSettings,
    controller: settings::ControllerSettings,
    accounts: AccountSettings,
    copilot_home: Option<String>,
    pi_root: Option<String>,
}

/// The Pi root an accountless Pi launch runs under.
const PI_ROOT_KEY: &str = "PI_CODING_AGENT_DIR";

impl HandOverSettings {
    fn load() -> Result<HandOverSettings> {
        let accounts = AccountSettings::load()?;
        let cwd = std::env::current_dir().map_err(|e| Error::io("read", ".", e))?;
        let roots = settings::roots(&cwd)?;
        let environment: Vec<(std::ffi::OsString, std::ffi::OsString)> =
            std::env::vars_os().collect();
        let keys = settings::Keys {
            read: &[settings::ENGINE_KEYS, &[COPILOT_HOME_KEY, PI_ROOT_KEY]],
            load: &[],
        };
        let values = settings::layered(&roots.project, &environment, true, &keys)?;
        Ok(HandOverSettings {
            engine: settings::EngineSettings::read(&values),
            launch: settings::LaunchSettings::read(&values),
            controller: settings::ControllerSettings::read(&values),
            copilot_home: values.get(COPILOT_HOME_KEY).map(str::to_owned),
            pi_root: values.get(PI_ROOT_KEY).map(str::to_owned),
            accounts,
            roots,
        })
    }

    fn effect_settings(&self) -> controller::effect::Settings<'_> {
        controller::effect::Settings {
            engine: &self.engine,
            launch: &self.launch,
            controller: &self.controller,
            // A controller that is not orch's runs no other package's setup.
            inherited: agent_runtime::effects::prepare::Inherited {
                copilot_home: self.copilot_home.as_deref(),
                pi_root: self.pi_root.as_deref(),
                setups: &[],
                account_state: &self.accounts.state,
            },
            opener: |_, _| agent_runtime::effects::prepare::OpenerEnv::default(),
            opener_session: |_| Ok(None),
        }
    }
}

/// The sign-in of the named Claude home `intent` bills, as the reader
/// judges it ([`agent_runtime::accounts::usage::SignIn::launch`]), `None`
/// for an intent billing none: the setting is read from the current
/// directory's project only then, so a value that does not read refuses no
/// other launch.
fn claude_sign_in(intent: &LaunchIntent) -> Result<Option<launch::ClaudeSignIn>> {
    use agent_runtime::accounts::usage;
    let named = match intent
        .harness
        .billed(intent.model.as_deref().unwrap_or_default())
    {
        Some(Harness::Claude) if intent.harness == Harness::Claude => {
            intent.home.as_ref().or(intent.account.as_ref())
        }
        Some(Harness::Claude) => intent.account.as_ref(),
        Some(Harness::Codex | Harness::Copilot | Harness::Pi) | None => None,
    };
    let Some(home) = named else {
        return Ok(None);
    };
    let cwd = std::env::current_dir().map_err(|e| Error::io("read", ".", e))?;
    let roots = settings::roots(&cwd)?;
    let environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let keys = settings::Keys {
        read: &[settings::ENGINE_KEYS],
        load: &[],
    };
    let values = settings::layered(&roots.project, &environment, true, &keys)?;
    let files = usage::token_files(&settings::ControllerSettings::read(&values).account_tokens)?;
    let home = home.display().to_string();
    let now = clock::Clock::wall(&clock::SystemClock)
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    usage::sign_in(Harness::Claude, &home, &files, now)
        .launch(&home, &files)
        .map(Some)
}

/// A launch that names its account and no home runs, before its window
/// opens, under the home that account names with the trust record its
/// directory needs, as a lane's and a controller's do.
fn prepare_home(intent: &mut LaunchIntent) -> Result<()> {
    let (Some(account), None) = (intent.account.as_deref(), intent.home.as_ref()) else {
        return Ok(());
    };
    // Codex's preparation alone reads it: a value that does not read refuses
    // no other launch.
    let codex = intent.harness == Harness::Codex;
    let loaded = codex.then(AccountSettings::load).transpose()?;
    let home = agent_runtime::effects::prepare::opener_home(
        intent.harness,
        account,
        intent.model.as_deref(),
        &intent.cwd,
        launch::full_bypass(intent.harness, intent.permission, &intent.extra_args),
        loaded.as_ref().map(|loaded| &loaded.state),
    )?;
    if let Some(home) = home {
        intent.home = Some(home);
        intent.account = None;
    }
    Ok(())
}

/// Have a protected launch's wrapper unset the opener's NAMES. A name the launch
/// or its wrapper sets, and Git's numbered settings, which the line extends,
/// stay on it.
fn unset_in_wrapper(command: &mut launch::LaunchCommand, names: &[String]) {
    use agent_runtime::confine::{Confinement, Word};
    let Some(Confinement::Confined { wrapper }) = &mut command.confinement else {
        return;
    };
    for name in names {
        if command.env.contains_key(name)
            || command.env_files.contains_key(name)
            || wrapper.env.iter().any(|(set, _)| set == name)
            || name.starts_with("GIT_CONFIG_")
        {
            continue;
        }
        command.env_remove.retain(|listed| listed != name);
        let end = wrapper.words.len() - 1;
        wrapper.words.splice(
            end..end,
            ["--unsetenv", name].map(|word| Word::Plain(word.to_owned())),
        );
    }
}

/// A controller start launches no companion of agent-runtime's own: a
/// request naming one is the opener's, and refuses here.
fn no_companion(path: &Path) -> Result<controller::effect::CompanionFiles> {
    Err(Error::refused(
        "companion-unsupported",
        &[("record", &path.display().to_string())],
    ))
}

/// The hand-over's run over the record at `path`: its files beside the
/// record, its owner notice and its server as `reach` names them, its
/// outcomes through the controller's arm, its jobs through `controller job`.
fn hand_over_run<'a>(
    path: &'a Path,
    reach: agent_runtime::effects::Reach,
    loaded: &'a HandOverSettings,
    settings: &'a controller::effect::Settings<'a>,
    env: &'a Env,
) -> controller::effect::Run<'a> {
    controller::effect::Run {
        engine: agent_runtime::effects::Run {
            speaker: "agent-runtime",
            path,
            settings: &loaded.engine,
            state_dir: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            close_grace: settings::Judged::of(
                "close-grace",
                Ok(std::time::Duration::from_secs(HAND_OVER_CLOSE_SECS)),
            ),
            reach,
            env,
            locking: record::Locking::FLOCK,
            clock: &clock::SystemClock,
            outcome_arm: controller::transition::outcome_arm,
            job_words: controller::run::job_words,
        },
        settings,
        companion: no_companion,
    }
}

/// No controller effect closes a lane; the engine's close grace is a
/// lane's, held at its default.
const HAND_OVER_CLOSE_SECS: u64 = 15;

/// A request file's body, or `request-invalid` naming the file and why.
fn request_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path).map_err(|e| Error::io("read-request", path, e))?;
    serde_json::from_slice(&bytes).map_err(|e| {
        Error::refused(
            "request-invalid",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    })
}

/// Print `value` as the reply and exit by `status`, the effect's own.
fn replied(value: serde_json::Value, status: i32) -> ! {
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        serde_json::to_string(&Reply::ok(value)).unwrap_or_default()
    );
    std::process::exit(status);
}

/// One controller request answered, with `--effect-exit` exiting by the
/// effect's outcome.
fn hand_over(
    run: &controller::effect::Run,
    request: &controller::transition::Request,
    effect_exit: bool,
) -> Result<serde_json::Value> {
    let answered = controller::run::request(run, request)?;
    let mut reply = serde_json::to_value(&answered).map_err(|source| Error::Json {
        path: run.engine.path.to_path_buf(),
        source,
    })?;
    if effect_exit && let Some(effected) = &answered.effect {
        let settled = controller::run::settle(
            run.engine.path,
            effected,
            controller::run::job_bound(run.settings.engine)?,
            &clock::SystemClock,
        )?;
        reply["settled"] = serde_json::to_value(settled.intent()).unwrap_or_default();
        let status = settled.status();
        if status != 0 {
            replied(reply, status);
        }
    }
    Ok(reply)
}

fn controller_verb(op: ControllerOp) -> Result<serde_json::Value> {
    use controller::transition::Request;
    let loaded = HandOverSettings::load()?;
    loaded.accounts.tell_skipped();
    // A verb that stamps a record reads this process's identity in its own
    // arm; a read such as `status` answers where that read cannot.
    let effect_settings = loaded.effect_settings();
    match op {
        ControllerOp::Successor {
            record,
            cwd,
            predecessor,
            mark,
            recover,
            stop: stopped,
            since,
            last,
            handoff,
            preference,
            omit_account,
            resume,
        } => {
            let Some(cwd) = cwd.filter(|_| !resume) else {
                return controller::successor::resumed(&loaded.launch, &record);
            };
            if recover {
                let pane = predecessor.as_deref().unwrap_or_default();
                return controller::successor::recovery(&loaded.launch, &record, pane);
            }
            let now = clock::Clock::wall(&clock::SystemClock)
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let ordinary_accounts = loaded.accounts.env();
            // The choice judges no rate mark of its own: the marks are the
            // opener's, so the wall a rate projects is never reached here.
            let no_wall = settings::Judged::of("wall-minutes", Ok(0));
            let called = preference.map(|preference| settings::ControllerSettings {
                preference,
                preference_set: true,
                ..loaded.controller.clone()
            });
            let choosing = controller::successor::Choosing {
                accounts: ordinary_accounts,
                launch: &loaded.launch,
                controller: called.as_ref().unwrap_or(&loaded.controller),
                wall_minutes: &no_wall,
                omit_accounts: &omit_account,
            };
            let project = &loaded.accounts.project;
            let policy = std::cell::OnceCell::new();
            let pick_env = || -> Result<accounts::Env<'_>> {
                let accounts = match policy.get() {
                    Some(accounts) => accounts,
                    None => {
                        let accounts = loaded.accounts.accounts_with_policy()?;
                        policy.get_or_init(|| accounts)
                    }
                };
                Ok(accounts::Env {
                    accounts,
                    ..ordinary_accounts
                })
            };
            let mut walk = |request: &accounts::walk::WalkRequest| {
                accounts::here::walk(
                    &pick_env()?,
                    project,
                    Some(&record),
                    request,
                    Some(&loaded.launch),
                    now,
                )
            };
            let mut pick = |request: &accounts::PickRequest, _: Option<&str>| match pick_env()
                .and_then(|env| {
                    accounts::here::pick(
                        &env,
                        project,
                        Some(&record),
                        request,
                        accounts::Naming::Judge,
                        None,
                        now,
                    )
                }) {
                Ok(answer) => answer,
                Err(e) => accounts::PickAnswer::Unjudged {
                    cause: e.to_string(),
                },
            };
            let ground = controller::successor::Ground {
                walk: &mut walk,
                pick: &mut pick,
            };
            match stopped {
                Some(kind) => {
                    let pane = predecessor
                        .as_deref()
                        .expect("clap requires --predecessor with --stop");
                    let recorded = since
                        .zip(last)
                        .map(|(since, last)| stop::Episode { since, last });
                    controller::successor::stopped(
                        &choosing,
                        &record,
                        pane,
                        controller::successor::Stopped { kind, recorded },
                        &cwd,
                        handoff.as_deref(),
                        ground,
                        now,
                    )
                }
                None => controller::successor::successor(
                    &choosing,
                    &record,
                    predecessor.as_deref(),
                    mark,
                    &cwd,
                    handoff.as_deref(),
                    ground,
                    now,
                ),
            }
        }
        ControllerOp::Start {
            record,
            request,
            effect_exit,
            reach,
        } => {
            let reach = reach.named(
                &record,
                Some((
                    agent_runtime::intent::EffectOp::StartController,
                    &loaded.engine.launch_host,
                )),
            )?;
            let r = Request::StartController(Box::new(request_file(&request)?));
            let env = Env::system()?;
            let run = hand_over_run(&record, reach, &loaded, &effect_settings, &env);
            hand_over(&run, &r, effect_exit)
        }
        ControllerOp::Host { record, socket } => {
            let (_, host) = controller_server(
                &record,
                socket,
                Some((
                    agent_runtime::intent::EffectOp::StartController,
                    &loaded.engine.launch_host,
                )),
            )?;
            let host = host.expect("an opening names its host");
            Ok(serde_json::json!({"host": host.word()}))
        }
        ControllerOp::Transfer {
            record,
            request,
            effect_exit,
            reach,
        } => {
            let reach = reach.named(&record, None)?;
            let r = Request::RequestTransfer(Box::new(request_file(&request)?));
            let env = Env::system()?;
            let run = hand_over_run(&record, reach, &loaded, &effect_settings, &env);
            hand_over(&run, &r, effect_exit)
        }
        ControllerOp::Stop {
            record,
            effect_exit,
            reach,
        } => {
            let reach = reach.named(&record, None)?;
            let r = Request::StopController(controller::transition::StopController {});
            let env = Env::system()?;
            let run = hand_over_run(&record, reach, &loaded, &effect_settings, &env);
            hand_over(&run, &r, effect_exit)
        }
        ControllerOp::Adopt {
            record,
            account,
            request,
            pane,
            terminal,
            check,
            named,
        } => {
            let r: controller::AdoptController = match (request, pane, terminal) {
                (Some(request), _, _) => request_file(&request)?,
                (None, Some(pane), _) => named.request(pane, None, account),
                (None, None, Some(terminal)) => named.request(
                    String::new(),
                    Some(host::HerdrAddress::try_from(terminal)?),
                    account,
                ),
                (None, None, None) => {
                    return Ok(agent_runtime::effects::register_controller(
                        &record,
                        account.as_deref(),
                        &loaded.engine,
                        &loaded.roots.common,
                        record::Locking::FLOCK,
                    )?
                    .0);
                }
            };
            if check {
                let identity = agent_runtime::effects::check_adoption(&record, &r, &loaded.engine)?;
                return Ok(serde_json::json!({ "identity": identity }));
            }
            let adopted = agent_runtime::effects::adopt_controller(
                &record,
                &r,
                &loaded.engine,
                record::Locking::FLOCK,
            )?;
            serde_json::to_value(adopted).map_err(|source| Error::Json {
                path: record.clone(),
                source,
            })
        }
        ControllerOp::Status {
            record,
            herdr_terminal,
            server,
            socket,
            pane,
            harness,
            home,
            session,
        } => {
            let caller = server
                .as_deref()
                .map(|server| controller::status::CallerKey {
                    server,
                    socket: socket.as_deref(),
                    pane: pane.as_deref().unwrap_or_default(),
                    harness: &harness,
                    home: &home,
                    session: &session,
                });
            let status = match herdr_terminal {
                Some(terminal) => controller::status::status_herdr(
                    &record,
                    &loaded.engine,
                    &host::HerdrTerminal::named(&terminal)?,
                )?,
                None => controller::status::status(&record, &loaded.engine, caller.as_ref())?,
            };
            serde_json::to_value(status).map_err(|source| Error::Json {
                path: record.clone(),
                source,
            })
        }
        ControllerOp::Reconcile { record, reach } => {
            let reach = reach.named(&record, None)?;
            let env = Env::system()?;
            let run = hand_over_run(&record, reach, &loaded, &effect_settings, &env);
            let reconciled = controller::run::reconcile(&run)?;
            serde_json::to_value(reconciled).map_err(|source| Error::Json {
                path: record.clone(),
                source,
            })
        }
        ControllerOp::Handoff {
            record,
            body,
            handoff,
            keep_prior,
        } => {
            let env = Env::system()?;
            let written = controller::handoff::write(
                &record,
                &body,
                &handoff,
                keep_prior,
                &controller::handoff::Opener {
                    misplaced: &|_| None,
                    amend: &|text| Ok(text.to_owned()),
                },
                &env,
                record::Locking::FLOCK,
            )?;
            serde_json::to_value(written).map_err(|source| Error::Json {
                path: record.clone(),
                source,
            })
        }
        ControllerOp::Heal {
            record,
            server,
            pane,
            start,
            harness,
            home,
            session,
        } => {
            let given = controller::heal::Heal {
                server,
                pane,
                start,
                harness,
                home,
                session,
            };
            controller::rewrite(&record, record::Locking::FLOCK, |doc| {
                controller::heal::heal(doc, &given)
            })
        }
        ControllerOp::ModelCheck {
            op:
                ModelCheckOp::Record {
                    record,
                    session,
                    outcome,
                    cause,
                    launched,
                    observed,
                    expected,
                },
        } => {
            let check = controller::model::Check {
                session,
                outcome,
                cause,
                launched,
                observed,
            };
            let env = Env::system()?;
            controller::rewrite(&record, record::Locking::FLOCK, |doc| {
                controller::model::record_model_check(
                    &record,
                    doc,
                    &env.iso(),
                    &controller::model::Place::Controller,
                    &check,
                    &controller::model::expected(&expected)?,
                )
            })
        }
        ControllerOp::ModelCheck {
            op: ModelCheckOp::Start { record, session },
        } => controller::rewrite(&record, record::Locking::FLOCK, |doc| {
            controller::model::start_model_recovery(
                &record,
                doc,
                &controller::model::Place::Controller,
                &session,
            )
        }),
        ControllerOp::Job {
            record,
            intent,
            reach,
        } => {
            let reach = reach.named(&record, None)?;
            let env = Env::system()?;
            let run = hand_over_run(&record, reach, &loaded, &effect_settings, &env);
            let recorded = controller::run::run_job(&run, &intent)?;
            serde_json::to_value(recorded).map_err(|source| Error::Json {
                path: record.clone(),
                source,
            })
        }
    }
}

/// Exit status of a usage error, clap's convention.
const USAGE_EXIT: i32 = 2;

fn main() {
    // The account renewal re-executes this program for its step, apart
    // from the caller's process group.
    if accounts::renewal_step(std::env::args_os().nth(1).as_deref()) {
        return;
    }
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            return;
        }
        Err(e) => {
            let _ = writeln!(stderr.lock(), "agent-runtime: usage");
            let _ = writeln!(stderr.lock(), "{e}");
            std::process::exit(USAGE_EXIT);
        }
    };
    let workload_stdout = matches!(
        &cli.verb,
        Verb::Process {
            op: ProcessOp::Lead {
                worker_network: Some(_),
                ..
            } | ProcessOp::WorkerGate { .. },
        }
    );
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
            if !workload_stdout {
                let reply: Reply<()> = Reply::refused(&error);
                let _ = writeln!(
                    stdout.lock(),
                    "{}",
                    serde_json::to_string(&reply).unwrap_or_default()
                );
            }
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_access_staging_refuses_missing_access_and_non_metadata_shapes() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("seat");
        let to = dir.path().join("assignment");
        for path in [&from, &to] {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let filename = accounts::usage::CLAUDE_CREDENTIALS_FILE;
        for oauth in [
            json!({"expiresAt": 2_000_000_000_000_u64}),
            json!({"accessToken": "", "expiresAt": 2_000_000_000_000_u64}),
            json!({"accessToken": "fixture", "expiresAt": 0}),
            json!({"accessToken": "fixture", "expiresAt": 2_000_000_000_000_u64,
                   "scopes": [{"unsupported": "not a scope"}]}),
        ] {
            use std::os::unix::fs::OpenOptionsExt;
            let mut sign_in = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(from.join(filename))
                .unwrap();
            serde_json::to_writer(&mut sign_in, &json!({"claudeAiOauth": oauth})).unwrap();
            assert!(matches!(
                worker_seat(Harness::Claude, &from, &to, true),
                Err(Error::Refused { key, fields })
                    if key == "worker-seat-untrusted"
                        && fields == [("cause".to_owned(), "sign-in-untrusted".to_owned())]
            ));
            assert!(!to.join(filename).exists());
        }
    }

    #[test]
    fn a_saved_herdr_opening_keeps_its_reach_when_new_launches_switch_to_tmux() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let fleet = record::fleet_path(dir.path());
        let opener = || ReachArgs {
            mail_program: Some(dir.path().join("lane-mail")),
            mail_root: Some(dir.path().to_path_buf()),
            notice_to: agent_runtime::effects::NoticeAudience::Owner,
            socket: None,
        };
        let mut intent = journal::new_intent(
            agent_runtime::intent::EffectOp::StartController,
            &controller::transition::overseer_target(0),
            &Env::system().unwrap(),
        )
        .unwrap();
        intent.phase = Some(
            serde_json::from_value(json!({
                "phase": "herdr",
                "state": {
                    "phase": "opening",
                    "since_ms": 3,
                    "herdr": {"core": {"id": "saved-core"}, "asked": {"token": "123-4"}},
                },
            }))
            .unwrap(),
        );
        std::fs::write(&fleet, json!({"intents": [intent]}).to_string()).unwrap();
        let reach = opener().named(&fleet, None).unwrap();
        assert_eq!(reach.mail_root, dir.path());
        assert!(reach.socket.is_none());

        intent.outcome = Outcome::Failed;
        std::fs::write(&fleet, json!({"intents": [intent]}).to_string()).unwrap();
        assert_eq!(
            opener().named(&fleet, None).unwrap_err().key(),
            "tmux-server-unnamed"
        );

        let mut row = serde_json::to_value(&intent).unwrap();
        row["phase"]["state"]["herdr"] = Value::Null;
        std::fs::write(&fleet, json!({"intents": [row]}).to_string()).unwrap();
        assert!(
            matches!(opener().named(&fleet, None), Err(Error::RecordShape { field, .. }) if field == "intents")
        );
    }

    #[test]
    fn a_worker_seat_copy_carries_only_a_private_sign_in_between_private_directories() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let private = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        type Plant = fn(&Path, &Path);
        let rows: [(&str, Plant, Option<&str>); 10] = [
            ("copied", |_, _| {}, None),
            (
                "missing",
                |from, _| std::fs::remove_file(from.join("auth.json")).unwrap(),
                Some("sign-in-missing"),
            ),
            (
                "linked",
                |from, _| {
                    std::fs::remove_file(from.join("auth.json")).unwrap();
                    symlink(from.join("settings.json"), from.join("auth.json")).unwrap();
                },
                Some("sign-in-untrusted"),
            ),
            (
                "second name",
                |from, _| {
                    std::fs::hard_link(from.join("auth.json"), from.join("other")).unwrap();
                },
                Some("sign-in-untrusted"),
            ),
            (
                "shared mode",
                |from, _| {
                    let file = from.join("auth.json");
                    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o640)).unwrap();
                },
                Some("sign-in-untrusted"),
            ),
            (
                "oversized",
                |from, _| {
                    let size = usize::try_from(SIGN_IN_LIMIT).unwrap() + 1;
                    std::fs::write(from.join("auth.json"), vec![b'x'; size]).unwrap();
                },
                Some("sign-in-untrusted"),
            ),
            (
                "fifo",
                |from, _| {
                    let file = from.join("auth.json");
                    std::fs::remove_file(&file).unwrap();
                    let made = std::process::Command::new("mkfifo")
                        .arg("-m")
                        .arg("600")
                        .arg(&file)
                        .status()
                        .unwrap();
                    assert!(made.success());
                },
                Some("sign-in-untrusted"),
            ),
            (
                "open source directory",
                |from, _| {
                    std::fs::set_permissions(from, std::fs::Permissions::from_mode(0o755)).unwrap();
                },
                Some("seat-directory"),
            ),
            (
                "linked target directory",
                |_, to| {
                    let real = to.with_file_name("real");
                    std::fs::rename(to, &real).unwrap();
                    symlink(&real, to).unwrap();
                },
                Some("seat-directory"),
            ),
            (
                "missing target directory",
                |_, to| std::fs::remove_dir_all(to).unwrap(),
                Some("seat-directory"),
            ),
        ];
        for (name, plant, refused) in rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (from, to) = (root.join("seat"), root.join("assignment"));
            for folder in [&from, &to] {
                std::fs::create_dir(folder).unwrap();
                private(folder, 0o700);
            }
            for (path, text) in [
                (from.join("auth.json"), "fresh\n"),
                (from.join("settings.json"), "planted\n"),
                (to.join("auth.json"), "stale\n"),
            ] {
                std::fs::write(&path, text).unwrap();
                private(&path, 0o600);
            }
            plant(&from, &to);
            let copied = worker_seat(Harness::Codex, &from, &to, false);
            let target = to.join("auth.json");
            match (copied, refused) {
                (Ok(_), None) => {
                    let mut entries: Vec<_> = std::fs::read_dir(&to)
                        .unwrap()
                        .map(|entry| entry.unwrap().file_name())
                        .collect();
                    entries.sort();
                    assert_eq!(entries, ["auth.json"], "{name}");
                    assert_eq!(std::fs::read_to_string(&target).unwrap(), "fresh\n");
                    let mode = std::fs::metadata(&target).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o600, "{name}");
                }
                (Err(Error::Refused { key, fields }), Some(cause)) => {
                    assert_eq!(key, "worker-seat-untrusted", "{name}");
                    assert_eq!(fields, [("cause".to_owned(), cause.to_owned())], "{name}");
                    if target.exists() {
                        assert_eq!(std::fs::read_to_string(&target).unwrap(), "stale\n");
                    }
                }
                (other, _) => panic!("{name}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_first_delivery_follows_the_id_to_the_transcript_its_writer_creates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let cwd = root.join("checkout with spaces");
        std::fs::create_dir(&cwd).unwrap();
        let harness = Harness::Claude;
        let id = "one-session";
        let fallback = session::fixed_file(harness, &root, &cwd, id).unwrap();
        let mut transcript = DeliveryTranscript {
            file: fallback.clone(),
            pending: Some(PendingTranscript {
                home: &root,
                cwd: &cwd,
                id,
            }),
        };

        assert!(transcript.texts_after(harness, 0).unwrap().is_empty());
        let actual = session::claude_owned_project(&root, &cwd).join("one-session.jsonl");
        std::fs::create_dir_all(actual.parent().unwrap()).unwrap();
        std::fs::write(
            &actual,
            concat!(
                r#"{"type":"user","message":{"content":"first delivered turn"}}"#,
                "\n"
            ),
        )
        .unwrap();

        assert_eq!(
            transcript.texts_after(harness, 0).unwrap(),
            ["first delivered turn"],
        );
        assert_eq!(transcript.file, actual);
        assert!(!fallback.exists());
    }
}
