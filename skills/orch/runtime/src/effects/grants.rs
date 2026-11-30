//! A local lane's grants: what its harness and everything it starts may
//! write inside agent-runtime's wrapper, derived at each launch from the
//! lane's request, its record and the settings, and the lane's private
//! folder the launch hands it files through. The kernel holds them; the
//! launch record names the answer, the seats and the token's handing.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use agent_runtime::accounts::usage::CLAUDE_CREDENTIALS_FILE;
use agent_runtime::confine::{self, Answer, Cause, Grants, Host, SeatMount};
use agent_runtime::effects::{Operation, prepare::LaunchHome};
use agent_runtime::harness::{Harness, HomeWrites};
use agent_runtime::session::{
    CLAUDE_PROJECT_NAME_VAR, CLAUDE_PROJECTS, COPILOT_SESSION_STATE, claude_owned_key, claude_slug,
};
use agent_runtime::trust::CLAUDE_STATE_FILE;
use serde_json::{Value, json};

use super::refused;
use crate::error::Result;
use crate::settings::{LANE_GITHUB_TOKEN_FILE_KEY, Settings};
use crate::state::Lane;

/// The grants as JSON, the lane's to read.
const GRANTS_FILE: &str = "grants.json";

/// The token file name, also used to clean up launches made before the move.
pub(crate) const GH_TOKEN_FILE: &str = "gh-token";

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
const SEAT_MOUNTS: &str = "kendex-seat-mounts";

fn grant_folder(launch: &str) -> Result<String> {
    if launch.contains(['/', '\0']) {
        return Err(refused("grant-launch-id", &[]));
    }
    Ok(format!("kendex-lane-grants-{launch}"))
}

/// The second-opinion roster where the setting names none: `DEFAULT_MODELS`
/// in `skills/second-opinion/scripts/second-opinion`, copied because the
/// runtime cannot read the script's shell variable. The
/// `the_default_roster_is_second_opinion_s` test keeps the two equal.
const DEFAULT_REVIEW_TARGETS: &str = "claude codex pi-copilot pi-copilot-gpt";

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
/// grants stand.
pub(super) struct Granted {
    pub grants: Grants,
    pub answer: Answer,
    /// The empty settings files, hook registrations and per-worktree git
    /// configuration a read-only carve-out needs where none stands: bwrap
    /// refuses a carve-out whose file is absent, and a folder left writable
    /// there lets the lane write settings, hooks or git configuration that
    /// run in the operator's next session.
    missing: Vec<(PathBuf, &'static str)>,
    usage: Option<PathBuf>,
    /// The item's own folder of the state directory, made before the window
    /// so its bind stands.
    item_dir: PathBuf,
    /// The folders made where absent so their binds stand: the read-only
    /// ones a lane could otherwise plant (kendex's folder under the cache
    /// folder, the shared runtime cache, the launch records' under the
    /// common git folder and a Codex seat's command rules), and a read-only
    /// seat's session folders, which the harness could not make there.
    kept: Vec<PathBuf>,
    view_dirs: Vec<PathBuf>,
    view_links: Vec<(PathBuf, PathBuf)>,
    claude_key: Option<String>,
    implicit_claude_home: Option<PathBuf>,
    /// The folders `ORCH_LANE_WRITABLE` granted.
    lane_writable: Vec<PathBuf>,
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
    private: Option<PathBuf>,
    live_token: Option<PathBuf>,
    lane_path: Option<String>,
    bound_repo: Option<String>,
    pi_bridge: Option<PathBuf>,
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
/// the pi-hooks carrier's hook registrations holding no hook, Codex's
/// command rules folder holding no rule and the carrier's hook scripts
/// folder holding no script. `None` for an entry left absent.
fn absent_form(harness: Harness, entry: &str) -> Option<AbsentForm> {
    match (harness, entry) {
        (Harness::Codex, "hooks.json") | (Harness::Pi, "kendex/hooks.json") => {
            Some(AbsentForm::File(EMPTY_HOOKS))
        }
        (Harness::Codex, "rules") | (Harness::Pi, "kendex/hooks") => Some(AbsentForm::Folder),
        _ => None,
    }
}

/// The harnesses whose accounts the lane's second opinion can run on: each
/// roster entry's, the stock Copilot entries Copilot's, and none of the
/// lane's own Claude or Codex, since the review never dispatches to the
/// session's own model. An entry of another harness names no seat.
fn review_harnesses(roster: Option<&str>, lane: Harness) -> Vec<Harness> {
    let mut harnesses = Vec::new();
    for entry in roster
        .unwrap_or(DEFAULT_REVIEW_TARGETS)
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::to_ascii_lowercase)
    {
        let harness = match entry.as_str() {
            "claude" => Harness::Claude,
            "codex" => Harness::Codex,
            name if name == "copilot" || name.starts_with("pi-copilot") => Harness::Copilot,
            _ => continue,
        };
        let own = harness == lane && matches!(lane, Harness::Claude | Harness::Codex);
        if !own && !harnesses.contains(&harness) {
            harnesses.push(harness);
        }
    }
    harnesses
}

/// A path as the kernel resolves it, so a bind names the folder a link
/// leads to; `None` for one that does not stand.
fn resolved(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn runtime_overlap(runtime: &Path, source: &Path) -> bool {
    source.starts_with(runtime) || runtime.starts_with(source)
}

fn runtime_overlap_refusal() -> crate::error::Error {
    refused("grant-runtime-overlap", &[("key", RUNTIME_DIR_VAR)])
}

/// Where a read-only grant binds. A path that stands as a link binds the
/// file it leads to, read-only at that file's own path: bwrap mounts on no
/// link, and the harness reads through the link to the bound file. A
/// read-only bind grants no write wherever its file lies, and the
/// carve-outs follow every writable bind, so a target inside a writable
/// grant stays read-only too. The target binds wherever it lies, outside
/// the seat included: an operator's seat links its settings to the
/// operator's own, which the seat already reads. A link whose target cannot
/// be read, absent or refused, refuses `grant-link-unreadable` naming the
/// link: the harness could not read through it, and the lane could make an
/// absent target. Any other path binds where it stands, or where
/// [`Granted::write`] makes it.
fn read_only_bind(path: PathBuf) -> Result<PathBuf> {
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(&path)
            .and_then(|target| std::fs::File::open(&target).map(|_| target))
            .map_err(|e| {
                refused(
                    "grant-link-unreadable",
                    &[
                        ("path", &path.display().to_string()),
                        ("cause", &e.to_string()),
                    ],
                )
            }),
        Ok(_) | Err(_) => Ok(path),
    }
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

/// Where a read-only seat's session folder binds writable: a link binds the
/// folder it leads to, at that folder's own path, since bwrap mounts on no
/// link; one absent is made before the window. A link whose target does
/// not stand refuses `grant-link-unreadable` naming the link, and one that
/// cannot be read `grant-seats-unread`.
fn seat_folder(path: PathBuf, made: &mut Vec<PathBuf>) -> Result<PathBuf> {
    let failed = |key: &'static str, e: std::io::Error| {
        refused(
            key,
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    };
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            std::fs::canonicalize(&path).map_err(|e| failed("grant-link-unreadable", e))
        }
        Ok(_) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            made.push(path.clone());
            Ok(path)
        }
        Err(e) => Err(failed("grant-seats-unread", e)),
    }
}

#[derive(Default)]
struct SeatViews {
    mounts: Vec<SeatMount>,
    directories: Vec<PathBuf>,
    links: Vec<(PathBuf, PathBuf)>,
    shared_dirs: Vec<PathBuf>,
    private_targets: Vec<PathBuf>,
}

struct ClaudeProject<'a> {
    cwd: &'a Path,
    repository: &'a Path,
    key: &'a str,
}

impl SeatViews {
    fn bind(&mut self, source: PathBuf, destination: PathBuf, writable: bool) {
        self.mounts.push(SeatMount {
            source,
            destination,
            writable,
        });
    }

    fn add(
        &mut self,
        operation: &Operation,
        view_root: &Path,
        seat: &Path,
        kind: Harness,
        project: &ClaudeProject,
        implicit_state: Option<&Path>,
    ) -> Result<()> {
        let mut key = DefaultHasher::new();
        seat.hash(&mut key);
        let backing = view_root.join(format!("{:016x}", key.finish()));
        let home = backing.join("home");
        self.directories.extend([backing.clone(), home.clone()]);
        self.bind(home.clone(), seat.to_path_buf(), true);
        let shared = match kind {
            Harness::Claude => CLAUDE_PROJECTS,
            Harness::Copilot => COPILOT_SESSION_STATE,
            Harness::Codex | Harness::Pi => unreachable!("this harness uses its existing grants"),
        };
        let local = match kind.home_writes() {
            HomeWrites::Folders(folders) if kind == Harness::Claude => folders,
            HomeWrites::Folders(_) | HomeWrites::Whole(_) => &[],
        };
        for path in seat_entries(seat)? {
            let name = path.file_name().and_then(|name| name.to_str());
            if implicit_state.is_some() && name == Some(CLAUDE_STATE_FILE) {
                continue;
            }
            if kind == Harness::Claude
                && name == Some(CLAUDE_CREDENTIALS_FILE)
                && std::fs::symlink_metadata(&path)
                    .map_err(|e| seat_read_failed(&path, e))?
                    .is_file()
            {
                // Host renewal renames a new file over the credential. A
                // directory bind keeps that replacement visible without
                // granting the lane a write to the account.
                let account = view_root
                    .with_file_name(SEAT_MOUNTS)
                    .join(backing.file_name().expect("seat view key"));
                self.bind(seat.to_path_buf(), account.clone(), false);
                self.links.push((
                    home.join(CLAUDE_CREDENTIALS_FILE),
                    account.join(CLAUDE_CREDENTIALS_FILE),
                ));
                continue;
            }
            if name.is_some_and(|name| name == shared || local.contains(&name)) {
                if let Some(target) = resolved(&path).filter(|target| !target.starts_with(seat)) {
                    self.private_targets.push(target);
                }
                continue;
            }
            self.bind(read_only_bind(path.clone())?, path, false);
        }
        if let Some(path) = implicit_state
            && path.try_exists().map_err(|e| seat_read_failed(path, e))?
        {
            self.bind(
                read_only_bind(path.to_path_buf())?,
                seat.join(CLAUDE_STATE_FILE),
                false,
            );
        }
        if kind == Harness::Claude {
            self.claude_projects(operation, seat, &backing, project)?;
        } else {
            let destination = seat.join(shared);
            let source = seat_folder(destination.clone(), &mut self.shared_dirs)?;
            self.bind(source, destination, true);
        }
        Ok(())
    }

    fn claude_projects(
        &mut self,
        operation: &Operation,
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
        let source = seat_folder(projects.clone(), &mut self.shared_dirs)?;
        self.bind(source.clone(), projects.clone(), false);
        let destination = projects.join(key);
        let project_path = source.join(key);
        operation.check_claude_project(&project_path, cwd)?;
        let project = seat_folder(project_path, &mut self.shared_dirs)?;
        self.bind(project.clone(), destination.clone(), true);
        let local = backing.join("memory");
        self.directories.push(local.clone());

        // Claude rejects a fresh --session-id when its transcript already
        // exists. The shared directory lets it create the transcript itself.
        self.claude_memory(seat, cwd, &project, destination, &local, true)?;
        let memory_slug = claude_slug(repository);
        if memory_slug != key {
            let memory = seat_folder(source.join(&memory_slug), &mut self.shared_dirs)?;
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
        let mut memory_at = destination.join("memory");
        match std::fs::symlink_metadata(&memory) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = std::fs::read_link(&memory).map_err(|e| seat_read_failed(&memory, e))?;
                // Masking a target leaves its link renameable in a shared
                // transcript directory. A read-only project holds its links.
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
                    // An absolute target needs its own name before bwrap
                    // switches its root.
                    memory_at = read_only_bind(memory)?;
                    if seat.starts_with(&memory_at) || cwd.starts_with(&memory_at) {
                        return Err(refused(
                            "grant-memory-link",
                            &[("path", &memory_at.display().to_string())],
                        ));
                    }
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.shared_dirs.push(memory),
            Err(e) => return Err(seat_read_failed(&memory, e)),
        }
        self.bind(local.to_path_buf(), memory_at, true);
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

/// Confined launches give the lane its checkout, item records, caches and
/// seat views. Each view projects standing entries read-only and binds the
/// session data the host observes. Pi workers take the ordinary seat grants.
///
/// The checkout's tmp must stay inside it so its own caches and views
/// cannot write another lane's files. Read-only lanes write only their tmp.
#[allow(
    clippy::disallowed_methods,
    reason = "the launcher reads the paths and credential source before preparing any mounts"
)]
pub(super) fn of(
    operation: &Operation,
    settings: &Settings,
    mail_root: &Path,
    harness: Harness,
    account: Option<&Path>,
    homes: &LaunchHome,
    lane: &Lane,
) -> Result<Granted> {
    let item = crate::marker::item_name(&lane.item)?;
    // The display and the read-only checkout are the record's: a relaunch
    // or a recovery keeps what the first launch was granted.
    let desktop = lane
        .extra
        .get("desktop")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let checkout = crate::marker::checkout(mail_root)?;
    let root = resolved(&checkout.root).unwrap_or_else(|| checkout.root.clone());
    let answer = confine::answer(Host::this(), harness);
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
    let mut writable = vec![if lane.read_only {
        own_tmp
    } else {
        root.clone()
    }];
    let mut read_only = Vec::new();
    let mut kept = Vec::new();
    let mut missing = Vec::new();
    if let Some(common) = resolved(&checkout.common) {
        if !lane.read_only && !common.starts_with(&root) {
            writable.push(common.clone());
        }
        for name in ["hooks", "config"] {
            if std::fs::symlink_metadata(common.join(name)).is_ok() {
                read_only.push(common.join(name));
            }
        }
        // The main checkout's per-worktree configuration, which git reads
        // there under `extensions.worktreeConfig` (the worktree package
        // sets it): a `core.fsmonitor` planted in it runs at the operator's
        // next `git status` in that checkout. An empty one is written where
        // none stands, so the lane cannot make one.
        let worktree_config = common.join("config.worktree");
        if std::fs::symlink_metadata(&worktree_config).is_err() {
            missing.push((worktree_config.clone(), ""));
        }
        read_only.push(worktree_config);
        // The launcher alone writes these: a marker names the root another
        // lane's hook resolves.
        for name in ["lane-mail", "lane-launch"] {
            read_only.push(common.join(name));
            kept.push(common.join(name));
        }
    }
    let state = resolved(&settings.state_dir).unwrap_or_else(|| settings.state_dir.clone());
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
        if let Some(home) = home.and_then(resolved) {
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
    let review = review_harnesses(settings.review_targets.as_deref(), harness);
    for (kind, dir) in configured {
        if review.contains(&kind)
            && let Some(dir) = resolved(Path::new(&dir))
        {
            seats.push((dir, kind));
        }
    }
    let private = folder(&root, item);
    let mut seat_paths = Vec::new();
    let seat_views = answer == Answer::Confined && harness != Harness::Pi;
    if seat_views {
        seats.sort_by_key(|(seat, _)| seat.components().count());
    }
    let uses_view = |kind| seat_views && matches!(kind, Harness::Claude | Harness::Copilot);
    seats.retain(|(seat, _)| {
        if seat_paths.contains(seat) {
            return false;
        }
        seat_paths.push(seat.clone());
        true
    });
    for (seat, kind) in &seats {
        let kind = *kind;
        if uses_view(kind) {
            continue;
        }
        let (name, empty) = settings_file(kind);
        let file = seat.join(name);
        let stands = std::fs::symlink_metadata(&file).is_ok();
        match kind.home_writes() {
            // The settings stay read-only where they stand: a link's target
            // can lie inside a writable grant.
            HomeWrites::Folders(folders) => {
                if stands {
                    read_only.push(file);
                }
                for folder in folders {
                    writable.push(seat_folder(seat.join(folder), &mut kept)?);
                }
            }
            HomeWrites::Whole(code) => {
                writable.push(seat.clone());
                if !stands {
                    missing.push((file.clone(), empty));
                }
                read_only.push(file);
                // A code entry binds read-only only where it stands, or
                // where the launch writes its empty form: every bwrap mount
                // over an absent one makes its mount point in the home on
                // the host, and Pi stops at start over an empty `hooks/`.
                // The lane can make any other that is absent.
                for entry in code {
                    if let Some(folder) = Path::new(entry)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        hold_folder(seat.join(folder), &mut writable, &mut kept)?;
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
            }
        }
    }
    let home = settings
        .home
        .as_deref()
        .map(PathBuf::from)
        .filter(|h| h.is_absolute());
    let lane_writable = lane_writable(
        settings.lane_writable.as_deref(),
        home.as_deref(),
        &seat_paths,
    )?;
    writable.extend(lane_writable.iter().cloned());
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
    for protected in kendex_cache(home.as_deref()).iter().chain(&shared_cache) {
        if writable
            .iter()
            .chain(&seat_paths)
            .any(|grant| protected.starts_with(grant) || grant.starts_with(protected))
        {
            read_only.push(protected.clone());
            kept.push(protected.clone());
        }
    }
    let linked = answer == Answer::Confined
        && harness == Harness::Codex
        && match homes.named.as_deref().and_then(resolved) {
            Some(home) => linked_seat(&home, &writable, &read_only)?,
            None => false,
        };
    let answer = if linked {
        Answer::Unconfined {
            cause: Cause::LinkedSeat,
        }
    } else {
        answer
    };
    let runtime_dir = match answer {
        Answer::Confined => Some(
            env_dir(RUNTIME_DIR_VAR)
                .and_then(|path| resolved(&path))
                .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()))
                .ok_or_else(|| refused("grant-runtime-dir", &[("key", RUNTIME_DIR_VAR)]))?,
        ),
        Answer::Unconfined { .. } => None,
    };
    let mut views = SeatViews::default();
    let mut claude_key = None;
    let mut implicit_claude_home = None;
    let grant_dir = runtime_dir
        .as_ref()
        .map(|dir| grant_folder(operation.intent_id()).map(|name| dir.join(name)))
        .transpose()?;
    let repository = if checkout.common != checkout.git_dir {
        checkout.common.parent().unwrap_or(&root)
    } else {
        &root
    };
    if let Some(view_root) = grant_dir.as_deref().filter(|_| seat_views) {
        let native_slug = claude_owned_key(mail_root);
        let project = ClaudeProject {
            cwd: mail_root,
            repository,
            key: &native_slug,
        };
        let implicit = if harness == Harness::Claude && homes.cleared {
            homes.sessions.as_deref()
        } else {
            None
        };
        let implicit_seat = implicit.and_then(resolved);
        for (seat, kind) in &seats {
            if uses_view(*kind) {
                if root.starts_with(seat) {
                    return Err(refused(
                        "grant-seat-contains-checkout",
                        &[("path", &seat.display().to_string())],
                    ));
                }
                let implicit_state = implicit
                    .filter(|_| implicit_seat.as_ref() == Some(seat))
                    .and_then(Path::parent)
                    .map(|root| root.join(CLAUDE_STATE_FILE));
                views.add(
                    operation,
                    view_root,
                    seat,
                    *kind,
                    &project,
                    implicit_state.as_deref(),
                )?;
                if *kind == Harness::Claude {
                    claude_key = Some(native_slug.clone());
                    if implicit_state.is_some() {
                        implicit_claude_home = implicit.map(Path::to_path_buf);
                    }
                }
            }
        }
    }
    // A seat's link may point into a writable checkout. Protect the same
    // contents at their original path as well as at the view's entry name.
    read_only.extend(
        views
            .private_targets
            .iter()
            .chain(
                views
                    .mounts
                    .iter()
                    .filter(|mount| !mount.writable)
                    .map(|mount| &mount.source),
            )
            .filter(|path| writable.iter().any(|grant| path.starts_with(grant)))
            .cloned(),
    );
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
    let read_only = match answer {
        Answer::Confined => read_only
            .into_iter()
            .map(read_only_bind)
            .collect::<Result<Vec<_>>>()?,
        Answer::Unconfined { .. } => read_only,
    };
    let (live_token, lane_path, bound_repo) = if let Some(dir) = &runtime_dir {
        // Binds run after the runtime tmpfs. A seat's linked source can
        // also bring a masked directory back at an ordinary seat path.
        let overlaps = |path: &Path| runtime_overlap(dir, path);
        let workspace_overlap = writable
            .iter()
            .chain(&read_only)
            .chain(&seat_paths)
            .any(|path| overlaps(path));
        let seat_overlap = views
            .mounts
            .iter()
            .any(|mount| overlaps(&mount.source) && !views.directories.contains(&mount.source));
        if workspace_overlap || seat_overlap {
            return Err(runtime_overlap_refusal());
        }
        let repo = crate::repo::lane_origin(&settings.roots.project, repository, &root)
            .map_err(|cause| refused("grant-github-origin", &[("cause", &cause.to_string())]))?;
        if let Some(recorded) = lane.repo.as_deref().filter(|value| !value.is_empty())
            && !repo
                .strip_prefix("github.com/")
                .is_some_and(|slug| slug.eq_ignore_ascii_case(recorded))
        {
            return Err(refused(
                "grant-github-origin",
                &[("cause", "recorded-repository-mismatch")],
            ));
        }
        let source = installation_token(settings, dir)?;
        let destination = dir.join("kendex-lane-app");
        let issuer = source.parent().expect("issuer file is absolute");
        let dispatch = dir.join("kendex-lane-github");
        if issuer.starts_with(&destination) || issuer.starts_with(&dispatch) {
            return Err(refused(
                "grant-github-token",
                &[
                    ("key", LANE_GITHUB_TOKEN_FILE_KEY),
                    ("cause", "issuer-is-projection"),
                ],
            ));
        }
        let live_token = destination.join(source.file_name().expect("issuer file has a name"));
        // A directory bind follows the issuer's atomic replacement of the
        // token inode. Its host path stays masked by the runtime tmpfs.
        if repo != "native" {
            views.bind(issuer.to_path_buf(), destination, false);
        }
        let private = grant_dir
            .as_deref()
            .expect("confined launch has a grant directory");
        let lane_path = github_dispatch(
            operation,
            settings,
            private,
            &dispatch,
            &live_token,
            dir,
            &mut views,
        )?;
        views.links.push((
            private.join("programs/repo"),
            PathBuf::from(format!("/{repo}")),
        ));
        views
            .links
            .push((private.join("programs/main"), repository.to_path_buf()));
        views
            .links
            .push((private.join("programs/worktree"), root.clone()));
        (Some(live_token), Some(lane_path), Some(repo))
    } else {
        (None, None, None)
    };
    kept.extend(views.shared_dirs);
    let grants = Grants {
        writable,
        seats: seat_paths,
        seat_mounts: views.mounts,
        read_only,
        gh_token: None,
        runtime_dir,
        sockets: Vec::new(),
        desktop,
        unconfined: linked.then_some(Cause::LinkedSeat),
        file: private.join(GRANTS_FILE),
    };
    Ok(Granted {
        grants,
        answer,
        missing,
        usage: Some(usage),
        item_dir,
        view_dirs: views.directories,
        view_links: views.links,
        claude_key,
        implicit_claude_home,
        kept,
        lane_writable,
        own_cache,
        own_caches,
        shared_cache,
        private: grant_dir,
        live_token,
        lane_path,
        bound_repo,
        pi_bridge: (harness == Harness::Pi).then(|| private.join(PI_BRIDGE_FOLDER)),
    })
}

/// The folders [`of`] grants some lane writable beside its checkout: every
/// item's folder of the state directory, the usage records, every
/// configured account's seat and `ORCH_LANE_WRITABLE`'s folders, each
/// resolved where it stands. A lane's registration reads them
/// to refuse a common git folder an earlier lane could have planted.
pub(crate) fn writable_beside_checkout(settings: &Settings) -> Result<Vec<PathBuf>> {
    let state = resolved(&settings.state_dir).unwrap_or_else(|| settings.state_dir.clone());
    let usage = settings.account_state.get()?.join("usage");
    let home = settings
        .home
        .as_deref()
        .map(PathBuf::from)
        .filter(|h| h.is_absolute());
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
    folders.extend(lane_writable(
        settings.lane_writable.as_deref(),
        home.as_deref(),
        &[],
    )?);
    Ok(folders)
}

/// The configured Codex seats whose lanes run unconfined under
/// `linked-seat`, judged as a launch judges its Codex home: against the
/// folders [`writable_beside_checkout`] names, the seats among them, with
/// the seat's settings file and code entries read-only. `orch-runtime
/// ready` names them.
pub(crate) fn linked_seats(settings: &Settings) -> Result<Vec<PathBuf>> {
    let writable = writable_beside_checkout(settings)?;
    let configured = agent_runtime::accounts::listing::configured(
        &settings.accounts.get()?.account_dirs,
        settings.home.as_deref(),
        &mut Vec::new(),
    )
    .map_err(|cause| refused("grant-seats-unread", &[("cause", &cause)]))?;
    let (name, _) = settings_file(Harness::Codex);
    let code: &[&str] = match Harness::Codex.home_writes() {
        HomeWrites::Whole(code) => code,
        HomeWrites::Folders(_) => &[],
    };
    let mut linked = Vec::new();
    for (kind, dir) in configured {
        if kind != Harness::Codex {
            continue;
        }
        let Some(seat) = resolved(Path::new(&dir)) else {
            continue;
        };
        let read_only: Vec<PathBuf> = std::iter::once(name)
            .chain(code.iter().copied())
            .map(|entry| seat.join(entry))
            .collect();
        if linked_seat(&seat, &writable, &read_only)? {
            linked.push(seat);
        }
    }
    Ok(linked)
}

/// Whether the Codex home `seat` holds a link its harness writes through
/// that leads outside `writable`, or into `read_only`: the kernel would
/// refuse the harness's write, so its lane runs unconfined under
/// [`Cause::LinkedSeat`]. A link `read_only` names, the settings file or a
/// code entry, is read through, never written. A link whose target does not stand
/// refuses `grant-link-unreadable` naming it, and a home that cannot be read
/// `grant-seats-unread`.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch reads the links of the Codex home it grants before the window; it writes nothing"
)]
fn linked_seat(seat: &Path, writable: &[PathBuf], read_only: &[PathBuf]) -> Result<bool> {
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
    for entry in entries {
        let path = entry
            .map_err(|e| failed("grant-seats-unread", seat, e))?
            .path();
        let link = std::fs::symlink_metadata(&path)
            .map_err(|e| failed("grant-seats-unread", &path, e))?
            .file_type()
            .is_symlink();
        if !link || read_only.contains(&path) {
            continue;
        }
        let target =
            std::fs::canonicalize(&path).map_err(|e| failed("grant-link-unreadable", &path, e))?;
        if !writable.iter().any(|grant| target.starts_with(grant))
            || read_only.iter().any(|kept| target.starts_with(kept))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The variable a variable-named folder is read from, absolute only.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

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
    setting: Option<&str>,
    home: Option<&Path>,
    seats: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    let home = home.map(|h| resolved(h).unwrap_or_else(|| h.to_path_buf()));
    let mut granted = Vec::new();
    for entry in setting.unwrap_or("").split(':').filter(|e| !e.is_empty()) {
        let refuse = |key: &'static str| refused(key, &[("entry", entry)]);
        let path = match (entry.strip_prefix("~/"), &home) {
            (Some(rest), Some(home)) => home.join(rest),
            (None, _) if Path::new(entry).is_absolute() => PathBuf::from(entry),
            (Some(_), None) | (None, _) => return Err(refuse("lane-writable-relative")),
        };
        let path = resolved(&path).unwrap_or(path);
        if home.as_deref().is_some_and(|home| home.starts_with(&path)) {
            return Err(refuse("lane-writable-home"));
        }
        if let Some(seat) = seats.iter().find(|seat| path.starts_with(seat)) {
            return Err(refused(
                "lane-writable-seat",
                &[("entry", entry), ("seat", &seat.display().to_string())],
            ));
        }
        if std::fs::symlink_metadata(&path).is_ok() && !granted.contains(&path) {
            granted.push(path);
        }
    }
    Ok(granted)
}

/// Refuse bad issuer configuration before any projection opens.
fn installation_token(settings: &Settings, runtime_dir: &Path) -> Result<PathBuf> {
    let fail = |cause| {
        refused(
            "grant-github-token",
            &[("key", LANE_GITHUB_TOKEN_FILE_KEY), ("cause", cause)],
        )
    };
    let file = settings
        .lane_github_token_file
        .as_deref()
        .ok_or_else(|| fail("missing"))?;
    let physical = std::fs::canonicalize(file).map_err(|_| fail("unreadable"))?;
    let meta = std::fs::symlink_metadata(file).map_err(|_| fail("unreadable"))?;
    if !file.is_absolute() || !physical.starts_with(runtime_dir) || !meta.is_file() {
        return Err(fail("expected-file-in-XDG_RUNTIME_DIR"));
    }
    let issuer = physical.parent().expect("absolute token file has a parent");
    if issuer == runtime_dir {
        return Err(fail("expected-dedicated-issuer-directory"));
    }
    for entry in std::fs::read_dir(issuer).map_err(|_| fail("unreadable"))? {
        if entry.map_err(|_| fail("unreadable"))?.path() != physical {
            return Err(fail("expected-dedicated-issuer-directory"));
        }
    }
    let text = std::fs::read_to_string(&physical).map_err(|_| fail("unreadable"))?;
    let token = text.trim_end_matches('\n');
    // GitHub retains the ghs_ prefix in both installation token formats.
    if !token
        .strip_prefix("ghs_")
        .is_some_and(|suffix| !suffix.is_empty() && !suffix.chars().any(char::is_whitespace))
    {
        return Err(fail("expected-installation-token"));
    }
    Ok(physical)
}

fn github_dispatch(
    operation: &Operation,
    settings: &Settings,
    private: &Path,
    alias: &Path,
    token: &Path,
    runtime: &Path,
    views: &mut SeatViews,
) -> Result<String> {
    let fail = |name: &'static str| refused("grant-github-dispatch", &[("program", name)]);
    let disjoint = |source: &Path| {
        if runtime_overlap(runtime, source) {
            Err(runtime_overlap_refusal())
        } else {
            Ok(())
        }
    };
    let installed = settings.roots.project.join(".agents/skills/github/scripts");
    let scripts = resolved(&installed).ok_or_else(|| fail("lane-bin"))?;
    disjoint(&scripts)?;
    let inherited = std::env::var_os("PATH").ok_or_else(|| fail("PATH"))?;
    let real = private.join("programs");
    views
        .directories
        .extend([real.clone(), real.join("gh-config")]);
    for name in ["gh", "git"] {
        if crate::ready::executable(&scripts.join("lane-bin").join(name)).is_some() {
            return Err(fail(name));
        }
        let bin = crate::ready::on_path(name)
            .and_then(|path| resolved(&path))
            .ok_or_else(|| fail(name))?;
        disjoint(&bin)?;
        if name == "git" {
            let original = operation
                .git_exec_path(&bin, &inherited)
                .and_then(|path| resolved(&path))
                .ok_or_else(|| fail("git-exec-path"))?;
            disjoint(&original)?;
            github_git_exec(original, &real, alias, views).ok_or_else(|| fail("git-exec-path"))?;
        }
        views.links.push((real.join(name), bin.clone()));
        views.bind(bin.clone(), bin, false);
    }
    views.links.push((real.join("token"), token.to_path_buf()));
    // Protect both spellings. Writes to the checkout could otherwise
    // change the mounted helper through its original source.
    views.bind(scripts.clone(), scripts.clone(), false);
    views.bind(scripts, alias.join("scripts"), false);
    views.bind(real, alias.join("programs"), false);
    std::env::join_paths(
        std::iter::once(alias.join("scripts/lane-bin")).chain(std::env::split_paths(&inherited)),
    )
    .ok()
    .and_then(|path| path.into_string().ok())
    .ok_or_else(|| fail("PATH"))
}

fn github_git_exec(
    original: PathBuf,
    programs: &Path,
    alias: &Path,
    views: &mut SeatViews,
) -> Option<()> {
    let projection = programs.join("git-exec");
    views.directories.push(projection.clone());
    for entry in std::fs::read_dir(&original).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if name != "git" && name != "gh" {
            views.links.push((projection.join(&name), entry.path()));
        }
    }
    for name in ["git", "gh"] {
        views.links.push((
            projection.join(name),
            alias.join("scripts/lane-bin").join(name),
        ));
    }
    views.bind(original.clone(), original, false);
    Some(())
}

impl Granted {
    pub fn private_path(&self) -> Option<&Path> {
        self.private.as_deref()
    }

    /// The launch environment for the granted paths, including Claude's
    /// project key and the explicit config path an implicit view needs.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<_> = [
            (PI_BRIDGE_VAR, self.pi_bridge.as_ref()),
            (RUNTIME_CACHE_VAR, self.own_cache.as_ref()),
            ("ORCH_LANE_GH_TOKEN_FILE", self.live_token.as_ref()),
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
        if let Some(path) = &self.lane_path {
            env.push(("PATH".to_owned(), path.clone()));
            if let Some(runtime) = &self.grants.runtime_dir {
                env.push((
                    "ORCH_LANE_GIT_DISPATCHER".to_owned(),
                    runtime
                        .join("kendex-lane-github/scripts/lane-bin/git")
                        .display()
                        .to_string(),
                ));
            }
        }
        env
    }

    /// What the launch record says of the grants: the answer, the seats it
    /// runs on, the display, whether a token was handed, and the Pi
    /// bridge's folder.
    pub fn record(&self) -> Value {
        let mut record = json!({
            "confinement": self.answer,
            "seats": self.grants.seats,
            "desktop": self.grants.desktop,
        });
        if let Some(repo) = &self.bound_repo {
            record["github_origin"] = json!(repo);
            if repo != "native" {
                record["gh_token"] = json!("projected");
            }
        }
        if let Some(dir) = &self.pi_bridge {
            record["pi_bridge_dir"] = json!(dir);
        }
        if !self.lane_writable.is_empty() {
            record["lane_writable"] = json!(self.lane_writable);
        }
        record
    }

    /// Write what the grants stand on before the window: the usage folder,
    /// the item's own folder, the read-only folders, each absent settings
    /// file, hook registration and per-worktree git configuration in its
    /// empty form, the lane's caches and the pinned executable links.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch writes the backing files for its mounts and read-only carve-outs before opening the window"
    )]
    pub fn write(&self) -> Result<()> {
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
            return Ok(());
        }
        if let Some(usage) = &self.usage {
            std::fs::create_dir_all(usage).map_err(|e| failed(usage, e))?;
        }
        std::fs::create_dir_all(&self.item_dir).map_err(|e| failed(&self.item_dir, e))?;
        if let Some(dir) = self.private_path() {
            make_folder(dir, 0o700)?;
        }
        for dir in &self.view_dirs {
            own_folder(dir)?;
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
        for dir in &self.kept {
            std::fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;
        }
        for (file, empty) in &self.missing {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
            {
                Ok(mut f) => f.write_all(empty.as_bytes()).map_err(|e| failed(file, e))?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(file, e)),
            }
        }
        if let Some(own) = &self.own_cache {
            own_runtime_cache(own, self.shared_cache.as_deref())?;
        }
        for (_, dir) in &self.own_caches {
            own_folder(dir)?;
        }
        Ok(())
    }
}

/// One of the lane's own folders in its tree, made before the window where
/// absent. One that stands as anything but a folder refuses
/// `grant-write-failed` `not-a-folder`: the lane can plant a link in its
/// tree, and the launcher writes through none.
fn own_folder(dir: &Path) -> Result<()> {
    make_folder(dir, 0o777)
}

fn make_folder(dir: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    let failed = |cause: &str| {
        refused(
            "grant-write-failed",
            &[("path", &dir.display().to_string()), ("cause", cause)],
        )
    };
    match std::fs::DirBuilder::new().mode(mode).create(dir) {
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

/// Remove a lane's token file: at a launch before it writes a fresh one,
/// and at the close. One that is gone is nothing to do.
#[allow(
    clippy::disallowed_methods,
    reason = "the lane's token file is removed by the launch that wrote it and by the lane's close"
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

#[allow(
    clippy::disallowed_methods,
    reason = "the close removes the lane's own backing directories after its processes stop"
)]
pub(crate) fn remove_views(
    mail_root: Option<&Path>,
    item: &str,
    launch: &str,
    path: &Path,
) -> Result<()> {
    let failed = |cause: &str| {
        refused(
            "grant-view-remove-failed",
            &[("path", &path.display().to_string()), ("cause", cause)],
        )
    };
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(&e.to_string())),
        Ok(meta) if !meta.is_dir() => return Err(failed("not-a-folder")),
        Ok(_) => {}
    }
    if path.file_name() != Some(std::ffi::OsStr::new(&grant_folder(launch)?)) {
        let root = mail_root.ok_or_else(|| failed("mail-root-missing"))?;
        let root = std::fs::canonicalize(root).map_err(|e| failed(&e.to_string()))?;
        let suffix = crate::marker::mailbox_path(Path::new(""), crate::marker::item_name(item)?)
            .join(SEAT_VIEWS);
        if !path.starts_with(&root)
            || !path.ends_with(suffix.strip_prefix("tmp").expect("mailbox is under tmp"))
        {
            return Err(failed("outside-lane-grants"));
        }
    }
    let physical = std::fs::canonicalize(path).map_err(|e| failed(&e.to_string()))?;
    if physical != path {
        return Err(failed("linked-parent"));
    }
    std::fs::remove_dir_all(path).map_err(|e| failed(&e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_review_names_the_roster_s_other_harnesses() {
        assert_eq!(
            review_harnesses(None, Harness::Codex),
            vec![Harness::Claude, Harness::Copilot]
        );
        assert_eq!(
            review_harnesses(None, Harness::Pi),
            vec![Harness::Claude, Harness::Codex, Harness::Copilot]
        );
        assert_eq!(
            review_harnesses(Some("codex, pi-copilot-gpt opencode"), Harness::Pi),
            vec![Harness::Codex, Harness::Copilot]
        );
        assert!(review_harnesses(Some(""), Harness::Claude).is_empty());
    }

    #[test]
    fn the_default_roster_is_second_opinion_s() {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../second-opinion/scripts/second-opinion");
        let text = std::fs::read_to_string(&script)
            .unwrap_or_else(|err| panic!("read {}: {err}", script.display()));
        let defaults: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("DEFAULT_MODELS=\""))
            .filter_map(|rest| rest.strip_suffix('"'))
            .collect();
        assert_eq!(
            defaults,
            [DEFAULT_REVIEW_TARGETS],
            "DEFAULT_MODELS in {}",
            script.display()
        );
    }
}
