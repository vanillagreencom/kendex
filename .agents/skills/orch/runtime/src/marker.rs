//! The launch record a lane's turn-end hook reads: the marker under the
//! checkout's common git directory (`lane-mail/<item in lower case>`,
//! holding the lane's root), the lane's own mailbox directory under its
//! root (`tmp/lane-mail/<item>`), the refresh record in the worktree's git
//! directory (`lane-refresh`), the read-only record beside it
//! (`lane-read-only`), which `record-push` and the turn-end hook read, and the
//! launch-fields record beside the marker (`lane-launch/<item in lower
//! case>.json`). This module owns their spellings and the containment over
//! them, so a hosted launch composing a path for the provider and a local
//! launch writing one land the record where its reader reads it.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use agent_runtime::harness::Harness;
use agent_runtime::host::{self, Place};
use agent_runtime::reading::Reading;
use serde_json::{Map, Value};

use crate::error::Result;
use crate::watch::context::ContextRecord;

/// The bound on one `git rev-parse` of the lane's checkout.
const GIT_BOUND: Duration = Duration::from_secs(30);
/// The mailbox's context reading, kept across a resumed session only.
pub const CONTEXT_RECORD: &str = "context.json";
const MARKER_DIR: &str = "lane-mail";

fn refused(key: &'static str, fields: &[(&str, &str)]) -> crate::Error {
    crate::Error::from(agent_runtime::Error::refused(key, fields))
}

/// The item as a path component: ASCII letters, digits, dot, underscore
/// and hyphen, never empty, `.` or `..`, the alphabet the hook composes the
/// marker's name in. A name outside it would name another path.
pub fn item_name(item: &str) -> Result<&str> {
    let plain = item
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if item.is_empty() || item == "." || item == ".." || !plain {
        return Err(refused("marker-item-invalid", &[("item", item)]));
    }
    Ok(item)
}

pub fn marker_path(common: &Path, item: &str) -> PathBuf {
    common.join(MARKER_DIR).join(item.to_ascii_lowercase())
}

pub fn launch_path(common: &Path, item: &str) -> PathBuf {
    common
        .join("lane-launch")
        .join(format!("{}.json", item.to_ascii_lowercase()))
}

pub fn refresh_path(git_dir: &Path) -> PathBuf {
    git_dir.join("lane-refresh")
}

pub fn read_only_path(git_dir: &Path) -> PathBuf {
    git_dir.join("lane-read-only")
}

/// The private mark, which `worktree push` reads as [`read_only_record`] does.
pub(crate) fn private_path(git_dir: &Path) -> PathBuf {
    git_dir.join("lane-private")
}

#[derive(PartialEq, Eq)]
pub(crate) enum ReadOnlyRecord {
    Clear,
    Held,
    NonFile,
}

pub(crate) fn read_only_record(path: &Path) -> Result<ReadOnlyRecord> {
    use ReadOnlyRecord::{Clear, Held, NonFile};
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => Ok(NonFile),
        Ok(meta) if meta.len() > 0 => Ok(Held),
        Ok(_) => Ok(Clear),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Clear),
        Err(e) => Err(agent_runtime::Error::io("read-only-record-read", path, e).into()),
    }
}

pub fn mailbox_path(root: &Path, item: &str) -> PathBuf {
    root.join("tmp").join("lane-mail").join(item)
}

/// The tmux pane identity carried by a context reading.
pub(crate) fn pane_key(server: u32, pane: &str) -> String {
    format!("{server} {pane}")
}

/// The worktree git directory and the common git directory a linked
/// worktree's `.git` file names (`gitdir: <clone>/.git/worktrees/<name>`);
/// `None` for any other content, a checkout's own `.git` directory
/// included, since neither names a path a remote caller can use.
pub fn git_dirs_of(gitfile: &str) -> Option<(PathBuf, PathBuf)> {
    let git_dir = gitfile.trim_end_matches('\n').strip_prefix("gitdir: /")?;
    let git_dir = format!("/{git_dir}");
    let common = git_dir.rsplit_once("/worktrees/")?.0;
    if !common.ends_with("/.git") {
        return None;
    }
    Some((PathBuf::from(&git_dir), PathBuf::from(common)))
}

/// The directories git names for a checkout: its root, its own git
/// directory and the common one.
#[derive(PartialEq, Eq)]
pub struct Checkout {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub common: PathBuf,
}

/// The local Git files backend's registration. Only the controller's base
/// checkout or an independently admitted common directory can anchor it.
pub(crate) fn registered(worktree: &Path, common: Option<&Path>) -> Result<Checkout> {
    local_registration(worktree, common).map_err(|cause| {
        refused(
            "checkout-registration",
            &[("path", &worktree.display().to_string()), ("cause", &cause)],
        )
    })
}

fn local_registration(
    worktree: &Path,
    expected: Option<&Path>,
) -> std::result::Result<Checkout, String> {
    let root = worktree
        .canonicalize()
        .map_err(|e| format!("root:{}", e.kind()))?;
    let entry = root.join(".git");
    let meta = std::fs::symlink_metadata(&entry).map_err(|e| format!("git-entry:{}", e.kind()))?;
    if meta.is_dir() {
        if expected.is_some_and(|common| common != entry) {
            return Err("common-mismatch".into());
        }
        return Ok(Checkout {
            root,
            git_dir: entry.clone(),
            common: entry,
        });
    }
    let git_dir = registration_path(&entry, "gitdir: ")?;
    let common = git_dir
        .parent()
        .filter(|parent| parent.file_name().is_some_and(|name| name == "worktrees"))
        .and_then(Path::parent)
        .filter(|common| common.file_name().is_some_and(|name| name == ".git"))
        .ok_or("admin-not-registered")?;
    if expected.is_some_and(|expected| common != expected) {
        return Err("common-mismatch".into());
    }
    check_linked_registration(&entry, &git_dir, common)?;
    Ok(Checkout {
        root,
        common: common.to_owned(),
        git_dir,
    })
}

/// The reciprocal registration a launch can protect, including a bare
/// store with no main checkout. Close and map keep their narrower reader.
pub(crate) fn verify_linked_registration(checkout: &Checkout) -> Result<()> {
    let entry = checkout.root.join(".git");
    let check = || {
        if checkout.git_dir.parent() != Some(checkout.common.join("worktrees").as_path())
            || registration_path(&entry, "gitdir: ")? != checkout.git_dir
        {
            return Err("admin-not-registered".into());
        }
        check_linked_registration(&entry, &checkout.git_dir, &checkout.common)
    };
    check().map_err(|cause| {
        refused(
            "checkout-registration",
            &[
                ("path", &checkout.root.display().to_string()),
                ("cause", &cause),
            ],
        )
    })
}

fn check_linked_registration(
    entry: &Path,
    git_dir: &Path,
    common: &Path,
) -> std::result::Result<(), String> {
    if !std::fs::symlink_metadata(git_dir)
        .map_err(|e| format!("admin-entry:{}", e.kind()))?
        .is_dir()
        || !std::fs::symlink_metadata(git_dir.join("HEAD")).is_ok_and(|meta| meta.is_file())
        || registration_path(&git_dir.join("gitdir"), "")? != entry
        || registration_path(&git_dir.join("commondir"), "")? != common
    {
        return Err("registration-mismatch".into());
    }
    // Git can leave prunable entries behind. A second live backlink to this
    // checkout still makes its registration ambiguous.
    let registrations = std::fs::read_dir(common.join("worktrees"))
        .map_err(|e| format!("worktrees:{}", e.kind()))?;
    for registration in registrations {
        let registration = registration.map_err(|e| format!("worktrees:{}", e.kind()))?;
        let sibling = registration.path();
        if sibling != git_dir
            && registration
                .file_type()
                .map_err(|e| format!("worktrees:{}", e.kind()))?
                .is_dir()
            && registration_path(&sibling.join("gitdir"), "").is_ok_and(|link| link == entry)
        {
            return Err("registration-ambiguous".into());
        }
    }
    Ok(())
}

/// Git resolves each relative entry from the directory containing that file.
/// Check components before folding `..` so a symlink cannot change its meaning.
#[allow(
    clippy::disallowed_methods,
    reason = "read the plain Git registration links without invoking checkout policy"
)]
fn registration_path(file: &Path, prefix: &str) -> std::result::Result<PathBuf, String> {
    let context = file.file_name().unwrap_or_default().to_string_lossy();
    let fail = |cause: &str| format!("{context}:{cause}");
    if !std::fs::symlink_metadata(file)
        .map_err(|e| fail(&e.kind().to_string()))?
        .is_file()
    {
        return Err(fail("not-file"));
    }
    let text = std::fs::read_to_string(file).map_err(|e| fail(&e.kind().to_string()))?;
    let target = text
        .strip_prefix(prefix)
        .map(|path| path.trim_end_matches(['\n', '\r']))
        .filter(|path| !path.is_empty() && !path.contains(['\n', '\r', '\0']))
        .ok_or_else(|| fail("invalid-path"))?;
    let absolute = file.with_file_name(target);
    let mut path = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(name) => {
                path.push(name);
                if std::fs::symlink_metadata(&path)
                    .map_err(|e| fail(&e.kind().to_string()))?
                    .file_type()
                    .is_symlink()
                {
                    return Err(fail("symlink"));
                }
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => path.push(component),
        }
    }
    Ok(path)
}

/// Where the record of a launch into `worktree` belongs, read from git;
/// a checkout git cannot answer for is refused by its cause.
pub fn checkout(worktree: &Path) -> Result<Checkout> {
    located(worktree)?.map_err(|words| {
        let line = words.lines().next().unwrap_or("");
        refused("marker-git-failed", &[("cause", line)])
    })
}

/// The checkout `worktree` is in as git answers for it: its directories,
/// or git's own words of refusal, read in the C locale so a reader can tell
/// a directory outside any repository by them.
#[allow(
    clippy::disallowed_methods,
    reason = "the marker's one read of the lane's checkout roots, `git rev-parse` through the one runner; it acts on nothing"
)]
pub fn located(worktree: &Path) -> Result<std::result::Result<Checkout, String>> {
    let dir = worktree.display().to_string();
    let (program, prefix, isolation) = git_start();
    let mut args: Vec<&str> = prefix;
    let mut env: Vec<(&str, &std::ffi::OsStr)> = isolation
        .iter()
        .map(|(name, value)| (*name, value.as_os_str()))
        .collect();
    env.push(("LC_ALL", std::ffi::OsStr::new("C")));
    args.extend([
        "-C",
        &dir,
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
    ]);
    let out = host::run_tagged_in(
        "launch",
        "git",
        program,
        "rev-parse",
        &args,
        Place {
            cwd: None,
            env: &env,
        },
        GIT_BOUND,
    )
    .map_err(|e| refused("marker-git-failed", &[("cause", &e.to_string())]))?;
    if !out.status.success() {
        let words = host::stderr_text(&out);
        return Ok(Err(words.trim_end_matches('\n').to_owned()));
    }
    let text = host::stdout_text(&out);
    let mut lines = text.lines();
    match (lines.next(), lines.next(), lines.next()) {
        (Some(root), Some(git_dir), Some(common)) => Ok(Ok(Checkout {
            root: PathBuf::from(root),
            git_dir: PathBuf::from(git_dir),
            common: PathBuf::from(common),
        })),
        _ => Err(refused(
            "marker-git-failed",
            &[("cause", "rev-parse-short")],
        )),
    }
}

/// How `git` starts: its program, the arguments before git's own and what
/// it runs with beside the process's environment.
type GitStart = (
    &'static Path,
    Vec<&'static str>,
    Vec<(&'static str, std::ffi::OsString)>,
);

#[cfg(not(test))]
fn git_start() -> GitStart {
    (
        Path::new("/bin/sh"),
        vec!["-c", CLEARED_GIT, "git"],
        Vec::new(),
    )
}

/// Under the crate's own rows, `git` through [`CLEARED_GIT`] with a scratch
/// home and no global or system configuration, so no row reads the
/// operator's files or, run inside a git hook, the hook's repository.
#[cfg(test)]
fn git_start() -> GitStart {
    (
        Path::new("/bin/sh"),
        vec!["-c", CLEARED_GIT, "git"],
        vec![
            ("HOME", std::env::temp_dir().join("isolated-home").into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
        ],
    )
}

/// A shell body that runs `git` with its arguments once every
/// repository-local variable git names (`git rev-parse --local-env-vars`)
/// is unset: a git hook's environment carries `GIT_DIR`, `GIT_INDEX_FILE`
/// and `GIT_WORK_TREE`, and git honours `GIT_DIR` and `GIT_WORK_TREE` over
/// the checkout `-C` names.
const CLEARED_GIT: &str = "unset $(git rev-parse --local-env-vars); exec git \"$@\"";

/// What a component of the record may be before anything is written: a
/// directory or nothing, a plain file or nothing, never a link, so a
/// launch never writes through a path a peer put there.
#[derive(Clone, Copy)]
enum Kind {
    Dir,
    File,
}

fn contained(path: &Path, kind: Kind) -> Result<()> {
    let unsafe_path = || refused("marker-unsafe", &[("path", &path.display().to_string())]);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(unsafe_path()),
        Ok(meta) => match kind {
            Kind::Dir if meta.is_dir() => Ok(()),
            Kind::File if meta.is_file() => Ok(()),
            Kind::Dir | Kind::File => Err(unsafe_path()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(refused(
            "marker-unreadable",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )),
    }
}

/// Refuse `marker-unsafe` where the lane's mailbox under `root`, or the
/// `lane-mail` folder above it, is a link or not a directory: the lane
/// writes both, and a link there leads a host write or removal outside
/// them. `tmp` itself may be a link, since a worktree setup links it.
pub fn mailbox_contained(root: &Path, item: &str) -> Result<()> {
    let item = item_name(item)?;
    for dir in [root.join("tmp").join("lane-mail"), mailbox_path(root, item)] {
        contained(&dir, Kind::Dir)?;
    }
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "the mailbox's writer creates the contained directory for the setup grants"
)]
pub(crate) fn prepare_mailbox(root: &Path, item: &str) -> Result<()> {
    mailbox_contained(root, item)?;
    let path = mailbox_path(root, item);
    std::fs::create_dir_all(&path)
        .map_err(|e| agent_runtime::Error::io("prepare-lane-mailbox", &path, e).into())
}

/// The resumed session whose context reading the mailbox keeps: the
/// harness word and the session id as the mailbox records them.
#[derive(Debug)]
pub struct Resumed<'a> {
    pub harness: &'a str,
    pub session_id: &'a str,
}

/// A resumed session's retained reading, before the opener has a pane.
#[derive(Debug)]
pub struct KeptContext<'a> {
    path: PathBuf,
    resumed: Resumed<'a>,
}

impl KeptContext<'_> {
    /// Bind the retained reading before the resumed harness can run a hook.
    pub(crate) fn bind_pane(
        &self,
        pane: &agent_runtime::effects::Pane,
        confined: bool,
    ) -> agent_runtime::Result<()> {
        if let Some(reading) = context_kept(&self.path, &self.resumed)? {
            let bind = self.resumed.harness != Harness::Claude.name() || !confined;
            let key = bind.then(|| pane_key(pane.server.pid, &pane.id));
            ContextRecord::rebind_pane(&self.path, reading, key)?;
        }
        Ok(())
    }
}

/// Write the launch record for `item` into `worktree`: the marker holding
/// the root, the mailbox directory, the refresh record for a refresh lane
/// (removed otherwise, so a relaunch states it again), the launch-fields
/// record removed (a local launch has none), and the mailbox's context
/// reading kept only across the session `resumed` names. Every component
/// is judged before anything is made, so a refusal leaves the tree as it
/// was; `tmp` itself may be a link, since a worktree setup links it.
pub fn write<'a>(
    worktree: &Path,
    item: &str,
    refresh: bool,
    resumed: Option<Resumed<'a>>,
) -> Result<Option<KeptContext<'a>>> {
    write_checked(&checkout(worktree)?, item, refresh, resumed)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the launch record's writer: the marker, the mailbox directory and the refresh record, written before the window the hook will judge opens"
)]
pub(crate) fn write_checked<'a>(
    checkout: &Checkout,
    item: &str,
    refresh: bool,
    resumed: Option<Resumed<'a>>,
) -> Result<Option<KeptContext<'a>>> {
    let item = item_name(item)?;
    let Checkout {
        root,
        git_dir,
        common,
    } = checkout;
    let marker = marker_path(common, item);
    let launch = launch_path(common, item);
    let refresh_record = refresh_path(git_dir);
    let mailbox = mailbox_path(root, item);
    for dir in [common.join(MARKER_DIR), common.join("lane-launch")] {
        contained(&dir, Kind::Dir)?;
    }
    mailbox_contained(root, item)?;
    for file in [&marker, &refresh_record, &launch] {
        contained(file, Kind::File)?;
    }
    let write_failed = |path: &Path, e: &dyn std::fmt::Display| {
        refused(
            "marker-write-failed",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    };
    for dir in [common.join(MARKER_DIR), mailbox.clone()] {
        std::fs::create_dir_all(&dir).map_err(|e| write_failed(&dir, &e))?;
    }
    let context = mailbox.join(CONTEXT_RECORD);
    let kept = if let Some(resumed) = resumed
        && context_kept(&context, &resumed)?.is_some()
    {
        Some(KeptContext {
            path: context,
            resumed,
        })
    } else {
        remove(&context)?;
        None
    };
    let root_line = format!("{}\n", root.display());
    replace(&marker, root_line.as_bytes())?;
    remove(&launch)?;
    if refresh {
        replace(&refresh_record, root_line.as_bytes())?;
    } else {
        remove(&refresh_record)?;
    }
    Ok(kept)
}

/// Read the context at `context` only if it is the resumed session's own:
/// its `harness` and `session_id` equal the resumed identity. A reading
/// that cannot be read refuses, since the launch cannot decide what the
/// lane continues from.
#[allow(
    clippy::disallowed_methods,
    reason = "the context record is read by its path, three-valued: absent is nothing to keep"
)]
fn context_kept(
    context: &Path,
    resumed: &Resumed<'_>,
) -> agent_runtime::Result<Option<Map<String, Value>>> {
    let text = match std::fs::symlink_metadata(context) {
        Ok(meta) if !meta.is_file() => return Ok(None),
        Ok(_) => std::fs::read_to_string(context),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => Err(e),
    }
    .map_err(|e| {
        agent_runtime::Error::refused(
            "marker-context-unreadable",
            &[
                ("path", &context.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    })?;
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            return Err(agent_runtime::Error::refused(
                "marker-context-unreadable",
                &[
                    ("path", &context.display().to_string()),
                    ("cause", &e.to_string()),
                ],
            ));
        }
    };
    let Value::Object(fields) = value else {
        return Ok(None);
    };
    let matches = fields.get("harness").and_then(Value::as_str) == Some(resumed.harness)
        && fields.get("session_id").and_then(Value::as_str) == Some(resumed.session_id);
    Ok(matches.then_some(fields))
}

/// Replace `path` with `bytes` through a temporary file beside it, so a
/// reader meets the whole record or the one before it.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch record's atomic write, beside the record it replaces"
)]
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    agent_runtime::record::replace_bytes(path, bytes).map_err(|e| {
        refused(
            "marker-write-failed",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "the launch record's removal of the record a launch does not carry"
)]
fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(refused(
            "marker-write-failed",
            &[
                ("path", &path.display().to_string()),
                ("cause", &e.to_string()),
            ],
        )),
    }
}

/// The root the marker for `item` under `worktree`'s common git directory
/// holds, read three-valued: `Gone` where no marker stands, `Unreadable`
/// where the checkout or the marker could not be read.
pub fn read(worktree: &Path, item: &str) -> Reading<String> {
    if item_name(item).is_err() {
        return Reading::Unreadable {
            cause: "marker-item-invalid",
        };
    }
    let Ok(checkout) = checkout(worktree) else {
        return Reading::Unreadable {
            cause: "marker-git-failed",
        };
    };
    read_in(&checkout.common, item)
}

/// The root the marker for `item` holds, read from the checkout the
/// directory `cwd` is in, under the common git directory git names for it,
/// where the launch writes it whatever the checkout's layout (a linked
/// worktree, a separate git directory, a bare repository's worktree):
/// `Gone` where git reports no repository at `cwd`, which holds no marker,
/// else as [`read`] answers.
pub fn read_from(cwd: &Path, item: &str) -> Reading<String> {
    if item_name(item).is_err() {
        return Reading::Unreadable {
            cause: "marker-item-invalid",
        };
    }
    match located(cwd) {
        Ok(Ok(checkout)) => read_in(&checkout.common, item),
        Ok(Err(line)) if line.starts_with("fatal: not a git repository") => Reading::Gone,
        Ok(Err(_)) | Err(_) => Reading::Unreadable {
            cause: "marker-git-failed",
        },
    }
}

/// The root the marker for `item` holds under the common git directory
/// `common`, read three-valued as [`read`] reads it. A marker is a plain
/// file the launch writes, never a link: one present in any other form is
/// unreadable, never read through and never read as absent.
pub fn read_in(common: &Path, item: &str) -> Reading<String> {
    let Ok(item) = item_name(item) else {
        return Reading::Unreadable {
            cause: "marker-item-invalid",
        };
    };
    match read_marker(&marker_path(common, item)) {
        Ok(root) => Reading::Live(root),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Reading::Gone,
        Err(_) => Reading::Unreadable {
            cause: "marker-unreadable",
        },
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "read only plain launch marker files"
)]
fn read_marker(path: &Path) -> io::Result<String> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("the launch marker is not a plain file"));
    }
    Ok(std::fs::read_to_string(path)?
        .trim_end_matches('\n')
        .to_owned())
}

/// The marker's lowercase item for this root. An unreadable candidate
/// leaves the binding undecided even if another marker names the root.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch records' directory is the source of worktree-to-item bindings"
)]
pub(crate) fn item_at(
    common: &Path,
    root: &Path,
) -> std::result::Result<Option<String>, (PathBuf, io::Error)> {
    let dir = common.join(MARKER_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err((dir, e)),
    };
    let mut item = None;
    for entry in entries {
        let entry = entry.map_err(|e| (dir.clone(), e))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // replace() stages dot-prefixed files beside the markers.
        if name.starts_with('.')
            || name.bytes().any(|byte| byte.is_ascii_uppercase())
            || item_name(&name).is_err()
        {
            continue;
        }
        let path = entry.path();
        let bound = match read_marker(&path) {
            Ok(bound) => bound,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err((path, e)),
        };
        if std::ffi::OsStr::new(&bound) == root.as_os_str() && item.replace(name).is_some() {
            return Err((dir, io::Error::other("multiple markers bind this checkout")));
        }
    }
    Ok(item)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the rows make the checkouts, links and records the writer judges"
)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("/bin/sh")
            .args(["-c", CLEARED_GIT, "git", "-C"])
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("HOME", dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A row run inside a git hook inherits the hook's repository-local
    /// variables, and git honours `GIT_DIR` and `GIT_COMMON_DIR` over `-C`
    /// and `GIT_WORK_TREE` over the checkout it finds: the three of git's
    /// listing that move the roots `located` reads. The row runs itself as
    /// a child with an outer repository's values of the three inherited,
    /// and the child's `checkout` reads the checkout it names.
    #[test]
    fn a_row_run_under_a_git_hooks_variables_reads_the_checkout_it_names() {
        const NAME: &str =
            "marker::tests::a_row_run_under_a_git_hooks_variables_reads_the_checkout_it_names";
        if let Some(inner) = std::env::var_os("MARKER_HOOK_CHILD") {
            let inner = PathBuf::from(inner);
            let found = checkout(&inner).unwrap();
            assert_eq!(found.root, inner);
            assert_eq!(found.git_dir, inner.join(".git"));
            assert_eq!(found.common, inner.join(".git"));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let outer = base.join("outer");
        fs::create_dir_all(&outer).unwrap();
        git(&outer, &["init", "-q"]);
        let inner = checkout_in(&base.join("inner"));
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("MARKER_HOOK_CHILD", &inner)
            .env("GIT_DIR", outer.join(".git"))
            .env("GIT_WORK_TREE", &outer)
            .env("GIT_COMMON_DIR", outer.join(".git"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn checkout_in(dir: &Path) -> PathBuf {
        let root = dir.join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        root
    }

    #[test]
    fn a_resumed_claude_keeps_its_new_pane_only_when_unconfined() {
        use agent_runtime::effects::{Pane, Server};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let root = checkout_in(dir.path());
        write(&root, "KEN-7", false, None).unwrap();
        let context = mailbox_path(&root, "KEN-7").join(CONTEXT_RECORD);
        let pane = Pane {
            server: Server {
                socket: root.join("fleet.sock"),
                pid: 22,
                start: 1,
            },
            id: "%7".to_owned(),
            window: "@7".to_owned(),
            session: "fleet".to_owned(),
        };
        let stale = json!({
            "harness": "claude", "session_id": "s-1", "pane_key": "11 %3",
            "tokens": 42, "extra_reading": {"value": 7},
        });
        for (confined, expected_pane) in [(false, json!("22 %7")), (true, Value::Null)] {
            fs::write(&context, stale.to_string()).unwrap();
            let kept = write(
                &root,
                "KEN-7",
                false,
                Some(Resumed {
                    harness: "claude",
                    session_id: "s-1",
                }),
            )
            .unwrap()
            .unwrap();
            kept.bind_pane(&pane, confined).unwrap();
            let record: Value = serde_json::from_slice(&fs::read(&context).unwrap()).unwrap();
            let mut expected = stale.clone();
            expected["pane_key"] = expected_pane;
            assert_eq!(record, expected, "confined={confined}");
        }
    }

    /// A linked `tmp` is a worktree setup's own and is admitted; every other
    /// component as a link or the wrong kind refuses before anything is made.
    #[test]
    fn a_linked_or_wrong_kind_component_refuses_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let root = checkout_in(dir.path());
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        type Plant<'a> = &'a dyn Fn(&Path);
        let rows: [(&str, Plant); 5] = [
            ("lane-mail linked", &|r: &Path| {
                symlink(&elsewhere, r.join(".git").join("lane-mail")).unwrap();
            }),
            ("marker a directory", &|r: &Path| {
                fs::create_dir_all(r.join(".git").join("lane-mail").join("ken-7")).unwrap();
            }),
            ("mailbox root linked", &|r: &Path| {
                fs::create_dir_all(r.join("tmp")).unwrap();
                symlink(&elsewhere, r.join("tmp").join("lane-mail")).unwrap();
            }),
            ("item mailbox a file", &|r: &Path| {
                fs::create_dir_all(r.join("tmp").join("lane-mail")).unwrap();
                fs::write(r.join("tmp").join("lane-mail").join("KEN-7"), "x").unwrap();
            }),
            ("refresh record linked", &|r: &Path| {
                symlink(&elsewhere, r.join(".git").join("lane-refresh")).unwrap();
            }),
        ];
        for (name, plant) in rows {
            let sub = dir.path().join(name.replace(' ', "-"));
            fs::create_dir_all(&sub).unwrap();
            let root = checkout_in(&sub);
            plant(&root);
            let err = write(&root, "KEN-7", true, None).expect_err(name);
            assert_eq!(err.key(), "marker-unsafe", "{name}: {err}");
            assert!(
                !root.join(".git").join("lane-mail").join("ken-7").is_file(),
                "{name}: nothing written"
            );
        }
        // A linked `tmp` is a worktree setup's own and is admitted.
        let linked_tmp = dir.path().join("linked-tmp");
        fs::create_dir_all(&linked_tmp).unwrap();
        symlink(&linked_tmp, root.join("tmp")).unwrap();
        write(&root, "KEN-7", false, None).unwrap();
        assert_eq!(
            fs::read_to_string(marker_path(&root.join(".git"), "KEN-7")).unwrap(),
            format!("{}\n", fs::canonicalize(&root).unwrap().display())
        );
        let mailbox = fs::canonicalize(mailbox_path(&root, "KEN-7")).unwrap();
        assert!(mailbox.is_dir());
        assert!(mailbox.starts_with(fs::canonicalize(&linked_tmp).unwrap()));
    }

    #[test]
    fn the_context_reading_survives_only_the_resumed_session_and_the_refresh_record_follows_the_launch()
     {
        let dir = tempfile::tempdir().unwrap();
        let root = checkout_in(dir.path());
        write(&root, "KEN-7", true, None).unwrap();
        let context = mailbox_path(&root, "KEN-7").join(CONTEXT_RECORD);
        fs::write(
            &context,
            r#"{"harness":"claude","session_id":"s-1","context":5}"#,
        )
        .unwrap();
        let git_dir = root.join(".git");
        assert!(refresh_path(&git_dir).is_file(), "a refresh lane's record");
        write(
            &root,
            "KEN-7",
            false,
            Some(Resumed {
                harness: "claude",
                session_id: "s-1",
            }),
        )
        .unwrap();
        assert!(context.is_file(), "the resumed session keeps its reading");
        assert!(
            !refresh_path(&git_dir).exists(),
            "a relaunch states refresh again"
        );
        write(
            &root,
            "KEN-7",
            false,
            Some(Resumed {
                harness: "claude",
                session_id: "s-2",
            }),
        )
        .unwrap();
        assert!(!context.exists(), "another session inherits nothing");
        fs::write(&context, "not json").unwrap();
        let err = write(
            &root,
            "KEN-7",
            false,
            Some(Resumed {
                harness: "claude",
                session_id: "s-1",
            }),
        )
        .expect_err("an unreadable reading refuses");
        assert_eq!(err.key(), "marker-context-unreadable");
        assert_eq!(
            read(&root, "KEN-7"),
            Reading::Live(fs::canonicalize(&root).unwrap().display().to_string())
        );
        assert_eq!(read(&root, "ken-x"), Reading::Gone);
        assert!(matches!(
            read(&dir.path().join("missing"), "KEN-7"),
            Reading::Unreadable { .. }
        ));
        assert_eq!(item_name("..").unwrap_err().key(), "marker-item-invalid");
        assert_eq!(item_name("KEN 7").unwrap_err().key(), "marker-item-invalid");
        assert_eq!(
            git_dirs_of("gitdir: /srv/clone/.git/worktrees/lane\n"),
            Some((
                PathBuf::from("/srv/clone/.git/worktrees/lane"),
                PathBuf::from("/srv/clone/.git")
            ))
        );
        assert_eq!(git_dirs_of("gitdir: ../relative"), None);
        assert_eq!(git_dirs_of("gitdir: /srv/clone/.git"), None);
    }

    /// A worker can write beside each note of a launch. A link that it leaves
    /// under the name of a temporary file changes no file behind it.
    #[test]
    fn a_link_under_a_temporary_name_changes_no_file_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = checkout_in(dir.path());
        let git_dir = root.join(".git");
        let person = dir.path().join("person");
        fs::write(&person, "person\n").unwrap();
        let notes = [
            marker_path(&git_dir, "KEN-7"),
            refresh_path(&git_dir),
            private_path(&git_dir),
        ];
        for note in &notes {
            fs::create_dir_all(note.parent().unwrap()).unwrap();
            let name = note.file_name().unwrap().to_str().unwrap();
            let pid = std::process::id();
            for temp in [format!(".{name}.{pid}"), format!(".{name}.{pid}.0.tmp")] {
                symlink(&person, note.with_file_name(temp)).unwrap();
            }
        }
        write(&root, "KEN-7", true, None).unwrap();
        replace(&notes[2], b"private\n").unwrap();
        assert_eq!(fs::read_to_string(&person).unwrap(), "person\n");
        let line = format!("{}\n", fs::canonicalize(&root).unwrap().display());
        for (note, text) in notes.iter().zip([line.as_str(), &line, "private\n"]) {
            assert!(note.symlink_metadata().unwrap().is_file(), "{note:?}");
            assert_eq!(fs::read_to_string(note).unwrap(), text, "{note:?}");
        }
    }
}
