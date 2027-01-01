//! A private item: `worktree push` sends none of its commits while the item
//! is marked. The lane record keeps the mark as `private`, and `lane-private`
//! in the checkout's git directory carries it to that check. Either one marks
//! the item, and so does a file that cannot be read. A stopped save goes into
//! a Git bundle, which the overseer copies into the item's state folder.

use std::path::{Path, PathBuf};

use agent_runtime::intent::{EffectOp, Intent};
use agent_runtime::record::{self, Locking};
use serde_json::{Value, json};

use super::push::{self, SavedFile};
use crate::error::{Error, Result};
use crate::marker::{self, ReadOnlyRecord};
use crate::settings::Settings;
use crate::state::{self, Lane};
use crate::watch::hosted::{self, Answer};

const WORKTREE_HELP: &str = ".agents/skills/worktree/scripts/lib/help.sh";
pub(super) const CAPABILITY: &str = "\nManaged attempt capability: lane-private-v1.\n";

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// Mark the item. A worker marks its own checkout and tells its overseer.
    Set,
    /// Overseer only: take the mark off, so that the next push publishes.
    Clear,
    /// Overseer only: copy the newest saved file into the item's state folder.
    Copy,
}

pub fn run(action: Action, item: &str, settings: &Settings, locking: Locking) -> Result<Value> {
    let item = marker::item_name(item)?;
    let set = action == Action::Set;
    let origin = settings.reads.lane_origin.as_deref();
    if origin.is_some() || settings.roots.project != settings.roots.common {
        if !set {
            return Err(refuse(item, "overseer-only", ""));
        }
        let root = origin.unwrap_or(&settings.roots.project);
        let carried = Files(None, item).carry(root, true)?;
        tell(settings, item, root)?;
        return Ok(json!({"item": item, "private": true, "carried": carried}));
    }
    let fleet = record::fleet_path(&settings.state_dir);
    // A refusal below leaves the record marked, which holds the next launch.
    let lane = lane(&fleet, item, set.then_some(true), locking)?;
    let files = Files(lane.mail_host(), item);
    if action == Action::Copy {
        return copy(settings, &lane, &files);
    }
    if set && lane.session_channel() {
        return Err(refuse(item, "session-unsupported", ""));
    }
    let root = lane.mail_root.as_deref().map(Path::new);
    let carried = root.map_or(Ok(false), |root| files.carry(root, set));
    let carried = match (carried, files.0) {
        (Err(unread), Some(host)) if !set => gone(&lane, host, unread)?,
        (carried, _) => carried?,
    };
    if !set {
        self::lane(&fleet, item, Some(false), locking)?;
    }
    Ok(json!({"item": item, "private": set, "carried": carried}))
}

/// A clear whose file did not answer goes on only where the provider lists no
/// sandbox, which leaves no file to empty.
fn gone(lane: &Lane, host: &str, unread: Error) -> Result<bool> {
    let rows = hosted::listing(Path::new(""), host);
    match rows.and_then(|rows| hosted::lane_sandbox(&rows, lane)) {
        Ok(None) => Ok(false),
        Ok(Some(_)) => {
            let detail = format!("start the sandbox or relaunch, then clear again: {unread}");
            Err(refuse(&lane.item, "sandbox-unread", &detail))
        }
        Err(_) => Err(unread),
    }
}

/// Whether the lane record marks the item. An unknown value marks it.
pub(crate) fn recorded(lane: &Lane) -> bool {
    !matches!(lane.extra.get("private"), None | Some(Value::Bool(false)))
}

/// Before a launch starts its harness: bring the file's mark into the record
/// and the record's mark into the file. It takes neither off. `true` where
/// the provider gave no answer for the file, which leaves both as they are:
/// the push check on the host still stops on a file it cannot read.
pub(crate) fn launch(fleet: &Path, locking: Locking, lane: &Lane, root: &Path) -> Result<bool> {
    let files = Files(lane.mail_host(), &lane.item);
    if !recorded(lane) {
        let marked = files.marked(root)?;
        if marked != Some(true) {
            return Ok(marked.is_none());
        }
        self::lane(fleet, &lane.item, Some(true), locking)?;
    }
    files.carry(root, true).map(|_| false)
}

/// Whether the item counts as marked at a pause and a local close: by its
/// record, else by its file, and a file that could not be read marks it.
pub(crate) fn stands(lane: &Lane) -> bool {
    let files = Files(lane.mail_host(), &lane.item);
    let marked = |root| files.marked(Path::new(root)).ok().flatten() != Some(false);
    recorded(lane) || lane.mail_root.as_deref().is_some_and(marked)
}

pub(crate) fn park_mark(lane: &Lane) -> Result<bool> {
    lane.mail_root.as_deref().map_or(Ok(false), |root| {
        Files(lane.mail_host(), &lane.item)
            .read_mark(Path::new(root), true)
            .map(|marked| marked == Some(true))
    })
}

pub(crate) fn record_mark(fleet: &Path, item: &str, locking: Locking) -> Result<()> {
    lane(fleet, item, Some(true), locking).map(|_| ())
}

/// The checked copy of `head`, or the base's own hold on it. `Err` tells an
/// old copy from none.
pub(crate) fn held(
    settings: &Settings,
    item: &str,
    head: &str,
) -> std::result::Result<(), &'static str> {
    let files = std::fs::read_dir(state::item_dir(&settings.state_dir, item));
    let names = files.into_iter().flatten().flatten();
    let copies: Vec<String> = names
        .filter_map(|file| file.file_name().into_string().ok())
        .filter(|name| name.starts_with("private-"))
        .collect();
    if copies.contains(&copy_name(head)) || push::based(&settings.roots.project, head) {
        return Ok(());
    }
    Err(if copies.is_empty() { "missing" } else { "old" })
}

/// Before a full local close, the checkout goes only once its head is held. A close
/// that removed the item's files has made the test, and took the copy along.
pub(crate) fn closable(settings: &Settings, lane: &Lane, intents: &[Intent]) -> Result<()> {
    if let Some(host) = lane.mail_host() {
        if recorded(lane)
            && !hosted::capabilities(Path::new(""), host).is_ok_and(|caps| caps.preserve_file)
        {
            return Err(refuse(
                &lane.item,
                "hosted-close-unsupported",
                "preserve-file=verb",
            ));
        }
        return Ok(());
    }
    let root = Path::new(lane.mail_root.as_deref().unwrap_or(""));
    // A close keeps a checkout it cannot read.
    let checkout = Files(None, &lane.item).checkout(root);
    let judged = |i: &Intent| i.open() && json!(i.observation)["item_files"] == "removed";
    if !matches!(checkout, Ok(Some(_))) || intents.iter().any(judged) || !stands(lane) {
        return Ok(());
    }
    let head = push::head(root)?;
    held(settings, &lane.item, &head)
        .map_err(|copy| refuse(&lane.item, &format!("copy-{copy}"), &head))
}

fn copy_name(head: &str) -> String {
    format!("private-{head}.bundle")
}

fn refuse(item: &str, cause: &str, detail: &str) -> Error {
    let fields = [("item", item), ("cause", cause), ("detail", detail)];
    agent_runtime::Error::refused("private-refused", &fields).into()
}

/// The item's lane record as read, its mark then written where `set` names one.
#[allow(clippy::disallowed_methods, reason = "the mark's own write")]
fn lane(fleet: &Path, item: &str, set: Option<bool>, locking: Locking) -> Result<Lane> {
    let attempt = || {
        let read = super::loaded(fleet)?.doc;
        let lanes = super::lanes(fleet, &read)?;
        let index = lanes.iter().position(|lane| lane.item == item);
        let index = index.ok_or_else(|| Error::LaneMissing { item: item.into() })?;
        if let Some(set) = set {
            let mut doc = read.clone();
            record::set(super::lane_doc_mut(fleet, &mut doc, index)?, "private", set);
            record::store(fleet, &read, &doc, locking)?;
        }
        Ok(lanes[index].clone())
    };
    record::reread(attempt, Error::key)
}

/// A worker cannot write the lane record, so it asks its overseer to.
#[allow(clippy::disallowed_methods, reason = "a transient mail payload")]
fn tell(settings: &Settings, item: &str, root: &Path) -> Result<()> {
    let failed = |e| Error::from(agent_runtime::Error::io("private-notice", root, e));
    let file = tempfile::NamedTempFile::new().map_err(failed)?;
    let text = format!("private-set item={item} run=orch-runtime private set --item {item}\n");
    std::fs::write(file.path(), text).map_err(failed)?;
    let mail = crate::mailbox::Mailbox::new(settings.lane_mail_cli.clone());
    mail.notice(item, root, file.path(), None)?;
    Ok(())
}

/// The files of the item's checkout: through the named provider, else here.
struct Files<'a>(Option<&'a str>, &'a str);

impl Files<'_> {
    fn failed(&self, cause: &str, path: &Path, detail: &str) -> Error {
        refuse(self.1, cause, &format!("{}: {detail}", path.display()))
    }

    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        let unread = |cause: String| self.failed("file-unread", path, &cause);
        let Some(host) = self.0 else {
            return match std::fs::read(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                read => read.map(Some).map_err(|e| unread(e.to_string())),
            };
        };
        match hosted::fetch_file(host, self.1, &path.display().to_string()) {
            Answer::Live(bytes) => Ok(Some(bytes)),
            Answer::Gone => Ok(None),
            Answer::Unreadable { cause } => Err(unread(cause)),
        }
    }

    /// The git directory and the common one of the checkout at `root`, `None`
    /// where no checkout stands.
    fn checkout(&self, root: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
        let entry = root.join(".git");
        if self.0.is_none() && entry.try_exists().unwrap_or(true) {
            return marker::checkout(root).map(|found| Some((found.git_dir, found.common)));
        }
        let Some(text) = self.read(&entry)? else {
            return Ok(None);
        };
        let dirs = marker::git_dirs_of(&String::from_utf8_lossy(&text));
        dirs.map(Some)
            .ok_or_else(|| self.failed("file-unread", &entry, "gitdir"))
    }

    /// `None` where the provider gave no answer for the file.
    fn marked(&self, root: &Path) -> Result<Option<bool>> {
        self.read_mark(root, false)
    }

    fn read_mark(&self, root: &Path, strict: bool) -> Result<Option<bool>> {
        let Some((git_dir, _)) = self.checkout(root)? else {
            return Ok(Some(false));
        };
        let path = marker::private_path(&git_dir);
        if self.0.is_none() {
            let clear = marker::read_only_record(&path).ok() == Some(ReadOnlyRecord::Clear);
            return Ok(Some(!clear));
        }
        match self.read(&path) {
            Err(_) if !strict => Ok(None),
            read => read.map(|mark| Some(mark.is_some_and(|mark| !mark.is_empty()))),
        }
    }

    /// Write the mark, or empty it. `false` where no checkout stands. The
    /// checkout pushes with its own `worktree` script and a preservation with
    /// the clone's, so the mark needs both to state the check.
    fn carry(&self, root: &Path, set: bool) -> Result<bool> {
        let Some((git_dir, common)) = self.checkout(root)? else {
            return Ok(false);
        };
        let clone = common.parent().unwrap_or(&common);
        let helps = [root, clone].map(|dir| dir.join(WORKTREE_HELP));
        for help in helps.iter().filter(|_| set) {
            let stated = self.read(help)?.unwrap_or_default();
            if !String::from_utf8_lossy(&stated).contains(CAPABILITY) {
                return Err(self.failed("push-check-missing", help, ""));
            }
        }
        let path = marker::private_path(&git_dir);
        let bytes: &[u8] = if set { b"private\n" } else { b"" };
        let Some(host) = self.0 else {
            return marker::replace(&path, bytes).map(|()| true);
        };
        let remote = path.display().to_string();
        hosted::put(Path::new(""), host, self.1, &remote, bytes)
            .map(|()| true)
            .map_err(|cause| self.failed("file-unwritten", &path, &cause))
    }
}

/// Copy the newest saved file the item's push record names.
fn copy(settings: &Settings, lane: &Lane, files: &Files) -> Result<Value> {
    let item = files.1;
    if let Some(host) = files.0.filter(|host| {
        lane.status == state::LaneStatus::Done
            && hosted::listing(Path::new(""), host)
                .and_then(|rows| hosted::lane_sandbox(&rows, lane))
                .is_ok_and(|sandbox| sandbox.is_none())
    }) {
        let fleet = record::fleet_path(&settings.state_dir);
        let doc = super::loaded(&fleet)?.doc;
        let intents = agent_runtime::journal::intents_matching(&fleet, &doc, |intent| {
            intent.target == item
                && intent.op == EffectOp::CloseResources
                && intent.outcome == agent_runtime::protocol::Outcome::Confirmed
        })?;
        if let Some((_, receipt)) = intents
            .iter()
            .filter_map(|intent| Some((intent, intent.observation.as_ref()?.get("preserve_file")?)))
            .max_by_key(|(intent, _)| (&intent.completed_at, &intent.id))
        {
            return copy_close(settings, host, item, receipt);
        }
    }
    let doc = match files.0 {
        None => super::loaded(&state::item_path(&settings.state_dir, item))?.doc,
        Some(_) => match hosted::item_document(Path::new(""), lane) {
            Answer::Live(doc) => doc,
            Answer::Gone => return Err(refuse(item, "record-unread", "missing")),
            Answer::Unreadable { cause } => return Err(refuse(item, "record-unread", &cause)),
        },
    };
    let attempt = push::newest_filed(&doc).ok_or_else(|| refuse(item, "no-saved-file", ""))?;
    let Some(saved) = SavedFile::of(attempt)? else {
        return Ok(json!({"item": item, "head": attempt["head"], "held": "base"}));
    };
    let copy = keep(settings, files, &saved, None)?;
    Ok(json!({"item": item, "head": saved.head, "sha256": saved.sha256, "copy": copy}))
}

pub(crate) fn copy_close(
    settings: &Settings,
    host: &str,
    item: &str,
    row: &Value,
) -> Result<Value> {
    let hosted::CloseFiles { head, bundles, .. } = serde_json::from_value(row.clone())?;
    if head == "absent" || bundles.is_empty() {
        return Ok(json!({"item": item, "head": head}));
    }
    let files = Files(Some(host), item);
    let reference = format!("refs/heads/{}", item.to_ascii_lowercase());
    let mut failure = refuse(item, "archive-head-unproved", &head);
    for hosted::ArchiveBundle { path, sha256 } in bundles {
        let saved = SavedFile {
            path: path.into(),
            sha256,
            head: head.clone(),
        };
        match keep(settings, &files, &saved, Some(&reference)) {
            Ok(copy) => return Ok(json!({"item": item, "head": head, "copy": copy})),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// Keep the file in the item's state folder under its head's name, which
/// appears only once the hash, the base and the head are checked.
#[allow(clippy::disallowed_methods, reason = "the checked copy's own write")]
fn keep(
    settings: &Settings,
    files: &Files,
    saved: &SavedFile,
    reference: Option<&str>,
) -> Result<PathBuf> {
    let refused = |cause, detail: &str| files.failed(cause, &saved.path, detail);
    let bytes = if let Some(host) = files.0.filter(|_| reference.is_some()) {
        hosted::archive_read(host, &saved.path.to_string_lossy())
            .map_err(|cause| refused("archive-read", &cause))?
    } else {
        files
            .read(&saved.path)?
            .ok_or_else(|| refused("file-missing", ""))?
    };
    if push::sha256(&bytes) != saved.sha256 {
        return Err(refused("hash-mismatch", &saved.sha256));
    }
    let dir = state::item_dir(&settings.state_dir, files.1);
    let failed = |e| Error::from(agent_runtime::Error::io("private-copy", &dir, e));
    std::fs::create_dir_all(&dir).map_err(failed)?;
    let staged = tempfile::NamedTempFile::new_in(&dir).map_err(failed)?;
    std::fs::write(staged.path(), &bytes).map_err(failed)?;
    // The writer verified these bytes, so Git refuses them here only for a
    // base commit this clone lacks.
    let tip = format!("{} {}", saved.head, reference.unwrap_or("HEAD"));
    let holds = push::bundled(&settings.roots.common, staged.path(), &tip);
    if !holds.map_err(|cause| refused("base-missing", &cause))? {
        return Err(refused("head-mismatch", &saved.head));
    }
    let path = dir.join(copy_name(&saved.head));
    staged.persist(&path).map_err(|e| failed(e.error))?;
    Ok(path)
}
