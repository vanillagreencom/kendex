use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use kendex_core::error::CoreError;
use kendex_core::pi_ext;
use rustix::process::{Pid, Signal, kill_process};

use super::{fixture, kendex, kendex_command, rooted, write};

#[test]
fn stopping_update_pi_stops_npm_and_keeps_the_installed_package() {
    let mut survivors = Vec::new();
    for signal in [Signal::TERM, Signal::KILL] {
        let tmp = fixture();
        let home = rooted(&tmp);
        let project = home.join("dev/app");
        let pi = project.join(".pi");
        let source = project.join("catalog/pi-extensions/pi-widgets/package.json");
        let args = ["update-pi", "--scope", "project"];
        write(
            &source,
            r#"{"name":"pi-widgets","version":"2.0.0","bin":{"widgets":"./index.js"}}"#,
        );
        assert!(kendex(&home, &project, &args).status.success());
        let installed = pi_ext::installed_hash(&pi, "pi-widgets").unwrap().unwrap();
        let settings = fs::read(pi_ext::settings_path(&pi)).unwrap();
        let link = pi_ext::bin_dir(&pi).join("widgets");
        let target = fs::read_link(&link).unwrap();
        assert_eq!(
            target,
            pi_ext::packages_dir(&pi).join("pi-widgets/index.js")
        );

        write(
            &source,
            r#"{"name":"pi-widgets","version":"3.0.0","bin":{"widgets-new":"./index.js"},"dependencies":{"dep":"1.0.0"}}"#,
        );
        let npm = home.join("bin/npm");
        write(
            &npm,
            r#"#!/bin/sh
[ "$1" = install ] || exit 2
# Both npm and its worker stay up through TERM, as an uncooperative lifecycle script can.
trap '' TERM
while [ -f "$NPM_TEST_HOLD" ]; do /bin/sleep 0.05; done &
worker=$!
printf 'incomplete build\n' > index.js
printf '%s\n%s\n%s\n' "$$" "$worker" "$PWD" > "$NPM_TEST_READY.tmp"
/bin/mv "$NPM_TEST_READY.tmp" "$NPM_TEST_READY"
wait "$worker"
"#,
        );
        fs::set_permissions(npm, fs::Permissions::from_mode(0o755)).unwrap();
        let hold = home.join("npm-hold");
        let ready = home.join("npm-ready");
        write(&hold, "");
        let mut update = Update {
            hold: &hold,
            child: kendex_command(&home, &project, &args)
                .env("NPM_TEST_HOLD", &hold)
                .env("NPM_TEST_READY", &ready)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        };
        let started = until(Duration::from_secs(10), || fs::read_to_string(&ready).ok())
            .expect("fake npm starts and reports its worker and working directory");
        let mut lines = started.lines();
        let npm_pid = lines.next().unwrap().parse().unwrap();
        let worker = lines.next().unwrap().parse().unwrap();
        let stage = PathBuf::from(lines.next().unwrap());
        let group = rustix::process::getpgid(Some(Pid::from_raw(npm_pid).unwrap())).unwrap();
        let members = active_group(group);
        assert!(members.contains(&npm_pid) && members.contains(&worker));
        assert!(update.child.try_wait().unwrap().is_none());
        let kendex_pid = Pid::from_raw(update.child.id().try_into().unwrap()).unwrap();
        kill_process(kendex_pid, signal).unwrap();
        let exit = until(Duration::from_secs(10), || update.child.try_wait().unwrap())
            .expect("kendex exits after the signal");
        assert_eq!(exit.signal(), Some(signal.as_raw()));

        assert_eq!(
            pi_ext::installed_hash(&pi, "pi-widgets").unwrap(),
            Some(installed)
        );
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert!(!pi_ext::bin_dir(&pi).join("widgets-new").exists());
        assert_eq!(fs::read(pi_ext::settings_path(&pi)).unwrap(), settings);
        assert_eq!(
            fs::read(stage.join("index.js")).unwrap(),
            b"incomplete build\n"
        );
        assert_eq!(pi_ext::list_installed(&pi).unwrap(), ["pi-widgets"]);
        let staging_slot = stage.parent().unwrap();
        assert_eq!(staging_slot.parent().unwrap(), pi_ext::packages_dir(&pi));
        assert!(
            matches!(pi_ext::read(staging_slot), Err(CoreError::Io { source, .. })
            if source.kind() == io::ErrorKind::NotFound)
        );

        // Reparented zombies cannot run package scripts or write to disk.
        let stopped = until(Duration::from_secs(3), || {
            active_group(group).is_empty().then_some(())
        });
        if stopped.is_none() {
            survivors.push(signal);
        }
    }
    assert!(
        survivors.is_empty(),
        "npm groups still have live members after {survivors:?}"
    );
}

struct Update<'a> {
    hold: &'a Path,
    child: Child,
}

impl Drop for Update<'_> {
    fn drop(&mut self) {
        // A baseline failure still releases the test's fake npm.
        let _ = fs::remove_file(self.hold);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn until<T>(limit: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[allow(clippy::unwrap_used)]
fn active_group(group: Pid) -> Vec<i32> {
    let output = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,pgid=,stat="])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut row = line.split_whitespace();
            let pid = row.next().unwrap().parse().unwrap();
            // ps can print out-of-range PGIDs for processes outside the test group.
            let pgid: i64 = row.next().unwrap().parse().unwrap();
            let state = row.next().unwrap();
            (pgid == i64::from(group.as_raw_pid()) && !state.starts_with('Z')).then_some(pid)
        })
        .collect()
}
