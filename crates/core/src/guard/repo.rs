//! The repository a guard verb is standing in.
//!
//! Small on purpose. kendex arms hooks through the commit-guards package
//! and does not reason about them: it needs to know
//! which repository it is in and where the package's scripts should be run
//! from. Where the hook files sit, and what "armed" means, belong to the
//! package.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};
use crate::process::Hardened;

use super::guard_err;

/// git's own wording for the one failure that means "no repository here".
/// Matched as a phrase rather than by exit status: 128 is git's catch-all,
/// and a dubious-ownership refusal or a broken config carries it too.
///
/// The parenthesis is part of the phrase. git's discovery ends with
/// `not a git repository (or any of the parent directories): .git`, or
/// `(or any parent up to mount point …)`, where it found nothing
/// (setup.c). A `.git` file naming a git directory that is gone, the
/// linked worktree whose main checkout was moved or deleted, ends with
/// `not a git repository: <that directory>` instead, recorded under git
/// 2.43 with `LC_ALL=C`: a repository is there and could not be read.
///
/// Which is why the children below are run under `LC_ALL=C`. git translates
/// its diagnostics, so under another locale these phrases match nothing and
/// every "there is no repository here" becomes "could not tell" — a report
/// nobody can act on, in every scope, for anyone not working in English.
const NOT_A_REPOSITORY: [&str; 2] = ["not a git repository (or any ", "not a working tree"];

/// Whether git's complaint, under [`english`], says there is no repository
/// at the directory it ran in. Anything else it complains of is a check
/// that could not be taken.
pub(crate) fn says_no_repository(complaint: &str) -> bool {
    NOT_A_REPOSITORY
        .iter()
        .any(|phrase| complaint.contains(phrase))
}

/// One repository, resolved: the worktree that invoked us and the common
/// dir every linked worktree shares. Both canonical, because paths are
/// compared as text — one worktree reached through a symlink must never
/// read as two, or as none.
pub struct Repo {
    pub worktree: PathBuf,
    pub common_dir: PathBuf,
    /// This work tree's own git directory, canonical. The common dir for
    /// the main work tree, and `<common>/worktrees/<name>` for a linked
    /// one — so it is what tells one linked work tree from another, where
    /// `common_dir` is what they share.
    pub git_dir: PathBuf,
    /// Where the verb was invoked, canonical. A kendex project can sit
    /// below the git top level, and the package renders under *its* root —
    /// so finding the render means starting where the caller stood, not
    /// where git's repository begins.
    pub started_at: PathBuf,
}

/// A git child whose stderr this module reads as English.
///
/// Only these: the guard verbs relay the package's own words untouched, and
/// a person running them in their own locale should get their own locale
/// back. What must not vary is a phrase kendex itself matches on.
pub(crate) fn english(hardened: Hardened) -> Hardened {
    hardened.env("LC_ALL", "C")
}

/// One path out of git, as the bytes git wrote.
///
/// git terminates the answer with exactly one newline, which is the only
/// byte removed.
fn one_path(dir: &Path, flag: &str) -> Result<Option<PathBuf>> {
    let output = english(Hardened::git(&["rev-parse", flag], Some(dir))).run()?;
    if !output.status.success() {
        return Ok(None);
    }
    let mut bytes = output.stdout;
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    path_from(bytes, flag).map(Some)
}

fn checkout_paths(dir: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let output = english(Hardened::git(
        &[
            "rev-parse",
            "--show-toplevel",
            "--git-common-dir",
            "--absolute-git-dir",
        ],
        Some(dir),
    ))
    .run()
    .ok()?;
    if !output.status.success() || !output.stderr.is_empty() || output.stdout.contains(&0) {
        return None;
    }
    // Git emits these paths in flag order with one LF after each. An LF in
    // any path adds a row, so the individual reads must handle that case.
    let mut paths = output
        .stdout
        .strip_suffix(b"\n")?
        .split(|byte| *byte == b'\n');
    let (Some(worktree), Some(common), Some(git_dir), None) =
        (paths.next(), paths.next(), paths.next(), paths.next())
    else {
        return None;
    };
    if worktree.is_empty() || common.is_empty() || git_dir.is_empty() {
        return None;
    }
    let worktree = path_from(worktree.to_vec(), "--show-toplevel").ok()?;
    let common = path_from(common.to_vec(), "--git-common-dir").ok()?;
    let git_dir = path_from(git_dir.to_vec(), "--absolute-git-dir").ok()?;
    (worktree.is_absolute() && git_dir.is_absolute()).then_some((worktree, common, git_dir))
}

/// The bytes git wrote, as a path.
///
/// On unix a filename is bytes and travels as bytes. Elsewhere it has to be
/// text, and bytes that are not are an error rather than a lossy conversion:
/// `from_utf8_lossy` turns any byte that is not UTF-8 into U+FFFD, which is
/// not a filename, so every verb would then name a path nobody has for a
/// repository that is perfectly fine.
pub(crate) fn path_from(bytes: Vec<u8>, what: &str) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let _ = what;
        Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        let text = String::from_utf8(bytes).map_err(|_| {
            guard_err(
                "hooks",
                format!("git answered {what} with bytes that are not text"),
            )
        })?;
        Ok(PathBuf::from(text))
    }
}

impl Repo {
    /// Settle the checked branch boundary before selecting any executable.
    /// Git's `.git` directory and linked-worktree file both mark the checkout.
    /// Caller-owned discovery ceilings also bound fixture and non-Git roots.
    /// No Git process can run here: its PATH is not trusted yet.
    /// Keep std's canonical spelling for the caller's containment comparisons;
    /// reducing each path separately can give Windows ancestors other prefixes.
    pub(crate) fn execution_boundary(dir: &Path) -> Result<PathBuf> {
        let project = std::fs::canonicalize(dir).map_err(|error| CoreError::io(dir, error))?;
        let ceilings: Vec<_> = std::env::var_os("GIT_CEILING_DIRECTORIES")
            .into_iter()
            .flat_map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
            .filter(|path| path.is_absolute())
            .filter_map(|path| std::fs::canonicalize(&path).ok())
            .collect();
        for ancestor in project.ancestors() {
            if ancestor != project && ceilings.iter().any(|ceiling| ceiling == ancestor) {
                break;
            }
            let marker = ancestor.join(".git");
            match std::fs::symlink_metadata(&marker) {
                Ok(metadata) if metadata.is_dir() || metadata.is_file() => {
                    return Ok(ancestor.to_owned());
                }
                Ok(_) => {
                    return Err(CoreError::io(
                        &marker,
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "Git worktree marker is not a regular file or directory",
                        ),
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(CoreError::io(&marker, error)),
            }
        }
        Ok(project)
    }

    pub fn at(dir: &Path) -> Result<Repo> {
        let no_work_tree = || {
            guard_err(
                "hooks",
                format!(
                    "git named no working tree for {} — commit hooks live in a checkout, not a bare repository",
                    dir.display()
                ),
            )
        };
        let (worktree, common, git_dir) = match checkout_paths(dir) {
            Some((worktree, common, git_dir)) => (worktree, common, Some(git_dir)),
            None => {
                let worktree = one_path(dir, "--show-toplevel")?
                    .ok_or_else(|| guard_err("hooks", "not inside a git repository"))?;
                let common = one_path(dir, "--git-common-dir")?.ok_or_else(no_work_tree)?;
                (worktree, common, None)
            }
        };
        let worktree = worktree
            .canonicalize()
            .map_err(|e| CoreError::io(&worktree, e))?;
        // A relative common dir is relative to where git was asked — `dir` —
        // not to the top level: from a subdirectory git says `../.git`, and
        // joining that onto the top level names the wrong repository.
        let common_dir = match common.is_absolute() {
            true => common,
            false => dir
                .canonicalize()
                .map_err(|e| CoreError::io(dir, e))?
                .join(common),
        };
        let common_dir = common_dir
            .canonicalize()
            .map_err(|e| CoreError::io(&common_dir, e))?;
        // Absolute from git, so there is no second reading of what a
        // relative answer is relative to: `--git-common-dir` above already
        // needs that rule, and one of them is enough.
        let git_dir = match git_dir {
            Some(git_dir) => git_dir,
            None => one_path(dir, "--absolute-git-dir")?.ok_or_else(no_work_tree)?,
        };
        let git_dir = git_dir
            .canonicalize()
            .map_err(|e| CoreError::io(&git_dir, e))?;
        let started_at = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        Ok(Repo {
            worktree,
            common_dir,
            git_dir,
            started_at,
        })
    }

    /// Whether this is a linked work tree rather than the main one.
    ///
    /// Every work tree of a repository shares `common_dir`; only a linked
    /// one keeps a `git_dir` of its own beneath it. That difference is the
    /// whole definition, and it is asked here so no caller spells it out a
    /// second time.
    pub fn is_linked(&self) -> bool {
        self.git_dir != self.common_dir
    }

    /// Whether `dir` lies inside a linked work tree: its own repository's,
    /// or one enclosing it. A submodule or a clone nested in a linked work
    /// tree probes as the main checkout of its own repository, and it goes
    /// when the enclosing work tree is removed all the same.
    ///
    /// Physical ancestors are checked even when an inner bare repository or
    /// Git administration directory has no working tree. A git that cannot
    /// answer at any level is the error [`Repo::probe`] returns, never a `false`.
    pub fn enclosed_by_linked(dir: &Path) -> Result<bool> {
        Ok(Self::enclosing_linked(dir)?.is_some())
    }

    /// The nearest linked checkout containing `dir`, including one enclosing
    /// a nested clone, bare repository or Git administration directory.
    /// Repository probing and failures follow
    /// the same traversal as [`Self::enclosed_by_linked`].
    pub fn enclosing_linked(dir: &Path) -> Result<Option<Repo>> {
        let physical = dir
            .canonicalize()
            .map_err(|error| CoreError::io(dir, error))?;
        for at in physical.ancestors() {
            if let Some(repo) = Repo::probe(at)?
                && repo.is_linked()
            {
                return Ok(Some(repo));
            }
        }
        Ok(None)
    }

    /// The main work tree of this repository.
    ///
    /// `git worktree list` names it first, and that is why it is asked for
    /// rather than derived: a repository made with `--separate-git-dir`
    /// keeps `common_dir` outside every checkout, so the directory above it
    /// is not the main work tree at all.
    ///
    /// A first record git did not write, a bare repository, which has no
    /// main work tree, or a path that will not resolve, is an error — a
    /// caller telling somebody where to point a command must not name a
    /// directory nobody has, nor one that is not a checkout.
    pub fn main_checkout(&self) -> Result<PathBuf> {
        let output = english(Hardened::git(
            &["worktree", "list", "--porcelain", "-z"],
            Some(&self.worktree),
        ))
        .run()?;
        if !output.status.success() {
            return Err(guard_err(
                "hooks",
                format!(
                    "git would not list the work trees of {}: {}",
                    self.worktree.display(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        // The first record, read whole. git-worktree(1) § Porcelain Format:
        // a record is one attribute per field, its first always `worktree
        // <path>`, a boolean such as `bare` a label alone present only when
        // true, and an empty field ends it. `-z` (git 2.36) ends each field
        // with NUL; without it git writes a path holding a newline
        // unquoted, so `<dir>/app\nsuffix` would read as `<dir>/app`,
        // recorded under git 2.43 with `LC_ALL=C`. A bare repository's
        // record names the repository itself and carries `bare`, also
        // recorded under git 2.43: that is a git directory, not a checkout.
        let mut record = output
            .stdout
            .split(|byte| *byte == 0)
            .take_while(|field| !field.is_empty());
        let first = record
            .next()
            .and_then(|field| field.strip_prefix(b"worktree "))
            .ok_or_else(|| {
                guard_err(
                    "hooks",
                    format!("git listed no work tree for {}", self.worktree.display()),
                )
            })?;
        if record.any(|field| field == b"bare") {
            return Err(guard_err(
                "hooks",
                format!(
                    "{} has no main checkout: its repository is the bare repository {}",
                    self.worktree.display(),
                    path_from(first.to_vec(), "worktree list")?.display()
                ),
            ));
        }
        let main = path_from(first.to_vec(), "worktree list")?;
        main.canonicalize().map_err(|e| CoreError::io(&main, e))
    }

    /// The repository at `dir`, or `None` where there is none.
    ///
    /// [`Repo::at`] answers one question with two meanings: a directory
    /// outside any repository and a git that could not run both arrive as
    /// the same error. A caller deciding whether a verdict is *owed* needs
    /// them apart — "no repository here, so no gate is expected" is a clean
    /// answer, while "git would not run" is a check that could not be
    /// taken. Only the first is `Ok(None)`.
    pub fn probe(dir: &Path) -> Result<Option<Repo>> {
        let output = english(Hardened::git(
            &["rev-parse", "--is-inside-work-tree"],
            Some(dir),
        ))
        .run()?;
        let answer = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            return match answer.trim() {
                "true" => Repo::at(dir).map(Some),
                // This probe names working trees only. enclosing_linked owns
                // physical containment through bare and administration directories.
                "false" => Ok(None),
                other => Err(guard_err(
                    "hooks",
                    format!(
                        "git answered '{other}' when asked whether {} is a work tree",
                        dir.display()
                    ),
                )),
            };
        }
        // A failure is only "no repository" when git says so in as many
        // words. Exit 128 covers far more — a malformed config, a
        // repository whose ownership git refuses, an unreadable object
        // store — and every one of those is a check that could not be
        // taken. Calling them "nothing here" would read as a pass.
        let complaint = String::from_utf8_lossy(&output.stderr);
        match says_no_repository(&complaint) {
            true => Ok(None),
            false => Err(guard_err(
                "hooks",
                format!(
                    "could not tell whether {} is a work tree (git exited {:?}): {}",
                    dir.display(),
                    output.status.code(),
                    complaint.trim()
                ),
            )),
        }
    }
}
