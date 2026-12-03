//! Every external process this crate launches is built here (invariant 13):
//! environment that can redirect it is cleared, every prompt path is closed,
//! and every call carries a timeout. A per-call-site discipline misses call
//! sites, so the raw pattern is guard-banned everywhere but this file.
//!
//! The threat that shapes `git_in`: a catalog repository is other people's
//! data. Its `.git/config` may set `core.worktree` to a directory outside
//! the cache, and a refresh (`reset --hard`) then writes the repository's
//! files over whatever lives there — the user's own work, one directory up.
//! Clearing `GIT_WORK_TREE` does not help, because the setting comes from
//! the downloaded repository rather than the environment. Only the command
//! line outranks config, so operations inside a cache pin `--git-dir` and
//! `--work-tree` explicitly and the hostile setting is ignored.

use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::{CoreError, Result};

/// Long enough for a cold clone over a slow link, short enough that a wedged
/// call surfaces as an error instead of a frozen window.
///
/// Public so a caller under no tighter budget can NAME it rather than take
/// it by omission. A builder default is invisible at the call site, which
/// is how a lane that needed a smaller bound could lose it and read as a
/// lane that never wanted one.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// What a person waiting on a button will sit through. A refresh they asked
/// for and are watching is a different promise from a clone running behind
/// them: two minutes of nothing reads as broken, so an interactive call
/// gives up early and says so while the window is still theirs.
pub const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest pause between two looks at a start refused as busy, or at a
/// child that closed its pipes but has not exited yet.
const POLL: Duration = Duration::from_millis(10);

/// The first pause before a second look at a child that closed its pipes,
/// doubled up to [`POLL`]: an exit in progress finishes within it.
const FIRST_REAP_PAUSE: Duration = Duration::from_micros(50);

#[cfg(unix)]
const GROUP_GRACE: Duration = Duration::from_millis(100);

/// Environment that points git at a different repository than the caller
/// named — inherited from whatever launched the app, including another
/// harness mid-operation.
///
/// `GIT_ATTR_SOURCE` is here rather than beside the materialising settings
/// because redirecting git's input is the whole of what it does, which is
/// what this list is: it names a treeish to read `.gitattributes` from
/// instead of the tree in hand, so it is neither the repository's answer
/// nor the user's configuration but a redirect the ambient environment
/// supplies. On the write it would convert a checkout past every setting
/// below; on a read it would have `status` judge a working tree against
/// some other commit's rules. The second is the worse of the two and only
/// scrubbing everywhere prevents it.
///
/// The four `*_PATHSPECS` variables redirect which files a pathspec picks
/// out rather than which repository it is read against, which is the same
/// thing done to the other half of a git call. They belong here because
/// the caller names its paths on the command line and nothing ambient may
/// re-decide what those paths mean: the commit offer selects a rendered
/// path behind a `:(literal)` prefix, and `GIT_LITERAL_PATHSPECS=1` makes
/// git read that whole entry as a filename and match nothing, while
/// `GIT_ICASE_PATHSPECS=1` case-folds the comparison the prefix asked to
/// be exact. Scrubbed on every git call rather than at that one, because
/// a redirect is answered where the process is built.
const GIT_REDIRECTS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_ATTR_SOURCE",
    "GIT_LITERAL_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
];

/// Configuration every git call settles on its own command line, where no
/// gitconfig — the host's, the user's, or one a downloaded repository ships
/// — can reopen it.
///
/// The `ext::` transport runs a shell command named in the URL, and a
/// manifest's `repo` string is what reaches `git clone`. `core.fsmonitor`
/// names a command git runs on any call that refreshes the index, and a
/// checkout kendex reads may carry one in its own `.git/config`; settled
/// off, no read kendex makes of a repository runs that repository's hook.
const PINNED: &[&str] = &["protocol.ext.allow=never", "core.fsmonitor=false"];

/// Settled on top of [`PINNED`], for the one call that writes catalog
/// content this machine then reads.
///
/// The rule is what the operation does, not which constructor it came
/// through: git converts as it writes a working tree, so an operation that
/// writes one is what needs this and nothing else does. `git_into` is
/// where the only such operation kendex runs lives, `checkout-index` out
/// of the mirror. A later call that writes a working tree owes them too,
/// wherever it is built — and owes the attribute source below with them.
///
/// What the host's git is configured to do to line endings must not decide
/// what a catalog checks out. Both settings tell git to rewrite them as it
/// writes a working tree, and Git for Windows' installer puts
/// `autocrlf=true` in the system config — which is what the GitHub Actions
/// Windows runner carries — so the same catalog gave one set of bytes
/// there and another on Linux. Settled here, that configuration does not
/// reach the write. Both rather than one, because `core.eol` decides for
/// a repository that marks its files as text and `core.autocrlf` for one
/// that does not.
///
/// Attributes outrank configuration, and the host can supply those too: a
/// global attributes file, named by `core.attributesFile` or found at its
/// default path, and a system-wide one. Either holding `* text eol=crlf`
/// converts the checkout with the settings above already in place. So
/// `core.attributesFile` is emptied here, which is git's documented unset,
/// and `GIT_ATTR_NOSYSTEM` in the environment takes the system file out.
///
/// What the *catalog* says is silenced too, and by a setting these three
/// cannot carry: `git_into`'s `--attr-source` argument, which names the
/// tree git reads `.gitattributes` from instead of the commit it is
/// writing. Pointed at the empty tree it leaves no rule in force for any
/// path — neither the `text eol=crlf` a repository commits nor the
/// `filter=<driver>` that would reach for a `smudge` command living in
/// somebody's configuration. It is an argument rather than an entry here
/// because its value is that repository's empty tree and so differs by
/// object format. Between the two, a catalog checks out the bytes it
/// committed on every machine.
///
/// It goes nowhere else, and the reach is the point rather than an
/// oversight. A call that only *inspects* a repository is asking what that
/// repository thinks, and its own normalisation is part of the answer:
/// `git status` compares the working tree against the index through it, so
/// forcing the conversion off there reports a line-ending-only change
/// nobody made and the submit preflight refuses a clean tree. That is a
/// repository the person in front of kendex owns, not one kendex
/// downloaded.
const MATERIALISING: &[&str] = &[
    "core.autocrlf=false",
    "core.eol=lf",
    // An empty value is how git spells "no attributes file", and it
    // displaces the default path as well as any the host configured.
    "core.attributesFile=",
];

mod programs;
pub use programs::ScriptEnvironment;

/// One line of git's answer under `path`: the whole trimmed output, which
/// is empty exactly when a `status --porcelain` has nothing to say. `None`
/// where git is absent, the call fails or times out: a folder without
/// git, or a machine without it, is an honest nothing, never an error.
/// `--no-optional-locks` keeps even `status` from refreshing `.git/index`,
/// because reading a folder must not change a byte inside it. The reader
/// the Mine row and the checkout-publisher read share.
pub(crate) fn git_line(path: &Path, args: &[&str]) -> Option<String> {
    let mut no_locks: Vec<&str> = vec!["--no-optional-locks"];
    no_locks.extend_from_slice(args);
    let output = Hardened::git_in(path, &no_locks)
        .timeout(Duration::from_secs(10))
        .run()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The `origin` remote's URL of the checkout at `path`, read through git
/// itself so a linked worktree, whose `.git` is a file, answers like a
/// main checkout: `None` where there is no git, no repository, or no
/// such remote. The git-backed origin read the checkout publisher
/// ([`crate::quality::Publisher::of_checkout`]) and the Mine row share;
/// the scan's `scan::provenance::OriginCache` reads the same remote
/// textually out of `.git/config`.
pub(crate) fn origin_url(path: &Path) -> Option<String> {
    git_line(path, &["remote", "get-url", "origin"]).filter(|url| !url.is_empty())
}

pub struct Hardened {
    command: Command,
    /// What the caller asked for, for error messages. Plumbing arguments
    /// this module adds are deliberately left out.
    label: String,
    timeout: Duration,
    /// Cap on captured stdout/stderr, for callers whose peer is a network
    /// service rather than a local tool — a hostile server must not be
    /// able to stream the process out of memory. None = uncapped.
    max_output: Option<usize>,
    /// Test seam: told once per start refused with `ETXTBSY`, so a test
    /// holding a script open for writing lets go only after the retry
    /// path has been taken, synchronised on the run rather than on a
    /// clock.
    #[cfg(test)]
    refused: Option<std::sync::mpsc::Sender<()>>,
}

impl Hardened {
    /// One environment variable on the child, for a caller that reads its
    /// output rather than merely relaying it.
    pub fn env(mut self, key: &str, value: &str) -> Hardened {
        self.command.env(key, value);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Hardened {
        self.timeout = timeout;
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Hardened {
        self.max_output = Some(bytes);
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn run(self) -> Result<Output> {
        self.run_pipes(|mut stdout, _, cap| read(&mut stdout, cap))
    }

    /// Bounded native RPC exchange. This owner keeps process teardown and pipe readers.
    /// The callback closes stdin when its read-only protocol completes.
    pub fn exchange<F>(mut self, exchange: F) -> Result<Output>
    where
        F: FnOnce(std::process::ChildStdout, std::process::ChildStdin) -> io::Result<Vec<u8>>
            + Send
            + 'static,
    {
        self.command.stdin(Stdio::piped());
        self.run_pipes(move |stdout, stdin, _| {
            let stdin = stdin.ok_or_else(|| io::Error::other("RPC child spawned without stdin"))?;
            exchange(stdout, stdin)
        })
    }

    fn run_pipes<F>(mut self, exchange: F) -> Result<Output>
    where
        F: FnOnce(
                std::process::ChildStdout,
                Option<std::process::ChildStdin>,
                Option<usize>,
            ) -> io::Result<Vec<u8>>
            + Send
            + 'static,
    {
        let deadline = Instant::now() + self.timeout;
        #[cfg(unix)]
        let guard = GroupGuard::start(&mut self.command, deadline).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                timed_out(&self.label, self.timeout)
            } else {
                CoreError::not_started(&self.label, format_args!("process group guard: {error}"))
            }
        })?;
        let mut child = match self.spawn_until(deadline) {
            Ok(child) => child,
            Err(error) => {
                #[cfg(unix)]
                let _ = guard.disarm();
                return Err(error);
            }
        };
        let stdin = child.stdin.take();
        let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(CoreError::io(
                &self.label,
                io::Error::other("spawned without pipes"),
            ));
        };
        // Drained on threads: a child that fills a pipe buffer would block
        // forever while we sat waiting for its exit. Each reader holds a
        // sender it never sends on, so the channel disconnects the moment
        // both have returned or panicked, and the wait below wakes then:
        // a git call that ends in 2 ms returns in 2 ms, not at the next
        // tick of a poll.
        let (reader_alive, readers) = mpsc::channel::<Infallible>();
        let out_alive = reader_alive.clone();
        let cap = self.max_output;
        let reading_out = std::thread::spawn(move || {
            let _alive = out_alive;
            exchange(stdout, stdin, cap)
        });
        let reading_err = std::thread::spawn(move || {
            let _alive = reader_alive;
            read(&mut stderr, cap)
        });

        // A descendant may keep the pipes open after the direct child exits.
        // The deadline covers both reading the pipes and reaping the child.
        let status = match readers.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Err(RecvTimeoutError::Disconnected) => wait_until(&mut child, deadline)
                .map_err(|error| CoreError::io(&self.label, error))?,
            Err(RecvTimeoutError::Timeout) => None,
            Ok(never) => match never {},
        };
        let Some(status) = status else {
            #[cfg(unix)]
            if let Err(error) = guard.end_at_deadline() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::io(&self.label, error));
            }
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
            return Err(timed_out(&self.label, self.timeout));
        };
        let output = Output {
            status,
            stdout: collect(reading_out, &self.label)?,
            stderr: collect(reading_err, &self.label)?,
        };
        #[cfg(unix)]
        guard.disarm().map_err(|error| {
            CoreError::io(
                &self.label,
                io::Error::new(
                    error.kind(),
                    format!("disarming process group guard: {error}"),
                ),
            )
        })?;
        Ok(output)
    }

    fn spawn_until(&mut self, deadline: Instant) -> Result<std::process::Child> {
        // A script this process wrote a moment ago can refuse to start with
        // `ETXTBSY`: a spawn on another thread that began while the writer
        // was still open carries a copy of that handle until its own exec
        // lands, and Linux will not run a file anybody holds open for
        // writing. The producers are kendex's own write-then-run pairs: a
        // package installer run right after `apply::execute` put it on
        // disk, and the fixture scripts the test suites write. The handle
        // is gone the moment that other exec finishes, so the start is
        // retried until the bound, and only the last refusal is reported.
        // The clock is read after every sleep and before every retry: a
        // command is a side effect, and one started past the bound is a
        // bound the caller never got, whatever the retry then reads.
        // Only a failed spawn never ran; missing pipes are a broken invariant.
        loop {
            match self.command.spawn() {
                Ok(child) => return Ok(child),
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                    #[cfg(test)]
                    if let Some(refused) = &self.refused {
                        // A test that has heard what it waited for may
                        // have hung up; that is its business, not a fault.
                        let _ = refused.send(());
                    }
                    std::thread::sleep(
                        POLL.min(deadline.saturating_duration_since(Instant::now())),
                    );
                    if Instant::now() >= deadline {
                        return Err(CoreError::not_started(&self.label, error));
                    }
                }
                Err(error) => return Err(CoreError::not_started(&self.label, error)),
            }
        }
    }

    fn git_command(args: Vec<OsString>, cwd: Option<&Path>) -> Hardened {
        Hardened::git_settled(PINNED, args, cwd)
    }

    /// The same, for the call that writes catalog content — see
    /// [`MATERIALISING`].
    fn git_materialising_command(args: Vec<OsString>, cwd: Option<&Path>) -> Hardened {
        let settled: Vec<&str> = PINNED.iter().chain(MATERIALISING).copied().collect();
        let mut hardened = Hardened::git_settled(&settled, args, cwd);
        // The system attributes file has no config key to empty, so the
        // one switch git offers for it is this.
        hardened.command.env("GIT_ATTR_NOSYSTEM", "1");
        hardened
    }

    fn git_settled(settings: &[&str], args: Vec<OsString>, cwd: Option<&Path>) -> Hardened {
        let settled = settings
            .iter()
            .flat_map(|setting| [OsString::from("-c"), OsString::from(*setting)]);
        let mut hardened = Hardened::new("git", settled.chain(args).collect());
        hardened.scrub_git_redirects();
        let inherited = std::env::var("GIT_SSH_COMMAND").ok();
        hardened
            .command
            .env("GIT_SSH_COMMAND", ssh_command(inherited.as_deref()));
        if let Some(cwd) = cwd {
            hardened.command.current_dir(cwd);
        }
        hardened
    }

    /// No inherited redirect reaches the child, and no prompt can wait on
    /// a terminal nobody is watching.
    fn scrub_git_redirects(&mut self) {
        for variable in GIT_REDIRECTS {
            self.command.env_remove(variable);
        }
        self.command.env("GIT_TERMINAL_PROMPT", "0");
    }

    fn new(program: &str, args: Vec<OsString>) -> Hardened {
        Hardened::spawning(OsStr::new(program), args)
    }

    /// The same, for a program that is a path rather than a name.
    ///
    /// A path is bytes on Unix, not text: `to_string_lossy` on the way to
    /// `Command` substitutes U+FFFD for anything not UTF-8, and the child
    /// is then spawned against a filename that does not exist. It failed
    /// closed, but with a diagnostic naming a path nobody has — the label
    /// still goes through `to_string_lossy`, because a label is for reading
    /// and only the program has to survive intact.
    fn spawning(program: &OsStr, args: Vec<OsString>) -> Hardened {
        let label = std::iter::once(program.to_string_lossy().into_owned())
            .chain(args.iter().map(|arg| arg.to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
            .join(" ");
        let mut command = Command::new(program);
        command
            .args(&args)
            // No prompt can block: nothing to read from.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Hardened {
            command,
            label,
            timeout: DEFAULT_TIMEOUT,
            max_output: None,
            #[cfg(test)]
            refused: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn program(program: &str, args: &[&str]) -> Hardened {
        Hardened::new(program, owned(args))
    }

    #[cfg(test)]
    fn refused_to(mut self, refused: std::sync::mpsc::Sender<()>) -> Hardened {
        self.refused = Some(refused);
        self
    }
}

fn owned(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// SSH must never sit at a prompt, and a caller who set its own ssh command
/// — a deploy key, a jump host — must keep it: a catalog that only fetches
/// with that key stops fetching the moment we replace it. BatchMode rides
/// along with whatever was inherited.
fn ssh_command(inherited: Option<&str>) -> String {
    match inherited.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => format!("{value} -oBatchMode=yes"),
        None => "ssh -oBatchMode=yes".to_owned(),
    }
}

fn wait_until(
    child: &mut std::process::Child,
    deadline: Instant,
) -> io::Result<Option<std::process::ExitStatus>> {
    let mut pause = FIRST_REAP_PAUSE;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(pause.min(left));
        pause = (pause * 2).min(POLL);
    }
}

#[cfg(unix)]
struct GroupGuard {
    lifeline: Option<std::fs::File>,
    leader: std::process::Child,
    group: rustix::process::Pid,
}

#[cfg(unix)]
impl GroupGuard {
    fn start(command: &mut Command, deadline: Instant) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;

        let (reader, writer) = group_lifeline()?;
        // A tty-using descendant can stop the background group with job
        // control signals. Acknowledge readiness only after ignoring them.
        // TERM comes from the parent while its grace timer is running.
        // The separator keeps the negative group operand out of option parsing.
        let leader = Command::new("/bin/sh")
            .args([
                "-c",
                r#"trap '' HUP TERM TSTP TTIN TTOU || exit 1
printf R
IFS= read -r _ || kill -s KILL -- "-$$""#,
            ])
            .env_clear()
            .process_group(0)
            .stdin(reader)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut guard = Self {
            lifeline: Some(writer),
            group: rustix::process::Pid::from_child(&leader),
            leader,
        };
        if let Err(error) = guard.wait_ready(deadline) {
            // The worker has not joined. The child handle can stop the
            // guard even if its group is not yet observable.
            let _ = guard.disarm();
            return Err(error);
        }
        // The worker must join before exec closes its inherited writer.
        command.process_group(guard.group.as_raw_pid());
        #[cfg(target_os = "macos")]
        require_fork_before_exec(command);
        Ok(guard)
    }

    fn wait_ready(&mut self, deadline: Instant) -> io::Result<()> {
        let mut ready = self
            .leader
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("process group guard has no readiness pipe"))?;
        rustix::io::ioctl_fionbio(&ready, true)?;
        let mut pause = FIRST_REAP_PAUSE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut byte = [0];
            match ready.read(&mut byte) {
                Ok(1) if byte == [b'R'] => return Ok(()),
                Ok(_) => {
                    return Err(io::Error::other(
                        "process group guard exited before readiness",
                    ));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
            std::thread::sleep(pause.min(left));
            pause = (pause * 2).min(POLL);
        }
    }

    fn signal(&self, signal: rustix::process::Signal) -> io::Result<()> {
        match rustix::process::kill_process_group(self.group, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(error) => Err(io::Error::new(
                io::Error::from(error).kind(),
                format!(
                    "could not send {signal:?} to process group {}: {error}",
                    self.group.as_raw_pid()
                ),
            )),
        }
    }

    fn end_at_deadline(mut self) -> io::Result<()> {
        use rustix::process::Signal;

        let terminate = self.signal(Signal::TERM);
        std::thread::sleep(GROUP_GRACE);
        self.signal(Signal::KILL)?;
        self.lifeline.take();
        terminate
    }

    fn disarm(mut self) -> io::Result<()> {
        // A completed call no longer owns the group. Stop only its guard,
        // then close the lifeline so EOF cannot signal remaining members.
        self.leader.kill()?;
        let _lifeline = self.lifeline.take();
        self.leader.wait()?;
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        // All group signals precede the wait, which releases the group ID.
        // A live caller can end a stopped guard without waiting for EOF.
        if self.lifeline.is_some() {
            let _ = self.signal(rustix::process::Signal::KILL);
        }
        drop(self.lifeline.take());
        let _ = self.leader.wait();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn group_lifeline() -> io::Result<(Stdio, std::fs::File)> {
    use std::os::fd::OwnedFd;

    let (reader, writer) = io::pipe()?;
    Ok((reader.into(), OwnedFd::from(writer).into()))
}

#[cfg(target_os = "macos")]
fn group_lifeline() -> io::Result<(Stdio, std::fs::File)> {
    use rustix::fs::OFlags;
    use std::fs::File;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    // Darwin pipe() marks CLOEXEC after allocation. A concurrent exec can
    // retain the writer in that gap. File::open sets CLOEXEC atomically.
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let fifo = directory.path().join("lifeline");
    let status = Command::new("/usr/bin/mkfifo")
        .args(["-m", "600"])
        .arg(&fifo)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "mkfifo {}: {status}",
            fifo.display()
        )));
    }
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let reader = File::options().read(true).custom_flags(flags).open(&fifo)?;
    let writer = File::options()
        .write(true)
        .custom_flags(flags)
        .open(&fifo)?;
    rustix::io::ioctl_fionbio(&reader, false)?;
    directory.close()?;
    Ok((reader.into(), writer))
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "Darwin must join its guard's group before exec closes the lifeline"
)]
fn require_fork_before_exec(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // Darwin posix_spawn can apply the group after image activation. Rust's
    // fork path applies it before exec so the worker cannot outlive the guard.
    // SAFETY: The callback captures no state and performs no operations.
    unsafe { command.pre_exec(|| Ok(())) };
}

fn read(pipe: &mut impl Read, cap: Option<usize>) -> io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    match cap {
        None => {
            pipe.read_to_end(&mut buffer)?;
        }
        Some(cap) => {
            // One byte past the cap distinguishes "exactly at" from "over";
            // over is refused rather than silently truncated to garbage.
            pipe.take(cap as u64 + 1).read_to_end(&mut buffer)?;
            if buffer.len() > cap {
                return Err(io::Error::other(format!(
                    "output exceeded the {cap}-byte cap"
                )));
            }
        }
    }
    Ok(buffer)
}

/// Re-launch this same binary, detached: no stdio, never waited on. Not a
/// tool invocation — the one caller is the session check spawning its own
/// background refresh — so none of [`Hardened`]'s tool posture (timeouts,
/// captured output) applies; what does apply is living in this file, where
/// process creation is audited.
pub fn respawn_detached(args: &[&str]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn timed_out(label: &str, timeout: Duration) -> CoreError {
    CoreError::io(
        label,
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no result after {timeout:?}"),
        ),
    )
}

fn collect(reader: JoinHandle<io::Result<Vec<u8>>>, label: &str) -> Result<Vec<u8>> {
    match reader.join() {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => Err(CoreError::io(label, error)),
        Err(_) => Err(CoreError::io(
            label,
            io::Error::other("output reader panicked"),
        )),
    }
}

#[cfg(test)]
mod tests;
