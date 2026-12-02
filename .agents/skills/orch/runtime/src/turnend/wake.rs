//! Whether a bound controller's fleet watch can wake it at its turn end,
//! and the start command it is told where nothing can. A live watch claim
//! is followed by the controller's waiter, `follow.sh` on the watch's log
//! in a `tmp/waiter.*` directory of the claim's working directory. Copilot
//! needs a single pass that exits on new output, not a continuous follow;
//! other harnesses need to start a turn on background output. With no
//! live claim, a home whose settings name `ORCH_WAKE_PROCESS` and
//! `ORCH_WAKE_START` (Jarvis's watch loop) is woken by the process that
//! pattern names; any other session with no live claim is woken by a
//! single pass's exit and is not checked. The check reads the claim, the
//! settings and the process table and starts nothing: the start command is
//! printed, never run. What it cannot judge is said under its own key and
//! the turn goes on to its other checks.

use std::path::{Path, PathBuf};

use agent_runtime::harness::Harness;
use agent_runtime::reading::Reading;
use agent_runtime::settings::{self as shared, Keys};
use regex::Regex;

use super::answer::Said;
use super::identity::Lane;
use super::marks;
use super::payload::Payload;
use super::{Flow, Turn, Vars};
use crate::watch::claim;

/// The home's own wake pattern and start command, for a home no watch
/// claim covers.
const PROCESS_KEY: &str = "ORCH_WAKE_PROCESS";
const START_KEY: &str = "ORCH_WAKE_START";

const SINGLE_PASS_HELP: &str = "Stop any continuous follow. Save the script from § Single passes in the installed orch skill's references/watch-delivery.md as follow.sh in a fresh reader directory, then run it as an attached async shell call:";

/// A watch's wake depends on the follow and the harness. A home's own
/// wake process types into the session on every harness.
enum Wake {
    Watch { follow: claim::Follow, cwd: PathBuf },
    Home { pattern: Regex, start: String },
}

/// A gap in the check: its key, the input it names and the cause.
type Gap = (&'static str, String, String);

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
    let wake = match wake(lane, vars, fleet) {
        Ok(Some(wake)) => wake,
        Ok(None) => return Ok(()),
        Err((gap, value, cause)) => {
            report(turn, &Said::WakeUnjudged { gap, value }, &cause);
            return Ok(());
        }
    };
    let harness = Harness::parse(marks::harness_word(turn.harness));
    if let Wake::Watch { follow, cwd } = &wake
        && harness == Some(Harness::Copilot)
    {
        return check_single_pass(turn, payload, follow, cwd);
    }
    let (pattern, start, woken) = match &wake {
        Wake::Watch { follow, .. } => (
            follow.pattern.as_ref(),
            follow.start.as_str(),
            harness.is_none_or(Harness::starts_turn_on_output),
        ),
        Wake::Home { pattern, start } => (Some(pattern), start.as_str(), true),
    };
    let Some(pattern) = pattern else {
        return held(turn, payload, Said::WakeUnarmed, start);
    };
    match claim::running(pattern) {
        Ok(Some(_)) if !woken => held(turn, payload, Said::WakeUnwatched, start),
        Ok(Some(_)) => Ok(()),
        Ok(None) => held(turn, payload, Said::WakeUnarmed, start),
        Err(cause) => {
            let gap = Said::WakeUnjudged {
                gap: "wake-process",
                value: pattern.as_str().to_owned(),
            };
            report(turn, &gap, &cause);
            Ok(())
        }
    }
}

fn check_single_pass(
    turn: &mut Turn,
    payload: &Payload,
    follow: &claim::Follow,
    cwd: &Path,
) -> Flow {
    let running = match &follow.pattern {
        None => Ok(claim::SinglePass::Unarmed(
            claim::SinglePassMiss::NoWaiterPattern,
        )),
        Some(pattern) => single_pass_body(cwd).and_then(|body| {
            follow
                .running_single_pass(&body)
                .map_err(|cause| ("wake-process", pattern.as_str().to_owned(), cause))
        }),
    };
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
        Err((gap, value, cause)) => {
            report(turn, &Said::WakeUnjudged { gap, value }, &cause);
            Ok(())
        }
    }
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
    turn.wake = Some(said.text(cause));
}

/// What wakes the controller of the fleet record at `fleet`: the live
/// claim's waiter, else the home's own setting, else nothing to check.
fn wake(lane: &Lane, vars: &Vars, fleet: &Path) -> Result<Option<Wake>, Gap> {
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
                    let follow = claim::waiter(&cwd, &held.origin, &paths.log);
                    return Ok(Some(Wake::Watch { follow, cwd }));
                }
                Reading::Gone => {}
                Reading::Unreadable { cause } => return Err(record(&paths.pid, cause.to_owned())),
            }
        }
    }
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
    // No command means no remedy that could clear a refusal.
    let Some(start) = values.get(START_KEY) else {
        let cause = format!("{PROCESS_KEY} is set but no start command is set");
        return Err(setting(START_KEY, cause));
    };
    let pattern =
        Regex::new(process).map_err(|e| ("wake-process", process.to_owned(), e.to_string()))?;
    Ok(Some(Wake::Home {
        pattern,
        start: start.to_owned(),
    }))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes a claim and owns its real shell and tail process group"
)]
mod tests {
    use super::*;
    use crate::turnend::answer::Harness as HookHarness;
    use agent_runtime::process::{self, Identity};
    use std::fs;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    struct FollowProcess(Child, Identity);

    impl FollowProcess {
        fn start(dir: &Path, body: &str) -> Self {
            let script = dir.join("follow.sh");
            fs::write(&script, body).unwrap();
            let child = Command::new("sh")
                .arg(script)
                .arg(dir.join("watch.log"))
                .arg("2320")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap();
            let Reading::Live(identity) = process::identity(child.id()) else {
                panic!("the fixture's follow exited before the wake check");
            };
            Self(child, identity)
        }
    }

    impl Drop for FollowProcess {
        fn drop(&mut self) {
            let _ = process::stop_group(&self.1, Duration::ZERO);
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn assert_unarmed(result: Flow, case: &str, miss: &str) {
        let refusal = result.expect_err(case);
        let lines: Vec<_> = refusal.stderr.lines().collect();
        assert!(
            lines.contains(&"lane-mail-check: wake=unarmed"),
            "{case}: {}",
            refusal.stderr
        );
        assert!(
            lines.contains(&format!("lane-mail-check: wake-single-pass={miss}").as_str()),
            "{case}: {}",
            refusal.stderr
        );
    }

    #[test]
    fn copilot_needs_a_single_pass_on_the_claims_log() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let fleet = root.join("fleet.json");
        let paths = claim::Paths::of(&fleet).unwrap();
        let Reading::Live(identity) = process::identity(std::process::id()) else {
            panic!("the test process must be live to stand in as the watch");
        };
        let record = claim::Record {
            identity: &identity,
            pane: "%1",
            origin: "succession",
            script: "test-watch",
            cwd: root.to_str().unwrap(),
            cleanup: None,
        };
        claim::write(&paths, &record).unwrap();
        let lane = Lane {
            root: root.clone(),
            common: None,
            mail_root: root.join("mail"),
            item: None,
        };
        let vars = Vars::read(false);
        let payload = Payload::decode(br#"{"sessionId":"overseer"}"#, false)
            .unwrap_or_else(|invalid| panic!("{}", invalid.0));

        // A freshly succeeded watch has no linked reader. An unavailable
        // guide cannot clear this refusal.
        fs::write(&paths.log, "").unwrap();
        let mut turn = Turn::new(HookHarness::Copilot, root.join(".github/hooks"));
        assert_unarmed(
            check(&mut turn, &vars, &lane, &payload, &fleet),
            "succession-without-guide",
            "no-waiter-pattern",
        );
        claim::release(&paths, &identity).unwrap();
        claim::write(
            &paths,
            &claim::Record {
                origin: "hand",
                ..record
            },
        )
        .unwrap();

        let other = root.join("other-fleet");
        fs::create_dir(&other).unwrap();
        let other_paths = claim::Paths::of(&other.join("fleet.json")).unwrap();
        fs::write(&other_paths.log, "").unwrap();
        let guide = root.join(".agents/skills/orch/references/watch-delivery.md");
        fs::create_dir_all(guide.parent().unwrap()).unwrap();
        let shipped_guide = include_str!("../../../references/watch-delivery.md");
        fs::write(&guide, shipped_guide).unwrap();
        let published = shipped_guide
            .lines()
            .skip_while(|line| *line != "## Single passes")
            .skip_while(|line| *line != "```sh")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !published.is_empty(),
            "the shipped single-pass fence is empty"
        );
        let documented = format!("{published}\n");
        let old = "# saved before the recipe changed\nread -r line";
        let cases = [
            ("absent", None, &paths.log, Some("no-waiter-argv")),
            (
                "continuous",
                Some("tail -n +2320 -F \"$1\" | while read -r line; do :; done\n"),
                &paths.log,
                Some("recipe-mismatch"),
            ),
            (
                "other-log",
                Some(documented.as_str()),
                &other_paths.log,
                Some("log-identity"),
            ),
            ("claimed-log", Some(&documented), &paths.log, None),
            (
                "stale-recipe",
                Some(old),
                &paths.log,
                Some("recipe-mismatch"),
            ),
            ("no-final-newline", Some(&published), &paths.log, None),
        ];
        for (case, body, log, miss) in cases {
            let _reader = body.map(|body| {
                let reader = root.join("tmp").join(format!("waiter.{case}"));
                fs::create_dir_all(&reader).unwrap();
                std::os::unix::fs::symlink(log, reader.join("watch.log")).unwrap();
                FollowProcess::start(&reader, body)
            });
            let mut turn = Turn::new(HookHarness::Copilot, root.join(".github/hooks"));
            let result = check(&mut turn, &vars, &lane, &payload, &fleet);
            if let Some(miss) = miss {
                assert_unarmed(result, case, miss);
            } else {
                assert!(result.is_ok(), "{case}: expected an armed wake");
                assert!(turn.wake.is_none(), "{case}: {:?}", turn.wake);
            }
        }
    }
}
