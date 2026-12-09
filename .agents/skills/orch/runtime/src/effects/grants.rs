//! A local lane's grants: what its harness and everything it starts may
//! write inside agent-runtime's wrapper, derived at each launch from the
//! lane's request, its record and the settings, and the lane's private
//! folder the launch hands it files through. The kernel holds them; the
//! launch record names the answer, the seats and the token's handing.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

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
use crate::settings::Settings;
use crate::state::Lane;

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

/// The folder under the runtime folder holding the stand-ins for overseers'
/// private files. The runtime folder is hidden from every confined lane, a
/// desktop grant binding back only the window's Wayland socket in it, so a
/// lane reads its stand-in only through the bind over the private file.
const LANE_SETTINGS: &str = "kendex-lane-settings";

/// The read-and-comment Linear token Fleet publishes for workers in the
/// overseer's private file, which a static SSH lane's clone also takes
/// (lane-host-ssh `hosted_worker_token`).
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
/// `op://` reference, as lane-host-ssh `hosted_worker_token` reads it.
const SECRET_READER: &str = "op";

/// How long the launch waits on that read, as the runtime's other reads of
/// an outside program before a window.
const SECRET_READ: Duration = Duration::from_secs(120);

/// The variable the linear package selects a pre-minted application token
/// from ahead of every other Linear credential: the stand-in hands the
/// worker token under this name, as lane-host-ssh `project_hosted_settings`
/// writes it into a hosted clone's private file.
const APP_TOKEN_KEY: &str = "LINEAR_APP_TOKEN";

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
    pi_bridge: Option<PathBuf>,
    lane_settings: Option<LaneSettings>,
}

/// What a confined lane reads at the overseer's private settings file: a
/// stand-in bound read-only over it, holding the file's text with every
/// Linear credential's line removed and, for an item that does Linear work,
/// the workers' token as `LINEAR_APP_TOKEN`, as lane-host-ssh
/// `project_hosted_settings` writes a hosted clone's private file. The bind
/// exists only in the lane's mount namespace: the owner's shell and the
/// overseer read the file itself. It holds only while the host keeps the
/// file in place: a write that replaces the file, as `sed -i`, an editor's
/// atomic save or a renaming publisher does, detaches the bind in every
/// running lane, which then reads the new file whole.
pub(super) struct LaneSettings {
    /// The private file, resolved: a worktree's `.env.local` links to it.
    private: PathBuf,
    stand_in: PathBuf,
    text: Vec<u8>,
}

impl LaneSettings {
    fn mount(&self) -> SeatMount {
        SeatMount {
            source: self.stand_in.clone(),
            destination: self.private.clone(),
            writable: false,
        }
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
/// `mounts`, then for a confined launch the stand-in for the overseer's
/// private file, last, so no writable bind covers it. A confined launch
/// with no runtime folder refuses `lane-settings-unplaced`: the stand-in
/// has nowhere hidden to live.
fn lane_mounts(
    answer: Answer,
    runtime_dir: Option<&Path>,
    settings: &Settings,
    (item, tracker): (&str, Option<&str>),
    checkout: &Path,
    secret_reader: Option<&Path>,
    mut mounts: Vec<SeatMount>,
) -> Result<(Vec<SeatMount>, Option<LaneSettings>)> {
    let lane_settings = match (answer, runtime_dir) {
        (Answer::Confined, Some(dir)) => lane_settings(
            settings,
            dir,
            works_linear(tracker, item),
            checkout,
            secret_reader,
        )?,
        (Answer::Confined, None) => {
            return Err(refused(
                "lane-settings-unplaced",
                &[("item", item), ("cause", "no-runtime-dir")],
            ));
        }
        (Answer::Unconfined { .. }, _) => None,
    };
    mounts.extend(lane_settings.as_ref().map(LaneSettings::mount));
    Ok((mounts, lane_settings))
}

/// The stand-in for the overseer's private settings file, the one its
/// settings load read (`KENDEX_ENV_FILE` from the load's environment, else
/// the settings files', else `.env.local`), or under `--no-private-env` the
/// one the settings files name. Each refusal names the file as `path`:
///
/// - `None` where no such file stands, for a lane that does no Linear work;
///   for one that does (`linear`), `linear-worker-credential-missing`.
/// - `lane-settings-invalid` for a file that opens with a byte order mark
///   or holds a NUL byte, whose lines the removal could misread.
/// - `lane-settings-unmasked` where the lane's `checkout` holds its own
///   file of that name that is not a link to this one: the bind covers only
///   the overseer's, and the lane would read its own whole.
/// - `lane-settings-unlinked`, for a Linear lane, where the `checkout`
///   holds no file of that name: the lane's Linear helper loads its own
///   checkout's file alone, so it would read no token. A Linear lane's
///   relaunch, which the watch runs from that checkout, finds no file there
///   either and refuses the same way.
/// - The worker token's refusals, [`worker_token`]'s.
///
/// Known limit: the watch's relaunch runs from the lane's checkout, so its
/// settings look for the private file there. A relaunched lane with no
/// linked file there that does no Linear work, or one with its own copy,
/// can still read the main checkout's file. A first launch masks it.
/// KEN-6408 closes the limit.
///
/// It lives in `runtime_dir`, one per private file and `linear`, the only
/// inputs of its text: lanes that take the same text share it, and a later
/// launch replaces it whole, which leaves a lane already bound on the one it
/// read.
fn lane_settings(
    settings: &Settings,
    runtime_dir: &Path,
    linear: bool,
    checkout: &Path,
    secret_reader: Option<&Path>,
) -> Result<Option<LaneSettings>> {
    use agent_runtime::settings::{Keys, file_rung, read_text};
    let path = match &settings.private_env_file {
        Some(path) => path.clone(),
        None => {
            let none = Keys {
                read: &[],
                load: &[],
            };
            file_rung(
                &settings.roots.project,
                &read_text,
                Some((None, settings.home.as_deref())),
                true,
                &none,
            )?
            .private
            .expect("a rung asked for the private file names it")
            .0
        }
    };
    let shown = path.display().to_string();
    let unread = |path: &Path, e: std::io::Error| {
        refused(
            "lane-settings-unread",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    };
    let relative = path
        .strip_prefix(&settings.roots.project)
        .expect("the private file is under the project");
    let lane_file = checkout.join(relative);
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
    let private = match std::fs::canonicalize(&path) {
        Ok(private) => private,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !linear => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && lane_file == path => {
            return Err(unlinked());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(worker_refusal(
                &shown,
                "linear-worker-credential-missing",
                "absent",
            ));
        }
        Err(e) => return Err(unread(&path, e)),
    };
    let data = std::fs::read(&private).map_err(|e| unread(&path, e))?;
    if data.starts_with(b"\xEF\xBB\xBF") || data.contains(&0) {
        return Err(refused(
            "lane-settings-invalid",
            &[
                ("path", &shown),
                (
                    "fix",
                    "remove the byte order mark or NUL bytes before launching",
                ),
            ],
        ));
    }
    match std::fs::canonicalize(&lane_file) {
        Ok(target) if target == private => {}
        Ok(_) => {
            return Err(refused(
                "lane-settings-unmasked",
                &[
                    ("path", &lane_file.display().to_string()),
                    ("private", &shown),
                    (
                        "fix",
                        "link the lane's private file to the overseer's, or remove it",
                    ),
                ],
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && linear => return Err(unlinked()),
        // No file the lane could read stands there.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(unread(&lane_file, e)),
    }
    let mut text = linear_lines().replace_all(&data, &b""[..]).into_owned();
    if linear {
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
        private,
        text,
    }))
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

/// The workers' Linear token the private file `data` at `path` names, read
/// as lane-host-ssh `hosted_worker_token` reads it: an `op://` reference is
/// read through `secret_reader`. Each refusal carries the file as `path`
/// and a `fix`:
///
/// - `linear-worker-credential-missing`: no token, or an empty one.
/// - `linear-worker-credential-unreadable`: `cause=shell-form` for a value
///   only a shell reads, `cause=secret` for a reference the reader could
///   not read.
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
        read_secret(secret_reader, &token).ok_or_else(|| {
            worker_refusal(&shown, "linear-worker-credential-unreadable", "secret")
        })?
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

/// The secret an `op://` `reference` names, read by `reader`, the trailing
/// line ends a shell's command substitution drops removed; `None` where no
/// reader stands, it fails, or it reads an empty secret.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch reads the worker's Linear token reference through 1Password's CLI before the window, as the static SSH provider does"
)]
fn read_secret(reader: Option<&Path>, reference: &str) -> Option<String> {
    let out = agent_runtime::host::run(
        SECRET_READER,
        reader?,
        "worker-token-read",
        &["read", reference],
        SECRET_READ,
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let secret = String::from_utf8(out.stdout).ok()?;
    let secret = secret.trim_end_matches('\n');
    (!secret.is_empty()).then(|| secret.to_owned())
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

/// Where a session folder binds: a link binds the folder it leads to at
/// that folder's own path, since bwrap mounts on no link. One absent is
/// made before the window. A link whose target does not stand refuses
/// `grant-link-unreadable` naming the link, and one that cannot be read
/// `grant-seats-unread`.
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

fn seat_backing(view_root: &Path, seat: &Path) -> PathBuf {
    let mut key = DefaultHasher::new();
    seat.hash(&mut key);
    view_root.join(format!("{:016x}", key.finish()))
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

    fn bind_claude_credentials(&mut self, backing: &Path, home: &Path, seat: &Path) {
        // Host renewal renames a new file over the credential. A directory
        // bind keeps the replacement visible without giving the lane a write.
        let account = backing.join("account");
        self.directories.push(account.clone());
        self.bind(seat.to_path_buf(), account.clone(), false);
        self.links.push((
            home.join(CLAUDE_CREDENTIALS_FILE),
            account.join(CLAUDE_CREDENTIALS_FILE),
        ));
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
        let backing = seat_backing(view_root, seat);
        let home = backing.join("home");
        self.directories.extend([backing.clone(), home.clone()]);
        self.bind(home.clone(), seat.to_path_buf(), true);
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
                self.bind_claude_credentials(&backing, &home, seat);
                continue;
            }
            if name.is_some_and(|name| local.contains(&name)) {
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

fn check_copilot_stores(
    seats: &[PathBuf],
    writable: &[PathBuf],
    views: &SeatViews,
    view_root: &Path,
) -> Result<()> {
    for seat in seats {
        let store = seat.join(COPILOT_SESSION_STATE);
        let target = crate::archive::resolve(&read_only_bind(store.clone())?);
        let mounts = views.mounts.iter().filter(|mount| mount.writable);
        let destinations = mounts
            .clone()
            .filter(|mount| mount.destination != *seat || !mount.source.starts_with(view_root))
            .map(|mount| &mount.destination);
        // The view's private home changes what the lane sees at the seat.
        // Every other writable mount must be disjoint from the host store
        // and its entry so the lane can neither write it nor move it aside.
        for grant in writable
            .iter()
            .chain(mounts.map(|mount| &mount.source))
            .chain(destinations)
        {
            let physical = crate::archive::resolve(grant);
            if [grant.as_path(), physical.as_path()]
                .into_iter()
                .any(|path| {
                    [&store, &target]
                        .into_iter()
                        .any(|protected| path.starts_with(protected) || protected.starts_with(path))
                })
            {
                return Err(refused(
                    "grant-copilot-store-overlap",
                    &[
                        ("path", &store.display().to_string()),
                        ("target", &target.display().to_string()),
                        ("grant", &grant.display().to_string()),
                    ],
                ));
            }
        }
    }
    Ok(())
}

/// Confined launches give the lane its checkout, item records, caches and
/// seat views. Each view projects standing entries read-only. A Claude view
/// shares the lane's project transcripts with the host. Pi workers take the
/// ordinary seat grants.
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
    let host = Host::this();
    let answer = confine::answer(host, harness);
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
    let mut copilot_seats = Vec::new();
    for (kind, dir) in configured {
        if review.contains(&kind)
            && let Some(dir) = resolved(Path::new(&dir))
        {
            if kind == Harness::Copilot {
                copilot_seats.push(dir.clone());
            }
            seats.push((dir, kind));
        }
    }
    let view_root = private.join(SEAT_VIEWS);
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
                // Copilot CLI cannot start in the wrapper. Stock Pi reviews
                // use the Copilot login without writing Copilot sessions.
                let session_grants = if answer == Answer::Confined
                    && confine::answer(host, kind) != Answer::Confined
                {
                    &mut read_only
                } else {
                    &mut writable
                };
                for folder in folders {
                    session_grants.push(seat_folder(seat.join(folder), &mut kept)?);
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
    let mut views = SeatViews::default();
    let mut claude_key = None;
    let mut implicit_claude_home = None;
    if answer == Answer::Confined && seat_views {
        let repository = if checkout.common != checkout.git_dir {
            checkout.common.parent().unwrap_or(&root)
        } else {
            &root
        };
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
                    &view_root,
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
    if answer == Answer::Confined {
        check_copilot_stores(&copilot_seats, &writable, &views, &view_root)?;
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
    if !views.directories.is_empty() {
        read_only.push(view_root);
    }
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
    let runtime_dir = env_dir(RUNTIME_DIR_VAR);
    let gh_token = match answer {
        Answer::Confined => Some(fleet_token(
            item,
            lane,
            settings,
            &checkout.root,
            runtime_dir.as_deref(),
        )?),
        Answer::Unconfined { .. } => None,
    };
    let (seat_mounts, lane_settings) = lane_mounts(
        answer,
        runtime_dir.as_deref(),
        settings,
        (item, lane.tracker.as_deref()),
        &checkout.root,
        crate::ready::on_path(SECRET_READER).as_deref(),
        views.mounts,
    )?;
    let read_only = match answer {
        Answer::Confined => read_only
            .into_iter()
            .map(read_only_bind)
            .collect::<Result<Vec<_>>>()?,
        Answer::Unconfined { .. } => read_only,
    };
    kept.extend(views.shared_dirs);
    let grants = Grants {
        writable,
        seats: seat_paths,
        seat_mounts,
        read_only,
        runtime_dir,
        sockets: Vec::new(),
        desktop,
        gh_token,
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
        pi_bridge: (harness == Harness::Pi).then(|| private.join(PI_BRIDGE_FOLDER)),
        lane_settings,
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

/// The file holding the one-repository token Fleet's renewer keeps for the
/// lane's repository ([`crate::repo::of_lane`]) under the runtime folder.
/// The repository is never read from the lane's checkout `checkout`, whose
/// git configuration the lane can write. Where the record names none and
/// that checkout's origin names another GitHub repository than the fleet's
/// checkout's origin, the launch refuses `repo-unresolved` naming both, so
/// the lane's own configuration can make its launch refuse but never pick a
/// token. A recorded repository picks the token alone, compared with no
/// origin: the record holds GitHub's name for it, which a clone's origin
/// differs from after a rename or in a fork's clone. The line reads the
/// file's text as `GH_TOKEN` when it runs, outside the wrapper; inside, the
/// runtime folder is hidden from every confined lane, a desktop grant
/// binding back only the window's Wayland socket in it, so the lane holds
/// that one token and reaches no other repository's file.
/// Where none stands the launch refuses `lane-gh-token-missing` with its
/// `cause`, and the lane is never handed the operator's own login in its
/// place.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch opens the lane's repository token file to prove it stands before the window; it reads none of its text"
)]
fn fleet_token(
    item: &str,
    lane: &Lane,
    settings: &Settings,
    checkout: &Path,
    runtime_dir: Option<&Path>,
) -> Result<PathBuf> {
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
    let missing = |fields: &[(&str, &str)]| refused("lane-gh-token-missing", fields);
    let Some(dir) = runtime_dir else {
        return Err(missing(&[("repo", &repo), ("cause", "no-runtime-dir")]));
    };
    let path = dir.join(FLEET_TOKENS).join(&repo).join(FLEET_TOKEN_FILE);
    let shown = path.display().to_string();
    let at = |cause: &str| missing(&[("repo", &repo), ("path", &shown), ("cause", cause)]);
    match std::fs::File::open(&path).and_then(|file| file.metadata()) {
        Ok(meta) if !meta.is_file() => Err(at("not-a-file")),
        Ok(meta) if meta.len() == 0 => Err(at("empty")),
        Ok(_) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(at("absent")),
        Err(e) => Err(missing(&[
            ("repo", &repo),
            ("path", &shown),
            ("cause", "unreadable"),
            ("error", &e.to_string()),
        ])),
    }
}

impl Granted {
    pub fn view_path(&self) -> Option<PathBuf> {
        (!self.view_dirs.is_empty()).then(|| self.grants.file.with_file_name(SEAT_VIEWS))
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
        if self.grants.gh_token.is_some() {
            record["gh_token"] = json!("handed");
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
    /// empty form, the lane's own runtime cache and tool caches, and the
    /// stand-in for the overseer's private settings file.
    #[allow(
        clippy::disallowed_methods,
        reason = "the launch writes the files its grants bind before the window opens"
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
        if !self.view_dirs.is_empty() {
            own_folder(&self.grants.file.with_file_name(SEAT_VIEWS))?;
            for dir in &self.view_dirs {
                own_folder(dir)?;
            }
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
        if let Some(lane_settings) = &self.lane_settings {
            lane_settings.write()?;
        }
        Ok(())
    }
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

#[allow(
    clippy::disallowed_methods,
    reason = "the close removes the lane's own backing directories after its processes stop"
)]
pub(crate) fn remove_views(mail_root: &Path, item: &str, path: &Path) -> Result<()> {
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
    let root = std::fs::canonicalize(mail_root).map_err(|e| failed(&e.to_string()))?;
    let item = crate::marker::item_name(item)?;
    let suffix = crate::marker::mailbox_path(Path::new(""), item).join(SEAT_VIEWS);
    if !path.starts_with(&root)
        || !path.ends_with(suffix.strip_prefix("tmp").expect("mailbox is under tmp"))
    {
        return Err(failed("outside-mailbox"));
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
        let [mount] = views.mounts.as_slice() else {
            panic!("expected one credential bind");
        };
        assert_eq!(mount.source, seat);
        assert!(!mount.writable);
        std::fs::create_dir(&mount.destination).unwrap();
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

        let mut reviewer = lane;
        reviewer["harness"] = json!("codex");
        reviewer["account"] = json!(root.join("acodex"));
        reviewer["home"] = reviewer["account"].clone();
        plant_fleet(&selected_fleet, &reviewer);
        let mut remote = reviewer;
        remote["host"] = json!("/remote/provider");
        plant_fleet(&fleet, &remote);
        assert!(
            !notes().contains(&finding),
            "a remote lane's path is not a local view"
        );
        let selected_notes = || {
            roster_in_fleet(&settings, None, 1_800_000_000u64, &selected_fleet)
                .unwrap()
                .notes
        };
        assert!(
            selected_notes().contains(&finding),
            "the local Codex lane's Claude review seat was granted"
        );

        std::fs::remove_file(link).unwrap();
        std::fs::remove_dir(&home).unwrap();
        std::fs::write(&home, b"not a directory").unwrap();
        assert!(selected_notes().iter().any(|note| {
            note.starts_with("claude-seat-audit-unread worker=KEN-6387 account=10claude cause=")
                && note.contains("read Claude seat credential metadata")
                && note.contains(link.to_str().unwrap())
        }));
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

    /// A launch's stand-in for the overseer's private file, as of() composes
    /// it: the file's text with every Linear credential's line removed and,
    /// for an item that does Linear work, the workers' token, bound over the
    /// file its settings load names; or a refusal by cause where it cannot
    /// hand that token or the lane would read a file of its own, or none. A
    /// launch from the lane's checkout, as the watch's relaunch runs, looks
    /// for the private file there; the relaunch rows pin what it finds, its
    /// known limit included. Lanes whose stand-in text has the same inputs
    /// share one.
    #[test]
    #[cfg(unix)]
    #[allow(
        clippy::disallowed_methods,
        reason = "plant each row's private files, the lane's link to them and a stub secret reader"
    )]
    fn a_confined_launch_hands_the_worker_token_or_refuses_by_cause() {
        use crate::settings::{Flags, load};
        use agent_runtime::settings::Roots;
        use std::os::unix::fs::PermissionsExt as _;

        enum LaneFile {
            Linked,
            Copied,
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
            text: Option<&'static [u8]>,
            lane: LaneFile,
            reader: bool,
            answer: Answer,
            runtime: bool,
            /// The settings load the lane's checkout, as a relaunch runs.
            relaunch: bool,
            outcome: Outcome,
        }
        const WORKER: &[u8] = b"LINEAR_WORKER_APP_TOKEN=worker\n";
        let row = |name: &'static str,
                   item: &'static str,
                   text: Option<&'static [u8]>,
                   outcome: Outcome| Row {
            name,
            item,
            tracker: None,
            named: None,
            text,
            lane: LaneFile::Linked,
            reader: true,
            answer: Answer::Confined,
            runtime: true,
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
                Outcome::Refused(unreadable, Some("secret")),
            ),
            Row {
                reader: false,
                ..row(
                    "no reader",
                    "KEN-1",
                    Some(b"LINEAR_WORKER_APP_TOKEN=op://vault/worker\n"),
                    Outcome::Refused(unreadable, Some("secret")),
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
                    Outcome::Refused("lane-settings-unmasked", None),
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
            // Known relaunch limit, not intended behavior: the relaunch
            // finds no file in the lane's checkout, mounts nothing, and the
            // main checkout's file stays readable. KEN-6408 closes it.
            Row {
                relaunch: true,
                lane: LaneFile::Absent,
                ..row(
                    "known relaunch limit: no Linear work, unlinked, main file unmasked",
                    "issue-7",
                    Some(WORKER),
                    Outcome::NoMount,
                )
            },
        ];

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let runtime_dir = root.join("runtime");
        std::fs::create_dir(&runtime_dir).unwrap();
        // 1Password's CLI as `op read` answers: the secret a reference
        // names, or a failure.
        let reader = root.join("op");
        std::fs::write(
            &reader,
            "#!/bin/sh\ncase \"$2\" in\n  op://vault/worker) printf 'read-token\\n' ;;\n  op://vault/nested) printf 'op://vault/other\\n' ;;\n  *) exit 1 ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&reader, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (n, row) in rows.into_iter().enumerate() {
            let name = row.name;
            let [overseer, lane, home] =
                ["overseer", "lane", "home"].map(|dir| root.join(n.to_string()).join(dir));
            for dir in [&overseer, &lane, &home] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let file = row.named.unwrap_or(".env.local");
            let private = overseer.join(file);
            if let Some(text) = row.text {
                std::fs::write(&private, text).unwrap();
            }
            match row.lane {
                LaneFile::Linked => std::os::unix::fs::symlink(&private, lane.join(file)).unwrap(),
                LaneFile::Copied => std::fs::copy(&private, lane.join(file)).map(drop).unwrap(),
                LaneFile::Absent => {}
            }
            let mut environment = vec![("HOME".into(), home.as_os_str().to_owned())];
            environment.extend(
                row.named
                    .map(|file| ("KENDEX_ENV_FILE".into(), file.into())),
            );
            let project = if row.relaunch { &lane } else { &overseer };
            let settings = load(
                &Roots {
                    project: project.clone(),
                    common: project.clone(),
                },
                &environment,
                &Flags {
                    state_dir: Some(root.join("state")),
                    private_env: true,
                },
            )
            .unwrap();
            let composed = lane_mounts(
                row.answer,
                row.runtime.then_some(runtime_dir.as_path()),
                &settings,
                (row.item, row.tracker),
                &lane,
                row.reader.then_some(reader.as_path()),
                Vec::new(),
            );
            match (row.outcome, composed) {
                (Outcome::Mount(text), Ok((mounts, Some(stand_in)))) => {
                    assert_eq!(mounts, vec![stand_in.mount()], "{name}");
                    assert_eq!(
                        stand_in.mount().destination,
                        private.canonicalize().unwrap(),
                        "{name}"
                    );
                    stand_in.write().unwrap();
                    let written = std::fs::read(&stand_in.mount().source).unwrap();
                    assert_eq!(
                        String::from_utf8_lossy(&written),
                        String::from_utf8_lossy(text),
                        "{name}"
                    );
                }
                (Outcome::NoMount, Ok((mounts, None))) => assert!(mounts.is_empty(), "{name}"),
                (Outcome::Refused(key, cause), Err(error)) => {
                    assert_eq!(refusal(&error), (key, cause), "{name}");
                }
                (_, Ok((mounts, stand_in))) => panic!(
                    "{name}: an unexpected grant {mounts:?} {:?}",
                    stand_in.map(|s| String::from_utf8_lossy(&s.text).into_owned())
                ),
                (_, Err(error)) => panic!("{name}: an unexpected refusal {error}"),
            }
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
                let (_, stand_in) = lane_mounts(
                    Answer::Confined,
                    Some(&runtime_dir),
                    &settings,
                    (item, None),
                    &lane,
                    None,
                    Vec::new(),
                )
                .unwrap();
                stand_in.expect("a stand-in").stand_in
            });
        assert_eq!(linear, linear_too);
        assert_eq!(other, other_too);
        assert_ne!(linear, other);
    }

    /// The scratch root a child of [`a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key`]
    /// runs its rows under.
    #[cfg(target_os = "linux")]
    const LANE_ROW_ROOT: &str = "ORCH_GRANTS_LANE_ROW_ROOT";

    /// A lane run in bwrap from a checkout whose `.env.local` links to the
    /// overseer's, as worktree setup links it, with the mounts of() composes:
    /// it reads the overseer's private file with no Linear credential line
    /// but its other settings, signs in to Linear as the workers' app
    /// whatever the pane exports, and reads none of the overseer's cached
    /// Linear sign-in, one cached after its window opened included. Without
    /// the stand-in's mount, and outside the wrapper, the overseer's own key
    /// stands. A host that renames a new file over the private file while
    /// the lane runs detaches the stand-in, and the lane then reads the new
    /// file whole: the limit [`LaneSettings`] states. The rows run in a
    /// child of this binary whose home, caches and temporary folder lie
    /// under a scratch root, since the wrapper's masks are read from the
    /// launching process.
    #[test]
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "run the rows in a child of this binary; plant two checkouts, a stub curl and the overseer's cached sign-in, and run linear.sh inside bwrap and outside it"
    )]
    fn a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key() {
        use crate::settings::{Flags, load};
        use agent_runtime::confine::{Confinement, Word, confinement};
        use agent_runtime::settings::Roots;
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let Some(base) = std::env::var_os(LANE_ROW_ROOT).map(PathBuf::from) else {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().canonicalize().unwrap();
            let home = base.join("root").join("home");
            let xdg = home.join("xdg");
            let tmp = base.join("tmp");
            for dir in [&xdg, &tmp] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let out = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "effects::grants::tests::a_confined_lane_reads_linear_as_the_workers_app_and_the_overseer_keeps_its_key",
                    "--nocapture",
                ])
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
        for dir in [&runtime_dir, &overseer, &lane, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let xdg = home.join("xdg");
        // The overseer's own Linear sign-in store, which its linear.sh
        // fills when it signs in with the client pair.
        let store = xdg.join("kendex").join("linear-oauth");
        for dir in [&overseer, &lane] {
            for args in [
                &["init", "-q"][..],
                &["config", "gc.auto", "0"],
                &["config", "maintenance.auto", "false"],
            ] {
                let out = Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        }
        let private = overseer.join(".env.local");
        std::os::unix::fs::symlink(&private, lane.join(".env.local")).unwrap();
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
        let (ready, go) = (root.join("ready"), root.join("go"));
        // With `GO` set, the lane reads once, says so, and reads again once
        // the host has acted, then names the token its file hands.
        let script = format!(
            r#"check() {{
  if grep -q controller-key-fixture .env.local; then echo controller=readable; else echo controller=hidden; fi
  if cat "$STORE"/*.json 2>/dev/null | grep -q cached-controller-token; then echo store=readable; else echo store=hidden; fi
}}
check
if [ -n "${{GO-}}" ]; then
  : > "$READY"
  n=0
  until [ -e "$GO" ]; do n=$((n + 1)); [ "$n" -le 1200 ] || exit 3; sleep 0.05; done
  check
  printf 'token=%s\n' "$(sed -n 's/^LINEAR_APP_TOKEN=//p' .env.local)"
  exit 0
fi
(. ./.env.local && printf 'state=%s\n' "${{ORCH_STATE_DIR-}}")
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
            ("STORE", store.to_str().unwrap()),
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
        let plain = |word: Word| match word {
            Word::Plain(word) => word,
            other @ (Word::Display(_) | Word::Text(_)) => {
                panic!("a word with no plain form {other:?}")
            }
        };

        enum Run {
            Wrapped { mounted: bool },
            Renamed,
            Shared,
            Outside,
        }
        // (row, run, the lane's reads, credential, the sign-in Linear saw);
        // a renamed or shared row's reads are before and after the host
        // acts. The renamed row runs first, while the store stands empty: it
        // caches the overseer's sign-in after the lane's window opened. In
        // the shared row the overseer publishes a new worker token and
        // another Linear item's launch replaces the stand-in the lane is
        // bound to.
        let rows = [
            (
                "renamed",
                Run::Renamed,
                &[
                    "controller=hidden",
                    "store=hidden",
                    "controller=readable",
                    "store=hidden",
                    "token=",
                ][..],
                None,
                None,
            ),
            (
                "shared",
                Run::Shared,
                &[
                    "controller=hidden",
                    "store=hidden",
                    "controller=hidden",
                    "store=hidden",
                    "token='worker-token-fixture'",
                ][..],
                None,
                None,
            ),
            (
                "worker",
                Run::Wrapped { mounted: true },
                &["controller=hidden", "store=hidden", "state=/fixture/state"][..],
                Some("app-token"),
                Some("Bearer worker-token-fixture"),
            ),
            (
                "unmounted",
                Run::Wrapped { mounted: false },
                &[
                    "controller=readable",
                    "store=hidden",
                    "state=/fixture/state",
                ][..],
                Some("api-key"),
                Some("controller-key-fixture"),
            ),
            (
                "outside",
                Run::Outside,
                &[
                    "controller=readable",
                    "store=readable",
                    "state=/fixture/state",
                ][..],
                Some("api-key"),
                Some("controller-key-fixture"),
            ),
        ];
        let settings = load(
            &Roots {
                project: overseer.clone(),
                common: overseer.clone(),
            },
            &[("HOME".into(), home.as_os_str().to_owned())],
            &Flags {
                state_dir: Some(root.join("state")),
                private_env: true,
            },
        )
        .unwrap();
        // A confined launch of `item`, its stand-in written: the mounts and
        // the stand-in's path.
        let launch = |item: &str| {
            let (mounts, stand_in) = lane_mounts(
                Answer::Confined,
                Some(&runtime_dir),
                &settings,
                (item, None),
                &lane,
                None,
                Vec::new(),
            )
            .unwrap();
            let stand_in = stand_in.expect("the overseer's private file stands");
            stand_in.write().unwrap();
            (mounts, stand_in.stand_in)
        };
        for (row, run, reads, credential, actor) in rows {
            let waits = matches!(run, Run::Renamed | Run::Shared);
            std::fs::write(&private, &text).unwrap();
            let (mut bound, mut replaced) = (None, None);
            let (program, mut args, mut env) = match run {
                Run::Outside => ("/bin/sh", Vec::new(), base_env.clone()),
                Run::Wrapped { .. } | Run::Renamed | Run::Shared => {
                    let (mounts, stand_in) = launch("KEN-1");
                    bound = Some(stand_in);
                    let grants = Grants {
                        writable: vec![root.clone()],
                        seats: Vec::new(),
                        seat_mounts: if matches!(run, Run::Wrapped { mounted: false }) {
                            Vec::new()
                        } else {
                            mounts
                        },
                        // The package can lie under `/tmp`, which the
                        // wrapper replaces with its own.
                        read_only: vec![package.clone()],
                        runtime_dir: Some(runtime_dir.clone()),
                        sockets: Vec::new(),
                        desktop: false,
                        gh_token: None,
                        unconfined: None,
                        file: root.join("grants.json"),
                    };
                    let Confinement::Confined { wrapper } =
                        confinement(Host::Linux, Harness::Claude, &grants).unwrap()
                    else {
                        panic!("expected Linux confinement");
                    };
                    let mut args: Vec<String> = wrapper.words.into_iter().map(plain).collect();
                    args.push("/bin/sh".to_owned());
                    let mut env = base_env.clone();
                    env.extend(inherited.map(|(k, v)| (k.to_owned(), v.to_owned())));
                    env.extend(wrapper.env.into_iter().map(|(k, v)| (k, plain(v))));
                    ("bwrap", args, env)
                }
            };
            if waits {
                env.extend([
                    ("READY".to_owned(), ready.display().to_string()),
                    ("GO".to_owned(), go.display().to_string()),
                ]);
            }
            args.extend(["-c".to_owned(), script.clone()]);
            env.sort();
            let mut child = Command::new(program)
                .args(&args)
                .env_clear()
                .envs(env)
                .current_dir(&lane)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            if waits {
                let deadline = Instant::now() + Duration::from_secs(60);
                while !ready.exists() {
                    if child.try_wait().unwrap().is_some() || Instant::now() > deadline {
                        let _ = child.kill();
                        let out = child.wait_with_output().unwrap();
                        panic!(
                            "{row}: the lane never read: {}{}",
                            String::from_utf8_lossy(&out.stdout),
                            String::from_utf8_lossy(&out.stderr)
                        );
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if matches!(run, Run::Shared) {
                    std::fs::write(
                        &private,
                        format!(
                            "{CONTROLLER}{STATE}LINEAR_WORKER_APP_TOKEN=rotated-token-fixture\n"
                        ),
                    )
                    .unwrap();
                    replaced = Some(launch("KEN-2").1);
                } else {
                    // The overseer signs in with its client pair, and an
                    // editor saves the private file by renaming a new one
                    // over it.
                    std::fs::create_dir_all(&store).unwrap();
                    std::fs::write(
                        store.join("fixture.json"),
                        "{\"access_token\":\"cached-controller-token\"}\n",
                    )
                    .unwrap();
                    let next = overseer.join(".env.local.next");
                    std::fs::write(&next, &text).unwrap();
                    std::fs::rename(&next, &private).unwrap();
                }
                std::fs::write(&go, "").unwrap();
            }
            let out = child.wait_with_output().unwrap();
            if waits {
                for file in [&ready, &go] {
                    std::fs::remove_file(file).unwrap();
                }
            }
            if replaced.is_some() {
                assert_eq!(replaced, bound, "{row}: one stand-in");
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            let shown = format!("{row}: {stdout}{}", String::from_utf8_lossy(&out.stderr));
            let lines: Vec<&str> = stdout.lines().collect();
            assert!(lines.len() >= reads.len(), "{shown}");
            assert_eq!(&lines[..reads.len()], reads, "{shown}");
            let Some(credential) = credential else {
                continue;
            };
            let answer: Value = lines
                .iter()
                .filter_map(|line| serde_json::from_str(line).ok())
                .next_back()
                .unwrap_or(Value::Null);
            assert_eq!(answer["credential"].as_str(), Some(credential), "{shown}");
            assert_eq!(answer["actor"]["id"].as_str(), actor, "{shown}");
        }
    }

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
