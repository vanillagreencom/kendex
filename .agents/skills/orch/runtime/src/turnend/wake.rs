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

use std::fs::{self, File};
use std::io::Read;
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

const SINGLE_PASS_HELP: &str = "Stop any continuous follow. Save the single-pass follow from skills/orch/references/watch-delivery.md § Single passes in a fresh reader directory, then run it as an attached async shell call:";

// The documented pass exits as soon as it delivers new lines. A matching
// process name alone cannot distinguish it from the repeat-watch pipeline.
// Keep this in sync with § Single passes; the wake test runs that example.
const SINGLE_PASS: &str = r#"n=$2
remaining=6300
while :; do
  lines="$(
    sed -n "${n},\$p" "$1" | while IFS= read -r line; do
      printf '%s: %s\n' "$n" "$line"; n=$((n + 1))
    done
  )" || exit 2
  if [ -n "$lines" ]; then printf '%s\n' "$lines"; exit 0; fi
  [ "$remaining" -gt 0 ] || exit 0
  sleep 1 || exit 2
  remaining=$((remaining - 1))
done"#;

/// What wakes the controller: the processes `pattern` matches, `None`
/// where nothing can, and the command that starts one. `follow` marks the
/// live claim's waiter, whose wake depends on its form and the harness;
/// the home's own wake process types into the session on every harness.
struct Wake {
    pattern: Option<Regex>,
    start: String,
    follow: bool,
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
    let single_pass = wake.follow && harness == Some(Harness::Copilot);
    let start = if single_pass {
        format!("{SINGLE_PASS_HELP}\n{}", wake.start)
    } else {
        wake.start
    };
    let Some(pattern) = &wake.pattern else {
        return held(turn, payload, Said::WakeUnarmed, &start);
    };
    // An install naming no harness keeps the answer every harness had.
    let woken = harness.is_none_or(Harness::starts_turn_on_output);
    let running = if single_pass {
        running_single_pass(pattern)
    } else {
        claim::running(pattern).map(|line| line.is_some())
    };
    match running {
        Ok(true) if wake.follow && !single_pass && !woken => {
            held(turn, payload, Said::WakeUnwatched, &start)
        }
        Ok(true) => Ok(()),
        Ok(false) => held(turn, payload, Said::WakeUnarmed, &start),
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

/// Recognize a running `sh` invocation of the documented pass on the
/// claim's log. Match the same waiter paths as `claim::running` so a
/// succession's stale reader cannot satisfy this check.
fn running_single_pass(pattern: &Regex) -> Result<bool, String> {
    let own = std::process::id();
    let lines = agent_runtime::process::command_lines().map_err(|e| e.cause.to_owned())?;
    Ok(lines
        .iter()
        .filter(|(pid, _)| *pid != own)
        .any(|(_, words)| {
            single_pass_script(pattern, &words.join(" ")).is_some_and(|script| {
                // Never read a non-regular file or more than the example with
                // its optional final newline plus one byte to detect extra text.
                let limit = SINGLE_PASS.len() as u64 + 2;
                if !fs::metadata(&script).is_ok_and(|meta| meta.is_file() && meta.len() < limit) {
                    return false;
                }
                let mut body = String::new();
                File::open(&script)
                    .and_then(|file| file.take(limit).read_to_string(&mut body))
                    .is_ok()
                    && body.strip_suffix('\n').unwrap_or(&body) == SINGLE_PASS
            })
        }))
}

fn single_pass_script(pattern: &Regex, line: &str) -> Option<PathBuf> {
    let (shell, args) = line.split_once(' ')?;
    if Path::new(shell).file_name()?.to_str()? != "sh" {
        return None;
    }
    let log = pattern
        .find(args)?
        .as_str()
        .strip_prefix("follow.sh ")?
        .trim_end();
    let script = Path::new(log).with_file_name("follow.sh");
    let cursor = args
        .strip_prefix(script.to_str()?)?
        .strip_prefix(' ')?
        .strip_prefix(log)?
        .strip_prefix(' ')?;
    cursor.parse::<u64>().ok().filter(|n| *n > 0)?;
    Some(script)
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
                    let claim::Follow { pattern, start } =
                        claim::waiter(Path::new(&held.cwd), &held.origin, &paths.log);
                    return Ok(Some(Wake {
                        pattern,
                        start,
                        follow: true,
                    }));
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
    Ok(Some(Wake {
        pattern: Some(pattern),
        start: start.to_owned(),
        follow: false,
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
                .arg("1")
                .stdin(Stdio::null())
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

    #[test]
    fn copilot_needs_a_single_pass_not_a_running_repeat_watch() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let fleet = root.join("fleet.json");
        let paths = claim::Paths::of(&fleet).unwrap();
        let Reading::Live(identity) = process::identity(std::process::id()) else {
            panic!("the test process must be live to stand in as the watch");
        };
        claim::write(
            &paths,
            &claim::Record {
                identity: &identity,
                pane: "%1",
                origin: "hand",
                script: "test-watch",
                cwd: root.to_str().unwrap(),
                cleanup: None,
            },
        )
        .unwrap();
        let lane = Lane {
            root: root.clone(),
            common: None,
            mail_root: root.join("mail"),
            item: None,
        };
        let vars = Vars::read(false);
        let mut turn = Turn::new(HookHarness::Copilot, root.join(".github/hooks"));
        let payload = Payload::decode(br#"{"sessionId":"overseer"}"#, false)
            .unwrap_or_else(|invalid| panic!("{}", invalid.0));

        let reader = root.join("tmp/waiter.repeat");
        fs::create_dir_all(&reader).unwrap();
        fs::write(&paths.log, "").unwrap();
        std::os::unix::fs::symlink(&paths.log, reader.join("watch.log")).unwrap();
        let repeat = FollowProcess::start(
            &reader,
            "tail -n +1 -F \"$1\" | while read -r line; do :; done\n",
        );
        let refusal = check(&mut turn, &vars, &lane, &payload, &fleet)
            .expect_err("Copilot cannot wake on output from a continuous follow");
        assert!(
            refusal
                .stderr
                .lines()
                .any(|line| line == "lane-mail-check: wake=unarmed")
        );
        drop(repeat);

        let passes = include_str!("../../../references/watch-delivery.md")
            .split_once("## Single passes\n")
            .unwrap()
            .1;
        let example = passes
            .split_once("```sh\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let _pass = FollowProcess::start(&reader, example);
        let mut turn = Turn::new(HookHarness::Copilot, root.join(".github/hooks"));
        assert!(check(&mut turn, &vars, &lane, &payload, &fleet).is_ok());
    }
}
