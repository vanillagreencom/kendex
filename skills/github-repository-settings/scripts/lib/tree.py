"""The tree a verb judges: the working tree, or the index.

`check` reads the working tree by default. Under `--staged` it reads the index
— and the index for **every render input**, not only the outputs. Outputs-only
would be wrong in both directions in the pre-commit lane this mode exists for:
a commit staging a TOML change with its re-rendered outputs would red, because
the outputs came from the index while the render was built from a worktree
TOML that may have moved on; and an unstaged doctrine edit would silently
decide what the staged outputs were compared against.

A file absent from the index is that absence, not its worktree copy.
"""

import os
import stat
import subprocess
from dataclasses import dataclass

from . import fsutil
from .errors import ManifestError, SourceUnavailable


@dataclass(frozen=True)
class OutputEntry:
    mode: int
    raw: bytes | None

    @property
    def regular(self):
        return stat.S_ISREG(self.mode)


class Worktree:
    def __init__(self, root):
        self.root = root
        self._paths = None

    def read(self, rel):
        return fsutil.read_text(self.root, rel)

    def read_output(self, rel):
        path = os.path.join(self.root, rel)
        try:
            mode = os.lstat(path).st_mode
            if not stat.S_ISREG(mode):
                return OutputEntry(mode, None)
            # Whole-file ownership covers the final entry itself. Installed
            # doctrine and inputs use read(), whose link support is separate.
            flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
            with os.fdopen(os.open(path, flags), "rb") as fh:
                mode = os.fstat(fh.fileno()).st_mode
                return OutputEntry(mode, fh.read() if stat.S_ISREG(mode) else None)
        except (FileNotFoundError, NotADirectoryError):
            return None
        except OSError as exc:
            raise SourceUnavailable(f"read output {rel}", f"cannot read ({exc.strerror})") from exc

    def walk(self, prefix):
        return fsutil.walk(self.root, prefix)

    def subdirs(self, rel):
        return _subdirs(self.tracked(), rel)

    def tracked(self):
        # Memoised: `manifest.derive` asks per harness row and runs twice per
        # check, so an uncached read spawns git once per row per pass.
        if self._paths is None:
            self._paths = _git(self.root, ["ls-files", "-z"])
        return self._paths


class Index:
    """The staged state, read as blobs."""

    def __init__(self, root):
        self.root = root
        self._paths = None
        self._repo_ok = False

    def _ensure_repo(self):
        """One check that git can answer about this tree at all.

        `git cat-file blob :path` exits 128 both for a path absent from the
        index and for a directory that is not a repository, and the two are
        told apart only by stderr text. Confirming the repository once turns
        every later 128 into the absence it is, without matching on prose git
        is free to reword.
        """
        if self._repo_ok:
            return
        _run(self.root, ["rev-parse", "--git-dir"])
        self._repo_ok = True

    def read(self, rel):
        self._ensure_repo()
        done = subprocess.run(
            ["git", "-C", self.root, "cat-file", "blob", f":./{rel}"],
            capture_output=True, check=False,
        )
        if done.returncode != 0:
            # The repository answered a moment ago, so this is the blob being
            # absent from the index — the state `--staged` exists to judge.
            return None
        return fsutil.decode_text(done.stdout, rel)

    def read_output(self, rel):
        self._ensure_repo()
        entries = _git(self.root, ["ls-files", "--stage", "-z", "--", rel])
        matching = [entry.split("\t", 1)[0].split()
                    for entry in entries if entry.split("\t", 1)[1] == rel]
        if not matching:
            return None
        if len(matching) != 1 or matching[0][2] != "0":
            raise SourceUnavailable(f"read output {rel}", "the index entry is unresolved")
        mode, oid, _stage = matching[0]
        mode = int(mode, 8)
        raw = _run(self.root, ["cat-file", "blob", oid]).stdout if stat.S_ISREG(mode) else None
        return OutputEntry(mode, raw)

    def walk(self, prefix):
        return [p for p in self.tracked() if p.startswith(prefix + "/")]

    def subdirs(self, rel):
        return _subdirs(self.tracked(), rel)

    def tracked(self):
        if self._paths is None:
            self._paths = _git(self.root, ["ls-files", "-z"])
        return self._paths


class Revision:
    """Committed blobs at the project prefix, for prior render evidence."""

    def __init__(self, root, commit):
        self.root = root
        self.commit = commit
        self.paths = set(_git(root, ["ls-tree", "-rz", "--name-only", commit]))

    def read(self, rel):
        if rel not in self.paths:
            return None
        contents = _run(self.root, ["cat-file", "blob", f"{self.commit}:./{rel}"]).stdout
        return fsutil.decode_text(contents, rel)

    def walk(self, prefix):
        return [p for p in self.paths if p.startswith(prefix + "/")]


def recent_revisions(root):
    # HEAD is the baseline for a staged or uncommitted change. Its parent
    # covers a verifier's detached checkout where the candidate is HEAD.
    for ref in ("HEAD", "HEAD^1"):
        result = _run(root, ["rev-parse", "--quiet", "--verify", ref], optional_ref=True)
        if result.returncode:
            return
        yield Revision(root, result.stdout.decode("ascii").strip())


def _subdirs(tracked, rel):
    """Immediate subdirectories of a render root that hold a tracked path.

    One function over the index in both modes, so a worktree render and a
    `--staged` check of it cannot derive different sets.

    A regular file directly under the root contributes nothing, which is the
    rule `.claude/settings.json` needs: a glob one shape too wide would
    silence review on a settings file this repo owns and can fix. A symlink
    entry contributes nothing either, whatever its target. git stores one as a
    blob, and a pull request editing the tree behind it carries the tree's
    real path in its diff, never the path through the link, so a glob under
    the link matches no diff path on any bot. The consumer repos link per
    skill (`.claude/skills/code-quality`), whose tracked path already carries
    the further slash this rule reads.

    **A render root the index holds as an entry of its own is refused**, not
    derived as empty. An empty answer here means the root holds no tracked
    subdirectory; it must not also mean the root is not a directory.
    """
    if rel in tracked:
        raise ManifestError(
            f"{rel}: the index tracks this render root as a file or a symlink, not as a "
            "directory, so no subdirectory under it can be derived and the tree it "
            "stands for would be left in review scope. Track the tree at this path, or "
            "drop the harness that declares this root"
        )
    out = set()
    prefix = rel + "/"
    for path in tracked:
        if path.startswith(prefix):
            rest = path[len(prefix):]
            if "/" in rest:
                out.add(rest.split("/", 1)[0])
    return sorted(out)


def _run(root, args, *, optional_ref=False):
    """Run git, or raise. A nonzero exit is never an empty answer.

    Returning `[]` when git could not answer is indistinguishable from a repo
    that tracks nothing, and the clause downstream that exists for the second
    case then silently absorbs the first.
    """
    try:
        env = dict(os.environ, LC_ALL="C") if optional_ref else None
        done = subprocess.run(["git", "-C", root] + args, capture_output=True, check=False, env=env)
    except OSError as exc:
        raise SourceUnavailable(f"git {' '.join(args)}", f"cannot run git ({exc.strerror})") from exc
    if optional_ref and (done.returncode == 1 or
                         b"not a git repository (or any " in done.stderr):
        return done
    if done.returncode != 0:
        detail = done.stderr.decode("utf-8", "replace").strip().split("\n")[0] or "no diagnostic"
        raise SourceUnavailable(f"git {' '.join(args)}", f"exited {done.returncode}: {detail}")
    return done


def _git(root, args):
    """Every path git prints, decoded with `surrogateescape`.

    Neither of the two modes the rest of this package chooses between, because
    a path is neither content nor display text. Strict would refuse a working
    repo: a name that is not UTF-8 is legal on every filesystem this runs on.
    Lossy would DESTROY the name, and the reopen would then address a
    different path.
    """
    raw = _run(root, args).stdout.decode("utf-8", "surrogateescape")
    return [p for p in raw.split("\0") if p]


def open_tree(root, staged):
    return Index(root) if staged else Worktree(root)
