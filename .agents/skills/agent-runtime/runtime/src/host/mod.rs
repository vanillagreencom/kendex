//! Where a session's process runs. A host owns opening the place the
//! harness runs in, reading its screen, typing into it and closing it; the
//! harness adapter owns everything the harness itself emits.

// Every pane reading and close is matched variant by variant, here and in
// the tmux host below.
#![deny(clippy::wildcard_enum_match_arm)]

mod tmux;

/// Whether a paste failure proves that the input was never written.
pub fn paste_was_unsent(error: &Error) -> bool {
    if matches!(
        error.key(),
        "paste-unsent"
            | "hc-input-blocked"
            | "hc-input-unsent"
            | "hc-program-mismatch"
            | "hc-foreground-mismatch"
            | "hc-adoption-label-missing"
            | "hc-adoption-binding-moved"
            | "hc-adoption-binding-missing"
            | "hc-core-mismatch"
            | "hc-address-mismatch"
            | "hc-terminal-not-found"
            | "hc-entry-missing"
            | "hc-entry-unreadable"
            | "hc-entry-ineligible"
            | "hc-config-origin-unreadable"
    ) {
        return true;
    }
    // A tmux command can fail in its after-paste hook even after writing
    // the text. Only failure to start or connect proves the paste unsent.
    matches!(
        error,
        Error::NotStarted {
            program: "tmux",
            operation: "paste-buffer",
            ..
        }
    ) || matches!(
        error,
        Error::Refused { key: "tmux-server-absent", fields }
            if fields.iter().any(|(name, value)| name == "operation" && value == "paste-buffer")
    )
}

// The engine speaks JSON-RPC over the standard streams of `hc connect`.
// Keep that wire format inside the host boundary.
mod herdr {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::io::{self, BufRead, BufReader, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use serde::{Deserialize, Serialize, de::DeserializeOwned};
    use serde_json::{Value, json};

    use super::start_hc_connect;
    use crate::error::{Error, Result};
    use crate::process::{self, Identity};
    use crate::reading::Reading;

    const GENERATION: u32 = 1;
    const MINIMUM_VERSION: &str = "0.1.21";
    pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
    pub const MANAGED_VAR: &str = "AGENT_RUNTIME_MANAGED";
    pub const TERMINAL_VAR: &str = "AGENT_RUNTIME_TERMINAL";
    const LAUNCH_LABEL: &str = "kendex.launch";
    const ATTEMPT_LABEL: &str = "kendex.attempt";
    /// The launch's `OWNER/REPO`, as its request names it, so a tool finds
    /// one repository's terminals by label alone.
    const REPO_LABEL: &str = "kendex.repo";
    const ADOPTED_VALUE: &str = "1";
    pub(crate) const RECEIPT_ARG0: &str = "kendex-launch-receipt";
    pub(crate) const SOCKET_REFUSAL_EXIT: i32 = 125;

    /// Herdr documents the core id as permanent until its state is wiped.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Core {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        socket: Option<PathBuf>,
    }

    /// One terminal on its original core. Herdr resolves names and remote
    /// addresses too, so a record accepts only its canonical local id shape.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct TerminalRef {
        pub core: Core,
        pub address: Address,
    }

    /// The terminal's original program and its adopted foreground are
    /// separate: a manually launched harness can run under a shell.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ControllerTerminal {
        pub terminal: TerminalRef,
        pub original: Identity,
        pub foreground: Identity,
    }

    pub(crate) enum LaunchDisposition {
        Live(Identity),
        Ended(&'static str),
    }

    enum LaunchDetail {
        Live,
        Ended(&'static str),
    }

    pub(crate) enum Retirement {
        Standing,
        ForegroundEnded,
        OriginalEnded,
        TerminalAbsent,
    }

    impl Retirement {
        pub(crate) fn word(&self) -> &'static str {
            match self {
                Self::Standing => "foreground-live",
                Self::ForegroundEnded => "foreground-ended",
                Self::OriginalEnded => "original-ended",
                Self::TerminalAbsent => "terminal-absent",
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(try_from = "String")]
    pub struct Address(String);

    impl Address {
        pub fn as_str(&self) -> &str {
            &self.0
        }
    }

    impl TryFrom<String> for Address {
        type Error = Error;

        fn try_from(value: String) -> Result<Self> {
            // herdr-core v0.1.22, terminals.rs: a nonzero digit then
            // members of SYMBOLS. The CLI also accepts ordinary names.
            let [b't', b'1'..=b'9', tail @ ..] = value.as_bytes() else {
                return Err(Error::refused("hc-address-invalid", &[]));
            };
            if !tail
                .iter()
                .all(|b| b"0123456789bcdfghjkmnpqrstvwxyz".contains(b))
            {
                return Err(Error::refused("hc-address-invalid", &[]));
            }
            Ok(Self(value))
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct Detail {
        pub address: Address,
        pub pid: Option<u32>,
        pub foreground: Option<Foreground>,
        pub labels: BTreeMap<String, String>,
        #[serde(default)]
        argv: Vec<String>,
        state: State,
        reason: Option<String>,
        exit_code: Option<i32>,
        signal: Option<i32>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Foreground {
        pub pid: i32,
        pub name: String,
        cwd: Option<PathBuf>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum State {
        Live,
        Finished,
    }

    #[derive(Debug, PartialEq, Eq, Serialize)]
    #[serde(tag = "program", rename_all = "kebab-case")]
    pub enum Program {
        Live,
        Exited { code: i32 },
        Stopped,
        Lost,
        Unreadable,
    }

    impl Detail {
        /// A kept terminal can report `live` with a replacement PID. A
        /// terminal address can outlive the original program only as Lost.
        pub fn program(&self, original_pid: u32) -> Program {
            match (
                &self.state,
                self.pid,
                self.reason.as_deref(),
                self.signal,
                self.exit_code,
            ) {
                (State::Live, Some(pid), None, None, None) if pid > 0 => {
                    if pid == original_pid {
                        Program::Live
                    } else {
                        Program::Lost
                    }
                }
                (_, _, Some("killed"), _, _) => Program::Stopped,
                (
                    _,
                    _,
                    Some(
                        "holder_lost" | "server_stop" | "stopped_by_restart" | "host_shutdown"
                        | "signaled",
                    ),
                    _,
                    _,
                ) => Program::Lost,
                (State::Finished, _, Some("exited"), Some(_), _) => Program::Lost,
                (State::Finished, _, Some("exited"), None, Some(code)) => Program::Exited { code },
                _ => Program::Unreadable,
            }
        }
    }

    impl Core {
        /// Discover the local core before acquiring an address. All later
        /// calls use the recorded id, even if the local selector changed.
        pub fn local() -> Result<Self> {
            with_connection(None, |_, core| Ok(core))
        }

        pub(crate) fn local_guarded() -> Result<Self> {
            with_selected_socket(|rpc, core| {
                guarded_entry(rpc, &core)?;
                Ok(core)
            })
        }

        pub(crate) fn checked_guarded(&self) -> Result<Self> {
            let check = |rpc: &mut Rpc, core: Core| {
                if core.id != self.id {
                    return Err(Error::refused("hc-core-mismatch", &[]));
                }
                guarded_entry(rpc, &core)?;
                Ok(core)
            };
            if self.socket.is_some() {
                with_connection(Some(self), check)
            } else {
                with_selected_socket(check)
            }
        }

        pub fn id(&self) -> &str {
            &self.id
        }

        /// Start the configured guarded program explicitly. The guard sees
        /// the mark on every recovery and the first-start word only here.
        pub fn run_guarded(
            &self,
            cwd: &Path,
            argv: &[String],
            repo: Option<&str>,
            reserve: impl FnOnce() -> Result<()>,
        ) -> Result<TerminalRef> {
            self.run_guarded_on(cwd, argv, None, repo, reserve)
        }

        pub(crate) fn run_controller_guarded(
            &self,
            cwd: &Path,
            argv: &[String],
            attempt: &str,
            repo: Option<&str>,
            reserve: impl FnOnce() -> Result<()>,
        ) -> Result<TerminalRef> {
            self.run_guarded_on(cwd, argv, Some(attempt), repo, reserve)
        }

        fn run_guarded_on(
            &self,
            cwd: &Path,
            argv: &[String],
            attempt: Option<&str>,
            repo: Option<&str>,
            reserve: impl FnOnce() -> Result<()>,
        ) -> Result<TerminalRef> {
            with_connection(Some(self), |rpc, core| {
                let mut entry = guarded_entry(rpc, &core)?;
                entry.extend(["--first-start".to_owned(), "--".to_owned()]);
                entry.extend_from_slice(argv);
                let mut labels = BTreeMap::from([(LAUNCH_LABEL, ADOPTED_VALUE)]);
                if let Some(attempt) = attempt {
                    labels.insert(ATTEMPT_LABEL, attempt);
                }
                if let Some(repo) = repo {
                    labels.insert(REPO_LABEL, repo);
                }
                reserve()?;
                let detail: Detail = rpc.call(
                    "terminal.run",
                    json!({
                        "argv": entry, "cwd": cwd, "keep": true, "no_parent": true,
                        "no_notify": true, "env": {MANAGED_VAR: "1"},
                        "labels": labels,
                    }),
                )?;
                Ok(TerminalRef {
                    core,
                    address: detail.address,
                })
            })
        }
    }

    impl TerminalRef {
        pub fn local_name(&self) -> String {
            format!("{}/{}", self.core.id(), self.address.as_str())
        }

        pub fn named(value: &str) -> Result<Self> {
            let (core, address) = value
                .split_once('/')
                .filter(|(core, _)| !core.is_empty())
                .ok_or_else(|| Error::refused("hc-terminal-name-invalid", &[]))?;
            Ok(Self {
                core: Core {
                    id: core.to_owned(),
                    socket: None,
                },
                address: Address::try_from(address.to_owned())?,
            })
        }

        pub fn local(address: Address) -> Result<Self> {
            Ok(Self {
                core: with_selected_socket(|_, core| Ok(core))?,
                address,
            })
        }

        pub(crate) fn matches_named(&self, named: &Self) -> bool {
            self.core.id == named.core.id
                && self.address == named.address
                && named
                    .core
                    .socket
                    .as_ref()
                    .is_none_or(|socket| self.core.socket.as_ref() == Some(socket))
        }

        /// Resolve the caller's address only on the socket Herdr handed
        /// to that terminal. An inherited selector for another core cannot
        /// make a terminal with a coincidentally equal address the caller.
        pub(crate) fn caller_address() -> Result<Option<Address>> {
            match (
                std::env::var_os("HC_TERMINAL_ID"),
                std::env::var_os("HC_TERMINAL_SOCKET"),
            ) {
                (None, None) => Ok(None),
                (Some(address), Some(socket))
                    if Path::new(&socket).is_absolute()
                        && std::env::var_os("HC_SOCKET")
                            .is_none_or(|selected| selected == socket) =>
                {
                    let address = address
                        .into_string()
                        .map_err(|_| Error::refused("hc-address-invalid", &[]))?;
                    Address::try_from(address).map(Some)
                }
                _ => Err(Error::refused("hc-caller-unproved", &[])),
            }
        }

        pub(crate) fn controller_candidate(
            &self,
            foreground: impl FnOnce(u32) -> Result<Identity>,
        ) -> Result<(ControllerTerminal, Option<PathBuf>)> {
            with_connection(Some(&self.core), |rpc, _| {
                self.candidate_on(rpc, foreground)
            })
        }

        fn candidate_on(
            &self,
            rpc: &mut Rpc,
            foreground: impl FnOnce(u32) -> Result<Identity>,
        ) -> Result<(ControllerTerminal, Option<PathBuf>)> {
            let detail = self.detail_on(rpc)?;
            let pid = detail
                .pid
                .filter(|pid| detail.program(*pid) == Program::Live)
                .ok_or_else(|| Error::refused("hc-program-mismatch", &[]))?;
            let original = live_identity(process::identity(pid), "hc-program-mismatch")?;
            let foreground = foreground(pid)?;
            let binding = ControllerTerminal {
                terminal: self.clone(),
                original,
                foreground,
            };
            let detail = binding.require_foreground(rpc)?;
            // Herdr's foreground report names the process group leader and
            // its OS-resolved cwd (v0.1.21 foreground.rs). Use it only for
            // the same process the local foreground check just proved.
            let cwd = detail
                .foreground
                .filter(|row| u32::try_from(row.pid) == Ok(binding.foreground.pid))
                .and_then(|row| row.cwd)
                .filter(|cwd| cwd.is_absolute());
            Ok((binding, cwd))
        }

        pub(crate) fn caller_candidate(
            address: Address,
            expected: Option<&ControllerTerminal>,
            timeout: Duration,
            foreground: impl FnOnce(u32) -> Result<Identity>,
        ) -> Result<ControllerTerminal> {
            let read = |rpc: &mut Rpc, core| {
                let terminal = Self { core, address };
                if let Some(binding) = expected {
                    if !terminal.matches_named(&binding.terminal) {
                        return Err(Error::refused("hc-caller-unproved", &[]));
                    }
                    let detail = binding.require_foreground(rpc)?;
                    guarded_entry(rpc, &terminal.core)?;
                    require_label(&detail)?;
                    return Ok(ControllerTerminal {
                        terminal,
                        ..binding.clone()
                    });
                }
                terminal
                    .candidate_on(rpc, foreground)
                    .map(|(binding, _)| binding)
            };
            let socket = endpoint_env("HC_TERMINAL_SOCKET");
            with_socket(
                socket.map_or_else(selected_socket, absolute_socket)?,
                expected.map(|binding| &binding.terminal.core),
                timeout,
                read,
            )
        }

        /// Read the original attempt on its reserved core and local address.
        pub(crate) fn launch_disposition(
            &self,
            attempt: &str,
            receipt_pid: u32,
            controller: bool,
        ) -> Result<LaunchDisposition> {
            let unreadable = || self.launch_identity_unreadable();
            with_connection(Some(&self.core), |rpc, core| {
                let detail = |rpc: &mut Rpc| {
                    self.launch_detail(rpc, &core, attempt, receipt_pid, controller)
                };
                if let LaunchDetail::Ended(cause) = detail(rpc)? {
                    return Ok(LaunchDisposition::Ended(cause));
                }
                let original = process::identity(receipt_pid);
                if let LaunchDetail::Ended(cause) = detail(rpc)? {
                    return Ok(LaunchDisposition::Ended(cause));
                }
                let original = match original {
                    Reading::Live(id) => process::still_runs(&id),
                    Reading::Gone => Reading::Gone,
                    Reading::Unreadable { cause } => Reading::Unreadable { cause },
                };
                match original {
                    Reading::Live(id) => return Ok(LaunchDisposition::Live(id)),
                    Reading::Unreadable { .. } => return Err(unreadable()),
                    Reading::Gone => {}
                }
                // The kernel can see the exit before Herdr publishes it.
                // Only a terminal read can establish why the attempt ended.
                let poll = Duration::from_millis(10);
                while Instant::now() + poll < rpc.deadline {
                    std::thread::sleep(poll);
                    if let LaunchDetail::Ended(cause) = detail(rpc)? {
                        return Ok(LaunchDisposition::Ended(cause));
                    }
                }
                Err(unreadable())
            })
        }

        fn launch_detail(
            &self,
            rpc: &mut Rpc,
            core: &Core,
            attempt: &str,
            receipt_pid: u32,
            controller: bool,
        ) -> Result<LaunchDetail> {
            let cause = match self.detail_on(rpc) {
                Ok(detail) => {
                    if controller {
                        detail.require_attempt(attempt)?;
                    }
                    match detail.program(receipt_pid) {
                        Program::Live if detail.names_attempt(attempt) => {
                            return Ok(LaunchDetail::Live);
                        }
                        Program::Exited { .. } if detail.names_attempt(attempt) => {
                            "hc-program-exited"
                        }
                        Program::Stopped if detail.names_attempt(attempt) => "hc-program-stopped",
                        Program::Lost if detail.names_attempt(attempt) => "hc-program-lost",
                        // A kept terminal replaces the launch argv with the guarded recovery entry.
                        Program::Lost
                            if detail.pid.is_some()
                                && !detail.argv.iter().any(|word| word == "--first-start")
                                && require_label(&detail).is_ok() =>
                        {
                            if controller {
                                detail.require_recovery_entry(rpc, core)?;
                            }
                            "hc-program-lost"
                        }
                        Program::Live
                        | Program::Exited { .. }
                        | Program::Stopped
                        | Program::Lost
                        | Program::Unreadable => return Err(self.launch_identity_unreadable()),
                    }
                }
                Err(error) if error.key() == "hc-terminal-not-found" => "hc-terminal-not-found",
                Err(error) => return Err(error),
            };
            if matches!(process::identity(receipt_pid), Reading::Gone) {
                Ok(LaunchDetail::Ended(cause))
            } else {
                Err(self.launch_identity_unreadable())
            }
        }

        /// The first-start refusal must be from this attempt, and the
        /// original must have finished with the guard's refusal status.
        pub(crate) fn socket_directory_refused(
            &self,
            attempt: &str,
            receipt_pid: u32,
            controller: bool,
        ) -> Result<bool> {
            with_connection(Some(&self.core), |rpc, _| {
                let detail = self.detail_on(rpc)?;
                if controller {
                    detail.require_attempt(attempt)?;
                }
                if !detail.names_attempt(attempt) {
                    return Err(self.launch_identity_unreadable());
                }
                match detail.program(receipt_pid) {
                    Program::Live => Ok(false),
                    Program::Exited { code } if code == SOCKET_REFUSAL_EXIT => Ok(true),
                    Program::Exited { .. }
                    | Program::Stopped
                    | Program::Lost
                    | Program::Unreadable => Err(self.launch_identity_unreadable()),
                }
            })
        }

        fn launch_identity_unreadable(&self) -> Error {
            Error::refused(
                "hc-launch-identity-unreadable",
                &[("terminal", self.address.as_str())],
            )
        }
        pub fn detail(&self) -> Reading<Detail> {
            match with_connection(Some(&self.core), |rpc, _| self.detail_on(rpc)) {
                Ok(detail) => Reading::Live(detail),
                Err(error) if error.key() == "hc-terminal-not-found" => Reading::Gone,
                Err(error) => Reading::Unreadable { cause: error.key() },
            }
        }

        pub(crate) fn managed_live(&self, original: &Identity, attempt: &str) -> Result<bool> {
            with_connection(Some(&self.core), |rpc, _| {
                self.managed_live_on(rpc, original, attempt)
            })
        }

        fn managed_live_on(
            &self,
            rpc: &mut Rpc,
            original: &Identity,
            attempt: &str,
        ) -> Result<bool> {
            let detail = self.exact_detail_on(rpc)?;
            let live = Self::guarded_live_at(detail.as_ref(), original, None)?;
            if live && let Some(detail) = &detail {
                detail.require_attempt(attempt)?;
            }
            Ok(live)
        }

        pub(crate) fn require_managed_guard(
            &self,
            original: &Identity,
            attempt: &str,
        ) -> Result<()> {
            with_connection(Some(&self.core), |rpc, core| {
                guarded_entry(rpc, &core)?;
                self.require_live(rpc, original)?.require_attempt(attempt)
            })
        }

        pub(crate) fn managed_screen<T>(
            &self,
            original: &Identity,
            attempt: &str,
            foreground: impl Fn() -> T,
        ) -> Result<Option<(T, String, T)>> {
            with_connection(Some(&self.core), |rpc, _| {
                if !self.managed_live_on(rpc, original, attempt)? {
                    return Ok(None);
                }
                let before = foreground();
                let screen = self.capture_on(rpc);
                if !self.managed_live_on(rpc, original, attempt)? {
                    return Ok(None);
                }
                Ok(Some((before, screen?, foreground())))
            })
        }

        fn guarded_live_on(
            &self,
            rpc: &mut Rpc,
            original: &Identity,
            foreground: Option<&Identity>,
        ) -> Result<bool> {
            let detail = self.exact_detail_on(rpc)?;
            Self::guarded_live_at(detail.as_ref(), original, foreground)
        }

        fn guarded_live_at(
            detail: Option<&Detail>,
            original: &Identity,
            foreground: Option<&Identity>,
        ) -> Result<bool> {
            let Some(detail) = detail else {
                return Ok(false);
            };
            match detail.program(original.pid) {
                Program::Exited { .. } | Program::Stopped | Program::Lost => return Ok(false),
                Program::Unreadable => return Err(Error::refused("hc-program-unreadable", &[])),
                Program::Live => {}
            }
            if ended(original)? {
                return Ok(false);
            }
            if let Some(foreground) = foreground {
                if ended(foreground)? {
                    return Ok(false);
                }
                require_foreground(original, foreground)?;
            }
            require_label(detail)?;
            Ok(true)
        }

        pub(crate) fn managed_retirement(
            &self,
            original: &Identity,
            attempt: &str,
        ) -> Result<Retirement> {
            with_connection(Some(&self.core), |rpc, core| {
                let detail = self.exact_detail_on(rpc)?;
                let disposition = Self::original_retirement_at(detail.as_ref(), original)?;
                if let Some(detail) = &detail {
                    detail.require_attempt(attempt)?;
                    if matches!(disposition, Retirement::OriginalEnded)
                        && matches!(detail.state, State::Live)
                    {
                        detail.require_recovery_entry(rpc, &core)?;
                    }
                }
                Ok(disposition)
            })
        }

        fn read_original_retirement(
            &self,
            rpc: &mut Rpc,
            original: &Identity,
        ) -> Result<Retirement> {
            let detail = self.exact_detail_on(rpc)?;
            Self::original_retirement_at(detail.as_ref(), original)
        }

        fn exact_detail_on(&self, rpc: &mut Rpc) -> Result<Option<Detail>> {
            match self.detail_on(rpc) {
                Ok(detail) => Ok(Some(detail)),
                Err(error) if error.key() == "hc-terminal-not-found" => Ok(None),
                Err(error) => Err(error),
            }
        }

        fn original_retirement_at(
            detail: Option<&Detail>,
            original: &Identity,
        ) -> Result<Retirement> {
            let program = detail.map(|detail| detail.program(original.pid));
            if matches!(program, Some(Program::Unreadable)) {
                return Err(Error::refused("hc-program-unreadable", &[]));
            }
            if ended(original)? {
                return Ok(if detail.is_some() {
                    Retirement::OriginalEnded
                } else {
                    Retirement::TerminalAbsent
                });
            }
            if !matches!(program, Some(Program::Live)) {
                return Err(Error::refused("hc-terminal-disposition-unproven", &[]));
            }
            Ok(Retirement::Standing)
        }

        fn detail_on(&self, rpc: &mut Rpc) -> Result<Detail> {
            let detail: Detail = rpc.call("terminal.get", json!({"terminal": self.address}))?;
            if detail.address == self.address {
                Ok(detail)
            } else {
                Err(Error::refused("hc-address-mismatch", &[]))
            }
        }

        /// Recheck the guard and both recorded identities beside the write.
        /// The engine may queue an accepted send, so only its guarded entry
        /// can prevent a subsequent replacement from reading that input.
        pub fn send(
            &self,
            original: &Identity,
            foreground: &Identity,
            adopted: bool,
            text: &str,
        ) -> Result<()> {
            self.input(
                original,
                foreground,
                adopted,
                None,
                "terminal.send",
                |address| json!({"terminal": address, "text": text, "force": false}),
            )
        }

        pub(crate) fn send_attempt(
            &self,
            original: &Identity,
            foreground: &Identity,
            attempt: &str,
            text: &str,
        ) -> Result<()> {
            self.input(
                original,
                foreground,
                true,
                Some(attempt),
                "terminal.send",
                |address| json!({"terminal": address, "text": text, "force": false}),
            )
        }

        pub fn press(
            &self,
            original: &Identity,
            foreground: &Identity,
            adopted: bool,
            key: &str,
        ) -> Result<()> {
            let key = match key {
                "Enter" => "enter",
                "Up" => "up",
                "Down" => "down",
                "C-c" => "ctrl+c",
                key if super::KEYS.contains(&key) => key,
                _ => return Err(Error::refused("key-invalid", &[])),
            };
            self.input(
                original,
                foreground,
                adopted,
                None,
                "terminal.keys",
                |address| json!({"terminal": address, "keys": [key]}),
            )
        }

        pub(crate) fn press_attempt(
            &self,
            original: &Identity,
            foreground: &Identity,
            attempt: &str,
            key: super::ControllerKey,
        ) -> Result<()> {
            let key = match key {
                super::ControllerKey::Enter => "enter",
                super::ControllerKey::Escape => "esc",
            };
            self.input(
                original,
                foreground,
                true,
                Some(attempt),
                "terminal.keys",
                |address| json!({"terminal": address, "keys": [key]}),
            )
        }

        fn input(
            &self,
            original: &Identity,
            foreground: &Identity,
            adopted: bool,
            attempt: Option<&str>,
            method: &'static str,
            params: impl FnOnce(&Address) -> Value,
        ) -> Result<()> {
            #[derive(Deserialize)]
            struct Sent {
                #[serde(rename = "turn")]
                _turn: u64,
            }
            with_connection(Some(&self.core), |rpc, core| {
                guarded_entry(rpc, &core)?;
                let detail = self.require_live(rpc, original)?;
                if let Some(attempt) = attempt {
                    detail.require_attempt(attempt)?;
                } else if adopted {
                    require_label(&detail)?;
                }
                require_foreground(original, foreground)?;
                let _: Sent = rpc.call(method, params(&self.address))?;
                Ok(())
            })
        }

        fn require_live(&self, rpc: &mut Rpc, original: &Identity) -> Result<Detail> {
            let detail = self.detail_on(rpc)?;
            if detail.program(original.pid) == Program::Live
                && matches!(process::still_runs(original), Reading::Live(_))
            {
                Ok(detail)
            } else {
                Err(Error::refused("hc-program-mismatch", &[]))
            }
        }

        /// A stop ends the original terminal only while its recorded process
        /// still holds it. Recovered terminals have a different process.
        pub fn stop(&self, original: &Identity) -> Result<()> {
            with_connection(Some(&self.core), |rpc, _| {
                self.require_live(rpc, original)?;
                let stopped: Detail =
                    rpc.call("terminal.kill", json!({"terminal": self.address}))?;
                if stopped.address == self.address
                    && stopped.program(original.pid) == Program::Stopped
                {
                    Ok(())
                } else {
                    Err(Error::refused("hc-stop-unconfirmed", &[]))
                }
            })
        }

        pub fn capture(&self) -> Result<String> {
            with_connection(Some(&self.core), |rpc, _| self.capture_on(rpc))
        }

        fn capture_on(&self, rpc: &mut Rpc) -> Result<String> {
            #[derive(Deserialize)]
            struct Screen {
                text: String,
            }
            // terminal.read with no history reads the visible screen without
            // scrolling a full-screen app to reconstruct its history.
            let screen: Screen = rpc.call("terminal.read", json!({"terminal": self.address}))?;
            Ok(screen.text)
        }
    }

    impl ControllerTerminal {
        fn require_foreground(&self, rpc: &mut Rpc) -> Result<Detail> {
            let detail = self.terminal.require_live(rpc, &self.original)?;
            require_foreground(&self.original, &self.foreground)?;
            Ok(detail)
        }

        /// Label only after checking the configured recovery entry and
        /// both identities. A separate get, after the write, supplies the
        /// binding proof. An interrupted adoption can retry the same label.
        pub(crate) fn label_for_adoption(&self) -> Result<()> {
            with_connection(Some(&self.terminal.core), |rpc, core| {
                guarded_entry(rpc, &core)?;
                self.require_foreground(rpc)?;
                let _: Detail = rpc.call(
                    "terminal.label",
                    json!({
                        "terminal": self.terminal.address,
                        "labels": { LAUNCH_LABEL: ADOPTED_VALUE }
                    }),
                )?;
                require_label(&self.require_foreground(rpc)?)
            })
        }

        /// Read the recorded terminal relation on its own core. A surviving
        /// original shell and a recovered program are both left in place.
        pub(crate) fn retirement(&self) -> Result<Retirement> {
            with_connection(Some(&self.terminal.core), |rpc, _| {
                let disposition = self
                    .terminal
                    .read_original_retirement(rpc, &self.original)?;
                if matches!(disposition, Retirement::Standing) && ended(&self.foreground)? {
                    Ok(Retirement::ForegroundEnded)
                } else {
                    Ok(disposition)
                }
            })
        }

        /// Distinguish a recovered guard from a new foreground before a
        /// transfer can retire or publish. End proof still comes from the
        /// original and foreground identities saved with the controller.
        pub(crate) fn transfer_retirement(
            &self,
            owns: &dyn Fn(&str) -> bool,
        ) -> Result<Retirement> {
            with_connection(Some(&self.terminal.core), |rpc, core| {
                let detail = self.terminal.exact_detail_on(rpc)?;
                self.transfer_retirement_at(rpc, &core, detail.as_ref(), false, owns)
            })
        }

        fn transfer_retirement_at(
            &self,
            rpc: &mut Rpc,
            core: &Core,
            detail: Option<&Detail>,
            entry_checked: bool,
            owns: &dyn Fn(&str) -> bool,
        ) -> Result<Retirement> {
            use crate::observe::{self, ProcessReading};
            let disposition = TerminalRef::original_retirement_at(detail, &self.original)?;
            let foreground_ended = ended(&self.foreground)?;
            let unread = || Error::refused("hc-foreground-unreadable", &[]);
            if matches!(disposition, Retirement::TerminalAbsent) {
                return if foreground_ended {
                    Ok(disposition)
                } else {
                    Err(unread())
                };
            }
            let detail = detail.ok_or_else(unread)?;
            require_label(detail)?;
            let Some(pid) = detail
                .pid
                .filter(|pid| detail.program(*pid) == Program::Live)
            else {
                return if foreground_ended && matches!(detail.state, State::Finished) {
                    Ok(disposition)
                } else {
                    Err(unread())
                };
            };
            if !entry_checked {
                guarded_entry(rpc, core)?;
            }
            if matches!(disposition, Retirement::Standing)
                && !foreground_ended
                && self.require_foreground(rpc).is_ok()
            {
                return Ok(Retirement::Standing);
            }
            match observe::foreground(pid, owns, None) {
                ProcessReading::Harness { identity } if identity != self.foreground => {
                    Err(Error::refused("hc-foreground-replaced", &[]))
                }
                ProcessReading::ShellsOnly
                    if foreground_ended
                        && matches!(disposition, Retirement::Standing)
                        && !detail.labels.contains_key(ATTEMPT_LABEL) =>
                {
                    Ok(Retirement::ForegroundEnded)
                }
                ProcessReading::ForegroundOther {
                    pid: foreground, ..
                } if foreground_ended && foreground == pid && pid != self.original.pid => {
                    detail.require_recovery_entry(rpc, core)?;
                    Ok(disposition)
                }
                ProcessReading::Unread { cause } => Err(Error::refused(
                    "hc-foreground-unreadable",
                    &[("cause", cause)],
                )),
                ProcessReading::ShellsOnly
                | ProcessReading::HarnessUp
                | ProcessReading::Harness { .. }
                | ProcessReading::ForegroundShell { .. }
                | ProcessReading::ForegroundOther { .. } => Err(unread()),
            }
        }

        /// This is an acting proof. A port, label or pid in isolation gives
        /// no permission to stop the original or a replacement foreground.
        pub(crate) fn require_retirement_target(&self) -> Result<()> {
            with_connection(Some(&self.terminal.core), |rpc, core| {
                guarded_entry(rpc, &core)?;
                require_label(&self.require_foreground(rpc)?)
            })
        }

        pub(crate) fn require_attempt_foreground(&self, attempt: &str) -> Result<()> {
            with_connection(Some(&self.terminal.core), |rpc, core| {
                guarded_entry(rpc, &core)?;
                self.require_foreground(rpc)?.require_attempt(attempt)
            })
        }

        /// Bind a confined local hook to the already published foreground.
        /// The hook may read its process ancestry without reaching the core.
        pub fn serves_hook(&self, owns: &dyn Fn(&str) -> bool) -> Result<bool> {
            if ended(&self.foreground)? {
                return Ok(false);
            }
            let served =
                crate::rows::served_by_here(self.foreground.pid, owns).map_err(|unread| {
                    Error::refused("hc-hook-ancestry-unread", &[("cause", unread.cause)])
                })?;
            Ok(served && !ended(&self.foreground)?)
        }

        /// Whether the same adopted process still holds this guarded
        /// terminal. Loss is terminal; an unavailable proof is unread.
        pub fn live(&self) -> Result<bool> {
            with_connection(Some(&self.terminal.core), |rpc, _| {
                self.terminal
                    .guarded_live_on(rpc, &self.original, Some(&self.foreground))
            })
        }
    }

    fn ended(identity: &Identity) -> Result<bool> {
        match process::still_runs(identity) {
            Reading::Live(_) => Ok(false),
            Reading::Gone => Ok(true),
            Reading::Unreadable { cause } => {
                Err(Error::refused("hc-program-unreadable", &[("cause", cause)]))
            }
        }
    }

    fn live_identity(reading: Reading<Identity>, gone: &'static str) -> Result<Identity> {
        match reading {
            Reading::Live(identity) => Ok(identity),
            Reading::Gone => Err(Error::refused(gone, &[])),
            Reading::Unreadable { cause } => {
                Err(Error::refused("hc-program-unreadable", &[("cause", cause)]))
            }
        }
    }

    fn require_foreground(original: &Identity, foreground: &Identity) -> Result<()> {
        use crate::observe::ProcessReading;
        live_identity(process::still_runs(foreground), "hc-foreground-mismatch")?;
        let reading = crate::observe::foreground(original.pid, &|_| false, Some(foreground));
        match reading {
            ProcessReading::Harness { identity } if identity == *foreground => Ok(()),
            ProcessReading::Unread { cause } => {
                Err(Error::refused("hc-program-unreadable", &[("cause", cause)]))
            }
            ProcessReading::Harness { .. }
            | ProcessReading::ShellsOnly
            | ProcessReading::HarnessUp
            | ProcessReading::ForegroundShell { .. }
            | ProcessReading::ForegroundOther { .. } => {
                Err(Error::refused("hc-foreground-mismatch", &[]))
            }
        }
    }

    fn require_label(detail: &Detail) -> Result<()> {
        if detail
            .labels
            .get(LAUNCH_LABEL)
            .is_some_and(|value| value == ADOPTED_VALUE)
        {
            Ok(())
        } else {
            Err(Error::refused("hc-adoption-label-missing", &[]))
        }
    }

    impl Detail {
        fn require_attempt(&self, attempt: &str) -> Result<()> {
            require_label(self)?;
            if self
                .labels
                .get(ATTEMPT_LABEL)
                .is_none_or(|label| label != attempt)
            {
                return Err(Error::refused("hc-launch-attempt-mismatch", &[]));
            }
            Ok(())
        }

        fn require_recovery_entry(&self, rpc: &mut Rpc, core: &Core) -> Result<()> {
            let approved = guarded_entry(rpc, core)?;
            match (self.argv.as_slice(), approved.as_slice()) {
                ([actual, args @ ..], [expected, approved_args @ ..])
                    if args == approved_args
                        && (actual == expected
                            || (actual == "agent-terminal-shell"
                                && Path::new(expected).file_name()
                                    == Some(OsStr::new(actual)))) =>
                {
                    Ok(())
                }
                _ => Err(entry_refusal("hc-entry-ineligible")),
            }
        }

        fn names_attempt(&self, attempt: &str) -> bool {
            let Some(start) = self.argv.iter().position(|word| word == "--first-start") else {
                return false;
            };
            matches!(&self.argv[start..], [_, separator, shell, flag, _script, argv0, key, ..]
                if separator == "--" && shell == "/bin/sh" && flag == "-c" && argv0 == RECEIPT_ARG0 && key == attempt)
        }
    }

    fn entry_refusal(key: &'static str) -> Error {
        Error::refused(key, &[("provisioning", "FLT-1889/BRAD-362")])
    }

    fn guarded_entry(rpc: &mut Rpc, core: &Core) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Status {
            core: Core,
            pid: u32,
        }
        let status: Status = rpc.call("server.status", json!({}))?;
        if status.core.id != core.id {
            return Err(Error::refused("hc-core-mismatch", &[]));
        }
        let Reading::Live(id) = process::identity(status.pid) else {
            return Err(entry_refusal("hc-config-origin-unreadable"));
        };
        let environment = process_environment(status.pid)
            .filter(|_| matches!(process::still_runs(&id), Reading::Live(_)))
            .ok_or_else(|| entry_refusal("hc-config-origin-unreadable"))?;
        approved_entry(&environment)
    }

    fn approved_entry(environment: &[u8]) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Config {
            shell: Option<Vec<String>>,
        }
        let var = |name: &[u8]| {
            environment.split(|b| *b == 0).find_map(|field| {
                field
                    .strip_prefix(name)
                    .filter(|value| !value.is_empty())
                    .map(OsStr::from_bytes)
            })
        };
        let home = var(b"HOME=")
            .map(Path::new)
            .ok_or_else(|| entry_refusal("hc-config-origin-unreadable"))?;
        let config = var(b"XDG_CONFIG_HOME=").map_or_else(|| home.join(".config"), PathBuf::from);
        if !config.is_absolute() || !home.is_absolute() {
            return Err(entry_refusal("hc-config-origin-unreadable"));
        }
        let file = config.join("herdr-core/config.toml");
        let text = std::fs::read_to_string(file).map_err(|error| {
            entry_refusal(if error.kind() == io::ErrorKind::NotFound {
                "hc-entry-missing"
            } else {
                "hc-entry-unreadable"
            })
        })?;
        let Config { shell } =
            toml::from_str(&text).map_err(|_| entry_refusal("hc-entry-unreadable"))?;
        let Some(mut entry) =
            shell.filter(|words| words.first().is_some_and(|word| !word.is_empty()))
        else {
            return Err(entry_refusal("hc-entry-missing"));
        };
        let owner_entry = home.join(".local/bin/agent-terminal-shell");
        // The deployed Fleet and owner entries implement the recovery
        // contract. A generic shell cannot establish it.
        let executable = match entry.as_slice() {
            [exe, pane, engine]
                if exe == "/opt/fleet/lib/fleet-confine"
                    && pane == "pane"
                    && engine == "--engine" =>
            {
                PathBuf::from(exe)
            }
            [exe] if Path::new(exe) == owner_entry => owner_entry,
            [exe] if exe == "agent-terminal-shell" => {
                let first = var(b"PATH=").and_then(|path| {
                    std::env::split_paths(path)
                        .map(|dir| dir.join(exe))
                        .find(|file| executable(file))
                });
                if first.as_ref() != Some(&owner_entry) {
                    return Err(entry_refusal("hc-entry-ineligible"));
                }
                owner_entry
            }
            _ => return Err(entry_refusal("hc-entry-ineligible")),
        };
        if !self::executable(&executable) {
            return Err(entry_refusal("hc-entry-unreadable"));
        }
        entry[0] = executable
            .into_os_string()
            .into_string()
            .map_err(|_| entry_refusal("hc-entry-ineligible"))?;
        Ok(entry)
    }

    fn executable(file: &Path) -> bool {
        std::fs::metadata(file)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    #[cfg(target_os = "linux")]
    fn process_environment(pid: u32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/environ")).ok()
    }

    #[cfg(target_os = "macos")]
    #[allow(
        unsafe_code,
        reason = "Darwin exposes a process's NUL-separated environment through sysctl"
    )]
    fn process_environment(pid: u32) -> Option<Vec<u8>> {
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            i32::try_from(pid).ok()?,
        ];
        let read = |buffer: *mut libc::c_void, length: &mut usize| {
            // SAFETY: the MIB and length are initialized, aligned stack
            // values limited to this call. `buffer` is null for a size query
            // or uniquely borrowed initialized storage for `*length` bytes.
            // sysctl copies bytes without taking ownership or retaining any
            // pointer. The buffers are local and shared with no other thread.
            unsafe {
                libc::sysctl(mib.as_mut_ptr(), 3, buffer, length, std::ptr::null_mut(), 0) == 0
            }
        };
        let mut read = read;
        let mut length = 0;
        if !read(std::ptr::null_mut(), &mut length) {
            return None;
        }
        let mut bytes = vec![0u8; length];
        if !read(bytes.as_mut_ptr().cast(), &mut length) || length > bytes.len() {
            return None;
        }
        bytes.truncate(length);
        macos_exec_environment(&bytes)
    }

    #[cfg(any(target_os = "macos", test))]
    fn macos_exec_environment(bytes: &[u8]) -> Option<Vec<u8>> {
        let argc = i32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
        let words = bytes.get(4..)?;
        let path_end = words.iter().position(|b| *b == 0)?;
        let argv_begin = words.get(path_end..)?.iter().position(|b| *b != 0)? + path_end;
        let mut rest = words.get(argv_begin..)?;
        for index in 0..usize::try_from(argc).ok()? {
            let end = rest.iter().position(|b| *b == 0)?;
            // Herdr's launchd core restores its environment after exec.
            // Darwin exposes the exec environment, so it cannot identify that core's config.
            if index == 1 && &rest[..end] == b"--hc-launchd" {
                return None;
            }
            rest = rest.get(end + 1..)?;
        }
        Some(rest.to_vec())
    }

    /// Match the host-owned endpoint selection in herdr-core v0.1.21,
    /// crates/herdr-core/src/paths.rs and platform/unix.rs. Subsequent calls
    /// use the saved socket and verify the core's hello before any effect.
    fn selected_socket() -> Result<PathBuf> {
        if let Some(socket) = endpoint_env("HC_SOCKET") {
            return absolute_socket(socket);
        }
        let home = endpoint_env("HOME").unwrap_or_else(|| PathBuf::from("/"));
        let config = endpoint_env("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        #[derive(Deserialize)]
        struct Config {
            socket: Option<PathBuf>,
        }
        let path = config.join("herdr-core/config.toml");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let config: Config = toml::from_str(&text).map_err(|error| {
                    Error::refused(
                        "hc-selector-invalid",
                        &[
                            ("path", &path.display().to_string()),
                            ("cause", error.message()),
                        ],
                    )
                })?;
                if let Some(socket) = config.socket {
                    return absolute_socket(socket);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::io("hc-selector-unreadable", &path, error)),
        }
        let session = std::env::var("HC_SESSION").unwrap_or_default();
        let session = session.trim();
        let session = if session.is_empty() {
            "default"
        } else {
            session
        };
        if session == "."
            || session == ".."
            || session
                .chars()
                .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
        {
            return Err(Error::refused("hc-session-invalid", &[]));
        }
        let state = endpoint_env("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
        let run = match endpoint_env("XDG_RUNTIME_DIR") {
            Some(path) => Some(path),
            None => {
                let path = Path::new("/run/user").join(super::tmux::own_uid()?);
                path.is_dir().then_some(path)
            }
        };
        let dir = run.map_or_else(
            || state.join("herdr-core").join(session),
            |run| run.join("herdr-core"),
        );
        absolute_socket(dir.join(format!("{session}.sock")))
    }

    fn endpoint_env(key: &str) -> Option<PathBuf> {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    fn absolute_socket(path: PathBuf) -> Result<PathBuf> {
        std::path::absolute(&path).map_err(|error| Error::io("hc-socket", &path, error))
    }

    fn open_socket(path: &Path) -> Result<UnixStream> {
        UnixStream::connect(path).map_err(|error| Error::io("hc-connect", path, error))
    }

    fn with_selected_socket<T>(operation: impl FnOnce(&mut Rpc, Core) -> Result<T>) -> Result<T> {
        with_socket(selected_socket()?, None, READ_TIMEOUT, operation)
    }

    fn with_socket<T>(
        path: PathBuf,
        expected: Option<&Core>,
        timeout: Duration,
        operation: impl FnOnce(&mut Rpc, Core) -> Result<T>,
    ) -> Result<T> {
        checked(open_socket(&path)?, expected, timeout, |rpc, mut core| {
            core.socket = Some(path);
            operation(rpc, core)
        })
    }

    fn with_connection<T>(
        expected: Option<&Core>,
        operation: impl FnOnce(&mut Rpc, Core) -> Result<T>,
    ) -> Result<T> {
        with_connection_timeout(expected, READ_TIMEOUT, operation)
    }

    fn with_connection_timeout<T>(
        expected: Option<&Core>,
        timeout: Duration,
        operation: impl FnOnce(&mut Rpc, Core) -> Result<T>,
    ) -> Result<T> {
        if let Some(path) = expected.and_then(|core| core.socket.as_deref()) {
            return checked(open_socket(path)?, expected, timeout, operation);
        }
        let (mut child, socket) = start_hc_connect()?;
        match checked(socket, expected, timeout, operation) {
            Err(
                error @ Error::External {
                    operation: "hello", ..
                },
            ) => Err(child.connect_error(error)),
            result => result,
        }
    }

    fn checked<T>(
        socket: UnixStream,
        expected: Option<&Core>,
        timeout: Duration,
        operation: impl FnOnce(&mut Rpc, Core) -> Result<T>,
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct Hello {
            core: Core,
            version: String,
            generation: u32,
            framed: bool,
        }

        let mut rpc = Rpc {
            stream: BufReader::new(socket),
            id: 0,
            deadline: Instant::now() + timeout,
        };
        let hello: Hello = rpc.call("hello", json!({"generation": GENERATION}))?;
        if hello.generation != GENERATION || hello.framed || hello.core.id.is_empty() {
            return Err(Error::refused("hc-hello-invalid", &[]));
        }
        if !supported_version(&hello.version) {
            return Err(Error::refused(
                "hc-version-unsupported",
                &[("minimum", MINIMUM_VERSION)],
            ));
        }
        if expected.is_some_and(|core| core.id != hello.core.id) {
            return Err(Error::refused("hc-core-mismatch", &[]));
        }
        let core = expected.cloned().unwrap_or(hello.core);
        operation(&mut rpc, core)
    }

    fn supported_version(version: &str) -> bool {
        let mut components = version.split('.');
        let next = |parts: &mut std::str::Split<'_, char>| parts.next()?.parse::<u32>().ok();
        match (
            next(&mut components),
            next(&mut components),
            next(&mut components),
            components.next(),
        ) {
            (Some(major), Some(minor), Some(patch), None) => (major, minor, patch) >= (0, 1, 21),
            _ => false,
        }
    }

    struct Rpc {
        stream: BufReader<UnixStream>,
        id: u64,
        deadline: Instant,
    }

    fn refusal_key(method: &str, kind: &str, message: &str, hint: &str) -> &'static str {
        match (method, kind) {
            ("terminal.get", "not_found") => "hc-terminal-not-found",
            // Herdr v0.1.21–0.1.22 api/run.rs rejects these before allocation.
            ("terminal.run", "invalid_params" | "name_taken" | "invalid_template" | "config") => {
                "hc-launch-refused"
            }
            // run.rs::start uses these pairs before allocation. The same kind
            // from runtime.rs::flush_saved can follow a successful spawn.
            ("terminal.run", "unavailable")
                if (message.starts_with("no holder: ")
                    && hint.starts_with("run hc server restart on this machine, then retry;"))
                    || (message
                        == "no holder: the holder disconnected before the terminal could start"
                        && hint.starts_with("retry; if it keeps failing,"))
                    || (message == "the core is stopping"
                        && hint == "run it again once it has stopped") =>
            {
                "hc-launch-refused"
            }
            ("terminal.send", "blocked") => "hc-input-blocked",
            ("terminal.send", "finished" | "not_found") => "hc-input-unsent",
            // Herdr 0.1.21–0.1.22 check_program and settle refuse these
            // before type_in writes input. Other unavailable replies may
            // follow a paste and must wait for its native receipt.
            ("terminal.send", "unavailable")
                if (message.ends_with(" is lost, waiting for its new shell")
                    && hint == "retry after the restarted event")
                    || message
                        .strip_suffix(" is still starting: its output has not settled")
                        .is_some_and(|address| {
                            hint.strip_prefix("nothing was typed; check hc read ")
                                .and_then(|tail| tail.strip_suffix(", then retry"))
                                == Some(address)
                        }) =>
            {
                "hc-input-unsent"
            }
            ("terminal.keys", "invalid_params" | "finished" | "not_found") => "hc-input-unsent",
            ("terminal.keys", _) => "hc-key-unconfirmed",
            ("hello", "unsupported_generation") => "hc-generation-unsupported",
            _ => "hc-request-refused",
        }
    }

    impl Rpc {
        fn call<T: DeserializeOwned>(&mut self, method: &'static str, params: Value) -> Result<T> {
            self.id += 1;
            let mut request = serde_json::to_vec(
                &json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}),
            )
            .expect("a JSON value encodes");
            request.push(b'\n');
            let external = |e: io::Error| Error::External {
                program: "hc",
                operation: method,
                cause: e.to_string(),
            };
            self.write_request(&request).map_err(external)?;
            // api.rs::terminal_keys types before persistence and the reply.
            let unanswered = |error: Error| {
                if method == "terminal.keys" {
                    Error::refused("hc-key-unconfirmed", &[("cause", error.key())])
                } else {
                    error
                }
            };
            let reply = self.read_reply().map_err(|e| unanswered(external(e)))?;
            let invalid = || unanswered(Error::refused("hc-reply-invalid", &[("method", method)]));
            let reply: Value = serde_json::from_slice(&reply).map_err(|_| invalid())?;
            if reply["jsonrpc"] != "2.0" || reply["id"] != self.id {
                return Err(invalid());
            }
            match (reply.get("result"), reply.get("error")) {
                (Some(result), None) => T::deserialize(result).map_err(|_| invalid()),
                (None, Some(error)) => {
                    let kind = error["data"]["kind"].as_str().unwrap_or_default();
                    let message = error["message"].as_str().unwrap_or_default();
                    let hint = error["data"]["hint"].as_str().unwrap_or_default();
                    Err(Error::refused(
                        refusal_key(method, kind, message, hint),
                        &[
                            ("method", method),
                            ("kind", &super::hc_diagnostic(kind)),
                            ("message", &super::hc_diagnostic(message)),
                            ("hint", &super::hc_diagnostic(hint)),
                        ],
                    ))
                }
                _ => Err(invalid()),
            }
        }

        fn remaining(&self) -> io::Result<Duration> {
            self.deadline
                .checked_duration_since(Instant::now())
                .filter(|time| !time.is_zero())
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "Herdr request timed out"))
        }

        fn write_request(&mut self, mut request: &[u8]) -> io::Result<()> {
            while !request.is_empty() {
                let remaining = self.remaining()?;
                let stream = self.stream.get_mut();
                stream.set_write_timeout(Some(remaining))?;
                let written = stream.write(request)?;
                if written == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                request = &request[written..];
            }
            Ok(())
        }

        fn read_reply(&mut self) -> io::Result<Vec<u8>> {
            let mut reply = Vec::new();
            loop {
                self.stream
                    .get_ref()
                    .set_read_timeout(Some(self.remaining()?))?;
                let buffer = self.stream.fill_buf()?;
                if buffer.is_empty() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let newline = buffer.iter().position(|byte| *byte == b'\n');
                let end = newline.map_or(buffer.len(), |at| at + 1);
                reply.extend_from_slice(&buffer[..end]);
                self.stream.consume(end);
                if newline.is_some() {
                    return Ok(reply);
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn launchd_core_exec_environment_cannot_prove_its_config() {
            let environment = b"HOME=/fixture\0XDG_CONFIG_HOME=/fixture/config\0";
            for (argc, arguments, expected) in [
                (2_i32, b"serve\0".as_slice(), Some(environment.to_vec())),
                (
                    3_i32,
                    b"--hc-launchd\0/fixture/launch.sock\0".as_slice(),
                    None,
                ),
            ] {
                let mut bytes = argc.to_ne_bytes().to_vec();
                bytes.extend_from_slice(b"/fixture/hc\0\0/fixture/hc\0");
                bytes.extend_from_slice(arguments);
                bytes.extend_from_slice(environment);
                assert_eq!(macos_exec_environment(&bytes), expected);
            }
        }

        #[test]
        fn unavailable_send_only_proves_no_paste_for_the_known_pre_input_refusals() {
            for (message, hint, expected) in [
                (
                    "t7 is lost, waiting for its new shell",
                    "retry after the restarted event",
                    "hc-input-unsent",
                ),
                (
                    "t7 is still starting: its output has not settled",
                    "nothing was typed; check hc read t7, then retry",
                    "hc-input-unsent",
                ),
                (
                    "t7 is still starting: its output has not settled",
                    "nothing was typed; check hc read t8, then retry",
                    "hc-request-refused",
                ),
                ("request unavailable", "", "hc-request-refused"),
            ] {
                let key = refusal_key("terminal.send", "unavailable", message, hint);
                assert_eq!(key, expected, "{message}");
                assert_eq!(
                    super::super::paste_was_unsent(&Error::refused(key, &[])),
                    expected == "hc-input-unsent"
                );
            }
        }

        #[test]
        fn checked_herdr_connection_refuses_without_issuing_the_request() {
            for (version, actual, expected, refusal) in [
                ("0.1.21", "recorded", "recorded", None),
                (
                    "0.1.19",
                    "recorded",
                    "recorded",
                    Some("hc-version-unsupported"),
                ),
                ("0.1.22", "another", "recorded", Some("hc-core-mismatch")),
                ("0.1.22", "", "recorded", Some("hc-hello-invalid")),
            ] {
                let (client, relay) = UnixStream::pair().unwrap();
                let mut mock = BufReader::new(relay);
                mock.get_ref().set_read_timeout(Some(READ_TIMEOUT)).unwrap();
                let peer = std::thread::spawn(move || {
                    let mut line = String::new();
                    mock.read_line(&mut line).unwrap();
                    let hello: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(hello["method"], "hello");
                    assert_eq!(hello["params"]["generation"], 1);
                    writeln!(
                        mock.get_mut(),
                        "{}",
                        json!({
                            "jsonrpc": "2.0", "id": hello["id"], "result": {
                                "core": {"id": actual}, "version": version,
                                "generation": 1, "framed": false,
                            },
                        })
                    )
                    .unwrap();
                    line.clear();
                    if mock.read_line(&mut line).unwrap() == 0 {
                        return false;
                    }
                    let request: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["method"], "terminal.get");
                    assert_eq!(request["params"]["terminal"], "t7");
                    writeln!(
                        mock.get_mut(),
                        "{}",
                        json!({
                            "jsonrpc": "2.0", "id": request["id"], "result": {"address": "t7"},
                        })
                    )
                    .unwrap();
                    true
                });
                let core = Core {
                    id: expected.into(),
                    socket: None,
                };
                let result = checked(client, Some(&core), READ_TIMEOUT, |rpc, _| {
                    rpc.call::<Value>("terminal.get", json!({"terminal": "t7"}))
                });
                let sent = peer.join().unwrap();
                assert_eq!(sent, refusal.is_none(), "{version} {actual}");
                match refusal {
                    Some(key) => assert_eq!(result.unwrap_err().key(), key),
                    None => assert_eq!(result.unwrap()["address"], "t7"),
                }
            }
        }

        #[test]
        fn herdr_launch_rechecks_stale_terminal_details_after_process_exit() {
            let attempt = "1-1";
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("hc");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let terminal: TerminalRef = serde_json::from_value(json!({
                "core": {"id": "fixture", "socket": socket}, "address": "t7",
            }))
            .unwrap();
            let mut child = std::process::Command::new("/bin/sh")
                .args(["-c", "exit 3"])
                .spawn()
                .unwrap();
            let pid = child.id();
            // Keep the exited child unreaped until the launch read is done,
            // so its PID cannot be reused between the process and core reads.
            let deadline = Instant::now() + READ_TIMEOUT;
            while !matches!(process::identity(pid), Reading::Gone) {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    child.wait().unwrap();
                    panic!("the fixture process did not exit");
                }
                std::thread::sleep(Duration::from_millis(10));
            }

            let peer = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
                let mut stream = BufReader::new(stream);
                let argv = json!([
                    "guard",
                    "--first-start",
                    "--",
                    "/bin/sh",
                    "-c",
                    "exit 3",
                    RECEIPT_ARG0,
                    attempt,
                ]);
                let live = json!({
                    "address": "t7", "pid": pid, "state": "live", "argv": argv, "labels": {},
                });
                let exited = json!({
                    "address": "t7", "state": "finished", "reason": "exited", "exit_code": 3,
                    "argv": argv, "labels": {},
                });
                let hello = json!({
                    "core": {"id": "fixture"}, "version": "0.1.21", "generation": 1,
                    "framed": false,
                });
                let mut line = String::new();
                for result in [hello, live.clone(), live, exited] {
                    line.clear();
                    if stream.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    let request: Value = serde_json::from_str(&line).unwrap();
                    writeln!(
                        stream.get_mut(),
                        "{}",
                        json!({
                            "jsonrpc": "2.0", "id": request["id"], "result": result,
                        })
                    )
                    .unwrap();
                }
            });

            let result = terminal.launch_disposition(attempt, pid, false);
            assert_eq!(child.wait().unwrap().code(), Some(3));
            match result {
                Ok(LaunchDisposition::Ended(cause)) => assert_eq!(cause, "hc-program-exited"),
                Ok(LaunchDisposition::Live(_)) => panic!("the exited launch was reported live"),
                Err(error) => panic!("launch exit refused as {}", error.key()),
            }
            peer.join().unwrap();
        }

        #[test]
        fn herdr_records_reject_names_and_remote_addresses() {
            for (address, local) in [
                ("t7", true),
                ("t1b", true),
                ("t0", false),
                ("t1l", false),
                ("me/t7", false),
                ("t7/t7", false),
                ("worker", false),
            ] {
                let value = json!({"core": {"id": "expected"}, "address": address});
                assert_eq!(
                    serde_json::from_value::<TerminalRef>(value).is_ok(),
                    local,
                    "{address}"
                );
            }
        }

        #[test]
        fn herdr_detail_preserves_the_original_program_outcome() {
            for (state, pid, reason, signal, exit_code, expected) in [
                ("live", Some(51), None, None, None, Program::Live),
                ("live", Some(72), None, None, None, Program::Lost),
                ("live", None, Some("holder_lost"), None, None, Program::Lost),
                (
                    "live",
                    None,
                    Some("stopped_by_restart"),
                    None,
                    None,
                    Program::Lost,
                ),
                (
                    "live",
                    None,
                    Some("spawn_pending"),
                    None,
                    None,
                    Program::Unreadable,
                ),
                (
                    "finished",
                    None,
                    Some("server_stop"),
                    None,
                    None,
                    Program::Lost,
                ),
                (
                    "finished",
                    None,
                    Some("signaled"),
                    Some(9),
                    None,
                    Program::Lost,
                ),
                (
                    "finished",
                    None,
                    Some("exited"),
                    Some(9),
                    None,
                    Program::Lost,
                ),
                (
                    "finished",
                    None,
                    Some("exited"),
                    None,
                    Some(3),
                    Program::Exited { code: 3 },
                ),
                (
                    "finished",
                    None,
                    Some("killed"),
                    Some(15),
                    None,
                    Program::Stopped,
                ),
                ("finished", None, None, None, None, Program::Unreadable),
            ] {
                let detail: Detail = serde_json::from_value(json!({
                    "address": "t7", "state": state, "reason": reason, "pid": pid,
                    "exit_code": exit_code, "signal": signal, "labels": {},
                }))
                .unwrap();
                assert_eq!(detail.program(51), expected, "{detail:?}");
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ControllerKey {
    Enter,
    Escape,
}

pub(crate) use herdr::LaunchDisposition as HerdrLaunchDisposition;
pub(crate) use herdr::RECEIPT_ARG0 as HERDR_RECEIPT_ARG0;
pub(crate) use herdr::Retirement as HerdrRetirement;
pub(crate) use herdr::SOCKET_REFUSAL_EXIT as HERDR_SOCKET_REFUSAL_EXIT;
pub use herdr::{
    Address as HerdrAddress, ControllerTerminal as HerdrController, Core as HerdrCore,
    Detail as HerdrDetail, Foreground as HerdrForeground, MANAGED_VAR as HERDR_MANAGED_VAR,
    Program as HerdrProgram, READ_TIMEOUT as HERDR_READ_TIMEOUT,
    TERMINAL_VAR as HERDR_TERMINAL_VAR, TerminalRef as HerdrTerminal,
};

#[cfg(test)]
pub(crate) use tmux::Private;
pub(crate) use tmux::set_exit_retention;
pub use tmux::{
    Close, KEYS, Loaded, PANE_DEAD, Pane, PaneFields, PaneState, Server, Started, VERSION_MISMATCH,
    WindowFailed, ambient_socket, capture, default_socket, inherited, keep_on_exit, kill_pane,
    kill_server, kill_window, list_windows, load_line, lone_idle_shell_pane, new_session,
    new_window, pane_fields, pane_state, recorded_server, send_key, send_line, server,
    server_absent, session_present, set_window_option, sole_idle_shell, start_private_server,
};
pub(crate) use tmux::{RetiredPane, close_dead_pane, follow_window, new_window_exact, socket_dir};

/// A pane identity in a standalone launch record. The CLI and fleet use
/// their existing pane layouts independently of this disk format.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct RecordedPane<P = Pane> {
    // Earlier version 1 writers omit the tag, including when they rewrite
    // a record after a re-pin. An explicit tag must name a supported host.
    #[serde(default)]
    host: RecordedHost,
    #[serde(flatten)]
    pane: P,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum RecordedHost {
    #[default]
    Tmux,
}

impl<P> RecordedPane<P> {
    pub fn tmux(pane: P) -> Self {
        Self {
            host: RecordedHost::Tmux,
            pane,
        }
    }

    pub fn into_pane(self) -> P {
        self.pane
    }
}

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::error::{Error, Result};

/// Who asked for a run: the name a failure reports, the step it was on and
/// the duty the start is counted under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caller {
    /// The program as the caller knows it, the name a failure reports.
    pub program: &'static str,
    pub operation: &'static str,
    /// The duty the start is counted under; `None` counts it under the
    /// executable's name alone.
    pub tag: Option<&'static str>,
}

/// A run that gave no `Output`.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The executable never started; the error's kind tells a program
    /// missing from `PATH` from the rest.
    Spawn(std::io::Error),
    /// The process group could not be armed, so the program never started.
    GroupGuard(std::io::Error),
    /// It started and gave no answer within the bound, or a pipe could not
    /// be read.
    Answer(String),
    /// The working directory asked for cannot be entered; nothing started.
    /// Read before the spawn, since a child's failed `chdir` reports the
    /// same `NotFound` as a missing executable.
    Cwd(String),
}

impl Failed {
    pub fn cause(&self) -> String {
        match self {
            Failed::Spawn(e) => e.to_string(),
            Failed::GroupGuard(e) => format!("could not arm the host process group: {e}"),
            Failed::Answer(cause) | Failed::Cwd(cause) => cause.clone(),
        }
    }

    pub fn into_error(self, caller: Caller) -> Error {
        let cause = self.cause();
        match self {
            Failed::Spawn(_) | Failed::GroupGuard(_) | Failed::Cwd(_) => Error::NotStarted {
                program: caller.program,
                operation: caller.operation,
                cause,
            },
            Failed::Answer(_) => Error::External {
                program: caller.program,
                operation: caller.operation,
                cause,
            },
        }
    }
}

/// One key of the start counter: the executable's file name and the
/// caller's tag.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StartKey {
    pub program: String,
    pub tag: Option<&'static str>,
}

/// Every process the runner has started in this process since it began or
/// since the last `reset_counts`, by key. The total is the sum over keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts(BTreeMap<StartKey, u64>);

impl Counts {
    pub fn total(&self) -> u64 {
        self.0.values().sum()
    }

    pub fn of(&self, program: &str, tag: Option<&'static str>) -> u64 {
        let key = StartKey {
            program: program.to_owned(),
            tag,
        };
        self.0.get(&key).copied().unwrap_or(0)
    }

    pub fn by_key(&self) -> impl Iterator<Item = (&StartKey, u64)> {
        self.0.iter().map(|(key, n)| (key, *n))
    }
}

// One lock over the whole map, not an atomic per key: the key set is open
// (any executable name), so there is no table to hold atomics in before
// the first start, and a snapshot read under the same lock is consistent
// across keys. The guarded work is one map increment beside a fork+exec.
// A panic cannot leave the map half-updated, so a poisoned lock is read
// through.
static STARTS: Mutex<BTreeMap<StartKey, u64>> = Mutex::new(BTreeMap::new());

fn count_start(executable: &OsStr, tag: Option<&'static str>) {
    let program = Path::new(executable)
        .file_name()
        .unwrap_or(executable)
        .to_string_lossy()
        .into_owned();
    let mut starts = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
    *starts.entry(StartKey { program, tag }).or_insert(0) += 1;
}

/// A snapshot of the start counter.
pub fn counts() -> Counts {
    Counts(
        STARTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
    )
}

/// Zero the start counter, so a measurement window starts from nothing.
pub fn reset_counts() {
    STARTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Where a child runs: its working directory and what its environment adds
/// to the runtime's own. The default is the runtime's own directory and
/// environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct Place<'a> {
    /// The child's working directory; `None` is the runtime's own. It is
    /// read before anything starts: a directory that cannot be entered fails
    /// the run with its cause, and no process starts or is counted.
    pub cwd: Option<&'a Path>,
    /// Added to the environment the child inherits, in order, so a name
    /// given twice takes its last value. Nothing is removed: a child that
    /// runs a shell script still reads `PATH`, `HOME` and the harness
    /// variables.
    pub env: &'a [(&'a str, &'a OsStr)],
}

/// Every external program this crate drives starts here: prompts closed,
/// a bound on every call, every start counted. `program` is the executable
/// as found on `PATH` and the name a failure reports.
pub(crate) fn run_with(
    program: &'static str,
    operation: &'static str,
    args: &[&str],
    env: &[(&str, &OsStr)],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: None,
    };
    let place = Place { cwd: None, env };
    start(
        caller,
        OsStr::new(program),
        args,
        place,
        stdin,
        false,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// The same runner for an executable named by path, for a consumer crate
/// that drives a program at a configured location: `program` is the name
/// a failure reports, `executable` what runs. The child inherits the
/// caller's environment plus `env`.
pub fn run(
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: None,
    };
    start(
        caller,
        executable.as_os_str(),
        args,
        Place::default(),
        None,
        false,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// `run` with the start counted under `tag` as well as the executable's
/// name: a short static label for the duty that asked, so a measurement
/// reads starts per duty.
pub fn run_tagged(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    timeout: Duration,
) -> Result<Output> {
    run_tagged_in(
        tag,
        program,
        executable,
        operation,
        args,
        Place::default(),
        timeout,
    )
}

/// `run_tagged` with the child started in `place`: for a program that takes
/// its repository from the directory it runs in, or a shell script that
/// reads its subject from a variable. The same spawn site, bound and count
/// as every run.
pub fn run_tagged_in(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: Some(tag),
    };
    start(
        caller,
        executable.as_os_str(),
        args,
        place,
        None,
        false,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// `run_tagged_in` with a new process group even inside another timed group.
/// This call owns the deadline for default calls that join its child's group.
pub fn run_tagged_in_own_group(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: Some(tag),
    };
    start(
        caller,
        executable.as_os_str(),
        args,
        place,
        None,
        true,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// `run_tagged_in` with `stdin` fed to the child: for a program that takes
/// its subject on its standard input, such as a provider's `put`. The same
/// spawn site, bound and count as every run.
#[allow(clippy::too_many_arguments)]
pub fn run_tagged_fed(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    stdin: &[u8],
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: Some(tag),
    };
    start(
        caller,
        executable.as_os_str(),
        args,
        place,
        Some(stdin),
        false,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// `run_tagged_fed` with the child leading its own process group: a group
/// signal to the caller (a hook's `timeout` ending the runtime) does not
/// reach the child. Where `hold` is given, the child's stdin stays open
/// after `stdin` is written, for a server that stops at the end of its
/// input before it answers. The same spawn site, bound and count.
#[allow(clippy::too_many_arguments)]
pub fn run_tagged_fed_own_group(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    stdin: &[u8],
    hold: Option<Hold>,
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: Some(tag),
    };
    spawn(
        caller,
        executable.as_os_str(),
        args,
        place,
        Some((stdin, hold)),
        true,
        None,
        false,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// `run_tagged_in` with the child's whole environment `place.env`, nothing
/// inherited: for a client whose answer the caller reads by its text, so no
/// setting of the caller's own (a logging level, a locale) changes what it
/// prints, and for a check that must read only the sources it is handed.
pub fn run_tagged_alone(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    timeout: Duration,
) -> Result<Output> {
    let caller = Caller {
        program,
        operation,
        tag: Some(tag),
    };
    spawn(
        caller,
        executable.as_os_str(),
        args,
        place,
        None,
        false,
        None,
        true,
        timeout,
    )
    .map_err(|failed| failed.into_error(caller))
}

/// How long a fed child's stdin stays open once its bytes are written:
/// until its standard output so far is `answered`, it closes that output
/// or exits, or `limit` passes.
#[derive(Debug, Clone, Copy)]
pub struct Hold {
    pub answered: fn(&[u8]) -> bool,
    pub limit: Duration,
}

/// A child the runner started and does not wait on: its standard input
/// and output are the null device, its standard error the file the caller
/// opened for it or the null device, and no pipe of this process reaches
/// it, so it outlives the caller. The caller reads it through the process
/// identity reader and may reap it by this handle once it has exited; a
/// handle dropped while the child runs leaves it running and hands it to a
/// thread that reaps it when it exits, so a long-lived launcher keeps no
/// zombie per job it started.
pub struct Detached {
    /// `None` only once the handle is dropped.
    child: Option<std::process::Child>,
}

impl Detached {
    fn child(&mut self) -> &mut std::process::Child {
        self.child.as_mut().expect("a live handle holds its child")
    }

    pub fn pid(&self) -> u32 {
        self.child
            .as_ref()
            .expect("a live handle holds its child")
            .id()
    }

    pub fn exited(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child().try_wait()
    }

    pub fn reap(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child().wait()
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            reap_when_exited(child);
        }
    }
}

fn reap_when_exited(mut child: Child) {
    if matches!(child.try_wait(), Ok(None)) {
        // A thread that cannot be started leaves the child a zombie
        // until this process exits, which is all a reap would end.
        let _ = std::thread::Builder::new()
            .name("host-reap".to_owned())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

/// Start `executable` in `place` as a [`Detached`] child, counted under
/// `tag` as every run is, with `stderr` as its standard error where the
/// caller hands a file. The spawn is the one site a detached process starts
/// at; a spawn that fails is `not-started` with its cause and counts
/// nothing.
pub fn start_detached(
    tag: &'static str,
    program: &'static str,
    executable: &Path,
    operation: &'static str,
    args: &[&str],
    place: Place,
    stderr: Option<std::fs::File>,
) -> Result<Detached> {
    spawn_detached(
        Caller {
            program,
            operation,
            tag: Some(tag),
        },
        executable,
        args,
        place,
        stderr,
        DetachedGroup::Independent,
    )
}

/// The recorded job's group is created by `setsid`, which must enter the
/// new session without forking so the child PID is the record's leader.
pub(crate) fn start_recorded_session(
    args: &[&str],
    stderr: Option<std::fs::File>,
) -> Result<Detached> {
    spawn_detached(
        Caller {
            program: "setsid",
            operation: "launch",
            tag: Some("job"),
        },
        Path::new("setsid"),
        args,
        Place::default(),
        stderr,
        DetachedGroup::RecordedSession,
    )
}

enum DetachedGroup {
    Independent,
    RecordedSession,
}

fn spawn_detached(
    caller: Caller,
    executable: &Path,
    args: &[&str],
    place: Place,
    stderr: Option<std::fs::File>,
    group: DetachedGroup,
) -> Result<Detached> {
    if let Some(cwd) = place.cwd {
        enterable(cwd).map_err(|failed| failed.into_error(caller))?;
    }
    let mut command = Command::new(executable);
    command.args(args);
    if let Some(cwd) = place.cwd {
        command.current_dir(cwd);
    }
    for (name, value) in place.env {
        command.env(name, value);
    }
    match group {
        DetachedGroup::Independent => command.env_remove(TIMED_GROUP),
        DetachedGroup::RecordedSession => command.env(TIMED_GROUP, RECORDED_SESSION),
    };
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command.stderr(match stderr {
        Some(file) => Stdio::from(file),
        None => Stdio::null(),
    });
    let child = command
        .spawn()
        .map_err(|e| Failed::Spawn(e).into_error(caller))?;
    count_start(executable.as_os_str(), caller.tag);
    Ok(Detached { child: Some(child) })
}

/// `cwd` as a directory a child can start in. Read three-valued through
/// `metadata`: an unreadable directory is its own cause, never absent.
fn enterable(cwd: &Path) -> std::result::Result<(), Failed> {
    let cause = match std::fs::metadata(cwd) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => "not a directory".to_owned(),
        Err(e) => e.to_string(),
    };
    Err(Failed::Cwd(format!(
        "working directory {}: {cause}",
        cwd.display()
    )))
}

/// Start `executable` in `place`, count it, and read its whole answer
/// within `timeout`; a fed child's stdin closes once its bytes are written.
/// Default calls can join a marked group that already has an owner.
/// A call that requests its own group always owns a separate deadline.
pub(crate) fn start(
    caller: Caller,
    executable: &OsStr,
    args: &[&str],
    place: Place,
    stdin: Option<&[u8]>,
    own_group: bool,
    timeout: Duration,
) -> std::result::Result<Output, Failed> {
    spawn(
        caller,
        executable,
        args,
        place,
        stdin.map(|bytes| (bytes, None)),
        own_group,
        None,
        false,
        timeout,
    )
}

/// The one group step: the process `command` runs leads a new process group
/// of its own, set by `setpgid(0, 0)` just before its exec, with no fork of
/// its own, on every unix std supports.
fn lead_group(command: &mut Command) {
    command.process_group(0);
}

// Reserved for groups owned by a timed call or a recorded job.
const TIMED_GROUP: &str = "KENDEX_HOST_TIMED_GROUP";
const RECORDED_SESSION: &str = "recorded-session";
const GUARDED_GROUP: &str = "guarded";

enum InheritedGroup {
    Borrowed(libc::pid_t),
    Guarded,
}

#[allow(
    unsafe_code,
    reason = "read the kernel's process-group and parent identities"
)]
fn inherited_timed_group(marker: &OsStr) -> Option<InheritedGroup> {
    let marker = marker.to_str()?;
    // SAFETY: Both functions read kernel process metadata with no pointer
    // arguments or caller-owned state and are thread-safe.
    let (group, parent) = unsafe { (libc::getpgrp(), libc::getppid()) };
    if group <= 1 {
        return None;
    }
    if marker == RECORDED_SESSION {
        return leads_session().then_some(InheritedGroup::Borrowed(group));
    }
    let (kind, pid) = marker.split_once(':')?;
    let pid = pid.parse::<libc::pid_t>().ok()?;
    match kind {
        // The explicit launcher knows its own PID before spawning, and
        // the newly isolated child leads the group after exec.
        "parent" if pid == parent && group as u32 == std::process::id() => {
            Some(InheritedGroup::Borrowed(group))
        }
        // Default children may also invoke the host runner, in the same group.
        "group" if pid == group => Some(InheritedGroup::Borrowed(group)),
        // A nested runtime owns its own deadline. Its lifelines close
        // when the enclosing guard stops it.
        GUARDED_GROUP if pid == group => Some(InheritedGroup::Guarded),
        _ => None,
    }
}

#[allow(unsafe_code, reason = "read the calling process's session identity")]
fn leads_session() -> bool {
    // SAFETY: getsid has no pointer arguments or caller-owned state and
    // is thread-safe. A session leader is also its own group leader.
    let session = unsafe { libc::getsid(0) };
    session > 1 && session as u32 == std::process::id()
}

/// Each guarded call owns its timeout. Its guard stops the group if its
/// launcher dies, closing any nested runtime's lifelines in turn.
/// The writer drops before the child is reaped.
pub(crate) struct GroupGuard {
    writer: File,
    leader: Detached,
}

impl GroupGuard {
    #[allow(unsafe_code, reason = "keep the guard armed during group TERM grace")]
    pub(crate) fn start() -> io::Result<Self> {
        let (reader, writer) = group_lifeline()?;
        let shell = OsStr::new("/bin/sh");
        let mut command = Command::new(shell);
        command
            .args(["-c", r#"IFS= read -r _ || kill -s KILL -- "-$$""#])
            .env_clear()
            .stdin(reader)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        lead_group(&mut command);
        // SAFETY: The child callback captures nothing and uses only
        // async-signal-safe signal and its thread-local errno. Ignoring
        // TERM here keeps the guard alive if its caller dies during grace.
        unsafe {
            command.pre_exec(|| {
                if libc::signal(libc::SIGTERM, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        count_start(shell, Some("host-group-guard"));
        Ok(Self {
            writer,
            leader: Detached { child: Some(child) },
        })
    }

    pub(crate) fn process_id(&self) -> u32 {
        self.leader.pid()
    }

    /// The stop owns the lifeline across all of its signal commands. Even
    /// a command that outlives its read bound stays in this guarded group.
    pub(crate) fn run(
        &self,
        caller: Caller,
        executable: &OsStr,
        args: &[&str],
        timeout: Duration,
    ) -> std::result::Result<Output, Failed> {
        spawn(
            caller,
            executable,
            args,
            Place::default(),
            None,
            false,
            Some(self),
            false,
            timeout,
        )
    }

    fn pid(&self) -> libc::pid_t {
        libc::pid_t::try_from(self.leader.pid()).expect("Unix group leader PID fits pid_t")
    }

    #[cfg_attr(
        target_os = "macos",
        allow(unsafe_code, reason = "guarded Darwin workers must join before exec")
    )]
    fn join(&self, command: &mut Command) {
        // The worker inherits the CLOEXEC writer until it execs. Joining
        // first prevents the guard from seeing EOF while a forked worker
        // can still enter the group.
        command.process_group(self.pid());
        #[cfg(target_os = "macos")]
        // Darwin posix_spawn can set the group after image activation. A
        // pre_exec callback takes Rust's fork path, which sets it before exec.
        // SAFETY: The callback captures no state and performs no operations.
        unsafe {
            command.pre_exec(|| Ok(()));
        }
    }

    fn disarm(mut self) -> io::Result<()> {
        use io::Write;

        self.writer.write_all(b"\n")
    }
}

#[cfg(not(target_os = "macos"))]
fn group_lifeline() -> io::Result<(Stdio, File)> {
    use std::os::fd::OwnedFd;

    let (reader, writer) = io::pipe()?;
    Ok((Stdio::from(reader), File::from(OwnedFd::from(writer))))
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "create a FIFO with atomically close-on-exec ends"
)]
fn group_lifeline() -> io::Result<(Stdio, File)> {
    use std::ffi::{CString, OsString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;

    // Darwin pipe() requires later fcntls to mark its ends CLOEXEC. An
    // unrelated exec could retain the writer in that gap. File::open sets
    // CLOEXEC atomically, so open a FIFO inside an exclusive private dir.
    let template = std::env::temp_dir().join("kendex-host.XXXXXX");
    let mut bytes = CString::new(template.as_os_str().as_bytes())?.into_bytes_with_nul();
    // SAFETY: bytes holds a single, initialized, writable C string whose
    // buffer stays exclusively borrowed for mkdtemp's in-place substitution.
    // c_char has byte alignment. No pointer is retained.
    if unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    bytes.pop();
    let dir = PathBuf::from(OsString::from_vec(bytes));
    let fifo = dir.join("lifeline");
    let opened = (|| {
        let path = CString::new(fifo.as_os_str().as_bytes())?;
        // SAFETY: path is an initialized, immutable, NUL-terminated string
        // with byte alignment and remains live for the call. No pointer
        // is retained and errno is thread-local.
        if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let ends = (|| {
            let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
            let reader = File::options().read(true).custom_flags(flags).open(&fifo)?;
            let writer = File::options()
                .write(true)
                .custom_flags(flags)
                .open(&fifo)?;
            // SAFETY: reader owns this open descriptor throughout the call.
            // Only initialized scalars are passed and neither end is shared yet.
            if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, 0) } == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok((Stdio::from(reader), writer))
        })();
        let unlinked = std::fs::remove_file(&fifo);
        let ends = ends?;
        unlinked?;
        Ok(ends)
    })();
    let removed = std::fs::remove_dir(dir);
    let ends = opened?;
    removed?;
    Ok(ends)
}

/// Become `executable` with `args` in this process, its pid and start kept,
/// leading a new process group first where `new_group`. The caller's
/// environment and standard streams pass whole: the program replaces the
/// caller. Returns only where the exec failed, with its cause.
pub fn exec(executable: &OsStr, args: &[std::ffi::OsString], new_group: bool) -> std::io::Error {
    let mut command = Command::new(executable);
    command.args(args);
    if new_group {
        lead_group(&mut command);
    }
    std::os::unix::process::CommandExt::exec(&mut command)
}

/// The transport kills its relay when the request ends. Reaping stays off
/// the request path so a stuck child cannot hold the controller's lock.
struct HcConnect {
    child: Option<Child>,
    stderr: std::os::unix::net::UnixStream,
}

fn hc_diagnostic(text: &str) -> String {
    text.chars()
        .take(1024)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

impl HcConnect {
    fn connect_error(&mut self, error: Error) -> Error {
        use std::io::Read;

        let mut bytes = [0; 1024];
        let Ok(len) = self.stderr.read(&mut bytes) else {
            return error;
        };
        let diagnostic = hc_diagnostic(&String::from_utf8_lossy(&bytes[..len]));
        if diagnostic.is_empty() {
            return error;
        }
        Error::refused(
            error.key(),
            &[("operation", "hc connect"), ("cause", &diagnostic)],
        )
    }
}

impl Drop for HcConnect {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            reap_when_exited(child);
        }
    }
}

fn start_hc_connect() -> Result<(HcConnect, std::os::unix::net::UnixStream)> {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    const CALLER: Caller = Caller {
        program: "hc",
        operation: "connect",
        tag: None,
    };
    let start_failed = |error| Failed::Spawn(error).into_error(CALLER);
    let (local, relay) = UnixStream::pair().map_err(start_failed)?;
    let (stderr, relay_stderr) = UnixStream::pair().map_err(start_failed)?;
    stderr.set_nonblocking(true).map_err(start_failed)?;
    let input = OwnedFd::from(relay.try_clone().map_err(start_failed)?);
    let output = OwnedFd::from(relay);
    let mut command = Command::new(CALLER.program);
    if std::env::var_os("HC_SOCKET").is_none()
        && let Some(socket) = std::env::var_os("HC_TERMINAL_SOCKET")
    {
        command.env("HC_SOCKET", socket);
    }
    let child = command
        .arg(CALLER.operation)
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(OwnedFd::from(relay_stderr)))
        .spawn()
        .map_err(start_failed)?;
    count_start(OsStr::new(CALLER.program), CALLER.tag);
    Ok((
        HcConnect {
            child: Some(child),
            stderr,
        },
        local,
    ))
}

/// The one spawn site. `alone`: the child's environment is `place.env`
/// alone, nothing inherited.
#[allow(clippy::too_many_arguments)]
fn spawn(
    caller: Caller,
    executable: &OsStr,
    args: &[&str],
    place: Place,
    stdin: Option<(&[u8], Option<Hold>)>,
    own_group: bool,
    owner: Option<&GroupGuard>,
    alone: bool,
    timeout: Duration,
) -> std::result::Result<Output, Failed> {
    if let Some(cwd) = place.cwd {
        enterable(cwd)?;
    }
    let mut command = Command::new(executable);
    command.args(args);
    if alone {
        command.env_clear();
    }
    let marker = if own_group || owner.is_some() {
        None
    } else {
        std::env::var_os(TIMED_GROUP)
    };
    let (inherited_group, guarded) = if let Some(owner) = owner {
        (Some(owner.pid()), false)
    } else {
        match marker.as_deref().and_then(inherited_timed_group) {
            Some(InheritedGroup::Borrowed(group)) => (Some(group), false),
            Some(InheritedGroup::Guarded) => (None, true),
            None => (None, !own_group && marker.is_none() && leads_session()),
        }
    };
    let guard = guarded
        .then(GroupGuard::start)
        .transpose()
        .map_err(Failed::GroupGuard)?;
    let bound_guard = owner.or(guard.as_ref());
    let guarded_group = bound_guard.map(GroupGuard::pid);
    if let Some(guard) = bound_guard {
        guard.join(&mut command);
    } else if inherited_group.is_none() {
        lead_group(&mut command);
    }
    if let Some(cwd) = place.cwd {
        command.current_dir(cwd);
    }
    for (name, value) in place.env {
        command.env(name, value);
    }
    let child_marker = if own_group {
        Some(format!("parent:{}", std::process::id()))
    } else if alone {
        None
    } else if let Some(group) = guarded_group {
        Some(format!("{GUARDED_GROUP}:{group}"))
    } else {
        inherited_group.map(|group| format!("group:{group}"))
    };
    if let Some(marker) = child_marker {
        command.env(TIMED_GROUP, marker);
    } else {
        command.env_remove(TIMED_GROUP);
    }
    command.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().map_err(Failed::Spawn)?;
    count_start(executable, caller.tag);
    let owned_group = inherited_group.is_none().then(|| {
        guarded_group.unwrap_or_else(|| {
            libc::pid_t::try_from(child.id()).expect("Unix child PID fits pid_t")
        })
    });
    let external = Failed::Answer;
    // Both pipes are drained while the child runs: a child that writes more
    // than a pipe holds blocks until something reads, so a reader that
    // starts after exit would wait on a child waiting on it. The readers
    // hand their bytes back over channels so the wait below stays bounded
    // by the one timeout; the stdin writer runs apart for the same reason.
    // A held stdin is released by the stdout reader: on the answer, or by
    // dropping its sender when the output ends.
    let hold = stdin.and_then(|(_, hold)| hold);
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (stdout, _) = drain(
        child.stdout.take(),
        hold.map(|hold| Release {
            answered: hold.answered,
            release,
        }),
    );
    let (stderr, stderr_so_far) = drain(child.stderr.take(), None);
    if let (Some((bytes, _)), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&bytes);
            if let Some(hold) = hold {
                let _ = released.recv_timeout(hold.limit);
            }
        });
    }
    let started = std::time::Instant::now();
    // A run past its bound names the first line its stderr held by then,
    // such as a wrapper's `setup-building` line for the build it waited on.
    let unanswered = |child: Child| {
        let held = stderr_so_far.lock().map(|b| b.clone()).unwrap_or_default();
        let text = String::from_utf8_lossy(&held);
        let mut cause = format!("{DEADLINE_PREFIX}{}s", timeout.as_secs());
        if let Err(error) = end_child(child, owned_group) {
            let target = if owned_group.is_some() {
                "process group"
            } else {
                "child"
            };
            cause.push_str(&format!("; could not kill its {target}: {error}"));
        }
        if let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
            cause.push_str(STDERR_BEGAN);
            cause.push_str(line);
        }
        external(cause)
    };

    // Read both pipes before reaping the child so its PID stays reserved.
    // A separate group guard also keeps its own PID through timeout cleanup.
    let remaining = || timeout.saturating_sub(started.elapsed());
    let Ok(stdout) = stdout.recv_timeout(remaining()) else {
        return Err(unanswered(child));
    };
    let Ok(stderr) = stderr.recv_timeout(remaining()) else {
        return Err(unanswered(child));
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if remaining().is_zero() {
                    return Err(unanswered(child));
                }
                std::thread::sleep(remaining().min(Duration::from_millis(10)));
            }
            Err(e) => return Err(external(e.to_string())),
        }
    };
    let output = Output {
        status,
        stdout: stdout.map_err(|e| external(e.to_string()))?,
        stderr: stderr.map_err(|e| external(e.to_string()))?,
    };
    if let Some(guard) = guard {
        guard.disarm().map_err(|error| {
            external(format!("could not disarm the host process group: {error}"))
        })?;
    }
    Ok(output)
}

/// Give sudo time to relay TERM before KILL. A child sharing its caller's
/// group is signalled by PID so only the caller can end that group.
#[allow(
    unsafe_code,
    reason = "POSIX group signals must fit the timeout cleanup"
)]
fn end_child(mut child: Child, owned_group: Option<libc::pid_t>) -> std::io::Result<()> {
    let leader = libc::pid_t::try_from(child.id()).expect("Unix child PID fits pid_t");
    assert!(leader > 1, "a timed child has a PID greater than one");
    let target = owned_group.map_or(leader, |group| {
        assert!(group > 1, "an owned group has a PID greater than one");
        -group
    });
    let signal = |target, number| {
        // SAFETY: kill takes only initialized scalars and touches no caller
        // memory. The target is the child's PID or an owned group whose
        // leader remains unreaped, keeping either ID from being reused.
        // The call and its errno are thread-safe.
        if unsafe { libc::kill(target, number) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    };
    if signal(target, libc::SIGTERM).is_err() && owned_group.is_some() {
        let _ = signal(leader, libc::SIGTERM);
    }
    std::thread::sleep(Duration::from_millis(100));
    let killed = signal(target, libc::SIGKILL);
    if owned_group.is_some() {
        let _ = child.kill();
    }
    // Retain ownership of the reap even when the leader is slow to exit,
    // for example while it is blocked in kernel I/O.
    reap_when_exited(child);
    match killed {
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        Err(error) => Err(error),
        Ok(()) => Ok(()),
    }
}

/// What releases a held stdin from the output side: the bytes read so far
/// `answered`, or the output's end, which drops `release`.
struct Release {
    answered: fn(&[u8]) -> bool,
    release: std::sync::mpsc::Sender<()>,
}

/// What a bound's `no answer within Ns` cause puts before the first line
/// the child's stderr held when the bound ended it.
pub const STDERR_BEGAN: &str = "; its stderr began: ";

const DEADLINE_PREFIX: &str = "no answer within ";

/// The runner reached its deadline. Callers can report that outcome without
/// exposing the child's captured stderr in the error.
pub fn reached_deadline(error: &Error) -> bool {
    matches!(error, Error::External { cause, .. } if cause.starts_with(DEADLINE_PREFIX))
}

/// The bytes a pipe's reader has taken so far.
type SoFar = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Read one of the child's output pipes to its end on its own thread; the
/// bytes arrive on the returned channel once the child closes the pipe, and
/// the bytes read so far stand in the returned buffer meanwhile, for a run
/// that ends before the pipe does.
fn drain<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
    watch: Option<Release>,
) -> (std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>, SoFar) {
    let (tx, rx) = std::sync::mpsc::channel();
    let so_far = SoFar::default();
    let seen = so_far.clone();
    std::thread::spawn(move || {
        let mut watch = watch;
        let mut bytes = Vec::new();
        let read = match pipe {
            Some(mut pipe) => loop {
                let mut chunk = [0u8; 8192];
                match pipe.read(&mut chunk) {
                    Ok(0) => break Ok(bytes),
                    Ok(n) => {
                        bytes.extend_from_slice(&chunk[..n]);
                        if let Ok(mut seen) = seen.lock() {
                            seen.extend_from_slice(&chunk[..n]);
                        }
                        if watch.as_ref().is_some_and(|w| (w.answered)(&bytes)) {
                            let _ = watch.take().map(|w| w.release.send(()));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => break Err(e),
                }
            },
            None => Ok(bytes),
        };
        drop(watch);
        let _ = tx.send(read);
    });
    (rx, so_far)
}

pub fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout)
        .trim_end_matches('\n')
        .to_owned()
}

pub fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

/// `text` as the executable `path`, written by a child shell: a write
/// descriptor open in this process leaks into any sibling test's child
/// between its fork and exec, and an exec of the file meanwhile fails with
/// ETXTBSY.
#[cfg(test)]
pub(crate) fn write_executable(path: &Path, text: impl AsRef<str>) {
    let written = Command::new("sh")
        .args(["-c", "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"", "_"])
        .arg(path)
        .arg(text.as_ref())
        .status()
        .unwrap();
    assert!(written.success(), "write-executable {}", path.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUND: Duration = Duration::from_secs(10);

    /// An executable of this test's own under `dir`, named `name` so the
    /// counter's key is nobody else's in this test binary, running `script`
    /// as `sh`.
    fn stub(dir: &Path, name: &str, script: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        write_executable(&path, format!("#!/bin/sh\n{script}"));
        path
    }

    const EXIT_0: &str = "exit 0\n";

    /// One run is one start under the executable's file name, not its
    /// path, and a tagged run lands under its tag beside the name. No test
    /// here resets the counter: the test binary's other tests read it in
    /// parallel.
    #[test]
    fn one_run_counts_one_start_under_the_file_name_and_the_tag() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(dir.path(), "counted-run", EXIT_0);
        let before = counts();
        run("counted-run", &exe, "noop", &[], BOUND).unwrap();
        let after = counts();
        assert_eq!(
            after.of("counted-run", None) - before.of("counted-run", None),
            1
        );
        assert_eq!(after.of("counted-run", Some("row-a")), 0);
        run_tagged("row-a", "counted-run", &exe, "noop", &[], BOUND).unwrap();
        let tagged = counts();
        assert_eq!(tagged.of("counted-run", Some("row-a")), 1);
        assert_eq!(
            tagged.of("counted-run", None),
            after.of("counted-run", None)
        );
    }

    /// A detached start counts one start under its tag, holds no pipe of
    /// this process (a child that writes to its streams blocks on nothing
    /// and ends), and is reaped by its handle.
    #[test]
    fn a_detached_start_counts_once_and_is_reaped_by_its_handle() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(
            dir.path(),
            "u8u-detached",
            "yes | head -c 200000 >/dev/null; echo out; echo err >&2; exit 3\n",
        );
        let before = counts();
        let mut child = start_detached(
            "row-d",
            "u8u-detached",
            &exe,
            "noop",
            &[],
            Place::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            counts().of("u8u-detached", Some("row-d")) - before.of("u8u-detached", Some("row-d")),
            1
        );
        assert!(child.pid() > 0);
        let status = child.reap().unwrap();
        assert_eq!(status.code(), Some(3));
        assert_eq!(
            child.exited().ok().flatten().map(|s| s.code()),
            Some(Some(3)),
            "a reaped child answers its status again"
        );
    }

    #[test]
    fn a_dropped_detached_child_is_reaped_once_it_exits() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(dir.path(), "detached-dropped", "sleep 0.2\n");
        let child = start_detached(
            "row-z",
            "detached-dropped",
            &exe,
            "noop",
            &[],
            Place::default(),
            None,
        )
        .unwrap();
        let pid = child.pid().to_string();
        drop(child);
        // `kill -0` answers for a zombie too: only a reaped pid refuses it.
        let stands = || {
            Command::new("kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let deadline = std::time::Instant::now() + BOUND;
        while stands() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!stands(), "the dropped child {pid} stands unreaped");
    }

    /// An executable that never starts is no start, so a missing program's
    /// refusals stay out of a measurement of process starts.
    #[test]
    fn a_failed_spawn_counts_nothing_and_keeps_the_error_kind() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("u5b-missing");
        let caller = Caller {
            program: "u5b-missing",
            operation: "noop",
            tag: Some("row-a-missing"),
        };
        let failed = start(
            caller,
            missing.as_os_str(),
            &[],
            Place::default(),
            None,
            false,
            BOUND,
        )
        .unwrap_err();
        assert!(
            matches!(&failed, Failed::Spawn(e) if e.kind() == std::io::ErrorKind::NotFound),
            "{failed:?}"
        );
        assert_eq!(counts().of("u5b-missing", Some("row-a-missing")), 0);
    }

    /// Starts from several threads at once all land, as the orch runtime's
    /// concurrent duties start them.
    #[test]
    fn concurrent_runs_each_count() {
        use std::sync::{Arc, Barrier};
        const THREADS: usize = 8;
        const RUNS: u64 = 4;
        let dir = tempfile::tempdir().unwrap();
        let exe = Arc::new(stub(dir.path(), "u5b-concurrent", EXIT_0));
        let before = counts().of("u5b-concurrent", Some("row-a-threads"));
        let gate = Arc::new(Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let exe = Arc::clone(&exe);
                let gate = Arc::clone(&gate);
                std::thread::spawn(move || {
                    gate.wait();
                    for _ in 0..RUNS {
                        run_tagged("row-a-threads", "u5b-concurrent", &exe, "noop", &[], BOUND)
                            .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(
            counts().of("u5b-concurrent", Some("row-a-threads")) - before,
            THREADS as u64 * RUNS
        );
    }

    /// A placed run starts in its working directory with the added variables
    /// beside the inherited ones, the last value of a repeated name winning,
    /// and counts under its tag. The worktree package reads its repository
    /// from the directory, and a shell script reads `PATH` and the harness
    /// variables from the inherited environment.
    #[test]
    fn a_placed_run_enters_its_cwd_and_adds_to_the_inherited_environment() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("inside");
        std::fs::create_dir(&inside).unwrap();
        let exe = stub(
            dir.path(),
            "u5b2-placed",
            "pwd -P\nprintf '%s\\n' \"$U5B2_ADDED\" \"$PATH\"\n",
        );
        let env = [
            ("U5B2_ADDED", OsStr::new("first")),
            ("U5B2_ADDED", OsStr::new("second")),
        ];
        let place = Place {
            cwd: Some(&inside),
            env: &env,
        };
        let out = run_tagged_in("row-d", "u5b2-placed", &exe, "place", &[], place, BOUND).unwrap();
        assert!(out.status.success(), "{out:?}");
        let entered = inside.canonicalize().unwrap().display().to_string();
        let inherited = std::env::var("PATH").unwrap();
        let text = stdout_text(&out);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines, [entered.as_str(), "second", inherited.as_str()]);
        assert_eq!(counts().of("u5b2-placed", Some("row-d")), 1);
    }

    /// A working directory that is not there fails the run before anything
    /// starts, as its own cause, and counts nothing.
    #[test]
    fn a_missing_cwd_fails_before_spawning_and_counts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(dir.path(), "u5b2-no-cwd", EXIT_0);
        let gone = dir.path().join("gone");
        let caller = Caller {
            program: "u5b2-no-cwd",
            operation: "place",
            tag: Some("row-e"),
        };
        let place = Place {
            cwd: Some(&gone),
            env: &[],
        };
        let failed = start(caller, exe.as_os_str(), &[], place, None, false, BOUND).unwrap_err();
        assert!(matches!(failed, Failed::Cwd(_)), "{failed:?}");
        // Through the public runner, a run that never started is told from
        // one that gave no answer.
        let err =
            run_tagged_in("row-e", "u5b2-no-cwd", &exe, "place", &[], place, BOUND).unwrap_err();
        assert!(matches!(err, Error::NotStarted { .. }), "{err:?}");
        assert_eq!(counts().of("u5b2-no-cwd", Some("row-e")), 0);
    }

    /// The bound applies to a placed run: a child that outlives it is ended
    /// and the run reads as no answer, after one counted start. The worktree
    /// package's hold relies on that bound.
    #[test]
    fn the_bound_applies_to_a_placed_run() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(dir.path(), "u5b2-bounded", "exec sleep 30\n");
        let place = Place {
            cwd: Some(dir.path()),
            env: &[],
        };
        let err = run_tagged_in(
            "row-f",
            "u5b2-bounded",
            &exe,
            "place",
            &[],
            place,
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(matches!(err, Error::External { .. }), "{err:?}");
        assert_eq!(counts().of("u5b2-bounded", Some("row-f")), 1);
    }

    /// The limit of the last attempt. A fixture's sleep outlasts it and the
    /// waits of `running_after_cleanup`, so a process left running is found.
    const LARGEST_LIMIT: Duration = Duration::from_secs(4);

    /// On a busy machine the limit can end a program before it has done what
    /// its test judges. Such an `attempt` answers `None` and is repeated with
    /// the double limit, in a new directory so that no earlier file counts.
    fn past_limit_once_ready<T>(
        first_limit: Duration,
        attempt: impl Fn(&Path, Duration) -> Option<T>,
    ) -> T {
        let mut limit = first_limit;
        loop {
            let dir = tempfile::tempdir().unwrap();
            if let Some(ready) = attempt(dir.path(), limit) {
                return ready;
            }
            assert!(
                limit < LARGEST_LIMIT,
                "the program had not reported all its test needs when its limit of {limit:?} ended it"
            );
            limit = (limit * 2).min(LARGEST_LIMIT);
        }
    }

    /// The `count` lines a fixture reports, or `None` until all are complete.
    fn reported(path: &Path, count: usize) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(path).ok()?;
        let lines: Vec<_> = text.lines().map(str::to_owned).collect();
        (text.ends_with('\n') && lines.len() == count).then_some(lines)
    }

    /// A run past its bound names the first line its stderr held by then,
    /// as a wrapper's `setup-building` line names the build it waited on;
    /// one that wrote nothing there reads as no answer alone.
    #[test]
    fn a_run_past_its_bound_names_its_first_stderr_line() {
        let dir = tempfile::tempdir().unwrap();
        let bound = Duration::from_millis(500);
        // The bytes after the first line are more than a pipe holds, so the
        // report follows only once the runner has read that line.
        let speaking = stub(
            dir.path(),
            "u5396-bound-speaking",
            "echo 'wrapper: setup-building key=k run=/s' >&2\nyes | head -c 200000 >&2\necho spoken > \"$1\"\nexec sleep 30\n",
        );
        let (err, limit) = past_limit_once_ready(bound, |dir, limit| {
            let spoken = dir.join("spoken");
            let args = [spoken.to_str().unwrap()];
            let err = run("u5396-bound-speaking", &speaking, "bounded", &args, limit).unwrap_err();
            reported(&spoken, 1).map(|_| (err, limit))
        });
        assert!(reached_deadline(&err));
        assert!(
            err.to_string().contains(&format!(
                "no answer within {}s; its stderr began: wrapper: setup-building key=k run=/s",
                limit.as_secs()
            )),
            "{err}"
        );
        let silent = stub(dir.path(), "u5396-bound-silent", "exec sleep 30\n");
        let err = run("u5396-bound-silent", &silent, "bounded", &[], bound).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("no answer within 0s") && !text.contains("its stderr began"),
            "{text}"
        );
    }

    #[test]
    fn setup_finishes_after_a_timed_out_caller_exits() {
        use std::os::unix::fs::PermissionsExt;

        const FIXTURE: &str = "KENDEX_TEST_TIMED_BUILD";
        // The hang backstop on the wrapper's way to Cargo, which took up to
        // 2.6 s in a 25% CPU scope running the whole lib suite beside it.
        const CARGO_START_BOUND: Duration = Duration::from_secs(60);
        if let Some(root) = std::env::var_os(FIXTURE) {
            let root = Path::new(&root);
            let search =
                std::env::join_paths([root, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
            let cache = root.join("cache");
            let wrapper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-runtime");
            let caller = Caller {
                program: "agent-runtime",
                operation: "version",
                tag: Some("timed-build"),
            };
            let place = Place {
                cwd: Some(root),
                env: &[
                    ("PATH", &search),
                    ("AGENT_RUNTIME_CACHE", cache.as_os_str()),
                ],
            };
            // The caller's bound must end after setup has started Cargo,
            // however long the wrapper takes to get there. `spawn` counts
            // the start in `STARTS` before it waits on the child, so holding
            // that lock keeps this caller from acting on its bound until
            // Cargo reports its start, and a zero bound has passed by then.
            // This process runs this test alone, so the lock holds back no
            // other start.
            let reported = root.join("started");
            let (held, holding) = std::sync::mpsc::channel();
            let hold = std::thread::spawn(move || {
                let _counts = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
                held.send(()).unwrap();
                let deadline = std::time::Instant::now() + CARGO_START_BOUND;
                while !reported.is_file() {
                    if std::time::Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                true
            });
            holding.recv().unwrap();
            let failed = start(
                caller,
                wrapper.as_os_str(),
                &["--version"],
                place,
                None,
                false,
                Duration::ZERO,
            )
            .unwrap_err();
            assert!(
                hold.join().unwrap(),
                "Cargo never reached the build within {CARGO_START_BOUND:?}: {failed:?}"
            );
            assert!(
                matches!(&failed, Failed::Answer(cause) if cause.starts_with(DEADLINE_PREFIX)),
                "{failed:?}"
            );
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // The published build of these sources would be placed before Cargo
        // runs; a `gh` that answers nothing keeps the fetch off the network.
        stub(&root, "gh", "exit 1\n");
        stub(
            &root,
            "cargo",
            r#"set -eu
: > "$KENDEX_TEST_TIMED_BUILD/started"
attempts=0
until [ -e "$KENDEX_TEST_TIMED_BUILD/release" ]; do
    [ "$attempts" -lt 200 ] || exit 1
    attempts=$((attempts + 1))
    sleep 0.1
done
printf 'cargo finished\n' >&2
mkdir -p "$CARGO_TARGET_DIR/release"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_TARGET_DIR/release/agent-runtime"
"#,
        );
        // The caller's stderr reader thread keeps its pipe until the caller
        // exits. Release Cargo after that exit so its write tests the closed pipe.
        let caller = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "host::tests::setup_finishes_after_a_timed_out_caller_exits",
            ])
            .env(FIXTURE, &root)
            .output()
            .unwrap();
        assert!(
            caller.status.success(),
            "{}",
            String::from_utf8_lossy(&caller.stdout)
        );
        std::fs::write(root.join("release"), b"").unwrap();
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR"));
        let key = Command::new("bash")
            .args(["-euc", r#". "$1"; agent_runtime_key "$2""#, "--"])
            .arg(runtime.join("../scripts/lib/key.sh"))
            .arg(runtime)
            .output()
            .unwrap();
        assert!(
            key.status.success(),
            "{}",
            String::from_utf8_lossy(&key.stderr)
        );
        let key = String::from_utf8(key.stdout).unwrap();
        let binary = root
            .join("cache/bin")
            .join(format!("agent-runtime-{}", key.trim()));
        let deadline = std::time::Instant::now() + BOUND;
        while !binary.is_file() {
            assert!(
                std::time::Instant::now() < deadline,
                "setup did not place the binary"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(binary.metadata().unwrap().permissions().mode() & 0o100, 0);
    }

    #[allow(
        unsafe_code,
        reason = "model a launch by an outside caller in its own session"
    )]
    fn outside_session(command: &mut Command) -> &mut Command {
        use std::os::unix::process::CommandExt;

        command.env_remove(TIMED_GROUP);
        // SAFETY: The callback captures nothing, touches no caller-owned
        // memory, and only uses async-signal-safe setsid and thread-local errno.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        }
    }

    fn outside_fixture_output(command: &mut Command) -> Output {
        let mut runtime = outside_session(command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Longer than the nested runtime's own bound below.
        let deadline = std::time::Instant::now() + BOUND * 4;
        while runtime.try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= deadline {
                runtime.kill().unwrap();
                runtime.wait().unwrap();
                panic!("the runtime did not finish its own deadline test");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        runtime.wait_with_output().unwrap()
    }

    #[test]
    fn an_inner_deadline_stops_host_grandchildren_in_an_outside_session() {
        let output = outside_fixture_output(Command::new(std::env::current_exe().unwrap()).args([
            "--exact",
            "host::tests::a_default_timeout_ends_the_child_and_grandchild",
            "host::tests::a_placed_run_enters_its_cwd_and_adds_to_the_inherited_environment",
            "host::tests::a_failed_spawn_counts_nothing_and_keeps_the_error_kind",
        ]));
        assert!(output.status.success(), "{}", stdout_text(&output));
    }

    #[test]
    fn a_nested_runtime_ends_its_own_timed_group_in_an_outside_session() {
        const FIXTURE: &str = "KENDEX_TEST_OUTSIDE_NESTED_DEADLINE";
        const CASE: &str =
            "host::tests::a_nested_runtime_ends_its_own_timed_group_in_an_outside_session";
        let exe = std::env::current_exe().unwrap();
        let output = if std::env::var_os(FIXTURE).is_some() {
            run(
                "agent-runtime",
                &exe,
                "nested-runtime",
                &[
                    "--exact",
                    "host::tests::a_default_timeout_ends_the_child_and_grandchild",
                ],
                // Three states, each with room for every attempt.
                BOUND * 3,
            )
            .unwrap()
        } else {
            outside_fixture_output(Command::new(&exe).args(["--exact", CASE]).env(FIXTURE, "1"))
        };
        assert!(output.status.success(), "{}", stdout_text(&output));
    }

    #[test]
    #[allow(unsafe_code, reason = "signal the outside caller's process group")]
    fn an_outside_session_deadline_stops_default_host_children() {
        use std::io::{ErrorKind, Read};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::os::unix::process::ExitStatusExt;
        use std::time::Instant;

        const SOCKET: &str = "KENDEX_TEST_OUTSIDE_DEADLINE_SOCKET";
        const HELPER: &str = "KENDEX_TEST_OUTSIDE_DEADLINE_HELPER";
        const CASE: &str = "host::tests::an_outside_session_deadline_stops_default_host_children";
        let exe = std::env::current_exe().unwrap();
        if let Some(socket) = std::env::var_os(SOCKET) {
            let role = std::env::var(HELPER).unwrap();
            if matches!(role.as_str(), "child" | "grandchild") {
                let grandchild = (role == "child").then(|| {
                    Command::new(&exe)
                        .args(["--exact", CASE])
                        .env(HELPER, "grandchild")
                        .spawn()
                        .unwrap()
                });
                // Both descendants acknowledge through their own socket.
                // Closing the peer also releases a process on test failure.
                let mut peer = UnixStream::connect(socket).unwrap();
                peer.set_read_timeout(Some(BOUND * 3)).unwrap();
                assert_eq!(peer.read(&mut [0]).unwrap(), 0);
                if let Some(mut grandchild) = grandchild {
                    assert!(grandchild.wait().unwrap().success());
                }
                return;
            }
            let helper = match role.as_str() {
                "direct" | "nested-runtime" => "child",
                "nested" => "nested-runtime",
                _ => panic!("unexpected fixture role {role}"),
            };
            run_tagged_in(
                "outside-deadline",
                "agent-runtime",
                &exe,
                "host-query",
                &["--exact", CASE],
                Place {
                    cwd: None,
                    env: &[(HELPER, OsStr::new(helper))],
                },
                BOUND * 3,
            )
            .unwrap();
            panic!("the runtime returned before the outside caller stopped it");
        }

        let dir = tempfile::tempdir().unwrap();
        for role in ["direct", "nested"] {
            let socket = dir.path().join(role);
            let listener = UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let mut runtime = outside_session(&mut Command::new(&exe))
                .args(["--exact", CASE])
                .env(SOCKET, &socket)
                .env(HELPER, role)
                .spawn()
                .unwrap();
            let deadline = Instant::now() + BOUND;
            let accept = || loop {
                match listener.accept() {
                    Err(err)
                        if err.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    answer => break answer.map(|(stream, _)| stream),
                }
            };
            let ready = accept().and_then(|child| Ok([child, accept()?]));

            let group = libc::pid_t::try_from(runtime.id()).unwrap();
            // SAFETY: setsid left the child leading this group and its unreaped
            // PID reserves the group ID. kill takes only initialized scalars,
            // has no caller-owned memory, and is thread-safe.
            let stopped = unsafe { libc::kill(-group, libc::SIGKILL) };
            let status = runtime.wait().unwrap();
            assert_eq!(
                stopped, 0,
                "{role}: outside caller could not stop its group"
            );
            assert_eq!(status.signal(), Some(libc::SIGKILL), "{role}");
            for mut helper in ready.expect("host descendants did not connect before the deadline") {
                helper.set_nonblocking(false).unwrap();
                // A helper left alive holds its socket for three times as long.
                helper.set_read_timeout(Some(BOUND)).unwrap();
                let read = helper.read(&mut [0]);
                assert!(
                    matches!(read, Ok(0)),
                    "{role}: descendant still alive: {read:?}"
                );
            }
        }
    }

    #[test]
    fn a_default_timeout_ends_the_child_and_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(
            dir.path(),
            "u8ac-default-bound",
            r#"
if [ "$2" = closed ]; then exec >/dev/null 2>&1; fi
sleep 30 &
printf '%s\n' "$$" "$!" > "$1"
case "$2" in
    waiting|closed) wait ;;
    exited) exit ;;
esac
"#,
        );
        let mut survivors = Vec::new();
        for state in ["waiting", "exited", "closed"] {
            let pids = past_limit_once_ready(Duration::from_millis(500), |dir, limit| {
                let pids = dir.join(state);
                let err = run(
                    "u8ac-default-bound",
                    &exe,
                    "bounded",
                    &[pids.to_str().unwrap(), state],
                    limit,
                )
                .unwrap_err();
                assert!(matches!(err, Error::External { .. }), "{state}: {err:?}");
                reported(&pids, 2)
            });
            for (role, pid) in ["child", "grandchild"].into_iter().zip(pids) {
                if running_after_cleanup(&pid) {
                    survivors.push((state, role, pid));
                }
            }
        }
        assert!(
            survivors.is_empty(),
            "processes still running: {survivors:?}"
        );
    }

    #[test]
    fn an_outer_deadline_stops_nested_default_calls() {
        const FIXTURE: &str = "KENDEX_TEST_NESTED_HOST_DEADLINE";
        const INNER_LIMIT_MS: &str = "KENDEX_TEST_NESTED_HOST_INNER_LIMIT_MS";
        if let Some(root) = std::env::var_os(FIXTURE) {
            let root = Path::new(&root);
            let limit = std::env::var(INNER_LIMIT_MS).unwrap().parse().unwrap();
            let limit = Duration::from_millis(limit);
            std::fs::write(root.join("runner"), format!("{}\n", std::process::id())).unwrap();
            let stub = root.join("nested-provider");
            let pidfile = root.join("provider");
            let error = run(
                "nested-provider",
                &stub,
                "accounts",
                &[pidfile.to_str().unwrap()],
                limit,
            )
            .unwrap_err();
            assert!(matches!(error, Error::External { .. }), "{error:?}");
            return;
        }

        let exe = std::env::current_exe().unwrap();
        for (first, first_limit) in [
            ("outer", Duration::from_millis(750)),
            ("inner", Duration::from_millis(200)),
        ] {
            let pids = past_limit_once_ready(first_limit, |root, limit| {
                stub(
                    root,
                    "nested-provider",
                    "printf '%s\\n' \"$$\" > \"$1\"\nexec sleep 30\n",
                );
                // The other deadline stays above the largest limit, so the
                // one under test always comes first.
                let (outer_limit, inner_limit) = if first == "outer" {
                    (limit, BOUND)
                } else {
                    (BOUND, limit)
                };
                let answer = run_tagged_in_own_group(
                    "nested-runtime",
                    "nested-runtime",
                    &exe,
                    "lane-pick",
                    &[
                        "--exact",
                        "host::tests::an_outer_deadline_stops_nested_default_calls",
                    ],
                    Place {
                        cwd: None,
                        env: &[
                            (FIXTURE, root.as_os_str()),
                            (
                                INNER_LIMIT_MS,
                                OsStr::new(&inner_limit.as_millis().to_string()),
                            ),
                        ],
                    },
                    outer_limit,
                );
                if first == "outer" {
                    assert!(matches!(answer, Err(Error::External { .. })), "{answer:?}");
                } else {
                    // The inner bound only owns its child. The enclosing runtime
                    // must be able to report that timeout and exit normally.
                    let output = answer.unwrap();
                    assert!(output.status.success(), "{output:?}");
                }
                let runner = reported(&root.join("runner"), 1)?;
                let provider = reported(&root.join("provider"), 1)?;
                Some([runner, provider].concat())
            });
            for (role, pid) in ["runner", "provider"].into_iter().zip(pids) {
                assert!(
                    !running_after_cleanup(&pid),
                    "{role} still runs after the {first} deadline"
                );
            }
        }
    }

    // The child is reaped by the runner. An orphaned grandchild is reaped
    // elsewhere, so read its state: a zombie has already stopped running.
    fn running_after_cleanup(pid: &str) -> bool {
        let deadline = std::time::Instant::now() + BOUND;
        loop {
            let output = Command::new("ps")
                .args(["-o", "stat=", "-p", pid])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&output.stdout);
            assert!(output.stderr.is_empty(), "{output:?}");
            let state = state.trim();
            if state.is_empty() || state.starts_with('Z') {
                return false;
            }
            if std::time::Instant::now() >= deadline {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_group_leader_past_its_bound_is_ended_with_what_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(
            dir.path(),
            "u8ac-group-bound",
            r#"
trap 'printf "%s\n" TERM > "$1.term"; exit' TERM
(trap '' TERM; echo ignoring > "$1.ready"; exec sleep 30) &
printf '%s\n' "$!" > "$1"
wait
"#,
        );
        let grandchild = past_limit_once_ready(Duration::from_millis(500), |dir, limit| {
            let pidfile = dir.join("grandchild");
            let err = run_tagged_in_own_group(
                "u8ac-group-bound",
                "u8ac-group-bound",
                &exe,
                "bounded",
                &[pidfile.to_str().unwrap()],
                Place::default(),
                limit,
            )
            .unwrap_err();
            assert!(matches!(err, Error::External { .. }), "{err:?}");
            reported(&dir.join("grandchild.ready"), 1)?;
            // KILL follows TERM by 100 ms, which a busy machine can use up
            // before the leader's trap has run.
            reported(&dir.join("grandchild.term"), 1)?;
            Some(reported(&pidfile, 1)?.concat())
        });
        assert!(
            !running_after_cleanup(&grandchild),
            "the grandchild outlived its group's bound"
        );
    }

    /// Top-level timed children lead their own groups through both the
    /// default and explicit isolation APIs.
    #[test]
    fn timed_children_lead_their_own_process_groups() {
        let dir = tempfile::tempdir().unwrap();
        let exe = stub(dir.path(), "u8j-group", "echo $$; ps -o pgid= -p $$");
        let read = |out: Output| {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let mut lines = text.lines();
            let pid = lines.next().unwrap_or("").trim().to_owned();
            let pgid = lines.next().unwrap_or("").trim().to_owned();
            (pid, pgid)
        };
        let (pid, pgid) = read(
            run_tagged_fed_own_group(
                "u8j-group",
                "u8j-group",
                &exe,
                "apart",
                &[],
                Place::default(),
                b"",
                None,
                BOUND,
            )
            .unwrap(),
        );
        assert_eq!(pgid, pid, "a child started apart leads its own group");
        let (pid, pgid) = read(
            run_tagged_fed(
                "u8j-group",
                "u8j-group",
                &exe,
                "default",
                &[],
                Place::default(),
                b"",
                BOUND,
            )
            .unwrap(),
        );
        assert_eq!(pgid, pid, "a default child leads its own group");
    }
}
