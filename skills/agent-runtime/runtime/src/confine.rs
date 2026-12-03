//! The confinement a worker's harness runs under: the paths its launch
//! grants, the per-harness answer whether it can run confined at all, the
//! wrapper's words that hold the harness and everything it starts, and the
//! probe that tells a host without the mechanism.
//!
//! The kernel holds the boundary, not the harness: on Linux `bwrap` mounts
//! the whole tree read-only, a private `/tmp`, the user's runtime folder
//! hidden, and binds back only what the grants name, so every child the
//! harness starts is inside too. A refused write is the kernel's, and the
//! grants file says why.

use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::harness::Harness;

/// Set to `1` inside the wrapper, so a program the harness runs knows its
/// writes outside the grants are refused and takes no route that leaves
/// the tree.
pub const CONFINED_VAR: &str = "AGENT_RUNTIME_CONFINED";

/// Whether this process runs inside the wrapper. There [`linux_words`]
/// hide the user's runtime folder, and with it the user manager's socket:
/// no `systemctl --user` call answers.
pub fn confined() -> bool {
    std::env::var_os(CONFINED_VAR).is_some_and(|value| value == "1")
}

/// Names the grants file inside the wrapper.
pub const GRANTS_VAR: &str = "AGENT_RUNTIME_GRANTS";

/// The variables a harness or its runtime takes its temporary folder from,
/// each pointed at the wrapper's private `/tmp`: a value inherited from the
/// pane names a host folder the lane cannot write. `TMPDIR` for every
/// program; `CLAUDE_CODE_TMPDIR`, then `CLAUDE_TMPDIR`, for Claude Code's
/// shell; `BUN_TMPDIR` for the Bun runtime Claude Code and Pi ship in;
/// `SQLITE_TMPDIR` for the SQLite every harness links.
const TEMP_VARS: [&str; 5] = [
    "TMPDIR",
    "CLAUDE_CODE_TMPDIR",
    "CLAUDE_TMPDIR",
    "BUN_TMPDIR",
    "SQLITE_TMPDIR",
];

/// The Linux wrapper, found on the pane's `PATH`.
pub const WRAPPER: &str = "bwrap";

/// The words every wrapped run opens with: the whole tree read-only, fresh
/// `/dev` and `/proc`, a private `/tmp`; the wrapper's whole tree ends when
/// its parent does. No new session (the harness keeps its terminal, so the
/// observer finds it in the pane's foreground group) and no pid namespace
/// (the observer reads it below the pane's process); the network is shared.
const BASE: [&str; 10] = [
    "--die-with-parent",
    "--ro-bind",
    "/",
    "/",
    "--dev",
    "/dev",
    "--proc",
    "/proc",
    "--tmpfs",
    "/tmp",
];

/// The X server's socket folder, under the private `/tmp` and bound back
/// for a desktop grant.
const X11_SOCKETS: &str = "/tmp/.X11-unix";

/// The name a desktop bind falls back to where the window holds no
/// `WAYLAND_DISPLAY`: no such socket stands, so `--bind-try` skips it,
/// where an empty name would bind the whole runtime folder back.
const NO_DISPLAY: &str = ".agent-runtime-no-display";

/// How long the probe's trial run may take before it reads as refused.
const TRIAL: Duration = Duration::from_secs(30);

/// The installed launcher and the worker's base view. The provider record
/// supplies the native seat and Fleet export authorized for the assignment.
pub struct WorkerView<'a> {
    pub bwrap: &'a Path,
    pub image: &'a Path,
    pub checkout: &'a Path,
}

impl WorkerView<'_> {
    /// Build an isolated workload before the existing group owner records
    /// and executes it. The recorded provider root never enters the view.
    pub fn command(&self, record: &Path, argv: &[OsString]) -> Result<Vec<OsString>> {
        if Host::this() != Host::Linux {
            return Err(unavailable("worker-linux-required", None));
        }
        let Some(provider) = record.parent().filter(|path| path.is_absolute()) else {
            return Err(Error::refused("worker-record-path", &[]));
        };
        if self.checkout.parent() != Some(provider)
            || self.checkout == record
            || !worker_directory(self.checkout)
            || !worker_directory(provider)
        {
            return Err(Error::refused("worker-checkout-path", &[]));
        }
        if !worker_directory(self.image)
            || provider.starts_with(self.image)
            || self.image.starts_with(provider)
        {
            return Err(Error::refused("worker-image-path", &[]));
        }
        if !self.bwrap.is_absolute()
            || self.bwrap.starts_with(provider)
            || self.bwrap.canonicalize().ok().as_deref() != Some(self.bwrap)
            || !executable(self.bwrap)
        {
            return Err(unavailable("worker-bwrap-unavailable", None));
        }
        let mut args = [
            "--unshare-user",
            "--unshare-pid",
            "--unshare-ipc",
            "--unshare-net",
            "--unshare-uts",
            "--unshare-cgroup",
            "--disable-userns",
            "--cap-drop",
            "ALL",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--ro-bind",
        ]
        .map(OsString::from)
        .to_vec();
        args.extend([self.image.as_os_str(), OsStr::new("/")].map(OsString::from));
        args.extend(
            [
                "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--perms", "0700",
                "--tmpfs", "/run", "--bind",
            ]
            .map(OsString::from),
        );
        args.extend([self.checkout.as_os_str(), OsStr::new("/workspace")].map(OsString::from));
        #[cfg(target_os = "linux")]
        let github = self.assignment_mounts(provider, record, &mut args)?;
        #[cfg(not(target_os = "linux"))]
        let github = false;
        let path = if github {
            "/opt/kendex/github/scripts/lane-bin:/usr/local/bin:/usr/bin:/bin"
        } else {
            "/usr/local/bin:/usr/bin:/bin"
        };
        args.extend(
            [
                "--chdir",
                "/workspace",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "PATH",
                path,
                "--setenv",
                "XDG_RUNTIME_DIR",
                "/run",
                "--setenv",
                CONFINED_VAR,
                "1",
                "--",
            ]
            .map(OsString::from),
        );
        args.extend_from_slice(argv);
        Ok(args)
    }

    #[cfg(target_os = "linux")]
    fn assignment_mounts(
        &self,
        provider: &Path,
        process: &Path,
        args: &mut Vec<OsString>,
    ) -> Result<bool> {
        use std::os::unix::fs::MetadataExt;

        // The provider holds its inherited lease across this lookup and exec.
        // Other process record names do not address a provider assignment.
        let Some(stem) = process
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_suffix(".process"))
        else {
            return Ok(false);
        };
        let Some((item, generation)) = stem.rsplit_once('.') else {
            return Ok(false);
        };
        if self.checkout.file_name() != Some(OsStr::new(&format!("{stem}.checkout"))) {
            return Ok(false);
        }
        let unread = || Error::refused("worker-view-assignment", &[]);
        let path = provider.join(format!("{item}.json"));
        let entry = match std::fs::symlink_metadata(&path) {
            Ok(entry) => entry,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(unread()),
        };
        let root = std::fs::metadata(provider).map_err(|_| unread())?;
        if !entry.is_file()
            || entry.nlink() != 1
            || entry.uid() != root.uid()
            || entry.mode() & 0o077 != 0
            || root.mode() & 0o777 != 0o700
        {
            return Err(unread());
        }
        let raw = std::fs::read(&path).map_err(|_| unread())?;
        let assignment: WorkerAssignment = serde_json::from_slice(&raw).map_err(|_| unread())?;
        if assignment.github.is_none() && assignment.seat.is_none() {
            return Ok(false);
        }
        if assignment.version != 1
            || assignment.item != item
            || assignment.assignment != generation
            || assignment.uid != root.uid()
            || !matches!(assignment.phase.as_str(), "prepared" | "task-launching")
        {
            return Err(unread());
        }
        if let Some(seat) = &assignment.seat {
            let harness = seat.check(assignment.uid)?;
            if paths_overlap(&seat.path, provider)
                || paths_overlap(&seat.path, self.image)
                || assignment
                    .github
                    .as_ref()
                    .is_some_and(|grant| paths_overlap(&seat.path, &grant.export))
                || !worker_protected_path(self.bwrap, assignment.uid)
            {
                return Err(Error::refused("worker-seat-untrusted", &[]));
            }
            let destination = "/run/kendex-seat";
            args.extend(
                [
                    OsStr::new("--bind"),
                    seat.path.as_os_str(),
                    OsStr::new(destination),
                    OsStr::new("--setenv"),
                    OsStr::new(harness.home_var()),
                    OsStr::new(destination),
                ]
                .map(OsString::from),
            );
        }
        let Some(grant) = assignment.github else {
            return Ok(false);
        };
        grant.check(&assignment.repo, assignment.uid)?;
        self.github_mount(&grant, &assignment.repo, assignment.uid, args)?;
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    fn github_mount(
        &self,
        grant: &WorkerGitHubGrant,
        repo: &str,
        uid: u32,
        args: &mut Vec<OsString>,
    ) -> Result<()> {
        let kit = self.image.join("opt/kendex/github");
        if !worker_protected_path(self.bwrap, uid) || !worker_protected_path(&kit, uid) {
            return Err(Error::refused("worker-github-kit", &[]));
        }
        for command in [
            "native/git",
            "native/gh",
            "scripts/lane-bin/git",
            "scripts/lane-bin/gh",
            "exec/git-remote-http",
            "exec/git-remote-https",
        ] {
            if !kit.join(command).canonicalize().is_ok_and(|path| {
                path.starts_with(&kit) && executable(&path) && worker_protected_path(&path, uid)
            }) {
                return Err(Error::refused("worker-github-kit", &[]));
            }
        }
        let ca = kit.join("ca.pem");
        if !kit.join("native/git-core").is_dir()
            || !ca.is_file()
            || !worker_protected_path(&ca, uid)
        {
            return Err(Error::refused("worker-github-kit", &[]));
        }

        args.extend(
            [
                OsStr::new("--ro-bind"),
                grant.export.as_os_str(),
                OsStr::new("/run/kendex-fleet"),
                OsStr::new("--dir"),
                OsStr::new("/run/kendex-gh"),
            ]
            .map(OsString::from),
        );
        for (name, value) in [
            ("ORCH_LANE_GH_MODE", "worker"),
            ("ORCH_LANE_GH_REPO", repo),
            ("ORCH_LANE_GH_TOKEN_FILE", "/run/kendex-fleet/token"),
            ("ORCH_LANE_NATIVE_GIT", "/opt/kendex/github/native/git"),
            (
                "ORCH_LANE_NATIVE_GIT_EXEC_DIR",
                "/opt/kendex/github/native/git-core",
            ),
            ("ORCH_LANE_NATIVE_GH", "/opt/kendex/github/native/gh"),
            (
                "ORCH_LANE_GIT_DISPATCHER",
                "/opt/kendex/github/scripts/lane-bin/git",
            ),
            (
                "ORCH_LANE_GH_DISPATCHER",
                "/opt/kendex/github/scripts/lane-bin/gh",
            ),
            ("ORCH_LANE_GIT_EXEC_DIR", "/opt/kendex/github/exec"),
            ("ORCH_LANE_TLS_CA_FILE", "/opt/kendex/github/ca.pem"),
            ("ORCH_LANE_GH_CONFIG_DIR", "/run/kendex-gh"),
        ] {
            args.extend(["--setenv", name, value].map(OsString::from));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct WorkerAssignment {
    version: u8,
    item: String,
    assignment: String,
    uid: u32,
    repo: String,
    phase: String,
    github: Option<WorkerGitHubGrant>,
    seat: Option<WorkerSeat>,
}

#[cfg(target_os = "linux")]
fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct WorkerSeat {
    path: PathBuf,
    harness: String,
    device: u64,
    inode: u64,
}

#[cfg(target_os = "linux")]
impl WorkerSeat {
    fn check(&self, uid: u32) -> Result<Harness> {
        use std::os::unix::fs::MetadataExt;

        let refused = || Error::refused("worker-seat-untrusted", &[]);
        let harness = Harness::parse(&self.harness).ok_or_else(refused)?;
        let parent = self.path.parent().ok_or_else(refused)?;
        if parent.file_name() != Some(OsStr::new(harness.name()))
            || !worker_protected_path(parent, uid)
            || !worker_directory(&self.path)
        {
            return Err(refused());
        }
        let entry = std::fs::symlink_metadata(&self.path).map_err(|_| refused())?;
        if entry.uid() != uid
            || entry.mode() & 0o777 != 0o700
            || (entry.dev(), entry.ino()) != (self.device, self.inode)
        {
            return Err(refused());
        }
        let home = self.path.to_str().ok_or_else(refused)?;
        let file = crate::accounts::usage::credential_path(harness, home);
        let credential = std::fs::symlink_metadata(file).map_err(|_| refused())?;
        if !credential.is_file()
            || credential.uid() != uid
            || credential.nlink() != 1
            || credential.mode() & 0o077 != 0
        {
            return Err(refused());
        }
        Ok(harness)
    }
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct WorkerGitHubGrant {
    export: PathBuf,
    publisher: u32,
    device: u64,
    inode: u64,
}

#[cfg(target_os = "linux")]
impl WorkerGitHubGrant {
    fn check(&self, repo: &str, worker: u32) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        let refused = || Error::refused("worker-github-export", &[]);
        if repo.is_empty()
            || !self.export.ends_with(repo)
            || self.publisher == worker
            || !worker_directory(&self.export)
            || !worker_protected_path(&self.export, worker)
        {
            return Err(refused());
        }
        let entry = std::fs::symlink_metadata(&self.export).map_err(|_| refused())?;
        if entry.uid() != self.publisher || (entry.dev(), entry.ino()) != (self.device, self.inode)
        {
            return Err(refused());
        }
        Ok(())
    }
}

/// Bubblewrap opens a source by name. The worker cannot replace a protected
/// entry or ancestor between validation and that open.
#[cfg(target_os = "linux")]
fn worker_protected_path(path: &Path, worker: u32) -> bool {
    use std::os::unix::fs::MetadataExt;

    path.ancestors().all(|ancestor| {
        std::fs::symlink_metadata(ancestor).is_ok_and(|entry| {
            !entry.file_type().is_symlink() && entry.uid() != worker && entry.mode() & 0o022 == 0
        })
    })
}

fn worker_directory(path: &Path) -> bool {
    path.is_absolute() && path.is_dir() && path.canonicalize().ok().as_deref() == Some(path)
}

/// Preserve the provider lease until exec, then drop it along with all
/// other descriptors beyond the workload's standard streams.
#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "atomically mark the inherited descriptor range close-on-exec"
)]
pub fn worker_close_on_exec() -> Result<()> {
    // SAFETY: close_range receives only integer values and no memory.
    // CLOEXEC marks this process's descriptors without closing or reusing
    // them. This CLI calls it before its group record write and final exec.
    let result = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    };
    if result == 0 {
        return Ok(());
    }
    Err(unavailable(
        "worker-descriptor-boundary",
        Some(&std::io::Error::last_os_error().to_string()),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn worker_close_on_exec() -> Result<()> {
    Err(unavailable("worker-linux-required", None))
}

/// What a worker's launch may reach. Every path is absolute; outside the
/// grants the tree is read-only, with private host directories masked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    /// Folders the lane writes: its worktree, its mailbox, its own state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable: Vec<PathBuf>,
    /// Account seats the lane and its review can read. The launch record
    /// lists them because the lane still holds those accounts' credentials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<PathBuf>,
    /// Seat views and their entry mounts, in parent-first order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seat_mounts: Vec<SeatMount>,
    /// Paths inside a writable grant kept read-only, such as the settings
    /// and the code folders of a seat its harness must write whole.
    /// Each must stand: the wrapper refuses a missing one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only: Vec<PathBuf>,
    /// The user's runtime folder, hidden whole: the tmux, session-bus,
    /// service-manager and display sockets in it are out of reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_dir: Option<PathBuf>,
    /// Sockets bound back after the hiding; one that is gone is skipped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<PathBuf>,
    /// The overseer authorized the owner's live display: its sockets are
    /// bound back and the display names kept.
    #[serde(default)]
    pub desktop: bool,
    /// A file whose text the line hands the harness as `GH_TOKEN`: `gh`
    /// reads its login over the session bus, which the wrapper hides. The
    /// text is read as the line runs, so no record holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh_token: Option<PathBuf>,
    /// The launcher found these grants cannot hold the harness: the launch
    /// runs unconfined under this cause where the harness's own answer
    /// would confine it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfined: Option<Cause>,
    /// Where the launch writes these grants for the lane to read.
    pub file: PathBuf,
}

/// A mount from a host path to a path in the lane's seat view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatMount {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub writable: bool,
}

/// The variable `gh` takes its token from before any stored login.
pub const GH_TOKEN_VAR: &str = "GH_TOKEN";

/// Why a harness runs unconfined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// Copilot CLI reads its token over the session bus the wrapper hides;
    /// its launcher shim also locks a file in the primary home and its
    /// settings sync renames the seat's settings file, both read-only
    /// under the wrapper, so a wrapped Copilot lane cannot start.
    TokenOnSessionBus,
    /// The host is not Linux: only bwrap's words are spelled, so a launch
    /// there runs as it did before any confinement.
    MacosProfileUnbuilt,
    /// The Codex home holds a link its harness writes through that leads
    /// outside the grants, as a seat whose state stores and session folders
    /// link a shared folder does: binding each link's target alone cannot
    /// hold SQLite, whose `-wal` and `-shm` beside the target another
    /// session's last close unlinks and makes anew, so a lane's binds
    /// would keep the old files. The launcher names it in [`Grants::unconfined`].
    LinkedSeat,
}

/// Whether a harness runs inside the wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "state")]
pub enum Answer {
    Confined,
    Unconfined { cause: Cause },
}

/// The host a launch runs on, as the confinement tells it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Linux,
    Other,
}

impl Host {
    pub fn this() -> Host {
        if cfg!(target_os = "linux") {
            Host::Linux
        } else {
            Host::Other
        }
    }
}

/// The one answer whether `harness` runs confined on `host`: no setting
/// changes it. The harness's own cause stands on any host.
pub fn answer(host: Host, harness: Harness) -> Answer {
    match (harness, host) {
        (Harness::Copilot, Host::Linux | Host::Other) => Answer::Unconfined {
            cause: Cause::TokenOnSessionBus,
        },
        (Harness::Claude | Harness::Codex | Harness::Pi, Host::Other) => Answer::Unconfined {
            cause: Cause::MacosProfileUnbuilt,
        },
        (Harness::Claude | Harness::Codex | Harness::Pi, Host::Linux) => Answer::Confined,
    }
}

/// One wrapper word as the pane's shell reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Word {
    Plain(String),
    /// The Wayland socket under this folder that the window's own
    /// `WAYLAND_DISPLAY` names, expanded by the pane's shell when the line
    /// runs: the display names a desktop grant keeps are the window's.
    Display(PathBuf),
    /// This file's text, read by the pane's shell when the line runs.
    Text(PathBuf),
}

impl Word {
    pub fn shell(&self) -> String {
        match self {
            Word::Plain(word) => crate::launch::shell_quote(word),
            Word::Display(dir) => format!(
                "{}/\"${{WAYLAND_DISPLAY:-{NO_DISPLAY}}}\"",
                crate::launch::shell_quote(&dir.display().to_string())
            ),
            Word::Text(file) => format!(
                "\"$(cat {})\"",
                crate::launch::shell_quote(&file.display().to_string())
            ),
        }
    }
}

/// The wrapper a confined launch runs its harness under, and the grants
/// file its line writes first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrapper {
    pub program: String,
    /// The variables the line exports for the wrapper, which hands its own
    /// environment to the harness; see [`linux_env`].
    pub env: Vec<(String, Word)>,
    /// Ends with `--`; the harness's program and words follow.
    pub words: Vec<Word>,
    pub file: PathBuf,
    /// The grants as JSON, the file's one line.
    pub text: String,
}

/// What a launch that names grants runs under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "state")]
pub enum Confinement {
    Confined { wrapper: Wrapper },
    Unconfined { cause: Cause },
}

impl Confinement {
    pub fn answer(&self) -> Answer {
        match self {
            Confinement::Confined { .. } => Answer::Confined,
            Confinement::Unconfined { cause } => Answer::Unconfined { cause: *cause },
        }
    }
}

/// The confinement a launch of `harness` on `host` under `grants` runs
/// with: the answer, unconfined by the grants' own cause where the answer
/// would confine, and for a confined one the wrapper. A relative path is
/// refused, since the pane's directory is not this process's.
pub fn confinement(host: Host, harness: Harness, grants: &Grants) -> Result<Confinement> {
    let paths = grants
        .writable
        .iter()
        .chain(&grants.seats)
        .chain(&grants.read_only)
        .chain(
            grants
                .seat_mounts
                .iter()
                .flat_map(|m| [&m.source, &m.destination]),
        )
        .chain(&grants.runtime_dir)
        .chain(&grants.sockets)
        .chain(&grants.gh_token)
        .chain([&grants.file]);
    for path in paths {
        if !path.is_absolute() {
            return Err(Error::refused(
                "grant-relative",
                &[
                    ("harness", harness.name()),
                    ("path", &path.display().to_string()),
                ],
            ));
        }
    }
    for path in grants
        .seat_mounts
        .iter()
        .flat_map(|mount| [&mount.source, &mount.destination])
    {
        if path.to_str().is_none() {
            return Err(Error::refused(
                "grant-path-encoding",
                &[
                    ("harness", harness.name()),
                    ("path", &path.display().to_string()),
                ],
            ));
        }
    }
    Ok(match (answer(host, harness), grants.unconfined) {
        (Answer::Unconfined { cause }, _) | (Answer::Confined, Some(cause)) => {
            Confinement::Unconfined { cause }
        }
        (Answer::Confined, None) => Confinement::Confined {
            wrapper: Wrapper {
                program: WRAPPER.to_owned(),
                env: linux_env(grants),
                words: linux_words_with_masks(grants, checked_credential_masks()?),
                file: grants.file.clone(),
                text: serde_json::to_string(grants).expect("grants serialize"),
            },
        },
    })
}

/// bwrap's words for `grants`. bwrap applies them in order, so the
/// runtime folder's tmpfs comes before the binds that reach into it, and
/// the read-only carve-outs after the writable binds they sit inside.
pub fn linux_words(grants: &Grants) -> Vec<Word> {
    // Callers that take the words directly still get a mask if inspection
    // fails. The launch path reports the error before starting bwrap.
    let masks = credential_masks().filter_map(|(path, mask)| {
        mask.unwrap_or(Some(CredentialMask {
            directory: path,
            preserve_harness: false,
        }))
    });
    linux_words_with_masks(grants, masks)
}

fn linux_words_with_masks(
    grants: &Grants,
    masks: impl IntoIterator<Item = CredentialMask>,
) -> Vec<Word> {
    let mut words: Vec<Word> = BASE.iter().map(|w| plain(w)).collect();
    if let Some(dir) = &grants.runtime_dir {
        words.push(plain("--tmpfs"));
        words.push(plain(&dir.display().to_string()));
    }
    for path in &grants.writable {
        pair(&mut words, "--bind", path);
    }
    for path in &grants.read_only {
        pair(&mut words, "--ro-bind", path);
    }
    for mount in &grants.seat_mounts {
        let verb = if mount.writable {
            "--bind"
        } else {
            "--ro-bind"
        };
        bind(&mut words, verb, &mount.source, &mount.destination);
    }
    for path in &grants.sockets {
        pair(&mut words, "--bind-try", path);
    }
    if grants.desktop {
        if let Some(dir) = &grants.runtime_dir {
            words.push(plain("--bind-try"));
            words.push(Word::Display(dir.clone()));
            words.push(Word::Display(dir.clone()));
        }
        pair(&mut words, "--bind-try", Path::new(X11_SOCKETS));
    }
    // Mask host credentials after the grants so a bind of a parent folder
    // cannot cover one of these mounts.
    for mask in masks {
        words.extend([
            plain("--tmpfs"),
            plain(&mask.directory.display().to_string()),
        ]);
        if mask.preserve_harness {
            // Bubblewrap takes the bind source from the host even after the parent is masked.
            pair(&mut words, "--ro-bind", &mask.directory.join("harness"));
        }
    }
    for name in ["TMUX", "TMUX_PANE", "SSH_AUTH_SOCK"] {
        words.extend([plain("--unsetenv"), plain(name)]);
    }
    words.push(plain("--"));
    words
}

struct CredentialMask {
    directory: PathBuf,
    preserve_harness: bool,
}

fn checked_credential_masks() -> Result<Vec<CredentialMask>> {
    credential_masks()
        .filter_map(|(_, mask)| mask.transpose())
        .collect()
}

fn credential_masks() -> impl Iterator<Item = (PathBuf, Result<Option<CredentialMask>>)> {
    std::env::home_dir()
        .filter(|path| path.is_absolute())
        .into_iter()
        .flat_map(|home| {
            [".ssh", ".config/fleet", ".fleet"].map(move |relative| {
                let path = home.join(relative);
                let mask = credential_mask(&path, relative == ".fleet");
                (path, mask)
            })
        })
}

fn credential_mask(path: &Path, is_fleet: bool) -> Result<Option<CredentialMask>> {
    if !credential_directory(path, path.metadata())? {
        return Ok(None);
    }
    // Bubblewrap needs the backing directory as its mount destination.
    let directory = path
        .canonicalize()
        .map_err(|error| Error::io("resolve confinement mask", path, error))?;
    let harness = directory.join("harness");
    // Fleet provisions a real subtree. A link could name a private sibling.
    let preserve_harness = is_fleet && credential_directory(&harness, harness.symlink_metadata())?;
    Ok(Some(CredentialMask {
        directory,
        preserve_harness,
    }))
}

fn credential_directory(path: &Path, metadata: std::io::Result<std::fs::Metadata>) -> Result<bool> {
    match metadata {
        Ok(metadata) => Ok(metadata.is_dir()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::io("inspect confinement mask", path, error)),
    }
}

/// The variables the wrapper hands the harness for `grants`, each a shell
/// name. They go in the wrapper's environment, which bwrap passes on,
/// never as `--setenv` words: every local user reads a process's words
/// through `/proc` for as long as it runs, and the lane's token is among
/// the values.
pub fn linux_env(grants: &Grants) -> Vec<(String, Word)> {
    let mut env = vec![
        (CONFINED_VAR.to_owned(), plain("1")),
        (
            GRANTS_VAR.to_owned(),
            plain(&grants.file.display().to_string()),
        ),
    ];
    env.extend(TEMP_VARS.map(|name| (name.to_owned(), plain("/tmp"))));
    if let Some(file) = &grants.gh_token {
        env.push((GH_TOKEN_VAR.to_owned(), Word::Text(file.clone())));
    }
    env
}

fn plain(word: &str) -> Word {
    Word::Plain(word.to_owned())
}

/// `verb path path`: bwrap's mounts name the host path and the place
/// inside, the same path here.
fn pair(words: &mut Vec<Word>, verb: &str, path: &Path) {
    bind(words, verb, path, path);
}

fn bind(words: &mut Vec<Word>, verb: &str, source: &Path, destination: &Path) {
    words.extend([
        plain(verb),
        plain(&source.display().to_string()),
        plain(&destination.display().to_string()),
    ]);
}

fn unavailable(cause: &str, detail: Option<&str>) -> Error {
    let mut fields = vec![("cause", cause)];
    if let Some(detail) = detail {
        fields.push(("detail", detail));
    }
    Error::refused("confinement-unavailable", &fields)
}

/// What `host` answers for a launch the harness's own answer confines,
/// judged on `path_var` (the `PATH` the launch's shell searches): on Linux
/// `bwrap` must be found and a trial run of its base words must succeed,
/// which it cannot where the kernel refuses an unprivileged user namespace,
/// and either failure refuses with bwrap's own first line as `detail`. A
/// host other than Linux answers unconfined by name and runs nothing.
pub fn probe(host: Host, path_var: Option<&OsStr>) -> Result<Answer> {
    if host == Host::Other {
        return Ok(Answer::Unconfined {
            cause: Cause::MacosProfileUnbuilt,
        });
    }
    let Some(bwrap) = find(path_var, WRAPPER) else {
        return Err(unavailable("bwrap-missing", None));
    };
    let mut args: Vec<&str> = BASE.to_vec();
    args.extend(["--", "/bin/sh", "-c", ":"]);
    match crate::host::run(WRAPPER, &bwrap, "confinement-trial", &args, TRIAL) {
        Ok(out) if out.status.success() => Ok(Answer::Confined),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = stderr.lines().next().unwrap_or("").trim();
            Err(unavailable("userns-off", Some(line)))
        }
        Err(e) => Err(unavailable("userns-off", Some(&e.to_string()))),
    }
}

/// The executable `name` in the first folder of `path_var` that holds one.
fn find(path_var: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .map(|dir| dir.join(name))
        .find(|candidate| executable(candidate))
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grants(writable: &str) -> Grants {
        Grants {
            writable: vec![PathBuf::from(writable)],
            seats: Vec::new(),
            seat_mounts: Vec::new(),
            read_only: Vec::new(),
            runtime_dir: None,
            sockets: Vec::new(),
            desktop: false,
            gh_token: None,
            unconfined: None,
            file: PathBuf::from("/x/grants.json"),
        }
    }

    #[test]
    fn copilot_alone_answers_unconfined() {
        for h in Harness::ALL {
            let expected = match h {
                Harness::Copilot => Answer::Unconfined {
                    cause: Cause::TokenOnSessionBus,
                },
                Harness::Claude | Harness::Codex | Harness::Pi => Answer::Confined,
            };
            assert_eq!(answer(Host::Linux, h), expected, "{h}");
        }
        assert_eq!(
            serde_json::to_value(answer(Host::Linux, Harness::Copilot)).unwrap(),
            serde_json::json!({"state": "unconfined", "cause": "token-on-session-bus"})
        );
    }

    #[test]
    fn confined_words_mask_host_credentials_and_unset_the_ssh_agent() {
        const SOCKET: &str = "/synthetic/ssh-agent.sock";
        const SOCKET_VAR: &str = "SSH_AUTH_SOCK";
        if std::env::var_os(SOCKET_VAR).as_deref() == Some(OsStr::new(SOCKET)) {
            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let dirs = [".ssh", ".config/fleet", ".fleet"].map(|dir| home.join(dir));
            let config = home.join(".config");
            let fleet_harness = dirs[2].join("harness");
            let fleet_private = dirs[2].join("private");
            let mut grants = grants("/work/tree");
            for (present, managed) in [(false, false), (true, false), (true, true)] {
                if present {
                    for path in &dirs {
                        std::fs::create_dir_all(path).unwrap();
                    }
                    std::fs::write(&fleet_private, "synthetic private sibling").unwrap();
                    grants.writable = vec![config.clone()];
                }
                if managed {
                    std::fs::create_dir(&fleet_harness).unwrap();
                    std::fs::write(fleet_harness.join("asset"), "synthetic harness asset").unwrap();
                }
                let Confinement::Confined { wrapper } =
                    confinement(Host::Linux, Harness::Claude, &grants).unwrap()
                else {
                    panic!("expected Linux confinement");
                };
                let config_bind = present.then(|| {
                    let path = plain(config.to_str().unwrap());
                    let bind = [plain("--bind"), path.clone(), path];
                    wrapper
                        .words
                        .windows(3)
                        .position(|words| words == bind)
                        .unwrap()
                });
                for path in &dirs {
                    let mount = [plain("--tmpfs"), plain(path.to_str().unwrap())];
                    let mask = wrapper.words.windows(2).position(|words| words == mount);
                    assert_eq!(mask.is_some(), present, "{path:?}");
                    if let (Some(bind), Some(mask)) = (config_bind, mask) {
                        assert!(bind < mask, "{path:?}");
                    }
                }
                let fleet_word = plain(dirs[2].to_str().unwrap());
                let harness_word = plain(fleet_harness.to_str().unwrap());
                let preserve = [
                    plain("--tmpfs"),
                    fleet_word,
                    plain("--ro-bind"),
                    harness_word.clone(),
                    harness_word,
                ];
                assert_eq!(
                    wrapper.words.windows(5).any(|words| words == preserve),
                    managed
                );
                assert!(
                    !wrapper
                        .words
                        .contains(&plain(fleet_private.to_str().unwrap()))
                );
                let unset = [plain("--unsetenv"), plain(SOCKET_VAR)];
                assert!(wrapper.words.windows(2).any(|pair| pair == unset));
            }
            #[cfg(unix)]
            {
                let ssh = &dirs[0];
                let target = home.join("ssh-storage");
                std::fs::rename(ssh, &target).unwrap();
                std::os::unix::fs::symlink(&target, ssh).unwrap();
                let Confinement::Confined { wrapper } =
                    confinement(Host::Linux, Harness::Claude, &grants).unwrap()
                else {
                    panic!("expected Linux confinement");
                };
                let mount = |path: &Path| {
                    let pair = [plain("--tmpfs"), plain(path.to_str().unwrap())];
                    wrapper.words.windows(2).any(|words| words == pair)
                };
                assert!(mount(&target));
                assert!(!mount(ssh));

                let path = config.join("fleet");
                std::fs::remove_dir(&path).unwrap();
                std::os::unix::fs::symlink("fleet", &path).unwrap();
                let expected = path.metadata().unwrap_err();
                let error = confinement(Host::Linux, Harness::Claude, &grants).unwrap_err();
                assert!(matches!(error, Error::Io { path: failed, source, .. }
                    if failed == path && source.raw_os_error() == expected.raw_os_error()));
            }
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let xdg = home.join("xdg");
        let output = crate::host::run_tagged_alone(
            "confine-test",
            "test",
            &std::env::current_exe().unwrap(),
            "confinement-words",
            &[
                "--exact",
                "confine::tests::confined_words_mask_host_credentials_and_unset_the_ssh_agent",
            ],
            crate::host::Place {
                cwd: None,
                env: &[
                    ("HOME", home.as_os_str()),
                    ("XDG_CONFIG_HOME", xdg.as_os_str()),
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("XDG_DATA_HOME", xdg.as_os_str()),
                    ("XDG_STATE_HOME", xdg.as_os_str()),
                    (SOCKET_VAR, OsStr::new(SOCKET)),
                ],
            },
            TRIAL,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    /// A host other than Linux keeps launching as before: every harness
    /// answers unconfined by name (Copilot by its own cause), the launch
    /// gets no wrapper, and the probe answers the same word, refusing
    /// nothing and running nothing.
    #[test]
    fn a_host_other_than_linux_answers_unconfined_by_name_and_spells_no_wrapper() {
        let host_cause = Answer::Unconfined {
            cause: Cause::MacosProfileUnbuilt,
        };
        for h in Harness::ALL {
            let expected = match h {
                Harness::Copilot => Answer::Unconfined {
                    cause: Cause::TokenOnSessionBus,
                },
                Harness::Claude | Harness::Codex | Harness::Pi => host_cause,
            };
            assert_eq!(answer(Host::Other, h), expected, "{h}");
            assert_eq!(
                confinement(Host::Other, h, &grants("/w/tree"))
                    .unwrap()
                    .answer(),
                expected,
                "{h}"
            );
        }
        assert_eq!(probe(Host::Other, None).unwrap(), host_cause);
        assert_eq!(
            serde_json::to_value(host_cause).unwrap(),
            serde_json::json!({"state": "unconfined", "cause": "macos-profile-unbuilt"})
        );
    }

    #[test]
    fn a_relative_grant_is_refused() {
        assert!(matches!(
            confinement(Host::Linux, Harness::Claude, &grants("work/tree")),
            Err(Error::Refused {
                key: "grant-relative",
                ..
            })
        ));
    }
}
