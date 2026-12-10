//! Whether a bound controller's fleet watch can wake it at its turn end,
//! and the start command it is told where nothing can. A live watch claim
//! is followed by the controller's waiter, `follow.sh` on the watch's log
//! in a `tmp/waiter.*` directory of the claim's working directory. Copilot
//! needs a single pass that exits on new output. With no live claim,
//! `ORCH_WAKE_PROCESS` and `ORCH_WAKE_START` can name the home's attached
//! waiter or standing service. The check reads the claim, the settings and the process
//! table and starts nothing. What it cannot judge is reported separately
//! and the turn goes on to its other checks.

use std::path::{Path, PathBuf};

use agent_runtime::harness::Harness;
use agent_runtime::process::{self, CommandLine, HookWaiters};
use agent_runtime::reading::Reading;
use agent_runtime::session;
use agent_runtime::settings::{self as shared, Keys};
use regex::Regex;

use super::answer::Said;
use super::identity::Lane;
use super::marks;
use super::model;
use super::payload::Payload;
use super::{Flow, Turn, Vars};
use crate::watch::claim;

/// The home's own wake pattern and start command.
const PROCESS_KEY: &str = "ORCH_WAKE_PROCESS";
const START_KEY: &str = "ORCH_WAKE_START";

const SINGLE_PASS_HELP: &str = "Stop any continuous follow. Save the script from § Single passes in the installed orch skill's references/watch-delivery.md as follow.sh in a fresh reader directory, then run it as an attached async shell call:";

/// A watch's wake depends on the follow and the harness. A home's own
/// wake process types into the session on every harness.
enum Wake {
    Watch { follow: claim::Follow, cwd: PathBuf },
    Home(Home),
}

struct Home {
    pattern: Regex,
    start: String,
}

/// A gap in the check: its key, the input it names and the cause.
type Gap = (&'static str, String, String);

pub(super) struct Notice {
    pub(super) text: String,
    pub(super) unjudged: bool,
}

/// The bound controller's wake at its turn end: held under `wake=unarmed`
/// with the start command where nothing can wake it, and under
/// `wake=unwatched` where the claim's waiter runs on a harness its output
/// cannot wake; either is told and passed on a continued turn, whose hold
/// is the loop `stop_hook_active` ends. A gap is said under its own key;
/// every note this check writes is carried into a later refusal of the
/// same turn end. The watch's facts follow the binding: the caller hands
/// the fleet record `fleet` that binds it.
pub(super) fn check(
    turn: &mut Turn,
    vars: &Vars,
    lane: &Lane,
    payload: &Payload,
    fleet: &Path,
) -> Flow {
    let harness = Harness::parse(marks::harness_word(turn.harness));
    let wake = match wake(lane, vars, fleet, harness) {
        Ok(Some(wake)) => wake,
        Ok(None) => return Ok(()),
        Err(gap) => return report_gap(turn, gap),
    };
    if let Wake::Watch { follow, cwd } = &wake
        && harness == Some(Harness::Copilot)
    {
        if let Some(flow) = check_copilot_completion(turn, vars, payload) {
            return flow;
        }
        return check_copilot_watch(turn, payload, follow, cwd);
    }
    let (pattern, start, woken) = match &wake {
        Wake::Watch { follow, .. } => (
            follow.pattern.as_ref(),
            follow.start.as_str(),
            harness.is_none_or(Harness::starts_turn_on_output),
        ),
        Wake::Home(home) => (Some(&home.pattern), home.start.as_str(), true),
    };
    let Some(pattern) = pattern else {
        return held(turn, payload, Said::WakeUnarmed, start);
    };
    if matches!(&wake, Wake::Home(_)) && harness == Some(Harness::Copilot) {
        return match copilot_home_route(pattern) {
            Ok(Some(true)) => check_copilot_completion(turn, vars, payload).unwrap_or(Ok(())),
            Ok(Some(false)) => Ok(()),
            Ok(None) => held(turn, payload, Said::WakeUnarmed, start),
            Err(cause) => report_gap(turn, ("wake-process", pattern.as_str().to_owned(), cause)),
        };
    }
    let running = claim::running(pattern);
    match running {
        Ok(Some(_)) if !woken => held(turn, payload, Said::WakeUnwatched, start),
        Ok(Some(_)) => Ok(()),
        Ok(None) => held(turn, payload, Said::WakeUnarmed, start),
        Err(cause) => report_gap(turn, ("wake-process", pattern.as_str().to_owned(), cause)),
    }
}

/// Whether the matched home wake depends on an attached command. A
/// matching standing service can wake Copilot even after Autopilot ends.
fn copilot_home_route(pattern: &Regex) -> Result<Option<bool>, String> {
    let eligible = copilot_processes(HookWaiters::AttachedOrService)?;
    let readable = eligible
        .into_iter()
        .filter(|(_, line)| matches!(line, CommandLine::Arguments(_)));
    let attached = copilot_processes(HookWaiters::Attached)?;
    let attached_ids: std::collections::HashSet<_> =
        attached.into_iter().map(|(pid, _)| pid).collect();
    let (attached, standing): (Vec<_>, Vec<_>) =
        readable.partition(|(pid, _)| attached_ids.contains(pid));
    if claim::running_in(pattern, standing)?.is_some() {
        Ok(Some(false))
    } else {
        Ok(claim::running_in(pattern, attached)?.map(|_| true))
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the turn-end hook reads only its own Copilot session to judge this stop"
)]
fn check_copilot_completion(turn: &mut Turn, vars: &Vars, payload: &Payload) -> Option<Flow> {
    let home = model::harness_home(Harness::Copilot, vars);
    match session::copilot_task_completed(&home, &payload.session, payload.copilot_stop_time()) {
        // See the measured Task complete exit in watch-delivery.md.
        Reading::Live(true) => Some(held(
            turn,
            payload,
            Said::WakeUnarmed,
            "lane-mail-check: wake-stop=task-complete\n\
             Copilot holds the attached waiter's result after task_complete. \
             End the turn without calling task_complete so the waiter can wake it.",
        )),
        Reading::Unreadable { cause } => {
            report(
                turn,
                &Said::WakeUnjudged {
                    gap: "wake-stop-record",
                    value: payload.session.clone(),
                },
                cause,
            );
            None
        }
        Reading::Live(false) | Reading::Gone => None,
    }
}

fn check_copilot_watch(
    turn: &mut Turn,
    payload: &Payload,
    follow: &claim::Follow,
    cwd: &Path,
) -> Flow {
    let error = |cause| ("wake-process", cwd.display().to_string(), cause);
    let lines = match copilot_processes(HookWaiters::Attached) {
        Ok(lines) => lines,
        Err(cause) => return report_gap(turn, error(cause)),
    };
    let running =
        single_pass_body(cwd).and_then(|body| follow.single_pass_in(&body, lines).map_err(error));
    match running {
        Ok(claim::SinglePass::Running(_)) => Ok(()),
        Ok(claim::SinglePass::Unarmed(miss)) => {
            let start = format!(
                "lane-mail-check: wake-single-pass={}\n{SINGLE_PASS_HELP}\n{}",
                miss.key(),
                follow.linked_start()
            );
            held(turn, payload, Said::WakeUnarmed, &start)
        }
        Err(gap) => report_gap(turn, gap),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the turn end reads its own session for the wake judgment and acts on no process"
)]
fn copilot_processes(waiters: HookWaiters) -> Result<Vec<(u32, CommandLine)>, String> {
    process::hook_command_lines(Harness::Copilot, waiters).map_err(|error| error.cause.to_owned())
}

fn report_gap(turn: &mut Turn, (gap, value, cause): Gap) -> Flow {
    report(turn, &Said::WakeUnjudged { gap, value }, &cause);
    Ok(())
}

fn single_pass_body(cwd: &Path) -> Result<String, Gap> {
    // The watch resolves its project from the cwd it records, not from
    // the checkout whose hook happens to be checking this fleet.
    let roots = shared::roots(cwd)
        .map_err(|e| ("wake-recipe", cwd.display().to_string(), e.to_string()))?;
    let path = claim::single_pass_recipe_path(&roots.project);
    claim::single_pass_recipe(&path)
        .map_err(|e| ("wake-recipe", path.display().to_string(), e.to_string()))
}

/// Nothing can wake the controller, for the reason `said` names: a
/// continued turn is told, any other turn end held.
fn held(turn: &mut Turn, payload: &Payload, said: Said, start: &str) -> Flow {
    if payload.active {
        report(turn, &said, start);
        return Ok(());
    }
    Err(turn.refuse(said, start))
}

/// Said on stderr, and kept for a later refusal's text.
fn report(turn: &mut Turn, said: &Said, cause: &str) {
    turn.note(said, cause);
    turn.wake = Some(Notice {
        text: said.text(cause),
        unjudged: matches!(said, Said::WakeUnjudged { .. }),
    });
}

/// What wakes the controller of the fleet record at `fleet`: the live
/// claim's waiter, else the home's own setting, else nothing to check.
fn wake(
    lane: &Lane,
    vars: &Vars,
    fleet: &Path,
    harness: Option<Harness>,
) -> Result<Option<Wake>, Gap> {
    let record = |path: &Path, cause: String| ("wake-record", path.display().to_string(), cause);
    if let Ok(paths) = claim::Paths::of(fleet) {
        let held = claim::read(&paths).map_err(|e| record(&paths.pid, e.to_string()))?;
        if let Some(held) = held {
            match claim::read_live(&held) {
                Reading::Live(_) => {
                    if held.cwd.is_empty() {
                        let cause = "the live watch claim names no cwd".to_owned();
                        return Err(record(&paths.pid, cause));
                    }
                    let cwd = PathBuf::from(held.cwd);
                    let follow = if harness == Some(Harness::Copilot) {
                        // The strict pass matcher checks the linked log itself.
                        claim::pass_waiter(&cwd, &held.origin, &paths.log)
                    } else {
                        claim::waiter(&cwd, &held.origin, &paths.log)
                    };
                    return Ok(Some(Wake::Watch { follow, cwd }));
                }
                Reading::Gone => {}
                Reading::Unreadable { cause } => return Err(record(&paths.pid, cause.to_owned())),
            }
        }
    }
    home_wake(lane, vars).map(|home| home.map(Wake::Home))
}

fn home_wake(lane: &Lane, vars: &Vars) -> Result<Option<Home>, Gap> {
    let setting = |key: &'static str, cause: String| ("wake-setting", key.to_owned(), cause);
    let roots = shared::roots(&lane.root)
        .map_err(|e| setting(PROCESS_KEY, crate::Error::from(e).to_string()))?;
    let environment: Vec<_> = std::env::vars_os().collect();
    let keys = Keys {
        read: &[],
        load: &[PROCESS_KEY, START_KEY],
    };
    let values = shared::layered(&roots.project, &environment, vars.private_env, &keys)
        .map_err(|e| setting(PROCESS_KEY, crate::Error::from(e).to_string()))?;
    let Some(process) = values.get(PROCESS_KEY) else {
        return Ok(None);
    };
    // The instruction tells the operator how to clear the refusal.
    let Some(start) = values.get(START_KEY) else {
        let cause = format!("{PROCESS_KEY} is set but no start command is set");
        return Err(setting(START_KEY, cause));
    };
    let pattern =
        Regex::new(process).map_err(|e| ("wake-process", process.to_owned(), e.to_string()))?;
    Ok(Some(Home {
        pattern,
        start: start.to_owned(),
    }))
}
