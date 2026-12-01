//! The one sealed API for reading catalog content. Foreign catalogs are
//! adversarial input: every read resolves against the canonical source
//! root, refuses to look through symlinks (a hostile catalog must not pull
//! host files into rendered artifacts or recurse forever), and carries
//! depth, count, and byte budgets. This is the door for a catalog's bytes,
//! and the guard bans raw `fs` reads over catalog paths to keep it so.
//!
//! One probe is asked outside it: `source::slot_free` reads a local-source
//! path through `fs::entry`, which is the raw half, because a write-guard
//! has to see a dangling link as an occupant where the containment check
//! here refuses outright. That is a path no source contains yet, not a
//! catalog's content.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, Result};
use crate::model::ItemKind;

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TREE_DEPTH: usize = 16;
const MAX_DIR_ENTRIES: usize = 4096;

/// Installed input that a trusted checker reads while judging a checkout.
/// Each component is opened from its parent's handle, so replacing a path
/// after it was opened cannot redirect the next read.
#[derive(Debug)]
pub(crate) struct HeldDirectory {
    file: fs::File,
    path: PathBuf,
}

impl HeldDirectory {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        // The caller has settled the project root. Resolving the path to it
        // only requires search access on the ancestors above the boundary.
        let file = open_directory(None, path).map_err(|error| CoreError::io(path, error))?;
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    pub(crate) fn directory(&self, path: &Path) -> Result<Option<Self>> {
        let mut parent = None::<Self>;
        for component in path.components() {
            let current = parent.as_ref().unwrap_or(self);
            let Component::Normal(name) = component else {
                return Err(self.escape(path, "expected a relative installation path"));
            };
            let next = current.path.join(name);
            let file = match open_directory(Some(&current.file), Path::new(name)) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(CoreError::io(next, error)),
            };
            parent = Some(Self { file, path: next });
        }
        Ok(parent)
    }

    /// Inspect a recorded delivery link without opening its target.
    pub(crate) fn link(&self, path: &Path) -> Result<Option<PathBuf>> {
        let (parent, name) = self.parent_and_name(path)?;
        let directory = if parent.as_os_str().is_empty() {
            None
        } else {
            let Some(parent) = self.directory(parent)? else {
                return Ok(None);
            };
            Some(parent)
        };
        let containing = directory.as_ref().unwrap_or(self);
        match link_at(&containing.file, name) {
            Ok(target) => Ok(Some(target)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(CoreError::io(self.path.join(path), error)),
        }
    }

    pub(crate) fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        let Some((file, length)) = self.regular_file(path)? else {
            return Ok(None);
        };
        if length > MAX_FILE_BYTES {
            return Err(self.escape(path, "installed file exceeds the catalog byte limit"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| CoreError::io(self.path.join(path), error))?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(self.escape(path, "installed file exceeds the catalog byte limit"));
        }
        Ok(Some(bytes))
    }

    pub(crate) fn has_file(&self, path: &Path) -> Result<bool> {
        Ok(self.regular_file(path)?.is_some())
    }

    fn regular_file(&self, path: &Path) -> Result<Option<(fs::File, u64)>> {
        let (parent, name) = self.parent_and_name(path)?;
        let directory = if parent.as_os_str().is_empty() {
            None
        } else {
            let Some(parent) = self.directory(parent)? else {
                return Ok(None);
            };
            Some(parent)
        };
        let containing = directory.as_ref().unwrap_or(self);
        let at = self.path.join(path);
        let file = match open_file_at(&containing.file, name) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CoreError::io(&at, error)),
        };
        let metadata = file.metadata().map_err(|error| CoreError::io(&at, error))?;
        if !metadata.is_file() || is_link(&metadata) {
            return Err(self.escape(path, "expected a regular file without a link"));
        }
        Ok(Some((file, metadata.len())))
    }

    fn parent_and_name<'a>(&self, path: &'a Path) -> Result<(&'a Path, &'a Path)> {
        match (
            path.parent(),
            path.file_name(),
            path.components().next_back(),
        ) {
            (Some(parent), Some(name), Some(Component::Normal(_))) => Ok((parent, Path::new(name))),
            _ => Err(self.escape(path, "expected a relative installation path")),
        }
    }

    fn escape(&self, path: &Path, reason: &str) -> CoreError {
        CoreError::SourceEscape {
            path: self.path.join(path),
            reason: reason.to_owned(),
        }
    }
}

#[cfg(unix)]
fn open_directory(parent: Option<&fs::File>, path: &Path) -> io::Result<fs::File> {
    use rustix::fs::{self, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match parent {
        Some(parent) => fs::openat(parent, path, flags, Mode::empty()),
        None => fs::open(path, flags, Mode::empty()),
    }
    .map(std::fs::File::from)
    .map_err(Into::into)
}

#[cfg(unix)]
fn open_file_at(parent: &fs::File, name: &Path) -> io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, openat};
    // NONBLOCK lets the opened-handle type check refuse a FIFO without waiting for a writer.
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(fs::File::from)
    .map_err(Into::into)
}

#[cfg(unix)]
fn link_at(parent: &fs::File, name: &Path) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    rustix::fs::readlinkat(parent, name, Vec::new())
        .map(|target| std::ffi::OsString::from_vec(target.into_bytes()).into())
        .map_err(Into::into)
}

#[cfg(unix)]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn open_directory(parent: Option<&fs::File>, path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let file = match parent {
        Some(parent) => open_file_at(parent, path),
        None => fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path),
    }?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected an unlinked directory",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn open_file_at(parent: &fs::File, name: &Path) -> io::Result<fs::File> {
    use cap_primitives::fs::{OpenOptions, OpenOptionsExt, open};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    // Cap-primitives opens this single name through NtCreateFile with parent as
    // RootDirectory. Ask for the reparse object itself and reject its handle.
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    open(parent, name, &options)
}

#[cfg(windows)]
fn link_at(parent: &fs::File, name: &Path) -> io::Result<PathBuf> {
    use windows_sys::Win32::Foundation::ERROR_NOT_A_REPARSE_POINT;
    cap_primitives::fs::read_link_contents(parent, name).map_err(|error| {
        if error.raw_os_error() == Some(ERROR_NOT_A_REPARSE_POINT as i32) {
            return io::Error::from(io::ErrorKind::InvalidInput);
        }
        error
    })
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// How large a tree kendex will hold in memory at once.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TreeBound {
    pub(crate) files: usize,
    pub(crate) bytes: u64,
}

/// The one bound every reader of a skill's bytes stops at — the sealed
/// catalog walk below, the audit's walk over installed content, and the
/// rendered tree the plan and the browse preview score. Rendering
/// can make a tree larger than the catalog's own copy, so the bound is
/// asked of what a surface is about to read rather than only of the source.
pub(crate) const TREE_BOUND: TreeBound = TreeBound {
    files: 2048,
    bytes: 64 * 1024 * 1024,
};

impl TreeBound {
    /// Whether a tree of this many files and bytes is past it. Asked with
    /// the totals a tree *would* have once one more file is in it, so a
    /// walk refuses the file that crosses the bound rather than the one
    /// after it.
    pub(crate) fn past(self, files: usize, bytes: u64) -> bool {
        files > self.files || bytes > self.bytes
    }
}

/// A canonical catalog root and the only reader over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedSource {
    root: PathBuf,
    /// The spelling the caller opened the root under, kept beside the
    /// canonical one: on macOS the standard temp locations reach their
    /// directories through a `/var` → `/private/var` symlink, so paths a
    /// caller builds from its own spelling would otherwise read as outside
    /// the canonicalized root. Only the ROOT may differ this way — every
    /// component below it still walks the symlink refusal.
    given: PathBuf,
}

/// Directory names that are never catalog content, wherever the question
/// comes up: the tree a repo-root skill publishes, the walk that discovers
/// skills, the history query that dates a root item. One list, because
/// three answers to "what is not content" that drift are three different
/// ideas of what a package contains.
pub const NOT_CONTENT: [&str; 6] = [".git", "node_modules", "target", "dist", "build", ".venv"];
/// Caches a tool regenerates wherever in a tree it runs, such as the
/// `__pycache__` a skill's own Python script writes beside the module it
/// imports. Never part of a skill's source, and never part of an installed
/// render's identity (`hash::RenderedIdentity::from_path`), so a cache in
/// a render reads as neither content nor an edit.
pub(crate) const TOOL_CACHES: [&str; 2] = ["__pycache__", ".pytest_cache"];

/// What a skill's source leaves out at every depth: the caches, and the
/// repository, dependency and environment trees a tool keeps there. Only
/// the caches leave a render's identity: a `.git`, `node_modules` or
/// `.venv` inside a render is a person's, and keeps the edit hold.
const TOOL_STATE: [&str; 5] = {
    let [pycache, pytest] = TOOL_CACHES;
    [".git", "node_modules", ".venv", pycache, pytest]
};

/// The file a build tool leaves at the top of the directory it builds
/// into, under the Cache Directory Tagging Specification
/// (<https://bford.info/cachedir/>): Cargo writes one into every target
/// directory the moment it creates it, before any artifact. A directory
/// holding one is build output wherever it sits in a skill, so a skill
/// that ships a crate built in place is read without its `target/` and no
/// `build/` or `target/` an author wrote by hand is dropped on its name.
/// Only a tag carrying the specification's signature counts: a file that
/// merely bears the name is content, like everything beside it.
const CACHE_TAG: &str = "CACHEDIR.TAG";
const CACHE_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// The entries at a skill's own top level that a render leaves out: the
/// package's test suites, its evaluation sets and its maintainer notes. An
/// agent never reads them at run time, and a consumer never runs a
/// package's tests. Only the top level: a template or an example deeper in
/// the tree that carries one of these names is content. `tools/guard`'s
/// render rule owes no render for the same names, and
/// `guard_not_rendered_is_the_render_list` holds its copy to this one.
pub const NOT_RENDERED: [&str; 3] = ["tests", "evals", "DEVELOPMENT.md"];

/// One catalog item's bytes: a directory's files by relative path, or one
/// file's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemBytes {
    File(Vec<u8>),
    Tree(Vec<(PathBuf, Vec<u8>)>),
}

impl ItemBytes {
    /// The content hash a lock records for these bytes.
    pub fn hash(&self) -> String {
        match self {
            ItemBytes::File(bytes) => crate::hash::hash_bytes(bytes),
            ItemBytes::Tree(files) => crate::hash::hash_files(files),
        }
    }

    /// The bytes as (relative path, bytes) rows, a file as one row under
    /// the empty path, which hashes as the file's own bytes do.
    pub fn into_files(self) -> Vec<(PathBuf, Vec<u8>)> {
        match self {
            ItemBytes::File(bytes) => vec![(PathBuf::new(), bytes)],
            ItemBytes::Tree(files) => files,
        }
    }
}

/// What a tree walk leaves out: `skip` names at every depth, `top` names
/// only among the walked directory's own entries, and, where
/// `build_output` is set, every directory a build tool tagged as its own
/// ([`CACHE_TAG`]) at every depth.
#[derive(Clone, Copy)]
struct Prune<'a> {
    skip: &'a [&'a str],
    top: &'a [&'a str],
    build_output: bool,
}

impl Prune<'_> {
    fn drops(&self, name: &str, depth: usize) -> bool {
        self.skip.contains(&name) || (depth == 0 && self.top.contains(&name))
    }
}

impl SealedSource {
    pub fn open(root: &Path) -> Result<SealedSource> {
        let given = root.to_path_buf();
        let root = crate::paths::canonical(root).map_err(|e| CoreError::io(root, e))?;
        if !root.is_dir() {
            return Err(CoreError::SourceEscape {
                path: root,
                reason: "the source root is not a directory".to_owned(),
            });
        }
        Ok(SealedSource { root, given })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Imported modules may be found anywhere below the renderer's script
    /// directory. Check their types without opening their contents.
    pub(crate) fn require_unlinked_tree(&self) -> Result<()> {
        let mut pending = vec![(self.root.clone(), 0)];
        let mut count = 0;
        while let Some((path, depth)) = pending.pop() {
            count += 1;
            let metadata =
                fs::symlink_metadata(&path).map_err(|error| CoreError::io(&path, error))?;
            let reason = if is_link(&metadata) {
                "trusted renderer inputs may not be links"
            } else if depth > MAX_TREE_DEPTH || count > TREE_BOUND.files {
                "trusted renderer tree exceeds the catalog bounds"
            } else if metadata.is_dir() {
                let entries = self.entries(&path)?;
                pending.extend(entries.into_iter().map(|entry| (entry, depth + 1)));
                continue;
            } else if metadata.is_file() {
                continue;
            } else {
                "trusted renderer inputs must be regular files or directories"
            };
            return Err(CoreError::SourceEscape {
                path,
                reason: reason.to_owned(),
            });
        }
        Ok(())
    }

    /// `path` as it sits under the root, whichever spelling of the root
    /// it was built from. The one place the two meet: `open` canonicalized
    /// the root, and a caller's path carries whatever spelling it was
    /// handed, so a comparison between them is a comparison of two names
    /// for one file — always unequal wherever an ancestor is a symlink,
    /// which is macOS by default. Everything that compares paths under a
    /// source compares what this returns (invariant 17).
    pub(crate) fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        path.strip_prefix(&self.root)
            .or_else(|_| path.strip_prefix(&self.given))
            .ok()
    }

    /// `path` as the catalog names it: `/`-spelled and relative to the
    /// catalog root. Every surface that cites where a rule read something
    /// prints this — the authoring check, the marketplace preview, and a
    /// plan's advisory rows — so one catalog file is one string wherever
    /// it is named. A path outside the root keeps its own spelling; a
    /// caller holding one has not read it through this source.
    pub fn catalog_path(&self, path: &Path) -> String {
        crate::paths::slashed(self.relative(path).unwrap_or(path))
    }

    /// The containment check every read goes through: the path must sit
    /// beneath the root — under either spelling of it — and no component
    /// below the root may be a symlink. Also asked of a path about to be
    /// written into a source, since bytes placed past a link are bytes no
    /// later read of this source can reach.
    pub(crate) fn contained(&self, path: &Path) -> Result<()> {
        let rel = self.relative(path).ok_or_else(|| CoreError::SourceEscape {
            path: path.to_path_buf(),
            reason: "outside the source root".to_owned(),
        })?;
        let mut probe = self.root.clone();
        for component in rel.components() {
            match component {
                std::path::Component::Normal(name) => probe.push(name),
                _ => {
                    return Err(CoreError::SourceEscape {
                        path: path.to_path_buf(),
                        reason: "path traversal in a catalog path".to_owned(),
                    });
                }
            }
            let meta = match fs::symlink_metadata(&probe) {
                Ok(meta) => meta,
                // Absent is fine — existence checks answer false later.
                Err(_) => return Ok(()),
            };
            if meta.file_type().is_symlink() {
                return Err(CoreError::SourceEscape {
                    path: probe,
                    reason: "symlink in a catalog — refusing to read through it".to_owned(),
                });
            }
        }
        Ok(())
    }

    /// What is under this source at `path`, with the filesystem's refusal
    /// to say kept apart from its saying nothing is there. Containment
    /// first, so a read inside a source is a sealed read whether or not
    /// its caller remembered to ask: [`crate::fs::entry`] answers about a
    /// link itself, and this is where the reader refuses to look through
    /// one. The raw probe stays for a caller outside any source.
    pub(crate) fn entry(&self, path: &Path) -> Result<Option<fs::Metadata>> {
        self.contained(path)?;
        crate::fs::entry(path)
    }

    /// Whether a file is at `path`, reading a question the filesystem will
    /// not answer as a no. The reading for a caller drawing rows, which
    /// cannot draw what it cannot read either way. Anything deciding what a
    /// write would land on asks [`SealedSource::entry`] instead, where the
    /// third answer survives.
    pub fn is_file(&self, path: &Path) -> bool {
        self.entry(path).ok().flatten().is_some_and(|m| m.is_file())
    }

    /// Whether a directory is at `path`, reading a question the filesystem
    /// will not answer as a no. See [`SealedSource::is_file`].
    pub fn is_dir(&self, path: &Path) -> bool {
        self.entry(path).ok().flatten().is_some_and(|m| m.is_dir())
    }

    /// Existing physical directory identity without hiding a refused symlink.
    pub(crate) fn directory_identity(&self, path: &Path) -> Result<PathBuf> {
        self.contained(path)?;
        let directory = crate::paths::canonical(path).map_err(|e| CoreError::io(path, e))?;
        if !directory.starts_with(&self.root) {
            return Err(CoreError::SourceEscape {
                path: directory,
                reason: "outside the source root".to_owned(),
            });
        }
        if !self.is_dir(&directory) {
            return Err(CoreError::SourceEscape {
                path: directory,
                reason: "the source path is not a directory".to_owned(),
            });
        }
        Ok(directory)
    }

    pub fn read(&self, path: &Path) -> Result<Vec<u8>> {
        self.contained(path)?;
        let meta = fs::symlink_metadata(path).map_err(|e| CoreError::io(path, e))?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(CoreError::SourceEscape {
                path: path.to_path_buf(),
                reason: format!(
                    "file is {} bytes — the catalog limit is {MAX_FILE_BYTES}",
                    meta.len()
                ),
            });
        }
        fs::read(path).map_err(|e| CoreError::io(path, e))
    }

    pub fn read_to_string(&self, path: &Path) -> Result<String> {
        let bytes = self.read(path)?;
        String::from_utf8(bytes).map_err(|_| CoreError::SourceEscape {
            path: path.to_path_buf(),
            reason: "not valid UTF-8".to_owned(),
        })
    }

    /// `None` means genuinely absent. A path that exists but fails
    /// containment (a symlinked config, say) errors loudly — treating it
    /// as absent would silently drop a catalog's layout tables.
    pub fn read_if_exists(&self, path: &Path) -> Result<Option<String>> {
        self.contained(path)?;
        if !path.is_file() {
            return Ok(None);
        }
        self.read_to_string(path).map(Some)
    }

    /// Every entry of a directory, bounded and sorted, or an error.
    /// Symlinked entries are listed too — reading through one is what
    /// fails, loudly.
    ///
    /// A name the directory will not hand over is an error, never a
    /// shorter listing: a caller about to decide what a write would land
    /// on top of must not read an unknown answer as an empty directory.
    /// Every caller takes that same answer and does one of three things
    /// with it. A listing drops the rows of that directory and draws the
    /// rest, which is what it already does when the directory itself
    /// cannot be opened. A walk carries the refusal up, so one unhandable
    /// name costs the discovery pass or the README lookup whole. And a
    /// lookup for one name — `find_item`, the extension search over a
    /// scoped directory — answers not-found, because it is asking whether
    /// a name is there and a directory it cannot read is not offering it.
    pub fn entries(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        self.contained(dir)?;
        let mut entries: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(dir).map_err(|e| CoreError::io(dir, e))? {
            entries.push(entry.map_err(|e| CoreError::io(dir, e))?.path());
            // The bound holds while collecting — a million-entry directory
            // must not get a million-entry allocation first. A directory of
            // exactly the limit is within it; the entry after that is not.
            if entries.len() > MAX_DIR_ENTRIES {
                return Err(CoreError::SourceEscape {
                    path: dir.to_path_buf(),
                    reason: format!("more than {MAX_DIR_ENTRIES} entries in one catalog directory"),
                });
            }
        }
        entries.sort();
        Ok(entries)
    }

    /// Every file under `dir` as (relative path, bytes), the bounded walk
    /// behind skill trees and package copies. `skip` prunes directory names
    /// that are never content (dependency trees, VCS internals).
    pub fn collect_tree(&self, dir: &Path, skip: &[&str]) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        self.walk(
            dir,
            Prune {
                skip,
                top: &[],
                build_output: false,
            },
        )
    }

    /// A skill's whole authored tree, what a copy of the package keeps. All
    /// skill trees exclude `TOOL_STATE` and tagged build output
    /// ([`CACHE_TAG`]). Only repository-root skills also exclude
    /// `NOT_CONTENT`.
    pub fn collect_skill_tree(&self, dir: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        self.skill_tree(dir, &[])
    }

    /// The catalog item at `path` as an install holds it: a skill
    /// directory as its render carries it, [`Self::collect_skill_tree`]
    /// without the top-level [`NOT_RENDERED`] entries, which the walk never
    /// reads; any other directory whole; a file as its own bytes. The one
    /// answer to which files make up an item a consumer holds: the render,
    /// the installation and catalog hashes, the catalog check, the browse
    /// preview, the package page, the package diff and the import wizard's
    /// edited-copy test all read it, so none of them picks a walk of its
    /// own. A copy of the package (detach, templates, the bytes an import
    /// writes) reads the whole tree instead.
    pub fn rendered_item(&self, kind: ItemKind, path: &Path) -> Result<ItemBytes> {
        if !self.is_dir(path) {
            return Ok(ItemBytes::File(self.read(path)?));
        }
        let files = match kind {
            ItemKind::Skill => self.skill_tree(path, &NOT_RENDERED)?,
            ItemKind::Agent
            | ItemKind::Hook
            | ItemKind::Command
            | ItemKind::McpServer
            | ItemKind::Plugin
            | ItemKind::PiExtension
            | ItemKind::OutputStyle => self.collect_tree(path, &[])?,
        };
        Ok(ItemBytes::Tree(files))
    }

    fn skill_tree(&self, dir: &Path, top: &[&str]) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        // Either spelling of the root is the root: the repo-root exclusions
        // must hold however the caller reached it.
        let skip: &[&str] = match dir == self.root || dir == self.given {
            true => &NOT_CONTENT,
            false => &[],
        };
        let skip: Vec<_> = skip.iter().chain(&TOOL_STATE).copied().collect();
        self.walk(
            dir,
            Prune {
                skip: &skip,
                top,
                build_output: true,
            },
        )
    }

    /// Whether `dir` is a build tool's own output, by the tag the tool
    /// left there ([`CACHE_TAG`]). A tag the source will not hand over is
    /// the walk's refusal, as any other file of the tree would be.
    fn is_build_output(&self, dir: &Path) -> Result<bool> {
        let tag = dir.join(CACHE_TAG);
        if !self.entry(&tag)?.is_some_and(|meta| meta.is_file()) {
            return Ok(false);
        }
        Ok(self.read(&tag)?.starts_with(CACHE_TAG_SIGNATURE))
    }

    fn walk(&self, dir: &Path, prune: Prune<'_>) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        let mut files = Vec::new();
        let mut total: u64 = 0;
        self.collect_into(dir, Path::new(""), prune, 0, &mut total, &mut files)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    fn collect_into(
        &self,
        dir: &Path,
        rel: &Path,
        prune: Prune<'_>,
        depth: usize,
        total: &mut u64,
        files: &mut Vec<(PathBuf, Vec<u8>)>,
    ) -> Result<()> {
        if depth > MAX_TREE_DEPTH {
            return Err(CoreError::SourceEscape {
                path: dir.to_path_buf(),
                reason: format!("catalog tree nests deeper than {MAX_TREE_DEPTH} levels"),
            });
        }
        for path in self.entries(dir)? {
            let Some(name) = path.file_name() else {
                continue;
            };
            if prune.drops(&name.to_string_lossy(), depth) {
                continue;
            }
            let rel = rel.join(name);
            // Containment (symlink refusal) runs inside read/list_dir.
            let meta = fs::symlink_metadata(&path).map_err(|e| CoreError::io(&path, e))?;
            if meta.file_type().is_symlink() {
                return Err(CoreError::SourceEscape {
                    path,
                    reason: "symlink in a catalog — refusing to read through it".to_owned(),
                });
            }
            if meta.is_dir() {
                if prune.build_output && self.is_build_output(&path)? {
                    continue;
                }
                self.collect_into(&path, &rel, prune, depth + 1, total, files)?;
            } else {
                let bytes = self.read(&path)?;
                *total += bytes.len() as u64;
                if TREE_BOUND.past(files.len() + 1, *total) {
                    return Err(CoreError::SourceEscape {
                        path,
                        reason: format!(
                            "catalog tree exceeds the {}-file / {}-byte budget",
                            TREE_BOUND.files, TREE_BOUND.bytes
                        ),
                    });
                }
                files.push((rel, bytes));
            }
        }
        Ok(())
    }

    /// The hash a catalog item is recorded by: the hash of
    /// [`Self::rendered_item`]. What a rendering is compared against to say
    /// whether it is the catalog's bytes unchanged.
    pub fn catalog_hash(&self, kind: ItemKind, path: &Path) -> Result<String> {
        Ok(self.rendered_item(kind, path)?.hash())
    }

    /// Content hash of a catalog file or tree, matching `hash::hash_tree`'s
    /// construction — but through the sealed walk, so a symlinked catalog
    /// cannot feed host bytes into an installation hash.
    pub fn hash_tree(&self, path: &Path) -> Result<String> {
        if self.is_dir(path) {
            return Ok(crate::hash::hash_files(&self.collect_tree(path, &[])?));
        }
        Ok(crate::hash::hash_bytes(&self.read(path)?))
    }
}

#[cfg(test)]
mod tests;
