//! The fakes the live-effect suites of the `orch-runtime` executable share:
//! a private tmux server, a child the test owns, the binary run with that
//! server in `$TMUX` and a stub harness selected, the request builders and
//! the planted records. Each suite is a `[[test]]` target of its own, so this
//! module is included by path; what one suite leaves unused is dead to it.
#![allow(
    dead_code,
    reason = "each suite includes this module by path and uses a subset of its fakes"
)]
#![allow(
    clippy::disallowed_methods,
    reason = "the process tests hold owned children and a private tmux server and read them directly"
)]

use serde_json::{Value, json};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

use agent_runtime::clock::Clock;
use agent_runtime::launch::shell_quote;
use agent_runtime::process::Identity;
use orch_runtime::error::Error;
use orch_runtime::watch;

#[path = "../../../agent-runtime/tests/rust/account_planters.rs"]
mod account_planters;
pub use account_planters::*;
#[path = "../../../agent-runtime/tests/rust/isolation.rs"]
mod isolation;
pub use isolation::*;

pub fn copilot_at_par_model_list(probed: Option<&Path>) -> String {
    let probe = probed
        .map(|path| {
            format!(
                "  printf '%s\\n%s\\n' \"$HOME\" \"${{COPILOT_HOME-}}\" > '{}'\n",
                path.display()
            )
        })
        .unwrap_or_default();
    let body = concat!(
        r#"{"jsonrpc":"2.0","id":1,"result":{"models":["#,
        r#"{"id":"claude-opus-5.5","billing":{"tokenPrices":{"inputPrice":400,"outputPrice":2000,"longContext":{"inputPrice":400,"outputPrice":2000}}}},"#,
        r#"{"id":"gpt-6","billing":{"tokenPrices":{"inputPrice":400,"outputPrice":2000,"longContext":{"inputPrice":800,"outputPrice":4000}}}}]}}"#,
    );
    format!(
        r#"if [ "$1" = --headless ]; then
{probe}  body='{body}'
  printf 'Content-Length: %s\r\n\r\n%s' "${{#body}}" "$body"
  cat > /dev/null
  exit 0
fi
"#
    )
}

/// An item's record under the state directory `dir`, at the place
/// orch-runtime reads and writes it, its folder made so a row can plant
/// the file there.
pub fn item_record(dir: &Path, item: &str) -> PathBuf {
    let path = orch_runtime::state::item_path(dir, item);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

/// A copy of the executable `from` at `to`, made by a child `cp`, for the
/// reason [`write_executable`] writes through a child: a copy this test
/// process makes holds `to` open for writing, every other test thread's child
/// holds that descriptor too between its fork and its exec, and running `to`
/// meanwhile fails `ETXTBSY`. A new `to` takes `from`'s mode bits.
pub fn copy_executable(from: &Path, to: &Path) {
    let out = Command::new("cp")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .arg("--")
        .arg(from)
        .arg(to)
        .output()
        .expect("cp");
    assert!(
        out.status.success(),
        "copy-executable {} {}: {}",
        from.display(),
        to.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The one injected clock as a test drives it: time
/// moves only when the test passes it, and a `sleep` blocks its thread
/// until the clock has reached its wake time. Shared by the runner's two
/// duty threads and the operation handle alike, so one `pass` wakes every
/// wait that came due and the test proves order by what ran, never by
/// waiting real time.
pub struct FakeClock {
    state: Mutex<FakeState>,
    woke: Condvar,
    /// How long a `pass` waits, in real time, for the woken threads to come
    /// back to sleep before it reports them stuck.
    pub settle: Duration,
}

struct FakeState {
    start: Instant,
    now: Instant,
    /// The epoch second the fake wall clock reads.
    wall: u64,
    /// The wake time of every thread blocked in `sleep`.
    sleepers: Vec<Instant>,
}

impl Default for FakeClock {
    fn default() -> FakeClock {
        FakeClock::new()
    }
}

impl FakeClock {
    pub fn new() -> FakeClock {
        let start = Instant::now();
        FakeClock {
            state: Mutex::new(FakeState {
                start,
                now: start,
                wall: 1_769_700_000,
                sleepers: Vec::new(),
            }),
            woke: Condvar::new(),
            settle: Duration::from_secs(20),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Fake time since the clock was made.
    pub fn elapsed(&self) -> Duration {
        let s = self.lock();
        s.now.duration_since(s.start)
    }

    /// The fake wall clock's epoch second.
    pub fn wall_secs(&self) -> u64 {
        self.lock().wall
    }

    /// Advance `d` and wait until every sleeper that came due has run and
    /// gone back to sleep: the sleeper count is back to what it was and no
    /// sleeper's wake time has passed. A thread that ended instead of
    /// sleeping again makes this fail with the sleepers it still sees; use
    /// [`FakeClock::release`] to wake threads that are about to stop.
    pub fn pass(&self, d: Duration) {
        let mut s = self.lock();
        let before = s.sleepers.len();
        s.now += d;
        s.wall += d.as_secs();
        self.woke.notify_all();
        let deadline = Instant::now() + self.settle;
        loop {
            let settled = s.sleepers.len() >= before && s.sleepers.iter().all(|w| *w > s.now);
            if settled {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the woken threads did not come back to sleep: {} of {before} sleeping, now+{:?}",
                s.sleepers.len(),
                s.now.duration_since(s.start)
            );
            let (guard, _) = self
                .woke
                .wait_timeout(s, Duration::from_millis(20))
                .unwrap_or_else(|p| p.into_inner());
            s = guard;
        }
    }

    /// Advance `d` and wake what came due, waiting for nothing: for a thread
    /// that will see a stop and end rather than sleep again.
    pub fn release(&self, d: Duration) {
        let mut s = self.lock();
        s.now += d;
        s.wall += d.as_secs();
        self.woke.notify_all();
    }

    /// How many threads are blocked in `sleep` now.
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers.len()
    }

    /// Whether a thread sleeps and every sleeper's wake is still ahead: a
    /// woken thread keeps its wake listed until it runs again, so a count
    /// alone reads a thread mid-work as asleep.
    pub fn asleep(&self) -> bool {
        let s = self.lock();
        !s.sleepers.is_empty() && s.sleepers.iter().all(|wake| s.now < *wake)
    }

    /// Wait, in real time, until `n` threads are blocked in `sleep`.
    pub fn await_sleepers(&self, n: usize) {
        let mut s = self.lock();
        let deadline = Instant::now() + self.settle;
        while s.sleepers.len() < n {
            assert!(
                Instant::now() < deadline,
                "{} of {n} threads reached sleep",
                s.sleepers.len()
            );
            let (guard, _) = self
                .woke
                .wait_timeout(s, Duration::from_millis(20))
                .unwrap_or_else(|p| p.into_inner());
            s = guard;
        }
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.lock().now
    }

    fn wall(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.lock().wall)
    }

    fn sleep(&self, d: Duration) {
        let mut s = self.lock();
        let wake = s.now + d;
        s.sleepers.push(wake);
        self.woke.notify_all();
        while s.now < wake {
            s = self.woke.wait(s).unwrap_or_else(|p| p.into_inner());
        }
        if let Some(i) = s.sleepers.iter().position(|w| *w == wake) {
            s.sleepers.swap_remove(i);
        }
        self.woke.notify_all();
    }
}

pub fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_orch-runtime"))
}

/// The agent-runtime binary, built once from the sibling crate into this
/// suite's own target directory: Cargo builds a dependency's library alone,
/// and no stable artifact dependency names its binary, so the suite asks for
/// it by the same command. A row's isolated child takes the build its parent
/// made before starting it: under the cleared environment no toolchain is
/// found, and rustup would fetch one.
pub fn agent_runtime() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let own = binary();
        let profile_dir = own.parent().expect("the binary's directory");
        if std::env::var_os(ISOLATED_ROW).is_some() {
            return profile_dir.join("agent-runtime");
        }
        let target = profile_dir.parent().expect("the target directory");
        let mut args = vec![
            "build",
            "-q",
            "-p",
            "agent-runtime",
            "--bin",
            "agent-runtime",
        ];
        if profile_dir.file_name().is_some_and(|n| n == "release") {
            args.push("--release");
        }
        let out = Command::new(env!("CARGO"))
            .args(&args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("CARGO_TARGET_DIR", target)
            // A test program started by hand has no toolchain named, and
            // rustup's `rustc` would then take, and can update, the default.
            .envs(option_env!("RUSTUP_TOOLCHAIN").map(|name| ("RUSTUP_TOOLCHAIN", name)))
            .output()
            .expect("cargo");
        assert!(
            out.status.success(),
            "building agent-runtime: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bin = profile_dir.join("agent-runtime");
        assert!(bin.is_file(), "{}", bin.display());
        bin
    })
}

/// The mailbox's real `lane-mail` as an installed checkout lays it out, so
/// it finds its siblings where an install puts them: its library beside
/// it, orch's entry two folders up (this build's binary), whose `host` verb
/// carries a hosted lane's mailbox read to the lane's provider, and
/// agent-runtime's entry (the built binary), whose controller status a send
/// to the overseer asks. Linked once per build under its own temporary
/// directory; a link already there is this build's.
pub fn lane_mail() -> &'static Path {
    static CLI: OnceLock<PathBuf> = OnceLock::new();
    CLI.get_or_init(|| {
        let mailbox = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../mailbox/scripts")
            .canonicalize()
            .expect("the mailbox package's scripts");
        let packages = Path::new(env!("CARGO_TARGET_TMPDIR")).join("packages");
        for (at, target) in [
            ("mailbox/scripts/lane-mail", mailbox.join("lane-mail")),
            ("mailbox/scripts/lib", mailbox.join("lib")),
            ("orch/scripts/orch-runtime", binary()),
            (
                "agent-runtime/scripts/agent-runtime",
                agent_runtime().to_path_buf(),
            ),
        ] {
            let at = packages.join(at);
            std::fs::create_dir_all(at.parent().expect("a link's folder")).unwrap();
            match std::os::unix::fs::symlink(&target, &at) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("link {}: {e}", at.display()),
            }
        }
        packages.join("mailbox/scripts/lane-mail")
    })
}

/// The texts of the owner notices the real mailbox holds in the overseer
/// mailbox of the checkout `root`, in the order they landed.
pub fn owner_notices(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("tmp/lane-mail/overseer/to-overseer.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|envelope| envelope["kind"] == "notice" && envelope["to"] == "owner")
        .map(|envelope| {
            envelope["text"]
                .as_str()
                .unwrap_or_default()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// The binary as every suite starts it: its environment
/// selected by [`isolation_env`], never inherited, no private environment
/// file, and the temporary root as its working directory, so no caller's
/// settings, team, repositories, tokens or mailbox and no checkout above a
/// test directory reach a row whatever starts it. A duty's program then
/// defaults to a path under the test directory that does not exist and
/// fails loudly; a row that wants a duty to work names its program, and a
/// row that wants another directory sets it after.
pub fn isolated() -> Command {
    // A directory strictly below the ceiling: git exempts a working
    // directory that is the ceiling itself and would walk up from it.
    let cwd = std::env::temp_dir().join("isolated-cwd");
    std::fs::create_dir_all(&cwd).expect("the isolated working directory");
    plant_worker_token(&cwd);
    let mut command = program(binary());
    command
        .arg("--no-private-env")
        .current_dir(cwd)
        .env("XDG_RUNTIME_DIR", isolated_runtime());
    command
}

/// The repository a fixture checkout's origin names ([`launch_request`]).
pub const FIXTURE_REPO: &str = "o/r";

/// The repository a row names as the origin of both the fleet's checkout
/// and a lane's, a clone of it.
pub const FLEET_REPO: &str = "o/fleet";

/// The runtime folder every run of the binary names, under the temporary
/// root, so no launch reads the operator's: an enrolled host's, holding
/// Fleet's token for [`FIXTURE_REPO`] and [`FLEET_REPO`]. A row that
/// changes a token names a runtime folder of its own.
pub fn isolated_runtime() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join("isolated-runtime");
        for repo in [FIXTURE_REPO, FLEET_REPO] {
            plant_fleet_token(&dir, repo);
        }
        dir
    })
    .clone()
}

/// Fleet's one-repository token for `repo` under the runtime folder
/// `runtime`, where an enrolled host's renewer writes it
/// (`fleet-worker/<owner>/<name>/token`), its text `fleet-<repo>` with the
/// slash a hyphen; written whole ([`publish`]), as rows share the folder.
pub fn plant_fleet_token(runtime: &Path, repo: &str) -> PathBuf {
    let dir = runtime.join("fleet-worker").join(repo);
    std::fs::create_dir_all(&dir).expect("the token's folder");
    publish(
        &dir,
        "token",
        &format!("fleet-{}\n", repo.replace('/', "-")),
    )
}

/// `dir` made a git checkout of its own: a configured archive root is judged
/// against the project's worktree list, which git gives only in a checkout.
pub fn git_checkout(dir: &Path) {
    let out = program("git")
        .args(["init", "-q"])
        .arg(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git init: {}", stderr(&out));
}

/// Run git in `repo` with the fixture's identity and isolated environment.
pub fn git(repo: &Path, args: &[&str]) {
    let out = program("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
}

pub fn registered_worktree(controller: &Path, checkout: &Path, origin: Option<&str>) {
    git(controller, &["init", "-q", "-b", "main", "--template="]);
    git(controller, &["config", "gc.auto", "0"]);
    git(controller, &["config", "maintenance.auto", "false"]);
    if let Some(url) = origin {
        git(controller, &["remote", "add", "origin", url]);
    }
    git(controller, &["commit", "-q", "--allow-empty", "-m", "seed"]);
    git(
        controller,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            checkout.to_str().unwrap(),
        ],
    );
    github_skill_under(controller);
    github_skill_under(checkout);
}

/// The files a guarded restack leaves between the rewrite and publication,
/// with the original head bound by the item's admission.
pub fn plant_restack(worktree: &Path, item: &str, branch: &str) -> (String, PathBuf) {
    let git = |args: &[&str]| {
        let output = program("git")
            .arg("-C")
            .arg(worktree)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let head = git(&["rev-parse", "HEAD"]);
    let map = PathBuf::from(git(&["rev-parse", "--absolute-git-dir"])).join("kendex-rebase-map");
    let old = "a".repeat(40);
    std::fs::write(&map, format!("rebase-hop:\nrebase-map: {old} {head}\n")).unwrap();
    let path = orch_runtime::state::item_path(&worktree.join("tmp"), item);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        serde_json::json!({"issue_id": item, "worktree": worktree, "branch": branch,
            "restack_landing": {"original": old, "at": 1, "round": null}})
        .to_string(),
    )
    .unwrap();
    (head, map)
}

/// `program` behind a wrapper that runs it with the scratch home, no global
/// or system git configuration, no `XDG_CONFIG_HOME` (git's attributes file
/// and cargo's git configuration default under it, so the home's own
/// `.config` stands in) and none of the repository-local variables git
/// names (`git rev-parse --local-env-vars`), for a program a row hands
/// the runtime in-process: the one runner starts it with this test
/// process's own environment, so a `git` it runs would read the operator's
/// configuration, or, run inside a git hook, the hook's repository through
/// its `GIT_DIR`. The rest of the environment passes through, so a row's
/// own wrapper that exports a fixture's variables still reaches it. The
/// wrapper names the program's path, which differs per checkout, so it is
/// published once per text under this build's own temporary directory,
/// which goes with the build, never under the shared temporary root.
pub fn isolated_program(program: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let home = std::env::temp_dir().join("isolated-home");
    std::fs::create_dir_all(&home).expect("the scratch home");
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let text = format!(
        "#!/bin/sh\nexport HOME={} GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null\nunset XDG_CONFIG_HOME $(git rev-parse --local-env-vars)\nexec {} \"$@\"\n",
        quote(&home.display().to_string()),
        quote(&program.display().to_string())
    );
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("isolated-programs");
    std::fs::create_dir_all(&dir).expect("the isolated programs directory");
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    publish(&dir, &format!("{:016x}-{name}", hasher.finish()), &text)
}

/// The github package's shipped `script` (`github.sh`, `pr-watch.sh`) behind
/// a wrapper at `at`, which starts it in `at`'s folder under a cleared
/// environment: that folder first on `PATH`, where the row links its `gh`
/// fixture, git's ceiling at the temporary root and no git configuration, so
/// no checkout above the row is the project whose settings it loads, and a
/// scratch home. The caller's `GH_REPO` and `GITHUB_TOKEN` pass through as
/// the runtime sets them, and its `GH_TOKEN` too; where it sets none, a
/// fixture token stands for the operator's sign-in the script would inherit.
pub fn real_github_script(at: &Path, script: &str) -> PathBuf {
    let dir = at.parent().expect("the wrapper's folder");
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../github/scripts")
        .join(script)
        .canonicalize()
        .expect("the github package's script");
    let root = std::env::temp_dir();
    let home = root.join("isolated-home");
    std::fs::create_dir_all(&home).expect("the scratch home");
    write_executable(
        at,
        format!(
            "#!/bin/sh\ncd '{dir}' || exit 1\nexec env -i PATH='{path}' LANG=C.UTF-8 TMPDIR='{root}' HOME='{home}' GIT_CEILING_DIRECTORIES='{ceiling}' GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GH_TOKEN=\"${{GH_TOKEN-fixture-token}}\" ${{GH_REPO+\"GH_REPO=$GH_REPO\"}} ${{GITHUB_TOKEN+\"GITHUB_TOKEN=$GITHUB_TOKEN\"}} '{shipped}' \"$@\"\n",
            dir = dir.display(),
            path = tool_path(&[dir]),
            root = root.display(),
            home = home.display(),
            ceiling = ceilings(&root).to_string_lossy(),
            shipped = shipped.display(),
        ),
    );
    at.to_path_buf()
}

/// Pull request `number` as GitHub answers the github package's reducer:
/// open, no draft, `head` (forty hex digits) its head and last commit with
/// no check run, `review` its `reviewDecision`, its auto-merge armed or not,
/// out of the queue, `unresolved` open review threads; a row sets any other
/// field after.
pub fn reducer_pull(
    number: u64,
    head: &str,
    review: &str,
    armed: bool,
    unresolved: usize,
) -> Value {
    json!({"number": number, "state": "OPEN", "isDraft": false, "headRefOid": head,
        "headRefName": format!("pr-{number}"), "baseRefName": "main", "createdAt": "2026-08-15T09:00:00Z",
        "author": {"login": "dev", "__typename": "User"},
        "autoMergeRequest": if armed { json!({"mergeMethod": "SQUASH"}) } else { Value::Null },
        "isInMergeQueue": false, "mergeQueueEntry": null, "reviewDecision": review,
        "commits": {"totalCount": 1, "nodes": [{"commit": {"oid": head,
            "committedDate": "2026-08-15T09:00:00Z",
            "checkSuites": {"pageInfo": {"hasNextPage": false}, "nodes": []}}}]},
        "timelineItems": {"nodes": []},
        "reviewThreads": {"pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": vec![json!({"isResolved": false}); unresolved]}})
}

/// The repository fields shared by the reducer's named and listed reads.
/// A null Git object is GitHub's reply for an absent settings file.
pub fn reducer_repository(repo: &str, root_settings: Value) -> Value {
    json!({
        "mergeQueue": null,
        "url": format!("https://github.com/{repo}"),
        "defaultBranchRef": {"name": "main"},
        "object(expression:\"HEAD:kendex.settings.toml\")": root_settings,
        "object(expression:\"HEAD:.kendex/settings.toml\")": null,
    })
}

/// The repository's open pull requests as the `gh` fixture answers the
/// reducer's paged read (`graphql pulls owner=O name=N`), one page.
pub fn reducer_listing(repo: &str, pulls: Vec<Value>, root_settings: Value) -> Value {
    let mut repository = reducer_repository(repo, root_settings);
    repository["pullRequests"] = json!({
        "pageInfo": {"hasNextPage": false, "endCursor": null},
        "nodes": pulls,
    });
    json!({"body": {"data": {"repository": repository}}})
}

/// The mark an isolated row's child runs under, naming the row.
const ISOLATED_ROW: &str = "ORCH_TEST_ISOLATED_ROW";

/// Whether the calling row runs here: a row that runs the runtime's code
/// in its own process calls this first with its whole name and returns
/// when it answers false. The runtime's git reads keep their caller's
/// configuration, and a test binary's environment is the operator's, so
/// the row runs again in a child of this binary under [`isolation_env`],
/// which answers true there; the parent asserts that the child ran the
/// row, alone, and passed.
pub fn isolated_row(name: &str) -> bool {
    if std::env::var_os(ISOLATED_ROW).is_some() {
        return true;
    }
    agent_runtime();
    let out = program(std::env::current_exe().expect("the test binary"))
        .args([name, "--exact", "--test-threads=1"])
        .env(ISOLATED_ROW, name)
        .output()
        .expect("the row's isolated child");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{name} in its isolated child:\n{stdout}{}",
        stderr(&out)
    );
    false
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("tests/rust/fixtures")
}

/// The stub harness `name` as the executable the runtime launches.
pub fn stub(name: &str) -> PathBuf {
    fixtures().join(name).join("claude")
}

/// The Bash executable selected for private servers, resolved once from
/// this process's PATH, with `/bin/bash` as the fallback.
pub fn pane_shell() -> &'static str {
    static SHELL: OnceLock<String> = OnceLock::new();
    SHELL.get_or_init(|| {
        std::env::var_os("PATH")
            .and_then(|path| {
                std::env::split_paths(&path)
                    .map(|dir| dir.join("bash"))
                    .find(|p| p.is_file())
            })
            .map(|p| {
                std::path::absolute(p)
                    .expect("the absolute Bash path")
                    .display()
                    .to_string()
            })
            .unwrap_or_else(|| "/bin/bash".to_owned())
    })
}

/// A private tmux server on its own socket with one detached session, ended
/// on drop so a panicking test still reaps it, and by its guard when this
/// test process ends with no drop (a signal, `timeout`, an interrupted run).
/// It reads only a configuration supplied by the fixture. Its first pane and
/// panes opened with the server default run interactive Bash without startup
/// files.
pub struct Server {
    pub socket: PathBuf,
    pub session: String,
    pub pid: u32,
    /// tmux's `start_time`, epoch seconds: with the pid and socket, the
    /// server identity a recorded phase names.
    pub start: u64,
    /// The server process's start as the runtime's identity reader records
    /// it, which a recorded phase carries beside the tmux start.
    pub process_start: String,
    /// The child that ends the server once this process is gone: tmux
    /// detaches its server from the process that started it, so a test
    /// process ended by a signal, which runs no drop, would leave the server
    /// and every pane process standing. The guard blocks reading a pipe
    /// whose one writer is this process, in a process group of its own and
    /// ignoring the hangup, so no signal a terminal or `timeout` sends this
    /// process's group reaches it, and ends the server at the pipe's end of
    /// file, which the kernel gives however this process ends. `None` for a
    /// server a row stands in with no process of tmux's.
    pub guard: Option<Child>,
}

/// The guard's script: `$1` is the server's socket.
const SERVER_GUARD: &str = "trap '' HUP INT TERM; read -r _; exec tmux -S \"$1\" kill-server";

impl Server {
    pub fn start(dir: &Path, session: &str) -> Server {
        Server::start_with_config(dir, session, Path::new("/dev/null"))
    }

    /// A server reading `config` as its configuration file: the one way a
    /// row plants a hook on the server before any window opens.
    pub fn start_with_config(dir: &Path, session: &str, config: &Path) -> Server {
        Self::start_server(dir.join("tmux.sock"), session, config)
    }

    /// A server at a fixture's chosen socket path, such as a display socket.
    pub fn start_on_socket(socket: PathBuf, session: &str) -> Server {
        Self::start_server(socket, session, Path::new("/dev/null"))
    }

    fn start_server(socket: PathBuf, session: &str, config: &Path) -> Server {
        let dir = socket.parent().expect("the fixture socket's directory");
        // Rows plant their tmux answers first on `PATH`, and the runtime asks
        // a known server through that server's own program only where it is
        // named `tmux`: this server runs a copy named otherwise, so every
        // call reaches it through `PATH`. Copied by a child, so no write descriptor of this process
        // is inherited by a sibling test's child when the copy is run. A
        // second server in one directory runs the copy already there: `cp`
        // keeps the source's mode, and a tmux installed without its owner's
        // write bit leaves a copy `cp` cannot open again.
        let copy = dir.join("server-bin/multiplexer");
        if !copy.exists() {
            std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
            let copied = Command::new("cp")
                .arg(which_tmux())
                .arg(&copy)
                .output()
                .expect("cp");
            assert!(
                copied.status.success(),
                "the server's program: {}",
                stderr(&copied)
            );
        }
        // The server's environment is every pane's: selected, never the
        // test process's own.
        let mut command = Command::new(&copy);
        isolation_env(&mut command);
        let shell = pane_shell();
        // Pass the command explicitly to the first pane, which opens before
        // the defaults are set. Exec keeps the pane PID on interactive Bash,
        // and argv[0] keeps tmux's foreground name stable for paths with spaces.
        let default_command = format!("exec -a bash {} --noprofile --norc -i", shell_quote(shell));
        command.env("SHELL", shell);
        let out = command
            .arg("-S")
            .arg(&socket)
            .args([
                "-f",
                &config.display().to_string(),
                "new-session",
                "-d",
                "-s",
                session,
                "-x",
                "200",
                "-y",
                "50",
                "-c",
                &dir.display().to_string(),
            ])
            .args([
                &default_command,
                ";",
                "set-option",
                "-g",
                "default-shell",
                shell,
                ";",
                "set-option",
                "-g",
                "default-command",
                &default_command,
            ])
            .output()
            .expect("tmux");
        assert!(
            out.status.success(),
            "start the tmux fixture: {}",
            stderr(&out)
        );
        let id = tmux(&socket, &["display-message", "-p", "#{pid} #{start_time}"]);
        let text = String::from_utf8_lossy(&id.stdout);
        let mut parts = text.split_whitespace();
        let pid = parts.next().unwrap().parse().expect("server pid");
        let start = parts.next().unwrap().parse().expect("server start");
        let guard = program("sh")
            .args(["-c", SERVER_GUARD, "server-guard"])
            .arg(&socket)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server's guard");
        Server {
            socket,
            session: session.to_owned(),
            pid,
            start,
            process_start: start_of(pid),
            guard: Some(guard),
        }
    }

    /// The session's creator closing the window the session was born with,
    /// its first, once a window the runtime opened stands after it, a second
    /// session holding the server as a person's server holds others: the
    /// fleet session then holds only the windows the runtime opened.
    pub fn close_birth_window(&self) {
        let panes = self.session_panes();
        assert!(
            panes.len() > 1,
            "a window stands after the first: {panes:?}"
        );
        let held = tmux(&self.socket, &["new-session", "-d", "-s", "bystander"]);
        assert!(held.status.success(), "new-session: {}", stderr(&held));
        let closed = tmux(&self.socket, &["kill-window", "-t", &panes[0]]);
        assert!(closed.status.success(), "kill-window: {}", stderr(&closed));
    }

    /// The panes of the fleet session alone, in window order; none where the
    /// session is gone.
    pub fn session_panes(&self) -> Vec<String> {
        let out = tmux(
            &self.socket,
            &[
                "list-panes",
                "-s",
                "-t",
                &format!("={}", self.session),
                "-F",
                "#{pane_id}",
            ],
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Whether the pane stands on the server kept dead after its process
    /// exited.
    pub fn pane_dead(&self, pane: &str) -> bool {
        let out = tmux(
            &self.socket,
            &["display-message", "-p", "-t", pane, "#{pane_dead}"],
        );
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "1"
    }

    pub fn panes(&self) -> Vec<String> {
        let out = tmux(&self.socket, &["list-panes", "-a", "-F", "#{pane_id}"]);
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Open a window running `command` in `cwd`, as a window something other
    /// than the runtime opened. Returns the pane id.
    pub fn open_window(&self, name: &str, cwd: &Path, command: &str) -> String {
        self.new_window(name, cwd, Some(command))
    }

    /// Open a window with the server's default shell command. Returns the pane id.
    pub fn open_shell_window(&self, name: &str, cwd: &Path) -> String {
        self.new_window(name, cwd, None)
    }

    fn new_window(&self, name: &str, cwd: &Path, command: Option<&str>) -> String {
        let target = format!("={}:", self.session);
        let cwd = cwd.display().to_string();
        let mut args = vec![
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &target,
            "-n",
            name,
            "-c",
            &cwd,
        ];
        args.extend(command);
        let out = tmux(&self.socket, &args);
        assert!(out.status.success(), "new-window: {}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// Open a window whose shell execs a stub, as a launch's pane stands
    /// once the pane's shell has exec'd the harness, with `home` as the
    /// stub's account home. Returns the pane id.
    pub fn open_stub(&self, name: &str, stub_name: &str, cwd: &Path, home: &Path) -> String {
        self.open_window(
            name,
            cwd,
            &format!(
                "exec env CLAUDE_CONFIG_DIR={} {}",
                home.display(),
                stub(stub_name).display()
            ),
        )
    }

    /// Open a window holding a process that is no harness and never runs a
    /// launch line, as the runtime's own pane stands before its line runs.
    /// Returns the pane id.
    pub fn open_idle(&self, name: &str, cwd: &Path) -> String {
        self.open_window(name, cwd, "exec sleep 600")
    }

    /// Open a window whose process exits once the window keeps its pane
    /// (`remain-on-exit`), as a harness's pane stands after it ended on a
    /// server that keeps such panes: the pane dead, its window standing.
    /// Returns the pane id once tmux reads it dead, bounded.
    pub fn open_kept_dead(&self, name: &str, cwd: &Path) -> String {
        let pane = self.open_window(name, cwd, "read line; exit 3");
        let kept = tmux(
            &self.socket,
            &["set-option", "-w", "-t", &pane, "remain-on-exit", "on"],
        );
        assert!(kept.status.success(), "remain-on-exit: {}", stderr(&kept));
        let enter = tmux(&self.socket, &["send-keys", "-t", &pane, "Enter"]);
        assert!(enter.status.success(), "send-keys: {}", stderr(&enter));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let dead = tmux(
                &self.socket,
                &["display-message", "-p", "-t", &pane, "#{pane_dead}"],
            );
            if String::from_utf8_lossy(&dead.stdout).trim() == "1" {
                return pane;
            }
            assert!(Instant::now() < deadline, "the pane never died");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Split a second pane into `pane`'s window, holding a process that is
    /// no harness, as an `after-new-window` hook that splits the fresh
    /// window would leave it. Returns the new pane's id.
    pub fn split(&self, pane: &str) -> String {
        let out = tmux(
            &self.socket,
            &[
                "split-window",
                "-d",
                "-t",
                pane,
                "-P",
                "-F",
                "#{pane_id}",
                "exec sleep 600",
            ],
        );
        assert!(out.status.success(), "split-window: {}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// The names of the server's windows, in index order.
    pub fn window_names(&self) -> Vec<String> {
        let out = tmux(
            &self.socket,
            &["list-windows", "-a", "-F", "#{window_name}"],
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Wait until the pane's shell has exec'd the harness: its process is
    /// named for it. For a stub that draws nothing, where no composer can be
    /// waited for.
    pub fn await_harness(&self, pane: &str) {
        let pid = self.pane_pid(pane);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim() == "claude" {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the harness never replaced the shell"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Type `text` and Enter into `pane`, as a person or a harness's tool
    /// would.
    pub fn send_line(&self, pane: &str, text: &str) {
        let typed = tmux(&self.socket, &["send-keys", "-t", pane, "-l", text]);
        assert!(typed.status.success(), "send-keys: {}", stderr(&typed));
        let enter = tmux(&self.socket, &["send-keys", "-t", pane, "Enter"]);
        assert!(
            enter.status.success(),
            "send-keys Enter: {}",
            stderr(&enter)
        );
    }

    pub fn pane_pid(&self, pane: &str) -> u32 {
        let out = tmux(
            &self.socket,
            &["display-message", "-p", "-t", pane, "#{pane_pid}"],
        );
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .expect("pane pid")
    }

    /// The harness a launched lane's pane runs: the one child of the wrapper
    /// that confines it, which the pane's process is or runs, bounded while
    /// the wrapper starts it.
    pub fn harness_pid(&self, pane: &str) -> u32 {
        let mut wrapper = self.pane_pid(pane);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let children =
                std::fs::read_to_string(format!("/proc/{wrapper}/task/{wrapper}/children"))
                    .unwrap_or_default();
            let children: Vec<u32> = children
                .split_whitespace()
                .filter_map(|p| p.parse().ok())
                .collect();
            if let [child] = children.as_slice() {
                let name = std::fs::read_to_string(format!("/proc/{child}/comm"));
                if name.is_ok_and(|name| name.trim() != "bwrap") {
                    return *child;
                }
                wrapper = *child;
                continue;
            }
            assert!(
                Instant::now() < deadline,
                "pane {pane}'s process {wrapper} runs no one harness: {children:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until a pane's capture shows the Claude composer marker, bounded.
    pub fn await_composer(&self, pane: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let cap = tmux(&self.socket, &["capture-pane", "-p", "-t", pane]);
            if String::from_utf8_lossy(&cap.stdout).contains('\u{276f}') {
                return;
            }
            assert!(Instant::now() < deadline, "the composer was never drawn");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // The server's own socket first. Where a row's directory dropped
        // before the server, the socket is gone and `kill-server` reaches
        // nothing, whatever a row's drop order: then
        // the pid the server started as is signalled, by pid alone and only
        // while its command line still names this socket, so a reused pid
        // is never touched.
        let _ = tmux(&self.socket, &["kill-server"]);
        let cmdline = std::fs::read(format!("/proc/{}/cmdline", self.pid)).unwrap_or_default();
        let socket = self.socket.as_os_str().as_encoded_bytes();
        if cmdline.windows(socket.len()).any(|w| w == socket) {
            let _ = Command::new("kill")
                .args(["-TERM", &self.pid.to_string()])
                .output();
        }
        // The pipe's end lets the guard go; it is reaped here, so a row
        // leaves no process of its own behind.
        if let Some(mut guard) = self.guard.take() {
            drop(guard.stdin.take());
            let _ = guard.wait();
        }
    }
}

/// A tmux client on the private server at `socket`, under [`isolation_env`]:
/// a window a client outside every session opens takes that client's
/// `PATH`, so a client with the test process's own would hand every such
/// pane the operator's tools.
pub fn tmux(socket: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("tmux");
    isolation_env(&mut command);
    command
        .arg("-S")
        .arg(socket)
        .args(args)
        .output()
        .expect("tmux")
}

/// A child the test holds and reaps, so a stop test can plant its live pid.
pub struct Owned(pub Child);

impl Owned {
    pub fn sleep() -> Owned {
        Owned(Command::new("sleep").arg("600").spawn().expect("sleep"))
    }
    pub fn pid(&self) -> u32 {
        self.0.id()
    }
    pub fn start(&self) -> String {
        start_of(self.pid())
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An unfinished validation run under `worktree` as the validation runner
/// leaves it while its command runs: its `start` record and the command's
/// identity, the command a process group the test leads and holds. Returns
/// the command and the run's directory.
pub fn validation_run(worktree: &Path) -> (Owned, PathBuf) {
    let command = Owned(
        Command::new("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .expect("sleep"),
    );
    let dir = worktree.join("tmp/dev-validate-planted");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("start"), "start=1\n").unwrap();
    std::fs::write(
        dir.join("command"),
        json!({"pid": command.pid(), "start": command.start()}).to_string(),
    )
    .unwrap();
    (command, dir)
}

/// Whether the run's own record reads stopped: the stop mark its stop
/// writes before it signals.
pub fn run_stopped(run_dir: &Path) -> bool {
    std::fs::read_to_string(run_dir.join("stop")).is_ok_and(|text| text == "stop-requested\n")
}

/// The start string the runtime records for a live pid, read the way its
/// `process` module reads it so a planted record matches.
pub fn start_of(pid: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
    let after = stat.rsplit_once(')').unwrap().1;
    let field = after.split_whitespace().nth(19).unwrap();
    format!("ticks:{field}")
}

/// Whether a pid names a live, non-zombie process. A process the test owns
/// that a stop ended is a zombie until the test reaps it, and its `/proc`
/// entry still stands, so the stat state decides.
pub fn live(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            let state = stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .and_then(|f| f.chars().next());
            !matches!(state, Some('Z') | Some('X') | None)
        }
        Err(_) => false,
    }
}

/// A pid no process holds here, with a start no process carries: a recorded
/// identity that is confirmed gone.
pub const GONE_PID: u64 = 2_000_000_000;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// The word a slowed run (a row under a tracer) sets to give every launch a
/// row waits on that many whole seconds to confirm in place of the row's own.
const CONFIRM_SECS: &str = "ORCH_TEST_CONFIRM_SECS";

/// A launch's confirm window: the row's own `secs`, or the whole seconds
/// [`CONFIRM_SECS`] names where it is set.
pub fn confirm_secs(secs: u64) -> u64 {
    match std::env::var(CONFIRM_SECS) {
        Ok(word) => word
            .parse()
            .unwrap_or_else(|_| panic!("{CONFIRM_SECS}={word}: not whole seconds")),
        Err(_) => secs,
    }
}

/// The binary run with the fleet server in `$TMUX`, the session named and a
/// stub selected as `claude`. `verify` bounds the launch wait, the job's
/// claim and the successor's readiness; `None` leaves the binary's own
/// default, the production bound. `tools` names a directory put ahead of
/// the inherited `PATH`, so a wrapper there (a tmux shim) intercepts the
/// tool, and `env` is environment every run carries over the runner's own.
pub struct Runner {
    pub dir: TempDir,
    pub server_socket: PathBuf,
    pub session: String,
    pub stub: PathBuf,
    pub verify: Option<u64>,
    pub tools: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl Runner {
    pub fn new(server: &Server, stub_name: &str) -> Runner {
        Runner {
            dir: tempfile::tempdir().unwrap(),
            server_socket: server.socket.clone(),
            session: server.session.clone(),
            stub: stub(stub_name),
            verify: Some(5),
            tools: None,
            env: Vec::new(),
        }
    }

    /// The environment a run of the binary carries, as `NAME=VALUE` words
    /// for a line typed into a pane: the fleet server, the session, the
    /// stub and the bound, the same the runner sets on its own runs.
    pub fn env_words(&self) -> Vec<String> {
        let mut words = vec![
            format!("AGENT_RUNTIME_TMUX_SESSION={}", self.session),
            format!(
                "AGENT_RUNTIME_HARNESS_BINARIES=claude={}",
                self.stub.display()
            ),
            "ORCH_STATE_DIR=".to_owned(),
        ];
        if let Some(verify) = self.verify {
            let verify = confirm_secs(verify);
            words.push(format!("AGENT_RUNTIME_TMUX_VERIFY_SECS={verify}"));
        }
        for (name, value) in &self.env {
            words.push(format!("{name}={value}"));
        }
        words
    }

    /// Apply a transfer request and return the job's start the reply
    /// carries (`transfer-started`), refusing a reply that recorded the
    /// effect in this process instead.
    pub fn transfer_started(&self, request: &Value) -> Value {
        self.transfer_started_env(request, &[])
    }

    pub fn transfer_started_env(&self, request: &Value, extra: &[(&str, &str)]) -> Value {
        let out = self.op_fleet_env(request, extra);
        let answer = reply(&out);
        assert!(
            answer["ok"].as_bool().unwrap_or(false),
            "refused: {}",
            stderr(&out)
        );
        let effect = answer["result"]["effect"].clone();
        assert_eq!(effect["started"], "transfer-started", "{effect}");
        effect
    }

    /// Poll the fleet until the intent whose id begins `prefix` has ended,
    /// or stands `unconfirmed` with its owner gone (the job recorded what it
    /// could and exited), and the notice its outcome owes is marked or its
    /// owner is gone, bounded; the intent as recorded. The mark is the owner's
    /// last write to the record after its outcome, so a row that acts on the
    /// record once this returns meets no write of the job's.
    pub fn wait_intent_settled(&self, prefix: &str, bound: Duration) -> Value {
        let deadline = Instant::now() + bound;
        let recorded = || {
            self.fleet()["intents"]
                .as_array()
                .and_then(|intents| {
                    intents
                        .iter()
                        .find(|i| i["id"].as_str().is_some_and(|id| id.starts_with(prefix)))
                })
                .cloned()
        };
        loop {
            if let Some(mut intent) = recorded() {
                let owner_gone = intent["owner"]["pid"]
                    .as_u64()
                    .is_none_or(|pid| !live(pid as u32));
                // The owner can write its last and exit after the first read.
                if owner_gone {
                    intent = recorded().expect("the intent stands once recorded");
                }
                let ended = intent["completed_at"].is_string();
                let marked = intent["notice"]["owner"] != "owed" || owner_gone;
                if (ended || (intent["outcome"] == "unconfirmed" && owner_gone)) && marked {
                    return intent;
                }
                assert!(
                    Instant::now() < deadline,
                    "the intent never settled: {intent}"
                );
            } else {
                assert!(Instant::now() < deadline, "no intent begins {prefix}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn state_dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.run_env(args, &[])
    }

    /// The binary with `extra` environment over the runner's own.
    pub fn run_env(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        self.run_in(self.state_dir(), args, extra)
    }

    /// The binary run from `checkout`, whose settings roots it reads, with
    /// `extra` environment over the runner's own.
    pub fn run_in(&self, checkout: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        plant_worker_token(checkout);
        let mut command = isolated();
        command
            .args(["--state-dir", &self.state_dir().display().to_string()])
            .args(args)
            .current_dir(checkout);
        self.apply_env(&mut command);
        for (name, value) in extra {
            command.env(name, value);
        }
        command.output().expect("orch-runtime")
    }

    /// The runner's environment on `command`: the fleet server and session,
    /// the stub harness, the real mailbox program (a row plants an ask
    /// through it into the lane's own mailbox), the built
    /// agent-runtime, the bound, the tools and the runner's
    /// own entries; the same for a child that is not the binary itself,
    /// such as the detached line the wall route starts.
    pub fn apply_env(&self, command: &mut Command) {
        command
            .env("TMUX", format!("{},0,0", self.server_socket.display()))
            .env("AGENT_RUNTIME_TMUX_SESSION", &self.session)
            .env(
                "AGENT_RUNTIME_HARNESS_BINARIES",
                format!("claude={}", self.stub.display()),
            )
            .env("LANE_MAIL_CLI", lane_mail())
            .env("ORCH_AGENT_RUNTIME", agent_runtime())
            .env(
                "AGENT_RUNTIME_ACCOUNT_STATE_DIR",
                self.state_dir().join("tmp/oversee-watch"),
            )
            .env("XDG_RUNTIME_DIR", isolated_runtime());
        if let Some(verify) = self.verify {
            command.env(
                "AGENT_RUNTIME_TMUX_VERIFY_SECS",
                confirm_secs(verify).to_string(),
            );
        }
        if let Some(tools) = &self.tools {
            command.env("PATH", tool_path(&[tools.as_path()]));
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
    }

    /// Spawn a fleet `op` as a background child with `extra` environment and
    /// `path_prefix` ahead of `tools` and the inherited `PATH`, so a wrapper
    /// there (the tmux-hold shim) intercepts the tool. The child blocks where
    /// the shim blocks; the test drives it and reaps it.
    pub fn spawn_op_fleet(
        &self,
        request: &Value,
        extra: &[(&str, &str)],
        path_prefix: &Path,
    ) -> Child {
        self.spawn_op_fleet_in(self.state_dir(), request, extra, path_prefix)
    }

    /// [`Runner::spawn_op_fleet`] run from `checkout`, whose settings roots
    /// the child reads.
    pub fn spawn_op_fleet_in(
        &self,
        checkout: &Path,
        request: &Value,
        extra: &[(&str, &str)],
        path_prefix: &Path,
    ) -> Child {
        let path = self.state_dir().join("request.json");
        std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
        let combined = match &self.tools {
            Some(tools) => tool_path(&[path_prefix, tools.as_path()]),
            None => tool_path(&[path_prefix]),
        };
        plant_worker_token(checkout);
        let mut command = isolated();
        command
            .args(["--state-dir", &self.state_dir().display().to_string()])
            .args(["op", "--fleet", "--request", &path.display().to_string()])
            .env("TMUX", format!("{},0,0", self.server_socket.display()))
            .env("AGENT_RUNTIME_TMUX_SESSION", &self.session)
            .env(
                "AGENT_RUNTIME_HARNESS_BINARIES",
                format!("claude={}", self.stub.display()),
            )
            .env("LANE_MAIL_CLI", lane_mail())
            .env("PATH", combined)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .current_dir(checkout);
        if let Some(verify) = self.verify {
            command.env(
                "AGENT_RUNTIME_TMUX_VERIFY_SECS",
                confirm_secs(verify).to_string(),
            );
        }
        for (name, value) in extra {
            command.env(name, value);
        }
        command.spawn().expect("spawn orch-runtime op")
    }

    /// Write `request` to a file and apply it to the fleet state.
    pub fn op_fleet(&self, request: &Value) -> Output {
        self.op_fleet_env(request, &[])
    }

    pub fn op_fleet_env(&self, request: &Value, extra: &[(&str, &str)]) -> Output {
        self.op_fleet_in(self.state_dir(), request, extra)
    }

    /// A fleet `op` run from `checkout`, the repository the overseer runs
    /// in, whose linked worktrees its lanes hold.
    pub fn op_fleet_in(&self, checkout: &Path, request: &Value, extra: &[(&str, &str)]) -> Output {
        let path = self.state_dir().join("request.json");
        std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
        self.run_in(
            checkout,
            &["op", "--fleet", "--request", &path.display().to_string()],
            extra,
        )
    }

    /// The fleet state initialized, in a state directory that is also a
    /// checkout: a launch into it writes the launch record under its git
    /// directory, as every lane's root holds one.
    pub fn init_fleet(&self) {
        let out = program("git")
            .args(["-C", &self.state_dir().display().to_string(), "init", "-q"])
            .output()
            .expect("git");
        assert!(out.status.success(), "git init: {}", stderr(&out));
        // The checkout installs the github package, whose resolver names its
        // repository; git excludes the link, so its tree reads as made.
        github_skill_under(self.state_dir());
        std::fs::write(
            self.state_dir().join(".git/info/exclude"),
            "/.agents/skills/github\n",
        )
        .unwrap();
        let out = self.run(&["state", "init", "--fleet"]);
        assert!(out.status.success(), "init: {}", stderr(&out));
        // The account `pending` names is the state directory: signed in.
        plant_credential(self.state_dir());
    }

    pub fn fleet(&self) -> Value {
        let text =
            std::fs::read_to_string(self.state_dir().join("workflow-state-oversee.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// The fleet state, and, where its record names a generation, the
    /// predecessor's handoff snapshot at the default handoff under the state
    /// directory, written by the real `handoff` verb: the neutral world a
    /// live succession is admitted in. A row that judges the snapshot
    /// writes its own.
    pub fn write_fleet(&self, value: &Value) {
        std::fs::write(
            self.state_dir().join("workflow-state-oversee.json"),
            serde_json::to_string_pretty(value).unwrap(),
        )
        .unwrap();
        if value["controller"]["generation"].is_u64() {
            self.snapshot(&self.state_dir().join("tmp/handoffs/OVERSEER-HANDOFF.md"));
        }
    }

    /// The overseer's snapshot at `handoff` for the record as it stands,
    /// through the real `handoff` verb, as the workflow writes it before a
    /// live succession.
    pub fn snapshot(&self, handoff: &Path) {
        let body = self.state_dir().join("snapshot-body.md");
        std::fs::write(&body, "## State\nSession: live\n").unwrap();
        let out = self.run(&[
            "handoff",
            "--fleet",
            "--body",
            &body.display().to_string(),
            "--handoff",
            &handoff.display().to_string(),
        ]);
        assert_eq!(reply(&out)["ok"], true, "handoff: {}", stderr(&out));
    }

    /// The one reconcile report of a fleet with one open intent.
    pub fn reconcile_one(&self) -> Value {
        let out = self.run(&["reconcile", "--fleet"]);
        let answer = reply(&out);
        assert!(answer["ok"].as_bool().unwrap_or(false), "{}", stderr(&out));
        let reconciled = answer["result"]["reconciled"].as_array().unwrap();
        assert_eq!(reconciled.len(), 1, "one open intent: {reconciled:?}");
        reconciled[0]["report"].clone()
    }

    /// The user turns every Claude-shaped session file under the account
    /// home `home` for `cwd` records, as lines.
    pub fn stub_turns(&self, home: &Path, cwd: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(project_dir(home, cwd)) else {
            return Vec::new();
        };
        let mut turns = Vec::new();
        for entry in entries.flatten() {
            turns.extend(file_turns(&entry.path()));
        }
        turns
    }
}

/// Claude Code's project directory for `cwd` under `home`.
pub fn project_dir(home: &Path, cwd: &Path) -> PathBuf {
    let owned = agent_runtime::session::claude_owned_project(home, cwd);
    if owned.is_dir() {
        owned
    } else {
        home.join("projects")
            .join(agent_runtime::session::claude_slug(cwd))
    }
}

/// The user turns one Claude-shaped session file records, as lines; none
/// for a file not written.
pub fn file_turns(file: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    text.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["type"] == "user")
        .map(|row| row["message"]["content"].as_str().unwrap().to_owned())
        .collect()
}

/// A Claude-shaped row of a neighbouring lead session for `cwd`: `kind` is
/// `user` for a typed turn, `assistant` for a reply.
pub fn neighbour_row(kind: &str, cwd: &Path) -> String {
    let content = match kind {
        "user" => json!("a neighbour's turn"),
        _ => json!([{"type": "text", "text": "a neighbour's reply"}]),
    };
    json!({
        "parentUuid": null,
        "isSidechain": false,
        "type": kind,
        "message": {"role": kind, "content": content},
        "sessionId": "neighbour",
        "cwd": cwd.display().to_string(),
    })
    .to_string()
}

/// A neighbouring lead session in the same home and cwd as the runner's,
/// written to throughout a test by a child the test owns, so it is the
/// newest file whenever the runtime looks.
pub struct Neighbour {
    pub file: PathBuf,
    pub _writer: Owned,
}

impl Neighbour {
    /// Write `turns` user rows now, then append a `kind` row every 100 ms.
    pub fn writing(home: &Path, cwd: &Path, turns: usize, kind: &str) -> Neighbour {
        let dir = project_dir(home, cwd);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("neighbour.jsonl");
        let rows: String = (0..turns)
            .map(|_| format!("{}\n", neighbour_row("user", cwd)))
            .collect();
        std::fs::write(&file, rows).unwrap();
        let row = neighbour_row(kind, cwd);
        let script = "while :; do printf '%s\\n' \"$1\" >> \"$2\"; sleep 0.1; done";
        let child = Command::new(pane_shell())
            .args(["-c", script, "neighbour", &row, &file.display().to_string()])
            .spawn()
            .expect("neighbour writer");
        Neighbour {
            file,
            _writer: Owned(child),
        }
    }

    pub fn user_turns(&self) -> usize {
        file_turns(&self.file).len()
    }

    pub fn rows(&self) -> usize {
        std::fs::read_to_string(&self.file)
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }
}

pub fn reply(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "no reply: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            stderr(out)
        )
    })
}

/// The committed outcome transition an `op` that ran an effect returns.
pub fn effect_report(out: &Output) -> Value {
    let answer = reply(out);
    assert!(
        answer["ok"].as_bool().unwrap_or(false),
        "refused: {}",
        stderr(out)
    );
    answer["result"]["effect"]["report"].clone()
}

/// A launch of `item` on an account, naming the model and effort a launch
/// on an account must, and the class and reason every launch states.
pub fn launch_request(item: &str, mail_root: &Path) -> Value {
    let seat = mail_root.join("tmp/fixture-claude-seat");
    if mail_root.is_dir() {
        plant_credential(&seat);
        plant_fixture_origin(mail_root);
    }
    json!({
        "op": "launch-lane",
        "item": item,
        "harness": "claude",
        "mail_root": mail_root.display().to_string(),
        "account": seat.display().to_string(),
        "model": "claude-fable-5-1",
        "effort": "high",
        "class": CLASS,
        "class_reason": CLASS_REASON,
    })
}

/// The checkout at `dir` named [`FIXTURE_REPO`] by its origin where it
/// names none, so a launch into it reads that repository's token; a world
/// whose checkout names its own origin keeps it.
pub fn plant_fixture_origin(dir: &Path) {
    let git = |args: &[&str]| {
        program("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git")
    };
    if git(&["rev-parse", "--git-dir"]).status.success()
        && !git(&["remote", "get-url", "origin"]).status.success()
    {
        let origin = format!("https://github.com/{FIXTURE_REPO}.git");
        let out = git(&["remote", "add", "origin", &origin]);
        assert!(out.status.success(), "the fixture origin: {}", stderr(&out));
    }
}

/// The lane checkout `lane`'s private file linked to the overseer
/// checkout `overseer`'s and excluded in the common git directory, as the
/// worktree package links and excludes a file `WORKTREE_SYMLINKS` names, so
/// a confined Linear lane launched there reads the workers' token and its
/// tree stays clean.
pub fn link_private_file(overseer: &Path, lane: &Path) {
    std::os::unix::fs::symlink(overseer.join(".env.local"), lane.join(".env.local"))
        .expect("the lane's private file link");
    let out = program("git")
        .arg("-C")
        .arg(lane)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "the common git directory: {}",
        stderr(&out)
    );
    let info = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("info");
    std::fs::create_dir_all(&info).expect("git's info folder");
    let exclude = info.join("exclude");
    let held = std::fs::read_to_string(&exclude).unwrap_or_default();
    if !held.lines().any(|line| line == "/.env.local") {
        std::fs::write(&exclude, format!("{held}/.env.local\n")).expect("git's exclude");
    }
}

/// The workers' Linear token in the private file the binary reads when run
/// from `dir`, a checkout's top or the isolated working directory, under
/// the ceiling that stops git at the temporary root: `dir`'s `.env.local`,
/// or the file it links to. A file that names a token keeps it; one that
/// names none gains the line, as Fleet publishes it, so a confined launch
/// of a Linear item hands its lane a token rather than refusing
/// `linear-worker-credential-missing`. Written whole by rename, owner-only,
/// as rows share the isolated working directory. The file must lie under
/// a scratch root rows make their worlds in: the temporary root, or
/// cargo's for a confined row, whose wrapper replaces `/tmp`.
pub fn plant_worker_token(dir: &Path) {
    plant_worker_token_within(
        &[
            std::env::temp_dir().as_path(),
            Path::new(env!("CARGO_TARGET_TMPDIR")),
        ],
        dir,
    );
}

/// [`plant_worker_token`] held to `roots`: a file outside them, such as an
/// operator's private file a checkout above the temporary root links to,
/// is refused and left as it stands.
pub fn plant_worker_token_within(roots: &[&Path], dir: &Path) {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    const LINE: &str = "LINEAR_WORKER_APP_TOKEN=worker-token-fixture\n";
    let roots: Vec<PathBuf> = roots
        .iter()
        .map(|root| std::fs::canonicalize(root).expect("a scratch root"))
        .collect();
    let link = std::fs::canonicalize(dir)
        .expect("the checkout")
        .join(".env.local");
    let file = match std::fs::canonicalize(&link) {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => link,
        Err(e) => panic!("the private file {}: {e}", link.display()),
    };
    assert!(
        roots.iter().any(|root| file.starts_with(root)),
        "the private file {} is outside the scratch roots {roots:?}",
        file.display(),
    );
    let held = match std::fs::read_to_string(&file) {
        Ok(held) => held,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("the private file {}: {e}", file.display()),
    };
    if held
        .lines()
        .any(|line| line.starts_with("LINEAR_WORKER_APP_TOKEN="))
    {
        return;
    }
    let mut text = held;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(LINE);
    let tmp = file.with_file_name(format!(
        ".env.local.{}.{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut staged| staged.write_all(text.as_bytes()))
        .expect("the private file's next text");
    std::fs::rename(&tmp, &file).expect("the private file in place");
}

/// The class and reason a test's launch states.
pub const CLASS: &str = "standard";
pub const CLASS_REASON: &str = "general implementation work";

/// The overseer record a succession reads: a predecessor whose harness
/// process is `pid`, on the test's server. `harness_pid` is the string a
/// shell writer's jq `--arg` writes.
pub fn overseer_record(pid: u32, start: &str, server: &Server, cwd: &Path) -> Value {
    json!({
        "runtime": "tmux",
        "generation": 3,
        "server": server.pid.to_string(),
        "server_start": 1,
        "server_socket": server.socket.display().to_string(),
        "pane": "%99",
        "window": "@99",
        "harness_pid": pid.to_string(),
        "harness_start": start,
        "harness": "claude",
        "account": cwd.display().to_string(),
        "home": cwd.display().to_string(),
        "model": "opus",
        "cwd": cwd.display().to_string(),
        "launch_line": "cd /r && claude",
    })
}

/// A Claude account's sign-in in `dir`: the credential file the harness
/// signs in with on Linux, holding an access token with no stated expiry.
pub fn plant_credential(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"planted","subscriptionType":"max"}}"#,
    )
    .unwrap();
}

/// A Codex account's sign-in in `dir`: the `auth.json` the harness signs
/// in with, holding an access token.
pub fn plant_codex_credential(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("auth.json"),
        r#"{"tokens":{"access_token":"planted"}}"#,
    )
    .unwrap();
}

pub fn pending(cwd: &Path) -> Value {
    json!({
        "launch_line": "cd /r && claude --model opus",
        "harness": "claude",
        "account": cwd.display().to_string(),
        "home": cwd.display().to_string(),
        "model": "opus",
        "cwd": cwd.display().to_string(),
    })
}

/// The request json a succession of `overseer_record` builds; the expected
/// set matches that record.
pub fn transfer_request(server: &Server, cwd: &Path) -> Value {
    json!({
        "op": "request-transfer",
        "expected": {
            "server": server.pid.to_string(),
            "server_start": 1,
            "pane": "%99",
            "generation": 3,
            "launch_line": "cd /r && claude",
            "cwd": cwd.display().to_string(),
            "pending": pending(cwd),
        },
        "successor": pending(cwd),
    })
}

/// Write the overseer record with `predecessor` as its harness process and
/// the successor pending.
pub fn plant_transfer(runner: &Runner, server: &Server, pid: u32, start: &str) {
    let mut fleet = runner.fleet();
    fleet["controller"] = overseer_record(pid, start, server, runner.state_dir());
    fleet["controller"]["pending"] = pending(runner.state_dir());
    runner.write_fleet(&fleet);
}

/// A recorded phase naming `pane` on the test's server, its session floor
/// `since_ms`, holding `brief` for a succession.
pub fn phase(
    word: &str,
    server: &Server,
    pane: &str,
    since_ms: u64,
    brief: Option<&Path>,
) -> Value {
    let mut phase = json!({
        "phase": word,
        "pane": pane,
        "server": server.pid,
        "server_start": server.start,
        "server_process_start": server.process_start,
        "socket": server.socket.display().to_string(),
        "since_ms": since_ms,
    });
    if let Some(brief) = brief {
        phase["brief"] = json!(brief.display().to_string());
    }
    phase
}

/// The `opening` phase a launch or succession records before its window
/// opens: the recorded server and floor, and the pane once the effect's own
/// `new-window` printed one.
pub fn opening_phase(server: &Server, since_ms: u64, pane: Option<&str>) -> Value {
    let mut phase = json!({
        "phase": "opening",
        "server": server.pid,
        "server_start": server.start,
        "server_process_start": server.process_start,
        "socket": server.socket.display().to_string(),
        "since_ms": since_ms,
    });
    if let Some(pane) = pane {
        phase["pane"] = json!(pane);
    }
    phase
}

/// Where the pane of `intent_id` registers itself under the runner's state
/// directory.
pub fn receipt_path(runner: &Runner, intent_id: &str) -> PathBuf {
    runner
        .state_dir()
        .join("intents")
        .join(format!("{intent_id}.pane"))
}

/// Write the receipt a pane's launch line writes before it execs the
/// harness: `pane` and `pid` as the pane's shell would have written them.
pub fn plant_receipt(runner: &Runner, intent_id: &str, pane: &str, pid: u32) {
    plant_receipt_text(
        runner,
        intent_id,
        &json!({
            "intent": intent_id,
            "pane": pane,
            "pid": pid,
            "written_at": "2026-10-26T10:00:00Z",
        })
        .to_string(),
    );
}

pub fn plant_receipt_text(runner: &Runner, intent_id: &str, text: &str) {
    let path = receipt_path(runner, intent_id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
}

/// The receipt the runtime's own launch wrote for `intent_id`, parsed.
pub fn read_receipt(runner: &Runner, intent_id: &str) -> Value {
    let text = std::fs::read_to_string(receipt_path(runner, intent_id))
        .unwrap_or_else(|e| panic!("no receipt for {intent_id}: {e}"));
    serde_json::from_str(&text).expect("a JSON receipt")
}

/// The real tmux on this host's `PATH`, which the tmux-hold shim execs.
pub fn which_tmux() -> String {
    let out = Command::new("sh")
        .args(["-c", "command -v tmux"])
        .output()
        .expect("which tmux");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Create a FIFO at `path` through `mkfifo`, the one blocking channel the
/// tmux-hold shim waits on.
pub fn mkfifo(path: &Path) {
    let out = Command::new("mkfifo").arg(path).output().expect("mkfifo");
    assert!(out.status.success(), "mkfifo: {}", stderr(&out));
}

/// Release the hold fixture waiting on `fifo` with one line, within `bound`:
/// the write blocks until the fixture opens its end, so it runs on its own
/// thread and the row waits on it with a deadline. A hold the effect never
/// reaches, a job that failed before its held verb, fails the row here with
/// `evidence` rather than blocking it for the suite's whole timeout. Each
/// hold fixture gives up its read after `HOLD_BOUND_SECS`, 120 by default,
/// four times the longest `bound` a row passes here, so a row that dies
/// before its release leaves no held child behind it.
pub fn release_hold(fifo: &Path, bound: Duration, evidence: impl Fn() -> String) {
    let path = fifo.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let written = std::fs::write(&path, b"go\n");
        let _ = tx.send(written);
    });
    match rx.recv_timeout(bound) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => panic!("the hold at {} could not be released: {e}", fifo.display()),
        Err(_) => panic!(
            "nothing reached the hold at {} within {:?}\n{}",
            fifo.display(),
            bound,
            evidence()
        ),
    }
}

/// The backstop on [`await_hold`]: an op still short of its hold this long
/// is hung, never slow. Capped at a quarter of one CPU, the effects rows'
/// launches reached their holds in 0.6 s to 13.5 s, past the 10 s a loaded
/// CI runner already overran, so this bound is about nine times the slowest.
/// It stays far inside the orch-rest leg's suite bound, 1800 s
/// (`RUN_ALL_SUITE_SECS` in skill-tests.yml), so a hang fails by its row's
/// name and not by a suite stop.
const HOLD_REACH_BOUND: Duration = Duration::from_secs(120);

/// Wait for the held op `child` to reach the tmux-hold shim's hold of
/// `verb`, which creates `mark` just before it blocks. The wait ends on the
/// op's own progress: the mark, or the op's exit, which fails the row with
/// its status and stderr. A loaded runner takes as long as it takes; only
/// an op still running at [`HOLD_REACH_BOUND`] is killed and fails the row
/// as hung. A failure names the caller's line.
#[track_caller]
pub fn await_hold(child: &mut Child, mark: &Path, verb: &str) {
    let bound = Instant::now() + HOLD_REACH_BOUND;
    loop {
        if mark.exists() {
            return;
        }
        if let Some(status) = child.try_wait().expect("the held op's status") {
            panic!(
                "the op exited with {status} before its held {verb}: {}",
                child_stderr(child)
            );
        }
        if Instant::now() >= bound {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the op still ran at {HOLD_REACH_BOUND:?} short of its held {verb}: {}",
                child_stderr(child)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the ended `child`, spawned by [`Runner::spawn_op_fleet`], wrote to
/// its piped stderr, or why it is unread.
fn child_stderr(child: &mut Child) -> String {
    let mut pipe = child
        .stderr
        .take()
        .expect("spawn_op_fleet pipes the op's stderr");
    let mut bytes = Vec::new();
    match std::io::Read::read_to_end(&mut pipe, &mut bytes) {
        Ok(_) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => format!("stderr unread: {e}"),
    }
}

/// Poll the fleet until the intent whose id begins `prefix` records `phase`,
/// bounded, so a test can tell a held op reached that step.
pub fn wait_for_phase(runner: &Runner, prefix: &str, phase: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(intents) = runner.fleet()["intents"].as_array()
            && intents.iter().any(|i| {
                i["id"].as_str().is_some_and(|id| id.starts_with(prefix))
                    && i["phase"]["phase"] == phase
            })
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the intent never reached {phase}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn lane(item: &str, status: &str, runner: &Runner, launch: Value) -> Value {
    json!({
        "item": item,
        "harness": "claude",
        "status": status,
        "session_since": "2026-01-29T15:20:00Z",
        "mail_root": runner.state_dir().display().to_string(),
        "account": runner.state_dir().display().to_string(),
        "launch": launch,
    })
}

pub fn lane_intent(op: &str, item: &str, outcome: &str, phase: Option<Value>) -> Value {
    let mut intent = json!({
        "id": format!("{op}:{item}:1-1"),
        "op": op,
        "target": item,
        "created_at": "2026-01-29T15:20:00Z",
        "outcome": outcome,
        "lane_since": "2026-01-29T15:20:00Z",
    });
    if let Some(phase) = phase {
        intent["phase"] = phase;
    }
    intent
}

pub fn transfer_marker(phase: Option<&Value>) -> Value {
    let mut marker = json!({"kind": "tmux-transfer", "role": "runner", "progress": {"stop": {"state": "unsent"}}});
    if let Some(socket) = phase.and_then(|phase| phase.get("socket")) {
        marker["progress"]["socket"] = socket.clone();
    }
    marker
}

pub fn transfer_intent(phase: Option<Value>, original_pending: Option<Value>) -> Value {
    let mut standing = vec![transfer_marker(phase.as_ref())];
    if let Some(phase) = &phase {
        if phase["phase"] == "opening" && (phase["asked"] == true || phase["pane"].is_string()) {
            standing.push(json!({"kind": "receipt", "role": "runner"}));
            if !phase["pane"].is_string() {
                standing.push(json!({
                    "kind": "window", "role": "runner", "server": phase["server"],
                    "server_start": phase["server_start"],
                }));
            }
        }
        if let Some(pane) = phase["pane"].as_str() {
            standing.push(json!({
                "kind": "pane", "role": "runner", "server": phase["server"],
                "server_start": phase["server_start"], "pane": pane,
            }));
        }
        if let Some(identity) = phase.get("identity") {
            standing.push(json!({
                "kind": "process", "role": "runner", "pid": identity["pid"], "start": identity["start"],
            }));
        }
        if phase["phase"] == "identity-read" {
            let identity = json!({
                "kind": "process", "role": "runner", "pid": phase["pid"], "start": phase["start"],
            });
            if !standing.contains(&identity) {
                standing.push(identity);
            }
        }
    }
    let mut intent = json!({
        "id": "request-transfer:overseer:3:1-1",
        "op": "request-transfer",
        "target": "overseer:3",
        "created_at": "2026-01-29T15:20:00Z",
        "outcome": "not-started",
        "obligations": {"standing": standing},
    });
    if let Some(phase) = phase {
        intent["phase"] = phase;
    }
    if let Some(original) = original_pending {
        intent["original_pending"] = original;
    }
    intent
}

/// The obligation of `kind` an `unconfirmed` outcome left standing, as the
/// observation's `remaining` carries it: the first of
/// that kind, or `Null` where none stands.
pub fn remaining<'a>(observation: &'a Value, kind: &str) -> &'a Value {
    observation["remaining"]
        .as_array()
        .and_then(|standing| standing.iter().find(|o| o["kind"] == kind))
        .unwrap_or(&Value::Null)
}

/// `n` seconds, the unit every row's clock step is in.
pub fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A duty body that counts its runs and records the fake epoch second of
/// each, emitting `event` (with a tick-specific id where it takes one) and
/// the changes `changes` gives.
pub struct Counting {
    pub runs: Arc<AtomicUsize>,
    pub at: Arc<std::sync::Mutex<Vec<u64>>>,
}

impl Counting {
    pub fn new() -> Counting {
        Counting {
            runs: Arc::new(AtomicUsize::new(0)),
            at: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    pub fn body(
        &self,
        mut produce: impl FnMut(&watch::Tick) -> watch::Produced + Send + 'static,
    ) -> watch::Body<'static> {
        self.body_result(move |tick| Ok(produce(tick)))
    }

    /// A body whose runs may refuse: the count and the stamps are taken
    /// before the result is known.
    pub fn body_result(
        &self,
        mut produce: impl FnMut(&watch::Tick) -> Result<watch::Produced, Error> + Send + 'static,
    ) -> watch::Body<'static> {
        let runs = self.runs.clone();
        let at = self.at.clone();
        Box::new(move |tick: &watch::Tick| {
            runs.fetch_add(1, Ordering::SeqCst);
            at.lock().unwrap().push(tick.wall);
            produce(tick)
        })
    }

    pub fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }

    pub fn at(&self) -> Vec<u64> {
        self.at.lock().unwrap().clone()
    }
}

/// Run `runner` to its end on a thread while `drive` works the clock; the
/// run's result. A `drive` that fails still stops the runner, so a failed
/// assertion is reported rather than hanging the row on the scope's join.
/// The stop wakes only threads asleep on the clock, so a drive returns with
/// every runner thread asleep (a strict `pass` or `await_sleepers` leaves
/// them so).
pub fn run_driven(
    runner: watch::Runner<'_>,
    clock: &FakeClock,
    paths: &watch::Paths,
    identity: &Identity,
    drive: impl FnOnce(),
) -> Result<watch::Ended, Error> {
    std::thread::scope(|s| {
        let handle = s.spawn(move || runner.run());
        let drove = std::panic::catch_unwind(std::panic::AssertUnwindSafe(drive));
        if let Err(panic) = &drove {
            // Said before the join, which a body the drive was to release
            // can hold.
            let text = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                format!("drive failed before the runner stopped: {text}\n").as_bytes(),
            );
        }
        let _ = watch::claim::request_stop(paths, identity);
        // One release wakes the threads asleep now; a thread still in a body
        // sleeps again past the clock, so the release repeats, in real time,
        // until the runner has ended or the bound passes.
        let bound = Instant::now() + secs(10);
        loop {
            clock.release(secs(1));
            if handle.is_finished() || Instant::now() >= bound {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Err(panic) = drove {
            std::panic::resume_unwind(panic);
        }
        handle.join().expect("the runner thread")
    })
}

// --- the accounts a listing lists ----------------------------------------------------------

/// Installs orch where the runtime finds its scripts, under the checkout
/// `project`'s `.agents/skills`, with the skills its scripts reach by
/// path beside it (orch's required skills and `harness-ci`'s classifier),
/// one link per skill as a package install places them; the checkout's git
/// excludes each link, so its tree reads as the row made it.
pub fn install_orch_scripts(project: &Path) {
    let skills = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let install = project.join(".agents/skills");
    std::fs::create_dir_all(&install).unwrap();
    let mut exclude = String::new();
    for name in [
        "orch",
        "communication",
        "mailbox",
        "github",
        "worktree",
        "dev",
        "decider",
        "reviewer",
        "change-scope",
        "agent-runtime",
        "harness-ci",
    ] {
        std::os::unix::fs::symlink(skills.join(name), install.join(name)).unwrap();
        exclude.push_str(&format!("/.agents/skills/{name}\n"));
    }
    if project.join(".git").is_dir() {
        let path = project.join(".git/info/exclude");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&exclude);
        std::fs::write(&path, text).unwrap();
    }
}

/// The github package linked under `root`'s install layout,
/// `.agents/skills/github`, where the runtime finds its repository resolver
/// and its credential ladder; a root that already links it keeps its link.
pub fn github_skill_under(root: &Path) {
    let skills = root.join(".agents/skills");
    std::fs::create_dir_all(&skills).unwrap();
    let link = skills.join("github");
    if std::fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../github"),
            link,
        )
        .unwrap();
    }
}

/// The host a row names as `name`, as the dispatch reaches it: the planted
/// provider (`fixtures/lane-host/lane-host`) linked as `dir/<name>`, which
/// answers from and logs to the files beside it under that name, its path
/// the host. `local`, `claude-cloud` and a path stand as given.
pub fn named_host(dir: &Path, name: &str) -> String {
    if matches!(name, "" | "local" | "claude-cloud") || name.starts_with('/') {
        return name.to_owned();
    }
    let link = dir.join(name);
    if std::fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(fixtures().join("lane-host/lane-host"), &link).unwrap();
    }
    link.display().to_string()
}

/// Every slot of both provider-call pools under `home` taken by this test
/// process, which outlives the binary a row starts, so each call that
/// binary makes on a host is refused `host-busy`, except a launch's
/// `create`, `wait` and `start`, which wait out their own bound instead
/// (`schemas/lane-host.md` § Call bound); the settings [`host_slot_bound`]
/// gives.
pub fn hold_host_slots(home: &Path) -> Vec<(String, String)> {
    let own = match agent_runtime::process::identity(std::process::id()) {
        agent_runtime::reading::Reading::Live(own) => own,
        other => panic!("this process's identity: {other:?}"),
    };
    for pool in ["long", "short"] {
        let dir = home.join(".cache/orch/host-slots").join(pool);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("slot.{}.held", own.pid)), &own.start).unwrap();
    }
    host_slot_bound(home)
}

/// The settings that put the provider-call slots under `home` and bound
/// both pools to one call with no wait, which a launch's `create`, `wait`
/// and `start` ignore for their own bound (`schemas/lane-host.md` § Call
/// bound). `home` is the row's own: the isolated home is every row's.
pub fn host_slot_bound(home: &Path) -> Vec<(String, String)> {
    [
        ("HOME", home.display().to_string()),
        ("ORCH_LANE_HOST_MAX_CALLS", "1".to_owned()),
        ("ORCH_LANE_HOST_BUSY_WAIT_SECS", "0".to_owned()),
        ("ORCH_LANE_HOST_SHORT_MAX_CALLS", "1".to_owned()),
        ("ORCH_LANE_HOST_SHORT_BUSY_WAIT_SECS", "0".to_owned()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// The accounts a listing lists ([`plant_listing`]), and under `host` the
/// provider's rows as its `accounts` answer in `root/lane-host.json`, the
/// host fixture linked into `root` and its capability line an SSH host's
/// where none is planted. The environment the listing reads the world under:
/// the planted listing's, the state directory and the provider.
pub fn plant_accounts(
    root: &Path,
    state: &Path,
    host: Option<&str>,
    rows: &[Value],
    now: u64,
) -> Vec<(String, String)> {
    std::fs::create_dir_all(root).unwrap();
    let Planted {
        mut env,
        provider_lines,
    } = plant_listing(root, state, rows, now);
    env.push((
        "OVERSEE_WATCH_STATE_DIR".to_owned(),
        state.display().to_string(),
    ));
    if let Some(host) = host {
        env.push(("ORCH_LANE_HOST".to_owned(), named_host(root, host)));
        let path = root.join("lane-host.json");
        let mut map: Value = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!({}));
        map[format!("{host} accounts")] = json!({"stdout": provider_lines.join("")});
        if map[format!("{host} capabilities")].is_null() {
            map[format!("{host} capabilities")] = json!({"stdout": "kind=ssh\tlaunch=ssh\tchannel=mailbox\tfiles=verb\tstatus=verb\tstop=verb\trelaunch=resume\tpark=none\taccounts=verb\tpool=plan\tland=lane\tpane=local\n"});
        }
        std::fs::write(&path, map.to_string()).unwrap();
    }
    env
}

/// A judge's reply as the hook suites' fixtures store it
/// (`hooks/tests/fixtures/pick-replies.json`): the world's home `home`
/// spelled `/home/me`.
pub fn spelled_home(reply: &Value, home: &Path) -> Value {
    let spelled = reply
        .to_string()
        .replace(&home.display().to_string(), "/home/me");
    serde_json::from_str(&spelled).unwrap()
}

/// A judge's reply as a planted one is compared with it: in
/// [`spelled_home`]'s spelling, each reset instant, reading instant,
/// reading age and selection score, figures the world's clock sets, by
/// presence.
pub fn planted_form(reply: &Value, home: &Path) -> Value {
    fn timed(reply: &Value) -> Value {
        match reply {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| {
                        let at = k == "resets"
                            || k.ends_with("resets_at")
                            || k == "measured_at"
                            || k == "usage_age_s"
                            || k == "selection_score";
                        let v = if at && !v.is_null() {
                            json!("present")
                        } else {
                            timed(v)
                        };
                        (k.clone(), v)
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(timed).collect()),
            other => other.clone(),
        }
    }
    timed(&spelled_home(reply, home))
}

/// The reply `hooks/tests/fixtures/pick-replies.json` plants under `shape`.
pub fn planted_pick(shape: &str) -> Value {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../hooks/tests/fixtures/pick-replies.json");
    let planted: Value = serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
    planted[shape]["reply"].clone()
}

/// A native program named `name` under `dir` that sleeps its first
/// argument's whole seconds, so a pane holds a process the kernel and its
/// own argv name as a harness; built by the shell suites' fixture,
/// `tests/lib/named-process.sh`, in a child shell (support's reason). A
/// renamed or linked coreutils `sleep` cannot stand in: where coreutils is
/// one multicall executable that dispatches by its name, as uutils' is, the
/// copy refuses to run.
pub fn named_sleep(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/lib/named-process.sh");
    let out = std::process::Command::new("bash")
        .args(["-c", ". \"$1\" && fixture_named_process \"$2\"", "_"])
        .arg(&fixture)
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    path
}

/// A folder outside `/tmp`, and its canonical path, for a row whose world a
/// confined lane must see: the lane's wrapper mounts a private `/tmp` and
/// binds back only its grants, and with `TMPDIR` unset, as on a default
/// Linux host, [`tempfile::tempdir`] answers under `/tmp`. A seat, a planted
/// program or a state directory bound only as the tree is stays in sight
/// here, as an operator's under their home does.
pub fn outside_tmp() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert!(!root.starts_with("/tmp"), "{}", root.display());
    (dir, root)
}

/// The identity of the pane's process once its shell has exec'd `name`.
pub fn await_named(server: &Server, pane: &str, name: &str) -> Identity {
    let pid = server.pane_pid(pane);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.trim() == name {
            return Identity {
                pid,
                start: start_of(pid),
            };
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the pane never exec'd {name}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The hang backstop on [`release_stub`]: a released `stub-late` harness
/// polls for its release every 0.1 s and draws at once, so one still short
/// of its composer this long is hung, never slow. It stays at half the
/// stub's own 120 s unreleased wait, so a draw inside it is the release's.
const STUB_RELEASE_BOUND: Duration = Duration::from_secs(60);

/// Release the `stub-late` harness in `pane`, run in `checkout`: write its
/// `.stub-composer` and return once the pane draws the composer's
/// `? for shortcuts` line, the stub's own report that it stands at its
/// composer. A pane still short of the line at [`STUB_RELEASE_BOUND`] fails
/// the row with its last capture. A failure names the caller's line.
#[track_caller]
pub fn release_stub(server: &Server, pane: &str, checkout: &Path) {
    std::fs::write(checkout.join(".stub-composer"), "").expect("the stub's release");
    await_drawn_within(server, pane, "? for shortcuts", STUB_RELEASE_BOUND);
}

/// Wait until the pane draws `needle`, bounded.
#[track_caller]
pub fn await_drawn(server: &Server, pane: &str, needle: &str) {
    await_drawn_within(server, pane, needle, Duration::from_secs(5));
}

/// Wait until the pane draws `needle`; a pane still short of it at `bound`
/// fails the row with its last capture.
#[track_caller]
fn await_drawn_within(server: &Server, pane: &str, needle: &str, bound: Duration) {
    let deadline = Instant::now() + bound;
    loop {
        let cap = tmux(&server.socket, &["capture-pane", "-p", "-t", pane]);
        let drawn = String::from_utf8_lossy(&cap.stdout);
        if drawn.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} was never drawn in {pane} within {bound:?}:\n{drawn}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The server start the turn-end world's stand-in answers until a row plants
/// another.
pub const TURN_SERVER_START: u64 = 1_700_000_000;

/// Every form the turn-end world's `tmux` stand-in answers, as the shell
/// `case` reads its arguments joined, and its answer: the server read a turn
/// end makes, and the server's pid. `$answer` is the planted server. Every
/// other call is refused.
pub const TURN_TMUX_TABLE: &[(&str, &str)] = &[
    (
        "'display-message -p #{pid} #{start_time}'",
        "exec cat '$answer'",
    ),
    (
        "'display-message -p #{pid}'",
        "read -r pid _ <'$answer'; printf '%s\\n' \"$pid\"; exit 0",
    ),
];

/// A turn end's planted world for a session with no lane item: a fleet's
/// checkout, the user's home, the fleet record under the checkout's state
/// directory, and a `tmux` stand-in first on `PATH`. The stand-in answers
/// the forms of [`TURN_TMUX_TABLE`] on the world's socket alone, named by
/// `-S` or else by `$TMUX`: the server read with the pid of a process the
/// world holds and the start the row plants;
/// it logs every call and refuses every other, so no row reaches a real
/// server. The fleet record's controller
/// names a harness process the world holds, so its liveness is read off a
/// live process and never asks a server.
pub struct TurnWorld {
    _dir: TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    pub checkout: PathBuf,
    pub socket: PathBuf,
    server: Owned,
    harness: Owned,
}

/// What the harness was handed.
pub struct TurnOut {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub enum HookWaiter<'a> {
    Follow {
        script: &'a Path,
        log: &'a Path,
        cursor: u64,
    },
    Bash(&'a Path),
    #[cfg(target_os = "linux")]
    EmptyArgv(&'a Path),
}

/// Run the hook and its waiter beneath a test-owned harness. If `ready`
/// is set, the harness acknowledges the exec and waits for a line on stdin
/// before running the hook. The same stream then carries its payload.
pub fn hook_in_harness(
    root: &Path,
    harness: &str,
    command: Command,
    waiter: Option<HookWaiter<'_>>,
    ready: Option<&Path>,
) -> Command {
    let shell = root.join(harness);
    if !shell.exists() {
        // Copy in a child so a concurrent fixture's fork cannot inherit
        // a write descriptor for the executable we are about to run.
        let copied = program("cp").arg("/bin/bash").arg(&shell).output().unwrap();
        assert!(copied.status.success(), "{}", stderr(&copied));
    }
    let (mode, path, log, cursor) = match waiter {
        Some(HookWaiter::Follow {
            script,
            log,
            cursor,
        }) => ("follow", script, log, cursor),
        Some(HookWaiter::Bash(script)) => ("bash", script, Path::new(""), 0),
        #[cfg(target_os = "linux")]
        Some(HookWaiter::EmptyArgv(pipe)) => ("empty-argv", pipe, Path::new(""), 0),
        None => ("none", Path::new(""), Path::new(""), 0),
    };
    let mut parent = program(shell);
    parent
        .args([
            "-c",
            r#"
mode=$1; path=$2; log=$3; cursor=$4; ready=$5; shift 5
if [ "$mode" != none ]; then
    set -m
    column=args
    case $mode in
        follow) want="sh $path $log $cursor"; sh "$path" "$log" "$cursor" >/dev/null 2>&1 & ;;
        bash) want="bash $path"; bash "$path" >/dev/null 2>&1 & ;;
        empty-argv)
            mkfifo "$path" || exit 90
            exec 9<> "$path"
            column=comm
            want=cat
            ( exec 9>&-; exec -a '' /bin/cat ) <&9 >/dev/null 2>&1 &
            ;;
    esac
    waiter=$!
    trap 'kill -- -"$waiter" 2>/dev/null; wait "$waiter" 2>/dev/null' EXIT
    tries=400
    while :; do
        actual=$(ps -ww -o "$column=" -p "$waiter")
        [ "$actual" != "$want" ] || break
        [ "$tries" -gt 0 ] || exit 90
        tries=$((tries - 1))
        sleep 0.01
    done
fi
if [ -n "$ready" ]; then
    printf 'ready\n' > "$ready" || exit 90
    IFS= read -r go || exit 90
fi
"$@"
exit $?"#,
            "hook-harness",
        ])
        .arg(mode)
        .arg(path)
        .arg(log)
        .arg(cursor.to_string())
        .arg(ready.unwrap_or(Path::new("")))
        .arg(command.get_program())
        .args(command.get_args());
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            parent.env(name, value);
        } else {
            parent.env_remove(name);
        }
    }
    if let Some(dir) = command.get_current_dir() {
        parent.current_dir(dir);
    }
    parent
}

/// A bounded acknowledgment from a fixture that has reached its wait.
pub fn await_ready(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.is_file() {
        assert!(
            Instant::now() < deadline,
            "unready fixture: {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl TurnOut {
    /// The keyed lines on stderr: each `lane-mail-check: key=value` line,
    /// the explanation under it left out.
    pub fn keyed(&self) -> Vec<&str> {
        self.stderr
            .lines()
            .filter_map(|line| line.strip_prefix("lane-mail-check: "))
            .collect()
    }
}

impl TurnWorld {
    pub fn new() -> TurnWorld {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let checkout = root.join("fleet");
        for made in [
            &home,
            &checkout,
            &root.join("stand-ins"),
            &root.join("state"),
        ] {
            std::fs::create_dir_all(made).unwrap();
        }
        for args in [
            &["init", "-q"][..],
            &["config", "gc.auto", "0"],
            &["config", "maintenance.auto", "false"],
            &["checkout", "-q", "-b", "main"],
            &["commit", "-q", "--allow-empty", "-m", "base"],
        ] {
            let out = program("git")
                .arg("-C")
                .arg(&checkout)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        }
        let named = named_sleep(&root, "server-holder");
        let server = Owned(Command::new(named).arg("600").spawn().expect("tmux holder"));
        let socket = root.join("tmux-socket");
        let world = TurnWorld {
            _dir: dir,
            home,
            checkout,
            socket,
            server,
            harness: Owned::sleep(),
            root,
        };
        let table: String = TURN_TMUX_TABLE
            .iter()
            .map(|(form, answer)| format!("  {form}) {answer} ;;\n"))
            .collect();
        let text = format!(
            "#!/bin/sh\nsocket=${{TMUX%%,*}}\nif [ \"$1\" = -S ]; then socket=$2; shift 2; fi\nprintf '%s\\n' \"$*\" >>'{calls}'\nif [ \"$socket\" != '{socket}' ]; then\n  printf 'no server running on %s\\n' \"$socket\" >&2\n  exit 1\nfi\ncase \"$*\" in\n{table}esac\nprintf 'tmux stand-in: no answer for: %s\\n' \"$*\" >&2\nexit 1\n",
            calls = world.root.join("tmux-calls").display(),
            socket = world.socket.display(),
        )
        .replace("$answer", &world.root.join("tmux-server").display().to_string());
        write_executable(&world.stand_ins().join("tmux"), text);
        world.serve(TURN_SERVER_START);
        world
    }

    /// The directory first on the verb's `PATH`.
    pub fn stand_ins(&self) -> PathBuf {
        self.root.join("stand-ins")
    }

    /// The install directory of `harness` under the root.
    pub fn hooks(&self, harness: &str) -> PathBuf {
        let dir = match harness {
            "claude" => ".claude/hooks",
            "codex" => ".codex/hooks",
            "copilot" => ".github/hooks",
            "pi" => ".pi/kendex/hooks",
            other => panic!("no install directory for {other}"),
        };
        self.root.join("install").join(dir)
    }

    /// The pid of the server the stand-in answers for.
    pub fn server_pid(&self) -> u32 {
        self.server.pid()
    }

    /// The stand-in's server answers `start` from now on.
    pub fn serve(&self, start: u64) {
        std::fs::write(
            self.root.join("tmux-server"),
            format!("{} {start}\n", self.server_pid()),
        )
        .unwrap();
    }

    /// The calls the stand-in took, one line each, the socket left out.
    pub fn tmux_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("tmux-calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The environment of a session on `pane` of the stand-in's server.
    pub fn on_pane(&self, pane: &str) -> Vec<(String, String)> {
        vec![
            (
                "TMUX".to_owned(),
                format!("{},{},0", self.socket.display(), self.server_pid()),
            ),
            ("TMUX_PANE".to_owned(), pane.to_owned()),
        ]
    }

    /// The fleet record under the checkout's default state directory.
    pub fn fleet_path(&self) -> PathBuf {
        self.checkout
            .join("tmp")
            .join(agent_runtime::record::FLEET_FILE_NAME)
    }

    /// A controller member naming `pane` on the stand-in's server at its
    /// planted start, the world's harness process, and the harness, launch
    /// home and native session id given; for a harness the planter measures,
    /// the account [`TurnWorld::overseer_account`] plants, so its marks read a
    /// measured answer.
    pub fn controller(&self, pane: &str, harness: &str, home: &Path, session: &str) -> Value {
        let mut member = self.member(pane, harness, home, session);
        if let Some(account) = self.overseer_account(harness) {
            member["account"] = json!(account.display().to_string());
        }
        member
    }

    /// The account records' root a turn reads: the default under the
    /// `XDG_STATE_HOME` [`TurnWorld::turn`] names.
    pub fn account_state(&self) -> PathBuf {
        self.root.join("state/kendex/agent-runtime/accounts")
    }

    /// The account a bound overseer on `harness` spends, planted measured
    /// under the root: its directory with its credential, and under
    /// [`TurnWorld::account_state`] its usage record, 90 percent headroom,
    /// rated far from the wall. `None` for a harness the planter has no usage
    /// body for (Pi).
    pub fn overseer_account(&self, harness: &str) -> Option<PathBuf> {
        if !matches!(harness, "claude" | "codex" | "copilot") {
            return None;
        }
        let now = now_ms() / 1000;
        let iso = |secs: u64| agent_runtime::clock::iso_utc(now + secs);
        let monthly = harness == "copilot";
        let mut row = json!({
            "alias": format!("{harness}-overseer"),
            "harness": harness,
            "config_dir": format!("/overseer/.{harness}"),
            "measured_through": "local",
            "status": "ok",
            "headroom_pct": 90,
            "binding_bucket": if monthly { "monthly" } else { "weekly" },
            "binding_resets_at": iso(60 * 3600),
            "session_5h_pct": 5,
            "weekly_pct": 10,
            "monthly_pct": if monthly { json!(10) } else { Value::Null },
            "model_buckets": [],
            "resets": {"session": iso(3600), "weekly": iso(60 * 3600), "model": null,
                       "monthly": if monthly { json!(iso(60 * 3600)) } else { Value::Null }},
            "usage_rate_state": "measured",
            "usage_rate_pct_per_min": 0.005,
            "usage_age_s": 0,
        });
        if monthly {
            row["plan"] = json!("individual");
        }
        let root = self.root.join("overseer").join(harness);
        plant_listing(&root, &self.account_state(), &[row], now);
        Some(root.join("home").join(format!(".{harness}")))
    }

    /// Removes the account [`TurnWorld::overseer_account`] planted for
    /// `harness`, its directory and its usage record, so a member naming it
    /// spends an account nothing measures.
    pub fn unmeasure_overseer(&self, harness: &str) {
        let root = self.root.join("overseer").join(harness);
        let dir = root.join("home").join(format!(".{harness}"));
        let dir_text = dir.display().to_string();
        let record = self.account_state().join("usage").join(format!(
            "{harness}-{}-{}.json",
            agent_runtime::record::cksum(dir_text.as_bytes()),
            dir_text.len()
        ));
        if record.exists() {
            std::fs::remove_file(&record).unwrap();
        }
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    fn member(&self, pane: &str, harness: &str, home: &Path, session: &str) -> Value {
        json!({
            "runtime": "tmux",
            "generation": 1,
            "server": self.server_pid().to_string(),
            "server_start": TURN_SERVER_START,
            "server_socket": self.socket.display().to_string(),
            "pane": pane,
            "window": "@1",
            "harness_pid": self.harness.pid().to_string(),
            "harness_start": self.harness.start(),
            "harness": harness,
            "home": home.display().to_string(),
            "session_id": session,
            "cwd": self.checkout.display().to_string(),
        })
    }

    /// The fleet record holding `member` as its controller.
    pub fn plant_fleet(&self, member: Value) {
        let path = self.fleet_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json!({ "controller": member }).to_string()).unwrap();
    }

    pub fn fleet(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.fleet_path()).unwrap()).unwrap()
    }

    /// The verb run from `dir` under `harness`'s install, with `env` added.
    pub fn turn(
        &self,
        dir: &Path,
        harness: &str,
        args: &[&str],
        payload: &str,
        env: &[(String, String)],
    ) -> TurnOut {
        self.turn_with(isolated(), dir, harness, args, payload, env)
    }

    /// Run the turn-end arguments through a test-owned harness process.
    pub fn turn_with(
        &self,
        mut command: Command,
        dir: &Path,
        harness: &str,
        args: &[&str],
        payload: &str,
        env: &[(String, String)],
    ) -> TurnOut {
        command
            .arg("turn-end")
            .arg("--hook-dir")
            .arg(self.hooks(harness))
            .args(args);
        self.run_hook(command, dir, payload, env)
    }

    pub fn run_hook(
        &self,
        mut command: Command,
        dir: &Path,
        payload: &str,
        env: &[(String, String)],
    ) -> TurnOut {
        use std::io::Write;
        command
            .current_dir(dir)
            .env("PWD", dir)
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("PATH", tool_path(&[&self.stand_ins()]))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("orch-runtime");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        TurnOut {
            code: out.status.code().expect("an exit status"),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

/// The runtime cache `cache` holding this suite's own `orch-runtime` and
/// `agent-runtime` under the keys the shipped setup computes for this
/// checkout's sources (agent-runtime's `lib/key.sh`, read once per run): a
/// row that runs the shipped wrapper or setup with `AGENT_RUNTIME_CACHE`
/// naming `cache` runs the binaries under test and builds nothing, the
/// scripts as real as the binaries.
pub fn place_built_runtime(cache: &Path) {
    static KEYS: OnceLock<[String; 2]> = OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        ["orch/runtime", "agent-runtime/runtime"].map(|crate_dir| {
            let out = program("/bin/bash")
                .args([
                    "-c",
                    "refuse() { echo \"$*\" >&2; exit 1; }; . \"$1\"; agent_runtime_key \"$2\"",
                    "_",
                ])
                .arg(skills.join("agent-runtime/scripts/lib/key.sh"))
                .arg(skills.join(crate_dir))
                .output()
                .expect("bash");
            assert!(out.status.success(), "the runtime key: {}", stderr(&out));
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        })
    });
    std::fs::create_dir_all(cache.join("bin")).unwrap();
    for (name, key, built) in [
        ("orch-runtime", &keys[0], binary()),
        ("agent-runtime", &keys[1], agent_runtime().to_path_buf()),
    ] {
        let link = cache.join("bin").join(format!("{name}-{key}"));
        match std::os::unix::fs::symlink(built, &link) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("linking {}: {e}", link.display()),
        }
    }
}

/// The name the shipped ssh provider runs under in a world's scripts
/// directory, which its call log names as the host.
pub const SSH_PROVIDER: &str = "provider";

/// A static ssh lane host on this disk for one item: the shipped
/// `lane-host-ssh` behind a line at `<scripts>/provider` that logs each call
/// as `ORCH_LANE_HOST=<the host's last component> <argv>` to `lane-host.log`
/// beside it and starts the provider under an environment of its own (the
/// inventory and the source below, `tools` first on the path, a scratch home,
/// a runtime cache holding this build's `orch-runtime`, no git
/// configuration), so the runtime's child and a pass in this process reach
/// one host. Only the outside programs are planted in `tools`: an `ssh` that
/// runs each remote command on this disk in the host's home `host-home`, and
/// a `gh` that clones `source`. The source is a repository holding the
/// clone's own scripts (the worktree skill's, orch's, the mailbox's and the
/// github package's, copied) and the two setups, which answer this build's
/// runtimes; the inventory names `item` on `lane.example`, its clone `clone`
/// beside the source. The host's Claude settings consent to the bypass.
pub struct SshHost {
    pub scripts: PathBuf,
    pub tools: PathBuf,
    root: PathBuf,
}

impl SshHost {
    pub fn new(dir: &Path, scripts: &Path, item: &str) -> SshHost {
        let root = dir.canonicalize().unwrap();
        std::fs::create_dir_all(scripts).unwrap();
        let skills = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let tools = root.join("tools");
        let home = root.join("host-home");
        let source = root.join("source");
        let inventory = root.join("inventory.json");
        let cache = root.join("runtime-cache");
        let local_home = root.join("provider-home");
        for folder in [&tools, &home.join(".claude"), &local_home] {
            std::fs::create_dir_all(folder).unwrap();
        }
        place_built_runtime(&cache);
        let temp = std::env::temp_dir();
        write_executable(
            &scripts.join(SSH_PROVIDER),
            format!(
                "#!/bin/sh\nprintf 'ORCH_LANE_HOST=%s %s\\n' \"${{ORCH_LANE_HOST##*/}}\" \"$*\" >> '{log}'\nexec env -i PATH='{path}' LANG=C.UTF-8 TMPDIR='{temp}' HOME='{local_home}' GIT_CEILING_DIRECTORIES='{ceiling}' GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t AGENT_RUNTIME_CACHE='{cache}' LANE_HOST_SSH_INVENTORY='{inventory}' LANE_HOST_SSH_SOURCE='{source}' '{provider}' \"$@\"\n",
                log = scripts.join("lane-host.log").display(),
                path = tool_path(&[tools.as_path()]),
                temp = temp.display(),
                local_home = local_home.display(),
                ceiling = ceilings(&temp).to_string_lossy(),
                cache = cache.display(),
                inventory = inventory.display(),
                source = source.display(),
                provider = skills.join("orch/scripts/lane-host-ssh").display(),
            ),
        );
        std::fs::write(
            home.join(".claude/settings.json"),
            "{\"skipDangerousModePermissionPrompt\": true}\n",
        )
        .unwrap();
        write_executable(
            &tools.join("ssh"),
            format!(
                "#!/bin/bash\n# `ssh -t|-T -o OPTION ... -- TARGET LINE` runs LINE on this disk through bash in the host's home, this directory first on the search path; the window's `-t` is logged to ssh.log, the provider's `-T` to ssh-provider.log. A file `cut` here ends the provider's caller at the next `-T`, which fails as a dropped connection. A file `drop-on` here holding TEXT runs the next `-T` whose line holds TEXT to its end, then drops its output and exits 255, as a connection lost after the host acted.\nset -u\nhere='{tools}'\ndrop=\ncase \"${{1:-}}\" in\n  -t) printf '%s\\n' \"$*\" >> \"$here/ssh.log\" ;;\n  -T) printf '%s\\n' \"$*\" >> \"$here/ssh-provider.log\"\n    if [ -e \"$here/cut\" ]; then rm -f \"$here/cut\"; kill -KILL $(ps -o ppid= -p \"$PPID\"); exit 255; fi\n    if [ -e \"$here/drop-on\" ] && [[ \"$*\" == *\"$(cat \"$here/drop-on\")\"* ]]; then rm -f \"$here/drop-on\"; drop=1; fi ;;\n  *) exit 255 ;;\nesac\nshift\nwhile [ \"${{1:-}}\" = -o ]; do shift 2; done\n[ \"${{1:-}}\" = -- ] || exit 255\nshift 2\ncd '{home}' || exit 255\nexport HOME='{home}' PATH=\"$here:$PATH\"\nif [ -n \"$drop\" ]; then bash -c \"$*\" > /dev/null 2>&1; exit 255; fi\nexec bash -c \"$*\"\n",
                tools = tools.display(),
                home = home.display(),
            ),
        );
        write_executable(
            &tools.join("gh"),
            format!(
                "#!/bin/bash\ncase \"$1 $2\" in\n  'repo clone') exec git clone -q -- '{source}' \"$4\" ;;\n  'repo view') printf 'o/r\\n' ;;\n  'pr list') ;;\n  *) exit 64 ;;\nesac\n",
                source = source.display(),
            ),
        );
        std::os::unix::fs::symlink(stub("stub-confirm"), tools.join("claude")).unwrap();
        let install = source.join(".agents/skills");
        std::fs::create_dir_all(install.join("orch/scripts")).unwrap();
        let copy = |from: &Path, to: &Path| {
            let out = program("cp").arg("-R").arg(from).arg(to).output().unwrap();
            assert!(out.status.success(), "cp: {}", stderr(&out));
        };
        for name in ["worktree", "mailbox", "github"] {
            std::fs::create_dir_all(install.join(name)).unwrap();
            copy(&skills.join(name).join("scripts"), &install.join(name));
        }
        for name in ["resolve-base-branch", "sync-base", "lane-marker", "lib"] {
            copy(
                &skills.join("orch/scripts").join(name),
                &install.join("orch/scripts"),
            );
        }
        for (package, entry, built) in [
            ("orch", "orch-runtime", binary()),
            (
                "agent-runtime",
                "agent-runtime",
                agent_runtime().to_path_buf(),
            ),
        ] {
            std::fs::create_dir_all(install.join(package).join("scripts")).unwrap();
            write_executable(
                &install.join(package).join("scripts/setup"),
                format!(
                    "#!/bin/sh\nprintf '{entry}-setup: key=row binary=%s\\n' '{}'\n",
                    built.display()
                ),
            );
            write_executable(
                &install.join(package).join("scripts").join(entry),
                format!("#!/bin/sh\nexec '{}' \"$@\"\n", built.display()),
            );
        }
        std::fs::write(
            source.join("kendex.settings.toml"),
            "[env]\nWORKTREE_DEFAULT_BRANCH = \"main\"\n",
        )
        .unwrap();
        std::fs::write(source.join(".gitignore"), ".env.local\ntmp/\n").unwrap();
        std::fs::write(
            source.join(".env.local"),
            "LINEAR_WORKER_APP_TOKEN=worker-token-fixture\n",
        )
        .unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "gc.auto", "0"],
            &["config", "maintenance.auto", "false"],
            &["add", "."],
            &["commit", "-q", "-m", "row"],
        ] {
            let out = program("git")
                .current_dir(&source)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        }
        std::fs::write(
            &inventory,
            json!([{
                "repo": "o/r",
                "item": item,
                "target": "lane.example",
                "clone": root.join("clone").display().to_string(),
                "account": root.join("remote-account").display().to_string(),
            }])
            .to_string(),
        )
        .unwrap();
        SshHost {
            scripts: scripts.to_path_buf(),
            tools,
            root,
        }
    }

    /// The host a hosted record names.
    pub fn provider(&self) -> String {
        self.scripts.join(SSH_PROVIDER).display().to_string()
    }

    /// The provider's calls in order, each under the record's host.
    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.scripts.join("lane-host.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The clone the inventory names.
    pub fn clone(&self) -> PathBuf {
        self.root.join("clone")
    }

    /// The repository the clone is cloned from.
    pub fn source(&self) -> PathBuf {
        self.root.join("source")
    }

    /// The host's home, where the provider's remote shell starts.
    pub fn home(&self) -> PathBuf {
        self.root.join("host-home")
    }

    /// The worktree the host's worktree command places at its one hosted
    /// lane path beside the clone.
    pub fn worktree(&self) -> PathBuf {
        self.root.join(".worktrees/clone/lane")
    }

    /// `item`'s lane made on the host by the provider's own `create` for
    /// `harness`, its account a folder holding the credentials a create
    /// copies, then its process group led by the create's prefix over the
    /// planted `ssh` around a sleep the row holds: the host reads the lane
    /// running until the row ends it. The group's record is written before
    /// the sleep's first line, which is read before this returns.
    pub fn lead(&self, item: &str, harness: &str) -> Owned {
        let account = self.root.join("account");
        std::fs::create_dir_all(&account).unwrap();
        match harness {
            "claude" => {
                std::fs::write(account.join("setup-token"), "claude-token-row\n").unwrap();
            }
            "codex" => plant_codex_credential(&account),
            "pi" => {
                std::fs::write(
                    account.join("auth.json"),
                    r#"{"github-copilot":{"type":"api_key","key":"fixture-pi"}}"#,
                )
                .unwrap();
            }
            "copilot" => {}
            _ => panic!("unsupported fixture harness {harness}"),
        }
        let out = program(self.provider())
            .args([
                "create",
                "--item",
                item,
                "--repo",
                "o/r",
                "--harness",
                harness,
            ])
            .arg("--account")
            .arg(&account)
            .output()
            .unwrap();
        assert!(out.status.success(), "create: {}", stderr(&out));
        let line = String::from_utf8_lossy(&out.stdout).into_owned();
        let prefix = line
            .trim_end()
            .split('\t')
            .find_map(|field| field.strip_prefix("remote-prefix="))
            .expect("the create line's prefix")
            .to_owned();
        let mut lane = program(self.tools.join("ssh"))
            .args(["-t", "--", "lane.example"])
            .arg(format!("{prefix} 'echo led; exec sleep 600'"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut first = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(lane.stdout.take().unwrap()),
            &mut first,
        )
        .unwrap();
        let lane = Owned(lane);
        assert_eq!(first, "led\n", "the lane's group led");
        lane
    }

    /// `item` on this host beside the items it holds, on a clone of its own
    /// (`clone-<item>`), so the inventory names each item and each clone
    /// once.
    pub fn add(&self, item: &str) {
        let inventory = self.root.join("inventory.json");
        let mut rows: Value = serde_json::from_slice(&std::fs::read(&inventory).unwrap()).unwrap();
        let mut row = rows[0].clone();
        row["item"] = json!(item);
        row["clone"] = json!(
            self.root
                .join(format!("clone-{item}"))
                .display()
                .to_string()
        );
        rows.as_array_mut().unwrap().push(row);
        std::fs::write(&inventory, rows.to_string()).unwrap();
    }

    /// The clone the inventory names for `item`.
    pub fn clone_of(&self, item: &str) -> PathBuf {
        let rows: Value =
            serde_json::from_slice(&std::fs::read(self.root.join("inventory.json")).unwrap())
                .unwrap();
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["item"] == item)
            .and_then(|row| row["clone"].as_str())
            .map(PathBuf::from)
            .expect("the item's inventory row")
    }

    /// The worktree the host's worktree command places at `item`'s hosted
    /// lane path beside its clone.
    pub fn lane_root(&self, item: &str) -> PathBuf {
        self.root
            .join(".worktrees")
            .join(self.clone_of(item).file_name().unwrap())
            .join("lane")
    }

    /// `item`'s worktree gone from the host with its clone kept, as the
    /// lane's own close-out leaves a merged lane: git removes it.
    pub fn leave(&self, item: &str) {
        let out = program("git")
            .arg("-C")
            .arg(self.clone_of(item))
            .args(["worktree", "remove", "--force"])
            .arg(self.lane_root(item))
            .output()
            .unwrap();
        assert!(out.status.success(), "worktree remove: {}", stderr(&out));
    }

    /// The planted `ssh` refusing every connection from here on, as a host
    /// that is down answers: OpenSSH's exit 255 and its message.
    pub fn refuse(&self) {
        let ssh = self.tools.join("ssh");
        std::fs::remove_file(&ssh).unwrap();
        write_executable(
            &ssh,
            "#!/bin/sh\necho 'ssh: connect to host lane.example port 22: Connection refused' >&2\nexit 255\n",
        );
    }
}
