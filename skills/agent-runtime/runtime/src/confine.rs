//! The confinement a worker's harness runs under: the paths its launch
//! grants, the per-harness answer whether it can run confined at all, the
//! wrapper's words that hold the harness and everything it starts, and the
//! probe that tells a host without the mechanism.
//!
//! On Linux `bwrap` starts with an empty root, mounts named system and
//! launch inputs and keeps the home mount read-only. The same mount view
//! applies to the harness and its children.

use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::harness::Harness;
use crate::trust::LANE_HOMES;

/// Set to `1` inside the wrapper, so a program the harness runs knows its
/// writes outside the grants are refused and takes no route that leaves
/// the tree.
pub const CONFINED_VAR: &str = "AGENT_RUNTIME_CONFINED";

/// First-start refusal whose receipt can release a Herdr launch reservation.
pub const HERDR_SOCKET_DIRECTORY_UNSAFE: &str = "hc-socket-directory-unsafe";

/// The local wrapper leaves the user manager's socket outside its view.
pub fn confined() -> bool {
    std::env::var_os(CONFINED_VAR).is_some_and(|value| value == "1")
}

/// Names the grants file inside the wrapper.
pub const GRANTS_VAR: &str = "AGENT_RUNTIME_GRANTS";
const GRANTS_IN_VIEW: &str = "/tmp/agent-runtime-grants.json";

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

/// The program that joins a closed network to the computer's, found on the
/// pane's `PATH`; the package that ships it is `passt`.
pub const NETWORK: &str = "pasta";

/// The pane's PATH before the launch applies the worker's environment.
/// The closed-network helper uses it for host tools and drops it for the worker.
pub(crate) const NETWORK_HOST_PATH: &str = "AGENT_RUNTIME_NETWORK_HOST_PATH";

/// Where Bubblewrap reads the closed network's resolver file. Descriptor 3
/// carries the options file of a tmux line.
const RESOLVER_FD: i32 = 4;

/// The pane observer needs the foreground group and its host PIDs. The
/// worker gets a user namespace and can create its own nested namespaces.
const BASE: [&str; 8] = [
    "--unshare-user",
    "--die-with-parent",
    "--dev",
    "/dev",
    "--proc",
    "/proc",
    "--tmpfs",
    "/tmp",
];

const RESOLVER_FILE: &str = "/etc/resolv.conf";

const SYSTEM_PATHS: &[&str] = &[
    "/usr",
    "/etc",
    RESOLVER_FILE,
    "/opt",
    "/nix",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/libexec",
    "/sys",
    "/run/systemd/resolve/stub-resolv.conf",
    "/run/systemd/resolve/resolv.conf",
    "/run/NetworkManager/resolv.conf",
    "/run/resolvconf/resolv.conf",
];

/// Paths that already have a system view or belong to the wrapper itself.
pub fn reserved_local_path(path: &Path) -> bool {
    path.parent().is_none_or(|parent| parent == Path::new("/"))
        || SYSTEM_PATHS.iter().any(|system| path.starts_with(system))
        || ["/dev", "/proc", "/run", "/tmp"]
            .iter()
            .any(|reserved| path.starts_with(reserved))
}

/// The X server's socket folder, under the private `/tmp` and bound back
/// for a desktop grant.
const X11_SOCKETS: &str = "/tmp/.X11-unix";

/// The name a desktop bind falls back to where the window holds no
/// `WAYLAND_DISPLAY`: no such socket stands, so `--bind-try` skips it,
/// where an empty name would bind the whole runtime folder back.
const NO_DISPLAY: &str = ".agent-runtime-no-display";

/// How long the probe's trial run may take before it reads as refused.
const TRIAL: Duration = Duration::from_secs(30);

/// The installed launcher and the worker's base view.
pub struct WorkerView<'a> {
    pub bwrap: &'a Path,
    pub image: &'a Path,
    pub checkout: &'a Path,
}

/// The worker's environment without a grant.
const WORKER_ENVIRONMENT: [(&str, &str); 4] = [
    ("HOME", "/tmp"),
    ("PATH", "/usr/local/bin:/usr/bin:/bin"),
    ("XDG_RUNTIME_DIR", "/run"),
    (CONFINED_VAR, "1"),
];

/// The grant lane-host-worker checked and passes with its qualified
/// network route: host directories to bind, private directories, entries
/// ahead of the base `PATH` and the variables that name them. The runtime
/// applies it whole; the in-view gate holds what bubblewrap mounted to the
/// identities it pins.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerGrant {
    mounts: Vec<WorkerSource>,
    directories: Vec<String>,
    path: Vec<String>,
    environment: Vec<(String, String)>,
    #[serde(default)]
    seat: Option<WorkerSeatGrant>,
}

/// A granted native config directory: the runtime names it to the harness
/// by the variable it keeps for that harness, so the caller holds no copy
/// of that table.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerSeatGrant {
    harness: Harness,
    point: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerSource {
    source: PathBuf,
    point: String,
    object: WorkerObject,
    writable: bool,
}

impl std::str::FromStr for WorkerGrant {
    type Err = Error;

    fn from_str(json: &str) -> Result<Self> {
        serde_json::from_str(json).map_err(|_| worker_network_refusal("grant-contract"))
    }
}

impl WorkerGrant {
    /// Bind the granted directories. The host source paths stay outside
    /// the description the gate carries into the view.
    fn bind(&self, args: &mut Vec<OsString>) -> GrantedView {
        for mount in &self.mounts {
            let bind = if mount.writable {
                "--bind"
            } else {
                "--ro-bind"
            };
            args.extend([
                bind.into(),
                mount.source.clone().into(),
                mount.point.clone().into(),
            ]);
        }
        for directory in &self.directories {
            args.extend(["--dir".into(), directory.into()]);
        }
        GrantedView {
            mounts: self
                .mounts
                .iter()
                .map(|mount| WorkerMount {
                    point: mount.point.clone(),
                    object: mount.object,
                    writable: mount.writable,
                })
                .collect(),
            path: self.path.clone(),
            environment: self
                .environment
                .iter()
                .cloned()
                .chain(
                    self.seat
                        .iter()
                        .map(|seat| (seat.harness.home_var().to_owned(), seat.point.clone())),
                )
                .collect(),
        }
    }
}

/// What a grant adds to the base view, as the view builder applies it and
/// the in-view gate checks it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GrantedView {
    mounts: Vec<WorkerMount>,
    path: Vec<String>,
    environment: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkerMount {
    point: String,
    object: WorkerObject,
    writable: bool,
}

impl GrantedView {
    fn is_empty(&self) -> bool {
        self.mounts.is_empty() && self.path.is_empty() && self.environment.is_empty()
    }

    /// The complete workload environment: the base, its `PATH` behind the
    /// granted entries, then each granted variable.
    fn environment(&self) -> Vec<(String, String)> {
        WORKER_ENVIRONMENT
            .iter()
            .map(|(name, value)| {
                let value = match (*name, self.path.is_empty()) {
                    ("PATH", false) => format!("{}:{value}", self.path.join(":")),
                    _ => (*value).to_owned(),
                };
                ((*name).to_owned(), value)
            })
            .chain(self.environment.iter().cloned())
            .collect()
    }
}

impl WorkerView<'_> {
    /// Build an isolated workload before the existing group owner records
    /// and executes it. The recorded provider root never enters the view.
    pub fn command(&self, record: &Path, argv: &[OsString]) -> Result<Vec<OsString>> {
        self.build(record, argv, None).map(|(args, _)| args)
    }

    fn build(
        &self,
        record: &Path,
        argv: &[OsString],
        grant: Option<&WorkerGrant>,
    ) -> Result<(Vec<OsString>, GrantedView)> {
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
        let granted = grant.map_or_else(GrantedView::default, |grant| grant.bind(&mut args));
        args.extend(["--chdir", "/workspace"].map(OsString::from));
        for (name, value) in granted.environment() {
            args.extend(["--setenv".into(), name.into(), value.into()]);
        }
        args.push("--".into());
        args.extend_from_slice(argv);
        Ok((args, granted))
    }
}

/// Enrollment inputs from lane-host-worker. Paths and descriptors belong
/// to the same privileged launch, before any assignment command can run.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    not(target_os = "linux"),
    expect(
        dead_code,
        reason = "the non-Linux launch refuses before consuming the Linux contract"
    )
)]
pub struct WorkerNetwork {
    binding: WorkerNetworkBinding,
    net_fd: i32,
    user_fd: i32,
    proof_fd: i32,
    proof_object: WorkerObject,
    release_fd: i32,
    gate_program: PathBuf,
    release_deadline_ns: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkerNetworkBinding {
    assignment: String,
    policy: String,
    launcher: String,
    image: String,
    worker_uid: u32,
    worker_gid: u32,
    transport_uid: u32,
    transport_gid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
struct WorkerObject {
    dev: u64,
    ino: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
struct WorkerPipe {
    fd: i32,
    object: WorkerObject,
}

/// Internal handoff to the existing runtime executable in the image.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerGate {
    binding: WorkerNetworkBinding,
    netns: WorkerObject,
    userns: WorkerObject,
    outer_ns: [WorkerObject; 4],
    image_root: WorkerObject,
    checkout: WorkerObject,
    streams: [WorkerObject; 3],
    proof: WorkerPipe,
    release: WorkerPipe,
    release_deadline_ns: u64,
    #[serde(default, skip_serializing_if = "GrantedView::is_empty")]
    grant: GrantedView,
}

impl std::str::FromStr for WorkerNetwork {
    type Err = Error;

    fn from_str(json: &str) -> Result<Self> {
        serde_json::from_str(json).map_err(|_| worker_network_refusal("contract"))
    }
}

fn worker_network_refusal(cause: &'static str) -> Error {
    Error::refused("worker-network-unavailable", &[("cause", cause)])
}

#[cfg(not(target_os = "linux"))]
impl WorkerView<'_> {
    pub fn network_command(
        &self,
        _record: &Path,
        _argv: &[OsString],
        _network: &WorkerNetwork,
        _grant: Option<&WorkerGrant>,
    ) -> Result<(Vec<OsString>, [std::fs::File; 2])> {
        Err(unavailable("worker-linux-required", None))
    }
}

#[cfg(not(target_os = "linux"))]
impl WorkerNetwork {
    pub fn report_refusal(&self, _error: &Error) {}
}

#[cfg(not(target_os = "linux"))]
impl WorkerGate {
    pub fn enter(_contract: &str, _argv: &[OsString]) -> Error {
        unavailable("worker-linux-required", None)
    }
}

#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "inspect and carry Linux file and namespace descriptors"
)]
mod worker_network {
    use super::{
        GrantedView, WorkerGate, WorkerGrant, WorkerMount, WorkerNetwork, WorkerObject, WorkerPipe,
        WorkerView, worker_close_on_exec, worker_network_refusal as refuse,
    };
    use crate::error::{Error, Result};
    use std::collections::BTreeSet;
    use std::ffi::{OsString, c_int};
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    use std::path::{Component, Path, PathBuf};
    use std::time::{Duration, Instant};

    const OTHER_NAMESPACES: [&str; 4] = ["user", "pid", "ipc", "mnt"];
    const RELEASE: &[u8] = b"worker-network-release-v1\n";

    fn object(entry: &Metadata) -> WorkerObject {
        WorkerObject {
            dev: entry.dev(),
            ino: entry.ino(),
        }
    }

    fn path_object(path: impl AsRef<Path>) -> Result<WorkerObject> {
        fs::metadata(path)
            .map(|entry| object(&entry))
            .map_err(|_| refuse("view-identity"))
    }

    fn namespaces() -> Result<[WorkerObject; 4]> {
        let [user, pid, ipc, mnt] =
            OTHER_NAMESPACES.map(|name| path_object(format!("/proc/self/ns/{name}")));
        Ok([user?, pid?, ipc?, mnt?])
    }

    fn fd_path(fd: i32) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{fd}"))
    }

    fn duplicate(fd: i32) -> Result<File> {
        if fd <= 2 {
            return Err(refuse("contract-descriptor"));
        }
        // SAFETY: fcntl takes scalar arguments and creates a new owned fd.
        let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if copy < 0 {
            return Err(refuse("contract-descriptor"));
        }
        // SAFETY: successful F_DUPFD_CLOEXEC returned a live, uniquely owned fd.
        Ok(unsafe { File::from_raw_fd(copy) })
    }

    fn flags(fd: i32) -> io::Result<i32> {
        // SAFETY: F_GETFL takes scalar arguments and fails for a closed fd.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags)
    }

    fn pipe(fd: i32, mode: i32) -> Result<WorkerObject> {
        let entry = fs::metadata(fd_path(fd)).map_err(|_| refuse("pipe"))?;
        let target = fs::read_link(fd_path(fd)).map_err(|_| refuse("pipe"))?;
        if !entry.file_type().is_fifo()
            || target.as_os_str() != OsString::from(format!("pipe:[{}]", entry.ino()))
            || flags(fd).map_err(|_| refuse("pipe"))? & libc::O_ACCMODE != mode
        {
            return Err(refuse("pipe"));
        }
        Ok(object(&entry))
    }

    fn proof_writer(fd: i32, expected: WorkerObject) -> Result<File> {
        let proof = duplicate(fd)?;
        let fd = proof.as_raw_fd();
        let actual = pipe(fd, libc::O_WRONLY)?;
        if expected != actual {
            return Err(refuse("proof-pipe"));
        }
        for stream in 0..=2 {
            if path_object(fd_path(stream))? == actual {
                return Err(refuse("proof-pipe"));
            }
        }
        let flags = flags(fd).map_err(|_| refuse("proof-pipe"))?;
        // SAFETY: proof owns the duplicate and F_SETFL takes scalar arguments.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(refuse("proof-pipe"));
        }
        Ok(proof)
    }

    fn report_refusal(fd: i32, expected: WorkerObject, error: &Error) {
        let Ok(mut proof) = proof_writer(fd, expected) else {
            return;
        };
        let mut cause = None;
        if let Error::Refused { fields, .. } = error {
            cause = fields
                .iter()
                .find(|(name, _)| *name == "cause")
                .map(|(_, value)| value.clone())
                .filter(|value| {
                    value.len() <= 64
                        && value
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphabetic)
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                });
        }
        if let Error::Io { source, .. } = error {
            cause = source.raw_os_error().map(|errno| format!("errno-{errno}"));
        }
        let frame = serde_json::json!({
            "protocol": "worker-view-refusal-v1",
            "refusal": {"key": error.key(), "cause": cause}
        });
        if let Ok(mut line) = serde_json::to_vec(&frame)
            && line.len() < libc::PIPE_BUF
        {
            line.push(b'\n');
            let _ = proof.write_all(&line);
        }
    }

    impl WorkerNetwork {
        /// The provider reads this even when lead could not enter Bubblewrap.
        pub fn report_refusal(&self, error: &Error) {
            report_refusal(self.proof_fd, self.proof_object, error);
        }
    }

    fn stream(fd: i32, mode: i32) -> Result<WorkerObject> {
        let entry = fs::metadata(fd_path(fd)).map_err(|_| refuse("stream"))?;
        if entry.file_type().is_char_device() && entry.rdev() == libc::makedev(1, 3) {
            let access =
                flags(fd).map_err(|_| refuse("stream"))? & (libc::O_PATH | libc::O_ACCMODE);
            if access == mode || access == libc::O_RDWR {
                return Ok(object(&entry));
            }
        }
        pipe(fd, mode).map_err(|_| refuse("stream"))
    }

    fn streams() -> Result<[WorkerObject; 3]> {
        Ok([
            stream(0, libc::O_RDONLY)?,
            stream(1, libc::O_WRONLY)?,
            stream(2, libc::O_WRONLY)?,
        ])
    }

    fn namespace_object(file: &File, kind: c_int) -> Result<WorkerObject> {
        // SAFETY: NS_GET_NSTYPE (linux/nsfs.h) reads the type of the live fd.
        if unsafe { libc::ioctl(file.as_raw_fd(), 0xB703) } != kind {
            return Err(refuse("namespace-type"));
        }
        file.metadata()
            .map(|entry| object(&entry))
            .map_err(|_| refuse("namespace-identity"))
    }

    fn owning_namespace(net: &File) -> Result<File> {
        // SAFETY: NS_GET_USERNS takes no pointer and returns a new owned fd.
        let fd = unsafe { libc::ioctl(net.as_raw_fd(), 0xB701) };
        if fd < 0 {
            return Err(refuse("namespace-owner"));
        }
        // SAFETY: successful NS_GET_USERNS returned a live, uniquely owned fd.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    impl WorkerView<'_> {
        /// Only lane-host-worker supplies this contract, after joining the
        /// pinned network. Retain its gate pipe copies through group lead.
        pub fn network_command(
            &self,
            record: &Path,
            argv: &[OsString],
            network: &WorkerNetwork,
            grant: Option<&WorkerGrant>,
        ) -> Result<(Vec<OsString>, [File; 2])> {
            let (mut args, grant) = self.build(record, &[], grant)?;
            let WorkerNetwork {
                binding,
                net_fd,
                user_fd,
                proof_fd,
                proof_object,
                release_fd,
                gate_program,
                release_deadline_ns,
            } = network;
            // SAFETY: UID/GID reads take no arguments and touch no caller memory.
            let (uid, euid, gid, egid) = unsafe {
                (
                    libc::getuid(),
                    libc::geteuid(),
                    libc::getgid(),
                    libc::getegid(),
                )
            };
            if uid == 0
                || gid == 0
                || (uid, gid) != (euid, egid)
                || (uid, gid) != (binding.worker_uid, binding.worker_gid)
                || binding.transport_uid == 0
                || binding.transport_gid == 0
                || binding.transport_uid == uid
                || binding.transport_gid == gid
            {
                return Err(refuse("worker-credentials"));
            }
            let net = duplicate(*net_fd)?;
            let user = duplicate(*user_fd)?;
            let netns = namespace_object(&net, libc::CLONE_NEWNET)?;
            let userns = namespace_object(&user, libc::CLONE_NEWUSER)?;
            if path_object("/proc/self/ns/net")? != netns
                || namespace_object(&owning_namespace(&net)?, libc::CLONE_NEWUSER)? != userns
            {
                return Err(refuse("namespace-identity"));
            }

            let relative = gate_program
                .strip_prefix("/")
                .map_err(|_| refuse("gate-program"))?;
            let host_gate = self.image.join(relative);
            if !matches!(relative.components().next(), Some(Component::Normal(root))
                if !["workspace", "dev", "proc", "run", "tmp"].iter().any(|name| root == *name))
                || !relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
                || host_gate.canonicalize().ok().as_deref() != Some(host_gate.as_path())
                || !super::executable(&host_gate)
            {
                return Err(refuse("gate-program"));
            }

            let proof = proof_writer(*proof_fd, *proof_object)?;
            let release = duplicate(*release_fd)?;
            let gate = WorkerGate {
                binding: binding.clone(),
                netns,
                userns,
                outer_ns: namespaces()?,
                image_root: path_object(self.image)?,
                checkout: path_object(self.checkout)?,
                streams: streams()?,
                proof: WorkerPipe {
                    fd: proof.as_raw_fd(),
                    object: *proof_object,
                },
                release: WorkerPipe {
                    fd: release.as_raw_fd(),
                    object: pipe(release.as_raw_fd(), libc::O_RDONLY)?,
                },
                release_deadline_ns: *release_deadline_ns,
                grant,
            };
            gate.check_pipes()?;
            let contract = serde_json::to_string(&gate).map_err(|_| refuse("gate-contract"))?;
            worker_close_on_exec()?;
            for fd in [gate.proof.fd, gate.release.fd] {
                // SAFETY: the matching File owns fd until group lead completes.
                if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
                    return Err(refuse("gate-descriptors"));
                }
            }
            // The joined network replaces only the disconnected network option.
            args.retain(|word| word != "--unshare-net");
            args.extend([
                gate_program.as_os_str().to_owned(),
                "process".into(),
                "worker-gate".into(),
                contract.into(),
                "--".into(),
            ]);
            args.extend_from_slice(argv);
            Ok((args, [proof, release]))
        }
    }

    const DEVICES: [(&str, u32, u32); 7] = [
        ("/dev/null", 1, 3),
        ("/dev/zero", 1, 5),
        ("/dev/full", 1, 7),
        ("/dev/random", 1, 8),
        ("/dev/urandom", 1, 9),
        ("/dev/tty", 5, 0),
        ("/dev/pts/ptmx", 5, 2),
    ];

    // Bubblewrap's --dev and --proc create these subordinate mounts, as
    // specified by v0.9.0 bubblewrap.c setup_newroot. Any other mount in
    // the recursive binds, a grant's included, would extend the worker's
    // enrolled view.
    fn mount_layout(table: &[u8], granted: &[WorkerMount]) -> Result<()> {
        let expected: [&[u8]; 7] = [
            b"/",
            b"/workspace",
            b"/dev",
            b"/dev/pts",
            b"/proc",
            b"/run",
            b"/tmp",
        ];
        let mut seen = BTreeSet::new();
        for line in table
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let fields: Vec<_> = line.split(|byte| *byte == b' ').collect();
            let Some(separator) = fields.iter().position(|field| *field == b"-") else {
                return Err(refuse("mount-table"));
            };
            if separator < 6 || fields.len() != separator + 4 {
                return Err(refuse("mount-table"));
            }
            let [device, root, point, options] = [fields[2], fields[3], fields[4], fields[5]];
            let kind = fields[separator + 1];
            let option = |name: &[u8]| {
                options
                    .split(|byte| *byte == b',')
                    .any(|value| value == name)
            };
            let access = granted
                .iter()
                .find(|mount| mount.point.as_bytes() == point)
                .map(|mount| if mount.writable { b"rw" } else { b"ro" });
            let allowed = match point {
                _ if access.is_some() => access.is_some_and(|access| option(access)),
                b"/" => option(b"ro"),
                b"/workspace" => option(b"rw"),
                b"/dev" | b"/run" | b"/tmp" => kind == b"tmpfs" && root == b"/",
                b"/dev/pts" => kind == b"devpts" && root == b"/",
                b"/proc" => kind == b"proc" && root == b"/",
                b"/proc/sys" | b"/proc/sysrq-trigger" | b"/proc/irq" | b"/proc/bus" => {
                    kind == b"proc"
                        && option(b"ro")
                        && root == &point[b"/proc".len()..]
                        && table.split(|byte| *byte == b'\n').any(|row| {
                            let mut fields = row.split(|byte| *byte == b' ');
                            fields.nth(2) == Some(device) && fields.nth(1) == Some(b"/proc")
                        })
                }
                _ => DEVICES[..6]
                    .iter()
                    .any(|(path, _, _)| point == path.as_bytes()),
            };
            if !allowed || !seen.insert(point) {
                return Err(refuse("mount-layout"));
            }
        }
        if !expected
            .into_iter()
            .chain(granted.iter().map(|mount| mount.point.as_bytes()))
            .all(|point| seen.contains(point))
        {
            return Err(refuse("mount-layout"));
        }
        Ok(())
    }

    fn inspect_tree(path: &Path) -> Result<()> {
        let root = open_entry(path)?;
        let mut directories = vec![(path.to_path_buf(), directory_entries(&root)?, root)];
        while let Some((directory, entries, _pinned)) = directories.last_mut() {
            let Some(entry) = entries.next() else {
                directories.pop();
                continue;
            };
            let entry = entry.map_err(|_| refuse("file-inventory"))?;
            let name = entry.file_name();
            let logical = directory.join(&name);
            if directory == Path::new("/")
                && ["/proc", "/workspace", "/dev", "/run", "/tmp"]
                    .iter()
                    .any(|skip| logical == Path::new(skip))
            {
                continue;
            }
            // Access the entry relative to the pinned directory and do not
            // follow its final component, even if it changes during the walk.
            let file = open_entry(&entry.path())?;
            let metadata = file.metadata().map_err(|_| refuse("file-inventory"))?;
            let kind = metadata.file_type();
            if kind.is_dir() {
                directories.push((logical, directory_entries(&file)?, file));
            } else if !(kind.is_file()
                || kind.is_symlink()
                || kind.is_char_device()
                    && DEVICES.iter().any(|(path, major, minor)| {
                        logical == Path::new(path)
                            && metadata.rdev() == libc::makedev(*major, *minor)
                    }))
            {
                return Err(refuse("special-file"));
            }
        }
        Ok(())
    }

    fn open_entry(path: &Path) -> Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| refuse("file-inventory"))
    }

    fn directory_entries(file: &File) -> Result<fs::ReadDir> {
        fs::read_dir(fd_path(file.as_raw_fd())).map_err(|_| refuse("file-inventory"))
    }

    fn descriptor_layout(allowed: [i32; 2]) -> Result<()> {
        let mut fds = Vec::new();
        for entry in fs::read_dir("/proc/self/fd").map_err(|_| refuse("descriptor-inventory"))? {
            let entry = entry.map_err(|_| refuse("descriptor-inventory"))?;
            let fd = entry
                .file_name()
                .to_str()
                .and_then(|text| text.parse::<i32>().ok())
                .ok_or_else(|| refuse("descriptor-inventory"))?;
            if fd > 2 && !allowed.contains(&fd) {
                fds.push(fd);
            }
        }
        for fd in fds {
            // The read_dir descriptor is already closed. Everything else
            // still present here would cross the workload boundary.
            if !flags(fd).is_err_and(|error| error.raw_os_error() == Some(libc::EBADF)) {
                return Err(refuse("inherited-descriptor"));
            }
        }
        Ok(())
    }

    fn environment(grant: &GrantedView) -> Result<()> {
        let expected = grant.environment();
        let pwd = std::env::var_os("PWD");
        if std::env::vars_os().count() != expected.len() + usize::from(pwd.is_some())
            || pwd.is_some_and(|value| value != "/workspace")
            || expected
                .iter()
                .any(|(name, value)| std::env::var_os(name).as_deref() != Some(value.as_ref()))
            || std::env::current_dir().ok().as_deref() != Some(Path::new("/workspace"))
        {
            return Err(refuse("environment"));
        }
        let run = fs::symlink_metadata("/run").map_err(|_| refuse("private-runtime"))?;
        // SAFETY: geteuid takes no arguments and touches no caller memory.
        if !run.is_dir() || run.uid() != unsafe { libc::geteuid() } || run.mode() & 0o777 != 0o700 {
            return Err(refuse("private-runtime"));
        }
        Ok(())
    }

    fn safe_exec_credentials() -> Result<()> {
        let status =
            fs::read_to_string("/proc/self/status").map_err(|_| refuse("worker-credentials"))?;
        for (field, expected) in [
            ("CapInh:", "0000000000000000"),
            ("CapPrm:", "0000000000000000"),
            ("CapEff:", "0000000000000000"),
            ("CapAmb:", "0000000000000000"),
            ("NoNewPrivs:", "1"),
        ] {
            if !status.lines().any(|line| {
                line.strip_prefix(field)
                    .is_some_and(|value| value.trim() == expected)
            }) {
                return Err(refuse("worker-credentials"));
            }
        }
        Ok(())
    }

    fn checked_unix_inventory() -> Result<()> {
        let table = fs::read_to_string("/proc/net/unix").map_err(|_| refuse("unix-sockets"))?;
        let mut rows = table.lines();
        if !rows.next().is_some_and(|line| {
            line.split_whitespace().eq([
                "Num", "RefCount", "Protocol", "Flags", "Type", "St", "Inode", "Path",
            ])
        }) || rows.next().is_some()
        {
            return Err(refuse("unix-sockets"));
        }
        Ok(())
    }

    fn wait_release(mut pipe: &File, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut record = [0; RELEASE.len() + 1];
        let mut filled = 0;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(refuse("release-timeout"));
            }
            let mut reader = libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = i32::try_from(remaining.as_millis().max(1)).unwrap_or(i32::MAX);
            // SAFETY: reader is initialized and uniquely borrowed and poll
            // only writes its revents field for this one descriptor.
            let polled = unsafe { libc::poll(&mut reader, 1, millis) };
            if polled < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if polled <= 0 || reader.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(refuse(if polled == 0 {
                    "release-timeout"
                } else {
                    "release"
                }));
            }
            match pipe.read(&mut record[filled..]) {
                Ok(0) if &record[..filled] == RELEASE => return Ok(()),
                Ok(0) => return Err(refuse("release")),
                Ok(count) => {
                    filled += count;
                    if !RELEASE.starts_with(&record[..filled]) {
                        return Err(refuse("release"));
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err(refuse("release")),
            }
        }
    }

    fn monotonic_ns() -> Result<u64> {
        let mut reading = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: reading is aligned, initialized and exclusively borrowed
        // for clock_gettime to fill with the current monotonic clock reading.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut reading) } != 0 {
            return Err(refuse("release-clock"));
        }
        let duration = Duration::new(
            u64::try_from(reading.tv_sec).map_err(|_| refuse("release-clock"))?,
            u32::try_from(reading.tv_nsec).map_err(|_| refuse("release-clock"))?,
        );
        u64::try_from(duration.as_nanos()).map_err(|_| refuse("release-clock"))
    }

    impl WorkerGate {
        fn check_pipes(&self) -> Result<()> {
            if self.proof.fd <= 2
                || self.release.fd <= 2
                || self.proof.object == self.release.object
                || self.streams.contains(&self.proof.object)
                || self.streams.contains(&self.release.object)
                || pipe(self.proof.fd, libc::O_WRONLY)? != self.proof.object
                || pipe(self.release.fd, libc::O_RDONLY)? != self.release.object
            {
                return Err(refuse("gate-descriptors"));
            }
            Ok(())
        }

        fn checked_view(&self) -> Result<()> {
            let actual = namespaces()?;
            if path_object("/proc/self/ns/net")? != self.netns
                || actual[0] == self.userns
                || actual
                    .iter()
                    .zip(self.outer_ns)
                    .any(|(inside, outside)| *inside == outside)
                || path_object("/")? != self.image_root
                || path_object("/workspace")? != self.checkout
            {
                return Err(refuse("view-identity"));
            }
            mount_layout(
                &fs::read("/proc/self/mountinfo").map_err(|_| refuse("mount-table"))?,
                &self.grant.mounts,
            )?;
            for mount in &self.grant.mounts {
                if path_object(&mount.point)? != mount.object {
                    return Err(refuse("view-identity"));
                }
            }
            for path in ["/", "/workspace", "/dev", "/run", "/tmp"] {
                inspect_tree(Path::new(path))?;
            }
            environment(&self.grant)?;
            safe_exec_credentials()?;
            checked_unix_inventory()?;
            if streams()? != self.streams {
                return Err(refuse("stream-identity"));
            }
            descriptor_layout([self.proof.fd, self.release.fd])?;
            self.check_pipes()
        }

        fn hold(&self) -> Result<()> {
            self.checked_view()?;
            // Bubblewrap leaves the host's time namespace in place. The
            // root launcher and gate use one CLOCK_MONOTONIC deadline.
            if monotonic_ns()? >= self.release_deadline_ns {
                return Err(refuse("release-timeout"));
            }
            worker_close_on_exec()?;
            let mut proof = proof_writer(self.proof.fd, self.proof.object)?;
            let release = duplicate(self.release.fd)?;
            let mut record = serde_json::to_value(&self.binding).map_err(|_| refuse("proof"))?;
            record["protocol"] = "worker-view-proof-v1".into();
            record["netns"] = serde_json::to_value(self.netns).map_err(|_| refuse("proof"))?;
            record["userns"] = serde_json::to_value(self.userns).map_err(|_| refuse("proof"))?;
            for check in ["mounts", "sockets", "descriptors", "environment"] {
                record[check] = true.into();
            }
            let mut line = serde_json::to_vec(&record).map_err(|_| refuse("proof"))?;
            line.push(b'\n');
            if line.len() > libc::PIPE_BUF {
                return Err(refuse("proof"));
            }
            proof.write_all(&line).map_err(|_| refuse("proof-pipe"))?;
            wait_release(
                &release,
                Duration::from_nanos(self.release_deadline_ns.saturating_sub(monotonic_ns()?)),
            )?;
            // The transport starts while the workload is held. Recheck the
            // worker view after closing the copies. Exec closes the originals.
            drop(proof);
            drop(release);
            self.checked_view()
        }

        fn exec_workload(&self, argv: &[OsString]) -> Error {
            let Some((program, args)) = argv.split_first() else {
                return refuse("gate-command");
            };
            if let Err(error) = self.hold() {
                return error;
            }
            Error::io(
                "exec worker workload",
                Path::new(program),
                crate::host::exec(program, args, false),
            )
        }

        /// Enter the workload only on the launcher's explicit release.
        fn exec(self, argv: &[OsString]) -> Error {
            let error = self.exec_workload(argv);
            report_refusal(self.proof.fd, self.proof.object, &error);
            error
        }

        /// A contract this gate cannot read comes from a host runtime newer
        /// than the image. Its refusal still reaches the proof pipe, so the
        /// host names the mismatch rather than an unconfirmed view.
        pub fn enter(contract: &str, argv: &[OsString]) -> Error {
            /// Every contract version has carried `proof` in this shape.
            #[derive(serde::Deserialize)]
            struct Proof {
                proof: WorkerPipe,
            }

            match serde_json::from_str::<Self>(contract) {
                Ok(gate) => gate.exec(argv),
                Err(_) => {
                    let error = refuse("gate-contract");
                    if let Ok(Proof { proof }) = serde_json::from_str(contract) {
                        report_refusal(proof.fd, proof.object, &error);
                    }
                    error
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{
            RELEASE, WorkerMount, WorkerObject, descriptor_layout, inspect_tree, mount_layout,
            pipe, proof_writer, report_refusal, wait_release,
        };
        use crate::error::Error;
        use std::fs::{self, File};
        use std::io::{self, Read, Write};
        use std::os::fd::{AsRawFd, OwnedFd};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        #[test]
        fn a_refusal_carries_only_the_key_and_bounded_cause_on_its_pipe() {
            for (cause, expected) in [
                ("special-file", Some("special-file")),
                ("private operating system detail", None),
            ] {
                let (mut read, write) = io::pipe().unwrap();
                let fd = write.as_raw_fd();
                let identity = pipe(fd, libc::O_WRONLY).unwrap();
                report_refusal(
                    fd,
                    identity,
                    &Error::refused("worker-network-unavailable", &[("cause", cause)]),
                );
                drop(write);
                let mut text = String::new();
                read.read_to_string(&mut text).unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&text).unwrap(),
                    serde_json::json!({
                        "protocol": "worker-view-refusal-v1",
                        "refusal": {"key": "worker-network-unavailable", "cause": expected}
                    }),
                );
            }
        }

        #[test]
        fn a_replaced_or_non_write_proof_endpoint_is_refused() {
            let (read, write) = io::pipe().unwrap();
            let (_other_read, other_write) = io::pipe().unwrap();
            let expected = pipe(write.as_raw_fd(), libc::O_WRONLY).unwrap();
            assert!(proof_writer(other_write.as_raw_fd(), expected).is_err());
            assert!(proof_writer(read.as_raw_fd(), expected).is_err());
        }

        #[test]
        fn only_an_explicit_complete_release_unblocks_the_gate() {
            for (bytes, accepted) in [
                (&[][..], false),
                (&RELEASE[..RELEASE.len() - 1], false),
                (b"worker-network-release-v2\n", false),
                (b"worker-network-release-v1\nextra", false),
                (RELEASE, true),
            ] {
                let (read, mut write) = io::pipe().unwrap();
                write.write_all(bytes).unwrap();
                drop(write);
                let read = File::from(OwnedFd::from(read));
                assert_eq!(
                    wait_release(&read, Duration::from_secs(1)).is_ok(),
                    accepted,
                    "{bytes:?}"
                );
            }
            let (read, _unreleased) = io::pipe().unwrap();
            let read = File::from(OwnedFd::from(read));
            assert!(matches!(
                wait_release(&read, Duration::ZERO),
                Err(Error::Refused { key: "worker-network-unavailable", fields })
                    if fields.iter().any(|(key, value)| *key == "cause" && value == "release-timeout")
            ));
        }

        #[test]
        fn visible_socket_is_refused_and_symlinks_are_not_followed() {
            let view = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let hidden_socket = outside.path().join("socket");
            let _hidden = UnixListener::bind(&hidden_socket).unwrap();
            std::os::unix::fs::symlink(outside.path(), view.path().join("link")).unwrap();
            inspect_tree(view.path()).unwrap();
            let visible_socket = view.path().join("socket");
            let _visible = UnixListener::bind(&visible_socket).unwrap();
            assert!(matches!(
                inspect_tree(view.path()),
                Err(Error::Refused { key: "worker-network-unavailable", fields })
                    if fields.iter().any(|(key, value)| *key == "cause" && value == "special-file")
            ));
        }

        #[test]
        fn inherited_socket_descriptor_is_refused() {
            let socket = std::os::unix::net::UnixStream::pair().unwrap();
            assert!(socket.0.as_raw_fd() > 2);
            assert!(matches!(
                descriptor_layout([-1, -1]),
                Err(Error::Refused { key: "worker-network-unavailable", fields })
                    if fields.iter().any(|(key, value)| *key == "cause" && value == "inherited-descriptor")
            ));
        }

        #[test]
        fn additional_mounts_are_refused_even_under_a_valid_checkout_mount() {
            let normal = b"10 0 8:1 /image / ro - ext4 /dev/mock rw\n\
11 10 8:1 /tree /workspace rw - ext4 /dev/mock rw\n\
12 10 0:1 / /dev rw - tmpfs tmpfs rw\n\
13 12 0:2 / /dev/pts rw - devpts devpts rw\n\
14 10 0:3 / /proc rw - proc proc rw\n\
15 14 0:3 /sys /proc/sys ro - proc proc rw\n\
16 10 0:4 / /tmp rw - tmpfs tmpfs rw\n\
17 10 0:5 / /run rw - tmpfs tmpfs rw\n";
            mount_layout(normal, &[]).unwrap();
            let mut planted = normal.to_vec();
            planted.extend_from_slice(b"18 11 8:1 /run /workspace/hidden rw - ext4 /dev/mock rw\n");
            assert!(mount_layout(&planted, &[]).is_err());
            assert!(mount_layout(&fs::read("/proc/self/mountinfo").unwrap(), &[]).is_err());
        }

        #[test]
        fn only_the_granted_mounts_with_their_granted_access_are_admitted() {
            let base = "10 0 8:1 /image / ro - ext4 /dev/mock rw\n\
11 10 8:1 /tree /workspace rw - ext4 /dev/mock rw\n\
12 10 0:1 / /dev rw - tmpfs tmpfs rw\n\
13 12 0:2 / /dev/pts rw - devpts devpts rw\n\
14 10 0:3 / /proc rw - proc proc rw\n\
16 10 0:4 / /tmp rw - tmpfs tmpfs rw\n\
17 10 0:5 / /run rw - tmpfs tmpfs rw\n";
            let fleet_ro = "18 17 8:1 /fleet /run/kendex-fleet ro,nosuid - ext4 /dev/mock rw\n";
            let fleet_rw = "18 17 8:1 /fleet /run/kendex-fleet rw,nosuid - ext4 /dev/mock rw\n";
            let seat_rw = "19 17 8:1 /seat /run/kendex-seat rw - ext4 /dev/mock rw\n";
            let seat_ro = "19 17 8:1 /seat /run/kendex-seat ro - ext4 /dev/mock rw\n";
            let below = "20 18 0:6 / /run/kendex-fleet/nested ro - tmpfs tmpfs rw\n";
            let mount = |point: &str, writable| WorkerMount {
                point: point.to_owned(),
                object: WorkerObject { dev: 1, ino: 2 },
                writable,
            };
            let both = [
                mount("/run/kendex-fleet", false),
                mount("/run/kendex-seat", true),
            ];
            for (case, rows, granted, admitted) in [
                ("both granted", vec![fleet_ro, seat_rw], &both[..], true),
                ("export writable", vec![fleet_rw, seat_rw], &both[..], false),
                ("seat read-only", vec![fleet_ro, seat_ro], &both[..], false),
                ("granted seat missing", vec![fleet_ro], &both[..], false),
                (
                    "mount below a grant",
                    vec![fleet_ro, seat_rw, below],
                    &both[..],
                    false,
                ),
                ("export alone granted", vec![fleet_ro], &both[..1], true),
                ("ungranted export", vec![fleet_ro], &[][..], false),
            ] {
                let table = format!("{base}{}", rows.concat());
                assert_eq!(
                    mount_layout(table.as_bytes(), granted).is_ok(),
                    admitted,
                    "{case}"
                );
            }
        }
    }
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

/// What a worker's launch may reach in addition to the system paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    /// Named read inputs. A nested writable grant takes precedence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readable: Vec<PathBuf>,
    /// Folders the lane writes: its worktree, its mailbox, its own state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable: Vec<PathBuf>,
    /// Account seats the lane can read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<PathBuf>,
    /// Mounts from a host path to another path inside, in parent-first
    /// order after the writable and read-only binds: seat views and their
    /// entries, canonical targets of read-only links, and a file the lane
    /// reads in place of a host file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seat_mounts: Vec<SeatMount>,
    /// Linked Codex databases outside the seat's writable directories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_sqlite: Option<SharedSqlite>,
    /// A network of the lane's own, without the computer's loopback and
    /// abstract sockets. Absent, the lane shares the computer's network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<ClosedNetwork>,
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
    /// Permit hardware acceleration for a VM when the host provides KVM.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kvm: bool,
    /// A file whose text the line hands the harness as `GH_TOKEN`: `gh`
    /// reads its login over the session bus, which the wrapper hides. The
    /// text is read as the line runs, so no record holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh_token: Option<PathBuf>,
    /// Where the line reads the token it hands Copilot CLI as
    /// [`COPILOT_TOKEN_VAR`]: Copilot reads a keyring login over the session
    /// bus, which the wrapper hides. Only a Copilot launch naming one runs
    /// confined, and no record holds the token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copilot_token: Option<CopilotToken>,
    /// The launcher found these grants cannot hold the harness: the launch
    /// runs unconfined under this cause where the harness's own answer
    /// would confine it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfined: Option<Cause>,
    /// What runs each start of these grants and what it follows links by. A
    /// closed network or a shared database names its own program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<Launcher>,
    /// The launch identity's logical grants path, used to name its backing.
    pub file: PathBuf,
}

/// The program whose `copilot-token` verb prints the token of the Copilot
/// seat `home` as the line runs, outside the wrapper, where the session
/// bus stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopilotToken {
    pub program: PathBuf,
    pub home: PathBuf,
}

/// A mount from a host path to a path inside the wrapper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatMount {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub writable: bool,
}

/// The launch command that holds the database files while Bubblewrap runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSqlite {
    pub launcher: PathBuf,
    pub databases: Vec<PathBuf>,
}

/// The launch command that makes the lane's own network, then starts
/// Bubblewrap in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedNetwork {
    pub launcher: PathBuf,
    /// The one TCP port of the computer's `127.0.0.1` that leads into the
    /// lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// The launcher's entry words, each followed by the protected grants path; the
/// closed network's port or [`NO_PORT`] comes before it. The prefix ends with
/// `--` and Bubblewrap's own words follow.
pub const SHARED_SQLITE_ARG: &str = "--hold-shared-sqlite";
pub const CLOSED_NETWORK_ARG: &str = "--closed-network";
/// The launcher mode with no closed network or shared database to hold.
pub const PIN_MOUNTS_ARG: &str = "--pin-mounts";
const NO_PORT: &str = "none";

/// The descriptor a view reports its mounted files on. Descriptor 3 carries
/// the wrapper's options file of a tmux line and 4 the closed network's
/// resolver.
const REPORT_FD: i32 = 5;

/// How often a start builds its view while a mounted file changes under it:
/// a harness saves its settings and sign-in by a rename.
const VIEW_ATTEMPTS: usize = 3;

/// The worker runtime that runs a start, whose last step checks every mount
/// ([`run_with_shared_sqlite`]), and the records its sources follow links by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    pub program: PathBuf,
    pub links: LinkRecords,
}

/// The links standing at the top of each folder a start gave a worker to
/// write, recorded before that worker ran and out of every worker's reach.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRecords {
    /// The records' folder. Without one no folder counts as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Folders the settings let every start read, which a link below the top
    /// of a written folder may lead into.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readable: Vec<PathBuf>,
}

/// Where a name leads, with each link passed on the way.
pub struct Followed {
    pub place: PathBuf,
    links: Vec<(PathBuf, PathBuf)>,
}

/// The refusal of a link no record holds, with the command that accepts it.
pub const LINK_CHANGED: &str = "grant-link-changed";

type Links = std::collections::BTreeMap<String, PathBuf>;
/// A link below the top of a recorded folder, with the folder and its record.
type Deep = (PathBuf, PathBuf, (PathBuf, Links));

impl LinkRecords {
    /// The records below the account state, where no start writes.
    pub fn of(account_state: &Path) -> LinkRecords {
        LinkRecords {
            dir: Some(account_state.join("seat-links")),
            readable: Vec::new(),
        }
    }

    fn file(&self, folder: &Path) -> Option<PathBuf> {
        let root = self.dir.as_ref()?;
        Some(pi_sign_in_backing(root, folder).with_extension("json"))
    }

    fn read(&self, folder: &Path) -> Result<Option<(PathBuf, Links)>> {
        let Some(file) = self.file(folder) else {
            return Ok(None);
        };
        match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(|links| Some((file.clone(), links)))
                .map_err(|source| Error::Json { path: file, source }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::io("read link record", &file, error)),
        }
    }

    /// Record each of `folders` before a worker first writes it, and answer
    /// the links these records trust. A standing record stays as it is. All
    /// are judged before the first is written, so an owner's links in a folder
    /// and in one inside it are both his.
    pub fn record<'a>(
        &self,
        folders: impl IntoIterator<Item = &'a PathBuf>,
    ) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut new = Vec::new();
        for folder in folders {
            if let Some(file) = self.file(folder).filter(|file| !file.exists()) {
                new.push((folder, file, self.owned(folder)?));
            }
        }
        // An inner folder's record stands first, so another start never finds
        // an outer one alone and leaves out the owner's links of the inner.
        new.sort_by_key(|(folder, ..)| std::cmp::Reverse(folder.components().count()));
        let mut trusted = Vec::new();
        for (folder, file, links) in new {
            let failed = |error| Error::io("record links", folder, error);
            let root = file.parent().expect("a record has a folder");
            std::fs::create_dir_all(root).map_err(failed)?;
            let staged = file.with_extension(std::process::id().to_string());
            let text = serde_json::to_vec(&links).expect("links serialize");
            std::fs::write(&staged, text).map_err(failed)?;
            // A link never replaces a file: of two starts at once, one writes it.
            let written = std::fs::hard_link(&staged, &file);
            std::fs::remove_file(&staged).map_err(failed)?;
            match written {
                Ok(()) => trusted.extend(
                    links
                        .into_iter()
                        .map(|(name, text)| (folder.join(name), text)),
                ),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(failed(error)),
            }
        }
        Ok(trusted)
    }

    /// Whether a folder around `folder` has a record, or one that cannot be
    /// read. A new record of `folder` then leaves out each link it refuses.
    fn around(&self, folder: &Path) -> bool {
        let mut outer = folder.ancestors().skip(1);
        outer.any(|dir| !matches!(self.read(dir), Ok(None)))
    }

    /// The links at the top of `folder`, which has no record. Where a folder
    /// around it has one, a worker could have made them, so those the standing
    /// records refuse are left out, and the text comes from the walk that
    /// judged it.
    fn owned(&self, folder: &Path) -> Result<Links> {
        let failed = |error| Error::io("record links", folder, error);
        let mut links = Links::new();
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => Some(entries),
            // The launch makes it, empty.
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(failed(error)),
        };
        // Not by the folders a worker may read: a task could write one through
        // the link.
        let before = LinkRecords {
            dir: self.dir.clone(),
            readable: Vec::new(),
        };
        let around = self.around(folder);
        for entry in entries.into_iter().flatten() {
            let entry = entry.map_err(failed)?;
            let at = entry.path();
            let text = if around {
                let first = before.resolve(&at).ok();
                let first = first.and_then(|followed| followed.links.into_iter().next());
                first.filter(|(link, _)| *link == at).map(|(_, text)| text)
            } else {
                std::fs::read_link(&at).ok()
            };
            if let Some(text) = text {
                links.insert(entry.file_name().to_string_lossy().into_owned(), text);
            }
        }
        Ok(links)
    }

    /// Where `path` leads: the one way from a name to a place a worker's view
    /// mounts or copies. The `--version` run of a harness has no records: it
    /// reads the user's tools alone and shows nothing. Each link is read once,
    /// and then its folder's record, since another start can write that record
    /// meanwhile.
    pub fn follow(&self, path: &Path) -> Result<Followed> {
        physical_name(path)?;
        self.resolve(path)
    }

    /// [`LinkRecords::follow`] for an absolute path that can hold a `..`, as
    /// an account's can.
    pub fn resolve(&self, path: &Path) -> Result<Followed> {
        let (mut links, mut deep) = (Vec::new(), Vec::new());
        let place = walk(path, |at| match std::fs::read_link(at) {
            Ok(text) if links.len() < WALK_LINKS => {
                deep.extend(self.judge(at, &text)?);
                links.push((at.to_owned(), text.clone()));
                Ok(Some(text))
            }
            Ok(text) => Err(Error::refused(
                LINK_CHANGED,
                &[
                    ("path", &at.display().to_string()),
                    ("target", &text.display().to_string()),
                    ("fix", "remove the link"),
                ],
            )),
            // Not a link, or not there yet.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::InvalidInput | ErrorKind::NotFound | ErrorKind::NotADirectory
                ) =>
            {
                self.judge_replaced(at)?;
                Ok(None)
            }
            Err(error) => Err(Error::io("read launch input", at, error)),
        })?;
        let held = |folder: &Path| {
            place.starts_with(folder) || self.readable.iter().any(|dir| place.starts_with(dir))
        };
        match deep.iter().find(|(_, folder, _)| !held(folder)) {
            Some((link, folder, record)) => Err(changed(self, link, folder, record)),
            None => Ok(Followed { place, links }),
        }
    }

    /// Refuse the name `at`, no link now, where a start holds it and its
    /// folder's record has it as one. A harness makes other entries real
    /// itself, its sessions among them, so those go on.
    fn judge_replaced(&self, at: &Path) -> Result<()> {
        if let (Some(folder), Some(name)) = (at.parent(), at.file_name().and_then(OsStr::to_str))
            && (held_entry(name) || GIT_HELD.contains(&name))
            && let Some((file, links)) = self.read(folder)?
            && links.contains_key(name)
        {
            return Err(changed(self, at, folder, &(file, links)));
        }
        Ok(())
    }

    /// Judge one link by the innermost written folder that holds it. One below
    /// the folder's top answers itself with that folder: it is good only where
    /// the whole path ends there. The launch's own links in a private home lead
    /// to the account's entries, which the account's record judges.
    fn judge(&self, link: &Path, text: &Path) -> Result<Option<Deep>> {
        for folder in link.ancestors().skip(1) {
            let Some(record) = self.read(folder)? else {
                continue;
            };
            let name = link.file_name().unwrap_or_default();
            let home = link.parent().map(crate::trust::account_of) == Some(folder);
            return if link.parent() != Some(folder) {
                let own = home && text == folder.join(name);
                Ok((!own).then(|| (link.to_owned(), folder.to_owned(), record)))
            } else if known(&record.1, link, text) {
                Ok(None)
            } else {
                Err(changed(self, link, folder, &record))
            };
        }
        Ok(None)
    }
}

/// Whether `link`, at the top of the folder that `links` record, may lead to
/// `text`.
fn known(links: &Links, link: &Path, text: &Path) -> bool {
    let name = link.file_name().and_then(OsStr::to_str).unwrap_or_default();
    let shared = |folder: &Path| links.iter().any(|(name, text)| *text == folder.join(name));
    // An owner who shares one Codex folder among accounts links each
    // new entry of it into the others between two starts. A start on
    // the shared folder holds the known ones, folders among them.
    let wired = !links.contains_key(name)
        && name != crate::accounts::renewal::PI_AUTH
        && text.file_name() == link.file_name()
        && text.parent().is_some_and(shared)
        && link
            .with_file_name(text)
            .symlink_metadata()
            .is_ok_and(|meta| {
                meta.is_file() || meta.is_symlink() || (meta.is_dir() && codex_held_entry(name))
            });
    wired || links.get(name).is_some_and(|known| known == text)
}

/// The kernel follows no more links than this in one lookup.
pub const WALK_LINKS: usize = 40;

/// The place an absolute `path` ends at, one component at a time. `link` reads
/// each name on the way and answers the text of one the walk goes through.
pub fn walk<E>(
    path: &Path,
    mut link: impl FnMut(&Path) -> std::result::Result<Option<PathBuf>, E>,
) -> std::result::Result<PathBuf, E> {
    use std::path::Component;
    let mut ahead: Vec<PathBuf> = vec![path.to_owned()];
    let mut place = PathBuf::from("/");
    while let Some(next) = ahead.pop() {
        let mut parts = next.components();
        let Some(part) = parts.next() else { continue };
        ahead.push(parts.as_path().to_owned());
        match part {
            Component::RootDir => place = PathBuf::from("/"),
            Component::ParentDir => drop(place.pop()),
            Component::Normal(name) => {
                place.push(name);
                if let Some(text) = link(&place)? {
                    place.pop();
                    ahead.push(text);
                }
            }
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    Ok(place)
}

/// Whether a start on a Codex home holds the entry `name`: one it runs code
/// or reads instructions from, or its skills, which it writes in place.
pub fn codex_held_entry(name: &str) -> bool {
    let crate::harness::HomeWrites::Whole(code) = Harness::Codex.home_writes() else {
        unreachable!("Codex writes its whole home");
    };
    name == "config.toml" || name == "skills" || code.contains(&name)
}

/// What Git reads its programs and settings from in its own folder.
pub const GIT_HELD: [&str; 5] = ["hooks", "config", "config.worktree", "worktrees", "modules"];

/// Whether a start must read `name` at the top of a Codex or Pi folder: an
/// entry the harness runs code from. Any other link there can be left out. A
/// checkout's private settings file counts too.
pub fn held_entry(name: &str) -> bool {
    let crate::harness::HomeWrites::Whole(pi) = Harness::Pi.home_writes() else {
        unreachable!("Pi writes its whole home");
    };
    codex_held_entry(name) || pi.contains(&name) || ["settings.json", ".env.local"].contains(&name)
}

/// The refusal of `entry`, which differs from the record `file` of `folder`.
/// It names each entry there that differs, since its command accepts whatever
/// stands at the folder's top. Where a folder around it has a record too, a new
/// one of `folder` leaves the entry out again, so the refusal names no command.
fn changed(
    rule: &LinkRecords,
    entry: &Path,
    folder: &Path,
    (file, links): &(PathBuf, Links),
) -> Error {
    let standing = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut entries: std::collections::BTreeSet<_> = standing.map(|entry| entry.path()).collect();
    entries.extend(links.keys().map(|name| folder.join(name)));
    entries.insert(entry.to_owned());
    let mut said = Vec::new();
    for at in entries {
        let name = at.strip_prefix(folder).ok().and_then(Path::to_str);
        let was = name.and_then(|name| links.get(name));
        let now = match std::fs::read_link(&at) {
            Ok(text) if at != entry && known(links, &at, &text) => continue,
            Ok(text) => format!("a link to {}", text.display()),
            Err(_) if at != entry && was.is_none() => continue,
            Err(_) if at.is_dir() => "a folder".to_owned(),
            Err(_) if at.exists() => "a file".to_owned(),
            Err(_) => "gone".to_owned(),
        };
        let was = was.map_or_else(String::new, |was| {
            format!("was a link to {} and ", was.display())
        });
        said.push(format!("{} {was}is {now}", at.display()));
    }
    let file = crate::launch::shell_quote(&file.display().to_string());
    let recorded = |name: &OsStr| name.to_str().is_some_and(|name| links.contains_key(name));
    let top = entry.parent() == Some(folder);
    let fix = if top && !rule.around(folder) {
        format!("if you made each change, run: rm {file}")
    } else if top && entry.file_name().is_some_and(recorded) {
        "put the recorded link back, or name the real path".to_owned()
    } else {
        "name the real path, or remove the link".to_owned()
    };
    Error::refused(
        LINK_CHANGED,
        &[
            ("path", &entry.display().to_string()),
            ("changed", &said.join("; ")),
            ("fix", &fix),
        ],
    )
}

/// The key a launcher refuses with before Bubblewrap starts.
const NETWORK_UNAVAILABLE: &str = "closed-network-unavailable";

/// Why a closed network could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkCause {
    PastaMissing,
    PastaFailed,
    PastaTimeout,
    UsernsOff,
    PortUnavailable,
}

impl NetworkCause {
    const ALL: [NetworkCause; 5] = [
        NetworkCause::PastaMissing,
        NetworkCause::PastaFailed,
        NetworkCause::PastaTimeout,
        NetworkCause::UsernsOff,
        NetworkCause::PortUnavailable,
    ];

    pub fn name(self) -> &'static str {
        match self {
            NetworkCause::PastaMissing => "pasta-missing",
            NetworkCause::PastaFailed => "pasta-failed",
            NetworkCause::PastaTimeout => "pasta-timeout",
            NetworkCause::UsernsOff => "launcher-userns-off",
            NetworkCause::PortUnavailable => "network-port-unavailable",
        }
    }

    pub fn fix(self) -> &'static str {
        match self {
            NetworkCause::PastaMissing => "install-passt",
            NetworkCause::PastaFailed | NetworkCause::PastaTimeout => "repair-pasta",
            NetworkCause::UsernsOff => "allow-the-launcher-unprivileged-user-namespaces",
            NetworkCause::PortUnavailable => "free-the-port-or-name-another",
        }
    }

    /// The cause an error of [`probe`] or of the launcher carries.
    pub fn of(error: &Error) -> Option<(NetworkCause, &str)> {
        let Error::Refused { fields, .. } = error else {
            return None;
        };
        let field = |name| fields.iter().find(|(key, _)| key == name);
        let (_, word) = field("cause")?;
        let cause = Self::ALL.into_iter().find(|cause| cause.name() == word)?;
        Some((
            cause,
            field("detail").map_or("", |(_, detail)| detail.as_str()),
        ))
    }

    fn refusal(self, key: &'static str, detail: &str) -> Error {
        let mut fields = vec![("cause", self.name()), ("fix", self.fix())];
        if !detail.is_empty() {
            fields.push(("detail", detail));
        }
        Error::refused(key, &fields)
    }

    /// The refusal a launcher's stderr carries. The detail is its last
    /// field, since it is another program's text.
    fn read(stderr: &str) -> Option<Error> {
        let entry = format!("{NETWORK_UNAVAILABLE} cause=");
        let said = stderr.split_once(&entry)?.1.lines().next()?;
        let word = said.split(' ').next()?;
        let cause = Self::ALL.into_iter().find(|cause| cause.name() == word)?;
        let detail = said.split_once(" detail=").map_or("", |(_, rest)| rest);
        Some(cause.refusal("confinement-unavailable", detail))
    }
}

pub fn sqlite_files(database: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ["", "-wal", "-shm"].into_iter().map(move |suffix| {
        let mut path = database.as_os_str().to_os_string();
        path.push(suffix);
        PathBuf::from(path)
    })
}

/// Which launcher step the start runs before it becomes the wrapper. Every
/// mode carries the protected grants path, from which the step reads the
/// shared databases. The prefix ends with `--` and the wrapper's words follow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LauncherMode {
    /// Make the lane's closed network; inputs are the port and the grants path.
    ClosedNetwork,
    /// Hold the shared databases; the input is the grants path.
    SharedSqlite,
    /// Neither; the input is the grants path.
    PinMounts,
}

/// The step a launcher runs outside Bubblewrap when its arguments open with
/// a launcher sentinel, `None` for any other: it makes the closed network and
/// holds the shared databases where named, then runs Bubblewrap under
/// [`run_pinned`] and answers its exit status.
#[cfg(target_os = "linux")]
pub fn run_with_shared_sqlite(args: &[OsString]) -> Option<Result<i32>> {
    let (entry, words) = args.split_first()?;
    let mode = if entry == CLOSED_NETWORK_ARG {
        LauncherMode::ClosedNetwork
    } else if entry == SHARED_SQLITE_ARG {
        LauncherMode::SharedSqlite
    } else if entry == PIN_MOUNTS_ARG {
        LauncherMode::PinMounts
    } else {
        return None;
    };
    Some(run_wrapper(mode, words))
}

/// Make the network and hold the databases the grants name, then run
/// Bubblewrap and wait for it, so the database handles outlive its mounts.
#[cfg(target_os = "linux")]
#[allow(
    clippy::disallowed_methods,
    reason = "the confined launch makes the lane's network and owns the database locks until Bubblewrap exits"
)]
fn run_wrapper(mode: LauncherMode, words: &[OsString]) -> Result<i32> {
    let invalid = || Error::refused("wrapper-step-arguments", &[]);
    let end = words
        .iter()
        .position(|word| word == "--")
        .ok_or_else(invalid)?;
    let (inputs, wrapper) = (&words[..end], &words[end + 1..]);
    let closed = mode == LauncherMode::ClosedNetwork;
    let port = |word: &OsString| -> Result<Option<u16>> {
        if word == NO_PORT {
            Ok(None)
        } else {
            Ok(Some(
                word.to_str()
                    .and_then(|word| word.parse::<u16>().ok())
                    .ok_or_else(invalid)?,
            ))
        }
    };
    // The closed-network trial carries only its port; a real start carries
    // the grants path too, from which the step reads the databases. The
    // other modes always carry the grants path.
    let (port, grants_path) = match (mode, inputs) {
        (LauncherMode::ClosedNetwork, [word]) => (port(word)?, None),
        (LauncherMode::ClosedNetwork, [word, path]) => (port(word)?, Some(Path::new(path))),
        (LauncherMode::SharedSqlite | LauncherMode::PinMounts, [path]) => {
            (None, Some(Path::new(path)))
        }
        _ => return Err(invalid()),
    };
    if grants_path.is_some_and(|path| !path.is_absolute()) || wrapper.is_empty() {
        return Err(invalid());
    }
    let grants = grants_path.map(read_launch_grants).transpose()?;
    let databases = grants
        .as_ref()
        .and_then(|grants| grants.shared_sqlite.as_ref())
        .map(|shared| shared.databases.clone())
        .unwrap_or_default();
    if databases.iter().any(|path| !path.is_absolute())
        || (mode == LauncherMode::SharedSqlite && databases.is_empty())
    {
        return Err(invalid());
    }
    let host_path = std::env::var_os(NETWORK_HOST_PATH);
    let bwrap = if closed {
        find_host_tool(host_path.as_deref(), WRAPPER)
            .ok_or_else(|| unavailable("bwrap-missing", None))?
    } else {
        PathBuf::from(WRAPPER)
    };
    let resolver = closed
        .then(|| closed_network::join(port, host_path.as_deref()))
        .transpose()?;
    if let Some(resolver) = &resolver {
        closed_network::hand_over(resolver)?;
    }
    let locks = databases
        .iter()
        .map(|database| lock_shared_sqlite(database))
        .collect::<Result<Vec<_>>>()?;
    let status = if grants_path.is_some() {
        run_pinned(&bwrap, wrapper)
    } else {
        // The trial of the network mounts fixed system folders alone.
        wrapper_command(&bwrap, wrapper)
            .status()
            .map_err(|e| Error::io("run confinement", &bwrap, e))
    };
    drop(locks);
    status.map(exit_code)
}

#[cfg(target_os = "linux")]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt as _;
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

#[cfg(target_os = "linux")]
fn wrapper_command(bwrap: &Path, words: &[OsString]) -> std::process::Command {
    let mut command = std::process::Command::new(bwrap);
    command.args(words).env_remove(NETWORK_HOST_PATH);
    command
}

/// The mounts among Bubblewrap's option `words`, each with its source, except
/// one a later mount covers. The fixed device and display mounts are `-try`
/// ones. An option this table lacks refuses: its arguments could be read as a
/// mount.
#[cfg(target_os = "linux")]
fn mounts(words: &[OsString]) -> Result<Vec<(&Path, &Path)>> {
    let mut mounts: Vec<(&Path, &Path)> = Vec::new();
    let mut words = words.iter();
    while let Some(option) = words.next() {
        let count = match option.to_str().unwrap_or_default() {
            "--unshare-user" | "--die-with-parent" | "--unshare-pid" | "--unshare-net"
            | "--unshare-ipc" | "--new-session" => 0,
            "--dev" | "--proc" | "--tmpfs" | "--dir" | "--remount-ro" | "--unsetenv"
            | "--chdir" | "--args" => 1,
            "--bind" | "--ro-bind" | "--bind-try" | "--dev-bind-try" | "--ro-bind-data"
            | "--symlink" | "--setenv" => 2,
            _ => return Err(grant_error("grant-wrapper-option", Path::new(option))),
        };
        let values: Vec<_> = words.by_ref().take(count).map(Path::new).collect();
        if let [source, point] = values[..]
            && (option == "--bind" || option == "--ro-bind")
        {
            mounts.retain(|(_, covered)| !covered.starts_with(point));
            mounts.push((source, point));
        }
    }
    Ok(mounts)
}

/// The view's own check, run with [`REPORT_FD`] open: each group of mount
/// points must report the files of its expected lines before the harness runs.
#[cfg(target_os = "linux")]
const CHECK: &str = r#"groups=$1; shift
while [ "$groups" -gt 0 ]; do
  seen=$(eval "command -p stat -c '%d:%i %n' -- $1")
  printf '%s\n' "$seen" >&5
  [ "$seen" = "$2" ] || { exec 5>&-; exit 1; }
  shift 2; groups=$((groups - 1))
done
exec 5>&-; exec "$@""#;

/// One argument of a program holds 128 KiB at most, and a user's tools can be
/// a thousand mounts.
#[cfg(target_os = "linux")]
const CHECK_GROUP: usize = 200;

/// The limit of open files raised to what the system allows, since each mount
/// keeps one open, and set back when this drops.
#[cfg(target_os = "linux")]
struct OpenFiles(libc::rlimit);

#[cfg(target_os = "linux")]
#[allow(unsafe_code, reason = "read and set this process's own limit")]
impl OpenFiles {
    fn raise() -> std::io::Result<Self> {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is owned here and outlives the call.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Self::set(libc::rlimit {
            rlim_cur: limit.rlim_max,
            ..limit
        })?;
        Ok(Self(limit))
    }

    fn set(limit: libc::rlimit) -> std::io::Result<()> {
        // SAFETY: the call reads one owned value and is async-signal-safe.
        match unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for OpenFiles {
    fn drop(&mut self) {
        let _ = Self::set(self.0);
    }
}

/// Each mount point, quoted, with the line the view must report for it.
#[cfg(target_os = "linux")]
type ViewLines = Vec<(String, String)>;

/// Each mount point with the line the view must report for it, by the file
/// its source is now. A deleted file's number can go to the next one, so the
/// lines hold while the files stay open.
#[cfg(target_os = "linux")]
fn open_sources(options: &[OsString]) -> Result<(ViewLines, Vec<std::fs::File>)> {
    use std::os::unix::fs::MetadataExt as _;

    let (mut lines, mut open) = (Vec::new(), Vec::new());
    for (source, point) in mounts(options)? {
        let file = open_no_follow(source)?;
        let meta = file
            .metadata()
            .map_err(|error| Error::io("inspect mount source", source, error))?;
        let point = point.display().to_string();
        let line = format!("{}:{} {point}", meta.dev(), meta.ino());
        lines.push((crate::launch::shell_quote(&point), line));
        open.push(file);
    }
    Ok((lines, open))
}

/// The words that run `command` in a view only once each mounted file is the
/// one [`open_sources`] opened, following no link on the way. Bubblewrap
/// mounts by name, so the view itself is compared, by the system's own
/// programs alone.
#[cfg(target_os = "linux")]
fn pinned(lines: &[(String, String)], command: &[OsString]) -> Vec<OsString> {
    let groups = lines.chunks(CHECK_GROUP);
    let mut words: Vec<OsString> = ["/bin/sh", "-c", CHECK, "sh"].map(OsString::from).into();
    words.push(groups.len().to_string().into());
    for group in groups {
        let (points, lines): (Vec<_>, Vec<_>) = group.iter().cloned().unzip();
        words.extend([points.join(" ").into(), lines.join("\n").into()]);
    }
    words.extend_from_slice(command);
    words
}

/// Run Bubblewrap under `words`, and the harness in it only in a view whose
/// mounts are the files this step opened. A view that differs is built again,
/// [`VIEW_ATTEMPTS`] times in all, and then refused.
#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    clippy::disallowed_methods,
    reason = "read and rewind the inherited option files and hand the view its report pipe"
)]
fn run_pinned(bwrap: &Path, words: &[OsString]) -> Result<std::process::ExitStatus> {
    use std::io::{Read as _, Seek as _};
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::process::CommandExt as _;

    let failed = |error| Error::io("run confinement", bwrap, error);
    let end = words
        .iter()
        .position(|word| word == "--")
        .ok_or_else(|| Error::refused("wrapper-step-arguments", &[]))?;
    let (own, command) = (&words[..end], &words[end + 1..]);
    // The start line opens 3 and `closed_network::join` opens 4, which its
    // caller holds.
    let inherited = |fd| {
        // SAFETY: fcntl takes numbers alone and fails for an absent descriptor.
        let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: F_DUPFD_CLOEXEC just opened `copy`, and no other owner has it.
        Ok(unsafe { std::fs::File::from_raw_fd(copy) })
    };
    let mut options = Vec::new();
    let mut rewound = Vec::new();
    if let [name, fd, ..] = own
        && name == "--args"
        && fd == "3"
    {
        let mut file = inherited(3).map_err(failed)?;
        let mut text = Vec::new();
        file.read_to_end(&mut text).map_err(failed)?;
        let text = text.strip_suffix(b"\0").unwrap_or(&text);
        options.extend(
            text.split(|byte| *byte == 0)
                .map(|word| OsString::from_vec(word.into())),
        );
        rewound.push(file);
    }
    if options.iter().any(|word| word == "--ro-bind-data") {
        rewound.push(inherited(RESOLVER_FD).map_err(failed)?);
    }
    options.extend_from_slice(own);
    let limit = OpenFiles::raise().map_err(failed)?;
    let usual = limit.0;
    let mut differs = String::new();
    for _ in 0..VIEW_ATTEMPTS {
        for file in &mut rewound {
            file.rewind().map_err(failed)?;
        }
        let (lines, _open) = open_sources(&options)?;
        let expected: String = lines.iter().map(|(_, line)| format!("{line}\n")).collect();
        let command = pinned(&lines, command);
        let (mut report, sent) = std::io::pipe().map_err(failed)?;
        let sent: OwnedFd = sent.into();
        let raw = sent.as_raw_fd();
        let mut start = wrapper_command(bwrap, &words[..=end]);
        start.args(command);
        // SAFETY: each call is async-signal-safe and touches no memory; `sent`
        // outlives the spawn.
        unsafe {
            start.pre_exec(move || {
                OpenFiles::set(usual)?;
                if raw == REPORT_FD {
                    return match libc::fcntl(raw, libc::F_SETFD, 0) {
                        0.. => Ok(()),
                        _ => Err(std::io::Error::last_os_error()),
                    };
                }
                match libc::dup2(raw, REPORT_FD) {
                    0.. => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                }
            })
        };
        let mut child = start.spawn().map_err(failed)?;
        drop(sent);
        let mut seen = String::new();
        report.read_to_string(&mut seen).map_err(failed)?;
        let status = child.wait().map_err(failed)?;
        // No report: Bubblewrap itself ended and said why, which can be a
        // source that changed under it.
        if seen == expected || (seen.is_empty() && lines == open_sources(&options)?.0) {
            return Ok(status);
        }
        differs = expected
            .lines()
            .zip(seen.lines().chain(std::iter::repeat("")))
            .find(|(one, other)| one != other)
            .and_then(|(one, _)| one.split_once(' '))
            .map_or_else(String::new, |(_, path)| path.to_owned());
    }
    Err(Error::refused(
        "grant-mount-changed",
        &[("path", &differs), ("fix", "start again")],
    ))
}

/// The protected grants the prepared start mounts into the worker's view,
/// read from the same backing: the shared databases come from here, never
/// from the launcher's argv.
#[cfg(target_os = "linux")]
fn read_launch_grants(path: &Path) -> Result<Grants> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let failed = |e| Error::io("read launch grants", path, e);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(Error::refused(crate::launch::BWRAP_OPTIONS_INVALID, &[]));
    }
    serde_json::from_reader(file).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })
}

/// Open `entry` without following a link at any component: walk it from the
/// root with `openat(O_PATH|O_NOFOLLOW)` and answer which file it is. A link,
/// a missing component or any other error refuses the start.
#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "walk an absolute path component by component with openat, following no link"
)]
fn open_no_follow(entry: &Path) -> Result<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    let refuse = |cause: &str, fix: &str| {
        Error::refused(
            "grant-mount-unheld",
            &[
                ("path", &entry.display().to_string()),
                ("cause", cause),
                ("fix", fix),
            ],
        )
    };
    let unread = |error: std::io::Error| refuse(&error.to_string(), "restore the path");
    physical_name(entry)?;
    let mut dir: OwnedFd = std::fs::File::open("/").map_err(unread)?.into();
    for name in entry.iter().skip(1) {
        let name = CString::new(name.as_bytes()).map_err(|error| unread(error.into()))?;
        let flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `dir` owns a live directory descriptor, `name` is a
        // NUL-terminated C string and the flags are scalar.
        let opened = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if opened < 0 {
            return Err(unread(std::io::Error::last_os_error()));
        }
        // SAFETY: openat returned a fresh descriptor owned only here.
        dir = unsafe { OwnedFd::from_raw_fd(opened) };
    }
    // This open answers a link at the end with the link itself. One on the
    // way is no folder, so the next part already failed.
    let file = std::fs::File::from(dir);
    if file.metadata().map_err(unread)?.is_symlink() {
        return Err(refuse("link", "put the real file or folder there"));
    }
    Ok(file)
}

/// The bytes of the regular file at a place [`LinkRecords::follow`] answered,
/// which a start copies. The place is opened once, and that entry is checked
/// and read: a link there by now is refused.
pub fn read_no_follow(place: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;
        let entry = open_no_follow(place).or_else(|error| {
            // An absent file keeps its own error.
            place.symlink_metadata()?;
            Err(std::io::Error::other(error.to_string()))
        })?;
        if !entry.metadata()?.is_file() {
            return Err(std::io::Error::other("not a regular file"));
        }
        std::fs::read(format!("/proc/self/fd/{}", entry.as_raw_fd()))
    }
    #[cfg(not(target_os = "linux"))]
    std::fs::read(place)
}

/// How long a port may stay in use before it reads as taken. The `pasta` of
/// an ended lane looks for its launcher once a second and holds the port
/// until then, so a relaunch meets it.
const PORT_WAIT: Duration = Duration::from_secs(5);

/// Whether the port is free on the computer's `127.0.0.1`, or comes free
/// within [`PORT_WAIT`]. The start and [`probe`] both ask here, since
/// `pasta` reports a taken port in words.
fn port_free(port: Option<u16>) -> std::result::Result<(), String> {
    let Some(port) = port else { return Ok(()) };
    let deadline = std::time::Instant::now() + PORT_WAIT;
    loop {
        match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)) {
            Ok(_) => return Ok(()),
            Err(error)
                if error.kind() == std::io::ErrorKind::AddrInUse
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(format!("127.0.0.1:{port} {error}")),
        }
    }
}

/// The network a launcher makes for the lane it then becomes. The launcher
/// owns the namespaces and `pasta` joins them by its process number from
/// the computer's side, so the lane keeps the computer's process numbers,
/// which the worktree reservation and the pane observer record.
#[cfg(target_os = "linux")]
#[allow(
    clippy::disallowed_methods,
    reason = "the confined launch starts pasta before the process becomes Bubblewrap"
)]
mod closed_network {
    use std::io::{Read as _, Seek as _, Write as _};
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::*;

    /// The only name server the lane has: `pasta` forwards its queries to
    /// the computer's first resolver.
    const RESOLVER: &str = "169.254.1.1";

    /// How long `pasta` may take before the network reads as unavailable.
    const NETWORK_WAIT: Duration = Duration::from_secs(10);

    /// Delivers a connection to the named port to the lane's `127.0.0.1`,
    /// where its service listens. A `pasta` without the option refuses it
    /// and delivers there anyway; one with it delivers to the lane's public
    /// address unless told so: pasta(1), "Handling of local traffic in
    /// pasta". Pass it unasked once every supported `pasta` has it.
    const TO_LOOPBACK: &str = "--host-lo-to-ns-lo";

    /// Waits outside the new network until the launcher stands in it. End
    /// of file, which a failed launcher leaves, ends it without a network.
    /// `$0` is pasta and `$1` the option to pass where pasta has it, empty
    /// for none. The exit status answers, since some versions cut the text
    /// of `--help` short on a pipe.
    const HELPER: &str = r#"read -r family || exit 0
"$0" --version 3<&- || exit 1
[ -n "$1" ] && "$0" "$1" --version 2>/dev/null 3<&- || shift
[ "$family" = both ] || set -- -4 "$@"
exec "$0" "$@" 3<&-"#;

    /// Put this process in a network of its own, joined to the computer's
    /// by `pasta`, and return the lane's resolver file.
    pub(super) fn join(port: Option<u16>, path: Option<&OsStr>) -> Result<OwnedFd> {
        let refused =
            |cause: NetworkCause, detail: &str| cause.refusal(NETWORK_UNAVAILABLE, detail);
        let Some(pasta) = find_host_tool(path, NETWORK) else {
            return Err(refused(NetworkCause::PastaMissing, ""));
        };
        port_free(port).map_err(|detail| refused(NetworkCause::PortUnavailable, &detail))?;
        let resolver = resolver_file(&search_lines()?)
            .map_err(|error| Error::io("prepare resolver file", RESOLVER, error))?;
        let failed = |error: std::io::Error| refused(NetworkCause::PastaFailed, &error.to_string());
        let inbound = port.map_or_else(|| NO_PORT.to_owned(), |port| format!("127.0.0.1/{port}"));
        // pasta outlives this step, so it gets none of the launch's
        // credentials.
        let mut helper = Command::new("/bin/sh")
            .args(["-c", HELPER])
            .arg(pasta)
            .arg(port.map_or("", |_| TO_LOOPBACK))
            .args(["--config-net", "--no-map-gw", "--dns-forward", RESOLVER])
            .args(["-t", &inbound, "-u", NO_PORT, "-T", NO_PORT, "-U", NO_PORT])
            .arg(std::process::id().to_string())
            .env_clear()
            .envs(path.map(|path| ("PATH", path)))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        enter().map_err(|error| {
            let mut detail = error.to_string();
            let limit = "kernel.apparmor_restrict_unprivileged_userns";
            if std::fs::read_to_string(format!("/proc/sys/{}", limit.replace('.', "/")))
                .is_ok_and(|value| value.trim() == "1")
            {
                detail.push_str(&format!("; {limit}=1"));
            }
            refused(NetworkCause::UsernsOff, &detail)
        })?;
        // A current pasta stops where it cannot give a new network the
        // IPv6 address the computer has. `/proc/sys/net` shows the reader's
        // own network.
        let family = std::fs::read_to_string("/proc/sys/net/ipv6/conf/default/disable_ipv6")
            .ok()
            .filter(|value| value.trim() == "0")
            .map_or("ipv4\n", |_| "both\n");
        let mut release = helper.stdin.take().expect("the helper's stdin is piped");
        release.write_all(family.as_bytes()).map_err(failed)?;
        drop(release);
        // pasta exits 0 once it runs in the background with the network up.
        let deadline = Instant::now() + NETWORK_WAIT;
        let status = loop {
            if let Some(status) = helper.try_wait().map_err(failed)? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = helper.kill();
                let _ = helper.wait();
                return Err(refused(NetworkCause::PastaTimeout, ""));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if status.success() {
            return Ok(resolver);
        }
        let mut said = Vec::new();
        let mut stderr = helper.stderr.take().expect("the helper's stderr is piped");
        stderr.read_to_end(&mut said).map_err(failed)?;
        let said = String::from_utf8_lossy(&said);
        let last = said.lines().rev().find(|line| !line.trim().is_empty());
        Err(refused(
            NetworkCause::PastaFailed,
            last.unwrap_or("").trim(),
        ))
    }

    /// Move this process to a user and a network namespace of its own, its
    /// user and group mapped to themselves.
    #[allow(
        unsafe_code,
        reason = "read this process's ids and move it to new namespaces"
    )]
    fn enter() -> std::io::Result<()> {
        // SAFETY: both calls take no arguments and touch no caller memory.
        let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
        // SAFETY: unshare takes only flags. A user namespace needs a
        // process of one thread, which a launcher is: it runs this step
        // first in `main`. The kernel refuses any other.
        if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // The kernel takes a group map without privilege only once the
        // process gave up setgroups: user_namespaces(7).
        std::fs::write("/proc/self/setgroups", "deny")?;
        std::fs::write("/proc/self/uid_map", format!("{user} {user} 1"))?;
        std::fs::write("/proc/self/gid_map", format!("{group} {group} 1"))
    }

    /// The lines of the computer's resolver file that name its search
    /// domains, as they stand: without them a short name does not resolve.
    /// resolv.conf(5) has each keyword start its line.
    fn search_lines() -> Result<Vec<u8>> {
        let path = "/etc/resolv.conf";
        let text = match std::fs::read(path) {
            Ok(text) => text,
            // resolv.conf(5): the file may be absent, which names none.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(Error::io("read resolver file", path, error)),
        };
        let mut lines = Vec::new();
        for line in text.split(|byte| *byte == b'\n') {
            let keyword = line.split(|byte| matches!(byte, b' ' | b'\t')).next();
            if matches!(keyword, Some(b"search" | b"domain")) {
                lines.extend_from_slice(line);
                lines.push(b'\n');
            }
        }
        Ok(lines)
    }

    /// Read the resolver at start time. A seekable file accepts the whole
    /// search list before Bubblewrap starts, and an anonymous file gives an
    /// earlier lane no pathname to replace.
    #[allow(
        unsafe_code,
        reason = "create an anonymous file and move it to Bubblewrap's resolver descriptor"
    )]
    fn resolver_file(search: &[u8]) -> std::io::Result<OwnedFd> {
        // SAFETY: the name is a static NUL-terminated string, and the flags
        // request a new owned descriptor on success.
        let fd =
            unsafe { libc::memfd_create(c"agent-runtime-resolver".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: memfd_create returned an open descriptor with no other owner.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        writeln!(file, "nameserver {RESOLVER}")?;
        file.write_all(search)?;
        file.rewind()?;
        if fd == RESOLVER_FD {
            return Ok(file.into());
        }
        // SAFETY: file owns fd for the call. Descriptor 4 is reserved for the
        // resolver handoff and distinct from the Bubblewrap options on 3.
        let moved = unsafe { libc::dup3(fd, RESOLVER_FD, libc::O_CLOEXEC) };
        if moved < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: dup3 just opened `moved`, and no other owner has it.
        Ok(unsafe { OwnedFd::from_raw_fd(moved) })
    }

    /// Let Bubblewrap inherit the resolver file. Until here the descriptor
    /// closes on exec, so the helper never held it.
    #[allow(unsafe_code, reason = "clear close-on-exec on one owned descriptor")]
    pub(super) fn hand_over(resolver: &OwnedFd) -> Result<()> {
        // SAFETY: resolver keeps the descriptor open for this scalar call.
        if unsafe { libc::fcntl(resolver.as_raw_fd(), libc::F_SETFD, 0) } < 0 {
            return Err(Error::io(
                "hand over resolver file",
                RESOLVER,
                std::io::Error::last_os_error(),
            ));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[allow(
    clippy::disallowed_methods,
    reason = "inspect the database and open its companions under the database lock"
)]
fn lock_shared_sqlite(database: &Path) -> Result<std::fs::File> {
    use std::fs::OpenOptions;
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let failed = |path: &Path, error| Error::io("hold shared SQLite file", path, error);
    let (mut file, metadata) = open_shared_sqlite(database)?;
    // SQLite takes an exclusive POSIX lock before deleting the WAL and SHM.
    // See https://www.sqlite.org/walformat.html#operations_that_require_locks_and_which_locks_those_operations_use.
    let mut lock = libc::flock {
        l_type: libc::F_RDLCK as _,
        l_whence: libc::SEEK_SET as _,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    #[allow(
        unsafe_code,
        reason = "fcntl reads an initialized flock for the open database"
    )]
    // SAFETY: the file descriptor and flock remain live through fcntl.
    let acquired = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &mut lock) };
    if acquired == -1 {
        return Err(failed(database, std::io::Error::last_os_error()));
    }

    require_sqlite_wal(database, &mut file)?;
    for companion in sqlite_files(database).skip(1) {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(metadata.mode() & 0o666)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&companion)
            .map_err(|error| failed(&companion, error))?;
        let metadata = file.metadata().map_err(|error| failed(&companion, error))?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(Error::refused(
                "shared-sqlite-file",
                &[("path", &companion.display().to_string())],
            ));
        }
    }
    Ok(file)
}

/// Inspect the same database form the launch revalidates under its lock.
pub fn check_shared_sqlite(database: &Path) -> Result<()> {
    let (mut file, _) = open_shared_sqlite(database)?;
    require_sqlite_wal(database, &mut file)
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the shared database before the wrapper begins"
)]
fn open_shared_sqlite(database: &Path) -> Result<(std::fs::File, std::fs::Metadata)> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let failed = |error| Error::io("open shared SQLite database", database, error);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(database)
        .map_err(failed)?;
    let metadata = file.metadata().map_err(failed)?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(Error::refused(
            "shared-sqlite-file",
            &[("path", &database.display().to_string())],
        ));
    }
    Ok((file, metadata))
}

fn require_sqlite_wal(database: &Path, file: &mut std::fs::File) -> Result<()> {
    use std::io::{ErrorKind, Read as _};

    // SQLite's WAL-mode header sets both format versions to 2.
    // See https://www.sqlite.org/fileformat2.html#file_format_version_numbers.
    let mut header = [0; 20];
    match file.read_exact(&mut header) {
        Ok(()) if &header[..16] == b"SQLite format 3\0" && header[18..] == [2, 2] => return Ok(()),
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(Error::io("read shared SQLite header", database, error)),
    }
    Err(Error::refused(
        "shared-sqlite-wal-required",
        &[("path", &database.display().to_string())],
    ))
}

/// The variable `gh` takes its token from before any stored login.
pub const GH_TOKEN_VAR: &str = "GH_TOKEN";

/// The variable Copilot CLI takes its token from before any stored login,
/// ahead of `GH_TOKEN` and `GITHUB_TOKEN` (`copilot help environment`,
/// 1.0.124).
pub const COPILOT_TOKEN_VAR: &str = "COPILOT_GITHUB_TOKEN";

/// How long a Copilot CLI help command may take to answer.
const COPILOT_HELP_READ: Duration = Duration::from_secs(10);

pub const COPILOT_CAPABILITY_UNREAD: &str = "copilot-capability-unread";

/// Why a harness runs unconfined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// Copilot CLI reads its token over the session bus the wrapper hides,
    /// and the launch names no route that hands it the token
    /// ([`Grants::copilot_token`]), so a wrapped Copilot lane cannot sign in.
    TokenOnSessionBus,
    /// The host is not Linux: only bwrap's words are spelled, so a launch
    /// there runs as it did before any confinement.
    MacosProfileUnbuilt,
    /// The launcher could not grant a Codex home link the access its
    /// entry needs. The launcher names it in [`Grants::unconfined`].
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

/// The executable a local Copilot launch uses and the capabilities read
/// from that same program. Orch carries this evidence on its launch intent
/// so a pane's PATH cannot choose a different CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopilotLaunch {
    program: PathBuf,
    fixed_id: bool,
    confinement: Answer,
}

impl CopilotLaunch {
    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn fixes_session_id(&self) -> bool {
        self.fixed_id
    }

    pub fn confinement(&self) -> Answer {
        self.confinement
    }

    /// On the worker route, Linux can confine only where the CLI advertises
    /// the token, the fixed session ID and the child secret filter. The
    /// controller reads the fixed-ID option alone.
    pub(crate) fn read(configured: Option<&Path>, worker: bool) -> Result<Self> {
        let harness = Harness::Copilot;
        let binary = harness.binary();
        let program = configured
            .map(Path::to_path_buf)
            .or_else(|| find(std::env::var_os("PATH").as_deref(), binary));
        let program = program.ok_or_else(|| {
            Error::refused(
                COPILOT_CAPABILITY_UNREAD,
                &[("program", binary), ("cause", "executable-missing")],
            )
        })?;
        let program = std::path::absolute(&program)
            .map_err(|e| Error::io("resolve Copilot executable", &program, e))?;
        let options = copilot_help(&program, "options", &["--no-auto-update", "--help"])?;
        let has_option = |name| {
            options
                .lines()
                .any(|line| line.split_whitespace().next() == Some(name))
        };
        let fixed_id = has_option("--session-id");
        let host = Host::this();
        let mut confinement = answer(host, harness);
        if worker && host == Host::Linux && fixed_id && has_option("--secret-env-vars") {
            let environment = copilot_help(
                &program,
                "environment",
                &["--no-auto-update", "help", "environment"],
            )?;
            if environment
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| word == COPILOT_TOKEN_VAR)
            {
                confinement = Answer::Confined;
            }
        }
        Ok(Self {
            program,
            fixed_id,
            confinement,
        })
    }
}

fn copilot_help(program: &Path, topic: &'static str, args: &[&str]) -> Result<String> {
    let refusal = |cause: &str| {
        Error::refused(
            COPILOT_CAPABILITY_UNREAD,
            &[
                ("program", &program.display().to_string()),
                ("help", topic),
                ("cause", cause),
            ],
        )
    };
    let output = crate::host::run(
        "copilot",
        program,
        "capability-help",
        args,
        COPILOT_HELP_READ,
    )
    .map_err(|e| refusal(e.key()))?;
    if !output.status.success() {
        let status = output
            .status
            .code()
            .map_or_else(|| output.status.to_string(), |code| format!("exit-{code}"));
        return Err(refusal(&status));
    }
    String::from_utf8(output.stdout).map_err(|_| refusal("non-utf8-help"))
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
    /// The token the seat's login holds, printed by agent-runtime's
    /// `copilot-token` verb when the line runs.
    CopilotToken(CopilotToken),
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
            Word::CopilotToken(CopilotToken { program, home }) => format!(
                "\"$({} copilot-token --home {})\"",
                crate::launch::shell_quote(&program.display().to_string()),
                crate::launch::shell_quote(&home.display().to_string())
            ),
        }
    }
}

/// The wrapper a confined launch runs its harness under, with the identity
/// and contents of the grants the launcher publishes.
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

impl Wrapper {
    pub(crate) fn uses_closed_network(&self) -> bool {
        matches!(self.words.first(), Some(Word::Plain(entry)) if entry == CLOSED_NETWORK_ARG)
    }

    /// A setup runs before the harness and needs no port. pasta holds one
    /// for about a second after its launcher ends, so a setup that opened
    /// it would keep the harness's own start waiting.
    pub(crate) fn close_port(&mut self) {
        if let [Word::Plain(entry), port, ..] = self.words.as_mut_slice()
            && entry == CLOSED_NETWORK_ARG
        {
            *port = plain(NO_PORT);
        }
    }

    /// The core sets the effective endpoint at spawn. Resolve and inspect it
    /// there, where socket overrides and the core's own environment agree.
    pub(crate) fn herdr_socket_directory_check(&self) -> String {
        let grants: Grants = serde_json::from_str(&self.text).expect("the wrapper encoded grants");
        let mut check = String::from(
            r#"herdr_socket_dir() {
  case ${HC_TERMINAL_SOCKET-} in /*) ;; *) return 1 ;; esac
  socket_dir=$(realpath -e -- "${HC_TERMINAL_SOCKET%/*}") &&
    [ -O "$socket_dir" ] && [ "$(stat -c %a -- "$socket_dir")" = 700 ] &&
    [ -S "$HC_TERMINAL_SOCKET" ] && [ ! -L "$HC_TERMINAL_SOCKET" ] || return 1
  for entry in "$socket_dir"/* "$socket_dir"/.[!.]* "$socket_dir"/..?*; do
    if [ -e "$entry" ] || [ -L "$entry" ]; then
      [ -S "$entry" ] && [ ! -L "$entry" ] || return 1
    fi
  done
  for source do
    source=$(realpath -e -- "$source") || return 1
    case $source/ in "$socket_dir/"*) return 1 ;; esac
    case $socket_dir/ in "${source%/}/"*) return 1 ;; esac
  done
}
herdr_socket_dir"#,
        );
        // A remapped grant can expose another view of the same directory.
        for mount in grants.seat_mounts {
            if mount.source != mount.destination {
                check.push(' ');
                check.push_str(&crate::launch::shell_quote(
                    &mount.source.display().to_string(),
                ));
            }
        }
        check
    }

    pub(crate) const HERDR_SOCKET_MASK: &str = concat!(
        " --tmpfs \"$socket_dir\"",
        " --setenv HC_SOCKET /dev/null/herdr.sock",
        " --unsetenv HC_TERMINAL_SOCKET",
    );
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
/// with: the answer, confined for a Copilot launch on Linux whose grants
/// name its token's route, unconfined by the grants' own cause where the
/// answer would confine, and for a confined one the wrapper. A relative path is
/// refused, since the pane's directory is not this process's, and so is an
/// unconfined launch that names a closed network, which it could not have.
pub fn confinement(host: Host, harness: Harness, grants: &Grants) -> Result<Confinement> {
    let shared_paths = grants
        .shared_sqlite
        .iter()
        .flat_map(|shared| std::iter::once(&shared.launcher).chain(&shared.databases))
        .chain(grants.network.iter().map(|network| &network.launcher));
    let paths = grants
        .writable
        .iter()
        .chain(&grants.readable)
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
        .chain(
            grants
                .copilot_token
                .iter()
                .flat_map(|token| [&token.program, &token.home]),
        )
        .chain([&grants.file])
        .chain(shared_paths.clone());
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
        .chain(shared_paths)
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
    let own =
        if harness == Harness::Copilot && host == Host::Linux && grants.copilot_token.is_some() {
            Answer::Confined
        } else {
            answer(host, harness)
        };
    Ok(match (own, grants.unconfined) {
        (Answer::Unconfined { cause }, _) | (Answer::Confined, Some(cause)) => {
            if grants.network.is_some() {
                let cause = serde_json::to_value(cause).expect("a cause serializes");
                return Err(Error::refused(
                    "closed-network-unconfined",
                    &[
                        ("harness", harness.name()),
                        ("cause", cause.as_str().unwrap_or_default()),
                    ],
                ));
            }
            Confinement::Unconfined { cause }
        }
        (Answer::Confined, None) => {
            check_pi_sign_in_mounts(grants, harness)?;
            let home = std::env::home_dir().ok_or_else(|| Error::refused("grant-home", &[]))?;
            let words = linux_words(grants, &home)?;
            // Each launcher mode carries the protected grants path.
            let path = launch_grants_path(&grants.file)
                .ok_or_else(|| Error::refused("grant-home", &[]))?;
            let path = plain(&path.display().to_string());
            let launcher = match (&grants.network, &grants.shared_sqlite, &grants.launcher) {
                (Some(network), _, _) => {
                    let port = network
                        .port
                        .map_or_else(|| NO_PORT.to_owned(), |port| port.to_string());
                    let entry = vec![plain(CLOSED_NETWORK_ARG), plain(&port), path];
                    Some((&network.launcher, entry))
                }
                (None, Some(shared), _) => {
                    Some((&shared.launcher, vec![plain(SHARED_SQLITE_ARG), path]))
                }
                (None, None, Some(launcher)) => {
                    Some((&launcher.program, vec![plain(PIN_MOUNTS_ARG), path]))
                }
                (None, None, None) => None,
            };
            let (program, words) = match launcher {
                Some((launcher, mut entry)) => {
                    entry.push(plain("--"));
                    entry.extend(words);
                    (launcher.display().to_string(), entry)
                }
                None => (WRAPPER.to_owned(), words),
            };
            Confinement::Confined {
                wrapper: Wrapper {
                    program,
                    env: linux_env(grants),
                    words,
                    file: grants.file.clone(),
                    text: serde_json::to_string(grants).expect("grants serialize"),
                },
            }
        }
    })
}

fn check_pi_sign_in_mounts(grants: &Grants, harness: Harness) -> Result<()> {
    let Some(root) = pi_sign_in_path() else {
        return Ok(());
    };
    let own = pi_sign_in_backing(&root, &grants.file).join("files");
    let overlaps = |path: &Path| root.starts_with(path) || path.starts_with(&root);
    let covered = grants.seat_mounts.iter().any(|mount| {
        !mount.writable
            && mount.source != mount.destination
            && root.starts_with(&mount.destination)
            && !overlaps(
                &physical_grant(&mount.source, false).unwrap_or_else(|_| mount.source.clone()),
            )
    });
    let shared = grants
        .shared_sqlite
        .iter()
        .flat_map(|shared| shared.databases.iter().flat_map(|path| sqlite_files(path)));
    for (source, covered) in grants
        .writable
        .iter()
        .map(|path| (path.clone(), covered))
        .chain(
            shared.map(|path| (path, false)).chain(
                grants
                    .seat_mounts
                    .iter()
                    .filter(|mount| mount.writable)
                    .map(|mount| (mount.source.clone(), false)),
            ),
        )
    {
        let source = physical_grant(&source, false).unwrap_or(source);
        if overlaps(&source) && !(covered && root.starts_with(&source) && root != source) {
            return Err(grant_error("grant-launch-input-overlap", &source));
        }
    }
    for mount in &grants.seat_mounts {
        if mount.source == mount.destination {
            continue;
        }
        let source = mount
            .source
            .canonicalize()
            .unwrap_or_else(|_| mount.source.clone());
        if overlaps(&source)
            && !(harness == Harness::Pi && !mount.writable && source.starts_with(&own))
        {
            return Err(Error::refused(
                "grant-pi-sign-in-overlap",
                &[("path", &mount.source.display().to_string())],
            ));
        }
    }
    Ok(())
}

/// Bubblewrap applies mounts in argument order. Read inputs go below the
/// writable mounts, while protections belonging to a writable grant go above.
pub fn linux_words(grants: &Grants, home: &Path) -> Result<Vec<Word>> {
    local_words(
        home,
        grants.runtime_dir.as_deref(),
        &grants.readable,
        Some(grants),
    )
}

const PROBE_HOME: &str = "/tmp/agent-runtime-home";

/// Read the worker's tool inputs and its explicit read grants. Its seats,
/// token and writable mounts belong to the launch alone.
#[cfg(target_os = "linux")]
pub(crate) fn program_version(
    home: &Path,
    runtime: Option<&Path>,
    path: &OsStr,
    readable: &[PathBuf],
    program: &Path,
) -> Result<std::process::Output> {
    let bwrap = find(Some(path), WRAPPER).ok_or_else(|| unavailable("bwrap-missing", None))?;
    let bwrap = bwrap
        .canonicalize()
        .map_err(|error| Error::io("locate version wrapper", &bwrap, error))?;

    // Draining both streams through tail bounds the launcher's memory even
    // when a broken candidate never stops writing before its deadline.
    const RUN: &str = r#"set -o pipefail; ulimit -Sn "$1"; shift
{ "$@" 2>&1 >&3 5>/dev/null | command -p tail -c 4096 >&2; } 3>&1 | command -p tail -c 4096"#;
    let limit = OpenFiles::raise().map_err(|error| Error::io("open mounts", program, error))?;
    let utf8 = |entry: &Path| {
        entry
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| grant_error("grant-path-encoding", entry))
    };
    let mut args = vec![
        "-c".to_owned(),
        RUN.to_owned(),
        "agent-runtime-version".to_owned(),
        limit.0.rlim_cur.to_string(),
        utf8(&bwrap)?,
    ];
    let options: Vec<OsString> = local_words(home, runtime, readable, None)?
        .into_iter()
        .map(|word| {
            let Word::Plain(word) = word else {
                unreachable!("a probe has no dynamic mount words");
            };
            word.into()
        })
        .collect();
    let (lines, _open) = open_sources(&options)?;
    let command = pinned(&lines, &[program.into(), "--version".into()]);
    for word in options.iter().chain([&"--".into()]).chain(&command) {
        args.push(utf8(Path::new(word))?);
    }
    let home = OsStr::new(PROBE_HOME);
    crate::host::run_tagged_alone(
        "launch",
        "bwrap",
        Path::new("/bin/bash"),
        "confined program version",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        crate::host::Place {
            cwd: Some(Path::new("/")),
            env: &[
                ("PATH", path),
                ("HOME", home),
                (
                    "XDG_CONFIG_HOME",
                    OsStr::new("/tmp/agent-runtime-home/config"),
                ),
                ("XDG_DATA_HOME", OsStr::new("/tmp/agent-runtime-home/data")),
                (
                    "XDG_STATE_HOME",
                    OsStr::new("/tmp/agent-runtime-home/state"),
                ),
                (
                    "XDG_CACHE_HOME",
                    OsStr::new("/tmp/agent-runtime-home/cache"),
                ),
                ("TMPDIR", OsStr::new("/tmp")),
            ],
        },
        TRIAL,
    )
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn program_version(
    _home: &Path,
    _runtime: Option<&Path>,
    _path: &OsStr,
    _readable: &[PathBuf],
    _program: &Path,
) -> Result<std::process::Output> {
    Err(unavailable("worker-linux-required", None))
}

pub(crate) fn command_detail(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    stderr
        .lines()
        .map(str::trim)
        .rev()
        .find(|line| !line.is_empty())
        .map_or_else(
            || output.status.to_string(),
            |line| line.chars().filter(|c| !c.is_control()).take(512).collect(),
        )
}

/// The resolver runs in the owner's home context. The caller has already
/// checked that the manager's real executable is outside worker writes.
pub(crate) fn mise_which(
    manager: &Path,
    home: &Path,
    name: &str,
) -> std::result::Result<PathBuf, String> {
    let folders = [
        "MISE_DATA_DIR",
        "MISE_CONFIG_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
    ]
    .map(|name| (name, std::env::var_os(name)));
    let mut env = vec![
        ("HOME", home.as_os_str()),
        ("PATH", OsStr::new("/usr/bin:/bin")),
    ];
    env.extend(
        folders
            .iter()
            .filter_map(|(name, value)| Some((*name, value.as_deref()?))),
    );
    let output = crate::host::run_tagged_alone(
        "launch",
        "mise",
        manager,
        "resolve harness",
        &["which", name],
        crate::host::Place {
            cwd: Some(home),
            env: &env,
        },
        TRIAL,
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(command_detail(&output));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "mise returned a non-UTF-8 path".to_owned())?;
    let path = Path::new(text.trim_end_matches(['\r', '\n']));
    if !path.is_absolute()
        || path
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|c| c.is_ascii_control())
    {
        return Err("mise returned no absolute program path".to_owned());
    }
    Ok(path.to_path_buf())
}

fn local_words(
    home: &Path,
    runtime: Option<&Path>,
    readable: &[PathBuf],
    worker: Option<&Grants>,
) -> Result<Vec<Word>> {
    let records = worker.and_then(|grants| Some(grants.launcher.as_ref()?.links.clone()));
    let mut view = LocalView::new(home, runtime, records.unwrap_or_default())?;
    if worker.is_none() {
        view.words.extend(
            [
                "--unshare-pid",
                "--unshare-net",
                "--unshare-ipc",
                "--new-session",
            ]
            .map(plain),
        );
    }
    view.system(worker.is_some_and(|grants| grants.network.is_some()))?;
    let home = view.home.clone();
    // Mounting home and marking that exact mount read-only are separate
    // operations. Recursively remounting it would close the writable children.
    view.words.extend([plain("--tmpfs"), path_word(&home)?]);
    let passed = view.records.follow(&view.home_name)?;
    view.links(&passed)?;
    if let Some((name, runtime)) = runtime.zip(view.runtime.clone()) {
        view.check_destination(&runtime)?;
        view.words.extend([plain("--tmpfs"), path_word(&runtime)?]);
        let passed = view.records.follow(name)?;
        view.links(&passed)?;
    }
    let words = &mut view.words;
    if worker.is_some_and(|grants| grants.kvm) {
        pair(words, "--dev-bind-try", Path::new("/dev/kvm"));
    }
    let mut readable = readable.iter().collect::<Vec<_>>();
    readable.sort_by_key(|path| path.components().count());
    for path in readable {
        view.direct("--ro-bind", path, true)?;
    }
    let Some(grants) = worker else {
        view.words.extend(
            [
                "--dir",
                PROBE_HOME,
                "--chdir",
                PROBE_HOME,
                "--remount-ro",
                home.to_str()
                    .ok_or_else(|| grant_error("grant-path-encoding", &home))?,
                "--remount-ro",
                "/",
            ]
            .map(plain),
        );
        return Ok(view.words);
    };
    let mut writable = grants.writable.iter().collect::<Vec<_>>();
    writable.sort_by_key(|path| path.components().count());
    for path in writable {
        view.direct("--bind", path, false)?;
    }
    if let Some(shared) = &grants.shared_sqlite {
        for path in shared
            .databases
            .iter()
            .flat_map(|database| sqlite_files(database))
        {
            view.direct("--bind", &path, false)?;
        }
    }
    // The private homes of a Codex account close around the start's own one,
    // which stands writable on top of them.
    let homes = |path: &Path| {
        grants
            .seats
            .iter()
            .any(|seat| path == seat.join(LANE_HOMES))
    };
    for path in &grants.read_only {
        if homes(path) {
            view.words.extend([plain("--remount-ro"), path_word(path)?]);
        } else {
            view.direct("--ro-bind", path, false)?;
        }
    }
    for mount in &grants.seat_mounts {
        let verb = if mount.writable {
            "--bind"
        } else {
            "--ro-bind"
        };
        if mount.source == mount.destination {
            view.direct(verb, &mount.source, false)?;
        } else {
            let source = view.source(&mount.source, false, false)?.place;
            view.check_destination(&mount.destination)?;
            bind(&mut view.words, verb, &source, &mount.destination);
        }
    }
    let input =
        launch_grants_path(&grants.file).ok_or_else(|| Error::refused("grant-home", &[]))?;
    bind(
        &mut view.words,
        "--ro-bind",
        &input,
        Path::new(GRANTS_IN_VIEW),
    );
    let words = &mut view.words;
    for path in &grants.sockets {
        pair(words, "--bind-try", path);
    }
    if grants.desktop {
        if let Some(dir) = &grants.runtime_dir {
            words.push(plain("--bind-try"));
            words.push(Word::Display(dir.clone()));
            words.push(Word::Display(dir.clone()));
        }
        pair(words, "--bind-try", Path::new(X11_SOCKETS));
    }
    for name in UNSET_VARS.iter().chain(&LINEAR_CREDENTIALS) {
        words.extend([plain("--unsetenv"), plain(name)]);
    }
    words.extend([
        plain("--remount-ro"),
        path_word(&home)?,
        plain("--remount-ro"),
        plain("/"),
        plain("--"),
    ]);
    Ok(view.words)
}

struct LocalView {
    words: Vec<Word>,
    home_name: PathBuf,
    home: PathBuf,
    runtime: Option<PathBuf>,
    mounts: Vec<HostMount>,
    links: std::collections::BTreeSet<PathBuf>,
    records: LinkRecords,
}

/// A mount's pathname and its root on the underlying filesystem. An
/// ordinary path comparison cannot recognize a bind alias of the home.
struct HostMount {
    device: String,
    root: PathBuf,
    point: PathBuf,
}

impl LocalView {
    fn new(home: &Path, runtime: Option<&Path>, records: LinkRecords) -> Result<Self> {
        let real = physical_grant(home, true)?;
        if real == Path::new("/") || !real.is_dir() {
            return Err(grant_error("grant-home", home));
        }
        Ok(Self {
            words: BASE.iter().map(|word| plain(word)).collect(),
            home_name: home.to_path_buf(),
            home: real,
            runtime: runtime
                .map(|path| physical_grant(path, false))
                .transpose()?,
            mounts: host_mounts()?,
            links: Default::default(),
            records,
        })
    }

    /// With `closed`, the lane reads its network's own resolver file. The
    /// kernel drops a mount from a file the computer replaces, as a change
    /// of network does, so below `/run` the computer's file is left out and
    /// not mounted over. Below `/etc` the computer's whole folder stands,
    /// and there the lane reads the replacement.
    fn system(&mut self, closed: bool) -> Result<()> {
        let resolver = Path::new(RESOLVER_FILE);
        let own = closed.then(|| physical_grant(resolver, true)).transpose()?;
        for path in SYSTEM_PATHS.iter().map(Path::new) {
            if path
                .try_exists()
                .map_err(|e| Error::io("inspect system input", path, e))?
            {
                let source = self.source(path, true, true)?;
                if own.as_ref() != Some(&source.place) {
                    pair(&mut self.words, "--ro-bind", &source.place);
                } else if path == resolver {
                    let fd = plain(&RESOLVER_FD.to_string());
                    self.words
                        .extend([plain("--ro-bind-data"), fd, path_word(&source.place)?]);
                }
                self.links(&source)?;
            }
        }
        Ok(())
    }

    fn check_destination(&self, path: &Path) -> Result<()> {
        physical_name(path)?;
        if self.home.starts_with(path)
            || self.home_name.starts_with(path)
            || ["/proc", "/sys", "/dev"]
                .iter()
                .any(|base| Path::new(base).starts_with(path) || path.starts_with(base))
        {
            return Err(grant_error("grant-destination-overlap", path));
        }
        Ok(())
    }

    /// The launch can make an input after composing its command, so one that
    /// is not required may be absent.
    fn source(&self, path: &Path, required: bool, system: bool) -> Result<Followed> {
        let followed = self.records.follow(path)?;
        let source = &followed.place;
        if required || path.is_symlink() {
            source
                .metadata()
                .map_err(|error| Error::io("resolve launch input", path, error))?;
        }
        if self.home.starts_with(source)
            || (system && source.starts_with(&self.home))
            || Path::new("/run").starts_with(source)
            || self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.starts_with(source))
            || (!system
                && ["/proc", "/sys", "/dev"]
                    .iter()
                    .any(|base| source.starts_with(base) || path.starts_with(base)))
        {
            return Err(grant_error("grant-source-overlap", path));
        }
        self.check_aliases(source, system)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt as _;
            if source
                .metadata()
                .is_ok_and(|meta| meta.file_type().is_socket())
            {
                return Err(grant_error("grant-source-socket", path));
            }
        }
        Ok(followed)
    }

    fn check_aliases(&self, source: &Path, system: bool) -> Result<()> {
        let locate = |path: &Path| {
            self.mounts
                .iter()
                .rev()
                .filter(|mount| path.starts_with(&mount.point))
                .max_by_key(|mount| mount.point.components().count())
                .map(|mount| {
                    (
                        &mount.device,
                        mount.root.join(path.strip_prefix(&mount.point).unwrap()),
                    )
                })
        };
        let Some((device, home)) = locate(&self.home) else {
            return Ok(());
        };
        let runtime = self.runtime.as_ref().and_then(|path| locate(path));
        let home_mounts = self
            .mounts
            .iter()
            .filter(|mount| mount.point != self.home && mount.point.starts_with(&self.home));
        let overlaps = |disk: &str, physical: &Path, name: &Path| {
            let alias = |host: &Path, dev: &str, filesystem: &Path| {
                disk == dev
                    && (filesystem.starts_with(physical) || physical.starts_with(filesystem))
                    && !name
                        .strip_prefix(host)
                        .is_ok_and(|relative| filesystem.join(relative) == physical)
            };
            alias(&self.home, device, &home)
                || home_mounts
                    .clone()
                    .any(|mount| alias(&mount.point, &mount.device, &mount.root))
        };
        let runtime_alias = |disk: &str, physical: &Path, name: &Path| {
            runtime
                .as_ref()
                .is_some_and(|(runtime_disk, runtime_root)| {
                    disk == *runtime_disk
                        && (runtime_root.starts_with(physical)
                            || physical.starts_with(runtime_root))
                        && self
                            .runtime
                            .as_ref()
                            .and_then(|dir| name.strip_prefix(dir).ok())
                            .is_none_or(|relative| runtime_root.join(relative) != physical)
                })
        };
        if locate(source).is_some_and(|(disk, physical)| overlaps(disk, &physical, source)) {
            return Err(grant_error("grant-source-home-alias", source));
        }
        if locate(source).is_some_and(|(disk, physical)| runtime_alias(disk, &physical, source)) {
            return Err(grant_error("grant-source-runtime-alias", source));
        }
        for mount in self
            .mounts
            .iter()
            .filter(|mount| mount.point != source && mount.point.starts_with(source))
        {
            if overlaps(&mount.device, &mount.root, &mount.point)
                || runtime_alias(&mount.device, &mount.root, &mount.point)
            {
                return Err(grant_error("grant-source-mount-alias", &mount.point));
            }
            // A named application path does not admit a separate disk
            // attached below it. System mounts commonly have submounts,
            // including their resolver files and kernel filesystems.
            if !system {
                return Err(grant_error("grant-source-submount", &mount.point));
            }
        }
        Ok(())
    }

    fn direct(&mut self, verb: &str, path: &Path, required: bool) -> Result<()> {
        let source = self.source(path, required, false)?;
        self.check_destination(&source.place)?;
        // Host work, scratch and temporary folders bind at their physical paths.
        pair(&mut self.words, verb, &source.place);
        self.links(&source)
    }

    /// Repeat the links a name passed, so the view knows the name too.
    fn links(&mut self, passed: &Followed) -> Result<()> {
        for (link, text) in &passed.links {
            if self.links.insert(link.clone()) {
                self.words
                    .extend([plain("--symlink"), path_word(text)?, path_word(link)?]);
            }
        }
        Ok(())
    }
}

fn grant_error(key: &'static str, path: &Path) -> Error {
    Error::refused(key, &[("path", &path.display().to_string())])
}

fn physical_name(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(grant_error("grant-path", path));
    }
    path_word(path).map(drop)
}

fn path_word(path: &Path) -> Result<Word> {
    path.to_str()
        .map(plain)
        .ok_or_else(|| grant_error("grant-path-encoding", path))
}

/// The controller creates some inputs after composing the command. Resolve
/// their standing ancestor now, and let the required bind name a file still
/// absent when Bubblewrap starts.
fn physical_grant(path: &Path, required: bool) -> Result<PathBuf> {
    physical_name(path)?;
    match path.canonicalize() {
        Ok(real) => Ok(real),
        Err(error) if !required && error.kind() == ErrorKind::NotFound && !path.is_symlink() => {
            let parent = path.parent().expect("an absent absolute path has a parent");
            Ok(physical_grant(parent, false)?.join(path.file_name().unwrap()))
        }
        Err(error) => Err(Error::io("resolve launch input", path, error)),
    }
}

#[cfg(target_os = "linux")]
fn host_mounts() -> Result<Vec<HostMount>> {
    let path = Path::new("/proc/self/mountinfo");
    let table = std::fs::read_to_string(path)
        .map_err(|error| Error::io("read mount table", path, error))?;
    table
        .lines()
        .map(|line| {
            let mut fields = line.split(' ').skip(2);
            let mut next = || {
                fields
                    .next()
                    .ok_or_else(|| grant_error("grant-mount-table", path))
            };
            let device = next()?.to_owned();
            let decode = |value: &str| {
                PathBuf::from(
                    value
                        .replace("\\040", " ")
                        .replace("\\011", "\t")
                        .replace("\\012", "\n")
                        .replace("\\134", "\\"),
                )
            };
            let root = decode(next()?);
            let point = decode(next()?);
            Ok(HostMount {
                device,
                root,
                point,
            })
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn host_mounts() -> Result<Vec<HostMount>> {
    Ok(Vec::new())
}

/// The pane's variables the harness never inherits beside
/// [`LINEAR_CREDENTIALS`]: tmux's, which reach the operator's server, and
/// the SSH agent's socket.
const UNSET_VARS: [&str; 3] = ["TMUX", "TMUX_PANE", "SSH_AUTH_SOCK"];

/// Each Linear credential the linear package reads, and the workers' token
/// Fleet publishes beside them: the package's `lib/common.sh`
/// `linear_credential_names`, which a test holds this list to. The wrapper
/// unsets each, since one in the pane's environment outranks a checkout's
/// private settings file or stands in for one that names none, so a lane
/// signs in to Linear only with what the settings its launch grants hold; a
/// launcher that projects a private file for a lane removes each one's
/// lines. The static SSH provider keeps its own copy (lane-host-ssh
/// `LINEAR_CREDENTIALS`), which its own test holds to the same list.
pub const LINEAR_CREDENTIALS: [&str; 7] = [
    "LINEAR_API_KEY",
    "LINEAR_API_KEY_OVERRIDE",
    "LINEAR_APP_ASSIGNABLE_CLIENT_ID",
    "LINEAR_APP_TOKEN",
    "LINEAR_CLIENT_ID",
    "LINEAR_CLIENT_SECRET",
    "LINEAR_WORKER_APP_TOKEN",
];

pub fn pi_sign_in_path() -> Option<PathBuf> {
    // Use the user's normal Kendex cache root consistently across launches.
    // A lane's XDG cache override must not move the host credential mask.
    std::env::home_dir()
        .filter(|path| path.is_absolute())
        .map(|home| home.join(".cache/kendex/pi-sign-in"))
}

#[cfg(unix)]
pub(crate) fn pi_sign_in_root() -> Result<Option<PathBuf>> {
    use std::os::unix::fs::MetadataExt as _;
    let Some(path) = pi_sign_in_path() else {
        return Ok(None);
    };
    make_private_folder(&path)?;
    let real = path
        .canonicalize()
        .map_err(|e| Error::io("resolve Pi sign-in store", &path, e))?;
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|e| Error::io("inspect Pi sign-in store", &path, e))?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || real != path {
        return Err(Error::refused(
            "pi-sign-in-store-unsafe",
            &[("path", &path.display().to_string())],
        ));
    }
    Ok(Some(real))
}

#[cfg(not(unix))]
pub(crate) fn pi_sign_in_root() -> Result<Option<PathBuf>> {
    Ok(None)
}

/// The launch's backing is stable from its proved mailbox receipt and
/// carries no sign-in material in the receipt itself.
pub fn pi_sign_in_backing(root: &Path, grants_file: &Path) -> PathBuf {
    use sha2::{Digest as _, Sha256};
    use std::fmt::Write as _;
    let key = Sha256::digest(grants_file.as_os_str().as_encoded_bytes());
    let mut name = String::from("lane-");
    for byte in key {
        write!(name, "{byte:02x}").expect("writing to String cannot fail");
    }
    root.join(name)
}

/// Launch inputs use the same protected backing and cleanup as seat sign-in.
pub fn launch_grants_path(grants_file: &Path) -> Option<PathBuf> {
    pi_sign_in_path().map(|root| pi_sign_in_backing(&root, grants_file).join("grants.json"))
}

#[cfg(unix)]
pub(crate) fn prepare_launch_input_dir(grants_file: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let root = pi_sign_in_root()?.ok_or_else(|| Error::refused("grant-home", &[]))?;
    let path = pi_sign_in_backing(&root, grants_file);
    make_private_folder(&path)?;
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| Error::io("inspect launch input folder", &path, error))?;
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || path.canonicalize().as_ref().ok() != Some(&path)
    {
        return Err(grant_error("grant-launch-input-folder", &path));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn prepare_launch_input_dir(_: &Path) -> Result<()> {
    Err(Error::refused("grant-home", &[]))
}

/// `path` and each absent folder above it made owner-only, as the linear
/// package's own store under its `umask 077` makes them; one that stands
/// is kept as it is.
#[cfg(unix)]
fn make_private_folder(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| Error::io("make private Pi sign-in folder", path, error))
}

#[cfg(not(unix))]
fn make_private_folder(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|error| Error::io("make private Pi sign-in folder", path, error))
}

pub fn linux_env(grants: &Grants) -> Vec<(String, Word)> {
    let mut env = vec![
        (CONFINED_VAR.to_owned(), plain("1")),
        (GRANTS_VAR.to_owned(), plain(GRANTS_IN_VIEW)),
    ];
    env.extend(TEMP_VARS.map(|name| (name.to_owned(), plain("/tmp"))));
    if let Some(file) = &grants.gh_token {
        env.push((GH_TOKEN_VAR.to_owned(), Word::Text(file.clone())));
    }
    if let Some(token) = &grants.copilot_token {
        env.push((
            COPILOT_TOKEN_VAR.to_owned(),
            Word::CopilotToken(token.clone()),
        ));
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
/// and either failure refuses with bwrap's own first line as `detail`. With
/// `network`, the trial runs through its launcher, so it makes the network
/// a start makes, and a failure of that carries its [`NetworkCause`]. A
/// host other than Linux answers unconfined by name and runs nothing.
pub fn probe(
    host: Host,
    path_var: Option<&OsStr>,
    network: Option<&ClosedNetwork>,
) -> Result<Answer> {
    if host == Host::Other {
        return Ok(Answer::Unconfined {
            cause: Cause::MacosProfileUnbuilt,
        });
    }
    let bwrap = if network.is_some() {
        find_host_tool(path_var, WRAPPER)
    } else {
        find(path_var, WRAPPER)
    };
    let Some(bwrap) = bwrap else {
        return Err(unavailable("bwrap-missing", None));
    };
    let home = std::env::home_dir().ok_or_else(|| Error::refused("grant-home", &[]))?;
    let mut view = LocalView::new(&home, None, LinkRecords::default())?;
    view.system(network.is_some())?;
    let (program, launcher, mut args) = match network {
        Some(network) => {
            let refused = |cause: NetworkCause, detail: &str| {
                cause.refusal("confinement-unavailable", detail)
            };
            if find_host_tool(path_var, NETWORK).is_none() {
                return Err(refused(NetworkCause::PastaMissing, ""));
            }
            port_free(network.port)
                .map_err(|detail| refused(NetworkCause::PortUnavailable, &detail))?;
            // The trial opens no port: the start would wait for pasta to
            // release it.
            let entry = vec![CLOSED_NETWORK_ARG, NO_PORT, "--"];
            ("launcher", network.launcher.as_path(), entry)
        }
        None => (WRAPPER, bwrap.as_path(), Vec::new()),
    };
    args.extend(view.words.iter().map(|word| match word {
        Word::Plain(word) => word.as_str(),
        _ => unreachable!("the system view uses literal paths"),
    }));
    args.extend(["--", "/bin/sh", "-c", ":"]);
    let trial = if network.is_some() {
        crate::host::run_tagged_in(
            "confinement",
            program,
            launcher,
            "confinement-trial",
            &args,
            crate::host::Place {
                cwd: None,
                env: &[(NETWORK_HOST_PATH, path_var.unwrap_or_default())],
            },
            TRIAL,
        )
    } else {
        crate::host::run(program, launcher, "confinement-trial", &args, TRIAL)
    };
    match trial {
        Ok(out) if out.status.success() => Ok(Answer::Confined),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if let Some(refusal) = NetworkCause::read(&stderr) {
                return Err(refusal);
            }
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

/// An empty or relative PATH entry would make the working directory choose
/// the host executable. Resolve host tools only through absolute entries.
fn find_host_tool(path_var: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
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

    #[test]
    fn a_home_disk_is_admitted_at_its_named_location_and_refused_at_aliases() {
        let mount = |device, root, point| HostMount {
            device: String::from(device),
            root: PathBuf::from(root),
            point: PathBuf::from(point),
        };
        let home = PathBuf::from("/home/fixture");
        let view = LocalView {
            words: Vec::new(),
            home_name: home.clone(),
            home,
            runtime: None,
            mounts: vec![
                mount("8:1", "/", "/"),
                mount("8:2", "/", "/home/fixture/disk"),
                mount("8:2", "/named", "/opt/shared"),
            ],
            links: Default::default(),
            records: LinkRecords::default(),
        };
        assert!(
            view.check_aliases(Path::new("/home/fixture/disk/named"), false)
                .is_ok()
        );
        for (source, system, cause) in [
            ("/opt/shared", false, "grant-source-home-alias"),
            ("/opt", true, "grant-source-mount-alias"),
        ] {
            assert!(
                matches!(view.check_aliases(Path::new(source), system), Err(Error::Refused { key, .. }) if key == cause)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_s_readable_folder_makes_no_link_the_owner_s() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (work, shared) = (root.join("work"), root.join("shared"));
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(&shared).unwrap();
        let task = LinkRecords::of(&root.join("state"));
        let worker = LinkRecords {
            readable: vec![shared.clone()],
            ..task.clone()
        };
        worker.record([&work]).unwrap();
        let link = sub.join("out");
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        assert_eq!(worker.record([&sub]).unwrap(), []);
        assert!(
            task.follow(&link)
                .is_err_and(|error| error.key() == LINK_CHANGED)
        );
    }

    /// A command that removes a record accepts the folder's top only where no
    /// folder around it has one. The recorded link put back starts in each case.
    #[cfg(unix)]
    #[test]
    fn a_refusal_names_a_command_only_where_it_accepts_the_entry() {
        use std::os::unix::fs::symlink;
        for around in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (work, owner) = (root.join("work"), root.join("owner"));
            let git = work.join("git");
            std::fs::create_dir_all(&git).unwrap();
            let rule = LinkRecords::of(&root.join("state"));
            let link = git.join("config");
            symlink(&owner, &link).unwrap();
            let folders = [git.clone(), work];
            let recorded = if around { &folders[..] } else { &folders[..1] };
            rule.record(recorded).unwrap();
            for case in ["changed", "gone", "replaced", "new"] {
                let at = if case == "new" {
                    git.join("hooks")
                } else {
                    std::fs::remove_file(&link).unwrap();
                    link.clone()
                };
                match case {
                    "changed" | "new" => symlink(root.join("other"), &at).unwrap(),
                    "replaced" => std::fs::write(&at, "").unwrap(),
                    _ => {}
                }
                let Err(Error::Refused { fields, .. }) = rule.follow(&at) else {
                    panic!("{case} around={around}: followed");
                };
                let (_, fix) = fields.iter().find(|(key, _)| key == "fix").unwrap();
                assert_eq!(fix.contains("run: rm "), !around, "{case}: {fix}");
                let _ = std::fs::remove_file(&at);
                if case != "new" {
                    symlink(&owner, &link).unwrap();
                }
                assert!(rule.follow(&link).is_ok(), "{case} around={around}");
            }
        }
    }

    fn grants(writable: &str) -> Grants {
        Grants {
            readable: Vec::new(),
            writable: vec![PathBuf::from(writable)],
            seats: Vec::new(),
            seat_mounts: Vec::new(),
            shared_sqlite: None,
            network: None,
            read_only: Vec::new(),
            runtime_dir: None,
            sockets: Vec::new(),
            desktop: false,
            kvm: false,
            gh_token: None,
            copilot_token: None,
            unconfined: None,
            launcher: None,
            file: PathBuf::from("/x/grants.json"),
        }
    }

    /// A launch that names no closed network starts Bubblewrap itself under
    /// the words of its mounts, and its grants file does not speak of one.
    /// One that names it never starts outside the wrapper.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_closed_network_is_spelled_only_where_named_and_never_unconfined() {
        let work = tempfile::tempdir().unwrap();
        let mut named = grants(work.path().canonicalize().unwrap().to_str().unwrap());
        let home = std::env::home_dir().unwrap();
        let Confinement::Confined { wrapper } =
            confinement(Host::Linux, Harness::Claude, &named).unwrap()
        else {
            panic!("a Claude launch confines on Linux");
        };
        assert_eq!(wrapper.program, WRAPPER);
        assert_eq!(wrapper.words, linux_words(&named, &home).unwrap());
        assert!(!wrapper.words.contains(&plain("--ro-bind-data")));
        assert!(!wrapper.text.contains("network"), "{}", wrapper.text);

        named.network = Some(ClosedNetwork {
            launcher: PathBuf::from("/x/launcher"),
            port: None,
        });
        let refusal = |host, harness, cause| {
            let named = Grants {
                unconfined: cause,
                ..named.clone()
            };
            match confinement(host, harness, &named) {
                Err(Error::Refused { key, fields }) => (key, fields[1].1.clone()),
                other => panic!("{other:?}"),
            }
        };
        let key = "closed-network-unconfined";
        for (host, harness, cause, refused) in [
            (Host::Other, Harness::Claude, None, "macos-profile-unbuilt"),
            (Host::Linux, Harness::Copilot, None, "token-on-session-bus"),
            (
                Host::Linux,
                Harness::Codex,
                Some(Cause::LinkedSeat),
                "linked-seat",
            ),
        ] {
            assert_eq!(refusal(host, harness, cause), (key, refused.to_owned()));
        }
    }

    #[test]
    fn only_a_kvm_grant_binds_the_optional_device_inside_the_private_dev() {
        let device = plain("/dev/kvm");
        let bind = [plain("--dev-bind-try"), device.clone(), device.clone()];
        for requested in [None, Some(false), Some(true)] {
            let mut input = serde_json::json!({"file": "/x/grants.json"});
            if let Some(value) = requested {
                input["kvm"] = value.into();
            }
            let grants = serde_json::from_value(input).unwrap();
            let home = tempfile::tempdir().unwrap();
            let words = linux_words(&grants, home.path()).unwrap();
            if requested == Some(true) {
                let dev = words
                    .windows(2)
                    .position(|pair| pair == [plain("--dev"), plain("/dev")])
                    .unwrap();
                assert!(words[dev + 2..].windows(3).any(|args| args == bind));
            } else {
                assert!(!words.contains(&device));
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires Bubblewrap and the GitHub TLS fixture's user, mount and network namespaces"]
    fn a_running_lane_pushes_and_opens_a_pr_with_the_replaced_fleet_token() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        const CASE: &str =
            "confine::tests::a_running_lane_pushes_and_opens_a_pr_with_the_replaced_fleet_token";
        let github = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../github")
            .canonicalize()
            .unwrap();
        let Some(token) = std::env::var_os("FIXTURE_TOKEN_FILE").map(PathBuf::from) else {
            let dir = tempfile::tempdir().unwrap();
            let fixture = github.join("tests/git-https-auth.test.sh");
            let outcome = Command::new("timeout")
                .args(["--kill-after=1s", "120s", "/bin/bash"])
                .arg(fixture)
                .arg("--wire-callback")
                .arg(dir.path().canonicalize().unwrap())
                .arg(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", CASE, "--nocapture"])
                .output()
                .unwrap();
            assert!(
                outcome.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&outcome.stdout),
                String::from_utf8_lossy(&outcome.stderr)
            );
            return;
        };

        let fixture = |name| PathBuf::from(std::env::var_os(name).unwrap());
        let cwd = fixture("FIXTURE_CHECKOUT");
        let runtime = fixture("FIXTURE_RUNTIME_DIR");
        let folder = token.parent().unwrap();
        let sibling = folder.with_file_name("other-repo");
        std::fs::create_dir(&sibling).unwrap();
        std::fs::write(sibling.join("token"), "synthetic sibling").unwrap();
        for setting in [
            "http.https://github.com/owner/service.git/.extraheader",
            "http.https://github.com/owner/service.git/.sslverify",
            "credential.https://github.com.helper",
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&cwd)
                    .args(["config", "--unset", setting])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        // The hosted fixture plants ambient credentials to test its own
        // boundary. A local lane uses its ordinary native Git settings.
        std::fs::remove_file(fixture("FIXTURE_ROOT").join("home/.netrc")).unwrap();
        let probe = cwd.join("probe");
        crate::host::write_executable(
            &probe,
            r#"#!/bin/bash
set -eu
[[ "$GH_TOKEN" == ghs_fixture_first ]]
printf 'started\n'
read -r acknowledgment
push_status=0
ORCH_GH_READ_TOKEN_FILE=/fixture-read-selector ORCH_GH_PUSH_TOKEN_FILE=/fixture-push-selector \
    "$PROBE_SCRIPTS/git-https-auth" push origin feature || push_status=$?
create_pr() {
    "$PROBE_SCRIPTS/github.sh" pr-create --force --title Fixture --base main --head feature --body "$FIXTURE_PR_BODY"
}
pr_status=0
pr=$(create_pr) || pr_status=$?
[[ "$push_status:$pr_status:$pr" == "0:0:$FIXTURE_PR_URL" ]]
KENDEX_GITHUB_GIT_HTTPS_FALLBACK=never "$PROBE_SCRIPTS/git-https-auth" \
    -c 'credential.helper=!gh auth git-credential' fetch https://github.com/owner/service.git main
[[ "$GH_TOKEN" == ghs_fixture_first ]]
[[ "$ORCH_LANE_GH_TOKEN_FILE" == "$PROBE_TOKEN" && ! -e "$PROBE_SIBLING" ]]
if touch "${ORCH_LANE_GH_TOKEN_FILE%/*}/write-test" 2>/dev/null; then exit 1; fi
for path in unset missing; do
    (
        export GH_TOKEN=ghs_fixture_second
        if [[ "$path" == unset ]]; then
            unset ORCH_LANE_GH_TOKEN_FILE
        else
            export ORCH_LANE_GH_TOKEN_FILE="/missing-Fleet-fixture"
        fi
        [[ "$(create_pr)" == "$FIXTURE_PR_URL" ]]
        export GH_TOKEN=ghs_fixture_first
        status=0
        error=$("$PROBE_SCRIPTS/github.sh" pr-view 17 --json number 2>/dev/null) || status=$?
        [[ "$status" != 0 ]]
        jq -e '.status == "auth_error" and .auth_source == "GH_TOKEN" and .auth_failure == "rejected_credential"' <<<"$error" >/dev/null
    )
done
printf 'pushed and opened\n'
"#,
        );
        let mut grant = grants(cwd.to_str().unwrap());
        grant.readable.push(github.join("scripts"));
        grant.file = cwd.join("grants.json");
        grant.runtime_dir = Some(runtime);
        grant.gh_token = Some(token.clone());
        grant.read_only = vec![folder.to_path_buf()];
        let intent = serde_json::from_value(serde_json::json!({
            "harness": "pi",
            "cwd": cwd,
            "program": probe,
            "env": {
                "PROBE_SCRIPTS": github.join("scripts"),
                "PROBE_TOKEN": token,
                "ORCH_LANE_GH_TOKEN_FILE": token,
                "PROBE_SIBLING": sibling,
            },
            "grants": grant,
        }))
        .unwrap();
        let command = crate::launch::build(&intent).unwrap();
        let start = command.prepare_tmux().unwrap();
        start.publish_inputs().unwrap();
        let mut child = Command::new("timeout")
            .args(["--kill-after=1s", "30s", "/bin/sh", "-c", &start.line])
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut started = String::new();
        output.read_line(&mut started).unwrap();
        let mut input = child.stdin.take().unwrap();
        if started == "started\n" {
            let replacement = token.with_file_name("replacement");
            std::fs::write(&replacement, "ghs_fixture_second").unwrap();
            std::fs::rename(replacement, token).unwrap();
            writeln!(input, "replaced").unwrap();
        }
        drop(input);
        let mut completed = String::new();
        output.read_line(&mut completed).unwrap();
        let status = child.wait().unwrap();
        let wire = std::fs::read_to_string(fixture("FIXTURE_WIRE_LOG")).unwrap_or_default();
        assert_eq!(started, "started\n", "Bubblewrap must launch the workload");
        assert!(status.success(), "HTTPS observations: {wire}");
        assert_eq!(completed, "pushed and opened\n");
        for path in ["/owner/service.git/git-receive-pack", "/graphql"] {
            assert!(
                wire.lines().any(|line| {
                    let row: serde_json::Value = serde_json::from_str(line).unwrap();
                    row["method"] == "POST" && row["path"] == path && row["generation"] == "second"
                }),
                "missing second-generation {path}: {wire}"
            );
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

    /// A root for a row whose files a wrapped program reads, outside `/tmp`,
    /// which the wrapper replaces with its own: beside the test binary.
    #[cfg(target_os = "linux")]
    fn outside_tmp() -> (tempfile::TempDir, PathBuf) {
        let exe = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(!root.starts_with("/tmp"), "{root:?}");
        (dir, root)
    }

    /// `text` as the executable `path`, written by a child: a file this
    /// process held open for writing is held by every other test thread's
    /// child between its fork and its exec, which then fails to run it.
    #[cfg(target_os = "linux")]
    fn executable_script(path: &Path, text: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"",
                "write",
            ])
            .arg(text)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success(), "{path:?}");
    }

    /// Only the CLI whose help shows all three capabilities can confine.
    /// A successful read without one preserves the legacy answer. A failed
    /// read refuses, even if it printed the expected words before failing.
    #[test]
    #[cfg(target_os = "linux")]
    fn copilot_confines_only_where_its_cli_and_grants_name_a_token_route() {
        let (_dir, root) = outside_tmp();
        let help = |name: &str, options: &str, env: &str, exit: u8| {
            let path = root.join(name);
            executable_script(
                &path,
                &format!(
                    "#!/bin/sh\n[ \"$1\" = --no-auto-update ] || exit 3\nshift\ncase \"$1\" in\n--help) printf '%s\\n' '{options}' ;;\nhelp) printf '%s\\n' '{env}'; exit {exit} ;;\n*) exit 2 ;;\nesac\n"
                ),
            );
            path
        };
        let current = "      --secret-env-vars [<vars>...]\n      --session-id <id>";
        let token = "`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN` (in order of precedence)";
        let own = Answer::Unconfined {
            cause: Cause::TokenOnSessionBus,
        };
        for (row, options, environment, fixed_id, confinement) in [
            ("routed", current, token, true, Answer::Confined),
            (
                "no-token",
                current,
                "`GH_TOKEN`, `GITHUB_TOKEN`: a token",
                true,
                own,
            ),
            (
                "no-fixed-id",
                "--secret-env-vars [<vars>...]",
                token,
                false,
                own,
            ),
            ("no-secret-filter", "--session-id <id>", token, true, own),
        ] {
            let path = help(row, options, environment, 0);
            let launch = CopilotLaunch::read(Some(&path), true).unwrap();
            assert_eq!(launch.program(), path, "{row}");
            assert_eq!(launch.fixes_session_id(), fixed_id, "{row}");
            assert_eq!(launch.confinement(), confinement, "{row}");
        }
        let failed = help("failing", current, token, 1);
        for path in [failed, root.join("absent")] {
            assert_eq!(
                CopilotLaunch::read(Some(&path), true).unwrap_err().key(),
                COPILOT_CAPABILITY_UNREAD,
                "{path:?}"
            );
        }
        assert_eq!(
            confinement(Host::Linux, Harness::Copilot, &grants("/w/tree"))
                .unwrap()
                .answer(),
            own
        );
    }

    /// The probe row for a confined Copilot lane, run in a child under its
    /// own home ([`copilot_probe`]): the launch line reads the seat's token
    /// outside the wrapper, a stub Copilot takes one turn inside, which the
    /// host reads from the session's folder. The sibling repository stays
    /// hidden, and the primary home refuses writes. A token read that
    /// fails stops the line before the harness starts.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_confined_copilot_lane_takes_its_token_and_a_turn_and_reaches_no_other_tree() {
        const CASE: &str = "confine::tests::a_confined_copilot_lane_takes_its_token_and_a_turn_and_reaches_no_other_tree";
        const ROOT_VAR: &str = "AGENT_RUNTIME_COPILOT_PROBE_ROOT";
        if let Some(root) = std::env::var_os(ROOT_VAR) {
            copilot_probe(Path::new(&root));
            return;
        }
        let (_dir, root) = outside_tmp();
        let home = root.join("home");
        let xdg = home.join("xdg");
        let tmp = root.join("tmp");
        for dir in [&home, &xdg, &tmp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let output = crate::host::run_tagged_alone(
            "confine-test",
            "test",
            &std::env::current_exe().unwrap(),
            "copilot-probe",
            &["--exact", CASE, "--nocapture"],
            crate::host::Place {
                cwd: None,
                env: &[
                    (ROOT_VAR, root.as_os_str()),
                    ("HOME", home.as_os_str()),
                    ("XDG_CONFIG_HOME", xdg.as_os_str()),
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("XDG_DATA_HOME", xdg.as_os_str()),
                    ("XDG_STATE_HOME", xdg.as_os_str()),
                    ("TMPDIR", tmp.as_os_str()),
                    ("PATH", OsStr::new("/usr/bin:/bin")),
                ],
            },
            TRIAL,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The body of the probe row, under `root`, in a child whose home is
    /// `root/home`.
    #[cfg(target_os = "linux")]
    fn copilot_probe(root: &Path) {
        const SESSION: &str = "0f6e2c1a-7d1b-4a0e-9f3c-2b5d8e1f4a6c";
        const TOKEN: &str = "fixture-copilot-token";
        let home = root.join("home");
        let [wt, sibling, seat, bin] = ["wt", "sibling", "seat", "bin"].map(|n| root.join(n));
        for dir in [&wt, &sibling, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(sibling.join("README"), "another repository\n").unwrap();
        let session = seat.join("session-state").join(SESSION);
        std::fs::create_dir_all(&session).unwrap();
        // The stub stands for Copilot CLI: it prints the token variable's
        // length, never its value, probes the trees, and records one
        // completed turn under the session id its launch fixed.
        let copilot = bin.join("copilot");
        executable_script(
            &copilot,
            &format!(
                r#"#!/bin/sh
id= secret=unnamed
while [ $# -gt 0 ]; do
  case $1 in
    --session-id) id=$2; shift ;;
    --secret-env-vars={var}) secret=named ;;
  esac
  shift
done
{{
  echo "token-length=${{#{var}}}"
  echo "secret-env=$secret"
  cat {sibling}/README >/dev/null 2>&1 && echo sibling=read || echo sibling=hidden
  touch {sibling}/planted 2>/dev/null && echo sibling-write=written || echo sibling-write=refused
  touch "$HOME/planted" 2>/dev/null && echo home-write=written || echo home-write=refused
  echo "confined=${{AGENT_RUNTIME_CONFINED:-none}}"
}} > {wt}/probe
state=$COPILOT_HOME/session-state/$id
printf 'id: %s\ncwd: %s\n' "$id" "$PWD" > "$state/workspace.yaml"
printf '%s\n' '{{"type":"user.message","data":{{"content":"go","delivery":"idle"}},"timestamp":"2026-12-11T00:00:00.000Z"}}' \
  '{{"type":"session.task_complete","data":{{}},"timestamp":"2026-12-11T00:00:01.000Z"}}' > "$state/events.jsonl"
"#,
                var = COPILOT_TOKEN_VAR,
                sibling = sibling.display(),
                wt = wt.display(),
            ),
        );
        let reader = |name: &str, text: &str| {
            let path = bin.join(name);
            executable_script(&path, text);
            path
        };
        let run = |token: PathBuf| {
            let mut grants = grants(wt.to_str().unwrap());
            grants.writable.push(session.clone());
            grants.file = wt.join("grants.json");
            grants.copilot_token = Some(CopilotToken {
                program: token,
                home: seat.clone(),
            });
            let mut intent: crate::launch::LaunchIntent = serde_json::from_value(
                serde_json::json!({"harness": "copilot", "cwd": wt, "home": seat}),
            )
            .unwrap();
            intent.program = Some(copilot.clone());
            intent.session_id = Some(SESSION.to_owned());
            intent.grants = Some(grants);
            let command = crate::launch::build(&intent).unwrap();
            assert_eq!(
                command.confinement.as_ref().map(Confinement::answer),
                Some(Answer::Confined)
            );
            let start = command.prepare_tmux().unwrap();
            start.publish_inputs().unwrap();
            std::process::Command::new("/bin/sh")
                .args(["-c", &start.line])
                .env_clear()
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .status()
                .unwrap()
        };

        let unread = reader(
            "unread",
            "#!/bin/sh\necho 'agent-runtime: copilot-token-unread' >&2\nexit 1\n",
        );
        assert!(!run(unread).success());
        assert!(
            !wt.join("probe").exists(),
            "a failed read starts no harness"
        );

        let token = reader(
            "token",
            &format!(
                "#!/bin/sh\n[ \"$1 $2 $3\" = 'copilot-token --home {}' ] && printf '%s' {TOKEN}\n",
                seat.display()
            ),
        );
        assert!(run(token).success());
        assert_eq!(
            std::fs::read_to_string(wt.join("probe"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                format!("token-length={}", TOKEN.len()).as_str(),
                "secret-env=named",
                "sibling=hidden",
                "sibling-write=refused",
                "home-write=refused",
                "confined=1",
            ]
        );
        assert!(!sibling.join("planted").exists() && !home.join("planted").exists());
        assert_eq!(
            crate::session::copilot_task_completed(&seat, SESSION, None),
            crate::reading::Reading::Live(true)
        );
        assert_eq!(
            crate::session::user_turns(Harness::Copilot, &session.join("workspace.yaml")).unwrap(),
            1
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
        assert_eq!(probe(Host::Other, None, None).unwrap(), host_cause);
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
