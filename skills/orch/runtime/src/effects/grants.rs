//! A local lane's grants: what its harness and everything it starts may
//! write inside agent-runtime's wrapper, derived at each launch from the
//! lane's request, its record and the settings, and the lane's private
//! folder the launch hands it files through. The kernel holds them; the
//! launch record names the answer, the seats and the token's handing.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use agent_runtime::accounts::renewal::{
    PI_ACCESS, PI_AUTH, PI_PROJECTION, PI_WORKER_EXTENSION, PI_WORKER_EXTENSION_FILE, PiSignIn,
};
use std::sync::OnceLock;
use std::time::Duration;

use agent_runtime::accounts::usage::CLAUDE_CREDENTIALS_FILE;
use agent_runtime::confine::{
    self, Answer, COPILOT_CAPABILITY_UNREAD as COPILOT_UNREAD, Cause, CopilotToken, Grants, Host,
    LINK_CHANGED, Launcher, LinkRecords, SeatMount, SharedSqlite, WALK_LINKS,
};
use agent_runtime::context::COPILOT_STATUS_DIR;
use agent_runtime::effects::{Operation, prepare::LaunchHome};
use agent_runtime::harness::{Harness, HomeWrites};
use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::protocol::Outcome;
use agent_runtime::record::Locking;
use agent_runtime::session::{
    CLAUDE_PROJECT_NAME_VAR, CLAUDE_PROJECTS, COPILOT_SESSION_STATE, claude_owned_key, claude_slug,
};
use agent_runtime::trust;
use agent_runtime::trust::CLAUDE_STATE_FILE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::refused;
use crate::error::Result;
use crate::ops::lane::{PRIVATE_SETTINGS_BINDS, SettingsBind};
use crate::settings::{LaneNetwork, Settings};
use crate::state::{FleetState, Lane, LaneStatus};

/// The grants as JSON, the lane's to read.
const GRANTS_FILE: &str = "grants.json";

/// The file in a lane's private folder where earlier launches wrote a copy
/// of the operator's `gh` login: no launch writes it now, and a launch and
/// the close remove one an earlier launch left.
pub(crate) const GH_TOKEN_FILE: &str = "gh-token";

/// The folder under the runtime folder where Fleet's renewer keeps each
/// enrolled repository's one-repository worker token, as
/// `<owner>/<name>/token`: Fleet's documented local-worker interface (its
/// accounts architecture page, on an enrolled host's local worker), whose
/// `cmd_worker_token` in bin/fleet_cli/session.py writes the file at mode
/// 600 and replaces it atomically at each renewal.
const FLEET_TOKENS: &str = "fleet-worker";

/// The token file's name in its repository's folder.
const FLEET_TOKEN_FILE: &str = "token";

/// The variable the github package's `kendex_github_lane_token` reads the
/// token file's path from, before the `GH_TOKEN` the launch read.
const LANE_GH_TOKEN_FILE_VAR: &str = "ORCH_LANE_GH_TOKEN_FILE";

/// The github package's folder in a checkout's install that holds its `gh`
/// reader alone: plain `gh` found there takes the token file's current text.
const LANE_GH_FOLDER: &str = ".agents/skills/github/scripts/lane-gh";

/// The Pi session bridge's folder: the lane's own, so its socket is out of
/// every other lane's reach and the overseer's `pi-bridge` names it.
const PI_BRIDGE_FOLDER: &str = "pi-bridge";

/// The variable the Pi session bridge and its client read their folder
/// from.
const PI_BRIDGE_VAR: &str = "PI_BRIDGE_DIR";

/// The user's runtime folder, whose sockets the wrapper hides.
const RUNTIME_DIR_VAR: &str = "XDG_RUNTIME_DIR";

/// The user's cache folder.
const CACHE_HOME_VAR: &str = "XDG_CACHE_HOME";
const CONFIG_HOME_VAR: &str = "XDG_CONFIG_HOME";

struct ToolLayout {
    root: &'static str,
    programs: &'static [&'static str],
    prefixes: &'static [&'static str],
}

const TOOL_LAYOUTS: &[ToolLayout] = &[
    ToolLayout {
        root: ".local/share/mise",
        programs: &["shims"],
        prefixes: &["installs/*/*"],
    },
    ToolLayout {
        root: ".config/mise",
        programs: &[],
        prefixes: &[],
    },
    ToolLayout {
        root: ".nvm",
        programs: &[],
        prefixes: &["versions/node/*"],
    },
    ToolLayout {
        root: ".asdf",
        programs: &["bin", "shims"],
        prefixes: &["installs/*/*"],
    },
    ToolLayout {
        root: ".pyenv",
        programs: &["bin", "libexec", "shims"],
        prefixes: &["versions/*"],
    },
    ToolLayout {
        root: ".volta",
        programs: &["bin"],
        prefixes: &[
            "tools/image/node/*",
            "tools/image/npm/*",
            "tools/image/pnpm/*",
            "tools/image/yarn/*",
        ],
    },
    ToolLayout {
        root: ".bun",
        programs: &["bin"],
        prefixes: &[],
    },
    ToolLayout {
        root: ".deno",
        programs: &["bin"],
        prefixes: &[],
    },
    ToolLayout {
        root: ".local/share/pnpm",
        programs: &[],
        prefixes: &[".tools/pnpm/*", "global/*"],
    },
    ToolLayout {
        root: ".local/share/pipx",
        programs: &[],
        prefixes: &["venvs/*", "shared"],
    },
    ToolLayout {
        root: ".local/share/uv",
        programs: &[],
        prefixes: &["tools/*", "python/*"],
    },
    ToolLayout {
        root: "/home/linuxbrew/.linuxbrew",
        programs: &["bin", "sbin"],
        prefixes: &["Cellar/*/*"],
    },
];

/// The caches a confined lane's tools write, each in the lane's own tree
/// under its checkout's `tmp`, named by the variable its tool reads:
/// Cargo's home, npm's cache (`npm_config_cache`, npm's environment form of
/// its `cache` setting) and the cache folder. The operator's own stay
/// read-only: an unconfined build compiles the sources and build scripts
/// under Cargo's `registry/` and `git/`, `npx` runs the packages under
/// npm's `_npx/`, and corepack runs the package managers it keeps under the
/// cache folder.
const OWN_CACHES: [(&str, &str); 3] = [
    ("CARGO_HOME", "cargo-home"),
    ("npm_config_cache", "npm-cache"),
    (CACHE_HOME_VAR, "cache-home"),
];

/// agent-runtime's build cache where it is named.
const RUNTIME_CACHE_VAR: &str = "AGENT_RUNTIME_CACHE";

/// kendex's folder under the cache folder.
const KENDEX_CACHE: &str = "kendex";

/// agent-runtime's build cache under kendex's folder where
/// `AGENT_RUNTIME_CACHE` names none (`skills/agent-runtime/scripts/lib/key.sh`
/// `agent_runtime_cache`).
const RUNTIME_CACHE_DEFAULT: &str = "agent-runtime";

/// A confined lane's own runtime cache under its checkout's `tmp`: outside
/// its mailbox, which a close can archive, since a build there holds a
/// cargo target folder per key.
const OWN_RUNTIME_CACHE: &str = "runtime-cache";
const SEAT_VIEWS: &str = "seat-views";
const CLAUDE_CREDENTIAL_VIEWS: &str = "claude_credential_views";
const PI_SIGN_IN: &str = ".kendex-pi-sign-in";

/// The folder under the runtime folder holding the stand-ins for overseers'
/// private files. The runtime folder is hidden from every confined lane, a
/// desktop grant binding back only the window's Wayland socket in it, so a
/// lane reads its stand-in only through the bind over the private file.
const LANE_SETTINGS: &str = "kendex-lane-settings";

/// The read-and-comment Linear token Fleet publishes for workers in the
/// overseer's private file, which a static SSH lane's clone also takes
/// ([`hosted_worker_token`]).
const WORKER_TOKEN_KEY: &str = "LINEAR_WORKER_APP_TOKEN";

/// The item keys that do no Linear work, whose lanes take no worker token
/// where their record names no tracker: GitHub issues, GitHub verification
/// and owner directives (orch's Tracker Resolution and `verify.md`).
/// lane-host-ssh's `create` keeps the same list.
const NO_LINEAR_ITEMS: [&str; 3] = ["issue-", "verify-gh-", "directive-"];

/// Whether a lane of `item` does Linear work: the tracker its record names,
/// which a caller supplies and which wins (orch's Tracker Resolution), else
/// any key outside [`NO_LINEAR_ITEMS`].
fn works_linear(tracker: Option<&str>, item: &str) -> bool {
    match tracker {
        Some(tracker) => tracker == "linear",
        None => !NO_LINEAR_ITEMS
            .iter()
            .any(|prefix| item.starts_with(prefix)),
    }
}

/// 1Password's CLI, which reads a worker token the private file names by an
/// `op://` reference.
const SECRET_READER: &str = "op";

/// How long the launch waits on that read, as the runtime's other reads of
/// an outside program before a window.
const SECRET_READ: Duration = Duration::from_secs(120);

/// The variable the linear package selects a pre-minted application token
/// from ahead of every other Linear credential: the stand-in hands the
/// worker token under this name, as lane-host-ssh `project_hosted_settings`
/// writes it into a hosted clone's private file.
const APP_TOKEN_KEY: &str = "LINEAR_APP_TOKEN";

/// The lane's private folder: its mailbox under its root, made before the
/// window, written by the lane and its overseer alone.
pub(crate) fn folder(mail_root: &Path, item: &str) -> PathBuf {
    let root = resolved(mail_root).unwrap_or_else(|| mail_root.to_path_buf());
    let private = crate::marker::mailbox_path(&root, item);
    let tmp = root.join("tmp");
    if let Some(physical) = resolved(&tmp).filter(|path| path.starts_with(&root)) {
        // Worktree setup can link tmp inside the checkout. The mailbox
        // below it must still be an ordinary directory when removed.
        let relative = private.strip_prefix(&tmp).expect("mailbox is under tmp");
        physical.join(relative)
    } else {
        private
    }
}

/// What a launch grants, and what it writes before the window so the
/// grants stand: the settings files a carve-out needs and the usage folder
/// the room pick records in.
pub(super) struct Granted {
    pub grants: Grants,
    pub answer: Answer,
    /// The empty settings files, hook registrations and per-worktree git
    /// configuration a read-only carve-out needs where none stands: bwrap
    /// refuses a carve-out whose file is absent, and a folder left writable
    /// there lets the lane write settings, hooks or git configuration that
    /// run in the operator's next session.
    missing: Vec<(PathBuf, &'static str)>,
    /// The line of each link this start left out.
    left_out: Vec<String>,
    /// The line that names the links the first records of this start trust.
    trusted: std::cell::OnceCell<String>,
    git_commondir: Option<PathBuf>,
    /// The common Git folder, recorded for a start that only reads it too.
    git_store: Option<PathBuf>,
    usage: Option<PathBuf>,
    /// The item's own folder of the state directory, made before the window
    /// so its bind stands.
    item_dir: PathBuf,
    /// The folders made where absent so their binds stand: the read-only
    /// ones a lane could otherwise plant (kendex's folder under the cache
    /// folder, the shared runtime cache, the launch records' under the
    /// common git folder and a Codex seat's command rules), and session
    /// folders that need their own mounts.
    kept: Vec<PathBuf>,
    view_dirs: Vec<PathBuf>,
    copilot_locks: Vec<CopilotOperationLock>,
    view_links: Vec<(PathBuf, PathBuf)>,
    view_copies: Vec<(PathBuf, PathBuf)>,
    credential_views: Vec<(PathBuf, PathBuf)>,
    claude_key: Option<String>,
    implicit_claude_home: Option<PathBuf>,
    /// The folders `ORCH_LANE_WRITABLE` granted.
    lane_writable: Vec<PathBuf>,
    lane_readable: Vec<PathBuf>,
    tool_reads_skipped: Vec<PathBuf>,
    codex_project_hooks_skipped: Option<PathBuf>,
    account_links_skipped: Vec<PathBuf>,
    pub(super) selected_program: Option<SelectedProgram>,
    /// A confined lane's own runtime cache, which its line names as
    /// `AGENT_RUNTIME_CACHE`: the pre-window build and the lane's own
    /// runtime calls build there what the shared cache, read-only inside,
    /// does not hold.
    own_cache: Option<PathBuf>,
    /// A confined lane's own tool caches ([`OWN_CACHES`]), each with the
    /// variable its line names it by.
    own_caches: Vec<(&'static str, PathBuf)>,
    /// The shared runtime cache whose binaries the own cache links.
    shared_cache: Option<PathBuf>,
    pi_bridge: Option<PathBuf>,
    pi_claude_transcript: Option<PiClaudeTranscript>,
    pi_view: Option<PiView>,
    lane_settings: Vec<LaneSettings>,
    user_settings: UserSettings,
    /// The folder of the main checkout's `gh` reader, first on the lane's
    /// `PATH` inside its view.
    gh_reader: Option<PathBuf>,
}

/// The read-only view a confined lane sees over a settings source, with
/// Linear credentials removed. The private env file also carries the
/// workers' token as `LINEAR_APP_TOKEN` for Linear items, as lane-host-ssh
/// `project_hosted_settings` writes a hosted clone's private file. The bind
/// exists only in the lane's mount namespace: the owner's shell and the
/// overseer read the file itself. It holds only while the host keeps the
/// file in place: a write that replaces the file, as `sed -i`, an editor's
/// atomic save or a renaming publisher does, detaches the bind in every
/// running lane, which then reads the new file whole.
pub(super) struct LaneSettings {
    /// Every path the lane can read this settings source through.
    destinations: Vec<SettingsBind>,
    stand_in: PathBuf,
    text: Vec<u8>,
    /// The checked worktree-relative name the confined Linear helper opens.
    linear_file: Option<PathBuf>,
}

impl LaneSettings {
    fn linear_env(&self) -> Option<(String, String)> {
        self.linear_file.as_ref().map(|file| {
            (
                agent_runtime::settings::ENV_FILE_KEY.to_owned(),
                file.display().to_string(),
            )
        })
    }

    fn mounts(&self) -> impl Iterator<Item = SeatMount> + '_ {
        self.destinations.iter().map(|(destination, _)| SeatMount {
            source: self.stand_in.clone(),
            destination: destination.clone(),
            writable: false,
        })
    }

    /// Replace the stand-in whole, so a launch that reads it never sees a
    /// part, and a lane already bound to the one it replaces keeps that.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch writes the stand-in its grant binds before the window opens"
    )]
    fn write(&self) -> Result<()> {
        use std::io::Write as _;
        let failed = |path: &Path, cause: &str| {
            refused(
                "grant-write-failed",
                &[("path", &path.display().to_string()), ("cause", cause)],
            )
        };
        let dir = self
            .stand_in
            .parent()
            .expect("the stand-in is in its folder");
        own_folder(dir)?;
        let mut file = tempfile::Builder::new()
            .prefix(".stand-in")
            .tempfile_in(dir)
            .map_err(|e| failed(dir, &e.to_string()))?;
        file.write_all(&self.text)
            .map_err(|e| failed(file.path(), &e.to_string()))?;
        file.persist(&self.stand_in)
            .map_err(|e| failed(&self.stand_in, &e.error.to_string()))?;
        Ok(())
    }
}

/// The mounts after a lane's writable and read-only binds: its seat views'
/// `mounts`, then for a confined launch the settings stand-ins, last, so
/// no writable bind covers them. A confined launch
/// with no runtime folder refuses `lane-settings-unplaced`: the stand-in
/// has nowhere hidden to live.
fn lane_mounts(
    answer: Answer,
    (runtime_dir, user_backing): (Option<&Path>, &Path),
    settings: &Settings,
    (item, tracker, setup_only): (&str, Option<&str>, bool),
    (checkout, writable): (&Path, &[PathBuf]),
    secret_reader: Option<&Path>,
    mut mounts: Vec<SeatMount>,
) -> Result<(Vec<SeatMount>, Vec<LaneSettings>, UserSettings)> {
    let (lane_settings, user) = match (answer, runtime_dir) {
        (Answer::Confined, Some(dir)) => (
            lane_settings(
                settings,
                dir,
                !setup_only && works_linear(tracker, item),
                checkout,
                secret_reader,
            )?
            .into_iter()
            .collect::<Vec<_>>(),
            UserSettings::prepare(settings, user_backing, writable, &mut mounts)?,
        ),
        (Answer::Confined, None) => {
            return Err(refused(
                "lane-settings-unplaced",
                &[("item", item), ("cause", "no-runtime-dir")],
            ));
        }
        (Answer::Unconfined { .. }, _) => (Vec::new(), UserSettings::Inherit),
    };
    mounts.extend(lane_settings.iter().flat_map(LaneSettings::mounts));
    if let UserSettings::View(view) = &user {
        mounts.push(view.cover(view.destination.clone(), false));
        if let Some((file, _)) = view.outside_file() {
            // The sandbox can also read the original file at this path.
            mounts.push(view.cover(file.clone(), true));
        }
        mounts.extend(
            view.seat_aliases
                .iter()
                .map(|alias| view.cover(alias.destination.clone(), alias.file)),
        );
    }
    Ok((mounts, lane_settings, user))
}

enum UserSettings {
    Inherit,
    NoLocation,
    View(UserSettingsView),
}

struct UserSettingsView {
    backing: PathBuf,
    selected: PathBuf,
    destination: PathBuf,
    linked_directory: Option<[u64; 2]>,
    linked: bool,
    target: Option<SettingsBind>,
    text: Option<String>,
    seat_aliases: Vec<SettingsAlias>,
}

struct SettingsAlias {
    destination: PathBuf,
    file: bool,
}

impl UserSettingsView {
    fn outside_file(&self) -> Option<&SettingsBind> {
        self.target
            .as_ref()
            .filter(|(file, _)| !file.starts_with(&self.destination))
    }

    fn cover(&self, destination: PathBuf, file: bool) -> SeatMount {
        SeatMount {
            source: if file {
                self.backing.join("env.toml")
            } else {
                self.backing.clone()
            },
            destination,
            writable: false,
        }
    }

    fn protect_seat_aliases(&mut self, mut mounts: &mut [SeatMount]) -> Result<()> {
        // A seat bind takes its source from the host, independently of the
        // cover the lane sees at that source's own path.
        while let Some((mount, later)) = mounts.split_first_mut() {
            mounts = later;
            let source = crate::archive::resolve(&mount.source);
            if source == mount.destination {
                continue;
            }
            if self
                .target
                .as_ref()
                .is_some_and(|(target, _)| target == &source)
            {
                // A raw lower file bind can retain the old inode after a save.
                *mount = self.cover(mount.destination.clone(), true);
                continue;
            }
            let directory = self.destination.strip_prefix(&source).ok();
            let file = self.target.as_ref().and_then(|(target, _)| {
                if directory.is_some() && target.starts_with(&self.destination) {
                    return None;
                }
                target.strip_prefix(&source).ok()
            });
            for (relative, file) in directory
                .map(|path| (path, false))
                .into_iter()
                .chain(file.map(|path| (path, true)))
            {
                let destination = if relative.as_os_str().is_empty() {
                    mount.destination.clone()
                } else {
                    mount.destination.join(relative)
                };
                let outside = self.outside_file().map(|(path, _)| path);
                if destination.starts_with(&self.destination)
                    || (file && outside == Some(&destination))
                    || mounts
                        .iter()
                        .any(|other| destination.starts_with(&other.destination))
                {
                    continue;
                }
                // A late directory cover must leave the other paths the launch binds usable.
                if self.destination.starts_with(&destination)
                    || outside.is_some_and(|path| paths_overlap(&destination, path))
                    || mounts
                        .iter()
                        .any(|other| other.destination.starts_with(&destination))
                {
                    return Err(settings_unread(
                        &destination,
                        "settings-seat-alias-conflict",
                    ));
                }
                self.seat_aliases.push(SettingsAlias { destination, file });
            }
        }
        Ok(())
    }
}

impl UserSettings {
    fn prepare(
        settings: &Settings,
        backing: &Path,
        writable: &[PathBuf],
        mounts: &mut [SeatMount],
    ) -> Result<Self> {
        let Some(file) = settings.user_settings_file() else {
            return Ok(Self::NoLocation);
        };
        let directory = file.parent().expect("user settings directory");
        let config = directory.parent().unwrap_or(directory);
        let physical_config = crate::archive::resolve(config);
        let physical_directory = directory.file_name().map_or_else(
            || physical_config.clone(),
            |name| physical_config.join(name),
        );
        let follow = |path: &Path| {
            let mut grants = writable_beside_checkout(settings, true)?;
            grants.extend(
                writable
                    .iter()
                    .chain(
                        mounts
                            .iter()
                            .filter(|m| m.writable)
                            .flat_map(|m| [&m.source, &m.destination]),
                    )
                    .map(|path| crate::archive::resolve(path)),
            );
            SettingsLinks {
                config,
                physical_config: &physical_config,
                uid: launch_uid(path)?,
                grants: &grants,
            }
            .resolve(path)
        };
        let (destination, linked_directory) = match settings_entry(&physical_directory)? {
            Some(meta) if meta.is_symlink() => {
                let (target, meta) = follow(&physical_directory)?;
                if !meta.is_dir() {
                    return Err(settings_unread(directory, "not-directory"));
                }
                (target, Some([meta.dev(), meta.ino()]))
            }
            Some(meta) if !meta.is_dir() => {
                return Err(settings_unread(directory, "not-directory"));
            }
            Some(_) | None => (physical_directory, None),
        };
        let entry = destination.join(file.file_name().expect("user settings filename"));
        let (target, linked_file) = match settings_entry(&entry)? {
            Some(meta) if meta.is_symlink() => {
                let (target, meta) = follow(&entry)?;
                if !meta.is_file() {
                    return Err(settings_unread(&entry, "not-file"));
                }
                (Some((target, [meta.dev(), meta.ino()])), true)
            }
            Some(meta) if meta.is_file() => (Some((entry, [meta.dev(), meta.ino()])), false),
            Some(_) => return Err(settings_unread(&entry, "not-file")),
            None => (None, false),
        };
        let text = target
            .as_ref()
            .map(|target| project_user_settings(&file, target))
            .transpose()?;
        let mut view = UserSettingsView {
            backing: backing.to_path_buf(),
            selected: file,
            destination,
            linked_directory,
            linked: linked_file || linked_directory.is_some(),
            target,
            text,
            seat_aliases: Vec::new(),
        };
        if view.linked {
            view.protect_seat_aliases(mounts)?;
        }
        Ok(Self::View(view))
    }

    fn locator(&self) -> Option<String> {
        match self {
            Self::Inherit => None,
            Self::NoLocation => Some(String::new()),
            Self::View(view) => Some(view.destination.join("env.toml").display().to_string()),
        }
    }

    fn env(&self) -> Option<(String, String)> {
        self.locator().map(|path| {
            (
                agent_runtime::settings::LANE_USER_SETTINGS_FILE_KEY.to_owned(),
                path,
            )
        })
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "prepare the confined lane's user settings directory and its read-only backing"
    )]
    fn write(&self) -> Result<Vec<SettingsBind>> {
        use std::io::Write as _;
        use std::os::unix::fs::DirBuilderExt as _;

        let Self::View(view) = self else {
            return Ok(Vec::new());
        };
        let failed = |path: &Path, error: std::io::Error| settings_unread(path, &error.to_string());
        // The destination must exist even when the user creates the file
        // after launch. Only the dedicated directory is covered by the bind.
        if view.linked_directory.is_none() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&view.destination)
                .map_err(|e| failed(&view.destination, e))?;
        }
        let directory = view.selected.parent().expect("user settings directory");
        let resolved = directory.canonicalize().map_err(|e| failed(directory, e))?;
        let identity = resolved.metadata().map_err(|e| failed(&resolved, e))?;
        let directory_id = [identity.dev(), identity.ino()];
        if resolved != view.destination {
            return Err(settings_unread(directory, "settings-link-changed"));
        }
        if view.linked_directory.is_some_and(|id| id != directory_id) {
            return Err(settings_unread(directory, "settings-link-changed"));
        }
        let file_changed = if view.linked {
            private_file_target(&LinkRecords::default(), &view.selected)? != view.target
        } else {
            settings_entry(&view.selected)?.is_some_and(|meta| meta.is_symlink())
        };
        if file_changed {
            return Err(settings_unread(&view.selected, "settings-link-changed"));
        }
        // An intent owns its backing. A later launch must never rewrite an
        // existing directory because a live bind can still see its children.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&view.backing)
            .map_err(|e| failed(&view.backing, e))?;
        if let Some(text) = &view.text {
            let file = view.backing.join("env.toml");
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file)
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|e| failed(&file, e))?;
        }
        let mut binds = vec![(resolved, directory_id)];
        if view.linked_directory.is_some() {
            // The lane also reads through the folder link, which can later
            // point past the cover. The file link stays off the list: one
            // replaced target would then give two events.
            binds.push((directory.to_path_buf(), directory_id));
        }
        // The watch reads host paths. A seat alias shares the identity of
        // its original, and its destination may exist only inside the lane.
        if let Some(target) = &view.target
            && (view.outside_file().is_some() || view.seat_aliases.iter().any(|alias| alias.file))
        {
            binds.push(target.clone());
        }
        Ok(binds)
    }
}

fn settings_entry(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(settings_unread(path, &error.to_string())),
    }
}

fn launch_uid(path: &Path) -> Result<u32> {
    // Local confinement runs on Linux. The kernel lists real, effective,
    // saved and filesystem UIDs in that order.
    std::fs::read_to_string("/proc/self/status")
        .map_err(|error| settings_unread(path, &error.to_string()))?
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|uids| uids.split_whitespace().nth(1))
        .and_then(|uid| uid.parse().ok())
        .ok_or_else(|| settings_unread(path, "settings-owner-unread"))
}

struct SettingsLinks<'a> {
    config: &'a Path,
    physical_config: &'a Path,
    uid: u32,
    grants: &'a [PathBuf],
}

impl SettingsLinks<'_> {
    fn resolve(&self, path: &Path) -> Result<(PathBuf, std::fs::Metadata)> {
        let target = self.follow(path, &mut Vec::new())?;
        let meta =
            settings_entry(&target)?.ok_or_else(|| settings_unread(&target, "unresolved-link"))?;
        Ok((target, meta))
    }

    fn follow(&self, link: &Path, chain: &mut Vec<PathBuf>) -> Result<PathBuf> {
        let unread = |path: &Path, error: std::io::Error| settings_unread(path, &error.to_string());
        let meta = link.symlink_metadata().map_err(|e| unread(link, e))?;
        self.check(link, &meta)?;
        if chain.iter().any(|path| path == link) {
            return Err(settings_unread(link, "link-loop"));
        }
        // Canonicalization checks the destination but hides intermediate links.
        let expected = link.canonicalize().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                settings_unread(link, "unresolved-link")
            } else {
                unread(link, e)
            }
        })?;
        let contents = link.read_link().map_err(|e| unread(link, e))?;
        let target = link.parent().expect("settings link parent").join(contents);
        // The original config prefix can contain symlinks on the host.
        let (prefix, suffix) = self
            .config
            .ancestors()
            .find_map(|prefix| {
                target
                    .strip_prefix(prefix)
                    .ok()
                    .map(|suffix| (prefix, suffix))
            })
            .expect("absolute settings paths share the root");
        let mut path = if prefix == self.config {
            self.physical_config.to_path_buf()
        } else {
            prefix.canonicalize().map_err(|e| unread(prefix, e))?
        };
        chain.push(link.to_path_buf());
        for part in suffix.components() {
            path.push(part.as_os_str());
            if part == Component::ParentDir {
                path = path.canonicalize().map_err(|e| unread(&path, e))?;
            } else if path
                .symlink_metadata()
                .map_err(|e| unread(&path, e))?
                .is_symlink()
            {
                path = self.follow(&path, chain)?;
            }
        }
        chain.pop();
        if path != expected {
            return Err(settings_unread(link, "settings-link-changed"));
        }
        let meta = path.symlink_metadata().map_err(|e| unread(&path, e))?;
        self.check(&path, &meta)?;
        Ok(path)
    }

    fn check(&self, path: &Path, meta: &std::fs::Metadata) -> Result<()> {
        if meta.uid() != self.uid {
            return Err(settings_unread(path, "settings-link-owner"));
        }
        if self
            .grants
            .iter()
            .any(|grant| path.starts_with(grant) || (meta.is_dir() && grant.starts_with(path)))
        {
            return Err(settings_unread(path, "settings-link-writable"));
        }
        Ok(())
    }
}

fn project_user_settings(path: &Path, (target, identity): &SettingsBind) -> Result<String> {
    use std::fmt::Write as _;
    use std::io::Read as _;

    let unread = |error: std::io::Error| settings_unread(path, &error.to_string());
    let mut file = std::fs::File::open(target).map_err(unread)?;
    let meta = file.metadata().map_err(unread)?;
    if !meta.is_file() || [meta.dev(), meta.ino()] != *identity {
        return Err(settings_unread(path, "settings-link-changed"));
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data).map_err(unread)?;
    check_private_file_bytes(path, &data)?;
    let source = std::str::from_utf8(&data).map_err(|_| settings_unread(path, "invalid-utf8"))?;
    let values = agent_runtime::settings::settings_text(path, source)?;
    let mut text = String::from("[env]\n");
    for (key, value) in values {
        if confine::LINEAR_CREDENTIALS.contains(&key.as_str()) {
            continue;
        }
        // The settings grammar admits a literal string for values that
        // contain a backslash or double quote, and a basic string otherwise.
        let quote = if value.contains(['\\', '"']) {
            '\''
        } else {
            '"'
        };
        writeln!(text, "{key} = {quote}{value}{quote}").expect("writing to a String");
    }
    Ok(text)
}

/// Build the stand-in from the common checkout on first launch and relaunch.
/// Cover the lane's own selection and any file worktree setup placed at the
/// common relative name. Linear opens a checked lane path under either name.
/// `lane-settings-unlinked` means neither lane path exists for Linear.
/// `lane-settings-unread` covers an unreadable path or a lane file with no
/// common source. A BOM or NUL in that source refuses `lane-settings-invalid`.
fn lane_settings(
    settings: &Settings,
    runtime_dir: &Path,
    linear: bool,
    checkout: &Path,
    secret_reader: Option<&Path>,
) -> Result<Option<LaneSettings>> {
    let rule = link_records(settings)?;
    let common = &settings.roots.common;
    let common_name = settings.private_env_name(common)?;
    let path = common_name.at(common)?;
    let shown = path.display().to_string();
    let common_target = private_file_target(&rule, &path)?;
    let lane_name = settings.private_env_name(checkout)?;
    let lane_file = lane_name.at(checkout)?;
    // The worktree package links the main checkout's file into a checkout,
    // between two starts too. That file is read by its own name.
    let target = |file: &Path| match std::fs::read_link(file) {
        Ok(text) if text == path && common_target.is_some() => Ok(common_target.clone()),
        _ => private_file_target(&rule, file),
    };
    let lane_target = if lane_file == path {
        common_target.clone()
    } else {
        target(&lane_file)?
    };
    let common_in_lane = common_name.at(checkout)?;
    let common_lane_target = if common_in_lane == lane_file {
        None
    } else {
        target(&common_in_lane)?
    };
    let checked_name = lane_target
        .as_ref()
        .map(|_| lane_name.relative())
        .or_else(|| common_lane_target.as_ref().map(|_| common_name.relative()));
    let unlinked = || {
        refused(
            "lane-settings-unlinked",
            &[
                ("path", &lane_file.display().to_string()),
                ("private", &shown),
                (
                    "fix",
                    "link the lane's private file to the overseer's, which holds LINEAR_WORKER_APP_TOKEN: add it to WORKTREE_SYMLINKS, then run the worktree skill's fix-links for this checkout from the main checkout",
                ),
            ],
        )
    };
    let Some((private, identity)) = common_target else {
        if let Some(lane_entry) = lane_target
            .is_some()
            .then_some(&lane_file)
            .or_else(|| common_lane_target.is_some().then_some(&common_in_lane))
        {
            return Err(refused(
                "lane-settings-unread",
                &[
                    ("path", &lane_entry.display().to_string()),
                    ("private", &shown),
                    ("cause", "no-common-file"),
                    (
                        "fix",
                        "remove the lane's private file or create the main checkout's private file",
                    ),
                ],
            ));
        }
        if !linear {
            return Ok(None);
        }
        if lane_file == path {
            return Err(unlinked());
        }
        return Err(worker_refusal(
            &shown,
            "linear-worker-credential-missing",
            "absent",
        ));
    };
    let linear_file = if linear {
        Some(checked_name.ok_or_else(unlinked)?.to_owned())
    } else {
        None
    };
    let data = private_file_bytes(&path, &private)?;
    let mut destinations = vec![(private.clone(), identity)];
    for target in [lane_target, common_lane_target].into_iter().flatten() {
        if !destinations.iter().any(|(path, _)| path == &target.0) {
            destinations.push(target);
        }
    }
    let mut text = linear_lines().replace_all(&data, &b""[..]).into_owned();
    if linear_file.is_some() {
        let token = worker_token(&path, &data, settings.home.as_deref(), secret_reader)?;
        if !text.is_empty() && !text.ends_with(b"\n") {
            text.push(b'\n');
        }
        text.extend_from_slice(format!("{APP_TOKEN_KEY}='{token}'\n").as_bytes());
    }
    let mut key = DefaultHasher::new();
    (&private, linear).hash(&mut key);
    Ok(Some(LaneSettings {
        stand_in: runtime_dir
            .join(LANE_SETTINGS)
            .join(format!("{:016x}.env", key.finish())),
        destinations,
        text,
        linear_file,
    }))
}

/// Resolve an existing bind target without opening its contents. A dangling
/// link and a non-regular file cannot take a private file's stand-in.
fn private_file_target(rule: &LinkRecords, path: &Path) -> Result<Option<SettingsBind>> {
    use std::io::ErrorKind::NotFound;

    let target = match std::fs::canonicalize(path) {
        Ok(_) => rule.follow(path)?.place,
        Err(e) if e.kind() == NotFound => match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == NotFound => return Ok(None),
            Err(e) => return Err(settings_unread(path, &e.to_string())),
            Ok(_) => return Err(settings_unread(path, "unresolved-link")),
        },
        Err(e) => return Err(settings_unread(path, &e.to_string())),
    };
    let meta = std::fs::metadata(&target).map_err(|e| settings_unread(path, &e.to_string()))?;
    if !meta.is_file() {
        return Err(settings_unread(path, "not-file"));
    }
    Ok(Some((target, [meta.dev(), meta.ino()])))
}

/// The bytes of the private file at `path`, read from `target`, the regular
/// file [`private_file_target`] resolved it to. A BOM or NUL refuses
/// `lane-settings-invalid`. Both lane routes read their private file through
/// it, the confined launch and [`hosted_worker_token`].
fn private_file_bytes(path: &Path, target: &Path) -> Result<Vec<u8>> {
    let data =
        confine::read_no_follow(target).map_err(|e| settings_unread(path, &e.to_string()))?;
    check_private_file_bytes(path, &data)?;
    Ok(data)
}

fn check_private_file_bytes(path: &Path, data: &[u8]) -> Result<()> {
    if data.starts_with(b"\xEF\xBB\xBF") || data.contains(&0) {
        return Err(refused(
            "lane-settings-invalid",
            &[
                ("path", &path.display().to_string()),
                (
                    "fix",
                    "remove the byte order mark or NUL bytes before launching",
                ),
            ],
        ));
    }
    Ok(())
}

fn settings_unread(path: &Path, cause: &str) -> crate::error::Error {
    let path = path.display().to_string();
    let fix = "restore the private settings file or its link";
    refused(
        "lane-settings-unread",
        &[("path", &path), ("cause", cause), ("fix", fix)],
    )
}

/// Every line of a private file that assigns a Linear credential
/// ([`confine::LINEAR_CREDENTIALS`]), an `export` form included, matched as
/// lane-host-ssh's `LINEAR_ASSIGNMENT` matches it. Bytes, not text: a line
/// holding bytes that are not UTF-8 is still removed whole.
fn linear_lines() -> &'static regex::bytes::Regex {
    static LINES: OnceLock<regex::bytes::Regex> = OnceLock::new();
    LINES.get_or_init(|| {
        regex::bytes::Regex::new(&format!(
            r"(?m-u)^[ \t\r\x0B\x0C]*(?:export[ \t\r\x0B\x0C]+)?(?:{})[ \t]*=[^\n]*(?:\n|$)",
            confine::LINEAR_CREDENTIALS.join("|")
        ))
        .expect("the credential names form a pattern")
    })
}

/// The workers' Linear token a static SSH lane's clone takes, read from the
/// controller checkout `project` by the reader a confined local launch
/// uses: the private file `project`'s settings select, the caller's
/// `KENDEX_ENV_FILE` (`named`) first. lane-host-ssh `create` reads it through
/// `orch-runtime lane worker-token`. The file is admitted as that launch
/// admits it ([`private_file_target`], [`private_file_bytes`]), so one file
/// gets one verdict on either route; an absent file refuses
/// `linear-worker-credential-missing` with `cause=absent`.
pub fn hosted_worker_token(
    project: &Path,
    named: Option<&str>,
    home: Option<&str>,
) -> Result<String> {
    let path = agent_runtime::settings::local_private_env_name(project, named)?.at(project)?;
    let Some((target, _)) = private_file_target(&LinkRecords::default(), &path)? else {
        return Err(worker_refusal(
            &path.display().to_string(),
            "linear-worker-credential-missing",
            "absent",
        ));
    };
    let data = private_file_bytes(&path, &target)?;
    worker_token(
        &path,
        &data,
        home,
        crate::ready::on_path(SECRET_READER).as_deref(),
    )
}

/// The workers' Linear token the private file `data` at `path` names: an
/// `op://` reference is read through `secret_reader`. Each refusal carries
/// the file as `path` and a `fix`:
///
/// - `linear-worker-credential-missing`: no token, or an empty one.
/// - `linear-worker-credential-unreadable`: `cause=shell-form` for a value
///   only a shell reads, or a [`SecretUnread`] cause for a reference the
///   reader could not read.
/// - `linear-worker-credential-invalid`: a reference that read as another
///   reference, or a token the lane's shell could not take whole in single
///   quotes.
fn worker_token(
    path: &Path,
    data: &[u8],
    home: Option<&str>,
    secret_reader: Option<&Path>,
) -> Result<String> {
    use agent_runtime::settings::{Keys, private_env_text};
    let keys = Keys {
        read: &[&[WORKER_TOKEN_KEY]],
        load: &[],
    };
    let shown = path.display().to_string();
    let env = private_env_text(path, home, &String::from_utf8_lossy(data), &keys)?;
    if env.passed_over.iter().any(|key| key == WORKER_TOKEN_KEY) {
        return Err(worker_refusal(
            &shown,
            "linear-worker-credential-unreadable",
            "shell-form",
        ));
    }
    let token = env
        .values
        .into_iter()
        .rev()
        .find(|(key, _)| key == WORKER_TOKEN_KEY)
        .map(|(_, value)| value)
        .unwrap_or_default();
    let token = if token.starts_with("op://") {
        read_secret(secret_reader, &token).map_err(|unread| unread.refusal(&shown))?
    } else {
        token
    };
    if token.is_empty() {
        return Err(worker_refusal(
            &shown,
            "linear-worker-credential-missing",
            "empty",
        ));
    }
    if token.starts_with("op://") {
        return Err(worker_refusal(
            &shown,
            "linear-worker-credential-invalid",
            "reference",
        ));
    }
    if token.contains(['\'', '\r', '\n', '\0']) {
        return Err(worker_refusal(
            &shown,
            "linear-worker-credential-invalid",
            "unquotable",
        ));
    }
    Ok(token)
}

/// A worker-token refusal `key` for the private file `path`, with its
/// `cause` and the fix lane-host-ssh names for the same key.
fn worker_refusal(path: &str, key: &'static str, cause: &str) -> crate::error::Error {
    let fix = match key {
        "linear-worker-credential-invalid" => {
            "publish a pre-minted worker token as LINEAR_WORKER_APP_TOKEN"
        }
        "linear-worker-credential-unreadable" => {
            "check Fleet publication of LINEAR_WORKER_APP_TOKEN in the overseer's private settings"
        }
        _ => "publish LINEAR_WORKER_APP_TOKEN in the overseer's private settings",
    };
    refused(key, &[("path", path), ("cause", cause), ("fix", fix)])
}

/// Why `op read` gave no worker token: each a `cause` of
/// `linear-worker-credential-unreadable`, with the fix that cause asks for.
enum SecretUnread {
    /// No `op` on this machine's `PATH`.
    ReaderAbsent,
    /// The `op` found did not start.
    ReaderNotStarted,
    /// `op` gave no answer within [`SECRET_READ`], or its output could not
    /// be read.
    NoAnswer,
    /// `op` exited with this status, or by a signal where `None`.
    Exit(Option<i32>),
    /// `op` answered with no secret.
    Empty,
    /// `op` answered with bytes that are not text.
    NotText,
}

impl SecretUnread {
    fn refusal(self, path: &str) -> crate::error::Error {
        let bound = format!(
            "sign in to 1Password (op signin) so op read answers within {} seconds, then launch again",
            SECRET_READ.as_secs()
        );
        let (cause, status, fix) = match self {
            SecretUnread::ReaderAbsent => (
                "reader-absent",
                None,
                "install 1Password's CLI (op) on this machine's PATH, or publish a plain token as LINEAR_WORKER_APP_TOKEN",
            ),
            SecretUnread::ReaderNotStarted => (
                "reader-not-started",
                None,
                "make the op on this machine's PATH a program this user can run",
            ),
            SecretUnread::NoAnswer => ("reader-no-answer", None, bound.as_str()),
            SecretUnread::Exit(code) => (
                "reader-exit",
                Some(code.map_or_else(|| "signal".to_owned(), |code| code.to_string())),
                "run op read on the reference to see op's own error: sign in to 1Password, or correct the op:// reference in LINEAR_WORKER_APP_TOKEN",
            ),
            SecretUnread::Empty => (
                "reader-empty",
                None,
                "store the worker token in the 1Password field the reference names",
            ),
            SecretUnread::NotText => (
                "reader-not-text",
                None,
                "store the worker token as text in the 1Password field the reference names",
            ),
        };
        let mut fields = vec![("path", path), ("cause", cause)];
        fields.extend(status.as_deref().map(|status| ("status", status)));
        fields.push(("fix", fix));
        refused("linear-worker-credential-unreadable", &fields)
    }
}

/// The secret an `op://` `reference` names, read by `reader`, the trailing
/// line ends a shell's command substitution drops removed.
#[allow(
    clippy::disallowed_methods,
    reason = "the one reader of the worker's Linear token reference, through 1Password's CLI: a confined launch reads it before the window, and the static SSH provider through orch-runtime lane worker-token"
)]
fn read_secret(
    reader: Option<&Path>,
    reference: &str,
) -> std::result::Result<String, SecretUnread> {
    let out = agent_runtime::host::run(
        SECRET_READER,
        reader.ok_or(SecretUnread::ReaderAbsent)?,
        "worker-token-read",
        &["read", reference],
        SECRET_READ,
    )
    // The runner reports a program that never started, or one that gave no
    // answer within the bound or whose pipe failed.
    .map_err(|error| {
        if matches!(error, agent_runtime::Error::NotStarted { .. }) {
            SecretUnread::ReaderNotStarted
        } else {
            SecretUnread::NoAnswer
        }
    })?;
    if !out.status.success() {
        return Err(SecretUnread::Exit(out.status.code()));
    }
    let secret = String::from_utf8(out.stdout).map_err(|_| SecretUnread::NotText)?;
    let secret = secret.trim_end_matches('\n');
    if secret.is_empty() {
        return Err(SecretUnread::Empty);
    }
    Ok(secret.to_owned())
}

/// The settings file a seat of `harness` runs code from, and its empty
/// form: Codex's TOML configuration, every other harness's JSON settings.
fn settings_file(harness: Harness) -> (&'static str, &'static str) {
    match harness {
        Harness::Codex => ("config.toml", ""),
        Harness::Claude | Harness::Copilot | Harness::Pi => ("settings.json", "{}\n"),
    }
}

/// What the launch makes for an absent code entry of a seat so its
/// read-only bind stands.
enum AbsentForm {
    /// A file holding these bytes.
    File(&'static str),
    /// An empty folder.
    Folder,
}

/// A hook registration holding no hook, as kendex's hook writer serializes
/// one (`crates/core/src/configedit/mod.rs` `ConfigEdit::apply`).
const EMPTY_HOOKS: &str = "{\n  \"hooks\": {}\n}\n";

/// The empty form of an absent code entry of a `harness` seat: Codex's and
/// the pi-hooks carrier's hook registrations holding no hook, their hook
/// script folders holding no script, Codex's command rules folder holding no
/// rule and its instructions and `.env` holding no text, which Codex reads
/// as none.
/// `None` for an entry left absent: Pi stops at start over an empty `hooks/`,
/// and a Pi root on the host takes no new folder.
fn absent_form(harness: Harness, entry: &str) -> Option<AbsentForm> {
    match (harness, entry) {
        (Harness::Codex, "hooks.json") | (Harness::Pi, "kendex/hooks.json") => {
            Some(AbsentForm::File(EMPTY_HOOKS))
        }
        (Harness::Codex, "AGENTS.md" | ".env") => Some(AbsentForm::File("")),
        (Harness::Codex, "hooks" | "rules") | (Harness::Pi, "kendex/hooks") => {
            Some(AbsentForm::Folder)
        }
        _ => None,
    }
}

/// The empty form a Pi lane's view holds for a top-level code entry its root
/// lacks. The view is the lane's own, so its folders never reach the root.
fn pi_view_form(entry: &str) -> Option<AbsentForm> {
    let (settings, empty) = settings_file(Harness::Pi);
    match entry {
        "extensions" | "packages" => Some(AbsentForm::Folder),
        name if name == settings => Some(AbsentForm::File(empty)),
        _ => None,
    }
}

/// A path as the kernel resolves it, so a bind names the folder a link
/// leads to; `None` for one that does not stand.
fn resolved(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// An optional launch input may be absent. An unreadable input still names
/// the path so a permission failure cannot remove part of the worker's view.
pub(super) fn launch_input(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(agent_runtime::Error::io("inspect launch input", path, error).into()),
    }
}

/// What a start may follow a link by ([`LinkRecords::follow`]): the records in
/// the account state. Every name a view mounts or copies goes through it. A
/// Claude folder's sign-in is read by its own name: no start writes there.
fn link_records(settings: &Settings) -> Result<LinkRecords> {
    let state = crate::archive::resolve(&settings.account_state.get()?);
    Ok(LinkRecords::of(&state))
}

/// `rule` for what a worker reads: a link may also lead into a folder that
/// each worker reads, one of `readable` or kendex's sources. `rule` itself
/// follows those, so no link admits itself.
fn reading_links(
    rule: &LinkRecords,
    readable: &[PathBuf],
    app_cache: Option<&Path>,
) -> Result<LinkRecords> {
    let sources = app_cache.map(|cache| cache.join("sources"));
    let readable = readable
        .iter()
        .chain(&sources)
        .map(|path| Ok(rule.follow(path)?.place))
        .collect::<Result<_>>()?;
    Ok(LinkRecords {
        dir: rule.dir.clone(),
        readable,
    })
}

/// What each confined start runs under, which checks its mounts.
fn launcher(links: LinkRecords) -> Result<Option<Launcher>> {
    let program = std::env::current_exe()
        .map_err(|error| refused("grant-launcher", &[("cause", &error.to_string())]))?;
    Ok(Some(Launcher { program, links }))
}

/// The place `path` leads to. A link whose place cannot be read, absent or
/// refused, refuses `grant-link-unreadable`: the harness could not read
/// through it, and the lane could make an absent place.
fn place(rule: &LinkRecords, path: &Path) -> Result<PathBuf> {
    let place = rule.follow(path)?.place;
    if place != path
        && let Err(error) = std::fs::File::open(&place)
        && path.is_symlink()
    {
        return Err(refused(
            "grant-link-unreadable",
            &[
                ("path", &path.display().to_string()),
                ("cause", &error.to_string()),
                ("fix", "restore the link's target or remove the link"),
            ],
        ));
    }
    Ok(place)
}

/// The place of an entry the harness starts without: `None` for a link that
/// is left out, one with no place as it stands and one no record holds by a
/// line that names it with the command that accepts it.
fn optional_place(
    rule: &LinkRecords,
    path: &Path,
    left_out: &mut Vec<String>,
) -> Result<Option<PathBuf>> {
    match rule.follow(path) {
        Ok(followed) if path.is_symlink() && launch_input(&followed.place)?.is_none() => Ok(None),
        Ok(_) => place(rule, path).map(Some),
        Err(error) if error.key() == LINK_CHANGED => {
            left_out.push(crate::protocol::diagnostic_line(&error.into()));
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

/// Hold the link records read-only where a grant covers them, and refuse a
/// start that could write them otherwise. A folder between the grant and the
/// records is bound in place, so no worker puts another there.
fn hold_records(
    records: &Path,
    mounts: &[SeatMount],
    writable: &mut Vec<PathBuf>,
    read_only: &mut Vec<PathBuf>,
    made: &mut Vec<PathBuf>,
) -> Result<()> {
    let holdable = |path: &Path| records != path && records.starts_with(path);
    let covered = writable.iter().any(|path| holdable(path));
    // A seat's own mounts follow the read-only binds, and would undo one.
    let sources = mounts.iter().filter(|m| m.writable).map(|m| &m.source);
    for path in writable
        .iter()
        .filter(|path| !holdable(path))
        .chain(sources)
    {
        if paths_overlap(&crate::archive::resolve(path), records) {
            return Err(refused(
                "grant-link-records-writable",
                &[
                    ("path", &path.display().to_string()),
                    ("records", &records.display().to_string()),
                    ("fix", "grant a folder that does not hold the records"),
                ],
            ));
        }
    }
    if covered {
        let holds = |dir: &&Path| writable.iter().any(|grant| dir.starts_with(grant));
        for dir in records
            .ancestors()
            .skip(1)
            .take_while(holds)
            .map(Path::to_owned)
            .collect::<Vec<_>>()
        {
            hold_folder(dir, writable, made)?;
        }
        made.push(records.to_owned());
        read_only.push(records.to_owned());
    }
    Ok(())
}

/// Bind `folder`, which holds a read-only entry below a writable seat's top
/// level, writable in place: the kernel renames no mount point, so the lane
/// cannot move the folder off its entry and plant a new one at its path.
/// One absent is made before the window. A link refuses `grant-link-unheld`
/// naming it, since a link can be renamed whatever its target, and a folder
/// that cannot be read `grant-seats-unread`.
fn hold_folder(
    folder: PathBuf,
    writable: &mut Vec<PathBuf>,
    made: &mut Vec<PathBuf>,
) -> Result<()> {
    if writable.contains(&folder) {
        return Ok(());
    }
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(refused(
                "grant-link-unheld",
                &[("path", &folder.display().to_string())],
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => made.push(folder.clone()),
        Err(e) => {
            return Err(refused(
                "grant-seats-unread",
                &[
                    ("path", &folder.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            ));
        }
    }
    writable.push(folder);
    Ok(())
}

/// The grants of a seat its harness must write whole: the seat writable and
/// each entry it runs code from read-only over it, with the empty forms the
/// launch makes so those binds stand.
fn whole_home(
    seat: &Path,
    kind: Harness,
    code: &[&str],
    (writable, read_only): (&mut Vec<PathBuf>, &mut Vec<PathBuf>),
    (missing, kept): (&mut Vec<(PathBuf, &'static str)>, &mut Vec<PathBuf>),
) -> Result<()> {
    let (name, empty) = settings_file(kind);
    let file = seat.join(name);
    writable.push(seat.to_path_buf());
    if std::fs::symlink_metadata(&file).is_err() {
        missing.push((file.clone(), empty));
    }
    read_only.push(file);
    // A code entry binds read-only only where it stands, or where the
    // launch writes its empty form: every bwrap mount over an absent one
    // makes its mount point in the home on the host. The lane can make one
    // that has no empty form ([`absent_form`]).
    for entry in code {
        if let Some(folder) = Path::new(entry)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
        {
            hold_folder(seat.join(folder), writable, kept)?;
        }
        let path = seat.join(entry);
        if std::fs::symlink_metadata(&path).is_ok() {
            read_only.push(path);
        } else if let Some(form) = absent_form(kind, entry) {
            match form {
                AbsentForm::File(empty) => missing.push((path.clone(), empty)),
                AbsentForm::Folder => kept.push(path.clone()),
            }
            read_only.push(path);
        }
    }
    // Codex writes its skills as it runs, so the folder binds writable in
    // place. A link there is the seat's own, which [`CodexSeatLinks`] binds.
    let skills = seat.join("skills");
    if kind == Harness::Codex && !skills.is_symlink() {
        hold_folder(skills, writable, kept)?;
    }
    // Another start's home is not this one's to change, nor is the way to it.
    let homes = seat.join(trust::LANE_HOMES);
    if kind == Harness::Codex && trust::account_of(seat) == seat && !homes.is_symlink() {
        hold_folder(homes.clone(), writable, kept)?;
        read_only.push(homes);
    }
    Ok(())
}

/// Judge each entry a start holds before it makes an absent one: those of each
/// seat it writes whole, and those of each Git folder of `stores`.
fn check_held(
    rule: &LinkRecords,
    seats: &[(PathBuf, Harness)],
    stores: impl IntoIterator<Item = PathBuf>,
) -> Result<()> {
    for (seat, kind) in seats {
        if let HomeWrites::Whole(code) = kind.home_writes() {
            for name in [settings_file(*kind).0, "skills"].iter().chain(code) {
                rule.follow(&seat.join(name))?;
            }
        }
    }
    // A Git folder that is a link itself has a refusal of its own.
    for store in stores.into_iter().filter(|store| !store.is_symlink()) {
        for name in confine::GIT_HELD {
            rule.follow(&store.join(name))?;
        }
    }
    Ok(())
}

/// Keep what Git reads its programs from read-only: the settings and hooks
/// of the store `git`, or the file a linked checkout has in its place. A
/// start that writes the store gives it an absent hooks folder in `made`.
fn hold_git(
    git: &Path,
    mut made: Option<&mut Vec<PathBuf>>,
    read_only: &mut Vec<PathBuf>,
    missing: &mut Vec<(PathBuf, &'static str)>,
) -> Result<()> {
    if launch_input(git)?.is_some_and(|meta| meta.is_file()) {
        read_only.push(git.to_path_buf());
        return Ok(());
    }
    let hooks = git.join("hooks");
    for path in [&hooks, &git.join("config")] {
        if std::fs::symlink_metadata(path).is_ok() {
            read_only.push(path.clone());
        } else if let (true, Some(made)) = (path == &hooks, made.as_deref_mut()) {
            made.push(hooks.clone());
            read_only.push(hooks.clone());
        }
    }
    // Git reads this one under `extensions.worktreeConfig`, which the
    // worktree package sets. An absent one is written empty, so it binds.
    let worktree_config = git.join("config.worktree");
    if std::fs::symlink_metadata(&worktree_config).is_err() {
        missing.push((worktree_config.clone(), ""));
    }
    read_only.push(worktree_config);
    Ok(())
}

/// Where a session folder binds: a link binds the folder it leads to at
/// that folder's own path, since bwrap mounts on no link. One absent is
/// made before the window.
fn seat_folder(rule: &LinkRecords, path: PathBuf, made: &mut Vec<PathBuf>) -> Result<PathBuf> {
    match std::fs::symlink_metadata(&path) {
        Ok(_) => place(rule, &path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            made.push(path.clone());
            Ok(path)
        }
        Err(e) => Err(seat_read_failed(&path, e)),
    }
}

/// The entries of a Copilot lane's own seat its view does not bind from the
/// seat whole: Copilot's launcher locks `settings.json` and writes `logs/`
/// as it starts, and its settings sync renames over the settings, so each
/// is the view's own; the session store and the status-line records are
/// bound in part ([`SeatViews::copilot_own`]).
const COPILOT_OWN_ENTRIES: [&str; 4] = [
    COPILOT_SETTINGS,
    COPILOT_LOGS,
    COPILOT_SESSION_STATE,
    COPILOT_STATUS_DIR,
];
const COPILOT_SETTINGS: &str = "settings.json";
const COPILOT_LOGS: &str = "logs";
const COPILOT_OPERATION_LOCKS: &str = ".session-operation-locks";

fn copilot_operation_lock(store: &Path, id: &str) -> PathBuf {
    store
        .join(COPILOT_OPERATION_LOCKS)
        .join(format!("{id}.lock"))
}

struct CopilotOperationLock {
    canonical: PathBuf,
    mountpoint: PathBuf,
}

impl CopilotOperationLock {
    fn write(&self) -> Result<()> {
        own_folder(self.canonical.parent().expect("operation lock folder"))?;
        for path in [&self.canonical, &self.mountpoint] {
            keep_lock_file(path)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct SeatViews {
    mounts: Vec<SeatMount>,
    directories: Vec<PathBuf>,
    links: Vec<(PathBuf, PathBuf)>,
    shared_dirs: Vec<PathBuf>,
    copilot_locks: Vec<CopilotOperationLock>,
    private_targets: Vec<PathBuf>,
    /// Files copied into a view's private home before the window, each from
    /// the seat's file to the copy; one the seat lacks is not copied.
    copies: Vec<(PathBuf, PathBuf)>,
    credential_views: Vec<(PathBuf, PathBuf)>,
    skipped_links: Vec<PathBuf>,
    left_out: Vec<String>,
    rule: LinkRecords,
}

/// What a seat's view keeps of the launch's own: a Claude home's
/// state file, bound read-only in its place, or a Copilot lane's session,
/// whose folder and operation lock alone the view shares writable.
#[derive(Clone, Copy)]
enum SeatOwn<'a> {
    ClaudeState(&'a Path),
    CopilotSession { id: &'a str, setup_only: bool },
}

struct ClaudeProject<'a> {
    cwd: &'a Path,
    repository: &'a Path,
    key: &'a str,
}

fn seat_backing(view_root: &Path, seat: &Path) -> PathBuf {
    let mut key = DefaultHasher::new();
    seat.hash(&mut key);
    view_root.join(format!("{:016x}", key.finish()))
}

#[derive(Deserialize, Serialize)]
struct ClaudeCredentialView {
    seat: PathBuf,
    device: u64,
    inode: u64,
}

impl ClaudeCredentialView {
    fn open(seat: &Path, projection: &Path) -> Result<(Self, std::fs::File)> {
        use std::os::fd::AsRawFd as _;
        let open =
            std::fs::File::open(projection).map_err(|error| seat_read_failed(projection, error))?;
        let fd = format!("/proc/self/fd/{}", open.as_raw_fd());
        let meta = open
            .metadata()
            .map_err(|error| seat_read_failed(projection, error))?;
        if !meta.is_dir() || std::fs::read_link(fd).as_deref().ok() != Some(projection) {
            return Err(refused(
                "grant-claude-projection-path",
                &[("path", &projection.display().to_string())],
            ));
        }
        Ok((
            Self {
                seat: seat.to_path_buf(),
                device: meta.dev(),
                inode: meta.ino(),
            },
            open,
        ))
    }

    fn publish(&self, dir: &std::fs::File) -> Result<()> {
        use std::io::Write as _;
        use std::os::fd::AsRawFd as _;
        let source = self.seat.join(CLAUDE_CREDENTIALS_FILE);
        let failed = |error| seat_read_failed(&source, error);
        if !source.metadata().map_err(failed)?.is_file() {
            return Err(refused(
                "grant-claude-credential-type",
                &[("path", &source.display().to_string())],
            ));
        }
        let invalid = |_| {
            refused(
                "grant-claude-credential-json",
                &[("path", &source.display().to_string())],
            )
        };
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&source).map_err(failed)?).map_err(invalid)?;
        let mut projection = serde_json::Map::new();
        if let Some(Value::Object(mut oauth)) = document
            .as_object_mut()
            .and_then(|document| document.shift_remove("claudeAiOauth"))
        {
            oauth.shift_remove("refreshToken");
            projection.insert("claudeAiOauth".into(), Value::Object(oauth));
        }
        let bytes = serde_json::to_vec(&projection).map_err(invalid)?;
        // The fleet record pins the directory. Keep the descriptor through
        // the atomic write so a pathname replacement cannot divert it.
        let backing = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
        let destination = backing.join(CLAUDE_CREDENTIALS_FILE);
        if destination
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
            && std::fs::read(&destination).is_ok_and(|present| present == bytes)
        {
            return Ok(());
        }
        let mut file = tempfile::NamedTempFile::new_in(&backing).map_err(failed)?;
        file.write_all(&bytes).map_err(failed)?;
        file.persist(destination)
            .map_err(|error| failed(error.error))?;
        Ok(())
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "a proved exit retires only the recorded launch's credential copy"
    )]
    fn refresh(&self, dir: &std::fs::File, gone: bool) -> Result<()> {
        use std::os::fd::AsRawFd as _;
        let credential = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
            .join(CLAUDE_CREDENTIALS_FILE);
        let result = if gone {
            std::fs::remove_file(&credential)
        } else {
            // Only launch can create a copy. An unread pane on a later pass
            // cannot restore the sign-in the watch already retired.
            credential.symlink_metadata().map(drop)
        };
        match result {
            Ok(()) if !gone => self.publish(dir),
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) if gone => Err(view_remove_failed(&self.seat, &error.to_string())),
            Err(error) => Err(seat_read_failed(&self.seat, error)),
        }
    }
}

fn claude_view_launch<'a>(fleet: &'a FleetState, lane: &Lane) -> Option<&'a Intent> {
    if lane.status != LaneStatus::Running || lane.mail_host().is_some() || lane.session_channel() {
        return None;
    }
    let launch = fleet
        .intents
        .iter()
        .rev()
        .find(|intent| intent.op == EffectOp::LaunchSession && intent.target == lane.item)?;
    (launch.outcome == Outcome::Confirmed
        && launch.reconciled.is_none()
        && lane.launch_attempt() == Some(&launch.id)
        && launch.seat_view.is_some()
        && launch
            .observation
            .as_ref()
            .is_some_and(|record| record.get(CLAUDE_CREDENTIAL_VIEWS).is_some()))
    .then_some(launch)
}

#[cfg(target_os = "linux")]
pub(crate) type ClaudeCredentialSources = BTreeMap<PathBuf, BTreeSet<(String, PathBuf)>>;

#[cfg(target_os = "linux")]
pub(crate) fn claude_credential_sources(fleet: &FleetState) -> ClaudeCredentialSources {
    let mut sources = ClaudeCredentialSources::new();
    for launch in fleet
        .lanes
        .iter()
        .filter_map(|lane| claude_view_launch(fleet, lane))
    {
        let root = launch.seat_view.as_deref().expect("confirmed view");
        for view in claude_launch_views(launch).into_iter().flatten() {
            let copy = seat_backing(root, &view.seat)
                .join("account")
                .join(CLAUDE_CREDENTIALS_FILE);
            sources
                .entry(view.seat.join(CLAUDE_CREDENTIALS_FILE))
                .or_default()
                .insert((launch.id.clone(), copy));
        }
    }
    sources
}

/// Hold off a replacement admission while updating the files: the next
/// launch can reuse the same backing directory, including its inode.
#[allow(
    clippy::disallowed_methods,
    reason = "the fleet lock binds each projected credential update to its confirmed launch"
)]
pub(crate) fn refresh_claude_views(
    path: &Path,
    locking: Locking,
    observed: &FleetState,
    gone: &BTreeSet<&str>,
) -> Result<Vec<String>> {
    let mut launches = observed
        .lanes
        .iter()
        .filter_map(|lane| claude_view_launch(observed, lane))
        .peekable();
    if launches.peek().is_none() {
        return Ok(Vec::new());
    }
    agent_runtime::record::locked(path, locking, || {
        let current = super::fleet(path)?;
        let mut notes = Vec::new();
        for launch in launches {
            let Some(standing) = current
                .lanes
                .iter()
                .find(|lane| lane.item == launch.target)
                .and_then(|lane| claude_view_launch(&current, lane))
                .filter(|standing| standing.id == launch.id)
            else {
                notes.push(format!(
                    "claude-credential-view-unread item={} cause=launch-changed",
                    launch.target
                ));
                continue;
            };
            let result = refresh_claude_launch(standing, gone.contains(launch.id.as_str()));
            for error in result {
                notes.push(format!(
                    "claude-credential-view-unread item={} cause={error}",
                    launch.target
                ));
            }
        }
        Ok(notes)
    })
}

fn claude_launch_views(launch: &Intent) -> serde_json::Result<Vec<ClaudeCredentialView>> {
    let views = launch
        .observation
        .as_ref()
        .and_then(|record| record.get(CLAUDE_CREDENTIAL_VIEWS))
        .expect("confirmed credential views");
    Vec::deserialize(views)
}

fn refresh_claude_launch(launch: &Intent, gone: bool) -> Vec<crate::error::Error> {
    let view = launch.seat_view.as_deref().expect("confirmed view");
    let views = match claude_launch_views(launch) {
        Ok(views) => views,
        Err(error) => return vec![error.into()],
    };
    views
        .into_iter()
        .filter_map(|recorded| {
            let backing = seat_backing(view, &recorded.seat).join("account");
            ClaudeCredentialView::open(&recorded.seat, &backing)
                .and_then(|(standing, dir)| {
                    if (standing.device, standing.inode) != (recorded.device, recorded.inode) {
                        return Err(refused(
                            "grant-claude-projection-replaced",
                            &[("path", &backing.display().to_string())],
                        ));
                    }
                    recorded.refresh(&dir, gone)
                })
                .err()
        })
        .collect()
}

struct PiView {
    backing: PathBuf,
    extension: Option<PathBuf>,
    sign_in: PiSignIn,
}

struct PiSeat<'a> {
    view_root: &'a Path,
    home: &'a Path,
    cwd: &'a Path,
    session_dir: &'a Path,
    program: &'a Path,
    model: Option<&'a str>,
}

impl PiView {
    fn plan(
        operation: &Operation,
        views: &mut SeatViews,
        pi: PiSeat<'_>,
        missing: &mut Vec<(PathBuf, &'static str)>,
    ) -> Result<Self> {
        let PiSeat {
            view_root,
            home,
            cwd,
            session_dir,
            program,
            model,
        } = pi;
        if cwd.starts_with(home) || resolved(home).as_deref() != Some(home) {
            return Err(pi_view_refusal(home, "unsafe-home"));
        }
        let root = operation.pi_sign_in_root()?;
        let view_parent = view_root.parent().expect("the view is in its mailbox");
        let grants = view_parent.join(GRANTS_FILE);
        let backing = agent_runtime::confine::pi_sign_in_backing(&root, &grants);
        let files = backing.join("files");
        let local_home = view_root.join("pi-home");
        views.directories.push(local_home.clone());
        views.bind(local_home.clone(), home.to_path_buf(), true);
        views.bind(files.join(PI_AUTH), home.join(PI_AUTH), false);
        for path in seat_entries(home)? {
            match path.file_name().and_then(|name| name.to_str()) {
                Some(PI_AUTH | "auth.json.lock" | "trust.json.lock" | "sessions" | "kendex") => {}
                Some(PI_SIGN_IN) => return Err(pi_view_refusal(&path, "reserved-path")),
                Some("trust.json") => {
                    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                        return Err(pi_view_refusal(&path, "linked-or-nonregular"));
                    }
                    views.copies.push((path, local_home.join("trust.json")));
                }
                name => {
                    let optional = name != Some(settings_file(Harness::Pi).0);
                    views.bind_account_entry(path, optional)?;
                }
            }
        }
        let mut start = DefaultHasher::new();
        operation.intent_id().hash(&mut start);
        let held = view_root.join(format!("pi-held-{:016x}", start.finish()));
        views.hold_absent_pi_entries(held, home, &local_home, missing);
        let kendex = home.join("kendex");
        let usual = home.join("sessions");
        if home.starts_with(session_dir)
            || cwd.starts_with(session_dir)
            || paths_overlap(&root, session_dir)
            || paths_overlap(view_root, session_dir)
            || (session_dir.starts_with(home) && !session_dir.starts_with(&usual))
        {
            return Err(pi_view_refusal(session_dir, "unsafe-session-dir"));
        }
        for path in [session_dir, kendex.as_path()] {
            check_pi_directory(path)?;
            views.shared_dirs.push(path.to_owned());
            views.bind(path.to_owned(), path.to_owned(), true);
        }
        for (name, empty) in [("hooks.json", Some(EMPTY_HOOKS)), ("hooks", None)] {
            let path = kendex.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(pi_view_refusal(&path, "linked-hook-path"));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => match empty {
                    Some(body) => missing.push((path.clone(), body)),
                    None => views.shared_dirs.push(path.clone()),
                },
                Err(e) => return Err(seat_read_failed(&path, e)),
            }
            views.bind(path.clone(), path, false);
        }
        let scratch = root.join(std::path::Path::new(&format!(
            "export-{}",
            operation.intent_id()
        )));
        if scratch.parent() != Some(root.as_path()) {
            return Err(pi_view_refusal(&root, "intent-id-invalid"));
        }
        let sign_in = operation.export_pi_sign_in(home, program, model, &scratch)?;
        let extension = sign_in.provider.as_ref().map(|_| {
            let destination = home.join(PI_SIGN_IN);
            views.bind(files, destination.clone(), false);
            destination.join(PI_WORKER_EXTENSION_FILE)
        });
        Ok(Self {
            backing,
            extension,
            sign_in,
        })
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the recorded Pi view writes its private host backing before any pane opens"
    )]
    fn write(&self) -> Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        let files = self.backing.join("files");
        let mkdir = |dir: &Path| {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|e| seat_read_failed(dir, e))
        };
        mkdir(&self.backing)?;
        let write = |name: &str, bytes: &[u8]| {
            let path = files.join(name);
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut file| file.write_all(bytes))
                .map_err(|e| seat_read_failed(&path, e))
        };
        let result = (|| {
            mkdir(&files)?;
            write(PI_AUTH, &self.sign_in.auth)?;
            if let Some(provider) = &self.sign_in.provider {
                write(PI_ACCESS, provider.access.as_bytes())?;
                write(PI_PROJECTION, &provider.model_config)?;
                write(PI_WORKER_EXTENSION_FILE, PI_WORKER_EXTENSION.as_bytes())?;
            }
            Ok(())
        })();
        if result.is_err() {
            std::fs::remove_dir_all(&self.backing)
                .map_err(|_| pi_view_refusal(&self.backing, "partial-write-cleanup"))?;
        }
        result
    }
}

fn paths_overlap(one: &Path, other: &Path) -> bool {
    one.starts_with(other) || other.starts_with(one)
}

enum PiClaudeTranscript {
    NoProject,
    Writable(PathBuf),
    Skipped { path: PathBuf, cause: &'static str },
}

impl PiClaudeTranscript {
    fn plan(rule: &LinkRecords, dir: &Path, cwd: &Path, kept: &mut Vec<PathBuf>) -> Result<Self> {
        // The bridge's cc-session-io normalizes the physical path to NFC.
        // On ASCII paths its slug agrees with Claude's.
        let transcript = dir.join(claude_slug(cwd));
        check_pi_directory(dir)?;
        match Operation::check_claude_project(&transcript, cwd) {
            Ok(()) => Ok(Self::Writable(seat_folder(rule, transcript, kept)?)),
            Err(error) => {
                if let agent_runtime::Error::Refused {
                    key: "claude-project-owner",
                    fields,
                } = &error
                    && fields
                        .iter()
                        .any(|(key, reason)| key == "reason" && reason == "checkout-unreadable")
                    && let Some((_, path)) = fields.iter().find(|(key, _)| key == "path")
                {
                    // Claude may write permissions before a turn records the cwd.
                    // Keep the store read-only while the native Pi session opens.
                    return Ok(Self::Skipped {
                        path: PathBuf::from(path),
                        cause: "checkout-unreadable",
                    });
                }
                Err(error.into())
            }
        }
    }
}

fn check_pi_directory(path: &Path) -> Result<()> {
    // Even a missing leaf must have no linked ancestor: the launch will
    // create it and later bind it writable at this exact name.
    for dir in path.ancestors() {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(pi_view_refusal(dir, "linked-or-nondirectory")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(seat_read_failed(dir, e)),
        }
    }
    Ok(())
}

fn pi_view_refusal(path: &Path, cause: &str) -> crate::error::Error {
    refused(
        "pi-seat-view-refused",
        &[("path", &path.display().to_string()), ("cause", cause)],
    )
}

/// The `account` directory is reserved only when the launch gives this
/// view a credential link. Do not follow the link or read either file.
pub(crate) fn claude_credential_forked(
    view_root: &Path,
    seat: &Path,
) -> agent_runtime::Result<bool> {
    let backing = seat_backing(view_root, seat);
    let kind = |operation, path: PathBuf| match std::fs::symlink_metadata(&path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(agent_runtime::Error::io(operation, path, e)),
    };
    if !kind("read Claude seat marker metadata", backing.join("account"))?
        .is_some_and(|kind| kind.is_dir())
    {
        return Ok(false);
    }
    Ok(kind(
        "read Claude seat credential metadata",
        backing.join("home").join(CLAUDE_CREDENTIALS_FILE),
    )?
    .is_some_and(|kind| kind.is_file()))
}

impl SeatViews {
    fn bind(&mut self, source: PathBuf, destination: PathBuf, writable: bool) {
        self.mounts.push(SeatMount {
            source,
            destination,
            writable,
        });
    }

    /// The view's read-only sources that also stand inside `writable`.
    fn read_only_sources(&self, writable: &[PathBuf]) -> Vec<PathBuf> {
        self.private_targets
            .iter()
            .chain(
                self.mounts
                    .iter()
                    .filter(|mount| !mount.writable)
                    .map(|mount| &mount.source),
            )
            .filter(|path| writable.iter().any(|grant| path.starts_with(grant)))
            .cloned()
            .collect()
    }

    fn bind_account_entry(&mut self, path: PathBuf, optional: bool) -> Result<()> {
        let name = path.file_name().and_then(std::ffi::OsStr::to_str);
        let free = optional && !name.is_some_and(confine::held_entry);
        let source = if free || (optional && launch_input(&path)?.is_none()) {
            optional_place(&self.rule, &path, &mut self.left_out)?
        } else {
            Some(place(&self.rule, &path)?)
        };
        match source {
            Some(source) => self.bind(source, path, false),
            None => self.skipped_links.push(path),
        }
        Ok(())
    }

    /// Hold each top-level code entry the Pi root lacks in its empty form,
    /// read-only in the view: the lane writes its own copy of the root, and a
    /// later start of the lane reads it. The form's source is a folder of this
    /// start alone, `held`, and its mount point stands in the lane's copy.
    fn hold_absent_pi_entries(
        &mut self,
        held: PathBuf,
        home: &Path,
        local_home: &Path,
        missing: &mut Vec<(PathBuf, &'static str)>,
    ) {
        let HomeWrites::Whole(code) = Harness::Pi.home_writes() else {
            unreachable!("Pi writes its whole home");
        };
        self.directories.push(held.clone());
        for name in std::iter::once(&settings_file(Harness::Pi).0).chain(code) {
            let entry = home.join(name);
            let Some(form) = pi_view_form(name)
                .filter(|_| !self.mounts.iter().any(|mount| mount.destination == entry))
            else {
                continue;
            };
            let (source, point) = (held.join(name), local_home.join(name));
            match form {
                AbsentForm::File(empty) => {
                    missing.extend([(source.clone(), empty), (point, "")]);
                }
                AbsentForm::Folder => self.directories.extend([source.clone(), point]),
            }
            self.bind(source, entry, false);
        }
    }

    fn bind_claude_credentials(&mut self, backing: &Path, home: &Path, seat: &Path) {
        // The host renews by replacement. The directory bind exposes the
        // updated projection without exposing the rest of the seat.
        let account = backing.join("account");
        self.directories.push(account.clone());
        self.credential_views
            .push((seat.to_path_buf(), account.clone()));
        self.links.push((
            home.join(CLAUDE_CREDENTIALS_FILE),
            account.join(CLAUDE_CREDENTIALS_FILE),
        ));
    }

    /// Cover an unpicked seat wherever a parent directory bind exposes it.
    fn hide_unpicked(
        &mut self,
        view_root: &Path,
        seat: &Path,
        mut direct: impl Iterator<Item = PathBuf>,
    ) {
        let hidden = view_root.join("unpicked-seat");
        let mut targets = self
            .mounts
            .iter()
            .filter_map(|mount| {
                let physical = crate::archive::resolve(&mount.source);
                let relative = seat.strip_prefix(&physical).ok()?;
                Some(mount.destination.join(relative))
            })
            .collect::<Vec<_>>();
        if direct.any(|path| seat.starts_with(crate::archive::resolve(&path))) {
            targets.push(seat.to_path_buf());
        }
        if !targets.is_empty() && !self.directories.contains(&hidden) {
            self.directories.push(hidden.clone());
        }
        targets.sort();
        targets.dedup();
        for destination in targets {
            self.bind(hidden.clone(), destination, false);
        }
    }

    fn add(
        &mut self,
        view_root: &Path,
        seat: &Path,
        kind: Harness,
        project: &ClaudeProject,
        own: SeatOwn,
    ) -> Result<Range<usize>> {
        let backing = seat_backing(view_root, seat);
        let home = backing.join("home");
        self.directories.extend([backing.clone(), home.clone()]);
        self.bind(home.clone(), seat.to_path_buf(), true);
        let local = match kind.home_writes() {
            HomeWrites::Folders(folders) if kind == Harness::Claude => folders,
            HomeWrites::Folders(_) | HomeWrites::Whole(_) => &[],
        };
        let own_copilot = matches!(own, SeatOwn::CopilotSession { .. });
        for path in seat_entries(seat)? {
            let name = path.file_name().and_then(|name| name.to_str());
            if matches!(own, SeatOwn::ClaudeState(_)) && name == Some(CLAUDE_STATE_FILE) {
                continue;
            }
            if kind == Harness::Claude && name == Some(CLAUDE_CREDENTIALS_FILE) {
                self.bind_claude_credentials(&backing, &home, seat);
                continue;
            }
            let copied_settings = own_copilot && name == Some(COPILOT_SETTINGS);
            if copied_settings || name.is_some_and(|name| local.contains(&name)) {
                if let Some(target) = resolved(&path).filter(|target| !target.starts_with(seat)) {
                    self.private_targets.push(target);
                }
                continue;
            }
            if kind == Harness::Copilot
                && name.is_some_and(|name| COPILOT_OWN_ENTRIES.contains(&name))
            {
                continue;
            }
            if kind == Harness::Claude
                && !name.is_some_and(|name| {
                    matches!(
                        name,
                        "settings.json"
                            | "settings.local.json"
                            | "CLAUDE.md"
                            | "CLAUDE.local.md"
                            | "hooks"
                            | "commands"
                            | "agents"
                            | "skills"
                            | "plugins"
                            | "rules"
                            | "keybindings.json"
                            | "mcp.json"
                            | ".mcp.json"
                            | "managed-settings.json"
                    )
                })
            {
                continue;
            }
            let required = name == Some(settings_file(kind).0)
                || match kind {
                    Harness::Claude => matches!(
                        name,
                        Some(
                            "settings.local.json"
                                | "managed-settings.json"
                                | "hooks"
                                | "mcp.json"
                                | ".mcp.json"
                        )
                    ),
                    Harness::Copilot => matches!(
                        name,
                        Some("config.json" | COPILOT_SESSION_STATE | COPILOT_STATUS_DIR)
                    ),
                    Harness::Codex | Harness::Pi => false,
                };
            self.bind_account_entry(path, !required)?;
        }
        match own {
            SeatOwn::CopilotSession { id, setup_only } => {
                self.copilot_own(seat, &home, id, setup_only)
            }
            SeatOwn::ClaudeState(path) => {
                if path.try_exists().map_err(|e| seat_read_failed(path, e))? {
                    self.bind(
                        place(&self.rule, path)?,
                        seat.join(CLAUDE_STATE_FILE),
                        false,
                    );
                }
                self.claude_projects(seat, &backing, project)?;
                Ok(0..0)
            }
        }
    }

    /// A Copilot lane's own seat: the settings copied into the view's home
    /// and its own `logs/` there, the store read-only but for the session's
    /// folder and operation lock. The status-line command can replace its
    /// record atomically in the session without reaching the seat's status records.
    fn copilot_own(
        &mut self,
        seat: &Path,
        home: &Path,
        id: &str,
        setup_only: bool,
    ) -> Result<Range<usize>> {
        self.copies
            .push((seat.join(COPILOT_SETTINGS), home.join(COPILOT_SETTINGS)));
        self.directories.push(home.join(COPILOT_LOGS));
        let store_at = seat.join(COPILOT_SESSION_STATE);
        let store = seat_folder(&self.rule, store_at.clone(), &mut self.shared_dirs)?;
        let session = store.join(id);
        let status = session.join(COPILOT_STATUS_DIR);
        let stores = home
            .parent()
            .expect("seat backing")
            .join(COPILOT_SESSION_STATE);
        let view_store = stores.join(id);
        self.directories
            .extend([stores, view_store.clone(), view_store.join(id)]);
        self.bind(view_store.clone(), store_at.clone(), false);
        let first_write = self.mounts.len();
        // Neither folder may be a link to state outside this session.
        self.directories.extend([session.clone(), status.clone()]);
        self.bind(session, store_at.join(id), true);
        self.bind(status, seat.join(COPILOT_STATUS_DIR), true);
        if !setup_only {
            // Copilot coordinates with native clients on the canonical inode,
            // including across clean exits. Do not expose the other lock entries.
            self.directories
                .push(view_store.join(COPILOT_OPERATION_LOCKS));
            let canonical = copilot_operation_lock(&store, id);
            self.bind(
                canonical.clone(),
                copilot_operation_lock(&store_at, id),
                true,
            );
            self.copilot_locks.push(CopilotOperationLock {
                canonical,
                mountpoint: copilot_operation_lock(&view_store, id),
            });
        }
        Ok(first_write..self.mounts.len())
    }

    fn claude_projects(
        &mut self,
        seat: &Path,
        backing: &Path,
        &ClaudeProject {
            cwd,
            repository,
            key,
        }: &ClaudeProject,
    ) -> Result<()> {
        // The writer and observer use the owned key. The Git-root memory
        // path remains private for review processes using Claude defaults.
        let projects = seat.join(CLAUDE_PROJECTS);
        let source = seat_folder(&self.rule, projects.clone(), &mut self.shared_dirs)?;
        let view_projects = backing.join(CLAUDE_PROJECTS);
        self.directories
            .extend([view_projects.clone(), view_projects.join(key)]);
        self.bind(view_projects.clone(), projects.clone(), false);
        let destination = projects.join(key);
        let project_path = source.join(key);
        Operation::check_claude_project(&project_path, cwd)?;
        let project = seat_folder(&self.rule, project_path, &mut self.shared_dirs)?;
        self.bind(project.clone(), destination.clone(), true);
        let local = backing.join("memory");
        self.directories.push(local.clone());

        // Claude rejects a fresh --session-id when its transcript already
        // exists. The shared directory lets it create the transcript itself.
        self.claude_memory(seat, cwd, &project, destination, &local, true)?;
        let memory_slug = claude_slug(repository);
        if memory_slug != key {
            let memory = seat_folder(&self.rule, source.join(&memory_slug), &mut self.shared_dirs)?;
            self.directories.extend([
                view_projects.join(&memory_slug),
                view_projects.join(&memory_slug).join("memory"),
            ]);
            self.claude_memory(
                seat,
                cwd,
                &memory,
                projects.join(memory_slug),
                &local,
                false,
            )?;
        }
        Ok(())
    }

    fn claude_memory(
        &mut self,
        seat: &Path,
        cwd: &Path,
        project: &Path,
        destination: PathBuf,
        local: &Path,
        shared_project: bool,
    ) -> Result<()> {
        let memory = project.join("memory");
        match std::fs::symlink_metadata(&memory) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = std::fs::read_link(&memory).map_err(|e| seat_read_failed(&memory, e))?;
                // A shared transcript directory exposes the original link.
                if shared_project {
                    return Err(refused(
                        "grant-memory-link",
                        &[
                            ("project", &project.display().to_string()),
                            ("path", &memory.display().to_string()),
                            ("target", &link.display().to_string()),
                        ],
                    ));
                }
                if link.is_absolute() {
                    let target = place(&self.rule, &memory)?;
                    if seat.starts_with(&target) || cwd.starts_with(&target) {
                        return Err(refused(
                            "grant-memory-link",
                            &[("path", &target.display().to_string())],
                        ));
                    }
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.shared_dirs.push(memory),
            Err(e) => return Err(seat_read_failed(&memory, e)),
        }
        self.bind(local.to_path_buf(), destination.join("memory"), true);
        Ok(())
    }
}

fn seat_entries(path: &Path) -> Result<Vec<PathBuf>> {
    std::fs::read_dir(path)
        .map_err(|e| seat_read_failed(path, e))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|e| seat_read_failed(path, e))
        })
        .collect()
}

fn seat_read_failed(path: &Path, e: std::io::Error) -> crate::error::Error {
    refused(
        "grant-seats-unread",
        &[
            ("path", &path.display().to_string()),
            ("cause", &e.to_string()),
        ],
    )
}

/// A Copilot lane may bind its own session and operation lock, and remap
/// its scoped status directory. Other grants must leave the store and the
/// legacy status directory read-only.
fn check_copilot_store(
    seat: &Path,
    writable: &[PathBuf],
    views: &SeatViews,
    own_mounts: Range<usize>,
    view_root: &Path,
) -> Result<()> {
    let store = seat.join(COPILOT_SESSION_STATE);
    let store_source = place(&views.rule, &store)?;
    let status = seat.join(COPILOT_STATUS_DIR);
    let mounts = views.mounts[..own_mounts.start]
        .iter()
        .chain(&views.mounts[own_mounts.end..])
        .filter(|mount| mount.writable);
    let destinations = mounts
        .clone()
        .filter(|mount| mount.destination != *seat || !mount.source.starts_with(view_root))
        .map(|mount| &mount.destination);
    // The view's private home changes what the lane sees at the seat.
    // Every other writable mount must be disjoint from the host store
    // and its entry so the lane can neither write it nor move it aside.
    let status_source = place(&views.rule, &status)?;
    for (protected, source) in [(&store, store_source), (&status, status_source)] {
        let target = crate::archive::resolve(&source);
        for grant in writable
            .iter()
            .chain(mounts.clone().map(|mount| &mount.source))
            .chain(destinations.clone())
        {
            let physical = crate::archive::resolve(grant);
            if [grant, &physical].into_iter().any(|path| {
                [protected, &target]
                    .into_iter()
                    .any(|protected| path.starts_with(protected) || protected.starts_with(path))
            }) {
                return Err(refused(
                    "grant-copilot-store-overlap",
                    &[
                        ("path", &protected.display().to_string()),
                        ("target", &target.display().to_string()),
                        ("grant", &grant.display().to_string()),
                    ],
                ));
            }
        }
    }
    Ok(())
}

/// What one lane launch asks of its grants.
pub(super) struct LaneLaunch<'a> {
    pub harness: Harness,
    pub account: Option<&'a Path>,
    pub homes: &'a LaunchHome,
    pub lane: &'a Lane,
    /// The id the lane's session records under: the floor's for a fresh
    /// launch, the route's for a resume. A confined Copilot lane shares
    /// only that session and its operation lock with the host.
    pub session_id: Option<&'a str>,
    pub confinement: Answer,
    pub pi_session_dir: Option<&'a Path>,
    pub program: Option<&'a Path>,
    pub worktree_cli: Option<&'a Path>,
    pub model: Option<&'a str>,
    pub setup_only: bool,
}

/// Confined launches give the lane its checkout, item records, caches and
/// seat views. Each view projects standing entries read-only. A Claude view
/// shares the lane's project transcripts with the host, and a Copilot
/// lane's view of its own seat its session's folder and status records.
/// A Pi-on-Claude worker shares only its billed seat's checked bridge project.
///
/// The checkout's tmp must stay inside it so its own caches and views
/// cannot write another lane's files. Read-only lanes write only their tmp.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch's reads of the paths it grants and of the lane's repository token, before the window; it writes nothing, and removes only the token copy an earlier launch left"
)]
pub(super) fn of(
    operation: &Operation,
    settings: &Settings,
    checkout: &crate::marker::Checkout,
    &LaneLaunch {
        harness,
        account,
        homes,
        lane,
        session_id,
        confinement,
        pi_session_dir,
        program,
        worktree_cli,
        model,
        setup_only,
    }: &LaneLaunch,
) -> Result<Granted> {
    let item = crate::marker::item_name(&lane.item)?;
    // The display, KVM and read-only checkout are the record's: a relaunch
    // or a recovery keeps the lane's grants.
    let desktop = lane
        .extra
        .get("desktop")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kvm = lane
        .extra
        .get("kvm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mail_root = &checkout.root;
    let root = checkout.root.clone();
    // A Copilot lane confines only with its own seat, whose login the line
    // reads, and the id of the session and lock its view shares.
    let own_copilot = match (
        harness,
        homes.sessions.as_deref().and_then(resolved),
        session_id,
    ) {
        (Harness::Copilot, Some(seat), Some(id)) => Some((seat, copilot_session_id(id)?)),
        _ => None,
    };
    let own_pi = pi_session_dir.zip(homes.sessions.as_deref());
    let answer = match confinement {
        Answer::Confined if harness == Harness::Copilot && own_copilot.is_none() => {
            let seat = homes.sessions.as_deref().unwrap_or(&root);
            let fields = [("path", &*seat.display().to_string())];
            return Err(project_input(refused("grant-seats-unread", &fields)));
        }
        answer @ (Answer::Confined | Answer::Unconfined { .. }) => answer,
    };
    let tmp = checkout.root.join("tmp");
    let own_tmp = root.join("tmp");
    if answer == Answer::Confined
        && let Some(target) = resolved(&tmp).filter(|t| {
            if lane.read_only {
                *t != own_tmp
            } else {
                !t.starts_with(&root)
            }
        })
    {
        return Err(refused(
            "grant-tmp-linked",
            &[
                ("path", &tmp.display().to_string()),
                ("target", &target.display().to_string()),
            ],
        ));
    }
    // The removal follows links above the token, so it waits for the tmp
    // check above and the mailbox's own check to hold it to the lane's
    // mailbox; it comes before the repository and token lookups, so no
    // later refusal leaves a copy of the operator's login standing there.
    crate::marker::mailbox_contained(&root, item)?;
    let private = folder(&root, item);
    remove_token(&private.join(GH_TOKEN_FILE))?;
    let mut writable = vec![if lane.read_only {
        own_tmp
    } else {
        root.clone()
    }];
    let mut read_only = Vec::new();
    let mut readable = Vec::new();
    let mut kept = Vec::new();
    let mut missing = Vec::new();
    let mut rule = match answer {
        Answer::Confined => link_records(settings)?,
        Answer::Unconfined { .. } => LinkRecords::default(),
    };
    if launch_input(&checkout.common)?.is_some() {
        let common = place(&rule, &checkout.common)?;
        if !lane.read_only && !common.starts_with(&root) {
            writable.push(common.clone());
        }
        let made = (!lane.read_only).then_some(&mut kept);
        hold_git(&common, made, &mut read_only, &mut missing)?;
        // The launcher alone writes these: a marker names the root another
        // lane's hook resolves.
        for name in ["lane-mail", "lane-launch"] {
            read_only.push(common.join(name));
            kept.push(common.join(name));
        }
    }
    let state = rule.follow(&settings.state_dir)?.place;
    let item_dir = crate::state::item_dir(&state, item);
    writable.push(item_dir.clone());
    let usage = settings.account_state.get()?.join("usage");
    writable.push(usage.clone());
    // The lane's own seats: the home it runs under (a private Codex home
    // links the account's credentials), the root its sessions are read
    // under, and the account it spends. A Pi lane's account is the Claude
    // seat it bills, or its own root, which the home names first.
    let billed = match harness {
        Harness::Pi => Harness::Claude,
        Harness::Claude | Harness::Codex | Harness::Copilot => harness,
    };
    let mut seats: Vec<(PathBuf, Harness)> = Vec::new();
    for (home, kind) in [
        (homes.named.as_deref(), harness),
        (homes.sessions.as_deref(), harness),
        (account, billed),
        (homes.account.as_deref(), billed),
    ] {
        if let Some(home) = home
            .map(|home| trust::place_of(home, &rule))
            .transpose()?
            .flatten()
        {
            seats.push((home, kind));
        }
    }
    let accounts = settings.accounts.get()?;
    let mut notes = Vec::new();
    let configured = agent_runtime::accounts::listing::configured(
        &accounts.account_dirs,
        settings.home.as_deref(),
        &mut notes,
    )
    .map_err(|cause| refused("grant-seats-unread", &[("cause", &cause)]))?;
    let account_names = configured
        .iter()
        .map(|(_, dir)| PathBuf::from(dir))
        .collect::<Vec<_>>();
    let configured: Vec<_> = configured
        .into_iter()
        .filter_map(|(kind, dir)| Some((resolved(Path::new(&dir))?, kind)))
        .collect();
    let home = settings
        .home
        .as_deref()
        .map(PathBuf::from)
        .filter(|h| h.is_absolute());
    let app_cache = kendex_cache(home.as_deref());
    let controller_sign_ins = controller_sign_ins(app_cache.as_deref());
    let (mut lane_readable, mut tool_accounts) = (Vec::new(), Vec::new());
    // `rule` judges the folders a start writes, so it gets this list after them.
    let mut reading = rule.clone();
    if answer == Answer::Confined {
        tool_accounts.extend(
            configured
                .iter()
                .chain(&seats)
                .map(|(seat, _)| seat.clone()),
        );
        tool_accounts.extend(controller_sign_ins.iter().cloned());
        tool_accounts.extend(home.iter().flat_map(|home| {
            [".claude", ".codex", ".copilot", ".pi"]
                .map(|name| crate::archive::resolve(&home.join(name)))
        }));
        lane_readable = readable_paths(
            settings.lane_readable.as_deref(),
            home.as_deref(),
            &tool_accounts,
        )?;
        reading = reading_links(&rule, &lane_readable, app_cache.as_deref())?;
    }
    let mut codex_links = CodexSeatLinks::default();
    let trusted_account = match homes.trust.as_ref() {
        Some(home) if home.route == trust::Route::LaunchHome => Some(trust::account_of(&home.home)),
        _ => homes.account.as_deref().or(account),
    };
    let codex_account = trusted_account.and_then(resolved);
    if answer == Answer::Confined
        && harness == Harness::Codex
        && let Some(home) = homes.named.as_deref()
        && let Some(seat) = trust::place_of(home, &rule)?
    {
        let mut known = configured.clone();
        known.extend(seats.iter().cloned());
        if let Some(account) = &codex_account {
            known.push((account.clone(), Harness::Codex));
        }
        codex_links = CodexSeatLinks::read(&reading, &seat, &known, codex_account.as_deref())?;
    }
    let view_root = private.join(SEAT_VIEWS);
    let mut seat_paths = Vec::new();
    let seat_views = answer == Answer::Confined;
    let mut pi_claude_transcript = (seat_views
        && harness == Harness::Pi
        && harness.billed(model.unwrap_or_default()) == Some(Harness::Claude))
    .then(|| {
        if root.as_os_str().as_encoded_bytes().is_ascii() {
            PiClaudeTranscript::NoProject
        } else {
            PiClaudeTranscript::Skipped {
                path: root.clone(),
                cause: "non-ascii-checkout",
            }
        }
    });
    let mut pi_claude_projects = Vec::new();
    if seat_views {
        seats.sort_by_key(|(seat, _)| seat.components().count());
    }
    let uses_view = |kind| {
        seat_views
            && (kind == Harness::Copilot || (kind == Harness::Claude && harness != Harness::Pi))
    };
    seats.retain(|(seat, _)| {
        if seat_paths.contains(seat) {
            return false;
        }
        seat_paths.push(seat.clone());
        true
    });
    for (seat, kind) in &seats {
        let kind = *kind;
        if uses_view(kind) || (kind == Harness::Pi && own_pi.is_some()) {
            continue;
        }
        match kind.home_writes() {
            // The settings stay read-only where they stand: a link's target
            // can lie inside a writable grant.
            HomeWrites::Folders(folders) => {
                let file = seat.join(settings_file(kind).0);
                if std::fs::symlink_metadata(&file).is_ok() {
                    read_only.push(file);
                }
                for folder in folders {
                    let dir = seat_folder(&rule, seat.join(folder), &mut kept)?;
                    if seat_views
                        && harness == Harness::Pi
                        && kind == Harness::Claude
                        && *folder == CLAUDE_PROJECTS
                    {
                        if matches!(pi_claude_transcript, Some(PiClaudeTranscript::NoProject)) {
                            pi_claude_transcript =
                                Some(PiClaudeTranscript::plan(&rule, &dir, &root, &mut kept)?);
                        }
                        pi_claude_projects.push(dir);
                    } else {
                        writable.push(dir);
                    }
                }
            }
            HomeWrites::Whole(code) => {
                whole_home(
                    seat,
                    kind,
                    code,
                    (&mut writable, &mut read_only),
                    (&mut missing, &mut kept),
                )?;
            }
        }
    }
    let protected_seats = seat_paths
        .iter()
        .chain(configured.iter().map(|(seat, _)| seat))
        .cloned()
        .collect::<Vec<_>>();
    let lane_writable = lane_writable(
        &rule,
        settings.lane_writable.as_deref(),
        home.as_deref(),
        &protected_seats,
    )?;
    let mut cache_parent = None;
    let mut cache_reads = Vec::new();
    writable.extend(
        lane_writable
            .iter()
            .filter(|path| Some(*path) != app_cache.as_ref())
            .cloned(),
    );
    codex_links.grant_shared_folders(&mut writable);
    // kendex's folder under the cache folder holds what kendex installs
    // from (`crates/core/src/env.rs` `source_cache_dir`,
    // `registry_cache_dir`, the app update) and, where
    // `AGENT_RUNTIME_CACHE` names none, the shared runtime cache, whose
    // binaries the overseer, the hooks and every other lane run. Each is
    // read-only wherever it meets a writable grant, one holding it (an
    // `ORCH_LANE_WRITABLE` cache folder) or one inside it (its `sources`
    // or the shared cache's `bin`), since the carve-outs follow the
    // writable binds, and made where absent so a lane cannot plant it.
    let shared_cache = shared_runtime_cache(home.as_deref());
    if let Some(protected) = &shared_cache
        && writable
            .iter()
            .chain(&seat_paths)
            .any(|grant| protected.starts_with(grant) || grant.starts_with(protected))
    {
        read_only.push(protected.clone());
        kept.push(protected.clone());
    }
    let runtime_dir = env_dir(RUNTIME_DIR_VAR);
    if let Some(link) = codex_links
        .blocked(&writable, &read_only, &seat_paths, runtime_dir.as_deref())
        .next()
    {
        return Err(link.refusal(codex_account.as_deref()));
    }
    codex_links.settle()?;
    let network = settings.lane_network.get()?;
    if let (Some(network), Answer::Unconfined { cause }) = (network, answer) {
        let cause = serde_json::to_value(cause)?;
        return Err(network.unconfined(harness.name(), cause.as_str().unwrap_or_default()));
    }
    let mut tool_reads_skipped = Vec::new();
    let mut npm_package = None;
    if answer == Answer::Confined {
        if let Some(cache) = &shared_cache
            && controller_sign_ins
                .iter()
                .any(|store| paths_overlap(cache, store))
        {
            return Err(refused(
                "grant-controller-sign-in-overlap",
                &[("path", &cache.display().to_string())],
            ));
        }
        cache_parent = app_cache
            .as_ref()
            .filter(|cache| writable.iter().any(|grant| cache.starts_with(grant)));
        if let Some(path) = writable.iter().find(|path| {
            controller_sign_ins.iter().any(|store| {
                paths_overlap(path, store)
                    && cache_parent
                        .is_none_or(|cache| !store.starts_with(cache) || !cache.starts_with(path))
            })
        }) {
            return Err(refused(
                "grant-controller-sign-in-overlap",
                &[("path", &path.display().to_string())],
            ));
        }
        if let Some(cache) = &app_cache {
            writable.retain(|path| {
                if path.starts_with(cache) {
                    if path != cache {
                        cache_reads.push(path.clone());
                    }
                    false
                } else {
                    true
                }
            });
            if cache_parent.is_none() {
                read_only.extend(cache_reads.iter().cloned());
            }
        }
        if cache_parent.is_some()
            && let Some(spelling) = cache_folder(home.as_deref())
            && let Some(physical) = resolved(&spelling)
            && spelling != physical
            && writable.iter().any(|grant| physical.starts_with(grant))
        {
            // Keep the link to a cache parent already granted writable.
            // The app-cache projection below covers its controller state.
            readable.push(spelling);
        }
        rule = reading;
        check_held(&rule, &seats, [checkout.common.clone()])?;
        tool_accounts.extend(account_names);
        tool_accounts.extend(
            home.iter().flat_map(|home| {
                [".claude", ".codex", ".copilot", ".pi"].map(|name| home.join(name))
            }),
        );
        if lane.read_only {
            readable.extend([root.clone(), checkout.common.clone()]);
        }
        let config =
            env_dir(CONFIG_HOME_VAR).or_else(|| home.as_ref().map(|home| home.join(".config")));
        home_reads(home.as_deref(), shared_cache.as_deref(), &mut readable)?;
        super::launch::checkout_reads(
            settings,
            checkout,
            (config.as_deref(), setup_only),
            &lane_readable,
            app_cache
                .as_ref()
                .and_then(|cache| {
                    resolved(&cache.join("sources")).filter(|path| path.starts_with(cache))
                })
                .as_deref(),
            &mut readable,
            &mut read_only,
        )?;
    }
    let mut views = SeatViews {
        rule: rule.clone(),
        ..SeatViews::default()
    };
    if let Some(cache) = cache_parent {
        let sources = cache.join("sources");
        if launch_input(&sources)?.is_some_and(|meta| meta.is_dir())
            && resolved(&sources).as_ref() == Some(&sources)
        {
            cache_reads.push(sources);
        }
        cache_reads.extend(
            shared_cache
                .iter()
                .filter(|path| path.starts_with(cache))
                .cloned(),
        );
        cache_reads.extend(
            lane_readable
                .iter()
                .map(|path| crate::archive::resolve(path))
                .filter(|path| path.starts_with(cache) && path != cache),
        );
        let backing = view_root.join("application-cache");
        views.directories.push(backing.clone());
        views.bind(backing.clone(), cache.clone(), false);
        cache_reads.sort_unstable();
        cache_reads.dedup();
        for path in cache_reads {
            let relative = path.strip_prefix(cache).expect("projected cache child");
            let is_file = launch_input(&path)?.is_some_and(|meta| meta.is_file());
            let point = backing.join(relative);
            let directories = point
                .ancestors()
                .take(relative.components().count())
                .skip(usize::from(is_file));
            views.directories.extend(
                directories
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(Path::to_path_buf),
            );
            if is_file {
                missing.push((point, ""));
            }
            views.bind(path.clone(), path, false);
        }
    }
    let mut claude_key = None;
    let mut implicit_claude_home = None;
    let mut own_copilot_mounts = 0..0;
    if answer == Answer::Confined && seat_views {
        let native_slug = claude_owned_key(mail_root);
        let project = ClaudeProject {
            cwd: mail_root,
            repository: main_checkout(checkout),
            key: &native_slug,
        };
        for (seat, kind) in &seats {
            if uses_view(*kind) {
                if root.starts_with(seat) {
                    return Err(refused(
                        "grant-seat-contains-checkout",
                        &[("path", &seat.display().to_string())],
                    ));
                }
                // The implicit default config dir keeps its state file beside
                // it, in the home directory.
                let claude_state = homes
                    .sessions
                    .as_deref()
                    .and_then(Path::parent)
                    .filter(|_| homes.cleared)
                    .unwrap_or(seat)
                    .join(CLAUDE_STATE_FILE);
                let own = match &own_copilot {
                    Some((_, id)) => SeatOwn::CopilotSession { id, setup_only },
                    None => SeatOwn::ClaudeState(&claude_state),
                };
                let own_mounts = views.add(&view_root, seat, *kind, &project, own)?;
                if own_copilot
                    .as_ref()
                    .is_some_and(|(selected, _)| selected == seat)
                {
                    own_copilot_mounts = own_mounts;
                }
                if *kind == Harness::Claude {
                    claude_key = Some(native_slug.clone());
                    if homes.cleared {
                        implicit_claude_home.clone_from(&homes.sessions);
                    }
                }
            }
        }
    }
    let mut selected_program = None;
    if answer == Answer::Confined {
        let home = home.as_deref().ok_or_else(|| refused("grant-home", &[]))?;
        let path = std::env::var("PATH").map_err(|_| refused("harness-path-unread", &[]))?;
        let source = match program {
            Some(path)
                if settings
                    .engine
                    .harness_binaries
                    .get()?
                    .contains_key(&harness) =>
            {
                ProgramSource::Configured(path)
            }
            Some(path) => ProgramSource::Selected(path),
            None => ProgramSource::Path,
        };
        tool_accounts.extend(views.private_targets.iter().cloned());
        let mut tool_inputs = lane_readable.clone();
        (tool_reads_skipped, npm_package) = tool_reads(
            home,
            runtime_dir.as_deref(),
            &tool_accounts,
            (!matches!(source, ProgramSource::Configured(_))).then_some(harness),
            &path,
            &mut tool_inputs,
        );
        launch_tools(settings, worktree_cli, &mut tool_inputs)?;
        if !setup_only || own_pi.is_some() {
            let transcript = match &pi_claude_transcript {
                Some(PiClaudeTranscript::Writable(path)) => Some(path.as_path()),
                Some(PiClaudeTranscript::NoProject | PiClaudeTranscript::Skipped { .. }) | None => {
                    None
                }
            };
            let protected = writable
                .iter()
                .chain(&tool_accounts)
                .chain([&root, &checkout.common, &settings.roots.project])
                .map(PathBuf::as_path)
                .chain(
                    views
                        .mounts
                        .iter()
                        .filter(|mount| mount.writable)
                        .map(|mount| mount.source.as_path()),
                )
                .chain(pi_session_dir)
                .chain(transcript)
                .map(crate::archive::resolve)
                .collect::<Vec<_>>();
            check_wrapper(network.is_some(), &protected)?;
            selected_program = Some(
                ProgramSearch {
                    home,
                    path: &path,
                    runtime: runtime_dir.as_deref(),
                    accounts: &tool_accounts,
                    protected: &protected,
                }
                .select(harness, source, &mut (vec![], None), &mut tool_inputs)?,
            );
        }
        readable.extend(tool_inputs);
    }
    let pi_view = match (answer, own_pi) {
        (Answer::Confined, Some((session_dir, home))) => {
            let program = &selected_program
                .as_ref()
                .expect("a confined Pi seat uses the version-checked program")
                .program;
            if paths_overlap(&checkout.common, session_dir)
                || paths_overlap(&checkout.git_dir, session_dir)
                || (lane.read_only
                    && session_dir.starts_with(&root)
                    && !session_dir.starts_with(root.join("tmp")))
            {
                return Err(pi_view_refusal(session_dir, "unsafe-session-dir"));
            }
            if desktop
                && runtime_dir
                    .as_deref()
                    .is_some_and(|dir| paths_overlap(dir, home))
            {
                return Err(pi_view_refusal(home, "overlapping-desktop-runtime"));
            }
            Some(PiView::plan(
                operation,
                &mut views,
                PiSeat {
                    view_root: &view_root,
                    home,
                    cwd: &root,
                    session_dir,
                    program,
                    model,
                },
                &mut missing,
            )?)
        }
        _ => None,
    };
    if let Some(records) = &rule.dir {
        hold_records(
            records,
            &views.mounts,
            &mut writable,
            &mut read_only,
            &mut kept,
        )?;
    }
    // A seat's link may point into a writable checkout. Protect the same
    // contents at their original path as well as at the view's entry name.
    read_only.extend(views.read_only_sources(&writable));
    if lane.read_only
        && let Answer::Unconfined { cause } = answer
    {
        return Err(refused(
            "read-only-unconfined",
            &[
                ("item", item),
                ("harness", harness.name()),
                (
                    "cause",
                    serde_json::to_value(cause)?.as_str().unwrap_or_default(),
                ),
            ],
        ));
    }
    let own_cache = (answer == Answer::Confined).then(|| root.join("tmp").join(OWN_RUNTIME_CACHE));
    let own_caches = match answer {
        Answer::Confined => OWN_CACHES
            .iter()
            .map(|(var, name)| (*var, root.join("tmp").join(name)))
            .collect(),
        Answer::Unconfined { .. } => Vec::new(),
    };
    let databases = if answer == Answer::Confined {
        if let Some((link, error)) = codex_links.sqlite_refusals(&writable).next() {
            return Err(refused(
                error.key(),
                &[
                    ("path", &link.path.display().to_string()),
                    ("target", &link.target.display().to_string()),
                    ("cause", &error.to_string()),
                ],
            ));
        }
        codex_links.mount_read_only(&mut views.mounts);
        codex_links.mount_shared_files(&writable, &mut views.mounts)
    } else {
        Vec::new()
    };
    let transcript = match &pi_claude_transcript {
        Some(PiClaudeTranscript::Writable(path)) => Some(path),
        Some(PiClaudeTranscript::NoProject | PiClaudeTranscript::Skipped { .. }) | None => None,
    };
    let mut project_views = Vec::new();
    for dir in &pi_claude_projects {
        // Ordinary read-only binds cover ordinary writable ancestors. A
        // later seat mount would replace that protection or alias the store.
        let overlap = views
            .mounts
            .iter()
            .filter(|mount| mount.writable)
            .find_map(|mount| {
                [&mount.source, &mount.destination]
                    .into_iter()
                    .find(|path| paths_overlap(path, dir))
            });
        if let Some(path) = overlap {
            return Err(refused(
                "grant-pi-claude-projects-overlap",
                &[
                    ("projects", &dir.display().to_string()),
                    ("path", &path.display().to_string()),
                ],
            ));
        }
        let backing = seat_backing(&view_root, dir);
        let projects = backing.join(CLAUDE_PROJECTS);
        views.directories.extend([backing, projects.clone()]);
        if let Some(transcript) = transcript {
            let member = transcript
                .file_name()
                .expect("the transcript has a project name");
            views.directories.push(projects.join(member));
        }
        project_views.push(SeatMount {
            source: projects,
            destination: dir.clone(),
            writable: false,
        });
    }
    if answer == Answer::Confined
        && let Some((seat, _)) = &own_copilot
    {
        check_copilot_store(seat, &writable, &views, own_copilot_mounts, &view_root)?;
    }
    let gh_token = match answer {
        Answer::Confined => {
            let repo = lane_repository(item, lane, settings, &checkout.root)?;
            let directory = fleet_token_directory(&repo, runtime_dir.as_deref())?;
            let token = directory.join(FLEET_TOKEN_FILE);
            read_only.push(directory);
            Some(token)
        }
        Answer::Unconfined { .. } => None,
    };
    let gh_reader = match &gh_token {
        Some(_) => lane_gh_folder(main_checkout(checkout))?,
        None => None,
    };
    let copilot_token = match (answer, &own_copilot) {
        (Answer::Confined, Some((seat, _))) => Some(CopilotToken {
            program: settings.agent_runtime.clone(),
            home: seat.clone(),
        }),
        (Answer::Confined, None) | (Answer::Unconfined { .. }, _) => None,
    };
    if answer == Answer::Confined {
        for (seat, _) in &configured {
            if !seat_paths.contains(seat) && !root.starts_with(seat) {
                views.hide_unpicked(
                    &view_root,
                    seat,
                    writable.iter().chain(&readable).chain(&read_only).cloned(),
                );
            }
        }
    }
    let shared_sqlite = if databases.is_empty() {
        None
    } else {
        let launcher = std::env::current_exe()
            .map_err(|error| refused("grant-sqlite-launcher", &[("cause", &error.to_string())]))?;
        Some(SharedSqlite {
            launcher,
            databases,
        })
    };
    let mut view_id = DefaultHasher::new();
    operation.intent_id().hash(&mut view_id);
    let user_backing = view_root.join(format!("user-settings-{:016x}", view_id.finish()));
    let (mut seat_mounts, lane_settings, user_settings) = lane_mounts(
        answer,
        (runtime_dir.as_deref(), &user_backing),
        settings,
        (item, lane.tracker.as_deref(), setup_only),
        (&checkout.root, &writable),
        crate::ready::on_path(SECRET_READER).as_deref(),
        views.mounts,
    )?;
    if !views.directories.is_empty() || matches!(user_settings, UserSettings::View(_)) {
        read_only.push(view_root.clone());
    }
    if let Some((_, home)) = own_pi {
        let standing = home.join(PI_AUTH);
        for mount in &seat_mounts {
            if mount.source != mount.destination
                && resolved(&mount.source).is_some_and(|source| paths_overlap(&source, &standing))
            {
                return Err(pi_view_refusal(&mount.source, "overlapping-mount-source"));
            }
        }
    }
    if let Some(transcript) = transcript {
        let mut protected = read_only.iter().chain(&views.private_targets).chain(
            seat_mounts
                .iter()
                .filter(|mount| !mount.writable)
                .flat_map(|mount| [&mount.source, &mount.destination]),
        );
        if let Some(path) = protected.find(|path| {
            paths_overlap(transcript, path)
                || paths_overlap(transcript, &crate::archive::resolve(path))
        }) {
            return Err(refused(
                "grant-pi-claude-transcript-overlap",
                &[
                    ("transcript", &transcript.display().to_string()),
                    ("path", &path.display().to_string()),
                ],
            ));
        }
    }
    seat_mounts.extend(project_views);
    if let Some(transcript) = transcript {
        seat_mounts.push(SeatMount {
            source: transcript.clone(),
            destination: transcript.clone(),
            writable: true,
        });
    }
    // The controller runs its own checkout's skills and reads its settings,
    // which no linked worktree holds.
    let own =
        answer == Answer::Confined && resolved(&settings.roots.project).as_ref() == Some(&root);
    let held = own.then(|| starters(&root)).into_iter().flatten();
    hold_programs(
        &rule,
        held.chain(npm_package.map(|path| (path, None))),
        (&mut writable, &mut read_only),
        (&mut missing, &mut kept),
    )?;
    let mut read_only = match answer {
        Answer::Confined => read_only
            .into_iter()
            .map(|path| place(&rule, &path).map(|_| path))
            .collect::<Result<Vec<_>>>()?,
        Answer::Unconfined { .. } => read_only,
    };
    let mut codex_project_hooks_skipped = None;
    let git_commondir = if answer == Answer::Confined && checkout.common != checkout.git_dir {
        crate::marker::verify_linked_registration(checkout)?;
        if harness == Harness::Codex
            && let Some(main) = codex_main_checkout(checkout)
        {
            codex_project_hooks_skipped = grant_codex_project_hooks(main, &mut read_only)?;
        }
        let commondir = checkout.common.join("commondir");
        if !same_common_file(&commondir)? {
            missing.push((commondir.clone(), ".\n"));
        }
        protect_linked_git(
            checkout,
            &commondir,
            lane.read_only,
            &read_only,
            &mut seat_mounts,
        )?;
        Some(commondir)
    } else {
        None
    };
    let mut account_links_skipped = codex_links.skipped;
    account_links_skipped.extend(views.skipped_links);
    let mut left_out = codex_links.left_out;
    left_out.extend(views.left_out);
    account_links_skipped.sort_unstable();
    account_links_skipped.dedup();
    kept.extend(views.shared_dirs);
    let launcher = match answer {
        Answer::Confined => launcher(rule)?,
        Answer::Unconfined { .. } => None,
    };
    let grants = Grants {
        readable,
        writable,
        seats: seat_paths,
        seat_mounts,
        shared_sqlite,
        network: network.map(LaneNetwork::grant).transpose()?,
        read_only,
        runtime_dir,
        sockets: Vec::new(),
        desktop,
        kvm,
        gh_token,
        copilot_token,
        unconfined: None,
        launcher,
        file: private.join(GRANTS_FILE),
    };
    Ok(Granted {
        grants,
        answer,
        missing,
        left_out,
        trusted: std::cell::OnceCell::new(),
        git_commondir,
        git_store: Some(checkout.common.clone()),
        usage: Some(usage),
        item_dir,
        view_dirs: views.directories,
        copilot_locks: views.copilot_locks,
        view_links: views.links,
        view_copies: views.copies,
        credential_views: views.credential_views,
        claude_key,
        implicit_claude_home,
        kept,
        lane_writable,
        lane_readable,
        tool_reads_skipped,
        codex_project_hooks_skipped,
        account_links_skipped,
        selected_program,
        own_cache,
        own_caches,
        shared_cache,
        pi_bridge: (harness == Harness::Pi).then(|| private.join(PI_BRIDGE_FOLDER)),
        pi_claude_transcript,
        pi_view,
        lane_settings,
        user_settings,
        gh_reader,
    })
}

/// The main checkout of the lane's `checkout`. A submodule or a separate Git
/// directory keeps the common folder outside the checkout, so its parent is
/// the main checkout for a linked worktree alone.
fn main_checkout(checkout: &crate::marker::Checkout) -> &Path {
    if checkout.common != checkout.git_dir {
        checkout.common.parent().unwrap_or(&checkout.root)
    } else {
        &checkout.root
    }
}

// Codex looks beside the common directory. That location alone does not
// establish a checkout: Git can also link worktrees to a bare store.
fn codex_main_checkout(checkout: &crate::marker::Checkout) -> Option<&Path> {
    let main = checkout.common.parent()?;
    let entry = main.join(".git").symlink_metadata().ok()?;
    if !entry.is_dir() && !entry.is_file() {
        return None;
    }
    let base = crate::marker::checkout(main).ok()?;
    (base.root == main && base.git_dir == checkout.common && base.common == checkout.common)
        .then_some(main)
}

// Codex's linked-worktree hook discovery uses the main checkout, while
// the worktree's own project configuration stays in the worktree. Grant
// only the JSON registration and never resolve a link to supply it.
fn grant_codex_project_hooks(main: &Path, read_only: &mut Vec<PathBuf>) -> Result<Option<PathBuf>> {
    let inspect = |path: &Path| match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(agent_runtime::Error::io(
            "inspect Codex project hooks",
            path,
            error,
        )),
    };
    let folder = main.join(".codex");
    match inspect(&folder)? {
        None => return Ok(None),
        Some(meta) if !meta.is_dir() => return Ok(Some(folder)),
        Some(_) => {}
    }
    let hooks = folder.join("hooks.json");
    match inspect(&hooks)? {
        None => {}
        Some(meta) if meta.is_file() => read_only.push(hooks),
        Some(_) => return Ok(Some(hooks)),
    }
    Ok(None)
}

/// The folder of the `gh` reader the main checkout `main` installs; `None`
/// where its github package has none, so the lane keeps the `gh` it has.
fn lane_gh_folder(main: &Path) -> Result<Option<PathBuf>> {
    let folder = main.join(LANE_GH_FOLDER);
    let stands = launch_input(&folder.join("gh"))?.is_some_and(|meta| meta.is_file());
    Ok(stands.then_some(folder))
}

/// A session a controller starts beside itself for one task of its person,
/// outside any lane: what it runs and the paths its caller names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskLaunch {
    harness: Harness,
    account: PathBuf,
    model: Option<String>,
    /// Where the harness starts; `writable` or `readable` grants it.
    cwd: PathBuf,
    /// The caller's folder for this task alone, which holds its seat view.
    private: PathBuf,
    /// The controller-owned root for records across Jarvis homes.
    records: PathBuf,
    /// The folder of `private` the task records its outcome in.
    own: PathBuf,
    /// The real skills folder of the installation that starts the task.
    skills: PathBuf,
    /// The task's scratch, which holds its caches: the launch line names
    /// each one and is typed into a terminal that takes 4096 bytes.
    scratch: PathBuf,
    /// The session id of a harness whose confinement needs a fixed one.
    session_id: String,
    /// Folders the task's own arguments let it write.
    writable: Vec<PathBuf>,
    /// Folders a person adds for this task: one that cannot be granted
    /// refuses the launch.
    added: Vec<PathBuf>,
    readable: Vec<PathBuf>,
    /// Each path as the caller named it, with the place above it leads to.
    named: Vec<(PathBuf, PathBuf)>,
    /// The terminal server's socket.
    terminal: Option<PathBuf>,
    desktop: bool,
    /// It drives a browser, so it keeps the computer's network.
    browser: bool,
}

impl TaskLaunch {
    /// Every folder the task can write, known before any wrapper stands.
    fn writes(&self) -> Vec<PathBuf> {
        let names = match self.harness.home_writes() {
            HomeWrites::Folders(names) => names,
            HomeWrites::Whole(_) => &[""],
        };
        let account = names.iter().map(|name| self.account.join(name));
        let named = self.added.iter().chain(&self.writable);
        let named = named.chain([&self.scratch, &self.own]).cloned();
        let paths = named.chain(account);
        paths.map(|path| crate::archive::resolve(&path)).collect()
    }
}

enum TaskPlan {
    /// The grants, the harness's home and the names its environment drops.
    Confined(Box<Granted>, PathBuf, BTreeSet<String>),
    /// The grants stand and the harness cannot run under them.
    Unconfined(Cause),
    /// The computer cannot protect the start, and nothing the start can write
    /// took part in that.
    Computer(crate::error::Error),
    /// A folder a person added cannot be granted, or the closed network the
    /// person set cannot hold the task.
    Refused(crate::error::Error),
}

const PROJECT_INPUT: &str = "grant-project-input";

/// A start refused over its inputs: the path and the repair in one line, with
/// no setting's value in it.
fn project_input(error: crate::error::Error) -> crate::error::Error {
    let mut fields = error.fields();
    let named = |names: &[&str]| {
        let of = |name: &&str| fields.iter().find(|(field, _)| field == name);
        names.iter().find_map(of).map(|(_, value)| value.clone())
    };
    let path = named(&["path", "program", "entry"]);
    let fix = named(&["fix"]).unwrap_or_else(|| match named(&["setting", "key"]) {
        Some(key) => format!(
            "correct {key} in the Jarvis home's settings, the user settings or the environment"
        ),
        None => "launch again, and repair what this line names if it fails again".to_owned(),
    });
    fields.retain(|(name, _)| !["value", "path", "fix"].contains(&name.as_str()));
    fields.splice(0..0, path.map(|path| ("path".to_owned(), path)));
    fields.push(("grant-cause".to_owned(), error.key().to_owned()));
    fields.push(("fix".to_owned(), fix));
    let key = PROJECT_INPUT;
    agent_runtime::Error::Refused { key, fields }.into()
}

/// Why a failed check tells nothing of this computer, and the repair: a place
/// that the start can write took part, or this program's run can pass.
type Doubt = (PathBuf, &'static str);

const KEEP_OUT: &str = "keep it outside every folder this start can write";

/// The one judgement of a start that cannot be protected: `error` itself where
/// it tells of this computer, or its refusal naming the `doubt`.
fn of_computer(error: crate::error::Error, doubt: Option<&Doubt>) -> Result<crate::error::Error> {
    let Some((place, fix)) = doubt else {
        return Ok(error);
    };
    let mut fields = error.fields();
    fields.retain(|(name, _)| !["path", "fix", "setting"].contains(&name.as_str()));
    fields.insert(0, ("path".to_owned(), place.display().to_string()));
    fields.push(("fix".to_owned(), (*fix).to_owned()));
    let key = error.key();
    Err(agent_runtime::Error::Refused { key, fields }.into())
}

/// Each place that decides where `path` leads: every link on the way, those
/// of its folders included, and the file or folder it ends at.
fn lookup(path: &Path) -> Vec<PathBuf> {
    let mut places = Vec::new();
    let path = std::env::current_dir().unwrap_or_default().join(path);
    let Ok(end) = confine::walk(&path, |at| {
        let text = at.read_link().ok().filter(|_| places.len() < WALK_LINKS);
        places.extend(text.is_some().then(|| at.to_owned()));
        Ok::<_, std::convert::Infallible>(text)
    });
    places.push(end);
    places
}

/// The first place in the lookup of `path` that stands in one of `roots`,
/// each a resolved folder.
fn writable_place(path: &Path, roots: &[PathBuf]) -> Option<Doubt> {
    let inside = |place: &PathBuf| roots.iter().any(|root| place.starts_with(root));
    let place = lookup(path).into_iter().find(inside)?;
    Some((place, KEEP_OUT))
}

/// The wrapper's own programs run outside it, so one that a start can write
/// refuses before it runs. Where no wrapper stands, each place of `PATH` that
/// could have held it counts.
pub(super) fn check_wrapper(closed: bool, writes: &[PathBuf]) -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in std::iter::once(confine::WRAPPER).chain(closed.then_some(confine::NETWORK)) {
        let none = name == confine::WRAPPER && crate::ready::on_path(name).is_none();
        let programs = std::env::split_paths(&path).map(|dir| dir.join(name));
        for program in programs.filter(|path| none || crate::ready::executable(path).is_none()) {
            let place = writable_place(&program, writes);
            of_computer(refused("confinement-unavailable", &[]), place.as_ref())?;
            // A closed network passes a relative entry over.
            if program.is_absolute() && !none {
                break;
            }
        }
    }
    Ok(())
}

/// Each end of the wrapper's trial that proves a fact of this computer; any
/// other, a time limit among them, proves nothing. Bubblewrap never sets a
/// locale, so its texts are the fixed ones of its source (0.9.0).
fn trial_proves(error: &crate::error::Error) -> bool {
    error.fields().iter().any(|(name, text)| {
        let said = text.strip_prefix("bwrap: ").unwrap_or_default();
        (name == "cause" && text == "bwrap-missing")
            || said.starts_with("No permissions to creat")
            || said.starts_with("Creating new namespace failed, likely because the kernel ")
            || said.starts_with("Unknown option ")
            || said.ends_with(": Operation not permitted")
            || said.ends_with(": Permission denied")
            || said.ends_with(": Function not implemented")
            || no_namespaces(text, Path::new(NAMESPACE_LIMITS))
    })
}

const NAMESPACE_LIMITS: &str = "/proc/sys/user";

/// Whether Bubblewrap `said` that a namespace limit is used up, and one that a
/// protected start needs reads 0 in `limits`. Another one passes with the load.
fn no_namespaces(said: &str, limits: &Path) -> bool {
    let none = |kind| {
        let limit = limits.join(format!("max_{kind}_namespaces"));
        std::fs::read_to_string(limit).is_ok_and(|text| text.trim() == "0")
    };
    said.starts_with("bwrap: ")
        && (said.ends_with("(ENOSPC)") || said.ends_with(": No space left on device"))
        && ["user", "mnt", "pid", "net", "ipc"].into_iter().any(none)
}

/// The folders no task may reach by naming one.
struct TaskReserved<'a> {
    rule: LinkRecords,
    home: &'a Path,
    records: PathBuf,
    seats: Vec<PathBuf>,
    stores: Vec<PathBuf>,
    terminal: Option<PathBuf>,
}

impl TaskReserved<'_> {
    fn hidden(&self, path: &Path) -> Result<()> {
        let fix = "name a narrower folder in the launch or in ORCH_LANE_READABLE";
        let entry = path.display().to_string();
        let refuse = |key| Err(refused(key, &[("path", &entry), ("fix", fix)]));
        let real = crate::archive::resolve(path);
        if self.stores.iter().any(|store| paths_overlap(store, &real)) {
            return refuse("grant-controller-sign-in-overlap");
        }
        // The temporary folder holds every terminal server's socket by
        // default, so binding it whole undoes the wrapper's private one.
        if Path::new("/tmp").starts_with(&real)
            || self.terminal.iter().any(|socket| socket.starts_with(&real))
        {
            return refuse("grant-terminal-server");
        }
        Ok(())
    }

    fn writable(&self, path: &Path) -> Result<PathBuf> {
        let entry = path.display().to_string();
        let real = writable_folder(&self.rule, &entry, Some(self.home), &self.seats)?;
        self.hidden(&real)?;
        if let Some(seat) = self.seats.iter().find(|seat| seat.starts_with(&real)) {
            let seat = seat.display().to_string();
            let fix = "name a narrower folder in the launch";
            let fields = [("entry", entry.as_str()), ("seat", &seat), ("fix", fix)];
            return Err(refused("lane-writable-seat", &fields));
        }
        Ok(real)
    }
}

/// The launch a task's caller gives its harness: the grants, the program,
/// the home and the environment of a protected one, or the cause it cannot
/// be protected by. A folder in `added` that cannot be granted answers
/// `refused`, and so does a closed network that cannot be made for the task.
pub fn task_launch(settings: &Settings, task: &TaskLaunch) -> Value {
    let file = task.private.join(GRANTS_FILE);
    let closed = if task.browser {
        Ok(None)
    } else {
        settings.lane_network.get().map_err(Into::into)
    };
    let plan = closed.and_then(|closed| {
        let network = closed.map(LaneNetwork::grant).transpose()?;
        // Outside the wrapper the task would have the computer's network.
        Ok(match (closed, task_grants(settings, task, network)?) {
            (Some(closed), TaskPlan::Unconfined(cause)) => TaskPlan::Refused(closed.unconfined(
                task.harness.name(),
                json!(cause).as_str().unwrap_or_default(),
            )),
            (Some(_), TaskPlan::Computer(error)) => TaskPlan::Refused(error),
            (_, plan) => plan,
        })
    });
    match plan.unwrap_or_else(|error| TaskPlan::Refused(project_input(error))) {
        TaskPlan::Confined(granted, session_home, hidden) => {
            let program = granted.selected_program.as_ref().map(|s| &s.program);
            let mut confinement = json!(granted.answer);
            let lines: Vec<_> = granted
                .trusted
                .get()
                .into_iter()
                .chain(&granted.left_out)
                .collect();
            if !lines.is_empty() {
                confinement["detail"] = json!(lines);
            }
            json!({
                "confinement": confinement,
                "home": session_home,
                "program": program,
                "env": granted.env().into_iter().collect::<BTreeMap<_, _>>(),
                "env_remove": hidden,
                "grants": granted.grants,
            })
        }
        TaskPlan::Unconfined(cause) => {
            let mut confinement = json!(Answer::Unconfined { cause });
            confinement["detail"] = Value::Null;
            json!({
                "confinement": confinement,
                "grants": { "unconfined": cause, "file": file },
            })
        }
        TaskPlan::Refused(error) => json!({
            "refused": {
                "key": error.key(),
                "detail": crate::protocol::diagnostic_line(&error),
            },
        }),
        TaskPlan::Computer(error) => json!({
            "confinement": {
                "state": "unconfined",
                "cause": error.key(),
                "detail": crate::protocol::diagnostic_line(&error),
            },
        }),
    }
}

/// The task's grants where this computer has the wrapper, once every folder
/// a person added is known to be one a task may write.
fn task_grants(
    settings: &Settings,
    task: &TaskLaunch,
    network: Option<confine::ClosedNetwork>,
) -> Result<TaskPlan> {
    let home = settings
        .home
        .as_deref()
        .map(Path::new)
        .filter(|home| home.is_absolute())
        .ok_or_else(|| refused("grant-home", &[]))?;
    let configured: Vec<_> = agent_runtime::accounts::listing::configured(
        &settings.accounts.get()?.account_dirs,
        settings.home.as_deref(),
        &mut Vec::new(),
    )
    .map_err(|cause| refused("grant-seats-unread", &[("cause", &cause)]))?
    .into_iter()
    .filter_map(|(kind, dir)| Some((resolved(Path::new(&dir))?, kind)))
    .collect();
    let mut stores = controller_sign_ins(kendex_cache(Some(home)).as_deref());
    stores.extend(shared_runtime_cache(Some(home)));
    let reserved = TaskReserved {
        rule: link_records(settings)?,
        home,
        records: crate::archive::resolve(&task.records),
        seats: configured
            .iter()
            .map(|(seat, _)| seat.clone())
            .chain(resolved(&task.account))
            .collect(),
        stores,
        terminal: task.terminal.as_deref().map(crate::archive::resolve),
    };
    let added = task
        .added
        .iter()
        .map(|path| reserved.writable(path))
        .collect::<Result<Vec<_>>>();
    let added = match added {
        Ok(added) => added,
        Err(error) => return Ok(TaskPlan::Refused(error)),
    };
    for (name, place) in &task.named {
        if reserved.rule.follow(name)?.place != *place {
            let path = name.display().to_string();
            let fields = [("path", path.as_str()), ("fix", "start again")];
            return Err(refused("grant-mount-changed", &fields));
        }
    }
    let writable = task.writable.iter().chain([&task.scratch]);
    for path in task.added.iter().chain(writable) {
        if paths_overlap(&reserved.records, &crate::archive::resolve(path)) {
            return Ok(TaskPlan::Refused(refused(
                "grant-task-records-overlap",
                &[("path", &path.display().to_string())],
            )));
        }
    }
    check_wrapper(network.is_some(), &task.writes())?;
    let path = std::env::var_os("PATH");
    let trial = confine::probe(Host::this(), path.as_deref(), network.as_ref());
    match trial.map_err(Into::into) {
        Ok(Answer::Confined) => task_plan(settings, task, &reserved, configured, added, network),
        Ok(Answer::Unconfined { cause }) => Ok(TaskPlan::Unconfined(cause)),
        Err(error) if network.is_some() || trial_proves(&error) => Ok(TaskPlan::Computer(error)),
        Err(error) => Err(error),
    }
}

/// Build the grants for a task on a computer that has the wrapper.
#[allow(
    clippy::disallowed_methods,
    reason = "the task's launch reads the paths it grants, prepares its home and reads the installed Copilot CLI's help, before its window"
)]
fn task_plan(
    settings: &Settings,
    task: &TaskLaunch,
    reserved: &TaskReserved<'_>,
    configured: Vec<(PathBuf, Harness)>,
    added: Vec<PathBuf>,
    network: Option<confine::ClosedNetwork>,
) -> Result<TaskPlan> {
    let harness = task.harness;
    let model = task.model.as_deref();
    // The preparation of a home writes in the account, so this comes first.
    let account = trust::place_of(&task.account, &reserved.rule)?
        .unwrap_or_else(|| crate::archive::resolve(&task.account));
    let stores = added.iter().chain(&task.writable);
    check_held(
        &reserved.rule,
        &[(account.clone(), harness)],
        stores.map(|folder| folder.join(".git")),
    )?;
    let Some(named) = agent_runtime::effects::prepare::opener_home(
        harness,
        &task.account,
        model,
        &task.cwd,
        true,
        Some(&settings.account_state),
    )?
    else {
        // A Pi model that bills another harness's seat names no home.
        let error = refused("grant-home", &[("harness", harness.name())]);
        return Ok(TaskPlan::Computer(error));
    };
    let seat = trust::place_of(&named, &reserved.rule)?.unwrap_or_else(|| named.clone());
    let mut writable = added;
    for path in task.writable.iter().chain([&task.scratch]) {
        writable.push(reserved.writable(path)?);
    }
    writable.push(task.own.clone());
    for path in &task.readable {
        reserved.hidden(path)?;
    }

    let writes = task.writes();
    let ToolView {
        mut readable,
        selected,
        doubt,
        npm_package,
    } = tool_view(settings, harness, Some(&account), &writes, Some(reserved))?;
    let tells = |error| Ok(TaskPlan::Computer(of_computer(error, doubt.as_ref())?));
    let selected = match selected {
        Ok(selected) => selected,
        Err(error) => return tells(error),
    };
    let shared_cache = shared_runtime_cache(Some(reserved.home));
    home_reads(Some(reserved.home), shared_cache.as_deref(), &mut readable)?;
    // The user's Git identity and defaults, file by file: Git's own store of
    // sign-ins can stand beside them.
    let config = env_dir(CONFIG_HOME_VAR).unwrap_or_else(|| reserved.home.join(".config"));
    for file in [
        reserved.home.join(".gitconfig"),
        config.join("git/config"),
        config.join("git/attributes"),
        config.join("git/ignore"),
    ] {
        if launch_input(&file)?.is_some_and(|meta| meta.is_file()) {
            readable.push(file);
        }
    }
    readable.extend(task.readable.iter().cloned());
    if named != seat {
        readable.push(named.clone());
    }
    let checkout = crate::marker::registered(&task.cwd, None)
        .ok()
        .filter(|checkout| checkout.common != checkout.git_dir);
    if let Some(checkout) = &checkout {
        readable.push(checkout.common.clone());
    }

    let runtime_dir = env_dir(RUNTIME_DIR_VAR);
    let view_root = task.private.join(SEAT_VIEWS);
    let rule = reserved.rule.clone();
    let mut views = SeatViews {
        rule: rule.clone(),
        ..SeatViews::default()
    };
    let mut read_only = Vec::new();
    let (mut missing, mut kept) = (Vec::new(), Vec::new());
    for folder in writable.clone() {
        let git = folder.join(".git");
        let meta = launch_input(&git)?;
        // The task could put its own folder in the place of a link, and the
        // person's next Git command would run from there.
        if git.is_symlink() {
            return Err(refused(
                "grant-git-link",
                &[
                    ("path", &git.display().to_string()),
                    ("fix", "put the real Git folder there"),
                ],
            ));
        }
        let Some(meta) = meta else {
            continue;
        };
        hold_git(&git, Some(&mut kept), &mut read_only, &mut missing)?;
        if meta.is_dir() {
            // Git reads its settings in the folder this file names. An absent
            // one is written to name its own folder, so it binds.
            let commondir = git.join("commondir");
            if !same_common_file(&commondir)? {
                missing.push((commondir.clone(), ".\n"));
            }
            read_only.push(commondir);
            for store in [git.join("worktrees"), git.join("modules")] {
                if launch_input(&store)?.is_some() {
                    read_only.push(store);
                }
            }
            // A mount of its own, which the kernel does not move.
            writable.push(git);
        }
    }
    let mut databases = Vec::new();
    let mut claude_key = None;
    let mut copilot_token = None;
    let mut seats = vec![seat.clone()];
    if account != seat {
        seats.push(account.clone());
    }
    match harness {
        Harness::Claude => {
            if let Err(error) =
                Operation::check_claude_project_version(&selected.program, &selected.version)
            {
                // An answer without a version tells of no old program.
                if !selected.version.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err(of_computer(error.into(), doubt.as_ref())?);
                }
                return tells(error.into());
            }
            let key = claude_owned_key(&task.cwd);
            let project = ClaudeProject {
                cwd: &task.cwd,
                repository: checkout.as_ref().map_or(task.cwd.as_path(), main_checkout),
                key: &key,
            };
            let state = seat.join(CLAUDE_STATE_FILE);
            views.add(
                &view_root,
                &seat,
                harness,
                &project,
                SeatOwn::ClaudeState(&state),
            )?;
            claude_key = Some(key);
        }
        Harness::Copilot => {
            let launch = Operation::copilot_launch(Some(&selected.program))?;
            if let Answer::Unconfined { cause } = launch.confinement() {
                of_computer(refused(COPILOT_UNREAD, &[]), doubt.as_ref())?;
                return Ok(TaskPlan::Unconfined(cause));
            }
            let id = copilot_session_id(&task.session_id)?;
            let project = ClaudeProject {
                cwd: &task.cwd,
                repository: &task.cwd,
                key: "",
            };
            views.add(
                &view_root,
                &seat,
                harness,
                &project,
                SeatOwn::CopilotSession {
                    id,
                    setup_only: false,
                },
            )?;
            copilot_token = Some(CopilotToken {
                program: settings.agent_runtime.clone(),
                home: seat.clone(),
            });
        }
        Harness::Codex | Harness::Pi => {
            let HomeWrites::Whole(code) = harness.home_writes() else {
                unreachable!("Codex and Pi write their whole home");
            };
            for seat in &seats {
                whole_home(
                    seat,
                    harness,
                    code,
                    (&mut writable, &mut read_only),
                    (&mut missing, &mut kept),
                )?;
            }
        }
    }
    if harness == Harness::Codex {
        let mut known = configured.clone();
        known.extend(seats.iter().map(|seat| (seat.clone(), harness)));
        let mut links = CodexSeatLinks::read(&rule, &seat, &known, Some(&account))?;
        links.grant_shared_folders(&mut writable);
        if let Some(link) = links
            .blocked(&writable, &read_only, &seats, runtime_dir.as_deref())
            .next()
        {
            return Err(link.refusal(Some(&account)));
        }
        links.settle()?;
        views.left_out.append(&mut links.left_out);
        if let Some((_, error)) = links.sqlite_refusals(&writable).next() {
            return Err(error.into());
        }
        links.mount_read_only(&mut views.mounts);
        databases = links.mount_shared_files(&writable, &mut views.mounts);
    }
    let records = rule.dir.as_deref().expect("a task has its records");
    hold_records(
        records,
        &views.mounts,
        &mut writable,
        &mut read_only,
        &mut kept,
    )?;
    read_only.extend(views.read_only_sources(&writable));
    // As in a worker's view, the cover holds each configured account that
    // stands below a folder in the view, except the task's own.
    for (other, _) in &configured {
        if !seats.contains(other) {
            views.hide_unpicked(
                &view_root,
                other,
                writable.iter().chain(&readable).chain(&read_only).cloned(),
            );
        }
    }
    if !views.directories.is_empty() {
        read_only.push(view_root.clone());
    }
    // What starts the next task: the installation that starts this one, and
    // the settings its home reads, which name programs.
    let project = &settings.roots.project;
    let private = project.join(settings.private_env_name(project)?.relative());
    hold_programs(
        &rule,
        std::iter::once((task.skills.clone(), None))
            .chain(starters(project))
            .chain([(private, Some(AbsentForm::File("")))])
            .chain(npm_package.map(|path| (path, None))),
        (&mut writable, &mut read_only),
        (&mut missing, &mut kept),
    )?;
    let read_only = read_only
        .into_iter()
        .map(|path| place(&rule, &path).map(|_| path))
        .collect::<Result<Vec<_>>>()?;
    // The caller's screen by its sockets, not the grants' `desktop`: that
    // binds the display the terminal server started with, which can be an
    // earlier one, and its words would take the typed line past its limit.
    let sockets = runtime_dir
        .iter()
        .zip(std::env::var_os("WAYLAND_DISPLAY"))
        .map(|(dir, display)| dir.join(display))
        .chain([PathBuf::from(X11_SOCKETS)])
        .filter(|_| task.desktop)
        .collect();
    let shared_sqlite = if databases.is_empty() {
        None
    } else {
        let launcher = std::env::current_exe()
            .map_err(|error| refused("grant-sqlite-launcher", &[("cause", &error.to_string())]))?;
        Some(SharedSqlite {
            launcher,
            databases,
        })
    };
    let folders: Vec<_> = readable
        .iter()
        .chain(&writable)
        .filter(|path| path.is_dir() && !path.ends_with(".git"))
        .collect();
    let (mut private_settings, mut hidden) = hide_private_settings(settings, &folders, &view_root)?;
    if let Some(file) = settings.user_settings_file() {
        private_settings
            .destinations
            .extend(private_file_target(&LinkRecords::default(), &file)?);
    }
    // A login profile can export these to the terminal the task starts in.
    hidden.extend(
        [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_BOT_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
        ]
        .map(str::to_owned),
    );
    views.mounts.extend(private_settings.mounts());
    if let Some(broker) = env_dir(PASSWORD_BROKER_VAR).and_then(|dir| resolved(&dir))
        && folders.iter().any(|folder| paths_overlap(&broker, folder))
    {
        let cover = view_root.join("password-broker");
        views.directories.push(cover.clone());
        views.bind(cover, broker, false);
    }
    kept.extend(views.shared_dirs);
    let launcher = launcher(rule)?;
    let granted = Granted {
        grants: Grants {
            readable,
            writable,
            seats,
            seat_mounts: views.mounts,
            shared_sqlite,
            read_only,
            runtime_dir,
            sockets,
            desktop: false,
            kvm: false,
            gh_token: None,
            copilot_token,
            network,
            unconfined: None,
            launcher,
            file: task.private.join(GRANTS_FILE),
        },
        answer: Answer::Confined,
        missing,
        left_out: views.left_out,
        trusted: std::cell::OnceCell::new(),
        git_commondir: None,
        git_store: None,
        usage: None,
        item_dir: task.own.clone(),
        kept,
        view_dirs: views.directories,
        copilot_locks: views.copilot_locks,
        view_links: views.links,
        view_copies: views.copies,
        credential_views: views.credential_views,
        claude_key,
        implicit_claude_home: None,
        lane_writable: Vec::new(),
        lane_readable: Vec::new(),
        tool_reads_skipped: Vec::new(),
        codex_project_hooks_skipped: None,
        account_links_skipped: Vec::new(),
        selected_program: Some(selected),
        own_cache: Some(task.scratch.join(OWN_RUNTIME_CACHE)),
        own_caches: OWN_CACHES
            .iter()
            .map(|(var, name)| (*var, task.scratch.join(name)))
            .collect(),
        shared_cache,
        pi_bridge: (harness == Harness::Pi).then(|| task.scratch.join(PI_BRIDGE_FOLDER)),
        pi_claude_transcript: None,
        pi_view: None,
        lane_settings: vec![private_settings],
        user_settings: UserSettings::Inherit,
        gh_reader: None,
    };
    granted.write()?;
    // The wrapper's own reading of the grants, which the launch command
    // refuses by.
    confine::confinement(Host::this(), harness, &granted.grants)?;
    Ok(TaskPlan::Confined(Box::new(granted), named, hidden))
}

/// Where a checkout keeps its installed skills.
const INSTALLED_SKILLS: &str = ".agents/skills";

/// What a start from `project` reads its programs and its grants from.
fn starters(project: &Path) -> [(PathBuf, Option<AbsentForm>); 3] {
    [
        (INSTALLED_SKILLS, AbsentForm::Folder),
        ("kendex.settings.toml", AbsentForm::File("")),
        (".kendex", AbsentForm::Folder),
    ]
    .map(|(name, form)| (project.join(name), Some(form)))
}

/// Keep what a later start runs from read-only below the folders a start can
/// write. Each folder on the way down gets a mount of its own, which the
/// kernel does not move. A link there, and one inside that leads into such a
/// folder or around it, refuses: the start could change what it leads to. So
/// does one in a package that is a link itself. A link elsewhere on the way is
/// followed by its record. An absent entry takes the form `held` gives it, and
/// refuses without one.
fn hold_programs(
    rule: &LinkRecords,
    held: impl IntoIterator<Item = (PathBuf, Option<AbsentForm>)>,
    (writable, read_only): (&mut Vec<PathBuf>, &mut Vec<PathBuf>),
    (missing, kept): (&mut Vec<(PathBuf, &'static str)>, &mut Vec<PathBuf>),
) -> Result<()> {
    let refuse = |place: &Path| {
        let place = place.display().to_string();
        let fix = "run the change in the home's own session, or replace a link with its file";
        refused("grant-program-unheld", &[("path", &place), ("fix", fix)])
    };
    let roots = writable.clone();
    let within = |place: &Path| roots.iter().any(|root| place.starts_with(root));
    for (path, form) in held {
        let mut places = lookup(&path);
        let real = places.pop().expect("a lookup ends at a place");
        let inside = roots.iter().find(|root| root.starts_with(&real));
        if let Some(place) = places.iter().find(|link| within(link)).or(inside) {
            return Err(refuse(place));
        }
        let real = rule.follow(&path)?.place;
        let stands = launch_input(&real)?.is_some();
        let meets = |place: &PathBuf| roots.iter().any(|root| paths_overlap(root, place));
        let out = |place: &PathBuf| meets(place) && !place.starts_with(&real);
        let (mut rest, mut packages) = (vec![real.clone()], BTreeSet::new());
        while let Some(entry) = rest.pop() {
            if entry.is_symlink() {
                let mut places = lookup(&entry);
                if places.iter().any(out) {
                    return Err(refuse(&entry));
                }
                if entry.parent() == Some(&real) && packages.insert(entry) {
                    rest.extend(places.pop());
                }
            } else if launch_input(&entry)?.is_some_and(|meta| meta.is_dir()) {
                rest.extend(crate::archive::read_dir(&entry)?);
            }
        }
        let holding = roots.iter().filter(|root| real.starts_with(root));
        let Some(outer) = holding.min_by_key(|root| root.components().count()) else {
            continue;
        };
        match form {
            _ if stands => {}
            Some(AbsentForm::File(empty)) => {
                kept.extend(real.parent().map(Path::to_path_buf));
                missing.push((real.clone(), empty));
            }
            Some(AbsentForm::Folder) => kept.push(real.clone()),
            None => return Err(refuse(&real)),
        }
        let above = real.ancestors().skip(1);
        for folder in above.take_while(|folder| folder != outer) {
            if !writable.iter().any(|path| path == folder) {
                writable.push(folder.to_path_buf());
            }
        }
        read_only.push(real);
    }
    Ok(())
}

/// The private settings files a task could read in `folders`, or in the
/// project it is started from, each covered by one empty file, and the
/// names they assign: the task's terminal can hold the same values. A link is
/// followed without a record, since an empty file covers the place it leads to.
fn hide_private_settings(
    settings: &Settings,
    folders: &[&PathBuf],
    view_root: &Path,
) -> Result<(LaneSettings, BTreeSet<String>)> {
    use agent_runtime::settings::DEFAULT_ENV_FILE;
    let project = &settings.roots.project;
    let own = settings.private_env_name(project)?;
    let mut destinations: Vec<SettingsBind> = Vec::new();
    let mut names = BTreeSet::new();
    for folder in folders.iter().copied().chain([project]) {
        let selected = settings.private_env_name(folder)?;
        for name in [
            Path::new(DEFAULT_ENV_FILE),
            own.relative(),
            selected.relative(),
        ] {
            let path = folder.join(name);
            let Some(target) = private_file_target(&LinkRecords::default(), &path)? else {
                continue;
            };
            if destinations.iter().any(|(known, _)| *known == target.0) {
                continue;
            }
            let data = private_file_bytes(&path, &target.0)?;
            names.extend(
                assigned_names()
                    .captures_iter(&data)
                    .map(|found| String::from_utf8_lossy(&found[1]).into_owned()),
            );
            destinations.push(target);
        }
    }
    // No harness starts without these two.
    names.retain(|name| !["PATH", "HOME"].contains(&name.as_str()));
    let hidden = LaneSettings {
        destinations,
        stand_in: view_root.join("private-settings.env"),
        text: Vec::new(),
        linear_file: None,
    };
    Ok((hidden, names))
}

/// Every name a private file could assign when a shell sources it, a second
/// assignment on one line included. One it only quotes counts too: a name
/// too many costs the task a variable, one too few hands it a secret.
fn assigned_names() -> &'static regex::bytes::Regex {
    static NAMES: OnceLock<regex::bytes::Regex> = OnceLock::new();
    NAMES.get_or_init(|| {
        regex::bytes::Regex::new(r"(?m-u)(?:^|[\s;&])([A-Za-z_][A-Za-z0-9_]*)\+?=")
            .expect("the assignment form is a pattern")
    })
}

/// The common store's `commondir` may name itself, including in a bare
/// repository. A linked checkout's private `commondir` stays writable.
#[allow(
    clippy::disallowed_methods,
    reason = "only a plain commondir that leaves the main checkout in its own Git directory can be mounted"
)]
fn same_common_file(path: &Path) -> Result<bool> {
    let invalid = |cause: &str| {
        refused(
            "grant-git-commondir",
            &[
                ("path", &path.display().to_string()),
                ("cause", cause),
                ("fix", "restore the repository's common Git directory file"),
            ],
        )
    };
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(invalid(&e.to_string())),
        Ok(meta) if meta.is_file() => match std::fs::read(path) {
            Ok(bytes) if bytes == b".\n" || bytes == b"." => Ok(true),
            Ok(_) => Err(invalid("unexpected-content")),
            Err(e) => Err(invalid(&e.to_string())),
        },
        Ok(_) => Err(invalid("not-file")),
    }
}

/// Apply the registration boundary after seat and settings mounts. A
/// writable remap would otherwise expose the protected data at a second
/// location. Retain read-only mounts that cover part of our own admin.
fn protect_linked_git(
    checkout: &crate::marker::Checkout,
    commondir: &Path,
    read_only: bool,
    masks: &[PathBuf],
    mounts: &mut Vec<SeatMount>,
) -> Result<()> {
    let worktrees = checkout.common.join("worktrees");
    let overlay = |path: &Path, writable| SeatMount {
        source: path.to_path_buf(),
        destination: path.to_path_buf(),
        writable,
    };
    let overlaps = |path: &Path| paths_overlap(path, &worktrees) || paths_overlap(path, commondir);
    if let Some(mount) = mounts.iter().find(|mount| {
        mount.writable
            && mount.source != mount.destination
            && overlaps(&crate::archive::resolve(&mount.source))
    }) {
        return Err(refused(
            "grant-git-mount-alias",
            &[("path", &mount.source.display().to_string())],
        ));
    }
    let admin = &checkout.git_dir;
    let preserved: Vec<_> = mounts
        .iter()
        .filter(|mount| !mount.writable && mount.destination.starts_with(admin))
        .cloned()
        .collect();
    mounts.push(overlay(&worktrees, false));
    if !read_only {
        mounts.push(overlay(admin, true));
        mounts.extend(
            masks
                .iter()
                .filter(|path| path.starts_with(admin))
                .map(|path| overlay(path, false)),
        );
        mounts.extend(preserved);
    }
    mounts.push(overlay(commondir, false));
    Ok(())
}

/// The folders [`of`] grants some lane writable beside its checkout: every
/// item's folder of the state directory, the usage records, every
/// configured account's seat and, when requested, `ORCH_LANE_WRITABLE`'s
/// folders, each resolved where it stands. The grant can allow a first
/// launch into a repository without making it a trusted retained anchor.
pub(crate) fn writable_beside_checkout(
    settings: &Settings,
    include_configured: bool,
) -> Result<Vec<PathBuf>> {
    let state = resolved(&settings.state_dir).unwrap_or_else(|| settings.state_dir.clone());
    let usage = settings.account_state.get()?.join("usage");
    let mut folders = vec![
        crate::state::items_dir(&state),
        resolved(&usage).unwrap_or(usage),
    ];
    let configured = agent_runtime::accounts::listing::configured(
        &settings.accounts.get()?.account_dirs,
        settings.home.as_deref(),
        &mut Vec::new(),
    )
    .map_err(|cause| refused("grant-seats-unread", &[("cause", &cause)]))?;
    folders.extend(
        configured
            .into_iter()
            .filter_map(|(_, dir)| resolved(Path::new(&dir))),
    );
    let configured = configured_writable(settings)?;
    if include_configured {
        folders.extend(configured);
    }
    Ok(folders)
}

fn configured_writable(settings: &Settings) -> Result<Vec<PathBuf>> {
    let home = settings
        .home
        .as_deref()
        .map(Path::new)
        .filter(|p| p.is_absolute());
    lane_writable(
        &LinkRecords::default(),
        settings.lane_writable.as_deref(),
        home,
        &[],
    )
}

/// Configured Codex seats and the links that keep them from confinement, or
/// those of the seat `launch` names, judged with the checkout it writes. A
/// launch that names none is judged on the user's own home; the home its
/// terminal server serves instead is its build's to read.
pub(crate) fn linked_seats(
    settings: &Settings,
    launch: Option<&crate::ops::LaunchLane>,
) -> Result<Vec<CodexSeatStatus>> {
    let preserve = writable_beside_checkout(settings, true)?;
    let mut configured_writable = configured_writable(settings)?;
    let home = settings
        .home
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_absolute());
    let read_only: Vec<_> = kendex_cache(home)
        .into_iter()
        .chain(shared_runtime_cache(home))
        .collect();
    let configured = agent_runtime::accounts::listing::configured(
        &settings.accounts.get()?.account_dirs,
        settings.home.as_deref(),
        &mut Vec::new(),
    )
    .map_err(|cause| refused("grant-seats-unread", &[("cause", &cause)]))?;
    let mut known: Vec<_> = configured
        .into_iter()
        .filter_map(|(kind, dir)| Some((resolved(Path::new(&dir))?, kind)))
        .collect();
    let mut seats: Vec<_> = known
        .iter()
        .filter(|(_, kind)| *kind == Harness::Codex)
        .map(|(seat, _)| seat.clone())
        .collect();
    // A launch is judged by what its build follows; the report names no record.
    let mut rule = launch.map_or_else(|| Ok(LinkRecords::default()), |_| link_records(settings))?;
    if let Some(launch) = launch {
        configured_writable.extend(checkout_writes(launch));
        seats = launch
            .account
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| agent_runtime::effects::default_home(Harness::Codex))
            .map(|seat| trust::place_of(&seat, &rule))
            .transpose()?
            .flatten()
            .into_iter()
            .collect();
        known.extend(seats.iter().map(|seat| (seat.clone(), Harness::Codex)));
        // The build refuses a setting it cannot read. An unprotected start does
        // not read it, so here the links are judged without it.
        rule = readable_paths(settings.lane_readable.as_deref(), home, &[])
            .and_then(|readable| reading_links(&rule, &readable, kendex_cache(home).as_deref()))
            .unwrap_or(rule);
    }
    let runtime_dir = env_dir(RUNTIME_DIR_VAR);
    let mut linked = Vec::new();
    for seat in &seats {
        let mut links = CodexSeatLinks::read(&rule, seat, &known, None)?;
        let blocked: Vec<_> = links
            .blocked(
                &configured_writable,
                &read_only,
                &preserve,
                runtime_dir.as_deref(),
            )
            .cloned()
            .collect();
        let mut sqlite_refusals = Vec::new();
        if blocked.is_empty() {
            check_held(&rule, &[(seat.clone(), Harness::Codex)], None)?;
            links.settle()?;
            let mut seat_writable = configured_writable.clone();
            seat_writable.push(seat.clone());
            links.grant_shared_folders(&mut seat_writable);
            sqlite_refusals.extend(
                links
                    .sqlite_refusals(&seat_writable)
                    .map(|(link, error)| (link.clone(), error.key())),
            );
        }
        linked.push(CodexSeatStatus {
            seat: seat.clone(),
            blocked,
            sqlite_refusals,
        });
    }
    Ok(linked)
}

pub(crate) struct CodexSeatStatus {
    pub seat: PathBuf,
    pub blocked: Vec<CodexSeatLink>,
    pub sqlite_refusals: Vec<(CodexSeatLink, &'static str)>,
}

#[derive(Clone, Debug)]
pub(crate) struct CodexSeatLink {
    pub path: PathBuf,
    pub target: PathBuf,
    access: CodexLinkAccess,
}

impl CodexSeatLink {
    pub(crate) fn refusal(&self, account: Option<&Path>) -> crate::error::Error {
        let original = account.zip(self.path.file_name());
        let path = original.map_or_else(|| self.path.clone(), |(root, name)| root.join(name));
        let path = path.display().to_string();
        let fix = "point the account link inside the launch's grants";
        let fields = [("path", path.as_str()), ("fix", fix)];
        refused("linked-seat", &fields)
    }
}

#[derive(Clone, Debug)]
enum CodexLinkAccess {
    ReadOnly,
    SharedFolder,
    SharedFile,
    ExistingGrant,
    Outside,
}

#[derive(Debug, Default)]
struct CodexSeatLinks {
    links: Vec<CodexSeatLink>,
    /// Each link no record holds, where it leads now and its refusal. Nothing
    /// is granted by one.
    unrecorded: Vec<(CodexSeatLink, crate::error::Error)>,
    skipped: Vec<PathBuf>,
    left_out: Vec<String>,
}

impl CodexSeatLinks {
    /// Inspect top-level links as Codex uses them. The read-only entry names
    /// identify the dotfiles it reads, wherever their targets are stored.
    /// Other entries may share storage within a known Codex account.
    #[allow(
        clippy::disallowed_methods,
        reason = "inspect the Codex home and link targets before the window opens"
    )]
    fn read(
        rule: &LinkRecords,
        seat: &Path,
        known: &[(PathBuf, Harness)],
        account: Option<&Path>,
    ) -> Result<Self> {
        let failed = |key: &'static str, path: &Path, e: std::io::Error| {
            refused(
                key,
                &[
                    ("path", &path.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            )
        };
        let entries = std::fs::read_dir(seat).map_err(|e| failed("grant-seats-unread", seat, e))?;
        let mut found = Self::default();
        let standing = LinkRecords::default();
        for entry in entries {
            let entry = entry.map_err(|e| failed("grant-seats-unread", seat, e))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| failed("grant-seats-unread", &path, e))?;
            if !kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let (rule, changed) = match rule.follow(&path) {
                Err(error) if error.key() == LINK_CHANGED => (&standing, Some(error)),
                _ => (rule, None),
            };
            let target = if codex_required_name(&name) {
                Some(place(rule, &path)?)
            } else {
                optional_place(rule, &path, &mut found.left_out)?
            };
            let Some(target) = target else {
                let line = changed.map(|error| crate::protocol::diagnostic_line(&error.into()));
                found.left_out.extend(line);
                found.skipped.push(path);
                continue;
            };
            let metadata = target.metadata().map_err(|e| seat_read_failed(&path, e))?;
            // A private launch home mirrors the billed account's entries.
            // Its alias of an ordinary skills directory preserves its writes.
            let linked_skills = name == "skills"
                && !account
                    .is_some_and(|account| account != seat && target == account.join("skills"));
            let access = if (codex_read_only_name(&name) || linked_skills)
                && (metadata.is_file() || metadata.is_dir())
            {
                CodexLinkAccess::ReadOnly
            } else {
                codex_write_access(&target, &metadata, known, seat, account)
            };
            let link = CodexSeatLink {
                path,
                target,
                access,
            };
            match changed {
                Some(error) => found.unrecorded.push((link, error.into())),
                None => found.links.push(link),
            }
        }
        found.links.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }

    /// Settle the links no record holds, once none of them leads outside the
    /// grants: one the harness needs refuses, and any other is left out.
    fn settle(&mut self) -> Result<()> {
        for (link, error) in self.unrecorded.drain(..) {
            if link.path.file_name().is_some_and(codex_required_name) {
                return Err(error);
            }
            self.left_out.push(crate::protocol::diagnostic_line(&error));
            self.skipped.push(link.path);
        }
        Ok(())
    }

    fn shared_folders(&self) -> impl Iterator<Item = &Path> {
        self.links
            .iter()
            .filter(|link| matches!(link.access, CodexLinkAccess::SharedFolder))
            .map(|link| link.target.as_path())
    }

    fn grant_shared_folders(&self, writable: &mut Vec<PathBuf>) {
        if self
            .links
            .iter()
            .any(|link| link.outside_writable_scope(writable))
        {
            return;
        }
        let mut folders: Vec<_> = self.shared_folders().collect();
        folders.sort_unstable_by_key(|folder| folder.components().count());
        for folder in folders {
            if !writable.iter().any(|path| folder.starts_with(path)) {
                writable.push(folder.to_path_buf());
            }
        }
    }

    fn shared_files<'a>(
        &'a self,
        writable: &'a [PathBuf],
    ) -> impl Iterator<Item = &'a CodexSeatLink> {
        self.links.iter().filter(move |link| {
            matches!(link.access, CodexLinkAccess::SharedFile)
                && !writable.iter().any(|path| link.target.starts_with(path))
        })
    }

    fn sqlite_refusals<'a>(
        &'a self,
        writable: &'a [PathBuf],
    ) -> impl Iterator<Item = (&'a CodexSeatLink, agent_runtime::Error)> {
        self.shared_files(writable)
            .filter(|link| link.is_database())
            .filter_map(|link| {
                confine::check_shared_sqlite(&link.target)
                    .err()
                    .map(|error| (link, error))
            })
    }

    fn mount_shared_files(
        &self,
        writable: &[PathBuf],
        mounts: &mut Vec<SeatMount>,
    ) -> Vec<PathBuf> {
        let files: Vec<_> = self.shared_files(writable).collect();
        let mut databases: Vec<_> = files
            .iter()
            .filter(|link| link.is_database())
            .map(|link| link.target.clone())
            .collect();
        databases.sort_unstable();
        databases.dedup();
        for link in files {
            if databases
                .iter()
                .any(|database| confine::sqlite_files(database).any(|path| path == link.target))
            {
                continue;
            }
            let mount = SeatMount {
                source: link.target.clone(),
                destination: link.target.clone(),
                writable: true,
            };
            if !mounts.contains(&mount) {
                mounts.push(mount);
            }
        }
        databases
    }

    fn blocked<'a>(
        &'a self,
        writable: &'a [PathBuf],
        read_only: &'a [PathBuf],
        preserve: &'a [PathBuf],
        runtime_dir: Option<&'a Path>,
    ) -> impl Iterator<Item = &'a CodexSeatLink> {
        let unrecorded = self.unrecorded.iter().map(|(link, _)| link);
        let links = self.links.iter().chain(unrecorded);
        links.filter(move |link| match &link.access {
            CodexLinkAccess::ReadOnly => {
                writable
                    .iter()
                    .chain(preserve)
                    .any(|path| path.starts_with(&link.target))
                    || Path::new("/tmp").starts_with(&link.target)
                    || [Path::new("/dev"), Path::new("/proc")]
                        .into_iter()
                        .chain(runtime_dir)
                        .any(|dir| dir.starts_with(&link.target) || link.target.starts_with(dir))
            }
            CodexLinkAccess::SharedFolder
            | CodexLinkAccess::SharedFile
            | CodexLinkAccess::ExistingGrant
            | CodexLinkAccess::Outside => {
                if link.outside_writable_scope(writable) {
                    return true;
                }
                let protected = |target: &Path| {
                    read_only.iter().any(|path| {
                        target.starts_with(path)
                            || resolved(path).is_some_and(|path| target.starts_with(path))
                    }) || self.links.iter().any(|other| {
                        matches!(other.access, CodexLinkAccess::ReadOnly)
                            && target.starts_with(&other.target)
                    })
                };
                if link.is_database() {
                    confine::sqlite_files(&link.target).any(|path| protected(&path))
                } else {
                    protected(&link.target)
                }
            }
        })
    }

    fn mount_read_only(&self, mounts: &mut Vec<SeatMount>) {
        for link in &self.links {
            if !matches!(link.access, CodexLinkAccess::ReadOnly) {
                continue;
            }
            // By its name: the view repeats each link on the way to the place.
            mounts.push(SeatMount {
                source: link.path.clone(),
                destination: link.path.clone(),
                writable: false,
            });
        }
    }
}

impl CodexSeatLink {
    fn outside_writable_scope(&self, writable: &[PathBuf]) -> bool {
        match self.access {
            CodexLinkAccess::Outside => true,
            CodexLinkAccess::ExistingGrant => {
                !writable.iter().any(|grant| self.target.starts_with(grant))
            }
            CodexLinkAccess::ReadOnly
            | CodexLinkAccess::SharedFolder
            | CodexLinkAccess::SharedFile => false,
        }
    }

    fn is_database(&self) -> bool {
        matches!(self.access, CodexLinkAccess::SharedFile)
            && self
                .target
                .extension()
                .is_some_and(|extension| extension == "sqlite")
    }
}

fn codex_read_only_name(name: &std::ffi::OsStr) -> bool {
    let (settings, _) = settings_file(Harness::Codex);
    let HomeWrites::Whole(code) = Harness::Codex.home_writes() else {
        unreachable!("Codex uses its whole home");
    };
    name == settings || code.iter().any(|entry| name == *entry)
}

/// Whether a start on a Codex home must read the entry `name`.
fn codex_required_name(name: &std::ffi::OsStr) -> bool {
    let others = [
        "skills",
        "auth.json",
        agent_runtime::session::CODEX_SESSIONS,
    ];
    codex_read_only_name(name) || others.iter().any(|entry| name == *entry)
}

fn codex_write_access(
    target: &Path,
    metadata: &std::fs::Metadata,
    known: &[(PathBuf, Harness)],
    source: &Path,
    account: Option<&Path>,
) -> CodexLinkAccess {
    let access = if metadata.is_dir() {
        CodexLinkAccess::SharedFolder
    } else if metadata.is_file() {
        CodexLinkAccess::SharedFile
    } else {
        return CodexLinkAccess::Outside;
    };
    let Some((seat, _)) = known
        .iter()
        .filter(|(seat, kind)| {
            *kind == Harness::Codex && target.starts_with(seat) && target != seat
        })
        .max_by_key(|(seat, _)| seat.components().count())
    else {
        return if known
            .iter()
            .any(|(seat, _)| target.starts_with(seat) || seat.starts_with(target))
        {
            CodexLinkAccess::Outside
        } else {
            CodexLinkAccess::ExistingGrant
        };
    };
    let Some(entry) = target
        .strip_prefix(seat)
        .ok()
        .and_then(|relative| relative.components().next())
    else {
        return CodexLinkAccess::Outside;
    };
    if codex_read_only_name(entry.as_os_str())
        || (seat != source
            && account != Some(seat)
            && ["auth.json", "lane-launch"]
                .iter()
                .any(|name| entry.as_os_str() == *name))
        || known.iter().any(|(other, kind)| {
            (*kind != Harness::Codex && target.starts_with(other))
                || (other != seat && other.starts_with(target))
        })
    {
        return CodexLinkAccess::Outside;
    }
    access
}

/// The variable a variable-named folder is read from, absolute only.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

/// The variable the jarvis package names its password broker's folder by.
const PASSWORD_BROKER_VAR: &str = "JARVIS_OP_DIRECTORY";

/// Where an X server puts its sockets, as agent-runtime's desktop grant
/// binds them.
const X11_SOCKETS: &str = "/tmp/.X11-unix";

/// The user's cache folder: `XDG_CACHE_HOME`, else `~/.cache`.
fn cache_folder(home: Option<&Path>) -> Option<PathBuf> {
    env_dir(CACHE_HOME_VAR).or_else(|| home.map(|h| h.join(".cache")))
}

/// The shared runtime cache the launcher's own runtime calls build into, as
/// `skills/agent-runtime/scripts/lib/key.sh` `agent_runtime_cache` names it:
/// `AGENT_RUNTIME_CACHE`, else `kendex/agent-runtime` under the cache folder.
/// Resolved as [`kendex_cache`] is.
fn shared_runtime_cache(home: Option<&Path>) -> Option<PathBuf> {
    let dir = env_dir(RUNTIME_CACHE_VAR).or_else(|| {
        cache_folder(home).map(|cache| cache.join(KENDEX_CACHE).join(RUNTIME_CACHE_DEFAULT))
    })?;
    Some(crate::archive::resolve(&dir))
}

/// kendex's folder under the cache folder, resolved through its standing
/// part whether or not it stands itself: the grants it is compared with are
/// resolved, so a cache folder that is a link names the folder it leads to.
fn kendex_cache(home: Option<&Path>) -> Option<PathBuf> {
    let dir = cache_folder(home)?.join(KENDEX_CACHE);
    Some(crate::archive::resolve(&dir))
}

/// `ORCH_LANE_WRITABLE`'s folders, as the overseer's settings name them
/// (never the lane's tree, so a lane cannot widen its own grants): each an
/// absolute or `~/` path, bound where it stands. An entry that is relative,
/// the home or a folder holding it, or inside a seat refuses the launch.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch reads which of the setting's folders stand before the window; it writes nothing"
)]
fn lane_writable(
    rule: &LinkRecords,
    setting: Option<&str>,
    home: Option<&Path>,
    seats: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    let mut granted = Vec::new();
    for entry in setting.unwrap_or("").split(':').filter(|e| !e.is_empty()) {
        let path = writable_folder(rule, entry, home, seats)?;
        if std::fs::symlink_metadata(&path).is_ok() && !granted.contains(&path) {
            granted.push(path);
        }
    }
    Ok(granted)
}

/// One further folder a launch may write, where it stands: an absolute or
/// `~/` path that is neither the home, a folder holding it, nor inside a
/// seat.
fn writable_folder(
    rule: &LinkRecords,
    entry: &str,
    home: Option<&Path>,
    seats: &[PathBuf],
) -> Result<PathBuf> {
    let home = home.map(|h| resolved(h).unwrap_or_else(|| h.to_path_buf()));
    let fix = "name another folder in the launch or in ORCH_LANE_WRITABLE";
    let refuse = |key: &'static str| refused(key, &[("entry", entry), ("fix", fix)]);
    let path = match (entry.strip_prefix("~/"), &home) {
        (Some(rest), Some(home)) => home.join(rest),
        (None, _) if Path::new(entry).is_absolute() => PathBuf::from(entry),
        (Some(_), None) | (None, _) => return Err(refuse("lane-writable-relative")),
    };
    let path = rule.follow(&path)?.place;
    if home.as_deref().is_some_and(|home| home.starts_with(&path)) {
        return Err(refuse("lane-writable-home"));
    }
    if let Some(seat) = seats.iter().find(|seat| path.starts_with(seat)) {
        let seat = seat.display().to_string();
        let fields = [("entry", entry), ("seat", &seat), ("fix", fix)];
        return Err(refused("lane-writable-seat", &fields));
    }
    Ok(path)
}

fn readable_paths(
    setting: Option<&str>,
    home: Option<&Path>,
    seats: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    let home = home.map(crate::archive::resolve);
    let mut paths = Vec::new();
    let key = ("key", crate::settings::LANE_READABLE_KEY);
    for entry in setting
        .unwrap_or("")
        .split(':')
        .filter(|entry| !entry.is_empty())
    {
        let path = match (entry.strip_prefix("~/"), &home) {
            (Some(relative), Some(home)) => home.join(relative),
            (None, _) if Path::new(entry).is_absolute() => PathBuf::from(entry),
            _ => return Err(refused("lane-readable-relative", &[("entry", entry), key])),
        };
        let real = path.canonicalize().map_err(|error| {
            agent_runtime::Error::io("resolve ORCH_LANE_READABLE input", &path, error)
        })?;
        if home.as_ref().is_some_and(|home| home.starts_with(&real)) {
            return Err(refused(
                "lane-readable-home",
                &[("path", &path.display().to_string()), key],
            ));
        }
        if let Some(seat) = seats.iter().find(|seat| paths_overlap(seat, &real)) {
            return Err(refused(
                "lane-readable-seat",
                &[
                    ("path", &path.display().to_string()),
                    ("seat", &seat.display().to_string()),
                    key,
                ],
            ));
        }
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// A spelling the launch may need and the real directory it can inspect.
struct ToolDir {
    name: PathBuf,
    real: PathBuf,
}

impl ToolDir {
    fn open(name: PathBuf) -> Option<Self> {
        let real = resolved(&name)?;
        real.metadata()
            .ok()?
            .is_dir()
            .then_some(Self { name, real })
    }

    /// Manager interior directories must stand in the installation. A link
    /// at an install root is fine, but a link at lib or a version cannot
    /// name another part of the manager (or a folder elsewhere) as its payload.
    fn subdir(&self, relative: impl AsRef<Path>) -> Option<Self> {
        let relative = relative.as_ref();
        let dir = Self::open(self.name.join(relative))?;
        (dir.real == self.real.join(relative)).then_some(dir)
    }

    fn entries(&self) -> impl Iterator<Item = std::ffi::OsString> {
        std::fs::read_dir(&self.real)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
    }

    /// '*' visits one level of the manager's version or tool-name directory.
    fn prefixes(&self, layout: &str) -> Vec<Self> {
        let mut dirs = vec![Self {
            name: self.name.clone(),
            real: self.real.clone(),
        }];
        for part in layout.split('/') {
            dirs = dirs
                .iter()
                .flat_map(|dir| {
                    if part == "*" {
                        dir.entries()
                            .filter(|name| name.to_str().is_some_and(|name| !name.starts_with('.')))
                            .filter_map(|name| dir.subdir(name))
                            .collect::<Vec<_>>()
                    } else {
                        dir.subdir(part).into_iter().collect()
                    }
                })
                .collect();
        }
        dirs
    }
}

fn system_program(path: &Path) -> bool {
    ["/usr", "/opt", "/nix", "/bin", "/sbin"]
        .iter()
        .any(|root| path.starts_with(root))
}

#[derive(Default)]
pub(super) struct SelectedProgram {
    pub program: PathBuf,
    pub version: String,
    pub skipped: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
enum ProgramSource<'a> {
    Path,
    Selected(&'a Path),
    Configured(&'a Path),
}

struct ProgramSearch<'a> {
    home: &'a Path,
    path: &'a str,
    runtime: Option<&'a Path>,
    accounts: &'a [PathBuf],
    /// Physical checkout and write paths, where a worker can replace a
    /// program before the controller would run it outside confinement.
    protected: &'a [PathBuf],
}

impl ProgramSearch<'_> {
    /// The program that starts, with each one tried in `tried`, the one a
    /// manager names for its link included, and the last one whose run failed
    /// and proves nothing of this computer.
    fn select(
        &self,
        harness: Harness,
        source: ProgramSource<'_>,
        tried: &mut (Vec<PathBuf>, Option<PathBuf>),
        readable: &mut Vec<PathBuf>,
    ) -> Result<SelectedProgram> {
        let candidates = match source {
            ProgramSource::Path => std::env::split_paths(self.path)
                .map(|dir| dir.join(harness.binary()))
                .filter(|path| {
                    !std::fs::symlink_metadata(path)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                })
                .collect::<Vec<_>>(),
            ProgramSource::Selected(path) | ProgramSource::Configured(path) => {
                vec![path.to_path_buf()]
            }
        };
        let mut skipped = Vec::new();
        let mut details = Vec::new();
        for entry in candidates {
            let count = readable.len();
            tried.0.push(entry.clone());
            match self.version(harness, &entry, source, tried, readable) {
                Ok((program, version)) => {
                    return Ok(SelectedProgram {
                        program,
                        version,
                        skipped,
                    });
                }
                Err(detail) => {
                    readable.truncate(count);
                    details.push(format!("{}: {detail}", entry.display()));
                    skipped.push(entry);
                }
            }
        }
        let binary = harness.binary();
        let detail = if details.is_empty() {
            "no executable on PATH".to_owned()
        } else {
            details.join("\n")
        };
        let program = skipped
            .first()
            .and_then(|path| path.to_str())
            .unwrap_or(binary);
        Err(refused(
            agent_runtime::launch::HARNESS_BINARY_UNAVAILABLE_IN_VIEW,
            &[
                ("program", program),
                ("detail", &detail),
                ("setting", agent_runtime::settings::HARNESS_BINARIES_KEY),
                ("value", &format!("{binary}=/absolute/path/to/{binary}")),
            ],
        ))
    }

    fn version(
        &self,
        harness: Harness,
        entry: &Path,
        source: ProgramSource<'_>,
        (tried, unproved): &mut (Vec<PathBuf>, Option<PathBuf>),
        readable: &mut Vec<PathBuf>,
    ) -> std::result::Result<(PathBuf, String), String> {
        if !entry.is_absolute() {
            return Err("the PATH entry is relative".to_owned());
        }
        let real = entry.canonicalize().map_err(|error| error.to_string())?;
        if let Some(cause) = crate::ready::executable(&real) {
            return Err(cause.to_owned());
        }
        if self
            .accounts
            .iter()
            .any(|root| paths_overlap(root, &real) || paths_overlap(root, entry))
        {
            return Err("program overlaps an account seat".to_owned());
        }
        let program = if matches!(source, ProgramSource::Configured(_)) {
            super::launch::program_inputs(entry, readable).map_err(|error| error.to_string())?;
            entry.to_path_buf()
        } else if matches!(source, ProgramSource::Selected(_)) {
            // A resolved mise payload may sit outside PATH. The ordinary
            // tool scan already supplied the known package inputs.
            readable.push(entry.to_path_buf());
            entry.to_path_buf()
        } else if real.file_name().is_some_and(|name| name == "mise") {
            let trusted = |path: &Path| self.protected.iter().all(|root| !path.starts_with(root));
            if !trusted(&real) || !trusted(&crate::archive::resolve(self.home)) {
                return Err("mise executable overlaps a worker write path".to_owned());
            }
            // Its data and settings folders decide which program it names.
            tried.extend(["mise", ".mise"].map(|name| self.home.join(name)));
            for (own, base, default) in [
                ("MISE_DATA_DIR", "XDG_DATA_HOME", ".local/share"),
                ("MISE_CONFIG_DIR", CONFIG_HOME_VAR, ".config"),
            ] {
                let base = || env_dir(base).unwrap_or_else(|| self.home.join(default));
                tried.push(env_dir(own).unwrap_or_else(|| base().join("mise")));
            }
            let named = Operation::resolve_mise_program(&real, self.home, harness)
                .inspect_err(|_| *unproved = Some(entry.to_path_buf()))?;
            tried.push(named.clone());
            let program = named.canonicalize().map_err(|error| error.to_string())?;
            if !trusted(&program)
                || !tool_path(self.home, self.runtime, self.accounts, &program)
                || crate::ready::executable(&program).is_some()
            {
                return Err(format!(
                    "mise returned an unavailable program {}",
                    program.display()
                ));
            }
            readable.push(program.clone());
            program
        } else {
            entry.to_path_buf()
        };
        let version = Operation::confined_program_version(
            self.home,
            self.runtime,
            self.path.as_ref(),
            readable,
            &program,
        )
        .inspect_err(|said| {
            // The program, or what starts it, is missing in the view.
            let named = said.starts_with("sh: ") && said.contains(&*program.to_string_lossy());
            let hidden = (named && said.ends_with("not found"))
                || said.ends_with(": No such file or directory")
                    && (said.starts_with("bwrap: execvp ") || !said.starts_with("bwrap"));
            if !hidden && !no_namespaces(said, Path::new(NAMESPACE_LIMITS)) {
                *unproved = Some(entry.to_path_buf());
            }
        })?;
        Ok((program, version))
    }
}

/// What a worker reads of the user's folders beside its tools and seats: the
/// shared runtime cache, the Rust toolchains, Fleet's harness folder and the
/// shared skills.
fn home_reads(
    home: Option<&Path>,
    shared_cache: Option<&Path>,
    readable: &mut Vec<PathBuf>,
) -> Result<()> {
    if let Some(cache) = shared_cache
        && launch_input(cache)?.is_some_and(|meta| meta.is_dir())
    {
        readable.push(cache.to_path_buf());
    }
    if let Some(home) = home {
        let rustup = env_dir("RUSTUP_HOME").unwrap_or_else(|| home.join(".rustup"));
        if rustup
            .try_exists()
            .map_err(|e| seat_read_failed(&rustup, e))?
        {
            readable.push(rustup);
        }
        let fleet_harness = home.join(".fleet/harness");
        if launch_input(&fleet_harness)?.is_some_and(|meta| meta.is_dir()) {
            readable.push(fleet_harness);
        }
    }
    // Codex, Copilot and Pi load the user's shared skills themselves, and a
    // user's instructions can name one in any harness. Copilot splits its
    // variable at commas and reads a leading `~` as the home folder
    // (`copilot help environment`, 1.0.129).
    let named = std::env::var_os("COPILOT_SKILLS_DIRS").unwrap_or_default();
    let named = named.to_string_lossy();
    let named =
        named
            .split(',')
            .map(str::trim)
            .map(|entry| match (entry.strip_prefix("~/"), home) {
                (Some(relative), Some(home)) => home.join(relative),
                _ => PathBuf::from(entry),
            });
    let shared = home.map(|home| home.join(".agents/skills"));
    for path in shared.into_iter().chain(named) {
        if launch_input(&path)?.is_some_and(|meta| meta.is_dir()) {
            readable.push(path);
        }
    }
    Ok(())
}

fn launch_tools(
    settings: &Settings,
    worktree_cli: Option<&Path>,
    readable: &mut Vec<PathBuf>,
) -> Result<()> {
    use super::launch::{program_inputs, worktree_inputs};

    for helper in [&settings.agent_runtime, &settings.lane_mail_cli] {
        if launch_input(helper)?.is_some_and(|meta| meta.is_file()) {
            program_inputs(helper, readable)?;
        }
    }
    for name in [
        "cargo", "rustc", "rustup", "node", "npm", "npx", "corepack", "gh", "kendex",
    ] {
        if let Some(tool) = crate::ready::on_path(name) {
            program_inputs(&tool, readable)?;
        }
    }
    if let Some(cli) = worktree_cli {
        worktree_inputs(cli, readable)?;
        for (_, runtime) in crate::settings::worktree_env() {
            // Guarded reuse asks this exact runtime about live work.
            program_inputs(Path::new(runtime), readable)?;
        }
    }
    Ok(())
}

/// Linux Copilot needs the capability reading before the launch intent.
/// Use the same tool projection, then read help only on the selected file.
/// The refusal beside the program stands where the program chosen tells
/// nothing of this computer: a reading without the needed options then refuses
/// by it. A folder of another account or of the controller is not this lane's.
pub(crate) fn copilot_program(
    settings: &Settings,
    request: &crate::ops::LaunchLane,
) -> Result<(PathBuf, Option<crate::error::Error>)> {
    super::relaunch::check_launch(settings, request)?;
    let named = request.account.as_deref().map(PathBuf::from);
    let seat = named.or_else(|| crate::watch::lanes::copilot_home(settings));
    let account = seat.as_deref();
    let mut writes = configured_writable(settings)?;
    writes.extend(checkout_writes(request));
    writes.extend(account.map(crate::archive::resolve));
    let items = crate::state::items_dir(&settings.state_dir);
    let usage = settings.account_state.get()?.join("usage");
    writes.extend([items, usage].map(|path| crate::archive::resolve(&path)));
    let view = tool_view(settings, Harness::Copilot, account, &writes, None)?;
    check_wrapper(false, &writes)?;
    let unconfined = of_computer(refused(COPILOT_UNREAD, &[]), view.doubt.as_ref()).err();
    Ok((view.selected?.program, unconfined))
}

/// What some lane of `request`'s launch writes, the controller's own checkout
/// included.
pub(super) fn worker_writes(
    settings: &Settings,
    request: &crate::ops::LaunchLane,
) -> Result<Vec<PathBuf>> {
    let mut writes = writable_beside_checkout(settings, true)?;
    writes.extend(checkout_writes(request));
    writes.extend(
        request
            .account
            .as_deref()
            .map(Path::new)
            .map(crate::archive::resolve),
    );
    writes.push(crate::archive::resolve(&settings.roots.project));
    Ok(writes)
}

/// The checkout a launch's lane writes, and that checkout's shared Git store.
fn checkout_writes(request: &crate::ops::LaunchLane) -> Vec<PathBuf> {
    let mail_root = Path::new(&request.mail_root);
    let mut writes = vec![crate::archive::resolve(mail_root)];
    if let Ok(checkout) = crate::marker::registered(mail_root, None) {
        writes.push(checkout.common);
    }
    writes
}

/// What a launch knows of its tools before its grants: the paths its
/// programs need and the harness program that starts among them.
struct ToolView {
    readable: Vec<PathBuf>,
    selected: Result<SelectedProgram>,
    npm_package: Option<PathBuf>,
    /// Why the choice of the program, and its answer, prove nothing.
    doubt: Option<Doubt>,
}

/// The tools of a `harness` worker on `account` that can write the folders
/// `writes`. A Copilot program there is refused: the controller runs its
/// help outside the wrapper.
fn tool_view(
    settings: &Settings,
    harness: Harness,
    account: Option<&Path>,
    writes: &[PathBuf],
    task: Option<&TaskReserved<'_>>,
) -> Result<ToolView> {
    let home = settings
        .home
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| refused("grant-home", &[]))?;
    let path = std::env::var("PATH").map_err(|_| refused("harness-path-unread", &[]))?;
    let runtime = env_dir(RUNTIME_DIR_VAR);
    let mut accounts = writable_beside_checkout(settings, false)?;
    accounts.extend(account.map(Path::to_path_buf));
    accounts.extend([".claude", ".codex", ".copilot", ".pi"].map(|name| home.join(name)));
    let inherited = settings.inherited();
    accounts.extend(
        [inherited.copilot_home, inherited.pi_root]
            .into_iter()
            .flatten()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    );
    accounts.extend(controller_sign_ins(kendex_cache(Some(home)).as_deref()));
    accounts = accounts
        .iter()
        .map(|path| crate::archive::resolve(path))
        .collect();
    let mut protected = writable_beside_checkout(settings, true)?;
    protected.extend(accounts.iter().cloned());
    protected.extend(accounts.iter().flat_map(|seat| {
        [COPILOT_SESSION_STATE, CLAUDE_PROJECTS]
            .map(|name| seat.join(name))
            .iter()
            .filter_map(|path| resolved(path))
            .collect::<Vec<_>>()
    }));
    protected.extend_from_slice(writes);
    if task.is_none() {
        protected.push(crate::archive::resolve(&settings.roots.project));
    }
    let configured = settings
        .engine
        .harness_binaries
        .get()?
        .get(&harness)
        .cloned();
    let mut readable = readable_paths(settings.lane_readable.as_deref(), Some(home), &accounts)?;
    if let Some(task) = task {
        for entry in &readable {
            task.hidden(entry)?;
        }
    }
    let (_, npm_package) = tool_reads(
        home,
        runtime.as_deref(),
        &accounts,
        configured.is_none().then_some(harness),
        &path,
        &mut readable,
    );
    launch_tools(settings, None, &mut readable)?;
    let mut tried = (Vec::new(), None);
    // A worker's configured Copilot, and one on a computer without the
    // wrapper, is read by its help alone.
    let wrapper = crate::ready::on_path(confine::WRAPPER).is_some();
    let selected = if task.is_some() || (configured.is_none() && wrapper) {
        let source = configured
            .as_deref()
            .map_or(ProgramSource::Path, ProgramSource::Configured);
        ProgramSearch {
            home,
            path: &path,
            runtime: runtime.as_deref(),
            accounts: &accounts,
            protected: &protected,
        }
        .select(harness, source, &mut tried, &mut readable)
    } else {
        let binary = harness.binary();
        let absent = [("program", binary), ("cause", "executable-missing")];
        let program = configured.or_else(|| crate::ready::on_path(binary));
        tried.0.extend(program.clone());
        let found = program.ok_or_else(|| refused(COPILOT_UNREAD, &absent));
        found.map(|program| SelectedProgram {
            program,
            ..SelectedProgram::default()
        })
    };
    let in_writes = |path: &PathBuf| writable_place(path, writes);
    let folders: Vec<_> = std::env::split_paths(&path).collect();
    let stands = |dir: &&PathBuf| !matches!(launch_input(dir), Ok(None));
    let over = |place: &PathBuf| protected.iter().any(|root| paths_overlap(root, place));
    let (tried, unproved) = tried;
    let ran = tried
        .iter()
        .find_map(|path| Some((lookup(path).into_iter().find(over)?, KEEP_OUT)))
        .or_else(|| folders.iter().filter(stands).find_map(in_writes));
    // The controller runs Copilot's help outside the wrapper.
    if harness == Harness::Copilot {
        of_computer(refused(COPILOT_UNREAD, &[]), ran.as_ref())?;
    }
    // A folder of `PATH` that no longer stands can have held what started. The
    // controller's helpers stand in its checkout and take no part.
    let helpers = [&settings.agent_runtime, &settings.lane_mail_cli];
    let inputs = readable.iter().filter(|path| !helpers.contains(path));
    let writable = ran.or_else(|| folders.iter().chain(inputs).find_map(in_writes));
    let again = |program| (program, "launch again, and repair it if it fails again");
    Ok(ToolView {
        readable,
        selected,
        npm_package,
        doubt: writable.or(unproved.map(again)),
    })
}

fn controller_sign_ins(app_cache: Option<&Path>) -> Vec<PathBuf> {
    app_cache
        .into_iter()
        .flat_map(|cache| ["pi-sign-in", "linear-oauth"].map(|name| cache.join(name)))
        .chain(confine::pi_sign_in_path())
        .chain(std::iter::once({
            let tmp = PathBuf::from(
                std::env::var_os("TMPDIR")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "/tmp".into()),
            );
            // Bash's UID in linear_private_paths is the real UID, the first field.
            let uid = std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|status| {
                    status
                        .lines()
                        .find_map(|line| line.strip_prefix("Uid:"))?
                        .split_whitespace()
                        .next()?
                        .parse::<u32>()
                        .ok()
                });
            match uid {
                Some(uid) => tmp.join(format!("kendex-linear-oauth-{uid}")),
                // If the UID is unreadable, keep the containing directory private.
                None => tmp,
            }
        }))
        .map(|path| crate::archive::resolve(&path))
        .collect()
}

fn tool_path(home: &Path, runtime: Option<&Path>, accounts: &[PathBuf], name: &Path) -> bool {
    name.is_absolute()
        && name
            .to_str()
            .is_some_and(|name| !name.contains(['\r', '\n']))
        && !name.components().any(|part| part == Component::ParentDir)
        && (!confine::reserved_local_path(name) || system_program(name))
        && !home.starts_with(name)
        && !runtime
            .into_iter()
            .chain(accounts.iter().map(PathBuf::as_path))
            .any(|protected| paths_overlap(protected, name))
}

// Executable mode alone does not distinguish a program on filesystems
// that synthesize permissions. Accept native executables and interpreter
// scripts without loading any file's text as configuration.
#[allow(
    clippy::disallowed_methods,
    reason = "read just the format marker of a checked executable candidate before granting it"
)]
fn tool_program(path: &Path, scripts: bool) -> bool {
    use std::io::Read as _;

    let mut magic = [0; 4];
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
        && std::fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut magic))
            .is_ok()
        && (&magic == b"\x7fELF" || (scripts && magic.starts_with(b"#!")))
}

/// PATH names individual programs. Managers add only recognized parts of
/// their installed payloads, independently of whether the launcher uses them.
fn tool_reads(
    home: &Path,
    runtime: Option<&Path>,
    accounts: &[PathBuf],
    path_harness: Option<Harness>,
    path: &str,
    readable: &mut Vec<PathBuf>,
) -> (Vec<PathBuf>, Option<PathBuf>) {
    let Some(physical_home) = resolved(home) else {
        return (Vec::new(), None);
    };
    let physical_runtime = runtime.and_then(resolved);
    let permitted = |name: &Path| {
        tool_path(home, runtime, accounts, name)
            && tool_path(&physical_home, physical_runtime.as_deref(), accounts, name)
    };
    let checked = |dir: &ToolDir| permitted(&dir.name) && permitted(&dir.real);
    let mut managers = Vec::new();
    let mut bins = BTreeMap::new();
    let mut libraries = BTreeSet::new();
    let mut installs = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    let mut programs = BTreeMap::new();
    for layout in TOOL_LAYOUTS {
        let name = if layout.root.starts_with('/') {
            // Linuxbrew names a non-default prefix through its shellenv.
            env_dir("HOMEBREW_PREFIX").unwrap_or_else(|| PathBuf::from(layout.root))
        } else {
            home.join(layout.root)
        };
        let Some(root) = ToolDir::open(name).filter(&checked) else {
            continue;
        };
        if layout.root == ".local/share/pnpm" {
            for program in ["pnpm", "pnpx"] {
                programs.insert(root.name.join(program), root.real.clone());
            }
        }
        for bin in layout.programs.iter().filter_map(|name| root.subdir(name)) {
            if checked(&bin) {
                bins.insert(bin.name, bin.real);
            }
        }
        for prefix in layout
            .prefixes
            .iter()
            .flat_map(|layout| root.prefixes(layout))
        {
            installs.insert(prefix.real.clone());
            for bin in ["bin", "sbin", "libexec"]
                .into_iter()
                .filter_map(|name| prefix.subdir(name))
                .filter(&checked)
            {
                bins.insert(bin.name, bin.real);
            }
            for lib in ["lib", "lib64", "node_modules"]
                .into_iter()
                .filter_map(|name| ToolDir::open(prefix.name.join(name)))
                .filter(&checked)
            {
                if lib.real == prefix.real.join(lib.name.file_name().unwrap())
                    || (lib.name.ends_with("lib64")
                        && lib.real == prefix.real.join("lib")
                        && libraries.contains(&lib.real))
                {
                    libraries.insert(lib.real);
                    inputs.insert(lib.name);
                }
            }
            // A virtualenv's interpreter locates its libraries through this
            // descriptor. The file must stand in the projected prefix itself.
            let name = prefix.name.join("pyvenv.cfg");
            let real = prefix.real.join("pyvenv.cfg");
            if permitted(&name)
                && permitted(&real)
                && resolved(&name).as_ref() == Some(&real)
                && real.metadata().is_ok_and(|meta| meta.is_file())
            {
                inputs.insert(name);
            }
        }
        managers.push(root);
    }
    let mut skipped = Vec::new();
    let mut native_path = Vec::new();
    for name in std::env::split_paths(path)
        .filter(|path| permitted(path) && !confine::reserved_local_path(path))
    {
        let Some(dir) = ToolDir::open(name).filter(&checked) else {
            continue;
        };
        if system_program(&dir.real)
            && matches!(
                dir.real.file_name().and_then(|name| name.to_str()),
                Some("bin" | "sbin")
            )
        {
            // The contents are already in the system view. Keep the alias.
            inputs.insert(dir.name);
        } else if bins.values().any(|real| *real == dir.real)
            || !managers
                .iter()
                .any(|root| dir.name.starts_with(&root.name) || dir.real.starts_with(&root.real))
        {
            bins.insert(dir.name, dir.real);
        } else {
            native_path.push(dir);
        }
    }
    let program_dirs = bins.values().map(PathBuf::as_path).collect::<BTreeSet<_>>();
    for (name, real) in &bins {
        let dir = ToolDir {
            name: name.clone(),
            real: real.clone(),
        };
        for file in dir
            .entries()
            .filter(|name| name.to_str().is_some_and(|name| !name.starts_with('.')))
        {
            programs.insert(dir.name.join(file), dir.real.clone());
        }
    }
    let claude_versions = physical_home.join(".local/share/claude/versions");
    let npm = match path_harness {
        Some(Harness::Codex) => Some(("codex", "@openai/codex", "bin/codex.js")),
        Some(Harness::Copilot) => Some(("copilot", "@github/copilot", "npm-loader.js")),
        Some(Harness::Pi) => Some((
            "pi",
            "@earendil-works/pi-coding-agent",
            "dist/bundle/cli.js",
        )),
        Some(Harness::Claude) | None => None,
    }
    .map(|(binary, package, entry)| {
        (
            binary,
            physical_home.join(".local/lib/node_modules").join(package),
            entry,
        )
    });
    let mut npm_package = None;
    for (name, dir) in programs {
        let Some(real) = resolved(&name).filter(|real| permitted(&name) && permitted(real)) else {
            continue;
        };
        // Native Claude and global npm packages install their launcher
        // outside the directory that holds its payload.
        if path_harness == Some(Harness::Claude)
            && name.ends_with("claude")
            && real.parent() == Some(claude_versions.as_path())
            && tool_program(&real, false)
        {
            inputs.insert(name);
            continue;
        }
        if let Some((binary, package, entry)) = &npm
            && name.ends_with(binary)
            && real == package.join(entry)
            && permitted(package)
            && package
                .join("package.json")
                .metadata()
                .is_ok_and(|entry| entry.is_file())
            && tool_program(&real, true)
        {
            inputs.insert(package.clone());
            npm_package = Some(package.clone());
            inputs.insert(name);
            continue;
        }
        if (system_program(&real)
            || real
                .parent()
                .is_some_and(|parent| parent == dir || program_dirs.contains(parent))
            || libraries.iter().any(|lib| real.starts_with(lib)))
            && tool_program(&real, true)
        {
            inputs.insert(name);
        }
    }
    for dir in native_path {
        // A mixed manager directory may hold an executable sign-in script.
        // Outside its established program layouts, admit native files in
        // installed payloads only.
        let Some(install) = dir.real.ancestors().find(|path| installs.contains(*path)) else {
            skipped.push(dir.name);
            continue;
        };
        let mut admitted = false;
        for file in dir
            .entries()
            .filter(|name| name.to_str().is_some_and(|name| !name.starts_with('.')))
        {
            let name = dir.name.join(file);
            let Some(real) = resolved(&name).filter(|real| permitted(&name) && permitted(real))
            else {
                continue;
            };
            if (system_program(&real)
                || real.parent() == Some(dir.real.as_path())
                || real.starts_with(install)
                || program_dirs.iter().any(|path| real.parent() == Some(*path))
                || libraries.iter().any(|lib| real.starts_with(lib)))
                && tool_program(&real, false)
            {
                inputs.insert(name);
                admitted = true;
            }
        }
        if !admitted {
            skipped.push(dir.name);
        }
    }
    // Keep the names with links as well as their targets. LocalView binds
    // the physical input and recreates a link only for the named path.
    inputs.retain(|path| !readable.contains(path));
    readable.extend(inputs);
    (skipped, npm_package)
}

/// Whether Fleet's renewer keeps a token for the checkout this command runs
/// in, as a start of a lane whose record names no repository reads it.
pub(crate) fn check_worker_token(settings: &Settings) -> Result<()> {
    let repo = crate::repo::of_lane(None, &settings.roots.project)
        .map_err(|unread| refused("repo-unresolved", &[("cause", &unread.to_string())]))?;
    fleet_token_directory(&repo, env_dir(RUNTIME_DIR_VAR).as_deref()).map(drop)
}

/// The repository ([`crate::repo::of_lane`]) whose token a lane is handed.
/// It is never read from the lane's checkout `checkout`, whose
/// git configuration the lane can write. Where the record names none and
/// that checkout's origin names another GitHub repository than the fleet's
/// checkout's origin, the launch refuses `repo-unresolved` naming both, so
/// the lane's own configuration can make its launch refuse but never pick a
/// token. A recorded repository picks the token alone, compared with no
/// origin: the record holds GitHub's name for it, which a clone's origin
/// differs from after a rename or in a fork's clone.
fn lane_repository(
    item: &str,
    lane: &Lane,
    settings: &Settings,
    checkout: &Path,
) -> Result<String> {
    let project = &settings.roots.project;
    let unresolved = |fields: &[(&str, &str)]| refused("repo-unresolved", fields);
    let recorded = lane.repo.as_deref().filter(|r| !r.is_empty());
    let repo = crate::repo::of_lane(recorded, project)
        .map_err(|unread| unresolved(&[("item", item), ("cause", &unread.to_string())]))?;
    if recorded.is_none() {
        let resolver = crate::repo::resolver(project);
        let unread_at = |path: &Path, unread: crate::repo::Unread| {
            unresolved(&[
                ("item", item),
                ("repo", &repo),
                ("path", &path.display().to_string()),
                ("cause", "checkout-unread"),
                ("error", &unread.to_string()),
            ])
        };
        match crate::repo::origin(&resolver, checkout) {
            Ok(named) => {
                // The fleet's checkout's origin by the same offline read:
                // `repo` is `gh repo view`'s answer, which follows a rename
                // and prefers an upstream remote, so it can differ from an
                // origin the lane never changed.
                let expected = match crate::repo::origin(&resolver, project) {
                    Ok(origin) => Some(origin),
                    Err(crate::repo::Unread::Unresolved) => None,
                    Err(unread) => return Err(unread_at(project, unread)),
                };
                // GitHub reads a repository's name without case.
                if !expected.is_some_and(|expected| expected.eq_ignore_ascii_case(&named)) {
                    return Err(unresolved(&[
                        ("item", item),
                        ("repo", &repo),
                        ("checkout_repo", &named),
                        ("cause", "checkout-names-another"),
                    ]));
                }
            }
            Err(crate::repo::Unread::Unresolved) => {}
            Err(unread) => return Err(unread_at(checkout, unread)),
        }
    }
    Ok(repo)
}

/// The directory holding the one-repository token Fleet's renewer keeps for
/// `repo` under the runtime folder. The line reads the file's text as
/// `GH_TOKEN` when it runs, outside the wrapper; inside, the runtime folder
/// is hidden. The read-only directory bind lets GitHub commands see Fleet's
/// atomic replacement of the token file.
/// Where none stands the launch refuses `lane-gh-token-missing` with its
/// `cause`, and the lane is never handed the operator's own login in its
/// place.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch opens the lane's repository token file to prove it stands before the window; it reads none of its text"
)]
fn fleet_token_directory(repo: &str, runtime_dir: Option<&Path>) -> Result<PathBuf> {
    let missing = |fields: &[(&str, &str)]| refused("lane-gh-token-missing", fields);
    let Some(dir) = runtime_dir else {
        return Err(missing(&[("repo", repo), ("cause", "no-runtime-dir")]));
    };
    let directory = dir.join(FLEET_TOKENS).join(repo);
    let path = directory.join(FLEET_TOKEN_FILE);
    let shown = path.display().to_string();
    let at = |cause: &str| missing(&[("repo", repo), ("path", &shown), ("cause", cause)]);
    let unreadable = |e: std::io::Error| {
        missing(&[
            ("repo", repo),
            ("path", &shown),
            ("cause", "unreadable"),
            ("error", &e.to_string()),
        ])
    };
    let meta = std::fs::File::open(&path)
        .and_then(|file| file.metadata())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                at("absent")
            } else {
                unreadable(e)
            }
        })?;
    if !meta.is_file() {
        return Err(at("not-a-file"));
    }
    if meta.len() == 0 {
        return Err(at("empty"));
    }
    // Following a directory link could project a different Fleet export.
    let fleet = dir.canonicalize().map_err(unreadable)?.join(FLEET_TOKENS);
    let expected = fleet.join(repo);
    if expected.parent().and_then(Path::parent) != Some(fleet.as_path())
        || directory.canonicalize().map_err(unreadable)? != expected
    {
        return Err(at("linked-directory"));
    }
    Ok(expected)
}

impl Granted {
    pub fn view_path(&self) -> Option<PathBuf> {
        (self.answer == Answer::Confined).then(|| self.grants.file.with_file_name(SEAT_VIEWS))
    }

    pub fn user_settings_env(&self) -> Option<(String, String)> {
        self.user_settings.env()
    }

    pub fn pi_extension(&self) -> Option<&Path> {
        self.pi_view.as_ref()?.extension.as_deref()
    }

    pub fn clears_claude_project_name(&self) -> bool {
        self.pi_claude_transcript.is_some()
    }

    /// The launch environment for the granted paths, including Claude's
    /// project key and the explicit config path an implicit view needs.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<_> = [
            (PI_BRIDGE_VAR, self.pi_bridge.as_ref()),
            (RUNTIME_CACHE_VAR, self.own_cache.as_ref()),
            (
                Harness::Claude.home_var(),
                self.implicit_claude_home.as_ref(),
            ),
        ]
        .into_iter()
        .chain(self.own_caches.iter().map(|(var, dir)| (*var, Some(dir))))
        .filter_map(|(name, dir)| dir.map(|dir| (name.to_owned(), dir.display().to_string())))
        .collect();
        if let Some(key) = &self.claude_key {
            env.push((CLAUDE_PROJECT_NAME_VAR.to_owned(), key.clone()));
        }
        // `of` names a token only where the lane confines, beside the
        // read-only bind of its folder.
        if let Some(token) = &self.grants.gh_token {
            env.push((
                LANE_GH_TOKEN_FILE_VAR.to_owned(),
                token.display().to_string(),
            ));
        }
        // The start line completes the pane's own `PATH` behind the reader,
        // for the view alone.
        env.extend(
            self.gh_reader
                .iter()
                .map(|folder| ("PATH".to_owned(), format!("{}:$PATH", folder.display()))),
        );
        env.extend(self.lane_settings.iter().find_map(LaneSettings::linear_env));
        env
    }

    /// What the launch record says of the grants: the answer, the seats it
    /// runs on, the display, whether a token was handed, and the Pi
    /// bridge's folder.
    pub fn record(&self, user_binds: &[SettingsBind]) -> Result<Value> {
        let mut record = json!({
            "confinement": self.answer,
            "seats": self.grants.seats,
            "desktop": self.grants.desktop,
            "kvm": self.grants.kvm,
        });
        if self.grants.gh_token.is_some() {
            record["gh_token"] = json!("handed");
        }
        if let Some(network) = &self.grants.network {
            record["network"] = json!({"state": "closed", "port": network.port});
        }
        if let Some(dir) = &self.pi_bridge {
            record["pi_bridge_dir"] = json!(dir);
        }
        if let Some(PiClaudeTranscript::Skipped { path, cause }) = &self.pi_claude_transcript {
            record["pi_claude_transcript_skipped"] = json!({
                "path": path.display().to_string(),
                "cause": cause,
            });
        }
        if !self.lane_writable.is_empty() {
            record["lane_writable"] = json!(self.lane_writable);
        }
        if !self.lane_readable.is_empty() {
            record["lane_readable"] = json!(self.lane_readable);
        }
        if !self.tool_reads_skipped.is_empty() {
            record["tool_reads_skipped"] = json!(self.tool_reads_skipped);
        }
        if let Some(path) = &self.codex_project_hooks_skipped {
            record["codex_project_hooks_skipped"] = json!(path);
        }
        if !self.account_links_skipped.is_empty() {
            record["account_links_skipped"] = json!(self.account_links_skipped);
        }
        if !self.lane_settings.is_empty() || !user_binds.is_empty() {
            record[PRIVATE_SETTINGS_BINDS] = settings_binds(&self.lane_settings, user_binds);
        }
        if !self.credential_views.is_empty() {
            let views = self
                .credential_views
                .iter()
                .map(|(seat, backing)| {
                    ClaudeCredentialView::open(seat, backing).map(|(view, _)| view)
                })
                .collect::<Result<Vec<_>>>()?;
            record[CLAUDE_CREDENTIAL_VIEWS] = serde_json::to_value(views)?;
        }
        Ok(record)
    }

    /// Record the links of each folder a worker of this start can write,
    /// before it runs, and name the ones a first record trusts that lead out
    /// of their folder. The launch writes the links of its own folder and of
    /// a private Codex home.
    #[allow(
        clippy::print_stderr,
        reason = "the launch names the links it trusts and the ones it leaves out"
    )]
    fn record_links(&self) -> Result<()> {
        let own = self.grants.file.parent().expect("grants stand in a folder");
        let launcher = self.grants.launcher.as_ref().expect("a confined start");
        let mounts = self
            .grants
            .seat_mounts
            .iter()
            .filter(|mount| mount.writable);
        // A Codex account's private homes close around the start's own one.
        let closed = |folder: &&PathBuf| self.grants.read_only.contains(folder);
        let folders = self
            .grants
            .writable
            .iter()
            .filter(|folder| !closed(folder))
            .chain(mounts.map(|mount| &mount.source));
        let mut written = Vec::new();
        for folder in folders.chain(&self.git_store) {
            if launch_input(folder)?.is_none_or(|meta| meta.is_dir())
                && !folder.starts_with(own)
                && agent_runtime::trust::account_of(folder) == folder
            {
                written.push(folder);
            }
        }
        let mut trusted = launcher.links.record(written)?;
        trusted.retain(|(link, _)| {
            let folder = link.parent().expect("a link stands in a folder");
            resolved(link).is_none_or(|place| !place.starts_with(folder))
        });
        if !trusted.is_empty() {
            let _ = self
                .trusted
                .set(format!("seat-links-trusted links={trusted:?}"));
        }
        for line in self.trusted.get().into_iter().chain(&self.left_out) {
            eprintln!("orch-runtime: {line}");
        }
        Ok(())
    }

    /// Write what the grants stand on before the window: the usage folder,
    /// the item's own folder, the read-only folders, each absent settings
    /// file, hook registration and per-worktree git configuration in its
    /// empty form, the lane's own runtime cache and tool caches, and the
    /// stand-in for the overseer's private settings file.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch writes the files its grants bind before the window opens"
    )]
    pub fn write(&self) -> Result<Vec<SettingsBind>> {
        use std::io::Write as _;
        let failed = |path: &Path, e: std::io::Error| {
            refused(
                "grant-write-failed",
                &[
                    ("path", &path.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            )
        };
        if self.answer != Answer::Confined {
            return Ok(Vec::new());
        }
        let launcher = self.grants.launcher.as_ref().expect("a confined start");
        self.record_links()?;
        if let Some(usage) = &self.usage {
            std::fs::create_dir_all(usage).map_err(|e| failed(usage, e))?;
        }
        std::fs::create_dir_all(&self.item_dir).map_err(|e| failed(&self.item_dir, e))?;
        for dir in &self.kept {
            std::fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;
        }
        if let Some(view) = self.view_path() {
            own_folder(&view)?;
            for dir in &self.view_dirs {
                own_folder(dir)?;
            }
        }
        for lock in &self.copilot_locks {
            lock.write()?;
        }
        for (source, copy) in &self.view_copies {
            copy_into_view(&launcher.links, source, copy)?;
        }
        for (seat, backing) in &self.credential_views {
            let (view, dir) = ClaudeCredentialView::open(seat, backing)?;
            view.publish(&dir)?;
        }
        for (link, target) in &self.view_links {
            match std::os::unix::fs::symlink(target, link) {
                Ok(()) => {}
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        && std::fs::read_link(link).is_ok_and(|old| old == *target) => {}
                Err(e) => return Err(failed(link, e)),
            }
        }
        for (file, empty) in &self.missing {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
            {
                Ok(mut f) => f.write_all(empty.as_bytes()).map_err(|e| failed(file, e))?,
                // A link that stands there is followed by its record alone.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(file, e)),
            }
        }
        if let Some(path) = &self.git_commondir
            && !same_common_file(path)?
        {
            return Err(failed(
                path,
                std::io::Error::from(std::io::ErrorKind::NotFound),
            ));
        }
        if let Some(own) = &self.own_cache {
            own_runtime_cache(own, self.shared_cache.as_deref())?;
        }
        for (_, dir) in &self.own_caches {
            own_folder(dir)?;
        }
        for lane_settings in &self.lane_settings {
            lane_settings.write()?;
        }
        if let Some(view) = &self.pi_view {
            view.write()?;
        }
        self.user_settings.write()
    }
}

fn settings_binds(lane: &[LaneSettings], user: &[SettingsBind]) -> Value {
    json!(
        lane.iter()
            .flat_map(|view| &view.destinations)
            .chain(user)
            .collect::<Vec<_>>()
    )
}

/// `source`'s bytes as the view's own `copy`, which an earlier launch's lane
/// could write: whatever stands there is removed first, a link itself and
/// never its target, and the copy made new. A source that does not stand
/// is not copied, and the harness makes its own.
#[allow(
    clippy::disallowed_methods,
    reason = "the launcher copies a seat's settings into the lane's own view before the window"
)]
fn copy_into_view(rule: &LinkRecords, source: &Path, copy: &Path) -> Result<()> {
    use std::io::Write as _;
    let failed = |path: &Path, e: std::io::Error| {
        refused(
            "grant-write-failed",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    };
    let bytes = match confine::read_no_follow(&rule.follow(source)?.place) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(source, e)),
    };
    match std::fs::remove_file(copy) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed(copy, e)),
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(copy)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|e| failed(copy, e))
}

/// A Copilot session id as one folder name of its store: a resume's id is
/// read from the lane's record, and one naming any other path would bind
/// that path writable.
fn copilot_session_id(id: &str) -> Result<&str> {
    let mut parts = Path::new(id).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(name)), None)
            if name == id && id != COPILOT_OPERATION_LOCKS =>
        {
            Ok(id)
        }
        _ => Err(refused("grant-copilot-session-id", &[("session", id)])),
    }
}

/// Keep an existing lock's inode and refuse links before binding it writable.
#[allow(
    clippy::disallowed_methods,
    reason = "the launcher prepares the file bind before opening the pane"
)]
fn keep_lock_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let failed = |cause: &str| {
        refused(
            "grant-write-failed",
            &[("path", &path.display().to_string()), ("cause", cause)],
        )
    };
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(failed(&e.to_string())),
    }
    let meta = path
        .symlink_metadata()
        .map_err(|e| failed(&e.to_string()))?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(failed("not-a-regular-single-link-file"));
    }
    Ok(())
}

/// A folder the launch writes in, made before the window where absent: one
/// of the lane's own in its tree, or the stand-ins' under the runtime
/// folder. One that stands as anything but a folder refuses
/// `grant-write-failed` `not-a-folder`: the lane can plant a link in its
/// tree, and the launcher writes through none.
#[allow(
    clippy::disallowed_methods,
    reason = "the launcher makes the lane's own folders in its tree before the window"
)]
fn own_folder(dir: &Path) -> Result<()> {
    let failed = |cause: &str| {
        refused(
            "grant-write-failed",
            &[("path", &dir.display().to_string()), ("cause", cause)],
        )
    };
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(failed(&e.to_string())),
    }
    if !std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return Err(failed("not-a-folder"));
    }
    Ok(())
}

/// The lane's own runtime cache made before the window, with each binary of
/// the shared cache's `bin` linked into its own `bin` where it holds none of
/// that name: setup, run once under the lane's words, then finds a key the
/// shared cache holds and builds nothing, and builds one it lacks here. The
/// launcher names no key, so the key's one rule stays `key.sh`'s.
#[allow(
    clippy::disallowed_methods,
    reason = "the launcher makes the lane's own cache and its links to the shared binaries before the window"
)]
fn own_runtime_cache(own: &Path, shared: Option<&Path>) -> Result<()> {
    let failed = |path: &Path, cause: &str| {
        refused(
            "grant-write-failed",
            &[("path", &path.display().to_string()), ("cause", cause)],
        )
    };
    let bin = own.join("bin");
    own_folder(own)?;
    own_folder(&bin)?;
    let Some(shared) = shared else {
        return Ok(());
    };
    let shared_bin = shared.join("bin");
    let entries = match std::fs::read_dir(&shared_bin) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(&shared_bin, &e.to_string())),
    };
    for entry in entries {
        let name = entry
            .map_err(|e| failed(&shared_bin, &e.to_string()))?
            .file_name();
        // A dot name is setup's temporary copy, not yet a binary.
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let link = bin.join(&name);
        match std::os::unix::fs::symlink(shared_bin.join(&name), &link) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed(&link, &e.to_string())),
        }
    }
    Ok(())
}

/// Remove the copy of the operator's login an earlier launch left in a
/// lane's private folder ([`GH_TOKEN_FILE`]): at each launch and at the
/// close. One that is gone is nothing to do.
#[allow(
    clippy::disallowed_methods,
    reason = "a lane's leftover token copy is removed by its next launch and by its close"
)]
pub(crate) fn remove_token(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(refused(
            "grant-write-failed",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )),
    }
}

pub(crate) fn seat_view_path(mail_root: &Path, item: &str) -> PathBuf {
    folder(mail_root, item).join(SEAT_VIEWS)
}

pub(super) fn view_remove_failed(path: &Path, cause: &str) -> crate::error::Error {
    refused(
        "grant-view-remove-failed",
        &[("path", &path.display().to_string()), ("cause", cause)],
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the close removes the lane's own backing directories after its processes stop"
)]
pub(crate) fn remove_views(mail_root: &Path, item: &str, path: &Path) -> Result<bool> {
    let root = crate::archive::resolve(mail_root);
    let item = crate::marker::item_name(item)?;
    // The receipt records the physical mailbox at launch. Worktree repair
    // may have pointed tmp at another directory since then.
    let suffix = crate::marker::mailbox_path(Path::new(""), item).join(SEAT_VIEWS);
    if !root.is_absolute()
        || !path.starts_with(&root)
        || !path.ends_with(suffix.strip_prefix("tmp").expect("mailbox is under tmp"))
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(view_remove_failed(path, "outside-mailbox"));
    }
    let checked = |path: &Path| {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(view_remove_failed(path, &e.to_string())),
            Ok(meta) if !meta.is_dir() => return Err(view_remove_failed(path, "not-a-folder")),
            Ok(_) => {}
        }
        let physical =
            std::fs::canonicalize(path).map_err(|e| view_remove_failed(path, &e.to_string()))?;
        if physical != path {
            return Err(view_remove_failed(path, "linked-parent"));
        }
        Ok(true)
    };
    let view_exists = checked(path)?;
    // This receipt identifies the slot held by the launch or close intent.
    // The Pi backing can still stand after the mailbox view was removed.
    if let Some(root) = agent_runtime::confine::pi_sign_in_path() {
        let backing =
            agent_runtime::confine::pi_sign_in_backing(&root, &path.with_file_name(GRANTS_FILE));
        if checked(&backing)? {
            std::fs::remove_dir_all(&backing)
                .map_err(|e| view_remove_failed(&backing, &e.to_string()))?;
        }
    }
    if view_exists {
        std::fs::remove_dir_all(path).map_err(|e| view_remove_failed(path, &e.to_string()))?;
    }
    Ok(view_exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "prepare and inspect a disposable Copilot seat and its projections"
    )]
    fn a_copilot_worktree_helper_needs_no_lock_and_launch_preparation_preserves_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let seat = root.join("seat");
        let store = seat.join(COPILOT_SESSION_STATE);
        std::fs::create_dir_all(&store).unwrap();
        let id = "fixture-session";
        let lock = copilot_operation_lock(&store, id);

        let mut setup = SeatViews::default();
        setup
            .copilot_own(&seat, &root.join("setup/home"), id, true)
            .unwrap();
        assert!(setup.copilot_locks.is_empty());
        assert!(!setup.mounts.iter().any(|mount| mount.destination == lock));

        std::fs::create_dir(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "existing lock").unwrap();
        let before = lock.metadata().unwrap();
        for run in ["launch", "resume"] {
            let mut views = SeatViews::default();
            views
                .copilot_own(&seat, &root.join(run).join("home"), id, false)
                .unwrap();
            for directory in &views.directories {
                std::fs::create_dir_all(directory).unwrap();
            }
            let [preparation] = views.copilot_locks.as_slice() else {
                panic!("expected one operation lock in the {run} projection");
            };
            assert_eq!(preparation.canonical, lock);
            preparation.write().unwrap();
            let after = lock.metadata().unwrap();
            assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
            assert_eq!(std::fs::read_to_string(&lock).unwrap(), "existing lock");
        }
    }

    #[cfg(unix)]
    #[allow(
        clippy::disallowed_methods,
        reason = "build a disposable stow-style Codex seat"
    )]
    fn codex_stow_seat(root: &Path) -> PathBuf {
        let seat = root.join("codex");
        let dotfiles = root.join("dotfiles/codex/.codex");
        std::fs::create_dir(&seat).unwrap();
        for name in ["rules", "skills"] {
            std::fs::create_dir_all(dotfiles.join(name)).unwrap();
            std::os::unix::fs::symlink(dotfiles.join(name), seat.join(name)).unwrap();
        }
        for name in ["AGENTS.md", "config.toml"] {
            std::fs::write(dotfiles.join(name), "").unwrap();
            std::os::unix::fs::symlink(dotfiles.join(name), seat.join(name)).unwrap();
        }
        seat
    }

    #[test]
    #[cfg(unix)]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant an outside target under the fixture root"
    )]
    fn a_codex_seat_keeps_dotfile_mounts_read_only_and_names_an_outside_link() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let seat = codex_stow_seat(&root);
        let outside = root.join("elsewhere");
        std::fs::create_dir(&outside).unwrap();
        let link = seat.join("sessions");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let links = CodexSeatLinks::read(
            &LinkRecords::default(),
            &seat,
            &[(seat.clone(), Harness::Codex)],
            None,
        )
        .unwrap();
        let [bad]: [_; 1] = links
            .blocked(&[], &[], &[], None)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert_eq!((&bad.path, &bad.target), (&link, &outside));
        let mut writable = vec![outside.clone()];
        assert!(links.blocked(&writable, &[], &[], None).next().is_none());
        assert_eq!(
            links
                .blocked(&writable, std::slice::from_ref(&outside), &[], None)
                .next()
                .map(|blocked| &blocked.path),
            Some(&link)
        );
        links.grant_shared_folders(&mut writable);
        assert_eq!(writable.as_slice(), std::slice::from_ref(&outside));
        let mut mounts = Vec::new();
        assert!(links.mount_shared_files(&writable, &mut mounts).is_empty());
        links.mount_read_only(&mut mounts);
        for name in ["AGENTS.md", "config.toml", "rules", "skills"] {
            let link = seat.join(name);
            assert!(mounts.contains(&SeatMount {
                source: link.clone(),
                destination: link,
                writable: false,
            }));
        }
        assert_eq!(mounts.len(), 4);
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "create disposable linked Codex accounts to check the writable grants"
    )]
    fn a_codex_database_link_grants_only_its_files_and_linked_session_directory() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let primary = root.join("first");
        let seat = codex_stow_seat(&root);
        let sessions = primary.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let db = primary.join("state_5.sqlite");
        std::fs::File::create(&db).unwrap();
        let external = root.join("external");
        std::fs::create_dir(&external).unwrap();
        let history = external.join("history.jsonl");
        std::fs::File::create(&history).unwrap();
        symlink(&db, seat.join("state_5.sqlite")).unwrap();
        symlink(&sessions, seat.join("sessions")).unwrap();
        symlink(&history, seat.join("history.jsonl")).unwrap();
        let known = [
            (primary.clone(), Harness::Codex),
            (seat.clone(), Harness::Codex),
        ];
        let links = CodexSeatLinks::read(&LinkRecords::default(), &seat, &known, None).unwrap();

        let mut writable = vec![seat.clone(), external.clone()];
        links.grant_shared_folders(&mut writable);
        assert_eq!(writable, [seat.clone(), external, sessions]);
        let mut mounts = Vec::new();
        let databases = links.mount_shared_files(&writable, &mut mounts);
        assert_eq!(databases.as_slice(), std::slice::from_ref(&db));
        assert!(mounts.is_empty());

        let credentials = primary.join("auth.json");
        std::fs::File::create(&credentials).unwrap();
        let credentials_link = seat.join("readme");
        symlink(&credentials, &credentials_link).unwrap();
        let links = CodexSeatLinks::read(&LinkRecords::default(), &seat, &known, None).unwrap();
        writable.push(primary);
        assert_eq!(
            links
                .blocked(&writable, &[], &[], None)
                .next()
                .map(|blocked| &blocked.path),
            Some(&credentials_link)
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant a synthetic seat view and its fleet record under the fixture root"
    )]
    fn host_roster_names_a_fork_in_a_confined_claude_seat() {
        use crate::ops::accounts::{roster, roster_in_fleet};
        use crate::settings::{Flags, load};
        use agent_runtime::{record, settings::Roots};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let worker = "KEN-6387";
        let seat = root.join("10claude");
        let view = folder(&root, worker).join(SEAT_VIEWS);
        std::fs::create_dir(&seat).unwrap();
        let backing = seat_backing(&view, &seat);
        let home = backing.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut views = SeatViews::default();
        views.bind_claude_credentials(&backing, &home, &seat);
        let [(source, projection)] = views.credential_views.as_slice() else {
            panic!("expected one credential projection");
        };
        assert_eq!(source, &seat);
        assert!(views.mounts.is_empty());
        std::fs::create_dir(projection).unwrap();
        let (link, target) = &views.links[0];

        let since = "2026-12-08T00:00:00Z";
        let lane = json!({
            "item": worker, "status": "running", "harness": "claude",
            "account": seat, "home": seat, "session_since": since, "launch": {"pane": "%1"},
        });
        let launch = json!({
            "id": "launch-session:KEN-6387:fixture", "op": "launch-session", "target": worker,
            "created_at": since, "lane_since": since, "outcome": "confirmed", "seat_view": view,
        });
        let fleet = record::fleet_path(&root);
        let selected_fleet = root.join("selected-fleet.json");
        let plant_fleet = |path: &Path, lane: &Value| {
            std::fs::write(
                path,
                json!({"lanes": [lane], "intents": [launch]}).to_string(),
            )
            .unwrap();
        };
        plant_fleet(&fleet, &lane);
        let settings = load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &[
                ("HOME".into(), root.as_os_str().to_owned()),
                ("AGENT_RUNTIME_ACCOUNT_DIRS".into(), "10claude".into()),
            ],
            &Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let notes = || roster(&settings, None, 1_800_000_000u64).unwrap().notes;
        let finding = "claude-seat-credential-fork worker=KEN-6387 account=10claude".to_owned();
        assert!(!notes().contains(&finding), "absent is not forked");
        std::os::unix::fs::symlink(target, link).unwrap();
        assert!(!notes().contains(&finding), "a link is not forked");
        std::fs::remove_file(link).unwrap();
        std::fs::write(link, b"synthetic credential").unwrap();
        assert!(notes().contains(&finding));

        let mut remote = lane.clone();
        remote["host"] = json!("/remote/provider");
        plant_fleet(&fleet, &remote);
        assert!(
            !notes().contains(&finding),
            "a remote lane's path is not a local view"
        );
        plant_fleet(&selected_fleet, &lane);
        let selected_notes = || {
            roster_in_fleet(&settings, None, 1_800_000_000u64, &selected_fleet)
                .unwrap()
                .notes
        };
        assert!(selected_notes().contains(&finding), "the named fleet's own");

        std::fs::remove_file(link).unwrap();
        std::fs::remove_dir(&home).unwrap();
        std::fs::write(&home, b"not a directory").unwrap();
        assert!(selected_notes().iter().any(|note| {
            note.starts_with("claude-seat-audit-unread worker=KEN-6387 account=10claude cause=")
                && note.contains("read Claude seat credential metadata")
                && note.contains(link.to_str().unwrap())
        }));
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant synthetic files for the credential projection writer"
    )]
    fn credential_projection_updates_only_when_needed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let seat = root.join("seat");
        let backing = root.join("account");
        std::fs::create_dir(&seat).unwrap();
        std::fs::create_dir(&backing).unwrap();
        let source = seat.join(CLAUDE_CREDENTIALS_FILE);
        let copy = backing.join(CLAUDE_CREDENTIALS_FILE);
        let account = br#"{"claudeAiOauth":{"accessToken":"fixture","refreshToken":"fixture-secondary","subscriptionType":"max"},"other":42}"#;
        let expected =
            json!({"claudeAiOauth": {"accessToken": "fixture", "subscriptionType": "max"}});
        let (projection, dir) = ClaudeCredentialView::open(&seat, &backing).unwrap();

        std::fs::write(&source, account).unwrap();
        std::fs::write(&copy, account).unwrap();
        let prior_inode = std::fs::metadata(&copy).unwrap().ino();
        projection.refresh(&dir, false).unwrap();
        let reduced = std::fs::read(&copy).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&reduced).unwrap(), expected);
        assert_eq!(std::fs::read(&source).unwrap(), account);

        let inode = std::fs::metadata(&copy).unwrap().ino();
        assert_ne!(inode, prior_inode);
        projection.refresh(&dir, false).unwrap();
        assert_eq!(std::fs::metadata(&copy).unwrap().ino(), inode);

        std::fs::write(&source, br#"{"invalid": "fixture-private""#).unwrap();
        let error = projection.refresh(&dir, false).unwrap_err().to_string();
        assert!(error.contains("grant-claude-credential-json"));
        assert!(error.contains(source.to_str().unwrap()));
        assert!(!error.contains("fixture-private"));
        assert_eq!(std::fs::read(&copy).unwrap(), reduced);
        assert_eq!(std::fs::metadata(&copy).unwrap().ino(), inode);
        assert_eq!(std::fs::read_dir(&backing).unwrap().count(), 1);

        for account in [
            br#"{"other":42}"#.as_slice(),
            br#"{"claudeAiOauth":"invalid","other":42}"#,
        ] {
            std::fs::write(&source, account).unwrap();
            projection.refresh(&dir, false).unwrap();
            let empty = std::fs::read(&copy).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&empty).unwrap(), json!({}));
            assert_eq!(std::fs::read(&source).unwrap(), account);
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant two attempts reusing one backing, then run the watch's locked update"
    )]
    fn a_gone_pane_cannot_retire_a_successors_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = agent_runtime::record::fleet_path(&root);
        let item = "KEN-6728";
        let seat = root.join("seat");
        let view = seat_view_path(&root, item);
        let backing = seat_backing(&view, &seat).join("account");
        std::fs::create_dir(&seat).unwrap();
        std::fs::create_dir_all(&backing).unwrap();
        let source = seat.join(CLAUDE_CREDENTIALS_FILE);
        let sign_in = r#"{"claudeAiOauth":{"accessToken":"fixture"}}"#;
        std::fs::write(&source, sign_in).unwrap();
        let credential = backing.join(CLAUDE_CREDENTIALS_FILE);
        let (projection, dir) = ClaudeCredentialView::open(&seat, &backing).unwrap();
        projection.publish(&dir).unwrap();

        let old = "launch-session:KEN-6728:old";
        let new = "launch-session:KEN-6728:new";
        let record = |attempt, status, outcome| {
            let recorded = json!({
                "id": attempt, "op": "launch-session", "target": item,
                "created_at": "2026-12-30T15:00:00Z", "outcome": outcome,
                "seat_view": view, "observation": {CLAUDE_CREDENTIAL_VIEWS: [projection]},
            });
            std::fs::write(
                &path,
                json!({
                    "lanes": [{"item": item, "status": status, "launch_attempt": attempt}],
                    "intents": [recorded],
                })
                .to_string(),
            )
            .unwrap();
        };
        record(old, "running", "confirmed");
        let observed = super::super::fleet(&path).unwrap();
        let gone = BTreeSet::from([old]);
        let unread = BTreeSet::new();
        let refresh = |gone| refresh_claude_views(&path, Locking::FLOCK, &observed, gone).unwrap();

        assert!(refresh(&gone).is_empty());
        assert_eq!(
            std::fs::symlink_metadata(&credential).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert!(refresh(&unread).is_empty());
        assert_eq!(
            std::fs::symlink_metadata(&credential).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );

        for (status, outcome) in [("preparing", "not-started"), ("running", "confirmed")] {
            record(new, status, outcome);
            // The replacement writes to the very same inode after admission.
            projection.publish(&dir).unwrap();
            assert_eq!(
                refresh(&gone),
                [format!(
                    "claude-credential-view-unread item={item} cause=launch-changed"
                )]
            );
            assert_eq!(std::fs::read_to_string(&credential).unwrap(), sign_in);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "a bounded fixture runs Bubblewrap, a loopback service and a separate fleet lock holder"
    )]
    fn a_busy_protected_claude_worker_reads_a_replacement_during_a_blocked_watch_duty() {
        use crate::schedule::Duty;
        use crate::watch::{Flags, Paths, Produced, Recorded, Runner, claim, overseer};
        use agent_runtime::clock::SystemClock;
        use agent_runtime::journal::Env;
        use agent_runtime::reading::Reading;
        use agent_runtime::record;
        use agent_runtime::settings::{
            ACCOUNT_DIRS_KEY, ACCOUNT_STATE_DIR_KEY, CLAUDE_CLIENT_ID_KEY, CLAUDE_TOKEN_URL_KEY,
            CLAUDE_USAGE_URL_KEY, Roots,
        };
        use std::fs::File;
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{Ipv4Addr, TcpListener};
        use std::os::unix::{fs::MetadataExt, process::CommandExt};
        use std::process::{Child, Command, Stdio};
        use std::sync::mpsc::channel;
        use std::time::{Instant, SystemTime, UNIX_EPOCH};

        const CHILD: &str = "ORCH_CLAUDE_REFRESH_FIXTURE";
        const RUNTIME: &str = "ORCH_CLAUDE_REFRESH_RUNTIME";
        let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tmp");
            std::fs::create_dir_all(&scratch).unwrap();
            let mut runtime = PathBuf::new();
            for writer in ["claude", "listing", "schedule"] {
                if writer == "listing" {
                    // A unit-test executable cannot re-exec the account renewal step.
                    let out = Command::new(env!("CARGO"))
                        .args([
                            "build",
                            "--locked",
                            "--bin",
                            "orch-runtime",
                            "--message-format=json-render-diagnostics",
                        ])
                        .current_dir(env!("CARGO_MANIFEST_DIR"))
                        .output()
                        .unwrap();
                    assert!(
                        out.status.success(),
                        "{}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    runtime = String::from_utf8(out.stdout)
                        .unwrap()
                        .lines()
                        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                        .find_map(|artifact| artifact["executable"].as_str().map(PathBuf::from))
                        .expect("Cargo did not name the orch executable");
                }
                let dir = tempfile::tempdir_in(&scratch).unwrap();
                let root = dir.path().canonicalize().unwrap();
                let out = Command::new("timeout")
                .args(["--kill-after=2", "20"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "effects::grants::tests::a_busy_protected_claude_worker_reads_a_replacement_during_a_blocked_watch_duty",
                    "--nocapture",
                ])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env(CHILD, &root)
                .env(RUNTIME, &runtime)
                .env("ORCH_CLAUDE_REFRESH_WRITER", writer)
                .env("HOME", root.join("home"))
                .envs(["CONFIG", "DATA", "STATE", "CACHE"].map(|key| (
                    format!("XDG_{key}_HOME"), root.join("xdg").join(key),
                )))
                .output()
                .unwrap();
                assert!(
                    out.status.success(),
                    "{writer}: {}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                std::io::stderr().write_all(&out.stderr).unwrap();
            }
            return;
        };

        struct OwnedChild(Child);
        impl Drop for OwnedChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        fn renew_through_writer(root: &Path, seat: &Path, writer: &str, runtime: &Path) {
            use std::os::unix::fs::PermissionsExt;
            use std::thread::sleep;
            let mut service = OwnedChild(
                Command::new("/usr/bin/python3")
                    .args(["-u", "-c", r#"
from http.server import BaseHTTPRequestHandler, HTTPServer
import json

class Service(BaseHTTPRequestHandler):
    def answer(self, value):
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.end_headers()
        self.wfile.write(json.dumps(value).encode())

    def do_POST(self):
        assert self.path == '/token', self.path
        assert json.loads(self.rfile.read(int(self.headers['Content-Length']))) == {
            'client_id': 'fixture-client', 'refresh_token': 'previous-refresh',
            'grant_type': 'refresh_token'}
        self.answer({'access_token': 'current', 'refresh_token': 'current-refresh', 'expires_in': 28800})

    def do_GET(self):
        assert self.path.split('?')[0] == '/usage', self.path
        assert self.headers['Authorization'] == 'Bearer current'
        self.answer({'seven_day': {'utilization': 20, 'resets_at': '2030-01-01T00:00:00Z'}})

with HTTPServer(('127.0.0.1', 0), Service) as server:
    print(server.server_port)
    server.serve_forever()
"#])
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut port = String::new();
            BufReader::new(service.0.stdout.take().unwrap())
                .read_line(&mut port)
                .unwrap();
            let port: u16 = port.trim().parse().unwrap();
            let endpoint = format!("http://127.0.0.1:{port}");
            let state = root.join("accounts");
            let bin = root.join("bin");
            std::fs::create_dir(&bin).unwrap();
            for (name, script) in [
                ("gh", "#!/bin/sh\nexit 73\n".to_owned()),
                ("linear.sh", "#!/bin/sh\nexit 73\n".to_owned()),
                (
                    "curl",
                    format!(
                        "#!/bin/sh\ncase \" $* \" in *\" {endpoint}/token \"*|*\" {endpoint}/usage \"*) exec /usr/bin/curl --disable \"$@\";; *) exit 73;; esac\n"
                    ),
                ),
            ] {
                let shim = bin.join(name);
                std::fs::write(&shim, script).unwrap();
                std::fs::set_permissions(shim, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            // Do not let the writer discover the real checkout or its settings.
            let writer_root = root.join("writer");
            std::fs::create_dir(&writer_root).unwrap();
            assert!(
                Command::new("git")
                    .args(["init", "-q"])
                    .current_dir(&writer_root)
                    .status()
                    .unwrap()
                    .success()
            );
            for (key, value) in [("gc.auto", "0"), ("maintenance.auto", "false")] {
                assert!(
                    Command::new("git")
                        .args(["config", "--local", key, value])
                        .current_dir(&writer_root)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            let mut command = Command::new(runtime);
            command
                .current_dir(&writer_root)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("NO_PROXY", "127.0.0.1")
                .env("ORCH_SECURITY_ALERTS", "off")
                .envs([
                    (ACCOUNT_DIRS_KEY, seat.as_os_str().to_owned()),
                    (ACCOUNT_STATE_DIR_KEY, state.as_os_str().to_owned()),
                    (CLAUDE_CLIENT_ID_KEY, "fixture-client".into()),
                    (CLAUDE_TOKEN_URL_KEY, format!("{endpoint}/token").into()),
                    (CLAUDE_USAGE_URL_KEY, format!("{endpoint}/usage").into()),
                ])
                .args(["--no-private-env", "--state-dir"])
                .arg(&writer_root);
            let renewal_log = state.join("renewal.log");
            let renewed = |log: &str| log.contains(&format!(" by={writer} outcome=renewed "));
            match writer {
                "listing" => {
                    let out = command.args(["lane", "roster"]).output().unwrap();
                    assert!(
                        out.status.success(),
                        "{}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
                "schedule" => {
                    let claude = root.join("claude");
                    std::os::unix::fs::symlink("/bin/sh", &claude).unwrap();
                    let mut fixture = OwnedChild(
                        Command::new(claude)
                            .arg0("sh")
                            .args(["-c", "echo ready; read held"])
                            .env("AGENT_RUNTIME_CONFINED", "1")
                            .env("CLAUDE_CONFIG_DIR", seat)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .spawn()
                            .unwrap(),
                    );
                    let mut ready = String::new();
                    BufReader::new(fixture.0.stdout.take().unwrap())
                        .read_line(&mut ready)
                        .unwrap();
                    assert_eq!(ready, "ready\n");
                    let fleet = record::fleet_path(&writer_root);
                    std::fs::write(&fleet, "{}").unwrap();
                    let stderr = File::create(writer_root.join("watch.stderr")).unwrap();
                    let mut watch = OwnedChild(
                        command
                            .args(["watch", "run", "--file"])
                            .arg(&fleet)
                            .args([
                                "--credential-selected",
                                "--interval",
                                "1",
                                "--repo",
                                "fake/only",
                                "--mail-program",
                                "/usr/bin/true",
                                "--mail-root",
                            ])
                            .arg(&writer_root)
                            .arg("--socket")
                            .arg(writer_root.join("tmux"))
                            .stdout(Stdio::null())
                            .stderr(stderr)
                            .spawn()
                            .unwrap(),
                    );
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !std::fs::read_to_string(&renewal_log).is_ok_and(|log| renewed(&log)) {
                        assert!(
                            Instant::now() < deadline && watch.0.try_wait().unwrap().is_none(),
                            "{}\n{}",
                            std::fs::read_to_string(writer_root.join("watch.stderr")).unwrap(),
                            std::fs::read_to_string(&renewal_log).unwrap_or_default()
                        );
                        sleep(Duration::from_millis(20));
                    }
                }
                other => panic!("unexpected writer: {other}"),
            }
            let log = std::fs::read_to_string(renewal_log).unwrap();
            assert!(renewed(&log), "{log}");
        }

        let home = root.join("home");
        let seat = home.join("fixtureclaude");
        let writer = std::env::var("ORCH_CLAUDE_REFRESH_WRITER").unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let sign_in = |token: &str| {
            json!({"claudeAiOauth": {
                "accessToken": token, "subscriptionType": "max",
                "expiresAt": (now + 60) * 1000,
            }})
        };
        let account_sign_in = |token: &str| {
            let mut document = sign_in(token);
            document["claudeAiOauth"]["refreshToken"] = json!("previous-refresh");
            document.to_string()
        };
        let previous = account_sign_in("previous");
        let previous_copy = sign_in("previous").to_string();
        let item = "KEN-1";
        let view = seat_view_path(&root, item);
        let backing = seat_backing(&view, &seat);
        let seat_home = backing.join("home");
        let mut views = SeatViews::default();
        views.bind(seat_home.clone(), seat.clone(), true);
        views.bind_claude_credentials(&backing, &seat_home, &seat);
        for path in [&seat, &seat_home].into_iter().chain(&views.directories) {
            std::fs::create_dir_all(path).unwrap();
        }
        let source = seat.join(CLAUDE_CREDENTIALS_FILE);
        std::fs::write(&source, &previous).unwrap();
        std::fs::write(seat.join("unrelated"), "private note").unwrap();
        let [(seat, projection)] = views.credential_views.as_slice() else {
            panic!("expected one credential view");
        };
        let (recorded, dir) = ClaudeCredentialView::open(seat, projection).unwrap();
        recorded.publish(&dir).unwrap();
        for (link, target) in views.links {
            std::os::unix::fs::symlink(target, link).unwrap();
        }
        let grants: Grants = serde_json::from_value(json!({
            "file": root.join("grants.json"), "read_only": [view], "seat_mounts": views.mounts,
        }))
        .unwrap();
        let input = confine::launch_grants_path(&grants.file).unwrap();
        std::fs::create_dir_all(input.parent().unwrap()).unwrap();
        std::fs::write(input, serde_json::to_vec(&grants).unwrap()).unwrap();
        let words = confine::linux_words(&grants, &home)
            .unwrap()
            .into_iter()
            .map(|word| match word {
                confine::Word::Plain(word) => word,
                other @ (confine::Word::Display(_)
                | confine::Word::Text(_)
                | confine::Word::CopilotToken(_)) => {
                    panic!("unexpected wrapper word: {other:?}")
                }
            });
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut worker = OwnedChild(
            Command::new(confine::WRAPPER)
                .args(words)
                .current_dir("/")
                .args([
                    "/usr/bin/python3",
                    "-c",
                    r#"
import errno, json, pathlib, socket, sys, time
file = pathlib.Path(sys.argv[2])
assert not (file.parent / 'unrelated').exists()
assert not (file.resolve().parent / 'unrelated').exists()
try:
    file.write_text('worker write')
except OSError as e:
    assert e.errno in (errno.EROFS, errno.EACCES), e
else:
    raise AssertionError('credential copy is writable')
with socket.create_connection(('127.0.0.1', int(sys.argv[1])), timeout=4) as conn:
    with conn.makefile('rwb', buffering=0) as pipe:
        def prompt():
            oauth = json.loads(file.read_bytes())['claudeAiOauth']
            assert 'refreshToken' not in oauth
            token = oauth['accessToken']
            pipe.write(token.encode() + b'\n')
            return pipe.readline()
        assert prompt() == b'200\n'
        assert prompt() == b'401\n'
        while prompt() == b'401\n':
            time.sleep(.01)
"#,
                ])
                .arg(server.local_addr().unwrap().port().to_string())
                .arg(&source)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let (stream, _) = server.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut request = String::new();
        stream.read_line(&mut request).unwrap();
        assert_eq!(request, "previous\n");
        stream.get_mut().write_all(b"200\n").unwrap();
        request.clear();
        stream.read_line(&mut request).unwrap();
        assert_eq!(request, "previous\n");

        let fleet = record::fleet_path(&root);
        let attempt = "launch-session:KEN-1:fixture";
        let fleet_bytes = json!({
            "lanes": [{"item": item, "status": "running", "launch_attempt": attempt}],
            "intents": [{"id": attempt, "op": "launch-session", "target": item,
                "created_at": "2026-01-01T00:00:00Z", "outcome": "confirmed", "seat_view": view,
                "observation": {CLAUDE_CREDENTIAL_VIEWS: [recorded]}}],
        })
        .to_string();
        std::fs::write(&fleet, &fleet_bytes).unwrap();
        let fleet_inode = std::fs::metadata(&fleet).unwrap().ino();
        let copy = projection.join(CLAUDE_CREDENTIALS_FILE);
        let paths = Paths::of(&fleet).unwrap();
        let settings = crate::settings::load(
            &Roots {
                project: root.clone(),
                common: root.clone(),
            },
            &std::env::vars_os().collect::<Vec<_>>(),
            &crate::settings::Flags {
                state_dir: Some(root.clone()),
                private_env: false,
            },
        )
        .unwrap();
        let Reading::Live(identity) = agent_runtime::process::identity(std::process::id()) else {
            panic!("test process identity is unreadable");
        };
        let mut runner = Runner::new(
            paths.clone(),
            &SystemClock,
            &settings,
            Flags {
                interval: Duration::from_secs(1),
                max_loops: 0,
                since: None,
                repos: Vec::new(),
                fresh: false,
            },
            identity.clone(),
            Recorded {
                pane: "none".into(),
                script: "orch-runtime".into(),
                cwd: ".".into(),
            },
        )
        .unwrap();
        overseer::register(
            &mut runner,
            &fleet,
            &settings,
            &Env::system().unwrap(),
            Locking::FLOCK,
            overseer::Slot::new(),
        );
        // Keep the shared thread inside a duty, so native observation cannot publish a copy.
        let (entered, busy) = channel();
        let (release, finish) = channel::<()>();
        let (watch_paths, watch_identity) = (paths.clone(), identity);
        runner.register(
            Duty::Tracker,
            Box::new(move |_| {
                entered.send(()).unwrap();
                let _ = finish.recv_timeout(Duration::from_secs(5));
                claim::request_stop(&watch_paths, &watch_identity)?;
                Ok(Produced::default())
            }),
        );
        std::thread::scope(|scope| {
            let watch = scope.spawn(move || runner.run());
            let release = release;
            busy.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(std::fs::read_to_string(&copy).unwrap(), previous_copy);
            let mut old = File::open(&source).unwrap();
            let mut holder = (writer == "claude").then(|| {
                OwnedChild(
                    Command::new("flock")
                        .arg("--no-fork")
                        .arg(record::lock_path(&fleet))
                        .args(["/bin/sh", "-c", "printf L; read -r line"])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap(),
                )
            });
            let renewal = if let Some(holder) = &mut holder {
                let mut locked = [0];
                holder
                    .0
                    .stdout
                    .take()
                    .unwrap()
                    .read_exact(&mut locked)
                    .unwrap();
                assert_eq!(locked, *b"L");
                let next_sign_in = source.with_extension("next");
                std::fs::write(&next_sign_in, account_sign_in("current")).unwrap();
                let renewal = Instant::now();
                std::fs::rename(next_sign_in, &source).unwrap();
                renewal
            } else {
                let runtime = PathBuf::from(std::env::var_os(RUNTIME).unwrap());
                renew_through_writer(&root, seat, &writer, &runtime);
                Instant::now()
            };
            assert_ne!(
                old.metadata().unwrap().ino(),
                std::fs::metadata(&source).unwrap().ino()
            );
            let mut old_bytes = String::new();
            old.read_to_string(&mut old_bytes).unwrap();
            assert_eq!(old_bytes, previous);
            stream.get_mut().write_all(b"401\n").unwrap();
            loop {
                request.clear();
                stream.read_line(&mut request).unwrap();
                let elapsed = renewal.elapsed();
                assert!(
                    elapsed < Duration::from_secs(1),
                    "the running worker did not read the new sign-in within one second"
                );
                if holder
                    .as_mut()
                    .is_some_and(|holder| holder.0.stdin.is_some())
                {
                    assert_eq!(request, "previous\n", "credential changed under fleet lock");
                    assert_eq!(std::fs::read_to_string(&copy).unwrap(), previous_copy);
                    if elapsed >= Duration::from_millis(300) {
                        let holder = holder.as_mut().unwrap();
                        writeln!(holder.0.stdin.take().unwrap()).unwrap();
                        assert!(holder.0.wait().unwrap().success());
                    }
                }
                if request == "current\n" {
                    writeln!(
                        std::io::stderr(),
                        "{writer}: protected worker used the new sign-in after {} ms",
                        elapsed.as_millis()
                    )
                    .unwrap();
                    stream.get_mut().write_all(b"200\n").unwrap();
                    break;
                }
                assert_eq!(request, "previous\n");
                stream.get_mut().write_all(b"401\n").unwrap();
            }
            assert!(worker.0.wait().unwrap().success());
            let read =
                |path| serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap();
            let mut renewed = read(&source);
            assert!(
                renewed["claudeAiOauth"]
                    .as_object_mut()
                    .unwrap()
                    .shift_remove("refreshToken")
                    .is_some()
            );
            assert_eq!(read(&copy), renewed);
            assert_eq!(std::fs::read_to_string(&fleet).unwrap(), fleet_bytes);
            assert_eq!(std::fs::metadata(&fleet).unwrap().ino(), fleet_inode);
            release.send(()).unwrap();
            assert!(watch.join().unwrap().is_ok());
            assert!(claim::read(&paths).unwrap().is_none());
        });
    }

    /// The key and `cause` of a refusal, failing on any other error.
    fn refusal(error: &crate::error::Error) -> (&'static str, Option<&str>) {
        let crate::error::Error::Runtime(agent_runtime::Error::Refused { key, fields }) = error
        else {
            panic!("not a refusal: {error}");
        };
        let cause = fields
            .iter()
            .find_map(|(name, value)| (name == "cause").then_some(value.as_str()));
        (key, cause)
    }

    #[test]
    fn a_refused_setting_is_named_without_its_value() {
        let fields = [("key", "FIXTURE_KEY"), ("value", "fixture-value")];
        let error = project_input(refused("setting-invalid", &fields));
        assert_eq!(error.key(), PROJECT_INPUT);
        let fields: BTreeMap<_, _> = error.fields().into_iter().collect();
        assert_eq!(fields["key"], "FIXTURE_KEY");
        assert_eq!(fields["grant-cause"], "setting-invalid");
        assert!(fields["fix"].contains("FIXTURE_KEY"));
        assert!(!fields.contains_key("path"));
        assert!(!fields.values().any(|text| text.contains("fixture-value")));
    }

    /// A used-up namespace limit tells of the computer only where it reads 0.
    #[test]
    #[allow(clippy::disallowed_methods, reason = "plant each row's kernel limits")]
    fn a_used_up_namespace_limit_is_a_fact_only_at_0() {
        let full = "bwrap: Creating new namespace failed: nesting depth or \
                    /proc/sys/user/max_*_namespaces exceeded (ENOSPC)";
        let space = "bwrap: unshare user ns: No space left on device";
        for (limits, proved) in [
            (&[("user", "0\n"), ("mnt", "31828\n")][..], true),
            (&[("mnt", "0\n")], true),
            (&[("pid", "0\n")], true),
            (&[("net", "0\n")], true),
            (&[("ipc", "0\n")], true),
            (&[("user", "31828\n"), ("uts", "0\n")], false),
            (&[], false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            for (kind, text) in limits {
                let limit = dir.path().join(format!("max_{kind}_namespaces"));
                std::fs::write(limit, text).unwrap();
            }
            assert!(!no_namespaces(
                "fixture: No space left on device",
                dir.path()
            ));
            for said in [full, space] {
                assert_eq!(
                    no_namespaces(said, dir.path()),
                    proved,
                    "{said}: {limits:?}"
                );
            }
        }
    }

    /// One private file gets one verdict on either lane route: the static SSH
    /// provider's read (`hosted_worker_token`) admits the file as the confined
    /// launch (`lane_settings`) does, before it reads a token from it.
    #[test]
    #[cfg(unix)]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant each row's private file and the lane's link to it"
    )]
    fn one_private_file_gets_one_verdict_on_either_lane_route() {
        use crate::settings::{Flags, load};
        use agent_runtime::settings::Roots;

        enum Plant {
            Text(&'static [u8]),
            DanglingLink,
            Directory,
            Absent,
        }
        let invalid = Err(("lane-settings-invalid", None));
        let rows = [
            (
                "plain token",
                Plant::Text(b"LINEAR_WORKER_APP_TOKEN=worker\n"),
                Ok("worker"),
            ),
            (
                "dangling link",
                Plant::DanglingLink,
                Err(("lane-settings-unread", Some("unresolved-link"))),
            ),
            (
                "directory",
                Plant::Directory,
                Err(("lane-settings-unread", Some("not-file"))),
            ),
            (
                "byte order mark",
                Plant::Text(b"\xEF\xBB\xBFLINEAR_WORKER_APP_TOKEN=worker\n"),
                invalid,
            ),
            (
                "NUL byte",
                Plant::Text(b"A=1\0\nLINEAR_WORKER_APP_TOKEN=worker\n"),
                invalid,
            ),
            (
                "absent",
                Plant::Absent,
                Err(("linear-worker-credential-missing", Some("absent"))),
            ),
        ];
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for (n, (name, plant, expected)) in rows.into_iter().enumerate() {
            let [overseer, lane, home, runtime_dir] = ["overseer", "lane", "home", "runtime"]
                .map(|dir| root.join(n.to_string()).join(dir));
            for dir in [&overseer, &lane, &home, &runtime_dir] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let private = overseer.join(".env.local");
            match plant {
                Plant::Text(text) => std::fs::write(&private, text).unwrap(),
                Plant::DanglingLink => {
                    std::os::unix::fs::symlink(overseer.join("gone.env"), &private).unwrap();
                }
                Plant::Directory => std::fs::create_dir(&private).unwrap(),
                Plant::Absent => {}
            }
            if !matches!(plant, Plant::Absent) {
                std::os::unix::fs::symlink(&private, lane.join(".env.local")).unwrap();
            }
            let home_text = home.to_str().unwrap();
            let hosted = hosted_worker_token(&overseer, None, Some(home_text));
            let settings = load(
                &Roots {
                    project: overseer.clone(),
                    common: overseer.clone(),
                },
                &[("HOME".into(), home.as_os_str().to_owned())],
                &Flags {
                    state_dir: Some(root.join("state")),
                    private_env: false,
                },
            )
            .unwrap();
            let local = lane_settings(&settings, &runtime_dir, true, &lane, None);
            match (expected, hosted, local) {
                (Ok(token), Ok(hosted), Ok(Some(local))) => {
                    assert_eq!(hosted, token, "{name}");
                    assert_eq!(
                        local.text,
                        format!("LINEAR_APP_TOKEN='{token}'\n").into_bytes(),
                        "{name}"
                    );
                }
                (Err(expected), Err(hosted), Err(local)) => {
                    assert_eq!(refusal(&hosted), expected, "{name}: hosted");
                    assert_eq!(refusal(&local), expected, "{name}: local");
                    if expected.0 == "lane-settings-unread" {
                        let fields: BTreeMap<_, _> = local.fields().into_iter().collect();
                        assert_eq!(fields["path"], private.display().to_string());
                        assert!(!fields["fix"].is_empty());
                    }
                }
                (_, hosted, local) => panic!(
                    "{name}: hosted {:?}, local {:?}",
                    hosted.map_err(|e| e.to_string()),
                    local.map(|_| ()).map_err(|e| e.to_string())
                ),
            }
        }
    }

    /// Each launch uses the common file's sanitized bytes at every checked
    /// destination. A Linear launch names a covered file in its checkout and
    /// reads the workers' token there. Check refusals by cause when a file
    /// cannot be covered or the token cannot be supplied.
    #[test]
    #[cfg(unix)]
    fn a_confined_launch_hands_the_worker_token_or_refuses_by_cause() {
        check_confined_launch(false);
    }

    #[test]
    #[cfg(unix)]
    fn a_wall_relaunch_uses_the_common_private_env_name_and_token() {
        check_confined_launch(true);
    }

    #[cfg(unix)]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant each row's private files, the lane's link to them and a stub secret reader"
    )]
    fn check_confined_launch(relaunch: bool) {
        use crate::settings::{Flags, load};
        use agent_runtime::settings::Roots;
        use std::os::unix::fs::PermissionsExt as _;

        enum LaneFile {
            Linked,
            LinkedElsewhere,
            Copied,
            Directory,
            Absent,
        }
        enum Outcome {
            Mount(&'static [u8]),
            NoMount,
            Refused(&'static str, Option<&'static str>),
        }
        struct Row {
            name: &'static str,
            item: &'static str,
            tracker: Option<&'static str>,
            named: Option<&'static str>,
            configured: Option<&'static str>,
            lane_name: Option<&'static str>,
            selected_copy: bool,
            text: Option<&'static [u8]>,
            lane: LaneFile,
            reader: bool,
            answer: Answer,
            runtime: bool,
            private_env: bool,
            /// The settings load the lane's checkout, as a relaunch runs.
            relaunch: bool,
            outcome: Outcome,
        }
        const WORKER: &[u8] = b"LINEAR_WORKER_APP_TOKEN=worker\n";
        const LANE_COPY: &[u8] = b"LINEAR_WORKER_APP_TOKEN=stale-worker\nA=lane\n";
        let row = |name: &'static str,
                   item: &'static str,
                   text: Option<&'static [u8]>,
                   outcome: Outcome| Row {
            name,
            item,
            tracker: None,
            named: None,
            configured: None,
            lane_name: None,
            selected_copy: false,
            text,
            lane: LaneFile::Linked,
            reader: true,
            answer: Answer::Confined,
            runtime: true,
            private_env: true,
            relaunch: false,
            outcome,
        };
        let missing = "linear-worker-credential-missing";
        let unreadable = "linear-worker-credential-unreadable";
        let invalid = "linear-worker-credential-invalid";
        let unlinked = "lane-settings-unlinked";
        let rows = [
            row(
                "worker",
                "KEN-1",
                Some(
                    b"ORCH_STATE_DIR=/fixture/state\nexport LINEAR_API_KEY=controller\n\t LINEAR_CLIENT_SECRET = pair\nLINEAR_API_KEY=\xff\xfe\nLINEAR_APP_TOKEN=pane\nLINEAR_WORKER_APP_TOKEN=worker\nOTHER=1",
                ),
                Outcome::Mount(b"ORCH_STATE_DIR=/fixture/state\nOTHER=1\nLINEAR_APP_TOKEN='worker'\n"),
            ),
            Row {
                named: Some("private.env"),
                configured: Some("lower-priority.env"),
                lane_name: Some("lane-private.env"),
                ..row(
                    "named",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
            row(
                "reference",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=op://vault/worker\n"),
                Outcome::Mount(b"LINEAR_APP_TOKEN='read-token'\n"),
            ),
            row(
                "no Linear work",
                "issue-7",
                Some(b"LINEAR_API_KEY=controller\nA=1\n"),
                Outcome::Mount(b"A=1\n"),
            ),
            Row {
                lane: LaneFile::Absent,
                ..row("no Linear work, no file", "issue-7", None, Outcome::NoMount)
            },
            Row {
                lane: LaneFile::Copied,
                ..row(
                    "no Linear work, copied",
                    "issue-7",
                    Some(b"LINEAR_API_KEY=controller\nA=main\n"),
                    Outcome::Mount(b"A=main\n"),
                )
            },
            Row {
                lane: LaneFile::Copied,
                ..row(
                    "no Linear work, only the lane file",
                    "issue-7",
                    None,
                    Outcome::Refused("lane-settings-unread", Some("no-common-file")),
                )
            },
            Row {
                configured: Some("main-private.env"),
                lane_name: Some("lane-private.env"),
                lane: LaneFile::LinkedElsewhere,
                ..row(
                    "no Linear work, only a lane link at the common filename",
                    "issue-7",
                    None,
                    Outcome::Refused("lane-settings-unread", Some("no-common-file")),
                )
            },
            Row {
                lane: LaneFile::Directory,
                ..row(
                    "no Linear work, directory at the lane filename",
                    "issue-7",
                    Some(WORKER),
                    Outcome::Refused("lane-settings-unread", Some("not-file")),
                )
            },
            Row {
                tracker: Some("github"),
                ..row(
                    "another tracker",
                    "KEN-1",
                    Some(b"LINEAR_API_KEY=controller\n"),
                    Outcome::Mount(b""),
                )
            },
            Row {
                answer: Answer::Unconfined {
                    cause: Cause::LinkedSeat,
                },
                ..row("unconfined", "KEN-1", Some(WORKER), Outcome::NoMount)
            },
            Row {
                lane: LaneFile::Absent,
                ..row(
                    "no file",
                    "KEN-1",
                    None,
                    Outcome::Refused(missing, Some("absent")),
                )
            },
            row(
                "no token",
                "KEN-1",
                Some(b"LINEAR_API_KEY=controller\n"),
                Outcome::Refused(missing, Some("empty")),
            ),
            row(
                "empty token",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=\n"),
                Outcome::Refused(missing, Some("empty")),
            ),
            row(
                "shell form",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=$(cat token)\n"),
                Outcome::Refused(unreadable, Some("shell-form")),
            ),
            row(
                "unread reference",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=op://vault/gone\n"),
                Outcome::Refused(unreadable, Some("reader-exit")),
            ),
            Row {
                reader: false,
                ..row(
                    "no reader",
                    "KEN-1",
                    Some(b"LINEAR_WORKER_APP_TOKEN=op://vault/worker\n"),
                    Outcome::Refused(unreadable, Some("reader-absent")),
                )
            },
            row(
                "reference to a reference",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=op://vault/nested\n"),
                Outcome::Refused(invalid, Some("reference")),
            ),
            row(
                "unquotable",
                "KEN-1",
                Some(b"LINEAR_WORKER_APP_TOKEN=\"it's\"\n"),
                Outcome::Refused(invalid, Some("unquotable")),
            ),
            Row {
                private_env: false,
                ..row(
                    "byte order mark",
                    "KEN-1",
                    Some(b"\xEF\xBB\xBFLINEAR_WORKER_APP_TOKEN=worker\n"),
                    Outcome::Refused("lane-settings-invalid", None),
                )
            },
            row(
                "NUL byte",
                "KEN-1",
                Some(b"A=1\0\nLINEAR_WORKER_APP_TOKEN=worker\n"),
                Outcome::Refused("lane-settings-invalid", None),
            ),
            Row {
                lane: LaneFile::Copied,
                ..row(
                    "copied",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
            Row {
                runtime: false,
                ..row(
                    "no runtime folder",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Refused("lane-settings-unplaced", Some("no-runtime-dir")),
                )
            },
            Row {
                lane: LaneFile::Absent,
                ..row(
                    "unlinked",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Refused(unlinked, None),
                )
            },
            Row {
                lane: LaneFile::Absent,
                ..row(
                    "no Linear work, unlinked",
                    "issue-7",
                    Some(b"LINEAR_API_KEY=controller\nA=1\n"),
                    Outcome::Mount(b"A=1\n"),
                )
            },
            Row {
                relaunch: true,
                ..row(
                    "relaunch",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
            Row {
                relaunch: true,
                lane: LaneFile::Absent,
                ..row(
                    "relaunch, unlinked",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Refused(unlinked, None),
                )
            },
            Row {
                relaunch: true,
                lane: LaneFile::Absent,
                ..row(
                    "relaunch, no Linear work, unlinked",
                    "issue-7",
                    Some(WORKER),
                    Outcome::Mount(b""),
                )
            },
            Row {
                configured: Some("main-private.env"),
                lane_name: Some("lane-private.env"),
                selected_copy: true,
                relaunch: true,
                lane: LaneFile::Copied,
                ..row(
                    "copies at both configured names",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
            Row {
                configured: Some("main-private.env"),
                lane_name: Some("lane-private.env"),
                selected_copy: true,
                relaunch: true,
                lane: LaneFile::Absent,
                ..row(
                    "only the lane-selected name exists in the lane",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
            Row {
                configured: Some("main-private.env"),
                lane_name: Some("lane-private.env"),
                selected_copy: true,
                relaunch: true,
                lane: LaneFile::Absent,
                ..row(
                    "no Linear work, only the lane-selected file",
                    "issue-7",
                    None,
                    Outcome::Refused("lane-settings-unread", Some("no-common-file")),
                )
            },
            Row {
                named: Some("private.env"),
                configured: Some("lower-priority.env"),
                lane_name: Some("lane-private.env"),
                relaunch: true,
                private_env: false,
                lane: LaneFile::Copied,
                ..row(
                    "named relaunch with private env disabled",
                    "KEN-1",
                    Some(WORKER),
                    Outcome::Mount(b"LINEAR_APP_TOKEN='worker'\n"),
                )
            },
        ];

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let runtime_dir = root.join("runtime");
        std::fs::create_dir(&runtime_dir).unwrap();
        // 1Password's CLI as `op read` answers: the secret a reference
        // names, or a failure with its own status.
        let reader = root.join("op");
        std::fs::write(
            &reader,
            "#!/bin/sh\ncase \"$2\" in\n  op://vault/worker) printf 'read-token\\n' ;;\n  op://vault/nested) printf 'op://vault/other\\n' ;;\n  *) exit 3 ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&reader, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (n, row) in rows
            .into_iter()
            .filter(|row| row.relaunch == relaunch)
            .enumerate()
        {
            let name = row.name;
            let [overseer, lane, home] =
                ["overseer", "lane", "home"].map(|dir| root.join(n.to_string()).join(dir));
            for dir in [&overseer, &lane, &home] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let file = row.named.or(row.configured).unwrap_or(".env.local");
            let private = overseer.join(file);
            if let Some(text) = row.text {
                std::fs::write(&private, text).unwrap();
            }
            match row.lane {
                LaneFile::Linked => std::os::unix::fs::symlink(&private, lane.join(file)).unwrap(),
                LaneFile::LinkedElsewhere => {
                    let target = home.join("shared-private.env");
                    std::fs::write(&target, LANE_COPY).unwrap();
                    std::os::unix::fs::symlink(target, lane.join(file)).unwrap();
                }
                LaneFile::Copied => std::fs::write(lane.join(file), LANE_COPY).unwrap(),
                LaneFile::Directory => std::fs::create_dir(lane.join(file)).unwrap(),
                LaneFile::Absent => {}
            }
            let mut environment = vec![
                ("HOME".into(), home.as_os_str().to_owned()),
                (confine::CONFINED_VAR.into(), "1".into()),
                (
                    agent_runtime::settings::LANE_USER_SETTINGS_FILE_KEY.into(),
                    "".into(),
                ),
            ];
            environment.extend(
                row.named
                    .map(|file| ("KENDEX_ENV_FILE".into(), file.into())),
            );
            if let Some(configured) = row.configured {
                std::fs::write(
                    overseer.join("kendex.settings.toml"),
                    format!("[env]\nKENDEX_ENV_FILE = '{configured}'\n"),
                )
                .unwrap();
            }
            if let Some(lane_name) = row.lane_name {
                std::fs::write(
                    lane.join("kendex.settings.toml"),
                    format!("[env]\nKENDEX_ENV_FILE = '{lane_name}'\n"),
                )
                .unwrap();
                if row.selected_copy {
                    std::fs::write(lane.join(lane_name), LANE_COPY).unwrap();
                }
            }
            let project = if row.relaunch { &lane } else { &overseer };
            let settings = load(
                &Roots {
                    project: project.clone(),
                    common: overseer.clone(),
                },
                &environment,
                &Flags {
                    state_dir: Some(root.join("state")),
                    private_env: row.private_env,
                },
            )
            .unwrap();
            let composed = lane_mounts(
                row.answer,
                (
                    row.runtime.then_some(runtime_dir.as_path()),
                    &runtime_dir.join("user"),
                ),
                &settings,
                (row.item, row.tracker, false),
                (&lane, &[]),
                row.reader.then_some(reader.as_path()),
                Vec::new(),
            );
            match (row.outcome, composed) {
                (Outcome::Mount(text), Ok((mounts, views, UserSettings::NoLocation)))
                    if views.len() == 1 =>
                {
                    let stand_in = &views[0];
                    let mut expected = vec![private.canonicalize().unwrap()];
                    let linear_file = if row.selected_copy {
                        let lane_name = row.lane_name.unwrap();
                        expected.push(lane.join(lane_name).canonicalize().unwrap());
                        lane_name
                    } else {
                        file
                    };
                    if matches!(row.lane, LaneFile::Copied) {
                        expected.push(lane.join(file).canonicalize().unwrap());
                    }
                    let destinations: Vec<_> = mounts
                        .iter()
                        .map(|mount| mount.destination.clone())
                        .collect();
                    assert_eq!(destinations, expected, "{name}");
                    let expected_env = (row.item == "KEN-1" && row.tracker.is_none())
                        .then(|| ("KENDEX_ENV_FILE".to_owned(), linear_file.to_owned()));
                    assert_eq!(stand_in.linear_env(), expected_env, "{name}");
                    assert!(mounts.iter().all(|mount| !mount.writable), "{name}");
                    stand_in.write().unwrap();
                    for mount in mounts {
                        assert_eq!(mount.source, stand_in.stand_in, "{name}");
                        assert_eq!(std::fs::read(&mount.source).unwrap(), text, "{name}");
                    }
                }
                (Outcome::NoMount, Ok((mounts, views, user))) => {
                    assert!(mounts.is_empty() && views.is_empty(), "{name}");
                    assert_eq!(
                        user.locator(),
                        (row.answer == Answer::Confined).then(String::new),
                        "{name}"
                    );
                }
                (Outcome::Refused(key, cause), Err(error)) => {
                    assert_eq!(refusal(&error), (key, cause), "{name}");
                    if cause == Some("reader-exit") {
                        let crate::error::Error::Runtime(agent_runtime::Error::Refused {
                            fields,
                            ..
                        }) = &error
                        else {
                            panic!("{name}: expected a refusal");
                        };
                        assert!(
                            fields.contains(&("status".to_owned(), "3".to_owned())),
                            "{name}: {fields:?}"
                        );
                    }
                    if cause == Some("no-common-file") {
                        let entry = if row.selected_copy {
                            lane.join(row.lane_name.unwrap())
                        } else {
                            lane.join(file)
                        };
                        let crate::error::Error::Runtime(agent_runtime::Error::Refused {
                            fields,
                            ..
                        }) = error
                        else {
                            panic!("{name}: expected a refusal");
                        };
                        assert!(
                            fields.contains(&("path".to_owned(), entry.display().to_string())),
                            "{name}"
                        );
                        assert!(
                            fields
                                .iter()
                                .any(|(key, value)| *key == "fix" && !value.is_empty()),
                            "{name}"
                        );
                    }
                }
                (_, Ok((mounts, views, _))) => {
                    panic!(
                        "{name}: unexpected mounts {mounts:?} from {} views",
                        views.len()
                    );
                }
                (_, Err(error)) => panic!("{name}: an unexpected refusal {error}"),
            }
        }

        if relaunch {
            return;
        }

        // One overseer's lanes: one stand-in for its Linear items and one
        // for the rest, whatever the item.
        let [overseer, lane] = ["overseer", "lane"].map(|dir| root.join("shared").join(dir));
        for dir in [&overseer, &lane] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(overseer.join(".env.local"), WORKER).unwrap();
        std::os::unix::fs::symlink(overseer.join(".env.local"), lane.join(".env.local")).unwrap();
        let settings = load(
            &Roots {
                project: overseer.clone(),
                common: overseer.clone(),
            },
            &[("HOME".into(), root.join("home").into_os_string())],
            &Flags {
                state_dir: Some(root.join("state")),
                private_env: true,
            },
        )
        .unwrap();
        let [linear, linear_too, other, other_too] = ["KEN-1", "KEN-2", "issue-7", "verify-gh-8"]
            .map(|item| {
                let (_, views, _) = lane_mounts(
                    Answer::Confined,
                    (Some(&runtime_dir), &runtime_dir.join("user")),
                    &settings,
                    (item, None, false),
                    (&lane, &[]),
                    None,
                    Vec::new(),
                )
                .unwrap();
                assert_eq!(views.len(), 1);
                views.into_iter().next().unwrap().stand_in
            });
        assert_eq!(linear, linear_too);
        assert_eq!(other, other_too);
        assert_ne!(linear, other);
    }

    /// The scratch root a child of [`a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key`]
    /// runs its rows under.
    #[cfg(target_os = "linux")]
    const LANE_ROW_ROOT: &str = "ORCH_GRANTS_LANE_ROW_ROOT";

    #[test]
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant unsafe links in an isolated launch fixture"
    )]
    fn unsafe_user_settings_links_refuse_during_grant_preparation() {
        use crate::settings::{Flags, load};
        use agent_runtime::settings::Roots;
        use std::os::unix::fs::{lchown, symlink};

        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let foreign = base.join("foreign");
        let foreign_link = base.join("foreign-link");
        let uid = launch_uid(&base).unwrap();
        let (foreign, foreign_link) = if uid == 0 {
            std::fs::create_dir(&foreign).unwrap();
            symlink(&foreign, &foreign_link).unwrap();
            lchown(&foreign, Some(1), None).unwrap();
            lchown(&foreign_link, Some(1), None).unwrap();
            (foreign, foreign_link)
        } else {
            // Use only metadata on a standing link and target of another UID.
            (PathBuf::from("/"), PathBuf::from("/dev/fd"))
        };
        assert_ne!(foreign.symlink_metadata().unwrap().uid(), uid);
        assert!(foreign_link.symlink_metadata().unwrap().is_symlink());
        assert_ne!(foreign_link.symlink_metadata().unwrap().uid(), uid);

        for (row, directory_link, link_to, cause, shown) in [
            (
                "foreign-link",
                true,
                foreign_link.clone(),
                "settings-link-owner",
                Some(foreign_link),
            ),
            (
                "foreign-target",
                true,
                foreign.clone(),
                "settings-link-owner",
                Some(foreign),
            ),
            (
                "writable-link",
                false,
                "plain.toml".into(),
                "settings-link-writable",
                None,
            ),
            (
                "writable-target",
                false,
                "checkout/secret.toml".into(),
                "settings-link-writable",
                Some("checkout/secret.toml".into()),
            ),
            (
                "writable-beside-checkout",
                false,
                "configured/secret.toml".into(),
                "settings-link-writable",
                Some("configured/secret.toml".into()),
            ),
            (
                "target-covers-writable",
                true,
                "target".into(),
                "settings-link-writable",
                Some("target".into()),
            ),
            (
                "missing-file",
                false,
                "missing".into(),
                "unresolved-link",
                None,
            ),
            (
                "missing-directory",
                true,
                "missing".into(),
                "unresolved-link",
                None,
            ),
            (
                "file-is-directory",
                false,
                "target".into(),
                "not-file",
                None,
            ),
            (
                "directory-is-file",
                true,
                "plain.toml".into(),
                "not-directory",
                None,
            ),
            (
                "link-appears-before-write",
                false,
                "checkout/secret.toml".into(),
                "settings-link-changed",
                None,
            ),
            (
                "seat-alias-covers-mount",
                true,
                "dotfiles/target".into(),
                "settings-seat-alias-conflict",
                Some("seat/dotfiles/target".into()),
            ),
        ] {
            let root = base.join(row);
            let home = root.join("home");
            let checkout = root.join("checkout");
            let configured = root.join("configured");
            let granted_child = root.join("target/writable");
            let runtime = root.join("runtime");
            for dir in [&home, &checkout, &configured, &granted_child, &runtime] {
                std::fs::create_dir_all(dir).unwrap();
            }
            for path in [
                root.join("plain.toml"),
                checkout.join("secret.toml"),
                configured.join("secret.toml"),
            ] {
                std::fs::write(path, "[env]\nFIXTURE = 'invented'\n").unwrap();
            }
            let settings = load(
                &Roots {
                    project: checkout.clone(),
                    common: checkout.clone(),
                },
                &[
                    ("HOME".into(), home.into_os_string()),
                    ("ORCH_LANE_WRITABLE".into(), configured.into_os_string()),
                ],
                &Flags {
                    state_dir: Some(root.join("state")),
                    private_env: true,
                },
            )
            .unwrap();
            let selection = settings.user_settings_file().unwrap();
            let link = if directory_link {
                selection.parent().unwrap()
            } else {
                &selection
            };
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            let target = root.join(link_to);
            let late_link = row == "link-appears-before-write";
            let mut seat = SeatViews::default();
            if row == "seat-alias-covers-mount" {
                std::fs::create_dir_all(&target).unwrap();
                std::fs::write(target.join("env.toml"), "[env]\nFIXTURE = 'invented'\n").unwrap();
                seat.bind(root.join("dotfiles"), root.join("seat/dotfiles"), false);
                seat.bind(
                    runtime.clone(),
                    root.join("seat/dotfiles/target/session"),
                    true,
                );
            }
            if !late_link {
                symlink(&target, link).unwrap();
            }
            let mut grants = vec![checkout.clone()];
            match row {
                "writable-link" => grants.push(selection.parent().unwrap().to_path_buf()),
                "target-covers-writable" => grants.push(granted_child),
                _ => {}
            }
            let backing = runtime.join("view");
            let prepared = lane_mounts(
                Answer::Confined,
                (Some(&runtime), &backing),
                &settings,
                ("issue-7", None, false),
                (&checkout, &grants),
                None,
                seat.mounts,
            );
            let error = match prepared {
                Ok((_, _, user)) if late_link => {
                    symlink(target, link).unwrap();
                    user.write().expect_err("a late link must refuse")
                }
                Err(error) => error,
                Ok(_) => panic!("{row}: admitted unsafe settings link"),
            };
            assert_eq!(
                refusal(&error),
                ("lane-settings-unread", Some(cause)),
                "{row}"
            );
            let crate::error::Error::Runtime(agent_runtime::Error::Refused { fields, .. }) = error
            else {
                unreachable!()
            };
            let expected = shown.map_or_else(|| link.to_path_buf(), |path| root.join(path));
            assert_eq!(
                fields
                    .iter()
                    .find(|(name, _)| name == "path")
                    .map(|(_, value)| Path::new(value)),
                Some(expected.as_path()),
                "{row}"
            );
            assert!(!backing.exists());
            if row == "seat-alias-covers-mount" {
                std::fs::remove_file(link).unwrap();
                std::fs::create_dir(link).unwrap();
                let original_mounts = vec![
                    SeatMount {
                        source: link.to_path_buf(),
                        destination: root.join("seat/dotfiles/target"),
                        writable: false,
                    },
                    SeatMount {
                        source: runtime.clone(),
                        destination: root.join("seat/dotfiles/target/session"),
                        writable: true,
                    },
                ];
                for contents in [None, Some("[env]\nFIXTURE = 'invented'\n")] {
                    if let Some(contents) = contents {
                        std::fs::write(&selection, contents).unwrap();
                    }
                    let (mounts, _, _) = lane_mounts(
                        Answer::Confined,
                        (Some(&runtime), &backing),
                        &settings,
                        ("issue-7", None, false),
                        (&checkout, &grants),
                        None,
                        original_mounts.clone(),
                    )
                    .unwrap();
                    let mut expected = original_mounts.clone();
                    expected.push(SeatMount {
                        source: backing.clone(),
                        destination: link.to_path_buf(),
                        writable: false,
                    });
                    assert_eq!(mounts, expected, "ordinary settings contents {contents:?}");
                }
            }
        }
    }

    /// A first launch and a wall relaunch use real checkout roots and bwrap
    /// mounts. Run the fixture in a child because the wrapper reads the
    /// launching process's home and cache paths.
    #[test]
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "build a fixture worktree and check its sign-in with linear.sh inside bwrap"
    )]
    fn a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key() {
        use crate::settings::{Flags, load};
        use crate::watch::lanes::{self, Pass, Readers, WallRoute};
        use crate::watch::{Event, baseline::Baseline, hosted};
        use agent_runtime::confine::confinement;
        use agent_runtime::launch::{LaunchCommand, shell_quote};
        use agent_runtime::reading::Reading;
        use agent_runtime::settings::roots;
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::Command;
        use std::time::Instant;

        if let Some(expected) = std::env::var_os("FIXTURE_RUST_USER_DEFAULT") {
            let value =
                agent_runtime::settings::user_settings(&std::env::vars_os().collect::<Vec<_>>())
                    .unwrap();
            assert_eq!(
                value.get("FIXTURE_USER_DEFAULT").map(String::as_str),
                match expected.to_str().unwrap() {
                    "unset" => None,
                    v => Some(v),
                }
            );
            assert!(
                agent_runtime::confine::LINEAR_CREDENTIALS
                    .iter()
                    .all(|key| !value.contains_key(*key))
            );
            return;
        }

        const CASE: &str = "effects::grants::tests::a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key";
        let Some(base) = std::env::var_os(LANE_ROW_ROOT).map(PathBuf::from) else {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().canonicalize().unwrap();
            let home = base.join("root").join("home");
            let xdg = home.join("xdg");
            let physical_xdg = home.join("xdg-real");
            let tmp = base.join("tmp");
            for dir in [&physical_xdg, &tmp] {
                std::fs::create_dir_all(dir).unwrap();
            }
            std::os::unix::fs::symlink(&physical_xdg, &xdg).unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CASE, "--nocapture"])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", &home)
                .envs(
                    [
                        "XDG_CONFIG_HOME",
                        "XDG_DATA_HOME",
                        "XDG_STATE_HOME",
                        "XDG_CACHE_HOME",
                    ]
                    .map(|name| (name, &xdg)),
                )
                .env("TMPDIR", &tmp)
                .env(LANE_ROW_ROOT, &base)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            // The child ran this row and nothing else.
            assert!(
                out.status.success() && stdout.contains("test result: ok. 1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        };

        const CONTROLLER: &str = "LINEAR_API_KEY=controller-key-fixture\n";
        const STATE: &str = "ORCH_STATE_DIR=/fixture/state\n";
        const WORKER: &str = "LINEAR_WORKER_APP_TOKEN=worker-token-fixture\n";
        let text = format!("{CONTROLLER}{STATE}{WORKER}");
        let root = base.join("root");
        let runtime_dir = base.join("runtime");
        let [overseer, lane, home, bin] = ["overseer", "lane", "home", "bin"].map(|n| root.join(n));
        let ipc = root.join("ipc");
        let dotfiles = home.join("dotfiles");
        let linked_dir = dotfiles.join("user-settings");
        let external = dotfiles.join("external-settings");
        let external_file = external.join("personal.toml");
        let seat = home.join(".claude");
        let seat_dotfiles = seat.join("dotfiles");
        let seat_file = seat.join("personal.toml");
        for dir in [
            &runtime_dir,
            &overseer,
            &home,
            &bin,
            &ipc,
            &linked_dir,
            &external,
            &seat,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(&dotfiles, &seat_dotfiles).unwrap();
        std::os::unix::fs::symlink(&external_file, &seat_file).unwrap();
        std::fs::write(external.join("keep"), "external-neighbor").unwrap();
        let xdg = home.join("xdg");
        let user_settings = xdg.join("kendex/user-settings/env.toml");
        let user_dir = user_settings.parent().unwrap();
        let app = xdg.join("kendex/settings.toml");
        let account_policy = xdg.join("kendex/account-policy.env");
        std::fs::create_dir_all(app.parent().unwrap()).unwrap();
        std::fs::write(&app, "app-preference").unwrap();
        std::fs::write(&account_policy, "account-policy").unwrap();
        const USER: &str = "[env]\nLINEAR_API_KEY = 'user-controller-fixture'\nFIXTURE_USER_DEFAULT = 'user-default'\n";
        const CHANGED: &str = "[env]\nLINEAR_API_KEY = 'user-controller-fixture-changed'\nFIXTURE_USER_DEFAULT = 'changed-default'\n";
        let pane_config = home.join("pane-config");
        let pane_file = pane_config.join("kendex/user-settings/env.toml");
        std::fs::create_dir_all(pane_file.parent().unwrap()).unwrap();
        std::fs::write(&pane_file, "[env]\nFIXTURE_USER_DEFAULT = 'pane-default'\n").unwrap();
        // The overseer's own Linear sign-in store, which its linear.sh
        // fills when it signs in with the client pair.
        let store = xdg.join("kendex").join("linear-oauth");
        std::fs::create_dir_all(&store).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "gc.auto", "0"],
            &["config", "maintenance.auto", "false"],
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-qm",
                "fixture",
            ],
            &["worktree", "add", "-q", "--detach", lane.to_str().unwrap()],
        ] {
            let out = Command::new("git")
                .args(args)
                .current_dir(&overseer)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        let private = overseer.join(".env.local");
        let lane_file = lane.join(".env.local");
        // Linear answers as whoever the request's sign-in names.
        let curl = bin.join("curl");
        std::fs::write(
            &curl,
            "#!/bin/sh\nauth=$(sed -n 's/^header = \"Authorization: \\(.*\\)\"$/\\1/p')\nprintf '{\"data\":{\"viewer\":{\"id\":\"%s\",\"name\":\"stub\"}}}___HTTP_CODE___200' \"$auth\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let package = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../linear")
            .canonicalize()
            .unwrap();
        let linear = package.join("scripts/linear.sh");
        let test_exe = std::env::current_exe().unwrap();
        // With `GO` set, the lane reads once, says so, and reads again once
        // the host has acted, then names the token its file hands.
        let script = format!(
            r#"check() {{
  if grep -Eq '^LINEAR_(API_KEY|WORKER_APP_TOKEN)=' "$PRIVATE" ||
     {{ [ -e .env.local ] && grep -Eq '^LINEAR_(API_KEY|WORKER_APP_TOKEN)=' .env.local; }}; then exit 4; fi
  if cat "$STORE"/*.json 2>/dev/null | grep -q cached-controller-token; then exit 5; fi
  [ "$XDG_CONFIG_HOME" = "$PANE_CONFIG" ] || exit 8
  [ "$(cat "$APP_SETTINGS")" = app-preference ] || exit 8
  [ "$(cat "$ACCOUNT_POLICY")" = account-policy ] || exit 8
  [ "$EXPECTED_USER_DEFAULT" != unset ] || [ ! -e "$USER_SETTINGS" ] || exit 8
  for file in "$USER_SETTINGS" "${{1:-$RESOLVED_USER_SETTINGS}}" "${{SEAT_USER_SETTINGS-}}" "${{SEAT_USER_FILE-}}"; do
    if [ -f "$file" ] && grep -Fq user-controller-fixture "$file"; then
      printf 'unprojected user settings at %s\n' "$file"
      exit 8
    fi
  done
  for file in "${{SEAT_USER_SETTINGS-}}" "${{SEAT_USER_FILE-}}"; do
    [ -z "$file" ] || grep -q "FIXTURE_USER_DEFAULT.*$EXPECTED_USER_DEFAULT" "$file" || exit 8
  done
  if [ -n "${{EXTERNAL_NEIGHBOR-}}" ]; then
    [ "$(cat "$EXTERNAL_NEIGHBOR")" = external-neighbor ] || exit 8
  fi
  source "$USER_LOADER" || exit 9
  unset FIXTURE_USER_DEFAULT
  kendex_load_project_env "$PWD" -- FIXTURE_USER_DEFAULT || exit 10
  [ "${{FIXTURE_USER_DEFAULT-unset}}" = "$EXPECTED_USER_DEFAULT" ] || exit 11
  FIXTURE_RUST_USER_DEFAULT="$EXPECTED_USER_DEFAULT" "$TEST_EXE" --exact {CASE} >/dev/null || exit 12
  . "$PRIVATE" || exit 6
  printf 'state=%s\n' "${{ORCH_STATE_DIR-}}"
  case "${{LINEAR_APP_TOKEN-}}" in
    worker-token-fixture) echo token=worker ;;
    '') echo token=unset ;;
    *) exit 7 ;;
  esac
}}
check
if [ -n "${{GO-}}" ]; then
  : > "$READY"
  n=0
  until [ -e "$GO" ]; do n=$((n + 1)); [ "$n" -le 1200 ] || exit 3; sleep 0.05; done
  if [ -n "${{LINKED_USER_FILE-}}" ]; then
    # Replacing an external file detaches the cover at its original path.
    # A remapped ancestor can share that lapse. The selected path and the
    # direct seat bind of the cleaned file still read the projected values.
    grep -Fq "LINEAR_API_KEY = 'user-controller-fixture-changed'" "$RESOLVED_USER_SETTINGS" || exit 13
    SEAT_USER_SETTINGS= check "$USER_SETTINGS"
  else
    check
  fi
fi
exec bash {} auth-check 2>&1
"#,
            agent_runtime::launch::shell_quote(&linear.display().to_string())
        );
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let base_env: Vec<(String, String)> = [
            ("PATH", path.as_str()),
            ("HOME", home.to_str().unwrap()),
            ("LINEAR_RETRY_BASE_DELAY", "0"),
            ("PRIVATE", private.to_str().unwrap()),
            ("STORE", store.to_str().unwrap()),
            ("USER_SETTINGS", user_settings.to_str().unwrap()),
            ("APP_SETTINGS", app.to_str().unwrap()),
            ("ACCOUNT_POLICY", account_policy.to_str().unwrap()),
            ("PANE_CONFIG", pane_config.to_str().unwrap()),
            ("TEST_EXE", test_exe.to_str().unwrap()),
            (
                "USER_LOADER",
                linear
                    .parent()
                    .unwrap()
                    .join("lib/kendex-env.sh")
                    .to_str()
                    .unwrap(),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .chain(
            [
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
                "XDG_CACHE_HOME",
            ]
            .map(|k| (k.to_owned(), xdg.display().to_string())),
        )
        .collect();
        // What an operator's pane can export: each would outrank the
        // stand-in, or stand where it holds no token.
        let inherited = [
            ("LINEAR_APP_TOKEN", "inherited-app-token"),
            ("LINEAR_API_KEY", "inherited-api-key"),
            ("LINEAR_API_KEY_OVERRIDE", "inherited-override"),
            ("LINEAR_CLIENT_ID", "inherited-client"),
            ("LINEAR_CLIENT_SECRET", "inherited-secret"),
        ];
        let socket = root.join("tmux.sock");
        struct Tmux<'a>(&'a Path);
        impl Drop for Tmux<'_> {
            fn drop(&mut self) {
                let _ = Command::new("tmux")
                    .arg("-S")
                    .arg(self.0)
                    .arg("kill-server")
                    .output();
            }
        }
        let tmux = |args: &[&str]| {
            let out = Command::new("tmux")
                .arg("-S")
                .arg(&socket)
                .args(args)
                .env_clear()
                .envs(base_env.iter().cloned())
                .envs(inherited)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "tmux {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "fixture",
            "exec sleep 600",
        ]);
        let _server = Tmux(&socket);
        tmux(&[
            "set-environment",
            "-t",
            "fixture",
            "XDG_CONFIG_HOME",
            pane_config.to_str().unwrap(),
        ]);

        let sequence = std::cell::Cell::new(0);
        let writable = vec![lane.clone(), ipc.clone()];
        let launch = |cwd: &Path, item: &str, row: &str| {
            let roots = roots(cwd).unwrap();
            assert_eq!(roots.project, cwd);
            assert_eq!(roots.common, overseer);
            let settings = load(
                &roots,
                &[
                    ("HOME".into(), home.as_os_str().to_owned()),
                    ("XDG_CONFIG_HOME".into(), xdg.as_os_str().to_owned()),
                ],
                &Flags {
                    state_dir: Some(root.join("state")),
                    private_env: true,
                },
            )
            .unwrap();
            let id = sequence.get() + 1;
            sequence.set(id);
            let backing = runtime_dir.join(format!("user-view-{id}"));
            let mut seat_mounts = SeatViews::default();
            if matches!(row, "linked-user-file" | "linked-user-directory") {
                let seat_home = runtime_dir.join(format!("seat-home-{id}"));
                std::fs::create_dir(&seat_home).unwrap();
                seat_mounts.bind(seat_home, seat.clone(), true);
                seat_mounts.bind(
                    place(&LinkRecords::default(), &seat_dotfiles).unwrap(),
                    seat_dotfiles.clone(),
                    false,
                );
                if row == "linked-user-file" {
                    seat_mounts.bind(
                        place(&LinkRecords::default(), &seat_file).unwrap(),
                        seat_file.clone(),
                        false,
                    );
                }
            }
            let seat_mount_count = seat_mounts.mounts.len();
            let (mounts, views, user) = lane_mounts(
                Answer::Confined,
                (Some(&runtime_dir), &backing),
                &settings,
                (item, None, false),
                (&lane, &writable),
                None,
                seat_mounts.mounts,
            )
            .unwrap_or_else(|error| panic!("{row}: {error}"));
            assert_eq!(views.len(), 1);
            for view in &views {
                view.write().unwrap();
            }
            let user_binds = user.write().unwrap();
            (mounts, views, settings, user, user_binds, seat_mount_count)
        };

        let check_lapse = |item: &str,
                           settings: &Settings,
                           binds: Value,
                           path: &Path,
                           replace: &dyn Fn(),
                           remove: bool| {
            let now = 1_800_000_000;
            let at = agent_runtime::clock::iso_utc(now);
            let fleet_path = root.join("workflow-state-oversee.json");
            let mut doc = serde_json::from_value(json!({"lanes": [{
                "item": item, "harness": "claude", "status": "preparing",
            }]}))
            .unwrap();
            let mut intent = serde_json::from_value(json!({
                "id": "launch", "op": "launch-session", "target": item,
                "outcome": "not-started", "created_at": at,
            }))
            .unwrap();
            let outcome = serde_json::from_value(json!({
                "intent_id": "launch", "outcome": "confirmed",
                "observation": {(PRIVATE_SETTINGS_BINDS): binds},
            }))
            .unwrap();
            let stale = crate::ops::outcome_arm(
                &fleet_path,
                &mut doc,
                &mut intent,
                &outcome,
                &at,
                true,
                &mut Default::default(),
            )
            .unwrap();
            assert!(stale.is_none());
            std::fs::write(&fleet_path, serde_json::to_vec(&doc).unwrap()).unwrap();
            let fleet = lanes::read_fleet(&fleet_path).unwrap();
            let watch = settings.watch.get().unwrap();
            let pass = Pass {
                fleet: &fleet,
                fleet_path: &fleet_path,
                readers: &Readers {
                    pane: &|_, _, _, _| Reading::Gone,
                    ..Readers::kernel()
                },
                baseline: &Baseline::default(),
                settings: &watch,
                now,
                session: None,
                own_panes: &[],
                state_dir: &root,
                claim_store: &settings.claim_store,
                account_state: &settings.account_state,
                scripts: &bin,
                copilot_home: None,
                server: None,
                route: &WallRoute {
                    relaunch: watch.wall_relaunch,
                    preference: None,
                    host: Ok(None),
                    walk: &|_, _| panic!("unexpected account walk"),
                    halted: &|_| panic!("unexpected halt read"),
                    exited: &|_| panic!("unexpected exit read"),
                    start: &|_| panic!("unexpected relaunch"),
                },
                wall_pauses: &|_| panic!("unexpected wall write"),
                hosted: &hosted::Reads {
                    gh: &bin.join("unused-gh"),
                    roster: &|| panic!("unexpected roster read"),
                    project: &lane,
                    reads: &settings.reads,
                },
            };
            let lapses = || {
                let out = lanes::observe(&pass);
                assert_eq!(out.failed, None);
                out.events
                    .into_iter()
                    .filter(|event| matches!(event, Event::LaneSettingsLapse { .. }))
                    .collect::<Vec<_>>()
            };
            assert!(lapses().is_empty());
            replace();
            let lapse = |unread| {
                vec![Event::LaneSettingsLapse {
                    path: path.to_path_buf(),
                    unread,
                    lanes: vec![item.to_owned()],
                }]
            };
            assert_eq!(lapses(), lapse(false));
            if remove {
                std::fs::remove_file(path).unwrap();
                assert_eq!(lapses(), lapse(true));
            }
        };

        enum LaneFile {
            Absent,
            Copied,
            Linked,
        }

        let lane_settings_file = lane.join("kendex.settings.toml");
        for (row, file, user_target, item, credential, actor) in [
            (
                "unlinked",
                LaneFile::Absent,
                &user_settings,
                "issue-7",
                "unset",
                None,
            ),
            (
                "copied",
                LaneFile::Copied,
                &user_settings,
                "KEN-1",
                "app-token",
                Some("Bearer worker-token-fixture"),
            ),
            (
                "linked",
                LaneFile::Linked,
                &user_settings,
                "KEN-1",
                "app-token",
                Some("Bearer worker-token-fixture"),
            ),
            (
                "linked-user-file",
                LaneFile::Linked,
                &external_file,
                "KEN-1",
                "app-token",
                Some("Bearer worker-token-fixture"),
            ),
            (
                "linked-user-directory",
                LaneFile::Linked,
                &linked_dir.join("env.toml"),
                "KEN-1",
                "app-token",
                Some("Bearer worker-token-fixture"),
            ),
        ] {
            let linked_file = user_target == &external_file;
            if user_target != &user_settings {
                std::fs::remove_file(&user_settings).unwrap();
                if linked_file {
                    std::os::unix::fs::symlink(user_target, &user_settings).unwrap();
                } else {
                    std::fs::remove_dir(user_dir).unwrap();
                    std::os::unix::fs::symlink(&linked_dir, user_dir).unwrap();
                }
            }
            std::fs::write(&private, &text).unwrap();
            match file {
                LaneFile::Absent => {}
                LaneFile::Copied => {
                    std::fs::write(
                        &lane_file,
                        "ORCH_STATE_DIR=/fixture/old\nLINEAR_WORKER_APP_TOKEN=stale-worker-fixture\n",
                    )
                    .unwrap();
                    std::fs::write(
                        &lane_settings_file,
                        "[env]\nKENDEX_ENV_FILE = 'absent-private.env'\n",
                    )
                    .unwrap();
                }
                LaneFile::Linked => std::os::unix::fs::symlink(&private, &lane_file).unwrap(),
            }
            for cwd in [&overseer, &lane] {
                let absent = matches!(file, LaneFile::Absent);
                if absent {
                    if user_settings.exists() {
                        std::fs::remove_file(&user_settings).unwrap();
                    }
                    if user_dir.exists() {
                        std::fs::remove_dir(user_dir).unwrap();
                    }
                } else {
                    std::fs::create_dir_all(user_dir).unwrap();
                    std::fs::write(user_target, USER).unwrap();
                }
                let (mounts, views, settings, user, user_binds, seat_mount_count) =
                    launch(cwd, item, row);
                let stand_in = &views[0];
                let linear_env = stand_in.linear_env();
                let bound = &stand_in.stand_in;
                let mut expected = Vec::new();
                if seat_mount_count != 0 {
                    expected.extend([seat.clone(), seat_dotfiles.clone()]);
                    if linked_file {
                        expected.push(seat_file.clone());
                    }
                }
                expected.push(private.canonicalize().unwrap());
                if matches!(file, LaneFile::Copied) {
                    expected.push(lane_file.canonicalize().unwrap());
                }
                expected.push(user_dir.canonicalize().unwrap());
                if linked_file {
                    expected.push(user_target.clone());
                    expected.push(seat_dotfiles.join("external-settings/personal.toml"));
                } else if seat_mount_count != 0 {
                    expected.push(seat_dotfiles.join("user-settings"));
                }
                let destinations: Vec<_> = mounts
                    .iter()
                    .map(|mount| mount.destination.clone())
                    .collect();
                assert!(
                    mounts[seat_mount_count..]
                        .iter()
                        .all(|mount| !mount.writable),
                    "{row} from {cwd:?}"
                );
                let grants = Grants {
                    readable: Vec::new(),
                    writable: writable.clone(),
                    seats: Vec::new(),
                    seat_mounts: mounts,
                    shared_sqlite: None,
                    network: None,
                    // Keep the script package reachable when scratch is under /tmp.
                    read_only: vec![
                        package.clone(),
                        test_exe.clone(),
                        app.clone(),
                        account_policy.clone(),
                        bin.clone(),
                        overseer.clone(),
                        linked_dir.clone(),
                        external.clone(),
                    ],
                    runtime_dir: Some(runtime_dir.clone()),
                    sockets: Vec::new(),
                    desktop: false,
                    kvm: false,
                    gh_token: None,
                    copilot_token: None,
                    unconfined: None,
                    launcher: None,
                    file: root.join("grants.json"),
                };
                let confinement = confinement(Host::Linux, Harness::Claude, &grants).unwrap();
                let waits = !matches!(file, LaneFile::Copied) && cwd == &lane;
                let ready = ipc.join(format!("{row}-ready"));
                let go = ipc.join(format!("{row}-go"));
                let output = root.join(format!("pane-{}.log", sequence.get()));
                let status_file = output.with_extension("exit");
                let mut env =
                    std::collections::BTreeMap::from_iter(linear_env.into_iter().chain(user.env()));
                env.insert(
                    "EXPECTED_USER_DEFAULT".into(),
                    if absent { "unset" } else { "user-default" }.into(),
                );
                env.insert(
                    "RESOLVED_USER_SETTINGS".into(),
                    user_target.display().to_string(),
                );
                if seat_mount_count != 0 {
                    let alias = user_target.strip_prefix(&dotfiles).unwrap();
                    env.insert(
                        "SEAT_USER_SETTINGS".into(),
                        seat_dotfiles.join(alias).display().to_string(),
                    );
                }
                if linked_file {
                    env.extend([
                        ("LINKED_USER_FILE".into(), "1".into()),
                        ("SEAT_USER_FILE".into(), seat_file.display().to_string()),
                        (
                            "EXTERNAL_NEIGHBOR".into(),
                            external.join("keep").display().to_string(),
                        ),
                    ]);
                }
                if waits {
                    env.extend([
                        ("READY".to_owned(), ready.display().to_string()),
                        ("GO".to_owned(), go.display().to_string()),
                    ]);
                }
                let command = LaunchCommand {
                    program: "/bin/bash".into(),
                    args: vec!["-c".into(), script.clone()],
                    env,
                    env_remove: Vec::new(),
                    env_files: Default::default(),
                    cwd: lane.clone(),
                    brief_arg: None,
                    brief_path: None,
                    confinement: Some(confinement),
                    copilot_model_list_unavailable: None,
                };
                let start = command.prepare_tmux().unwrap();
                start.publish_inputs().unwrap();
                tmux(&[
                    "new-window",
                    "-d",
                    "-t",
                    "fixture:",
                    "-c",
                    lane.to_str().unwrap(),
                    &format!(
                        "({}) >{} 2>&1; printf '%s\\n' \"$?\" >{}",
                        start.line,
                        shell_quote(output.to_str().unwrap()),
                        shell_quote(status_file.to_str().unwrap()),
                    ),
                ]);
                let mut host_text = text.clone();
                let deadline = Instant::now() + Duration::from_secs(60);
                if waits {
                    while !ready.exists() {
                        if status_file.exists() || Instant::now() > deadline {
                            panic!(
                                "{row} from {cwd:?}: the lane never read: {}",
                                std::fs::read_to_string(&output).unwrap_or_default(),
                            );
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let replacement = user_target.with_extension("replacement");
                    let rotate = || {
                        std::fs::write(&replacement, CHANGED).unwrap();
                        std::fs::rename(&replacement, user_target).unwrap();
                    };
                    if linked_file {
                        check_lapse(
                            item,
                            &settings,
                            settings_binds(&views, &user_binds),
                            user_target,
                            &rotate,
                            false,
                        );
                    } else {
                        if user_dir.is_symlink() {
                            let point = |target: &Path| {
                                std::fs::remove_file(user_dir).unwrap();
                                std::os::unix::fs::symlink(target, user_dir).unwrap();
                            };
                            check_lapse(
                                item,
                                &settings,
                                settings_binds(&views, &user_binds),
                                user_dir,
                                &|| point(&external),
                                false,
                            );
                            point(&linked_dir);
                        }
                        rotate();
                    }
                    if !absent {
                        // The running lane also keeps its private-file token
                        // when another launch updates the shared stand-in.
                        std::fs::write(
                            store.join("fixture.json"),
                            "{\"access_token\":\"cached-controller-token\"}\n",
                        )
                        .unwrap();
                        host_text = format!(
                            "{CONTROLLER}{STATE}LINEAR_WORKER_APP_TOKEN=rotated-token-fixture\n"
                        );
                        std::fs::write(&private, &host_text).unwrap();
                    }
                    let (_, next_private, _, next_user, _, _) = launch(&overseer, item, row);
                    assert_eq!(&next_private[0].stand_in, bound);
                    let UserSettings::View(view) = next_user else {
                        panic!("next user view")
                    };
                    let next =
                        agent_runtime::settings::settings_file(&view.backing.join("env.toml"))
                            .unwrap();
                    assert!(
                        next.iter().any(|(key, value)| key == "FIXTURE_USER_DEFAULT"
                            && value == "changed-default")
                    );
                    std::fs::write(&go, "").unwrap();
                }
                let status = loop {
                    if let Ok(status) = std::fs::read_to_string(&status_file)
                        && let Ok(status) = status.trim().parse::<i32>()
                    {
                        break status;
                    }
                    assert!(Instant::now() < deadline, "{row}: no pane status");
                    std::thread::sleep(Duration::from_millis(20));
                };
                let stdout = std::fs::read_to_string(&output).unwrap();
                let shown = format!("{row} from {cwd:?}: status={status} {stdout}");
                let token = if actor.is_some() {
                    "token=worker"
                } else {
                    "token=unset"
                };
                let reads = ["state=/fixture/state", token].repeat(if waits { 2 } else { 1 });
                assert_eq!(
                    stdout.lines().take(reads.len()).collect::<Vec<_>>(),
                    reads,
                    "{shown}"
                );
                assert_eq!(destinations, expected, "{row} from {cwd:?}");
                let answer = stdout
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .next_back()
                    .expect(&shown);
                assert_eq!(status == 0, actor.is_some(), "{shown}");
                assert_eq!(answer["ok"].as_bool(), Some(actor.is_some()), "{shown}");
                assert_eq!(answer["credential"].as_str(), Some(credential), "{shown}");
                assert_eq!(answer["actor"]["id"].as_str(), actor, "{shown}");
                assert_eq!(std::fs::read_to_string(&private).unwrap(), host_text);
                if absent && !waits {
                    assert!(!user_settings.exists());
                } else {
                    assert_eq!(
                        std::fs::read_to_string(&user_settings).unwrap(),
                        if waits { CHANGED } else { USER }
                    );
                }
                if waits && matches!(file, LaneFile::Linked) && user_target == &user_settings {
                    check_lapse(
                        item,
                        &settings,
                        settings_binds(&views, &user_binds),
                        &private,
                        &|| {
                            let replacement = root.join("new-private");
                            std::fs::write(&replacement, "OTHER=1\n").unwrap();
                            std::fs::rename(&replacement, &private).unwrap();
                        },
                        true,
                    );
                }
            }
            if !matches!(file, LaneFile::Absent) {
                std::fs::remove_file(&lane_file).unwrap();
            }
            if matches!(file, LaneFile::Copied) {
                std::fs::remove_file(&lane_settings_file).unwrap();
            }
        }
    }
}
