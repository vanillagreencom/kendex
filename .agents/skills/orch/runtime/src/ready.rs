//! Whether what a duty needs is ready on this computer: the one judge, and
//! the one table of what each of orch's duties needs. A duty asks
//! ([`admit`]) before it claims anything and refuses
//! `unready duty=D program=P cause=C fix=F`, exit 1; `orch-runtime ready`
//! prints every duty's answer ([`report`]), and orch's setup prints it at
//! its end. A setting a duty needs reads `setting=K` in place of
//! `program=P`.
//!
//! A runtime built from sources is judged by its own wrapper, which holds
//! the one key reader: `version` answers 0 built. On a computer without
//! cargo an unbuilt key answers 69 at once. With cargo the wrapper opens
//! its stderr with `setup-building` and builds first: within the bound it
//! answers 0, or 69 with the setup's refusal as its last stderr line, read
//! as `unbuilt` with that line; past the bound it reads `building`. Another
//! package's program is judged present and executable only, since each
//! package refuses its own missing tools. A harness's binary stays the
//! launch's own preflight: the walk chooses the harness per launch. A
//! lookup that chooses between two mechanisms (`flock` or the `mkdir`
//! mutex) stays where the choice is made, and the table names what that
//! choice needs. A detached job's launcher falls to `setsid` wherever the
//! service manager does not run its unit, so every duty that starts a job
//! needs `setsid` whether or not `systemd-run` stands.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use agent_runtime::confine::{
    Answer, Cause, ClosedNetwork, CopilotLaunch, Host, NETWORK, NetworkCause, WRAPPER,
};
use agent_runtime::effects::Operation;
use agent_runtime::harness::Harness;
use agent_runtime::host;
use agent_runtime::reading::Reading;

use crate::effects::WatchController;
use crate::error::{Error, Result};
use crate::settings::{LANE_NETWORK_KEY, LANE_NETWORK_OFF, LaneNetwork, ORCH_SETUP, Settings};

/// A wrapper's exit for a runtime whose sources are unbuilt.
const SETUP_REQUIRED: i32 = 69;

/// The fix that installs a missing package's program.
const INSTALL_PACKAGES: &str = "kendex-apply";

/// The refusal's key: a duty on an installation that cannot serve it.
const UNREADY: &str = "unready";

/// The fix where the kernel refuses the wrapper an unprivileged user
/// namespace.
const USERNS_FIX: &str = "enable-unprivileged-user-namespaces";

/// Whether a runtime's wrapper answered `status` for its key unbuilt.
pub fn setup_required(status: Option<i32>) -> bool {
    status == Some(SETUP_REQUIRED)
}

/// The key of the line a wrapper's stderr opens with while it builds the
/// program it found absent.
const SETUP_BUILDING: &str = "setup-building";

/// Whether `line` is a wrapper's `<name>: setup-building ...` line.
fn building(line: &str) -> bool {
    line.split_once(": ")
        .is_some_and(|(_, rest)| rest.split(' ').next() == Some(SETUP_BUILDING))
}

/// The setup's refusal a wrapper's 69 ended on where it built first: the
/// last line of its stderr after a leading `setup-building` line. `None`
/// for the `setup-required` answer of a computer without cargo, which
/// built nothing.
pub fn build_refusal(output: &std::process::Output) -> Option<String> {
    let text = host::stderr_text(output);
    let mut lines = text.lines();
    if !building(lines.next()?) {
        return None;
    }
    lines.last().map(str::to_owned)
}

/// What `duty` lacks where the wrapper of the runtime `program` answered
/// setup-required in the middle of its work: the line its admission prints
/// for the same state, with the setup's refusal `build` where the wrapper
/// built first.
pub fn unbuilt(duty: Duty, program: &str, settings: &Settings, build: Option<String>) -> Unready {
    Unready {
        duty,
        lacks: Lack::Program(program.to_owned()),
        cause: "unbuilt",
        fix: settings
            .roots
            .project
            .join(ORCH_SETUP)
            .display()
            .to_string(),
        build,
    }
}

/// A duty of orch's that asks before it claims anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duty {
    /// `watch run`: the fleet's scheduler, which wakes the overseer through
    /// agent-runtime and reads its mailbox and its panes, and the engine
    /// terminal of a controller it reaches on the engine.
    Watch,
    /// A lane's launch: a window on the fleet's server, a worktree's git,
    /// and the detached jobs its waiters run as.
    Launch,
    /// A controller's start: a window on the fleet's server, and the
    /// detached jobs its watch and its succession run as.
    Controller,
    /// A controller's transfer or stop: a window, and the detached job that
    /// runs it, a service manager unit or a `setsid` group.
    Job,
    /// `register`: the pane it reads.
    Register,
    /// `ci-proof`: GitHub through `gh`, the head through git.
    CiProof,
    /// `reconcile-items`: GitHub through `gh`, the branches through git.
    ReconcileItems,
    /// A round's prune: the worktree program, the worktrees' git.
    Prune,
    /// The overseer, read at its takeover: the settings an owner ask on an
    /// item needs, since `lane-mail ask --issue` refuses without them.
    Overseer,
}

impl Duty {
    /// Every duty, in the order `orch-runtime ready` prints them.
    pub const DUTIES: [Duty; 9] = [
        Duty::Watch,
        Duty::Launch,
        Duty::Controller,
        Duty::Job,
        Duty::Register,
        Duty::CiProof,
        Duty::ReconcileItems,
        Duty::Prune,
        Duty::Overseer,
    ];

    /// The duty's word on a line and in `--duty`.
    pub fn name(self) -> &'static str {
        match self {
            Duty::Watch => "watch",
            Duty::Launch => "launch",
            Duty::Controller => "controller",
            Duty::Job => "job",
            Duty::Register => "register",
            Duty::CiProof => "ci-proof",
            Duty::ReconcileItems => "reconcile-items",
            Duty::Prune => "prune",
            Duty::Overseer => "overseer",
        }
    }

    /// The duty `name` spells, or `duty-unknown name=`.
    pub fn from_word(name: &str) -> Result<Duty> {
        Duty::DUTIES
            .into_iter()
            .find(|duty| duty.name() == name)
            .ok_or_else(|| refused("duty-unknown", &[("name", name)]))
    }
}

/// One program or setting a duty needs, as the judge reads it.
enum Need {
    /// A runtime built from this install's sources, judged by its wrapper.
    Built {
        name: &'static str,
        wrapper: PathBuf,
    },
    /// Another package's program: present and executable.
    Entry { name: &'static str, path: PathBuf },
    /// A program on `PATH`.
    OnPath(&'static str),
    /// The wrapper a confined lane's harness runs under, as agent-runtime's
    /// probe judges it on `PATH`: present, and the kernel lets it make an
    /// unprivileged user namespace.
    Confined,
    /// The missing keys for an opted-in owner-ask projection.
    OwnerAsks,
    /// The Herdr core the watch's controller is on, at a version
    /// agent-runtime speaks to: the core of the terminal the fleet record
    /// binds, else, where it binds none, the one this computer's `hc`
    /// reaches.
    Engine(Option<host::HerdrTerminal>),
}

/// What a duty lacks: a program, or a key its settings leave unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lack {
    Program(String),
    Setting(&'static str),
}

impl Lack {
    /// The field naming it on a line and in a refusal, and its value.
    fn field(&self) -> (&'static str, &str) {
        match self {
            Lack::Program(name) => ("program", name),
            Lack::Setting(key) => ("setting", key),
        }
    }
}

/// What a duty lacks on this computer and the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unready {
    pub duty: Duty,
    pub lacks: Lack,
    pub cause: &'static str,
    pub fix: String,
    /// The setup's refusal where the wrapper built first and the build
    /// failed, last on the line, to its end.
    pub build: Option<String>,
}

impl Unready {
    /// The line `orch-runtime ready` prints and the refusal's fields.
    pub fn line(&self) -> String {
        let (field, name) = self.lacks.field();
        let mut line = format!(
            "unready duty={} {field}={name} cause={} fix={}",
            self.duty.name(),
            self.cause,
            self.fix
        );
        if let Some(build) = &self.build {
            line.push_str(&format!(" build={build}"));
        }
        line
    }

    /// The duty's refusal, before it claims anything.
    pub fn refusal(&self) -> Error {
        let mut fields = vec![
            ("duty", self.duty.name()),
            self.lacks.field(),
            ("cause", self.cause),
            ("fix", &self.fix),
        ];
        if let Some(build) = &self.build {
            fields.push(("build", build));
        }
        refused(UNREADY, &fields)
    }
}

/// The table: what `duty` needs, as `settings` name each program. A watch
/// whose controller is on the engine, `watch` as its caller resolved it
/// from the fleet record the watch runs over, reads that engine terminal
/// and its turn ends' keys; lanes still open on tmux, so a launch needs no
/// engine.
fn needs(duty: Duty, settings: &Settings, watch: Option<&WatchController>) -> Vec<Need> {
    let mail = settings.reach.as_ref().map_or_else(
        || settings.lane_mail_cli.clone(),
        |r| r.mail_program.clone(),
    );
    match duty {
        Duty::Watch => {
            let mut needs = vec![
                Need::Built {
                    name: "agent-runtime",
                    wrapper: settings.agent_runtime.clone(),
                },
                Need::Entry {
                    name: "lane-mail",
                    path: mail,
                },
                Need::OnPath("tmux"),
                Need::OnPath("git"),
            ];
            match watch.expect("a watch's readiness is judged with its controller") {
                WatchController::Tmux => {}
                WatchController::Engine(bound) => needs.push(Need::Engine(bound.clone())),
            }
            needs
        }
        Duty::Launch => vec![
            Need::OnPath("tmux"),
            Need::OnPath("git"),
            Need::OnPath("setsid"),
            Need::Confined,
        ],
        Duty::Controller => vec![Need::OnPath("tmux"), Need::OnPath("setsid")],
        Duty::Job => vec![Need::OnPath("tmux"), Need::OnPath("setsid")],
        Duty::Register => vec![Need::OnPath("tmux")],
        Duty::CiProof | Duty::ReconcileItems => vec![Need::OnPath("gh"), Need::OnPath("git")],
        Duty::Prune => vec![
            Need::Entry {
                name: "worktree",
                path: settings.worktree_cli.clone(),
            },
            Need::OnPath("git"),
        ],
        Duty::Overseer => vec![Need::OwnerAsks],
    }
}

/// What `duty` lacks on this computer, every program it needs judged.
/// A watch's (`Duty::Watch`) is judged with `watch`, the controller it
/// reaches.
pub fn judge(
    duty: Duty,
    settings: &Settings,
    watch: Option<&WatchController>,
) -> Result<Vec<Unready>> {
    judge_needs(duty, settings, true, watch)
}

fn judge_needs(
    duty: Duty,
    settings: &Settings,
    confined: bool,
    watch: Option<&WatchController>,
) -> Result<Vec<Unready>> {
    let setup = settings.roots.project.join(ORCH_SETUP);
    let mut lacking = Vec::new();
    for need in needs(duty, settings, watch) {
        let program = |name: &str| Lack::Program(name.to_owned());
        let mut build = None;
        let found: Vec<(Lack, &'static str, String)> = match &need {
            Need::Built { name, wrapper } => built(name, wrapper, settings)?
                .map(|(cause, refusal)| {
                    build = refusal;
                    (program(name), cause, fix_of(cause, &setup))
                })
                .into_iter()
                .collect(),
            Need::Entry { name, path } => executable(path)
                .map(|cause| (program(name), cause, INSTALL_PACKAGES.to_owned()))
                .into_iter()
                .collect(),
            Need::OnPath(name) => on_path(name)
                .is_none()
                .then(|| (program(name), "absent", format!("install-{name}")))
                .into_iter()
                .collect(),
            Need::Confined if confined => {
                let path = std::env::var_os("PATH");
                let network = settings.lane_network.get()?.map(LaneNetwork::grant);
                confinement_lacking(Host::this(), path.as_deref(), network.transpose()?.as_ref())
                    .into_iter()
                    .collect()
            }
            Need::Confined => Vec::new(),
            Need::OwnerAsks => settings
                .reads
                .owner_asks
                .missing()
                .map(|key| (Lack::Setting(key), "unset", format!("set-{key}")))
                .collect(),
            Need::Engine(bound) => engine_lacking(bound.as_ref())
                .map(|(cause, fix)| (program(HC), cause, fix.to_owned()))
                .into_iter()
                .collect(),
        };
        lacking.extend(found.into_iter().map(|(lacks, cause, fix)| Unready {
            duty,
            lacks,
            cause,
            fix,
            build: build.clone(),
        }));
    }
    Ok(lacking)
}

/// The duty's admission: `Ok` where everything it needs is ready, else the
/// refusal naming the first program it lacks.
pub fn admit(duty: Duty, settings: &Settings) -> Result<()> {
    match judge(duty, settings, None)?.first() {
        Some(unready) => Err(unready.refusal()),
        None => Ok(()),
    }
}

/// The watch's admission, its controller as the watch's own reach
/// resolved it.
pub fn admit_watch(settings: &Settings, controller: &WatchController) -> Result<()> {
    match judge(Duty::Watch, settings, Some(controller))?.first() {
        Some(unready) => Err(unready.refusal()),
        None => Ok(()),
    }
}

pub(crate) fn admit_launch(
    request: &crate::ops::LaunchLane,
    settings: &Settings,
    copilot: Option<&CopilotLaunch>,
) -> Result<()> {
    let mut confined = false;
    if request.host().is_none() {
        let harness = Harness::named(&request.harness)?;
        let answer = copilot.map_or_else(
            || agent_runtime::confine::answer(Host::this(), harness),
            CopilotLaunch::confinement,
        );
        if let Answer::Unconfined { cause } = answer {
            admit_unconfined(settings, harness, cause)?;
        } else {
            confined = true;
            // Refuse a known blocked seat before a relaunch closes the
            // existing lane. With no named seat, keep the strict admission
            // check and let the build read the terminal's inherited seat.
            if harness == Harness::Codex
                && (request.account.is_some()
                    || admit_unconfined(settings, harness, Cause::LinkedSeat).is_err())
                && let Some(link) = crate::effects::linked_seats(settings, Some(request))?
                    .iter()
                    .find_map(|seat| seat.blocked.first())
            {
                return Err(link.refusal(None));
            }
        }
    }
    match judge_needs(Duty::Launch, settings, confined, None)?.first() {
        Some(unready) => Err(unready.refusal()),
        None => Ok(()),
    }
}

/// Whether a local start of `harness` that `cause` puts outside the wrapper
/// goes on: the closed network refuses it first, which no such start could
/// have, then this computer's own setting.
fn admit_unconfined(settings: &Settings, harness: Harness, cause: Cause) -> Result<()> {
    if let Some(network) = settings.lane_network.get()? {
        let cause = serde_json::to_value(cause)?;
        return Err(network.unconfined(harness.name(), cause.as_str().unwrap_or_default()));
    }
    agent_runtime::effects::admit_unconfined(
        harness,
        Some(Answer::Unconfined { cause }),
        &std::env::vars_os().collect::<Vec<_>>(),
    )?;
    Ok(())
}

/// How a line tells of a start of `harness` that `cause` puts outside the
/// wrapper: refused, by the refusal's own fields, or let through.
fn unconfined_line(settings: &Settings, harness: Harness, cause: Cause) -> Result<String> {
    Ok(match admit_unconfined(settings, harness, cause) {
        Err(refusal) => format!("confinement=refused {}", words(refusal.fields())),
        Ok(()) => format!(
            "confinement=off harness={} cause={}",
            harness.name(),
            serde_json::to_value(cause)?.as_str().unwrap_or_default()
        ),
    })
}

fn words(fields: Vec<(String, String)>) -> String {
    fields
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every line `orch-runtime ready` prints for `duties`: `ready duty=D`, or
/// one `unready` line per program, setting or worker token a duty lacks;
/// `watch` as [`judge`] takes it.
pub fn report(
    duties: &[Duty],
    settings: &Settings,
    watch: Option<&WatchController>,
) -> Result<(Vec<String>, bool)> {
    let mut lines = Vec::new();
    let mut ready = true;
    for &duty in duties {
        let mut lacking: Vec<_> = judge(duty, settings, watch)?
            .iter()
            .map(Unready::line)
            .collect();
        // Every protected start hands its lane this token and refuses
        // without it, for its own checkout; the answer here is for this one.
        if duty == Duty::Launch
            && Host::this() == Host::Linux
            && let Err(refusal) = crate::effects::check_worker_token(settings)
        {
            lacking.push(format!(
                "unready duty={} refused={} {} fix={}",
                duty.name(),
                refusal.key(),
                words(refusal.fields()),
                if refusal.key() == "repo-unresolved" {
                    "name-the-repository-in-the-origin-remote"
                } else {
                    "enroll-the-repository-in-the-fleet-token-renewer"
                }
            ));
        }
        if lacking.is_empty() {
            lines.push(format!("ready duty={}", duty.name()));
        }
        ready &= lacking.is_empty();
        lines.extend(lacking);
        if duty == Duty::Launch {
            lines.extend(confinement_lines(settings)?);
            if Host::this() == Host::Linux {
                let refused = unconfined_line(settings, Harness::Codex, Cause::LinkedSeat)?;
                // Seat lines describe the configured grants. The launch duty
                // reports whether the host can run the wrapper.
                for status in crate::effects::linked_seats(settings, None)? {
                    if status.blocked.is_empty() && status.sqlite_refusals.is_empty() {
                        lines.push(format!(
                            "confinement=on harness={} seat={}",
                            Harness::Codex.name(),
                            status.seat.display()
                        ));
                    } else {
                        lines.extend(status.blocked.iter().map(|link| {
                            format!(
                                "{refused} seat={} link={} target={}",
                                status.seat.display(),
                                link.path.display(),
                                link.target.display()
                            )
                        }));
                        lines.extend(status.sqlite_refusals.iter().map(|(link, cause)| {
                            format!(
                                "confinement=refused harness={} cause={cause} seat={} link={} target={}",
                                Harness::Codex.name(),
                                status.seat.display(),
                                link.path.display(),
                                link.target.display()
                            )
                        }));
                    }
                }
            }
        }
    }
    Ok((lines, ready))
}

/// The engine's command line.
const HC: &str = "hc";

/// What the engine lacks on this computer: `hc` absent from `PATH`, or the
/// core refused, by agent-runtime's own version floor
/// (`hc-version-unsupported`) or any other cause, named by its key. The
/// core is the one the bound terminal records, read on its recorded
/// endpoint through agent-runtime's terminal read, whose connection checks
/// that core's `hello`, id and floor (no narrower public check of a
/// recorded core exists); a terminal that core no longer holds leaves the
/// core ready. With none bound it is the core `hc connect` discovers,
/// which starts the core where none runs, as every engine call does.
#[allow(
    clippy::disallowed_methods,
    reason = "readiness reads the core's `hello` alone through agent-runtime's own discovery and version floor, before any duty claims"
)]
fn engine_lacking(bound: Option<&host::HerdrTerminal>) -> Option<(&'static str, &'static str)> {
    if on_path(HC).is_none() {
        return Some(("absent", "install-hc"));
    }
    let key = match bound {
        Some(terminal) => match terminal.detail() {
            Reading::Live(_) | Reading::Gone => return None,
            Reading::Unreadable { cause } => cause,
        },
        None => host::HerdrCore::local().err()?.key(),
    };
    Some(match key {
        key @ "hc-version-unsupported" => (key, "update-hc"),
        key => (key, "hc-server-status"),
    })
}

/// What the confinement lacks on this computer, by agent-runtime's probe
/// over this process's `PATH`: `bwrap` absent, a trial the kernel refuses,
/// or, where the settings close the lane's network, what that network
/// lacks. An unconfined answer permits an ordinary launch only.
fn confinement_lacking(
    host: Host,
    path: Option<&OsStr>,
    network: Option<&ClosedNetwork>,
) -> Option<(Lack, &'static str, String)> {
    let refusal = match agent_runtime::confine::probe(host, path, network) {
        Ok(Answer::Unconfined { .. }) if network.is_some() => {
            return Some((
                Lack::Setting(LANE_NETWORK_KEY),
                "lane-network-unconfined",
                LANE_NETWORK_OFF.to_owned(),
            ));
        }
        Ok(_) => return None,
        Err(refusal) => refusal,
    };
    if let Some((cause, detail)) = NetworkCause::of(&refusal) {
        let mut fix = cause.fix().to_owned();
        if !detail.is_empty() {
            fix.push_str(&format!(" detail={detail}"));
        }
        let program = match cause {
            NetworkCause::UsernsOff => "orch-runtime",
            NetworkCause::PastaMissing
            | NetworkCause::PastaFailed
            | NetworkCause::PastaTimeout
            | NetworkCause::PortUnavailable => NETWORK,
        };
        return Some((Lack::Program(program.to_owned()), cause.name(), fix));
    }
    let missing = Error::from(refusal)
        .fields()
        .iter()
        .any(|(field, value)| field == "cause" && value == "bwrap-missing");
    Some(if missing {
        (
            Lack::Program(WRAPPER.to_owned()),
            "bwrap-missing",
            format!("install-{WRAPPER}"),
        )
    } else {
        (
            Lack::Program(WRAPPER.to_owned()),
            "userns-off",
            USERNS_FIX.to_owned(),
        )
    })
}

/// Each harness whose launch cannot confine on this host, alongside the
/// launch duty. An unread Copilot probe reports its refusal instead.
fn confinement_lines(settings: &Settings) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    let host = Host::this();
    for harness in Harness::ALL {
        let answer = if harness == Harness::Copilot && host == Host::Linux {
            match copilot_launch(settings, None) {
                Ok(launch) => launch.confinement(),
                Err(error) => {
                    let mut fields = error.fields();
                    for (name, _) in &mut fields {
                        if name == "cause" {
                            "probe".clone_into(name);
                        }
                    }
                    lines.push(format!(
                        "confinement=refused harness=copilot cause={} {}",
                        error.key(),
                        words(fields)
                    ));
                    continue;
                }
            }
        } else {
            agent_runtime::confine::answer(host, harness)
        };
        if let Answer::Unconfined { cause } = answer {
            lines.push(unconfined_line(settings, harness, cause)?);
        }
    }
    Ok(lines)
}

/// Read the local Copilot CLI under the same configuration used for launch.
#[allow(
    clippy::disallowed_methods,
    reason = "one capability read shared by readiness, admission before its lock, and preparation of an earlier intent"
)]
pub(crate) fn copilot_launch(
    settings: &Settings,
    launch: Option<&crate::ops::LaunchLane>,
) -> Result<CopilotLaunch> {
    let binaries = settings.engine.harness_binaries.get()?;
    let program = match (binaries.get(&Harness::Copilot), launch) {
        (None, Some(launch)) if cfg!(target_os = "linux") && on_path(WRAPPER).is_some() => {
            Some(crate::effects::copilot_program(settings, launch)?)
        }
        (program, _) => program.cloned(),
    };
    Ok(Operation::copilot_launch(program.as_deref())?)
}

/// The file `name` resolves to on this process's search path, a regular
/// file someone may execute: the one `PATH` lookup of this crate.
pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| executable(candidate).is_none())
    })
}

/// Why `path` is no program to run: `absent` or `not-executable`; `None`
/// for a regular file someone may execute.
pub(crate) fn executable(path: &Path) -> Option<&'static str> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.permissions().mode() & 0o111 != 0 => None,
        Ok(_) => Some("not-executable"),
        Err(_) => Some("absent"),
    }
}

/// A runtime's state as its wrapper answers `version`: `None` built,
/// `unbuilt` on the wrapper's 69, with the setup's refusal where the
/// wrapper built first; `building` where the bound ended a call whose
/// stderr opened with the wrapper's `setup-building` line; `unanswered` on
/// any other answer; or why the wrapper is no program to run.
#[allow(
    clippy::disallowed_methods,
    reason = "readiness runs a runtime's own wrapper for its `version` alone, the wrapper's 69 the one reading of an unbuilt key, before any duty claims"
)]
fn built(
    name: &'static str,
    wrapper: &Path,
    settings: &Settings,
) -> Result<Option<(&'static str, Option<String>)>> {
    if let Some(cause) = executable(wrapper) {
        return Ok(Some((cause, None)));
    }
    let answered = host::run_tagged(
        "ready",
        name,
        wrapper,
        "version",
        &["version"],
        settings.engine.verify.get()?,
    );
    Ok(match answered {
        Ok(out) => match out.status.code() {
            Some(0) => None,
            Some(SETUP_REQUIRED) => Some(("unbuilt", build_refusal(&out))),
            _ => Some(("unanswered", None)),
        },
        Err(e) => {
            let text = e.to_string();
            let began = text.split_once(host::STDERR_BEGAN).map(|(_, line)| line);
            Some((
                if began.is_some_and(building) {
                    "building"
                } else {
                    "unanswered"
                },
                None,
            ))
        }
    })
}

/// The fix for a runtime that is not ready: orch's setup where it is
/// unbuilt, building or unanswered, the package's install where its wrapper
/// is gone.
fn fix_of(cause: &str, setup: &Path) -> String {
    match cause {
        "absent" | "not-executable" => INSTALL_PACKAGES.to_owned(),
        _ => setup.display().to_string(),
    }
}

fn refused(key: &'static str, fields: &[(&str, &str)]) -> Error {
    Error::from(agent_runtime::Error::refused(key, fields))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A duty's name reads back as the duty, and a word no duty spells is
    /// refused by name.
    #[test]
    fn every_duty_reads_back_by_its_name_and_an_unknown_one_is_refused() {
        for duty in Duty::DUTIES {
            assert_eq!(Duty::from_word(duty.name()).unwrap(), duty);
        }
        let err = Duty::from_word("nap").unwrap_err();
        assert_eq!(err.key(), "duty-unknown");
    }

    #[test]
    fn an_unconfined_host_is_unready_for_a_closed_network_only() {
        let network = ClosedNetwork {
            launcher: PathBuf::from("unused-on-unconfined-host"),
            port: None,
        };
        assert_eq!(
            confinement_lacking(Host::Other, None, Some(&network)),
            Some((
                Lack::Setting(LANE_NETWORK_KEY),
                "lane-network-unconfined",
                LANE_NETWORK_OFF.to_owned(),
            ))
        );
        assert!(confinement_lacking(Host::Other, None, None).is_none());
    }
}
