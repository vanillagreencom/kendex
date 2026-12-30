"""Jarvis mail acquisition and the single durable event-batch owner."""
import argparse
import base64
from collections import namedtuple
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager, suppress
import datetime
import fcntl
import hashlib
import json
import locale
import os
from pathlib import Path
import re
import selectors
import shlex
from string import Template
import signal
import subprocess
import sys
import tempfile
import threading
import time
import uuid

LIB = Path(__file__).resolve().parent
WATCH_LAUNCHER = LIB.parent / "watch-loop"
WATCH_EXEC = "_JARVIS_WATCH_EXEC"
# Package refresh writes each file from its beginning. A matching footer
# requires the whole executable and the handoff format it knows to open.
WATCH_HANDOFF = b"# jarvis-watch-handoff-v1"
WATCH_RETRY_SECS = 2
# Other package helpers run as fresh commands on each use. The config read
# supplies settings held for the life of this interpreter.
WATCH_SOURCES = (LIB / "watch.py", WATCH_LAUNCHER, LIB / "jarvis-env.sh")
WatchCode = namedtuple("WatchCode", "key launcher source config_key settings")
WATCH_WORKER = threading.local()
CAP = 60 * 1024
# This loop's own batch directives carry this delivery-key prefix.
BATCH_KEY = "jarvis-"
# Before it sends an answer to an overseer's ask, the session records the
# answer here as one empty file named by its delivery id, under
# ../../references/agent-reach.md § Answer an ask. A key names a file only as
# one plain path component, since any overseer writes the delivery ids read.
OWN_SENDS = "tmp/jarvis-own-sends"
OWN_SEND_KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}")
# The main's watch rewrites this record, beside the home's owner-asks.json,
# after a pass reads an owner ask's change (owner_ask_read); owner_asks.py
# reads it back. ../../references/owner-asks.md § Change record states its contract.
OWNER_ASKS_CHANGED = "owner-asks.changed"
# The owner's note fixes both numbers; no consumer has asked to tune them.
OWNER_WAIT_SECS = 600
UNANSWERED_EVERY_SECS = 300
FORWARD_EVERY_SECS = 60
LOCAL_MAIL_EVERY_SECS = 10
HOST_MAIL_EVERY_SECS = 30  # Delivery budget: ../../references/control-host-events.md.
# A read held while its inputs stay the same is made in full when the clock
# enters another of these windows. The owner's quiet hours change on a local
# hour, and zone offsets are multiples of 15 minutes, so each one opens a window.
FULL_READ_SECS = 300
# macOS sun_path also holds the slash, the 40-byte expanded %C, OpenSSH's
# 17-byte temporary socket suffix and the terminating NUL.
SSH_CONTROL_DIR_MAX_BYTES = 104 - (1 + 40 + 17 + 1)
# Jarvis must start its own master to apply its server-alive settings.
SSH_CONTROL_CACHE = ".cache/jarvis-ssh"
# ControlPath parses a quoted configuration value, then expands ${...}.
SSH_CONTROL_DIR_UNSAFE = re.compile(r'["\\\x00-\x1f\x7f]|\$\{')
# A controller is live while its heartbeat is this recent. A restarted
# controller that exits inside this window of its restart has not outlived
# it, so that exit fails the restart rather than opening another.
LIVE_SECS = 300
# The status readings of a recorded controller that is down with no Stop
# asked: its exit, and each failure a Start stores (Session.start_failed).
DOWN_READINGS = {("stopped", "ended"), ("failed", "launch-failed"), ("blocked", "sign-in-required")}
NO_CONTROLLER = object()
StoppedWall = namedtuple("StoppedWall", "fleet fleet_stamp session session_stamp")
# A machine's role from JARVIS_MAIN_HOST: kind main, satellite or invalid. An
# invalid value is still a satellite, so a typo never makes a second main.
Role = namedtuple("Role", "kind dest home")
# user is the account every command on that host runs as: owner-note's
# listing and send, and the loop's mail and presence passes. None is the SSH
# user.
Destination = namedtuple("Destination", "key host user")


class DestinationRefusal(Exception):
    """A destination selection refusal: key, value and optional cause."""


def destinations(settings):
    """The main's declared machines; a satellite never discovers fleet roots."""
    local = Destination("local", None, None)
    if role(settings).kind != "main":
        return (local,)
    hosts = []
    control = settings.get("JARVIS_CONTROL_HOST", "")
    if control:
        hosts.append(control)
    for host in settings.get("JARVIS_REMOTE_HOSTS", "").split():
        if not re.fullmatch(r"[^\s:/-][^\s:/]*", host):
            raise DestinationRefusal("setting-invalid", "JARVIS_REMOTE_HOSTS", host)
        if host not in hosts:
            hosts.append(host)
    user = settings.get("JARVIS_CONTROL_USER", "") or None
    return (local, *(Destination("ssh:" + host, host, user if host == control else None) for host in hosts))


def host_args(destination, command):
    """The ssh argv that runs the shell text COMMAND on the destination's host, as its user where it names one.
    COMMAND's stdin is the ssh child's stdin on either route."""
    if destination.user:
        # sudo -n refuses rather than prompts. sudo -i would hand the command
        # to the login shell with each `$` unescaped, so "$1" inside it
        # expands there (sudo 1.9.15p5); bash -l is that login, from that
        # user's home, with every argument kept verbatim.
        command = "sudo -n -H -u %s -- bash -l -c %s" % (shlex.quote(destination.user), shlex.quote("cd && " + command))
    control_dir = Path.home() / SSH_CONTROL_CACHE
    if (not control_dir.is_absolute() or len(os.fsencode(control_dir)) > SSH_CONTROL_DIR_MAX_BYTES
            or SSH_CONTROL_DIR_UNSAFE.search(str(control_dir))):
        return ["ssh", destination.host, command]
    try:
        control_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        control_dir.chmod(0o700)
    except OSError as error:
        raise failure("host-ssh", error) from error
    control_path = str(control_dir).replace("%", "%%")
    return ["ssh", "-o", "ControlMaster=auto", "-o", "ControlPersist=60",
            "-o", f'ControlPath="{control_path}/%C"',
            "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", destination.host, command]


# One `kendex project list --json` entry; linked is whether the folder is a
# linked worktree, which a person reaches through its main checkout, and
# cause is the Git error of a `git-unclassified` entry, else None.
Listed = namedtuple("Listed", "folder state linked cause")


def destination_projects(destination, timeout=60):
    """Every entry the destination's registry lists, in its order.

    The rows `kendex project list` prints for a person cannot name a folder
    exactly: their escaping spells a newline as a backslash and an n, and a
    folder may end in a note's text. kendex 1.24.0, the package's kendex
    floor, lists a folder Git cannot classify as its own `git-unclassified`
    entry; an older kendex refuses the whole document for it."""
    if destination.host:
        text = checked(host_args(destination, "kendex project list --json"), operation="project-list", timeout=timeout)
    else:
        text = checked(["kendex", "project", "list", "--json"], operation="project-list", timeout=timeout)
    try:
        entries = []
        for entry in json.loads(text):
            folder, state, worktree = entry["folder"], entry["state"], entry["worktree"]
            cause = entry["cause"] if state == "git-unclassified" else None
            if not isinstance(folder, str) or not isinstance(state, str) or not isinstance(worktree, (dict, type(None))) \
                    or (state == "git-unclassified" and not isinstance(cause, str)):
                raise TypeError("entry-field")
            entries.append(Listed(folder, state, worktree is not None, cause))
    except (ValueError, TypeError, KeyError) as error:
        raise Failure("project-list", "malformed", type(error).__name__, error) from error
    return entries


def destination_roots(destination, every=False):
    """The registered folders a pass or a note may take, each with the Failure that stops it, else None.

    A readable folder that is not a linked worktree is a root. A folder Git
    cannot classify is a root whose Failure, kendex's cause, stops what needs
    Git there, its mail read and a note to it; the presence pass renews no
    hold for it, so Slack delivers its notices. Other unreadable entries are
    skipped, unless EVERY, which a restart's resume asks for: a checkout not
    mounted yet is then a root whose Failure names kendex's state, so its
    fleet is reported, never passed over."""
    roots = []
    for entry in destination_projects(destination):
        if entry.state == "git-unclassified":
            roots.append((entry.folder, Failure("project-list", "registration", entry.state,
                                                entry.state + " " + entry.cause)))
        elif entry.state == "ok":
            if not entry.linked:
                roots.append((entry.folder, None))
        elif every:
            roots.append((entry.folder, Failure("project-list", "registration", entry.state, entry.state)))
    return roots


# lane-mail with every file it sources or runs for the overseer mailbox,
# which a host pass and the owner-ask reads carry to a host.
MAILBOX_FILES = ("mailbox/scripts/lane-mail", "mailbox/scripts/lib/file-lock.sh",
                 "mailbox/scripts/lib/mailbox-append.sh", "mailbox/scripts/lib/common-root.sh",
                 "mailbox/scripts/lib/kendex-env.sh", "mailbox/scripts/lib/lane-mail-store.py")
MAIL_CHECKS_FILE = "mail-checks.json"


def package_files(names):
    """The caller's own package bytes, keyed by path under its packages root."""
    packages = LIB.parents[2]
    return {name: base64.b64encode((packages / name).read_bytes()).decode() for name in names}


def remote_command(files, entry, args, stdin=False, shell_args=()):
    """Shell text running ENTRY of FILES, the caller's package bytes, from a fresh folder on a host.

    The host supplies its shell, python3 and the data the command reads, never
    code. The closure exceeds a host's single-argument limit, so it travels on
    stdin, returned as the payload, or on fd 3 where stdin carries the
    command's own dialogue."""
    bootstrap = """import base64,json,os,pathlib,subprocess,sys,tempfile
if sys.argv[1] == 'stdin':
 payload=json.load(sys.stdin)
else:
 with os.fdopen(3) as source: payload=json.load(source)
with tempfile.TemporaryDirectory(prefix='jarvis-pass-') as folder:
 root=pathlib.Path(folder)
 for name,value in payload['files'].items():
  path=root/name; path.parent.mkdir(parents=True,exist_ok=True); path.write_bytes(base64.b64decode(value))
 argv=[sys.argv[2],*json.loads(sys.argv[3]),str(root/sys.argv[4]),*sys.argv[5:]]
 result=subprocess.run(argv)
 sys.exit(result.returncode)
"""
    # -I: a -c program imports from its working directory otherwise. exec:
    # the host's bash -s reads its script from the stream that carries the
    # command's own stdin after it, so a shell left running past a bootstrap
    # that failed would run that stdin as script. Bash's exec builtin replaces
    # the shell, and a non-interactive shell exits where exec cannot run.
    command = ("exec python3 -I -c " + shlex.quote(bootstrap) + " " + ("stdin" if stdin else "fd3") +
               " \"$BASH\" " + shlex.join([json.dumps(list(shell_args)), entry, *map(str, args)]))
    payload = json.dumps({"files": files})
    if stdin:
        return command, payload
    return command + " 3<<'jarvis-files'\n" + payload + "\njarvis-files\n", None


def remote_watch_command(args, *, checks=None):
    files = package_files(("jarvis/scripts/vm-watch.sh", "jarvis/scripts/lib/watch.py",
                           "jarvis/scripts/lib/jarvis-env.sh", "slack/scripts/lib/settings.py",
                           "slack/scripts/lib/refusals.py", "orch/scripts/lib/kendex-env.sh", *MAILBOX_FILES))
    if checks is not None:
        # Use the closure's temporary directory so a wide map never crosses exec's argument limit.
        files[f"jarvis/scripts/lib/{MAIL_CHECKS_FILE}"] = base64.b64encode(json.dumps(checks).encode()).decode()
        args = [*args, "--checks"]
    command, _ = remote_command(files, "jarvis/scripts/vm-watch.sh", args)
    return command


def note_routes(settings, repo, host=None, local=False):
    """Select without sending; only the legacy route discovers its fallback lazily."""
    declared = destinations(settings)
    # Consumer names extend the basename match, never the discovered roots.
    value = settings.get("JARVIS_REPO_ALIASES", "")
    try:
        aliases = json.loads(value) if value else {}
    except ValueError as error:
        raise DestinationRefusal("setting-invalid", "JARVIS_REPO_ALIASES", str(error)) from error
    if not isinstance(aliases, dict) or any(
            not isinstance(name, str) or not name or "/" in name
            for pair in aliases.items() for name in pair):
        raise DestinationRefusal("setting-invalid", "JARVIS_REPO_ALIASES")
    names = {repo, aliases.get(repo, repo)}
    if host is not None or local:
        key = "ssh:" + host if host is not None else "local"
        selected = [target for target in declared if target.key == key]
        if not selected:
            raise DestinationRefusal("destination-unknown", host)
    else:
        selected = list(declared)
    legacy = host is None and not local and len(declared) == (2 if settings.get("JARVIS_CONTROL_HOST") else 1)
    if legacy:
        selected.reverse()
    matches = []
    for target in selected:
        try:
            roots = [(root, unread) for root, unread in destination_roots(target)
                     if root.rstrip("/").rsplit("/", 1)[-1] in names]
        except Failure as error:
            side = "host" if legacy and target.host else target.key
            raise DestinationRefusal("project-list-failed", side, str(error)) from error
        if len(roots) > 1:
            raise DestinationRefusal("repo-ambiguous", repo, "destination=%s roots=%s" % (target.key, " ".join(root for root, _ in roots)))
        if legacy:
            if roots:
                yield selectable(target, *roots[0], True)
        else:
            matches.extend((target, *root) for root in roots)
    if not legacy:
        if len(matches) > 1:
            raise DestinationRefusal("repo-ambiguous", repo, " ".join("%s:%s" % (target.key, root) for target, root, _ in matches))
        yield from (selectable(target, root, unread, False) for target, root, unread in matches)


def selectable(target, root, unread, fallback):
    """A matched root's route; a root its listing could not classify refuses, so no other side takes its note."""
    if unread is not None:
        raise DestinationRefusal("registration-unclassified", root, str(unread))
    return target, root, fallback


class Failure(RuntimeError):
    """Stable operation identity, separate from the first useful diagnostic."""
    def __init__(self, operation, category, code, detail):
        self.record = {"key": [operation, category, str(code)], "detail": str(detail)}
        super().__init__(str(detail))


def failure(operation, error):
    if isinstance(error, Failure):
        return error
    category = "timeout" if isinstance(error, subprocess.TimeoutExpired) else type(error).__name__
    return Failure(operation, category, getattr(error, "errno", None), str(error))


def child_failure(operation, result):
    detail = result.stderr.strip() or "child exit=" + str(result.returncode)
    # Our transported pass carries its typed result. CLI refusal keys are
    # machine fields on the first line, never English traceback classification.
    first = detail.split("\n", 1)[0]
    if first.startswith("jarvis: failure="):
        record = json.loads(first[len("jarvis: failure="):])
        return Failure(*record["key"], record["detail"])
    # owner-note and forward prefix the refusals their host scripts print.
    keyed = re.match(r"^(?:lane-mail|kendex|jarvis|owner-note|forward): ([a-z][a-z0-9-]*)=", first)
    return Failure(operation, "refusal" if keyed else "exit",
                   keyed[1] if keyed else result.returncode, detail)


@contextmanager
def watch_child(args, *, timeout=60, **options):
    worker = getattr(WATCH_WORKER, "owner", None)
    if worker is None:
        with subprocess.Popen(args, **options) as process:
            yield process
        return
    with worker.lock:
        process = subprocess.Popen(args, **options)
        # Finishing a read after exec must not discard its timeout or leave
        # its process unreaped. Recovery commands use the ordinary receipt path.
        worker.children[process] = (time.monotonic() + (60 if timeout is None else timeout),
                                    WATCH_WORKER.duty)
    try:
        with process:
            yield process
    finally:
        with worker.lock:
            del worker.children[process]


def run(args, cwd=None, data=None, operation=None, timeout=60, *, env=None, stdout_bytes=False):
    """Run with text input and diagnostics, optionally preserving stdout as bytes."""
    try:
        argv = list(map(str, args))
        encoding = locale.getpreferredencoding(False) if stdout_bytes else None
        if stdout_bytes and data is not None:
            data = data.replace("\n", os.linesep).encode(encoding)
        with ExitStack() as stack:
            # OpenSSH's ControlPersist master detaches stdout, but can keep
            # stderr for debug logging after this command's client exits.
            stderr = stack.enter_context(tempfile.TemporaryFile()) if argv[0] == "ssh" else None
            process = stack.enter_context(watch_child(argv, cwd=cwd, stdin=None if data is None else subprocess.PIPE,
                                                     text=not stdout_bytes, stdout=subprocess.PIPE,
                                                     stderr=stderr if stderr is not None else subprocess.PIPE,
                                                     timeout=timeout, env=env))
            expired = None
            try:
                output, errors = process.communicate(data, timeout=timeout)
            except subprocess.TimeoutExpired as error:
                process.kill()
                process.wait()
                expired = error
            if stderr is not None:
                # The master can still write. Read just the current bytes
                # without moving the file offset it shares with the client.
                fd = stderr.fileno()
                captured = os.pread(fd, os.fstat(fd).st_size, 0)
                if expired is not None:
                    expired.stderr = captured
                else:
                    errors = captured
            if expired is not None:
                raise expired
            if isinstance(errors, bytes):
                errors = errors.decode(encoding or process.stdout.encoding).replace("\r\n", "\n").replace("\r", "\n")
            return subprocess.CompletedProcess(process.args, process.returncode, output, errors)
    except (OSError, subprocess.SubprocessError) as error:
        raise failure(operation or Path(args[0]).name, error) from error


def checked(args, cwd=None, data=None, operation=None, timeout=60, *, env=None):
    operation = operation or Path(args[0]).name
    result = run(args, cwd, data, operation, timeout, env=env)
    if result.returncode:
        raise child_failure(operation, result)
    return result.stdout


def epoch():
    return int(checked(["date", "+%s"]).strip())


def instant(value):
    """A mailbox `at` stamp, YYYY-MM-DDTHH:MM:SSZ, as an aware UTC time."""
    return datetime.datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)


def _git_discovery_ceilings():
    """The absolute ceiling paths Git can compare with a resolved working directory."""
    canonicalize = True
    for entry in os.environ.get("GIT_CEILING_DIRECTORIES", "").split(os.pathsep):
        if not entry:
            canonicalize = False
        elif os.path.isabs(entry):
            try:
                yield str(Path(entry).resolve(strict=True)) if canonicalize else entry
            except (OSError, RuntimeError):
                # Git discards ceiling entries it cannot canonicalize.
                continue


def _require_no_skipped_git_marker(path, boundary, *, ceilings=()):
    for folder in (path, *path.parents):
        if folder == boundary or (folder != path and str(folder) in ceilings):
            break
        marker = folder / ".git"
        try:
            marker.lstat()
        except FileNotFoundError:
            continue
        except OSError as error:
            raise failure("inspect Git marker", error) from error
        # lstat observes inaccessible directories and dangling links too.
        raise Failure("git rev-parse --show-toplevel", "skipped-git-marker", None, f"Git skipped {marker}")


def home_root(path, *, require_known=False):
    path = Path(path).resolve()
    command = ["git", "rev-parse", "--show-toplevel"]
    result = run(command, path, env={**os.environ, "LC_ALL": "C"} if require_known else None, stdout_bytes=True)
    if result.returncode == 0:
        root = result.stdout
        home = Path(os.fsdecode(root[:-1] if root.endswith(b"\n") else root)).resolve()
        if require_known:
            _require_no_skipped_git_marker(path, home)
        return home
    if require_known:
        # Git can skip unreadable metadata before giving either fallback.
        diagnostic = result.stderr.rstrip("\n")
        standalone = diagnostic == "fatal: not a git repository (or any of the parent directories): .git"
        at_boundary = re.fullmatch(r"fatal: not a git repository \(or any parent up to mount point (.+)\)\n"
                                   r"Stopping at filesystem boundary \(GIT_DISCOVERY_ACROSS_FILESYSTEM not set\)\.",
                                   diagnostic)
        if result.returncode != 128 or not (standalone or at_boundary):
            raise child_failure("git rev-parse --show-toplevel", result)
        boundary = Path(at_boundary[1]) if at_boundary else None
        _require_no_skipped_git_marker(path, boundary, ceilings=set(_git_discovery_ceilings()))
    return path


def owner_row(envelope):
    """An owner message in the home inbox, read from lane-mail's events record.

    The relay keys each owner send; this loop's own batches are not owner mail.
    """
    key = envelope.get("delivery_id")
    return (envelope.get("from") == "owner" and envelope.get("mail_class") in ("owner-note", "resolution")
            and isinstance(key, str) and bool(key) and not key.startswith(BATCH_KEY))


def owner_ask_read(box, count, saved, envelopes):
    """Whether a read of box in an overseer mailbox, count lines against the saved count, changed an owner ask.

    A new public envelope counts when it adds, answers or closes one. A close
    names no audience, so a peer ask's close counts too: a console then reads
    its list once more and finds no change. In to-overseer, lane-mail folds
    its private records, such as a reservation, a presentation or an issue
    projection, into their ask with no public envelope, yet each counts
    toward the header: lines past the saved count beyond the new public
    envelopes are those records.
    """
    fresh = [envelope for envelope in envelopes if envelope["line"] > saved]
    if box == "to-overseer":
        return count - saved > len(fresh) or any(
            envelope.get("kind") == "ask" and envelope.get("to") == "owner" for envelope in fresh)
    return any(envelope.get("mail_class") in ("resolution", "stray", "close") for envelope in fresh)


def voice_request(row):
    """An owner-unanswered row the relay forwarded from a voice call: an owner note opening `voice-request: caller=`."""
    return row["kind"] != "answer" and row.get("text", "").split("\n", 1)[0].startswith("voice-request: caller=")


def config(bash, root, *, env=None):
    return json.loads(checked([bash, LIB / "jarvis-env.sh", "config", root], env=env))


def role(settings):
    """JARVIS_MAIN_HOST, empty or DEST:/abs/home, as this machine's Role."""
    value = settings["JARVIS_MAIN_HOST"]
    if not value:
        return Role("main", None, None)
    match = re.fullmatch(r"([^\s:/-][^\s:/]*):(/.*)", value)
    if not match or not match[2].isprintable():
        return Role("invalid", None, None)
    return Role("satellite", match[1], match[2])


def line_value(value, token=False, limit=None):
    # Ordinary source code is data. Only protocol controls become escapes.
    result, used = [], 0
    text = str(value)
    for index, char in enumerate(text):
        units = []
        if not token and (index == 0 or text[index-1] == "\n") and text.startswith(("EVENT ", "cursor:"), index):
            units.append(" ")
        code = ord(char)
        if (char != "\n" or token) and (code < 32 or 127 <= code < 160 or (token and char.isspace())):
            unit = {"\n": r"\n", "\r": r"\r", "\t": r"\t"}.get(char, "\\u%04x" % code)
        elif token and char == " ":
            unit = r"\u0020"
        else:
            unit = char
        units.append(unit)
        size = sum(map(len, units))
        if limit is not None and used + size > limit:
            break
        result.extend(units)
        used += size
    return "".join(result)


def event(header, **fields):
    return "EVENT " + header + "".join(" %s=%s" % (key, line_value(value, True)) for key, value in fields.items()) + "\n"


def forwarded_row(block):
    """The kind and choices of the mail row an `EVENT mail` block forwards, None for any other block.

    The block's second line is this producer's own metadata, its row's id and
    kind first and, on an owner row, an `options=` field naming its choices.
    """
    header, _, rest = block.partition(b"\n")
    fields = rest.partition(b"\n")[0].decode().split(" ")
    if not header.startswith(b"EVENT mail ") or len(fields) < 2:
        return None
    return {"kind": fields[1], "options": any(field.startswith("options=") and field != "options=" for field in fields[2:])}


def report_key(text):
    match = re.fullmatch(r"EVENT report-due reason=(minutes|issues) since=(\S+)( landed=\d+)?\n", text)
    if not match:
        raise Failure("report-due", "protocol", "due-unread", "due-unread")
    return hashlib.sha256(match[2].encode()).hexdigest()


def atomic_json(path, value):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as out:
        temporary = Path(out.name)
        try:
            json.dump(value, out)
            out.flush()
            os.fsync(out.fileno())
        except BaseException:
            temporary.unlink()
            raise
    try:
        os.replace(temporary, path)
        # Reclamation may overwrite the log only after this state is durable.
        directory = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    finally:
        if temporary.exists():
            temporary.unlink()


def permission_after_failure(permitted, error):
    # A failed permission probe must not become ordinary inactivity on retry.
    if isinstance(error, Failure) and error.record["key"][0] == "presence-live":
        raise error
    return permitted()


def hold(root, permitted):
    if not permitted():
        return "skipped"
    # Code comes from the producer's declared siblings. Targets are data.
    packages = LIB.parents[2]
    owner = packages / "slack/scripts/lib"
    code = """import json,os,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
os.environ["SLACK_ORCH_DIR"]=sys.argv[2]
from settings import load_presence
from refusals import Refusal
try:
 print(json.dumps({"path":load_presence(Path(sys.argv[3])).jarvis_session_file}))
except Refusal as error:
 print(json.dumps({"failure":{"key":["presence-settings","refusal",error.key],"detail":str(error)}}))
"""
    try:
        # -I: a -c program imports from its working directory otherwise.
        record = json.loads(checked([sys.executable, "-I", "-B", "-c", code, owner,
                                     packages / "orch", root], operation="presence-settings"))
        if "failure" in record:
            error = record["failure"]
            raise Failure(*error["key"], error["detail"])
        value = record["path"]
        at = epoch() if value else None
        # No external command may follow this final permission before touch.
        if not permitted():
            return "skipped"
        if value:
            path = Path(value)
            with path.open("a"):
                os.utime(path, (at, at))
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        if not permission_after_failure(permitted, error):
            return "skipped"
        raise failure("presence-hold", error) from error
    return "ok"


def project_roots(every=False):
    try:
        roots = destination_roots(Destination("local", None, None), every)
    except Failure as error:
        # Only an absent executable takes the install remedy: a listing kendex
        # refuses, such as one naming a folder with no UTF-8 form, names its own cause.
        if error.record["key"][1] != "FileNotFoundError":
            raise
        raise Failure(*error.record["key"], "kendex-missing fix=install-kendex-on-host-PATH " + str(error)) from error
    return [(Path(root).expanduser().resolve(), unread) for root, unread in roots]


def presence_roots(permitted):
    if not permitted():
        return [(None, "skipped", None)]
    results = []
    for root, unread in project_roots():
        # Jarvis cannot read a folder Git cannot classify, so no hold keeps
        # Slack from delivering that folder's notices.
        if unread is not None:
            results.append((str(root), "unclassified", unread.record))
            continue
        try:
            results.append((str(root), hold(root, permitted), None))
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            results.append((str(root), "failed", failure("presence-hold", error).record))
    return results


def pass_output(side, roots, events, owner_asks=False):
    """The pass's events and footer. owner_asks marks a pass that read an owner ask's change for Watch.accept."""
    body, origins, size = [], [], 0
    for root, block, *binding in events:
        if root is not None:
            header, separator, tail = block.partition("\n")
            block = header + " destination=" + line_value(side, True) + " root=" + line_value(binding[0] if binding else root, True) + separator + tail
        end = size + len(block.encode())
        origins.append([size, end, str(root)] if root is not None else [size, end, None])
        body.append(block)
        size = end
    record = {"side": side, "roots": roots, "event_bytes": size, "origins": origins}
    if owner_asks:
        record["owner_asks"] = True
    return "".join(body) + "cursor: " + json.dumps(record, separators=(",", ":")) + "\n"


# The first stderr word jarvis-env.sh gives a status read the runtime refused.
RUNTIME_REFUSED = "jarvis: dependency=agent-runtime-refused"


def replaced(account):
    return "A replacement Jarvis runs on " + (account or "its default account") + "."


def lane_mail():
    """The producer's own mailbox code; a target's installed copy is never run."""
    return LIB.parents[2] / "mailbox/scripts/lane-mail"


def orch_runtime():
    return LIB.parents[2] / "orch/scripts/orch-runtime"


def agent_runtime():
    return LIB.parents[2] / "agent-runtime/scripts/agent-runtime"


# The harnesses whose failed turn is read from their own session record:
# they write no failure row of their own.
SESSION_RECORDED = ("codex", "copilot")


def wall_time(at):
    return datetime.datetime.fromtimestamp(at, datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def restart_identity(controller):
    """The restart's controller as both marked status and an auth wall name it."""
    return {key: controller.get(key) for key in ("session_id", "pane", "server_start")} if controller else None


def legacy_wall_notice(memory):
    cause = {"auth": "is signed out on %s", "usage": "has no room left on %s"}[memory["kind"]]
    account = memory["account"] or "its default account"
    at = wall_time(memory["at"])
    return ("Jarvis session " + memory["session"] + " " + cause % account
            + " (read at " + at + "): every turn it tries fails. " + memory["outcome"])


def mailbox_header(line):
    """The `count=N first=ID` header lane-mail's drain and events print, as (count, first), or None."""
    match = re.fullmatch(r"count=(\d+) first=(\S*)", line)
    return (int(match[1]), match[2]) if match else None


def mailbox_receipts(lines):
    """`drain --receipts` output as (index, cursor, count, rows).

    index is the receipts line's, cursor its value or None where it reads
    `missed`, count to-lane's logical line count, and rows each listed
    directive as (line, id, epoch), epoch None where its `at` did not parse.
    """
    index = next((i for i, row in enumerate(lines) if row.startswith("receipts ")), None)
    match = re.fullmatch(r"receipts cursor=(\d+|missed) count=(\d+) first=\S*", lines[index]) if index is not None else None
    if not match:
        raise Failure("mailbox-read", "protocol", "receipts-unread", "receipts-unread")
    rows = []
    for row in lines[index + 1:]:
        parts = row.split(" ")
        if len(parts) == 3 and parts[0].isdigit() and (parts[2].isdigit() or not parts[2]):
            rows.append((int(parts[0]), parts[1], int(parts[2]) if parts[2] else None))
    return index, None if match[1] == "missed" else int(match[1]), int(match[2]), rows


def send_receipt(result, key):
    """A `lane-mail send --delivery-id KEY` result as (id, repeated), or None with no receipt.

    A new append prints `sent` and exits 0; a key the mailbox already holds
    refuses `delivery-repeated`, naming the envelope that landed.
    """
    if result.returncode == 0:
        match = re.search(r"^lane-mail: sent item=overseer id=([^\s]+)(?:\s|$)", result.stdout, re.M)
    else:
        match = re.search(r"^lane-mail: delivery-repeated=" + re.escape(key) + r" id=([^\s]+)(?:\s|$)",
                          result.stderr, re.M)
    return (match[1], result.returncode != 0) if match else None


def notice_receipt(result):
    """The id of the owner notice lane-mail sent, or of the one it already
    holds: it refuses an owner notice whose text it delivered within the
    day, so that refusal is the receipt of the notice that landed."""
    return re.search(
        r"^lane-mail: (?:duplicate|owner-notice-repeated=overseer) id=(\S+)", result.stderr, re.M
    ) if result.returncode else re.search(r"^lane-mail: sent item=overseer id=(\S+)", result.stdout, re.M)


def mailbox_events(bash, root, box, after=0):
    """One `lane-mail events --item overseer --box` read in root, as ((count, first), rows)."""
    operation = "mailbox-events-" + box
    args = [bash, lane_mail(), "events", "--item", "overseer", "--box", box, "--after", str(after)]
    lines = checked(args, root, operation=operation).split("\n")
    header = mailbox_header(lines[0])
    if not header:
        raise Failure("mailbox-read", "protocol", "events-header-unread", "events-header-unread")
    return header, [json.loads(row) for row in lines[1:] if row]


def mailbox_peer_asks(bash, home):
    # lane-mail peer ask records the same ID in the sender's outbox and the
    # recipient's inbox. A peer answer names that ID in re.
    _, rows = mailbox_events(bash, home, "to-overseer")
    return {row["id"] for row in rows if row.get("kind") == "ask" and row.get("to") == "peer"}


def mailbox_mark(bash, root, count):
    """Save count, lines of root's to-overseer.jsonl the Jarvis session took in a drained batch, for the Slack relay's hold resume."""
    checked([bash, lane_mail(), "events", "--item", "overseer", "--box", "to-overseer", "--after", str(count),
             "--mark-read", "--count", str(count)], root, operation="mailbox-mark")


def mark_holds(mark, box):
    """Whether box, a root record's to-overseer read, is still the file mark [count, first] counted.

    A restored or replaced mailbox opens with another first envelope, or
    holds fewer lines, so its lines past the mark's are not the lines the
    session took. A record kept from before first ids were saved, and a mark
    taken from one, carry no first id, and compare on the count alone.
    """
    return box.get("first") == mark[1] and box.get("count", -1) >= mark[0]


def owner_unread(bash, root, cursor, count, now, reported, events):
    """Owner rows past the home receipt cursor for OWNER_WAIT_SECS, each reported once."""
    if count <= cursor:
        return [], None
    _, rows = mailbox_events(bash, root, "to-lane", cursor)
    open_rows = [(row, instant(row["at"]).timestamp() + OWNER_WAIT_SECS)
                 for row in rows if owner_row(row) and not row.get("answered")]
    owned = [row for row, due in open_rows if now >= due]
    events.extend(event("owner-unread", id=row["id"], at=row["at"])
                  for row in owned if row["id"] not in reported)
    return [row["id"] for row in owned], min((due for _, due in open_rows if now < due), default=None)


def mailbox_root(bash, root):
    """The checkout whose overseer mailbox lane-mail reads at root."""
    if not root.is_dir():
        raise Failure("root-read", "missing", "root", "root-missing")
    if not lane_mail().is_file():
        raise Failure("root-read", "missing", "mailbox", "dependency=mailbox-missing")
    return Path(checked([bash, LIB / "jarvis-env.sh", "common-root", root], operation="common-root").strip())


def mailbox_readers(bash, roots):
    """Each (root, listing failure or None) as (root, mailbox checkout or read failure, the root that reads that mailbox).

    A project registered inside another's git tree resolves to the outer
    mailbox. The mailbox's own checkout reads it, else the first listed
    root; a failed root reads for itself, to report the failure. A listed
    home is always its mailbox's own checkout: home_root takes its git top
    level, and `kendex project list --json` marks a linked worktree,
    which destination_roots skips.
    """
    resolved = []
    for root, unread in roots:
        if unread is not None:
            resolved.append((root, unread))
            continue
        try:
            resolved.append((root, mailbox_root(bash, root)))
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            resolved.append((root, failure("root-read", error)))
    reader = {}
    for index, (root, common) in enumerate(resolved):
        if isinstance(common, Path):
            rank = (root != common, index)
            if common not in reader or rank < reader[common][0]:
                reader[common] = (rank, root)
    return [(root, common, reader[common][1] if isinstance(common, Path) else root) for root, common in resolved]


def file_stamp(path):
    try:
        info = path.stat()
    except FileNotFoundError:
        return None
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def watch_sources(source=None):
    return tuple(source if source is not None and path == WATCH_SOURCES[0] else path.read_bytes()
                 for path in WATCH_SOURCES)


def watch_key(sources):
    key = hashlib.sha256()
    for content in sources:
        key.update(hashlib.sha256(content).digest())
    return key.hexdigest()


def watch_stamps():
    return tuple(file_stamp(path) for path in WATCH_SOURCES)


class WatchHandoffUnavailable(RuntimeError):
    """The installed executable bytes do not support the held watch's handoff."""


def read_watch_code(stamps, args, home, *, active=None, loaded_source=None):
    try:
        sources = watch_sources(loaded_source)
        key = watch_key(sources)
        source, launcher, helper = sources
        if active is not None:
            if key == active.key:
                return None
            if not all(content.rstrip().endswith(b"\n" + WATCH_HANDOFF) for content in (source, launcher)):
                raise WatchHandoffUnavailable("installed code cannot inherit this watch")
            # Use the interpreter's own parser, including on Python 3.8.
            compile(source, str(WATCH_SOURCES[0]), "exec")
        if not helper:
            raise RuntimeError("watch settings helper is empty")
        config_key = hashlib.sha256(helper).hexdigest()
        if active is not None and config_key == active.config_key:
            settings = active.settings
        else:
            settings = config(args.bash, home)
            validate_watch_settings(settings, home, args.satellite)
        return WatchCode(key, launcher, source, config_key, settings)
    finally:
        # Bash opens the helper at its installed path so its relative imports
        # work. A package rewrite across that read cannot supply this key.
        if watch_stamps() != stamps:
            raise RuntimeError("watch files changed while reading installed code")


def start_watch_code(args, home, loaded_source):
    for attempt in range(3):
        try:
            return read_watch_code(watch_stamps(), args, home, loaded_source=loaded_source)
        except (OSError, ValueError, RuntimeError, DestinationRefusal):
            if attempt == 2:
                raise
            time.sleep(0.25)


class WatchPasses(ThreadPoolExecutor):
    """Keep subprocess ownership across exec for passes whose observations can be repeated."""

    def __init__(self, watch, retired):
        super().__init__(max_workers=2 * len(watch.destinations) + 4)
        self.effects = (watch.succeed, watch.recover_provider, watch.restart)
        self.retired = {pid: (deadline, duty) for pid, deadline, duty in retired}
        self.children = {}
        self.lock = threading.Lock()

    def submit(self, work, *args, **kwargs):
        if work in self.effects:
            return super().submit(work, *args, **kwargs)
        return super().submit(self.observe, work, args, kwargs)

    def observe(self, work, args, kwargs):
        WATCH_WORKER.owner = self
        WATCH_WORKER.duty = work.__name__
        try:
            return work(*args, **kwargs)
        finally:
            del WATCH_WORKER.owner
            del WATCH_WORKER.duty

    def reap(self):
        now = time.monotonic()
        for pid, (deadline, _) in tuple(self.retired.items()):
            try:
                ended, _ = os.waitpid(pid, os.WNOHANG)
            except ChildProcessError:
                ended = pid
            if ended:
                del self.retired[pid]
            elif now >= deadline:
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        return any(duty == "forward" for _, duty in self.retired.values())

    def replace(self, code, key, args, home, directory, lock):
        # Capture each child still held by this process while concurrent
        # readers cannot spawn another. Their command owners keep durable
        # receipts. Fresh workers can repeat the observations on next use.
        with self.lock, tempfile.TemporaryFile() as payload:
            children = dict(self.retired)
            children.update((child.pid, info) for child, info in self.children.items())
            snapshot = dict(previous=key, key=code.key, config_key=code.config_key, lock=lock.fileno(),
                            settings=dict(code.settings, JARVIS_LOG_DIR=str(directory.absolute())),
                            children=[(pid, *info) for pid, info in children.items()])
            payload.write(json.dumps(snapshot).encode() + b"\n" + code.source)
            payload.seek(0)
            env = os.environ.copy()
            env[WATCH_EXEC] = str(payload.fileno())
            command = [args.bash, "-c", os.fsdecode(code.launcher), str(WATCH_LAUNCHER),
                       sys.executable, "--home", str(home)]
            if args.satellite:
                command.append("--satellite")
            os.set_inheritable(payload.fileno(), True)
            os.set_inheritable(lock.fileno(), True)
            try:
                os.execve(args.bash, command, env)
            finally:
                os.set_inheritable(lock.fileno(), False)


def same_controller(controller):
    # controller status owns the death verdict. Match the start forms
    # from process.rs::still_runs to wake that read without wrapper setup.
    pid, start = controller.get("harness_pid"), controller.get("harness_start")
    if isinstance(pid, str) and re.fullmatch(r"[0-9]{1,10}", pid):
        pid = int(pid)
    if type(pid) is not int or pid <= 0 or not isinstance(start, str):
        return False
    form, _, began = start.partition(":")
    try:
        if form == "ticks":
            fields = Path(f"/proc/{pid}/stat").read_text(errors="replace").rsplit(")", 1)[1].split()
            return fields[0] not in ("Z", "X") and fields[2] != "-1" and began.strip() == fields[19]
        if form == "lstart":
            result = checked(["ps", "-p", str(pid), "-o", "stat=", "-o", "lstart="],
                             env={**os.environ, "LC_ALL": "C", "TZ": "UTC"})
            state, *words = result.split()
            return state[0] not in ("Z", "X") and began.split() == words and bool(words)
    except (OSError, IndexError, ValueError, RuntimeError, subprocess.SubprocessError):
        pass
    return False


def fleet_is_unstarted(record):
    # controller status owns the fleet-record read. Recognize only an
    # empty controller and intent journal, to avoid loading a runtime
    # when an initialized home has no session or pending launch to read.
    try:
        fleet = json.loads(record.read_text())
    except (OSError, ValueError):
        return False
    return (isinstance(fleet, dict) and fleet.get("issue_id") == "oversee"
            and "record_version" not in fleet and "revision" not in fleet
            and fleet.get("controller") is None and fleet.get("intents") in (None, []))


def mailbox_stamp(common):
    # lane-mail events --box and drain --receipts own envelope and receipt
    # interpretation. Launching them for every mailbox on each idle fallback
    # misses the CPU budget. Stamps schedule those reads, and failed stats
    # never stand for unchanged files.
    box = common / "tmp/lane-mail/overseer"
    try:
        return tuple(file_stamp(box / name) for name in ("to-lane.jsonl", "to-overseer.jsonl", "to-lane.cursor"))
    except OSError:
        return None


MailCheck = namedtuple("MailCheck", "common boxes stamp mark batches due")
# Where a report-due answer comes from: the folder of built runtimes, the
# settings files orch loads, the session record, the saved reports' folder and
# the minute cadence in seconds.
ReportSources = namedtuple("ReportSources", "builds settings record reports period")


def mailbox_cursor(state, key, mailbox, own_lane):
    """The record of root key as the reader of mailbox, its cursors handed over from the last reader.

    The last reader's record carries `mailbox`. Its box cursors and unread
    marker follow the mailbox, so a new reader delivers no row twice. A
    record no reader carries keeps its own. With own_lane the to-lane
    cursor stays the root's own: a local home's to-lane read emits no
    event, so rereading from its own cursor repeats none, and it delivers
    the owner rows a stand-in's to-lane read, which emits answers alone,
    skipped.
    """
    record = dict(state.get(key, {}))
    last = next((other for other, value in state.items() if other != key and value.get("mailbox") == mailbox), None)
    if last is not None:
        for field in ("to-overseer", "unread") if own_lane else ("to-lane", "to-overseer", "unread"):
            if field in state[last]:
                record[field] = state[last][field]
            else:
                record.pop(field, None)
        state[last] = {field: value for field, value in state[last].items() if field != "mailbox"}
    record["mailbox"] = mailbox
    return record


# delivery_id is a to-lane answer's, which finalize_mail_pass judges against
# the home's own-send records where those records live.
MailCandidate = namedtuple("MailCandidate", "root block binding peer_ref delivery_id", defaults=(None, None))


def own_send(home, key):
    """Whether key, a to-lane envelope's delivery id, names an answer this home's session recorded sending."""
    return isinstance(key, str) and OWN_SEND_KEY.fullmatch(key) is not None and (home / OWN_SENDS / key).is_file()


def mail_candidates(bash, home, side, cursor, delivered=None, satellite=False, marks=None, batches=(), *, checks=None):
    """One pass over every root. A local home read adds each owner row it reads to delivered.

    A satellite is no fleet contact: it reads its own home alone, as a
    registered home, so its session gets its own mail and owner-unread.
    marks maps a root to the to-overseer [count, first] it saves after its
    reads, recorded as its `seen`, where its read still holds that file. The
    home's record names as `drained` the latest of batches, the loop's
    directive ids in send order, that its drain cursor passed.

    Each to-lane answer candidate carries its delivery id for
    finalize_mail_pass, which owns the own-send decision. The third result
    says whether a root read that stands read an owner ask's change.
    """
    state = json.loads(json.dumps(cursor))
    events = []
    owner_asks = False
    now = epoch()
    listed = [(home, None)] if satellite else project_roots()
    roots = [root for root, _ in listed]
    # A home the project list omits (unregistered, removed, unreadable or a
    # linked worktree) still receives owner mail. Its to-lane alone is read for
    # those rows: no mail event and no to-overseer read. Its receipts are read
    # for the drained batch alone, since the loop's batches land there.
    alone = side == "local" and home not in roots
    readers = mailbox_readers(bash, listed)
    if alone:
        # Its to-lane read takes owner rows alone, so it never replaces a
        # listed root's full read of a shared mailbox, nor takes its cursors.
        readers += mailbox_readers(bash, [(home, None)])
    previous = dict(checks) if checks is not None else {}
    if checks is not None:
        checks.clear()
    for root, common, reader in readers:
        if reader != root:
            continue
        boxes = ("to-lane",) if alone and root == home else ("to-lane", "to-overseer")
        key = str(root)
        home_read = side == "local" and root == home
        mark, unmarked = (marks or {}).get(key), None
        check = None
        if checks is not None and isinstance(common, Path):
            # Sample before reading so an append during acquisition wakes the next poll.
            check = MailCheck(common, boxes, mailbox_stamp(common), mark,
                              tuple(batches) if home_read else (), None)
            last = previous.get(root)
            if (last is not None and check.stamp is not None and check == last._replace(due=None)
                    and (last.due is None or now < last.due)):
                checks[root] = last
                continue
        prior = state.get(key, {})
        if isinstance(common, Path) and len(boxes) > 1:
            prior = mailbox_cursor(state, key, str(common), side == "local" and root == home)
        next_root = json.loads(json.dumps(prior))
        # finalize_mail_pass lists this pass's own sends afresh.
        next_root.pop("own_sends", None)
        cause = None
        root_events, root_delivered = [], []
        root_owner_asks = False
        deadlines = []
        try:
            if not isinstance(common, Path):
                raise common
            for box in boxes:
                before = prior.get(box, {})
                filename = common / "tmp/lane-mail/overseer" / (box + ".jsonl")
                size_read = run(["wc", "-c", str(filename)])
                size = int(size_read.stdout.split()[0]) if size_read.returncode == 0 else None
                last_id = before.get("last_id")
                saved_count = before.get("count")
                legacy = "last_id" not in before and type(saved_count) is int
                after = before.get("last_line", 0) if last_id else 0
                if legacy:
                    after = saved_count
                # Include the saved position in the same logical snapshot as
                # new mail. A restore or compaction can leave that line absent.
                read_after = max(0, after - 1)
                (count, first), envelopes = mailbox_events(bash, root, box, read_after)
                boundary = after > 0 and bool(envelopes) and envelopes[0]["line"] == after
                anchor_changed = last_id and after and (not boundary or envelopes[0].get("id") != last_id)
                # A private or compacted tail can hide the legacy boundary.
                # Find a public ID without lowering the first pass's delivery floor.
                if (legacy and read_after and not envelopes) or anchor_changed:
                    boundary = False
                    (count, first), envelopes = mailbox_events(bash, root, box)
                # Mail can arrive after the size sample. An owed mark also
                # needs the first id from this snapshot's header.
                if (last_id and boundary and len(envelopes) == 1 and count == saved_count
                        and size is not None and size == before.get("size")
                        and (box != "to-overseer" or mark is None)):
                    continue
                # Private rows and compaction gaps count toward the mark.
                # Only a public envelope can anchor the next acquisition.
                last = envelopes[-1] if envelopes else {}
                next_root[box] = {"count": count, "size": size, "first": first,
                                  "last_id": last.get("id"), "last_line": last.get("line", 0)}
                if legacy:
                    envelopes = [row for row in envelopes if row["line"] > after]
                elif boundary:
                    envelopes = envelopes[1:]
                root_owner_asks = root_owner_asks or owner_ask_read(box, count, before.get("count", 0), envelopes)
                for envelope in envelopes:
                    peer_ref = None
                    if box == "to-lane":
                        if home_read:
                            if owner_row(envelope):
                                root_delivered.append({"id": envelope["id"], "at": envelope["at"]})
                            continue
                        if envelope.get("kind") != "answer":
                            continue
                        if envelope.get("mail_class") == "peer":
                            peer_ref = envelope.get("re") or ""
                        metadata = "%s %s re %s" % tuple(line_value(value, True) for value in
                            (envelope["id"], envelope["kind"], envelope.get("re", "")))
                    else:
                        # The home's own box holds what it sent the owner: its
                        # session already knows that text. The read above still
                        # moves the count a drained batch marks for the relay.
                        if envelope.get("to") != "owner" or home_read:
                            continue
                        metadata = "%s %s to=owner ref=%s options=%s recommend=%s deadline=%s" % tuple(line_value(value, True) for value in (
                            envelope["id"], envelope["kind"], envelope.get("ref") or "",
                            ",".join(envelope.get("options") or []), envelope.get("recommend") or "", envelope.get("deadline") or ""))
                    text = line_value(envelope.get("text", ""), limit=4000)
                    block = event("mail", repo=root.name, file=box) + metadata + "\n" + text + "\n"
                    root_events.append((root, block, peer_ref, envelope.get("delivery_id") if box == "to-lane" else None))
            if len(boxes) == 1:
                # An unlisted home's to-overseer holds Jarvis's own asks. It is
                # read for the change record alone: no event, and a position
                # apart from the cursor a listed read of that box takes.
                seen = prior.get("owner_asks_count", 0)
                (count, _), envelopes = mailbox_events(bash, root, "to-overseer", seen)
                root_owner_asks = root_owner_asks or owner_ask_read("to-overseer", count, seen, envelopes)
                next_root["owner_asks_count"] = count
            if len(boxes) > 1 or home_read:
                after = (next_root.get("to-overseer", {}).get("count", 0) if len(boxes) > 1
                         else prior.get("receipts_after", 0))
                receipts = checked([bash, lane_mail(), "drain", "--item", "overseer", "--after", str(after),
                                    "--check-unseen", "--receipts"], root, operation="mailbox-receipts").split("\n")
                _, cursor_read, lane_count, listed = mailbox_receipts(receipts)
                if cursor_read is None:
                    raise Failure("mailbox-read", "protocol", "receipts-missed", "receipts-missed")
                if len(boxes) == 1:
                    # An unlisted home has no outbound events position.
                    header = mailbox_header(receipts[0])
                    if header is None:
                        raise Failure("mailbox-read", "protocol", "drain-header-unread", "drain-header-unread")
                    next_root["receipts_after"] = header[0]
                else:
                    next_root.pop("receipts_after", None)
                unread = [row for row in listed if row[2] is not None and row[0] > cursor_read]
                if home_read:
                    lines = {row[1]: row[0] for row in listed}
                    drained = [batch for batch in batches if lines.get(batch, cursor_read + 1) <= cursor_read]
                    if drained:
                        next_root["drained"] = drained[-1]
                    else:
                        next_root.pop("drained", None)
                if home_read and len(boxes) > 1:
                    # Only the home inbox's receipts say whether owner mail was read.
                    unread_events = []
                    owned, due = owner_unread(bash, root, cursor_read, lane_count, now,
                                              prior.get("owner_unread", []), unread_events)
                    if due is not None:
                        deadlines.append(due)
                    # Page admission binds the shared mailbox; batch origins
                    # and acquisition cursors still belong to this home.
                    root_events.extend((common, block) for block in unread_events)
                    if owned:
                        next_root["owner_unread"] = owned
                    else:
                        next_root.pop("owner_unread", None)
                if len(boxes) > 1 and unread and now - int(unread[0][2]) >= 900:
                    oldest = unread[0][1]
                    if prior.get("unread") != oldest:
                        root_events.append((root, event("overseer-unread", repo=root.name, unread=len(unread),
                                                       oldest=oldest, age=str((now-int(unread[0][2]))//60) + "min")))
                    next_root["unread"] = oldest
                else:
                    next_root.pop("unread", None)
                    if len(boxes) > 1 and unread:
                        deadlines.append(int(unread[0][2]) + 900)
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            cause = failure("root-read", error).record
        if not cause and mark is not None and len(boxes) > 1 and mark_holds(mark, next_root.get("to-overseer", {})):
            # The reads stand whatever the mark does: a failed mark stays owed
            # and reports once, as a failed read does, never holding back mail.
            try:
                mailbox_mark(bash, root, mark[0])
                next_root["seen"] = mark
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                unmarked = failure("mailbox-mark", error).record
                if not isinstance(prior.get("cause"), dict) or prior["cause"].get("key") != unmarked["key"]:
                    events.append(MailCandidate(key, event("root-unreachable", repo=root.name, cause=unmarked["detail"]), key, None))
        if cause:
            if not isinstance(prior.get("cause"), dict) or prior["cause"].get("key") != cause["key"]:
                events.append(MailCandidate(key, event("root-unreachable", repo=root.name, cause=cause["detail"]), key, None))
                next_root = dict(prior, cause=cause)
            else:
                next_root = prior
            # A failed root read commits neither of its box cursors.
        else:
            if unmarked is None:
                next_root.pop("cause", None)
            else:
                next_root["cause"] = unmarked
            events.extend(MailCandidate(key, block, str(binding), *rest) for binding, block, *rest in root_events)
            owner_asks = owner_asks or root_owner_asks
            if delivered is not None:
                delivered.extend(root_delivered)
            if check is not None and unmarked is None:
                checks[root] = check._replace(due=min(deadlines, default=None))
        state[key] = next_root
    # A root whose mailbox another root reads has no read outcome of its
    # own: its record takes the reader's outcome from this pass, so no field
    # goes stale while the other root reads.
    for root, _, reader in readers:
        if reader != root:
            read = state[str(reader)]
            record = {"cause": read["cause"]} if "cause" in read else {}
            if record or str(root) in state:
                state[str(root)] = record
    return state, events, owner_asks


def finalize_mail_pass(bash, home, side, states_and_events, cursor):
    """The pass output, judged in home, where the session's own-send records live, for an SSH destination too.

    A to-lane answer whose delivery id names a record is the session's own
    text: its candidate emits no event, and its root's record lists the key
    as `own_sends`. cursor is the committed record this pass read from, so
    the answers its `own_sends` name are passed for good and their records spent.
    """
    state, candidates, owner_asks = states_and_events
    # A record left behind names a delivery id no other reply carries, so a
    # failed removal suppresses nothing new.
    # Only keys own_send matched name a record: a cursor holds data, never a path.
    for record in cursor.values():
        for spent in record.get("own_sends", []):
            if isinstance(spent, str) and OWN_SEND_KEY.fullmatch(spent):
                with suppress(OSError):
                    (home / OWN_SENDS / spent).unlink()
    mail = []
    for row in candidates:
        if own_send(home, row.delivery_id):
            state[row.root].setdefault("own_sends", []).append(row.delivery_id)
        else:
            mail.append(row)
    # A committed ask can arrive while any root is being acquired. Use its
    # sender-side record only after every candidate and position is known.
    peer_asks = mailbox_peer_asks(bash, home) if any(row.peer_ref is not None for row in mail) else set()
    events = [(row.root, row.block, row.binding)
              for row in mail if row.peer_ref is None or row.peer_ref in peer_asks]
    return pass_output(side, state, events, owner_asks)


def mail_pass(bash, home, side, cursor, delivered=None, satellite=False, marks=None, batches=(), *, checks=None):
    candidates = mail_candidates(bash, home, side, cursor, delivered, satellite, marks, batches, checks=checks)
    return finalize_mail_pass(bash, home, side, candidates, cursor)


def remote_mail_pass(bash, home, destination, cursor, marks, remote_home=None, *, checks=None):
    args = ["--side", destination.key, "--cursor", json.dumps(cursor), "--marks", json.dumps(marks), "--mail-candidates"]
    if remote_home is not None:
        args.extend(["--home", remote_home])
    result = run(host_args(destination, "bash -s"), data=remote_watch_command(args, checks=checks))
    if result.returncode:
        raise child_failure("host-pass", result)
    try:
        payload = json.loads(result.stdout)
        if checks is None:
            state, rows, owner_asks = payload
        else:
            state, rows, owner_asks, next_checks = payload
            if not isinstance(next_checks, dict):
                raise ValueError("expected mailbox checks")
        if not isinstance(state, dict) or not isinstance(rows, list) or not isinstance(owner_asks, bool):
            raise ValueError("expected mailbox positions, candidates and the owner-ask change")
        candidates = [MailCandidate(*row) for row in rows]
        # own_sends is the main home's bookkeeping, which finalize_mail_pass
        # writes from keys it matched here; a host supplies none of it.
        for record in state.values():
            record.pop("own_sends", None)
    except (AttributeError, TypeError, ValueError) as error:
        raise Failure("host-pass", "protocol", "mail-candidates-unread", error) from error
    output = finalize_mail_pass(bash, home, destination.key, (state, candidates, owner_asks), cursor)
    if checks is not None:
        checks.clear()
        checks.update(next_checks)
    return output


def decode_log(data, offset):
    """One LF decoder for committed pass bytes and consumer blocks.

    The append lock makes a producer footer and its events one snapshot.
    Origins come only from that footer; old and consumer bytes stay unknown.
    """
    blocks, records = [], []
    opened = None
    position = offset
    for part in data.split(b"\n")[:-1]:
        boundary = part.startswith((b"EVENT ", b"cursor:"))
        if boundary and opened is not None:
            blocks.append([opened, position])
            opened = None
        if part.startswith(b"EVENT "):
            opened = position
        if part.startswith(b"cursor: "):
            record = json.loads(part[8:])
            records.append((position + len(part) + 1, record))
            start = position - record.get("event_bytes", 0)
            origins = {(start+a, start+b): [record["side"], root]
                       for a, b, root in record.get("origins", []) if root is not None}
            for span in reversed(blocks):
                if span[0] < start:
                    break
                origin = origins.get(tuple(span[:2]))
                if origin is not None:
                    span.append(origin)
        position += len(part) + 1
    return blocks, opened if opened is not None else position, records


def complete_blocks(data, offset):
    blocks, end, _ = decode_log(data, offset)
    return blocks, end


def forward_ready(settings, key, at):
    """Notify the existing log reader of an external forward's successful delivery.

    A scheduler cursor carries identity and time only. It creates no event
    block, mailbox send or independent watcher.
    """
    directory = Path(os.path.expanduser(settings["JARVIS_LOG_DIR"]))
    directory.mkdir(parents=True, exist_ok=True)
    with (directory / "events.log").open("ab") as out:
        fcntl.flock(out, fcntl.LOCK_EX)
        out.write(pass_output("forward-ready", {"key": key, "at": at}, []).encode())
        out.flush()
        os.fsync(out.fileno())


class Watch:
    def __init__(self, home, bash, settings, initial_passes=None):
        self.home, self.bash, self.settings = home, bash, settings
        self.forward_ready_due = None
        self.directory = Path(os.path.expanduser(settings["JARVIS_LOG_DIR"]))
        self.directory.mkdir(parents=True, exist_ok=True)
        self.log = self.directory / "events.log"
        self.path = self.directory / "batch.json"
        self.destinations = destinations(settings)
        seeds = self.initial_cursors(initial_passes) if initial_passes is not None else None
        self.state = json.loads(self.path.read_text()) if self.path.exists() else {
            "generation": uuid.uuid4().hex, "offset": 0, "spans": [], "due": None, "pending": None}
        self._saved = json.loads(json.dumps(self.state)) if self.path.exists() else None
        # Recovery must precede migration saves and decoding a possibly overwritten log.
        if "reclaim" in self.state:
            with self.log.open("r+b") as source:
                fcntl.flock(source, fcntl.LOCK_EX)
                self.recover_reclaim(source)
        if seeds is not None:
            # Include the whole vector in the first save, even the legacy binding save.
            self.state["cursors"] = seeds
        if not self.state.get("legacy_control_host") and settings.get("JARVIS_CONTROL_HOST"):
            # Old host cursors contain no alias. Keep the original setting
            # through this first upgrade; the frozen binding owns old tails.
            self.state["legacy_control_host"] = settings["JARVIS_CONTROL_HOST"]
            self.save()
        if not self.path.exists():
            self.save()
        self.cursors = self.state.get("cursors", {})
        self.state["cursors"] = self.cursors
        legacy = self.destination_key("host")
        if legacy != "host":
            if "host" in self.cursors:
                self.cursors[legacy] = self.cursors.pop("host")
            if "host_failure" in self.state:
                self.state[legacy + "_failure"] = self.state.pop("host_failure")
            failures = self.state.get("presence_failures", {})
            if "host" in failures:
                failures[legacy] = failures.pop("host")
                if "host" in failures[legacy]:
                    failures[legacy][legacy] = failures[legacy].pop("host")
            self.state["spans"] = [self.canonical_span(span) for span in self.state["spans"]]
        if self.log.exists():
            with self.log.open("rb") as source:
                fcntl.flock(source, fcntl.LOCK_SH)
                self.ingest(source)
        self.save()
        self.next_presence = {}
        self.presence_pending = {}
        self.next_unanswered = 0
        self.unanswered_pending = None
        self.unanswered_inputs = None
        self.unanswered_rows = None
        self.next_coverage = 0
        self.archive_directories = {}
        self.archive_files = ()
        self.report_pending = None
        self.next_report = 0
        self.report_sources = None
        # When the last report-due read started and the inputs sampled before it.
        self.report_held = None
        self.wall_window = None
        self.relay_pending = None
        self.next_relay = 0
        self.satellite = role(settings).kind != "main"
        # Only the main serves owner asks, so only its watch records their changes.
        self.owner_asks_changed = None
        if not self.satellite:
            from home import home_state
            self.owner_asks_changed = home_state(str(home)) / OWNER_ASKS_CHANGED
        # A change whose record write failed stays owed to the next pass that stands.
        self.owner_asks_owed = False
        self.forward_pending = None
        self.forward_inherited = False
        self.next_forward = 0
        # The mailbox send waits FORWARD_EVERY_SECS while no session is
        # registered to read it; a restarted loop tries at once.
        self.next_send = 0
        self.outcomes = {}
        self.mail_pending = {}
        self.next_host_mail = {}
        self.host_mail_checks = {}
        self.local_mail_checks = {}
        self.local_mail_scan = None
        self.next_local_mail = 0
        # ("read" or "succession", future): one wall pass at a time, so a
        # succession in flight is never read for again.
        self.wall_pending = None
        self.next_wall = 0
        self.wall_reading = None
        self.stopped_wall = None
        # ("read" or "restart", future): the exited controller's status read
        # or its restart, one at a time, so a restart in flight is never judged.
        self.exited_pending = None

    def initial_cursors(self, paths):
        # Explicit adoption cannot enter ordinary migration or log recovery.
        for path in (self.path, self.log):
            if path.exists():
                raise Failure("initial-pass", "refusal", "state-exists", str(path))
        seeds = {}
        for path in paths:
            try:
                data = Path(path).read_bytes()
                _, _, records = decode_log(data, 0)
                if len(records) != 1 or records[0][0] != len(data):
                    raise ValueError("complete single pass required")
                record = records[0][1]
                if record.get("event_bytes") != data.rfind(b"\ncursor: ") + 1 or not isinstance(record.get("roots"), dict):
                    raise ValueError("public pass footer required")
                side, roots = record["side"], record["roots"]
                if not isinstance(side, str):
                    raise ValueError("destination key required")
                if not all(isinstance(root, dict) for root in roots.values()):
                    raise ValueError("root record required")
            except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError) as error:
                raise Failure("initial-pass", "refusal", "pass-unread", "%s: %s" % (path, error)) from error
            if side not in {target.key for target in self.destinations}:
                raise Failure("initial-pass", "refusal", "destination-unknown", "%s: %s" % (path, side))
            if side in seeds:
                raise Failure("initial-pass", "refusal", "destination-repeated", "%s: %s" % (path, side))
            if any("cause" in root for root in roots.values()):
                raise Failure("initial-pass", "refusal", "root-failed", str(path))
            seeds[side] = roots
        return seeds

    def destination_key(self, side):
        host = self.state.get("legacy_control_host")
        return "ssh:" + host if side == "host" and host else side

    def destination(self, side):
        key = self.destination_key(side)
        return next(target for target in self.destinations if target.key == key)

    def canonical_span(self, span):
        if len(span) == 3:
            return [*span[:2], [self.destination_key(span[2][0]), span[2][1]]]
        return span

    def save(self):
        if self.state != self._saved:
            atomic_json(self.path, self.state)
            self._saved = json.loads(json.dumps(self.state))

    def ingest(self, source):
        offset = self.state["offset"]
        checkpoint = self.state.get("cursor_offset", 0)
        start = min(offset, checkpoint) if self.state["pending"] is None else checkpoint
        source.seek(start)
        spans, end, records = decode_log(source.read(), start)
        if self.state["pending"] is None:
            self.state["spans"].extend(self.canonical_span(span) for span in spans if span[0] >= offset)
            self.state["offset"] = end
        for at, record in records:
            if at > checkpoint:
                self.cursors[self.destination_key(record["side"])] = record["roots"]
                if record["side"] == "forward-ready":
                    due = record["roots"]["at"] + 5
                    self.forward_ready_due = due if self.forward_ready_due is None else min(self.forward_ready_due, due)
                self.state["cursor_offset"] = at
        self.state["cursor_offset"] = max(self.state.get("cursor_offset", 0), end)

    def commit_reclaim(self, cut):
        self.state["log_base"] = self.state.get("log_base", 0) + cut
        for field in ("offset", "cursor_offset"):
            self.state[field] -= cut
        self.state["spans"] = [[span[0] - cut, span[1] - cut, *span[2:]]
                               for span in self.state["spans"]]
        del self.state["reclaim"]
        self.save()

    def recover_reclaim(self, source):
        transaction = self.state["reclaim"]
        end = transaction["end"]
        source.seek(end)
        marked = source.read(1) == b"\x00"
        phase = transaction["phase"]
        # A restarted process can see unsynced log changes in page cache.
        # Synchronize before retiring their recovery record in either branch.
        if phase == "ready" and not marked:
            # Truncate removed the marker. Never overwrite subsequent consumer appends.
            os.fsync(source.fileno())
            self.commit_reclaim(transaction["cut"])
            return
        if phase == "ready":
            source.seek(transaction["cut"])
            source.write(base64.b64decode(transaction["suffix"]))
            source.flush()
        elif phase != "prepared":
            raise RuntimeError("reclaim-phase-invalid: " + str(phase))
        os.fsync(source.fileno())
        # The undo image restores old coordinates. The owner-only marker is
        # below both checkpoints and outside every live event span.
        self.state["offset"] = self.state["cursor_offset"] = end + int(marked)
        del self.state["reclaim"]
        self.save()

    def reclaim(self):
        if self.state["pending"] is not None or not self.log.exists():
            return
        # Keep the inode: a consumer may have opened it before waiting for this lock.
        with self.log.open("r+b") as source:
            fcntl.flock(source, fcntl.LOCK_EX)
            self.ingest(source)
            self.save()
            end = source.seek(0, os.SEEK_END)
            # Open blocks and non-LF fragments pin all bytes until their real boundary.
            if self.state["offset"] != end or self.state.get("cursor_offset", 0) != end:
                return
            cut = min((span[0] for span in self.state["spans"]), default=end)
            # Each pass copies the retained suffix. Waiting until the retired
            # prefix is at least that large keeps a backlog drain linear.
            if not cut or end - cut > cut:
                return
            source.seek(cut)
            suffix = source.read()
            # Consumer appends need not sync; persist the snapshot before preparing undo.
            os.fsync(source.fileno())
            self.state["reclaim"] = {"phase": "prepared", "cut": cut, "end": end,
                                     "suffix": base64.b64encode(suffix).decode()}
            self.save()
            # Supported producers escape NUL. Its position distinguishes an
            # interrupted overwrite from a completed cut followed by appends.
            source.seek(end)
            source.write(b"\x00")
            source.flush()
            os.fsync(source.fileno())
            self.state["reclaim"]["phase"] = "ready"
            self.save()
            source.seek(0)
            source.write(suffix)
            source.flush()
            os.fsync(source.fileno())
            source.truncate(len(suffix))
            os.fsync(source.fileno())
            self.commit_reclaim(cut)

    def append(self, output):
        data = output.encode()
        _, _, records = decode_log(data, 0)
        if not records or records[-1][0] != len(data):
            raise RuntimeError("pass-incomplete")
        record = records[-1][1]
        if data.startswith(b"cursor: ") and self.cursors.get(record["side"]) == record["roots"]:
            return
        with self.log.open("a+b") as out:
            fcntl.flock(out, fcntl.LOCK_EX)
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
            self.ingest(out)
        self.save()

    def batch(self, now):
        if self.log.exists():
            with self.log.open("rb") as source:
                fcntl.flock(source, fcntl.LOCK_SH)
                self.ingest(source)
        if self.state["pending"] is None:
            end = self.state["offset"]
            def block(span, header=False):
                with self.log.open("rb") as source:
                    source.seek(span[0])
                    return source.readline(span[1]-span[0]) if header else source.read(span[1]-span[0])
            eligible = [span for span in self.state["spans"] if not block(span, True).startswith(b"EVENT timeout")]
            self.state["spans"] = eligible
            if not eligible:
                self.state["due"] = None
                self.save()
                self.reclaim()
                return
            if self.state["due"] is None:
                self.state["due"] = now + int(self.settings["JARVIS_WAKE_SETTLE_SECS"])
            if now < self.state["due"]:
                self.save()
                return
            owner = ["local", str(self.home.resolve())]
            ordered = sorted(eligible, key=lambda span: len(span) < 3 or span[2] != owner)
            selected, retained, body, forwarded = [], [], b"", []
            full = False
            for span in ordered:
                size = span[1] - span[0]
                if not full and len(body) + size <= CAP:
                    selected.append(span)
                    text = block(span)
                    body += text
                    row = forwarded_row(text)
                    if row is not None:
                        forwarded.append(row)
                else:
                    full = True
                    retained.append(span)
            if not selected:
                raise RuntimeError("event-too-large limit=61440")
            base = self.state.get("log_base", 0)
            logical = [[span[0] + base, span[1] + base, *span[2:]] for span in selected]
            identity = json.dumps([self.state["generation"], logical]).encode()
            # The to-overseer [count, first] each destination's latest pass
            # read: every event of those passes is in this batch or an earlier
            # one, unless a retained span still holds one of that mailbox's.
            # A span's root names the mailbox it read through that root's
            # record; a root that reads no mailbox now, its reader handed to
            # another root, names none, so its side records no count.
            counts = {}
            for side in {target.key for target in self.destinations} & set(self.cursors):
                roots = self.cursors[side]
                held = {roots.get(span[2][1], {}).get("mailbox") for span in retained
                        if len(span) > 2 and span[2][0] == side}
                if None not in held:
                    counts[side] = {root: [record["to-overseer"]["count"], record["to-overseer"].get("first")]
                                    for root, record in roots.items()
                                    if "to-overseer" in record and record.get("mailbox") not in held}
            self.state["pending"] = {"key": BATCH_KEY + hashlib.sha256(identity).hexdigest(),
                                     "body": body.decode(), "retained": retained, "end": end, "counts": counts,
                                     "forwarded": forwarded}
            # Selection is durable before the mailbox append. A retry uses
            # these bytes even if the event log gained complete new blocks.
            self.save()
        if now < self.next_send:
            return
        pending = self.state["pending"]
        with tempfile.NamedTemporaryFile(mode="w", dir=self.directory) as payload:
            payload.write(pending["body"])
            payload.flush()
            try:
                # The rows' kinds ride the envelope, so the overseer's hook
                # judges the batch without reading its text.
                forwarded = pending.get("forwarded") or []
                result = run([self.bash, lane_mail(), "send", "--item", "overseer",
                              "--directive", "--file", payload.name, "--delivery-id", pending["key"],
                              *(["--forwarded", json.dumps(forwarded)] if forwarded else [])], self.home)
                receipt = send_receipt(result, pending["key"])
                error = None if receipt else child_failure("mailbox-send", result)
            except (OSError, RuntimeError, subprocess.SubprocessError) as raised:
                error = failure("mailbox-send", raised)
        if error is not None:
            self.reported("send", tuple(error.record["key"]), "send=pending " + error.record["detail"])
            if error.record["key"][1:] == ["refusal", "overseer-absent"]:
                self.next_send = now + FORWARD_EVERY_SECS
            return
        self.outcomes.pop("send", None)
        if "counts" in pending:
            self.state["marks"] = [*self.state.get("marks", []), {"id": receipt[0], "counts": pending["counts"]}]
        self.state.update(spans=[self.canonical_span(span) for span in pending["retained"]], pending=None, due=None)
        self.save()
        self.reclaim()
        print("watch-loop: batch=" + pending["key"] + " id=" + receipt[0] + " inbox=overseer", flush=True)

    def live(self, now=None):
        """Whether the recorded controller wrote a heartbeat in the last LIVE_SECS."""
        try:
            result = run([self.bash, LIB / "jarvis-env.sh", "live", self.home])
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
            return False
        if result.returncode:
            error = child_failure("presence-live", result)
            # A status read the runtime refuses denies renewal without a
            # report: the wall check is the one that reports it.
            if (error.record["key"][1:] == ["refusal", "dependency"]
                    and not error.record["detail"].startswith(RUNTIME_REFUSED + " ")):
                raise error
            return False
        try:
            at = datetime.datetime.fromisoformat(result.stdout.strip().replace("Z", "+00:00")).timestamp()
            if now is None:
                now = epoch()
            return 0 <= now - at < LIVE_SECS
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
            return False

    def wall(self):
        """The recorded controller's wall: session, pane, account, kind and
        the verdict's fields, whose `stop` names the stop's kind. Where a
        Codex or Copilot record leaves the turn undecided, the pane's judged
        screen adds its `pane` state and any stop it draws. Copilot's terminal
        policy failure also takes precedence over a native provider stop.
        Kind is None for a session its rows do not read walled; None
        with a record that binds no controller; StoppedWall for a freshly
        confirmed stop; NO_CONTROLLER when no controller needs a status
        read; Failure when evidence could not be read."""
        try:
            command = [self.bash, LIB / "jarvis-env.sh"]
            record = Path(checked([*command, "fleet-record", self.home], operation="controller-wall").rstrip("\n"))
            stamp = file_stamp(record)
            prior, self.wall_reading = self.wall_reading, None
            if stamp is None:
                return NO_CONTROLLER
            stopped = self.stopped_wall
            if stopped is not None and (record, stamp) == (stopped.fleet, stopped.fleet_stamp):
                try:
                    if file_stamp(stopped.session) == stopped.session_stamp:
                        return NO_CONTROLLER
                except OSError:
                    pass  # The status command owns read errors on this record.
            if prior is not None:
                old_record, old_stamp, bound, evidence, screen, reading = prior
                # agent-runtime resolves the session-file and judges the
                # pane, and orch judges its rows. Use their last resolved
                # inputs to skip startup when the process and evidence agree.
                if (record == old_record and stamp == old_stamp and same_controller(bound["controller"])
                        and all(file_stamp(path) == sampled for path, sampled in evidence)
                        and (screen is None or self.pane_screen(bound) == screen)):
                    self.wall_reading = prior
                    return self.wake_unread(record, bound, reading)
            if fleet_is_unstarted(record):
                return NO_CONTROLLER
            result = run([*command, "wall", self.home, record], operation="controller-wall")
            if result.returncode:
                error = child_failure("controller-wall", result)
                return error if error.record["key"][1:] == ["refusal", "dependency"] else None
            bound = json.loads(result.stdout)
            if bound.get("stopped") is True:
                # The wall probe only sees the fleet record. The status
                # owner also reads its private record for new Start/Stop
                # requests and failures. Sample it before asking for status.
                try:
                    session = Path(checked([*command, "session-record", self.home],
                                           operation="controller-wall").rstrip("\n"))
                    return StoppedWall(record, stamp, session, file_stamp(session))
                except (OSError, Failure, subprocess.SubprocessError):
                    return None  # No reusable evidence. Read status as usual.
            file, harness = bound["rows"], []
            recorded = bound["harness"] in SESSION_RECORDED
            if recorded:
                # The account is that harness's home, as orch's overseer watch reads it.
                home = bound["account"] or bound["home"]
                if not home or not bound["cwd"]:
                    raise Failure("controller-wall", "record", "home-unknown", "harness=" + bound["harness"])
                found = json.loads(checked([agent_runtime(), "session-file", "--harness", bound["harness"],
                                            "--home", home, "--cwd", bound["cwd"], "--id", bound["session"]],
                                           operation="controller-wall"))["result"]
                if found["reading"] == "unreadable":
                    raise Failure("controller-wall", "record", "unreadable", found["cause"])
                if found["reading"] == "gone":
                    # No turn has been written: none failed.
                    reading = bound["session"], bound["pane"], bound["account"], None, found
                    return self.wake_unread(record, bound, reading)
                file, harness = found["file"], ["--harness", bound["harness"]]
            rows_path, screen = Path(file), None
            paths = [rows_path]
            if bound["harness"] == "copilot":
                # agent-runtime session-file resolves workspace.yaml, but
                # session.rs::last_failure reads its sibling. The first
                # turn creates it without modifying the workspace file.
                paths.append(rows_path.with_name("events.jsonl"))
            evidence = tuple((path, file_stamp(path)) for path in paths)
            verdict = run([self.bash, orch_runtime(), "watch", "wall", "--file", file, *harness],
                          operation="controller-wall")
            if verdict.returncode:
                raise child_failure("controller-wall", verdict)
            rows = json.loads(verdict.stdout)["result"]
            if rows["reading"] == "unreadable":
                raise Failure("controller-wall", "rows", "unreadable", rows["cause"])
            walled = rows["reading"] == "live" and rows["verdict"] == "walled"
            if walled and rows["kind"] == "auth":
                rows["controller"] = bound["controller"]
            if recorded and rows["reading"] == "live" and rows["verdict"] == "live":
                stop = rows.get("stop")
                if stop is None:
                    screen = self.pane_screen(bound)
                    rows = dict(rows, **self.pane_turn(bound, screen))
                elif stop == "provider" and bound["harness"] == "copilot":
                    # Copilot reports a terminal policy failure as a query
                    # error too. An unread pane leaves the native route to
                    # its own no-paste check; only a positive verdict diverts it.
                    try:
                        pane = self.pane_turn(bound, self.pane_screen(bound))
                    except Failure:
                        pass
                    else:
                        if pane.get("stop") == "managed-policy-failed":
                            rows = dict(rows, **pane)
            reading = bound["session"], bound["pane"], bound["account"], rows["kind"] if walled else None, rows
            if rows.get("verdict") == "wedged" or (rows.get("verdict") in (None, "live") and rows.get("stop") is None):
                self.wall_reading = record, stamp, bound, evidence, screen, reading
            return self.wake_unread(record, bound, reading)
        except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
            return failure("controller-wall", error)

    def wake_unread(self, record, bound, reading):
        # Mail can arrive without changing the pane or its rows. Ask even
        # on cached readings; orch judges unread mail and confirms the wake.
        rows = reading[4]
        if (rows.get("verdict") not in (None, "live", "unsupported") or rows.get("stop") is not None
                or rows.get("pane") not in (None, "idle")):
            return reading
        try:
            result = checked([self.bash, orch_runtime(), "watch", "wake", "--controller-record", record,
                              "--pane", bound["pane"], "--session-id", bound["session"],
                              "--mail-program", lane_mail()],
                             self.home, operation="controller-wake",
                             env={**os.environ, "ORCH_AGENT_RUNTIME": str(agent_runtime())})
            for line in json.loads(result)["result"]["events"]:
                print("watch-loop: " + line, flush=True)
            wake_failure = None
        except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
            cause = error.__cause__
            if isinstance(cause, subprocess.TimeoutExpired):
                stderr = cause.stderr
                if isinstance(stderr, bytes):
                    stderr = stderr.decode(errors="replace")
                if any(line.startswith("orch-runtime: setup-building ") for line in (stderr or "").splitlines()):
                    # Setup outlives the wake command. This pass cannot judge the wake.
                    return reading
            wake_failure = failure("controller-wake", error).record
        return (*reading[:4], dict(rows, wake_failure=wake_failure))

    def pane_screen(self, bound):
        if not bound.get("socket"):
            raise Failure("controller-wall", "pane", "socket-unknown", "harness=" + bound["harness"])
        return checked(["tmux", "-S", bound["socket"], "capture-pane", "-p", "-N", "-t", bound["pane"].split(" ")[1]],
                       operation="controller-wall")

    def pane_turn(self, bound, screen):
        """BOUND's pane as agent-runtime's `judge` reads its screen: its
        `pane` state, and `stop` provider for an idle turn the provider
        stopped, which a Codex or Copilot record need not hold, as with
        Codex's capacity refusal. An idle pane with no stop is a turn that
        returned. `judge` judges a capture the caller takes, and no live verb
        names that turn."""
        judged = json.loads(checked([agent_runtime(), "judge", "--screen", "/dev/stdin", "--harness", bound["harness"]],
                                    data=screen, operation="controller-wall"))["result"]
        if judged["state"] == "managed-policy-failed":
            return {"pane": judged["state"], "stop": judged["state"], "controller": bound["controller"]}
        drawn = {"stop": "provider", "turn": judged["turn"]} if judged["state"] == "idle" and judged.get("turn") else {}
        return {"pane": judged["state"], **drawn}

    def accept_wall(self, reading, now):
        """One wall reading judged at NOW: the wall kind a succession starts for, or None.

        The notice the last succession owes goes first, and a new wall waits
        for it. A wall is one episode of one controller, its session in its
        pane: a resumed session is another controller, and the episode ends
        once the controller in control reads unwalled, so a refused succession
        whose predecessor recovers in place is told of again when next walled."""
        if isinstance(reading, Failure):
            self.failed_pass("wall", reading.record)
            return None
        self.state.pop("wall_failure", None)
        memory = self.state.get("wall")
        session, pane, account, kind, rows = reading or (None, None, None, None, {})
        if (memory is not None and "row_at" not in memory and memory["kind"] == kind == "usage"
                and session == memory["session"] and pane == memory["pane"]
                and (rows.get("at") is None or rows["at"] <= memory["at"])):
            if memory["outcome"] is not None:
                memory["legacy_notice"] = {"text": legacy_wall_notice(memory), "reported": memory["noticed"]}
            memory.update(row_at=rows.get("at"), window=rows.get("window"), reset=rows.get("reset"),
                          outcome=None, noticed=False)
            self.save()
        if memory is not None and "row_at" in memory:
            same = (kind == "usage" and (session, pane, rows.get("at")) ==
                    (memory["session"], memory["pane"], memory["row_at"]))
            if not same and reading is not None and memory["outcome"] is None:
                memory["outcome"] = (replaced(account) if session != memory["session"] else
                                     "The watch no longer reads that stop.")
                self.save()
            self.notify(memory, now)
            if same:
                return kind if memory["outcome"] is None else None
            if reading is None or not memory["noticed"]:
                return None
            del self.state["wall"]
            memory = None
        if memory is not None and not memory["noticed"]:
            if memory["outcome"] is None and reading is not None:
                # The loop that started the succession ended before its answer,
                # as one under the predecessor's harness does once the
                # predecessor ends: another session in control is its proof. A
                # successor is always a new session; the walled one resumed in
                # another pane replaced nothing.
                memory["outcome"] = (replaced(reading[2]) if reading[0] != memory["session"] else
                                     "The replacement's outcome was not read; jarvis-session status shows it.")
            if memory["outcome"] is not None:
                self.notify(memory, now)
        if memory is not None and memory["noticed"] and reading is not None and kind is None:
            del self.state["wall"]
            memory = None
        same = memory is not None and (session, pane) == (memory["session"], memory["pane"]) and kind != "usage"
        if same and kind == memory["kind"] == "auth" and memory.get("controller"):
            # The same pane number and native session can be reused after
            # a manual resume. Keep their server and launch facts attached.
            keys = ("server_start", "generation", "harness_pid", "harness_start", "account")
            current = rows.get("controller") or {}
            same = all(current.get(key) == memory["controller"].get(key) for key in keys)
        if kind is None or memory is not None and (same or not memory["noticed"]):
            self.save()
            return None
        memory = {"session": session, "pane": pane, "account": account, "kind": kind, "at": now,
                  "outcome": None, "noticed": False}
        if kind == "usage":
            memory.update(row_at=rows.get("at"), window=rows.get("window"), reset=rows.get("reset"))
        else:
            memory["controller"] = rows.get("controller")
            restart = self.state.get("exited")
            if restart is not None and restart.get("controller") is None:
                # A status read in parallel with succession may first see
                # the replacement already ended.
                restart["controller"] = restart_identity(memory["controller"])
        self.state["wall"] = memory
        self.save()
        if kind == "usage":
            self.notify(memory, now)
        return kind

    def accept_wedged(self, reading, now):
        if reading is None or isinstance(reading, Failure):
            return
        session, pane, account, _, rows = reading
        controller = [session, pane]
        previous = self.state.get("wedged")
        # A live reading can be an open turn in the same full session.
        if controller == previous:
            return
        if rows.get("verdict") != "wedged":
            if previous is not None:
                del self.state["wedged"]
                self.save()
            return
        self.state["wedged"] = controller
        # Persist the notice with its identity so mailbox failure cannot hold a wall's recovery.
        account = account or "its default account"
        text = (f"Jarvis session {session} in pane {pane} on {account} cannot continue "
                f"(read at {wall_time(now)}). The context window is full.")
        self.owner_notice(text, "wedged-notice", now, defer=True)

    def session(self, operation, verb, *args, auth_wall=None):
        """jarvis-session's answer to VERB, its last stdout line, or a Failure."""
        try:
            env = os.environ.copy()
            env.pop("KENDEX_JARVIS_AUTH_CONTROLLER", None)
            if auth_wall is not None:
                env["KENDEX_JARVIS_AUTH_CONTROLLER"] = json.dumps(auth_wall)
            # The session command bounds each wait it makes, the hand-over's too.
            result = run([self.bash, LIB.parent / "jarvis-session", verb, "--home", self.home, *args],
                         self.home, operation=operation, timeout=None, env=env)
            lines = result.stdout.splitlines()
            if not lines:
                raise child_failure(operation, result)
            answer = json.loads(lines[-1])
            if not isinstance(answer, dict):
                raise ValueError("answer-unread")
            notices = answer.pop("account_notices", [])
            if isinstance(notices, list) and all(isinstance(line, str) for line in notices):
                for line in notices:
                    print(line, file=sys.stderr)
            return answer
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return failure(operation, error)

    def succeed(self, usage, auth_wall=None):
        """jarvis-session succeed away from the walled account: its answer, or a Failure.

        Either wall kind is the account's own, so the successor leaves it."""
        return self.session("succeed", "succeed", "--account-walled", *usage, auth_wall=auth_wall)

    def provider_stop(self, reading):
        """The `succeed --provider-stop` arguments READING asks for, or None.

        agent-runtime's decision holds the policy: the watch asks it on each
        check that reads the provider stop, and keeps only the episode the
        last answer named, passed back so the decision ages it. The episode
        is one controller's, and stands only on its provider stop, or while
        the pane of a record that left the turn undecided is not idle, as
        while a resumed turn runs. Any other reading ends it: another stop's
        kind, a decided verdict that names none, or a turn that returned.
        The episode's end clears the failure it reported, so the next one
        reports its own."""
        if reading is None or isinstance(reading, Failure):
            return None
        session, pane, _, _, rows = reading
        memory = self.state.get("provider")
        stop = rows.get("stop")
        stands = stop == "provider" or stop is None and rows.get("pane") not in (None, "idle")
        ends_episode = memory is not None and (not stands or (memory["session"], memory["pane"]) != (session, pane))
        report = self.state.get("provider-recovery_failure")
        clears_report = report is not None and (not stands or report.get("controller") != [session, pane])
        if ends_episode:
            del self.state["provider"]
            memory = None
        if clears_report:
            del self.state["provider-recovery_failure"]
        if ends_episode or clears_report:
            self.save()
        if stop != "provider":
            return None
        episode = ["--since", str(memory["since"]), "--last", str(memory["last"])] if memory else []
        return ["--provider-stop", session, pane, *episode]

    def recover_provider(self, args):
        """jarvis-session's answer to the provider stop ARGS name, or a Failure."""
        return self.session("provider-recovery", "succeed", *args)

    def accept_provider(self, answer, args):
        """The provider stop's answer: the episode it names is kept for the
        next ask; a recovery that failed, or a resume whose walk could not
        judge another provider, reports once per refusal key in this
        controller's episode and is asked again. Resumed, unconfirmed or
        moved answers without a walk refusal clear the report. The end of
        the episode or a reading of another controller clears it too."""
        controller = args[1:3]
        if isinstance(answer, Failure) or answer.get("state") not in ("running", "handing-over"):
            self.failed_pass("provider-recovery", answer.record if isinstance(answer, Failure) else Failure(
                "provider-recovery", "succeed", answer.get("reason"), answer.get("detail") or "").record,
                controller=controller)
            return
        if answer.get("provider_walk"):
            detail = answer.get("detail") or answer["provider_walk"]
            self.failed_pass("provider-recovery", Failure(
                "provider-recovery", "walk", answer["provider_walk"],
                "The session resumes and cannot move to another provider: " + detail + ".").record,
                controller=controller)
        elif answer.get("provider_recovery") in ("resumed", "unconfirmed", "moved"):
            self.state.pop("provider-recovery_failure", None)
        if answer.get("episode"):
            self.state["provider"] = {"session": args[1], "pane": args[2], **answer["episode"]}
        self.save()

    def exited(self):
        """The home's controller as jarvis-session status answers it, or a Failure."""
        return self.session("controller-status", "status", "--mark-unread")

    def restart(self, memory):
        """The exited controller started again by MEMORY's route: Start's
        resume of its recorded harness and account, or succeed away from it."""
        if memory["route"] == "succeed":
            return self.session("restart", "succeed", "--exited")
        account = ["--account", memory["account"]] if memory["account"] else []
        return self.session("restart", "start", "--harness", memory["harness"], *account,
                            "--mode", "resume", "--origin", "manual", "--keep-brief")

    def accept_exited(self, answer, now):
        """One status reading at NOW: the episode whose restart starts now, or None.

        A controller whose process is gone, with no stop asked, reads
        stopped and ended; one whose last Start failed reads the failure that
        Start stored. Its exit is one episode: one resume, one succeed
        where that resume is refused, and one owner notice of the outcome.
        A restart that runs holds the episode for LIVE_SECS after it ran: an
        exit read inside that window, its success notice sent or still owed,
        ends it as failed, with one notice of that outcome and no restart, so
        a controller that exits on every resume is not restarted in a loop.
        A failed one ends once a controller runs again.

        The episode is the restarted controller's. A running status or a
        bound auth wall supplies its identity. An asked Stop, or a reading
        of another controller, ends the episode once its notice is sent, so
        an exit of a controller the owner started is its own."""
        if isinstance(answer, Failure):
            self.failed_pass("exited", answer.record)
            return None
        if answer.get("unread"):
            # Status could not make this read: its state and reason name why,
            # and say nothing of the controller.
            self.failed_pass("exited", Failure("controller-status", "refusal", answer.get("reason"),
                                               answer.get("detail") or answer.get("reason")).record)
            return None
        self.state.pop("exited_failure", None)
        reading, controller = (answer.get("state"), answer.get("reason")), answer.get("controller")
        identity = restart_identity(controller)
        wall = self.state.get("wall")
        auth_exit = (reading == ("stopped", "ended") and wall is not None and wall["kind"] == "auth"
                     and controller and controller.get("auth") is not None
                     and controller["auth"] == wall.get("controller"))
        memory = self.state.get("exited")
        if memory is not None and memory.get("controller") is None and (
                auth_exit or memory.get("ran") and reading[0] == "running"):
            memory["controller"] = identity
            self.save()
        if memory is not None and (reading == ("stopped", "stopped")
                                   or memory.get("controller") is not None and memory["controller"] != identity):
            if memory["outcome"] is not None and not memory["noticed"]:
                self.tell_exited(memory, now)
                if not memory["noticed"]:
                    return None
            del self.state["exited"]
            self.save()
            memory = None
        if memory is not None and memory.get("ran") and memory["noticed"] and now - memory["ran_at"] >= LIVE_SECS:
            # The restart outlived its window: a later exit is another one.
            del self.state["exited"]
            self.save()
            memory = None
        if not answer.get("harness"):
            # Every recorded controller names its harness: this read names none.
            return None
        if memory is None:
            if auth_exit or reading not in DOWN_READINGS:
                return None
            # A stored Start failure is one more way down, recovered by the same route.
            stored = None if reading == ("stopped", "ended") else (reading[1] + " (" + (answer.get("detail") or "")[:200] + ")")
            memory = {"at": now, "harness": answer["harness"], "account": answer.get("account"), "failure": stored,
                      "route": "resume", "refused": [], "outcome": None, "noticed": False}
            self.state["exited"] = memory
            self.save()
            return memory
        if memory.get("ran") and reading in DOWN_READINGS:
            # The owner's one notice names this outcome, never a success
            # still owed from before it.
            if auth_exit and memory["noticed"] and not any(
                    entry["id"] == memory.get("notice_id") for entry in self.state.get("held_notices", [])):
                del self.state["exited"]
                self.save()
                return None
            memory.update(ran=False, noticed=False, outcome=(
                "It started again on " + (answer.get("account") or "its default account")
                + ", then exited again (read at " + wall_time(now) + "), so it is not started again."))
            self.save()
            self.tell_exited(memory, now)
            return None
        if memory["noticed"]:
            if not memory.get("ran") and reading[0] == "running":
                del self.state["exited"]
                self.save()
            return None
        if memory["outcome"] is not None:
            self.tell_exited(memory, now)
            return None
        if auth_exit:
            return None
        return self.accept_restart(answer, now)

    def accept_restart(self, answer, now):
        """The restart's answer, or a later reading of it: the episode whose
        succeed starts now where its resume was refused, or None."""
        memory = self.state["exited"]
        if isinstance(answer, Failure):
            state, reason, detail = "failed", answer.record["key"][2], answer.record["detail"]
        else:
            state, reason, detail = answer.get("state"), answer.get("reason"), answer.get("detail") or ""
        if state in ("starting", "handing-over", "stopping"):
            return None
        if state == "running":
            memory["ran"], memory["ran_at"] = True, now
            if memory.get("controller") is None:
                memory["controller"] = restart_identity(answer.get("controller"))
            memory["outcome"] = ("It started again on " + (answer.get("account") or "its default account")
                                 + " (" + str(reason) + ").")
        else:
            memory["refused"].append(memory["route"] + " " + str(reason))
            if memory["route"] == "resume":
                memory["route"] = "succeed"
                self.save()
                return memory
            memory["outcome"] = ("It did not start again: " + "; ".join(memory["refused"])
                                 + (" (" + detail[:200] + ")" if detail else "") + ".")
        self.save()
        self.tell_exited(memory, now)
        return None

    def tell_exited(self, memory, now):
        """The owner's one notice of an exited controller: its harness, its
        account, the time it was read, the Start failure its record held and
        the restart's outcome."""
        down = "failed to start, " + memory["failure"] if memory.get("failure") else "exited"
        text = ("Jarvis on " + (memory["account"] or "its default account") + " (" + memory["harness"]
                + ") " + down + " (read at " + wall_time(memory["at"]) + "). " + memory["outcome"])
        try:
            # A failed restart's outcome takes the place of its success notice still held.
            memory["notice_id"] = self.owner_notice(text, "exited-notice", now, replaces=memory.get("notice_id"))
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            self.failed_pass("exited-notice", failure("exited-notice", error).record)
            return
        memory["noticed"] = True
        self.state.pop("exited-notice_failure", None)
        self.save()

    def waking(self, now):
        """Whether NOW is outside the owner's quiet hours, as orch's report
        policy judges ORCH_REPORT_QUIET_HOURS in ORCH_OWNER_TIME_ZONE. An
        unread answer reports once and reads False: a notice goes only on a
        reading that it may, and stays held until one."""
        try:
            answer = json.loads(checked([self.bash, orch_runtime(), "report", "quiet", "--at", str(int(now))],
                                        self.home, operation="owner-quiet"))["result"]["quiet"]
            if not isinstance(answer, bool):
                raise ValueError("quiet-unread")
        except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
            self.failed_pass("owner-quiet", failure("owner-quiet", error).record)
            return False
        self.state.pop("owner-quiet_failure", None)
        return not answer

    def owner_notice(self, text, operation, now, ref=None, replaces=None, *, defer=False):
        """The receipt id of the owner notice TEXT in REF's thread: lane-mail's,
        or a held one while the owner's quiet hours cover NOW or an earlier
        notice is still held. The episode counts a held notice as sent, so
        holding it holds no recovery; release sends it after the hours. TEXT
        takes the place of the held notice REPLACES while it is still held.
        DEFER saves a notice before attempting any mailbox send."""
        held = self.state.get("held_notices", [])
        superseded = next((entry for entry in held if entry["id"] == replaces), None)
        if superseded is not None:
            superseded["text"] = text
            self.save()
            return superseded["id"]
        if not held and not defer and self.waking(now):
            return self.send_notice(text, operation, ref)
        entry = next((entry for entry in held if entry["id"] == ref), None)
        if entry is not None:
            # An outcome joins its held stop: the owner reads one notice of what happened.
            entry["text"] += "\n" + text
        else:
            entry = {"id": "held-" + uuid.uuid4().hex, "text": text, "ref": ref, "operation": operation}
            self.state["held_notices"] = held + [entry]
        self.save()
        return entry["id"]

    def release(self, now):
        """The held owner notices, sent in order once a check reads the quiet
        hours over. A failed send stays held, and the notices after it wait."""
        held = self.state.get("held_notices")
        if not held or not self.waking(now):
            return
        while held:
            entry = held[0]
            try:
                receipt = self.send_notice(entry["text"], entry["operation"], entry["ref"])
            except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                self.failed_pass(entry["operation"], failure(entry["operation"], error).record)
                return
            held.pop(0)
            self.state.pop(entry["operation"] + "_failure", None)
            wall = self.state.get("wall")
            if wall is not None and wall.get("notice_id") == entry["id"]:
                # The wall's outcome follows in the thread of the notice that landed.
                wall["notice_id"] = receipt
            self.save()

    def send_notice(self, text, operation, ref=None):
        """lane-mail's receipt id for the owner notice TEXT in REF's thread,
        sent with no thread where the mailbox no longer holds REF."""
        # A handover refusal describes the attempt. A held notice can outlive the controller.
        kept = " Jarvis keeps running."
        if operation == "wall-notice" and text.endswith(kept):
            text = text[:-len(kept)]
        result = self.mail_notice(text, operation, ref)
        if ref and result.returncode and child_failure(operation, result).record["key"][1:] == ["refusal", "ref-unknown"]:
            result = self.mail_notice(text, operation)
        receipt = notice_receipt(result)
        if not receipt:
            raise child_failure(operation, result)
        return receipt[1]

    def mail_notice(self, text, operation, ref=None):
        """lane-mail's answer to the owner notice TEXT, in REF's thread."""
        with tempfile.NamedTemporaryFile(mode="w", dir=self.directory) as payload:
            payload.write(text + "\n")
            payload.flush()
            return run([self.bash, lane_mail(), "notice", "--item", "overseer", "--to", "owner", "--file", payload.name,
                        *(["--ref", ref] if ref else [])], self.home, operation=operation)

    def accept_succession(self, answer, requested, now):
        memory = self.state["wall"]
        if "row_at" in memory:
            recovery = answer.get("wall_recovery") if not isinstance(answer, Failure) else None
            state = answer.get("state") if not isinstance(answer, Failure) else None
            if requested and not isinstance(answer, Failure) and recovery not in ("unconfirmed", "pending"):
                memory.pop("resume_requested", None)
            if state not in ("running", "handing-over"):
                self.failed_pass("wall-recovery", answer.record if isinstance(answer, Failure) else
                                 Failure("wall-recovery", "succeed", answer.get("reason"), answer.get("detail") or "").record)
                self.save()
                return
            self.state.pop("wall-recovery_failure", None)
            if recovery == "unconfirmed" and "wall_resume" in answer:
                memory["resume"] = answer["wall_resume"]
            elif recovery == "confirmed":
                memory["outcome"] = "The session resumed after the reset."
            if recovery is not None or state == "handing-over":
                self.save()
                if recovery == "confirmed":
                    self.notify(memory, now)
                return
        if isinstance(answer, Failure):
            memory["outcome"] = "No replacement started: " + answer.record["detail"][:200] + "."
        elif answer.get("state") == "running":
            memory["outcome"] = replaced(answer.get("account"))
        elif answer.get("state") == "handing-over":
            memory["outcome"] = "A replacement Jarvis is starting."
        else:
            memory["outcome"] = ("No replacement started (" + str(answer.get("reason")) + ")"
                                 + (": " + str(answer["detail"]) if answer.get("detail") else "."))
        self.save()
        self.notify(memory, now)

    def notify(self, memory, now):
        """The owner's one notice of a wall: its session, its time, its cause, its
        account and the succession's outcome.

        The session and the time make each episode's text its own, so the
        mailbox's refusal of that same text is the receipt of the notice that
        landed, as after a stop before this save."""
        legacy = memory.get("legacy_notice")
        if legacy is not None:
            try:
                _, rows = mailbox_events(self.bash, self.home, "to-overseer")
            except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
                self.failed_pass("wall-notice", failure("wall-notice", error).record)
                return
            receipt = next((row["id"] for row in rows
                            if row.get("kind") == "notice" and row.get("to") == "owner"
                            and row.get("from") == "overseer" and not row.get("ref")
                            and row.get("text") == legacy["text"]), None)
            del memory["legacy_notice"]
            if receipt:
                memory["notice_id"] = receipt
            elif legacy["reported"]:
                memory["notice_missing"] = True
            self.save()
        if memory["noticed"]:
            return
        at = wall_time(memory["at"])
        account = memory["account"] or "its default account"
        session = "Jarvis session " + memory["session"]
        ref = None if memory.get("notice_missing") else memory.get("notice_id")
        usage = "row_at" in memory
        outcome_notice = usage and (ref is not None or memory.get("notice_missing"))
        if outcome_notice:
            if memory["outcome"] is None:
                return
            text = session + " (stop read at " + at + "): " + memory["outcome"]
        elif usage:
            window = memory["window"] or "usage"
            reset = "resets at " + wall_time(memory["reset"]) if memory["reset"] is not None else "reset time unknown"
            text = session + f" hit its {window} limit on {account} (read at {at}, {reset})."
        else:
            text = legacy_wall_notice(memory)
        try:
            receipt = self.owner_notice(text, "wall-notice", now, ref)
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            self.failed_pass("wall-notice", failure("wall-notice", error).record)
            return
        if usage and not outcome_notice:
            memory["notice_id"] = receipt
        else:
            memory["noticed"] = True
        self.state.pop("wall-notice_failure", None)
        self.save()

    def presence(self, side):
        try:
            if not self.live():
                return [(None, "skipped", None)]
            try:
                return self._presence(side)
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                if not permission_after_failure(self.live, error):
                    return [(None, "skipped", None)]
                raise
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return [(None, "failed", failure("presence-" + side, error).record)]

    def _presence(self, side):
        destination = self.destination(side)
        permitted = self.live
        if destination.host is None:
            return presence_roots(permitted)
        # Each host operation requests current local permission. The host
        # supplies the touch timestamp before its final permission request.
        with tempfile.TemporaryFile(mode="w+") as errors, \
                watch_child(host_args(destination, "bash -s"), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=errors, text=True, bufsize=1) as process:
            try:
                process.stdin.write(remote_watch_command(["--presence"]))
                process.stdin.flush()
                with selectors.DefaultSelector() as selector:
                    selector.register(process.stdout, selectors.EVENT_READ)
                    while True:
                        if not selector.select(60):
                            raise subprocess.TimeoutExpired(process.args, 60)
                        line = process.stdout.readline()
                        if not line:
                            break
                        message = json.loads(line)
                        if message["kind"] == "permission":
                            process.stdin.write("renew\n" if permitted() else "skip\n")
                            process.stdin.flush()
                        else:
                            results = message["results"]
                            process.stdin.close()
                            status = process.wait(timeout=60)
                            if status == 0:
                                return results
                            break
                errors.seek(0)
                raise child_failure("host-presence", subprocess.CompletedProcess(process.args, process.wait(timeout=60), "", errors.read()))
            finally:
                if not process.stdin.closed:
                    process.stdin.close()
                process.stdout.close()
                if process.poll() is None:
                    process.kill()
                process.wait()

    def acquire(self, now, side="local", *, checks=None):
        """One destination's pass, accepted independently by the loop thread."""
        destination = self.destination(side)
        try:
            delivered = []
            if destination.host is None:
                output = mail_pass(self.bash, self.home, side, self.cursors.get(side, {}), delivered, self.satellite,
                                   self.state.get("owed", {}).get(side, {}), [mark["id"] for mark in self.state.get("marks", [])],
                                   checks=checks)
            else:
                output = remote_mail_pass(self.bash, self.home, destination, self.cursors.get(destination.key, {}),
                                          self.state.get("owed", {}).get(destination.key, {}), checks=checks)
            return [(side, output, None, delivered)]
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            if checks is not None:
                checks.clear()
            return [(side, None, failure("host-pass" if destination.host else "local-pass", error).record, [])]

    def find_report_sources(self):
        """The ReportSources each owner names now, or None, which holds no read."""
        packages = LIB.parents[2]
        try:
            builds, *files = checked(
                [self.bash, "-c", '. "$1" && . "$2" && agent_runtime_cache && kendex_load_project_env "$3" private -- && '
                 'kendex_user_settings_file user && printf "%s\\n" "$3/$private" "$user"', "report-sources",
                 packages / "agent-runtime/scripts/lib/key.sh", packages / "mailbox/scripts/lib/kendex-env.sh",
                 self.home], self.home).splitlines()
            files += [self.home / "kendex.settings.toml", self.home / ".kendex/settings.toml"]
            record = checked([self.bash, LIB / "jarvis-env.sh", "session-record", self.home]).rstrip("\n")
            named = json.loads(checked([self.bash, orch_runtime(), "state", "progress-report-path"], self.home))
            minutes = config(self.bash, self.home)["ORCH_REPORT_EVERY_MINUTES"]
            return ReportSources(Path(builds, "bin"), tuple(Path(file) for file in files if file), Path(record),
                                 Path(named["result"]["path"]).parent, int(minutes or 0) * 60)
        except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError):
            return None

    def report_inputs(self):
        """The inputs of a report-due answer and the times it can change with none of them changed.

        Orch counts the cadence from the session's start or from a report the
        owner received. It alone judges which, so a period from each one is a
        time to ask. The last time is the repeat accept_report owes."""
        sources, check = self.report_sources, self.local_mail_checks.get(self.home)
        if sources is None or check is None:
            return None, ()
        try:
            packages = LIB.parents[2]
            programs = (packages / name for name in ("jarvis/scripts", "mailbox/scripts", "orch/scripts", "orch/runtime",
                                                     "agent-runtime/scripts", "agent-runtime/runtime"))
            reports = sorted(sources.reports.iterdir())
            files = (*(path for folder in (*programs, sources.builds) for path in sorted(folder.rglob("*"))),
                     *sources.settings, sources.record, check.common / "tmp/lane-mail/overseer/to-overseer.jsonl",
                     sources.reports, *reports)
            stamps = tuple((path, file_stamp(path)) for path in files)
            begins = [json.loads(sources.record.read_text())["report_started_at"],
                      *(int(path.stat().st_mtime) for path in reports)]
            times = [begin + sources.period for begin in begins]
        except (OSError, ValueError, KeyError, TypeError):
            return None, ()
        repeat = int(self.settings.get("ORCH_REPORT_EVERY_MINUTES") or 0) * 60
        return (sources, stamps), (*times, self.cursors.get("report", {}).get("posted", 0) + repeat)

    def ask_report(self, now):
        """Whether the report-due read starts at NOW: an input changed or is unread, a time came, or a window opened."""
        inputs, times = self.report_inputs()
        if self.report_held is not None and inputs is not None:
            at, held = self.report_held
            if (inputs == held and at <= now and now // FULL_READ_SECS == at // FULL_READ_SECS
                    and not any(at < due <= now for due in times)):
                return False
        self.report_held = now, inputs
        return True

    def report(self):
        try:
            result = checked([self.bash, LIB.parent / "jarvis-session", "report-due", "--home", self.home],
                             self.home, operation="report-due")
            # After the read: a failed one, asked again on each pass, adds no program.
            self.report_sources = self.find_report_sources()
            if not result:
                return None
            result = "EVENT " + result
            report_key(result)
            return result
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return failure("report-due", error)

    def accept_report(self, result):
        if isinstance(result, Failure):
            self.report_held = None
            self.failed_pass("report", result.record)
        else:
            self.state.pop("report_failure", None)
            # Retain the emitted event's identity in the existing pass cursor,
            # so restart reads only the uncheckpointed tail, never a due row.
            if result and (report_key(result) != (held := self.cursors.get("report", {})).get("event") or 0 < int(self.settings.get("ORCH_REPORT_EVERY_MINUTES") or 0) * 60 <= epoch() - held.get("posted", 0)):
                self.append(pass_output("report", {"event": report_key(result), "posted": epoch()}, [(None, result)]))

    def relay_status(self):
        try:
            output = checked([self.bash, LIB.parents[2] / "slack/scripts/slack", "listen",
                              "--status", "--root", self.home], self.home, operation="relay-status")
            # Slack's public state owns freshness and the reconnect bound.
            match = re.fullmatch(re.escape("slack: slack-relay=" + str(self.home.resolve())) +
                                 r" state=(ok|failing|stale|never)(?: [^\n]*)?\n", output)
            if not match:
                raise Failure("relay-status", "protocol", "status-unread", output)
            return match[1], output.rstrip("\n")
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return failure("relay-status", error)

    def accept_relay(self, result):
        prior = self.cursors.get("relay", {})
        state = dict(prior)
        blocks = []
        if isinstance(result, Failure):
            if prior.get("unavailable") != result.record["key"]:
                blocks.append((None, event("relay-unavailable", home=self.home, cause=result.record["detail"])))
            state["unavailable"] = result.record["key"]
        else:
            current, detail = result
            previous = prior.get("state")
            if current != "ok" and (previous is None or previous == "ok"):
                blocks.append((None, event("relay-down", home=self.home, state=current, detail=detail)))
            elif current == "ok" and previous is not None and previous != "ok":
                blocks.append((None, event("relay-up", home=self.home, state=current)))
            state = {"state": current}
        # The log footer checkpoints transitions even across an interrupted
        # state write; an unreadable status never replaces the last reading.
        self.append(pass_output("relay", state, blocks))

    def forward(self):
        try:
            command = [self.bash, LIB.parent / "jarvis-session"]
            output = checked([*command, "forward-drain", "--collection", "--home", self.home],
                             self.home, operation="forward-drain")
            # Status shares the forwarding owners state location and lifecycle.
            # This local read starts no remote call or independent polling task.
            status = json.loads(checked([*command, "status", "--main", "--home", self.home],
                                        self.home, operation="forward-status"))
            requests = status.get("requests")
            if not isinstance(requests, list) or not all(isinstance(row, dict) for row in requests):
                raise Failure("forward-status", "protocol", "status-unread", "requests")
            interval = FORWARD_EVERY_SECS
            now = time.time()
            for row in requests:
                if row.get("state") not in ("delivered", "read"):
                    continue
                try:
                    age = now - instant(row.get("delivered_at")).timestamp()
                except (TypeError, ValueError):
                    # An unproved delivery time leaves the regular answer check due.
                    continue
                if age >= 0:
                    interval = min(interval, max(5, age / 20))
            return output, interval, (status.get("reachable"), status.get("cause"), status.get("checked_at"))
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return failure("forward-drain", error)

    def accept_forward(self, result):
        if isinstance(result, Failure):
            self.failed_pass("forward", result.record)
            return
        self.state.pop("forward_failure", None)
        blocks = [block for block in re.split(r"(?m)^(?=EVENT )", result) if block]
        if not all(block.startswith("EVENT ") and block.endswith("\n") for block in blocks):
            self.failed_pass("forward", Failure("forward-drain", "protocol", "output-unread", result[:200]).record)
            return
        headers = [block.split("\n", 1)[0] for block in blocks]
        # The drain prints every open block on each run; the pass cursor keeps
        # the headers already appended, so a restart appends none twice.
        emitted = set(self.cursors.get("forward", {}).get("emitted", []))
        self.append(pass_output("forward", {"emitted": headers},
                                [(None, block) for block, header in zip(blocks, headers) if header not in emitted]))
        self.save()

    def reported(self, name, outcome, line):
        """One stderr line per change of NAME's outcome, so the unit's journal shows each."""
        if outcome != self.outcomes.get(name):
            self.outcomes[name] = outcome
            print("watch-loop: " + line, file=sys.stderr, flush=True)

    def collected(self, result):
        if isinstance(result, Failure):
            outcome = ("failed", *result.record["key"])
            line = "forward=failed cause=" + line_value(result.record["detail"], True, 200)
        else:
            reachable, cause, at = result
            outcome = (reachable, cause)
            line = "forward=" + ("unchecked" if reachable is None else "reachable" if reachable else "unreachable")
            line += "".join(" %s=%s" % pair for pair in (("cause", cause), ("checked_at", at)) if pair[1])
        self.reported("forward", outcome, line)

    def publish_owner_asks(self):
        """Rewrite the change record a console follows, with no ask content."""
        try:
            from home import replace
            self.owner_asks_changed.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            replace(self.owner_asks_changed, "at=%d revision=%s\n" % (epoch(), uuid.uuid4().hex))
        except OSError as error:
            # Consoles keep their timed reads, so a failed write costs only latency.
            self.reported("owner-asks-changed", str(error),
                          "owner-asks-changed=unwritten cause=" + line_value(error, True, 200))
            return
        self.owner_asks_owed = False
        self.outcomes.pop("owner-asks-changed", None)

    def accept(self, outputs):
        for side, output, failure, delivered in outputs:
            if failure is not None:
                self.failed_pass(side, failure)
            else:
                if delivered:
                    # A delivered owner row waits for coverage. It is saved
                    # before the pass cursor moves past it, so a restart
                    # rereads it rather than losing it; ids merge once.
                    waiting = self.state.setdefault("unanswered", {"reported": [], "failed": False}) \
                        .setdefault("pending", [])
                    known = {row["id"] for row in waiting}
                    waiting.extend(row for row in delivered if row["id"] not in known)
                    self.save()
                if self.owner_asks_changed is not None:
                    # Before the cursor moves past the change: a pass that
                    # stops between the two reads it again and rewrites.
                    _, _, records = decode_log(output.encode(), 0)
                    self.owner_asks_owed = self.owner_asks_owed or bool(records and records[-1][1].get("owner_asks"))
                    if self.owner_asks_owed:
                        self.publish_owner_asks()
                self.append(output)
                self.state.pop(side + "_failure", None)
                self.settle(side)
                self.save()

    def settle(self, side):
        """Owe each destination the counts of every batch the home's drain passed; retire each count a pass saved.

        Directives land in send order, so the drain cursor passing one passed
        every earlier one. The pass threads read marks and owed, so both are
        replaced, never changed in place.
        """
        roots = self.cursors.get(side, {})
        owed = {target: dict(counts) for target, counts in self.state.get("owed", {}).items()}
        marks = self.state.get("marks", [])
        ids = [mark["id"] for mark in marks]
        drained = roots.get(str(self.home), {}).get("drained") if side == "local" else None
        if drained in ids:
            through = ids.index(drained) + 1
            for mark in marks[:through]:
                for target, counts in mark["counts"].items():
                    owed.setdefault(target, {}).update(counts)
            self.state["marks"] = marks[through:]
        # A count retires once its pass saved it, once its root reads no
        # mailbox, or once a restore or replacement left its file.
        saved = owed.get(side, {})
        for root in [root for root, mark in saved.items() if roots.get(root, {}).get("seen") == mark
                     or "mailbox" not in roots.get(root, {})
                     or not mark_holds(mark, roots[root].get("to-overseer", {}))]:
            del saved[root]
        self.state["owed"] = {target: counts for target, counts in owed.items() if counts}

    def tick(self, now, outputs):
        self.accept(outputs)
        self.batch(now)

    def unanswered(self, waiting):
        """One owner-unanswered check of the waiting rows.

        Returns (waiting, rows, now, None), or (waiting, None, None, failure record).
        """
        try:
            # The window starts at the oldest waiting row, so a waiting row the
            # helper does not list is covered, never outside its window.
            output = checked([self.bash, LIB.parent / "owner-unanswered", "--root", self.home,
                              "--since", min(row["at"] for row in waiting), "--older", "0"],
                             self.home, operation="owner-unanswered")
            return waiting, [json.loads(line) for line in output.split("\n") if line], epoch(), None
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            return waiting, None, None, failure("owner-unanswered", error).record

    def accept_unanswered(self, waiting, rows, now, cause):
        # A reminder for the session, never a page: owner-unread alone says mail is unread.
        memory = self.state.setdefault("unanswered", {"reported": [], "failed": False})
        blocks = []
        if cause is not None:
            # Unread coverage covers nothing: every waiting row stays.
            if not memory["failed"]:
                blocks.append(event("owner-unanswered-failed", cause=cause["detail"]))
            memory["failed"] = True
        else:
            checked_ids = {row["id"] for row in waiting}
            listed = {row["id"] for row in rows}
            # With a period, an open voice request is reminded each period
            # from its arrival; every other row once, at OWNER_WAIT_SECS.
            period = int(self.settings["JARVIS_VOICE_REMIND_SECS"])
            voiced = {row["id"] for row in rows if period and voice_request(row)}
            reminded = memory.get("reminded", {})
            due = [row for row in rows if row["id"] in checked_ids
                   and now - instant(row["at"]).timestamp() >= (period if row["id"] in voiced else OWNER_WAIT_SECS)]
            owed = [row for row in due if (now - reminded.get(row["id"], 0) >= period if row["id"] in voiced
                                           else row["id"] not in memory.get("reported", []))]
            blocks.extend(event("owner-unanswered", id=row["id"], at=row["at"], kind=row["kind"]) +
                          line_value(row.get("text", ""), limit=4000) + "\n"
                          for row in owed)
            # A checked row the helper no longer lists is covered; a row
            # delivered during the check waits for the next one. Only rows
            # old enough to remind are remembered as reported.
            self.state["unanswered"] = {
                "pending": [row for row in memory.get("pending", [])
                            if row["id"] not in checked_ids or row["id"] in listed],
                "reported": [row["id"] for row in due],
                "reminded": {row["id"]: now if row in owed else reminded[row["id"]]
                             for row in due if row["id"] in voiced},
                "failed": False}
        if blocks:
            self.append(pass_output("local", self.cursors.get("local", {}),
                                    [(str(self.home), block) for block in blocks]))
        self.save()

    def archive_coverage_stamp(self):
        # owner-unanswered selects and reads the progress records. Stamping
        # known paths keeps that scan off the idle reminder cadence. A Git
        # restore can change a nested directory, and progress-log can edit
        # a file in place, without updating the archive index.
        held = self.archive_directories
        if not held or any(file_stamp(path) != stamp for path, stamp in held.items()):
            pending = [self.home / "state/archive"]
            directories, files = {}, []
            while pending:
                directory = pending.pop()
                # Sample before listing so a later write wakes the next read.
                directories[directory] = file_stamp(directory)
                if directories[directory] is None:
                    continue
                with os.scandir(directory) as entries:
                    for entry in entries:
                        if entry.is_dir(follow_symlinks=False):
                            pending.append(Path(entry.path))
                        else:
                            files.append(Path(entry.path))
            self.archive_directories, self.archive_files = directories, tuple(files)
        return self.archive_directories, tuple(file_stamp(path) for path in self.archive_files)

    def owner_coverage_inputs(self, waiting):
        check = self.local_mail_checks.get(self.home)
        common = check.common if check is not None else self.home
        box = common / "tmp/lane-mail/overseer"
        try:
            return (tuple(row["id"] for row in waiting), file_stamp(box / "to-lane.jsonl"),
                    file_stamp(box / "to-overseer.jsonl"), file_stamp(self.home / "state/handoff.md"),
                    self.archive_coverage_stamp())
        except OSError:
            return None

    def _poll(self, passes, pending, now, *, closing=False):
        relay = self.relay_pending
        if relay is not None and relay.done():
            self.accept_relay(relay.result())
            self.relay_pending = None
        if not closing and self.relay_pending is None and now >= self.next_relay:
            self.next_relay = now + 30
            self.relay_pending = passes.submit(self.relay_status)
        work = self.unanswered_pending
        if work is not None and work.done():
            checked_waiting, rows, read_at, cause = work.result()
            self.accept_unanswered(checked_waiting, rows, read_at, cause)
            self.unanswered_rows = rows
            if rows is not None and self.unanswered_inputs is not None:
                # Retiring covered rows is part of this check. A delivery
                # during it still changes the set the next poll sees.
                listed = {row["id"] for row in rows}
                ids, *files = self.unanswered_inputs
                self.unanswered_inputs = (tuple(identity for identity in ids if identity in listed), *files)
            self.unanswered_pending = None
        # Only a delivered owner row that no check has found covered starts a check.
        waiting = self.state.get("unanswered", {}).get("pending", [])
        if not closing and self.unanswered_pending is None and waiting and now >= self.next_unanswered:
            self.next_unanswered = now + min(UNANSWERED_EVERY_SECS,
                                             int(self.settings["JARVIS_VOICE_REMIND_SECS"]) or UNANSWERED_EVERY_SECS)
            inputs = self.owner_coverage_inputs(waiting)
            if (self.unanswered_rows is not None and inputs is not None
                    and inputs == self.unanswered_inputs and now < self.next_coverage):
                self.accept_unanswered(waiting, self.unanswered_rows, now, None)
            else:
                self.next_coverage = now + UNANSWERED_EVERY_SECS
                self.unanswered_inputs = inputs
                self.unanswered_pending = passes.submit(self.unanswered, list(waiting))
        wall = self.wall_pending
        if wall is not None and wall[1].done():
            self.wall_pending = None
            if wall[0] == "succession":
                self.accept_succession(wall[1].result(), wall[2], now)
            elif wall[0] == "provider":
                self.accept_provider(wall[1].result(), wall[2])
            elif wall[0] == "policy":
                answer = wall[1].result()
                if isinstance(answer, Failure):
                    self.failed_pass("policy-recovery", answer.record, controller=wall[2])
                elif answer.get("state") not in ("running", "handing-over"):
                    cause = Failure("policy-recovery", "succeed", answer.get("reason"), answer.get("detail") or "")
                    self.failed_pass("policy-recovery", cause.record, controller=wall[2])
            elif not closing:
                reading = wall[1].result()
                recorded = reading is not NO_CONTROLLER
                stopped = reading if isinstance(reading, StoppedWall) else None
                if not recorded or stopped is not None:
                    reading = None
                if reading is not None and not isinstance(reading, Failure) and "wake_failure" in reading[4]:
                    wake_failure = reading[4]["wake_failure"]
                    if wake_failure is not None:
                        self.failed_pass("wake", wake_failure)
                    elif self.state.pop("wake_failure", None) is not None:
                        self.save()
                self.accept_wedged(reading, now)
                # A wall read that binds no live controller, or an exit's
                # episode still open, reads the recorded one's status. A
                # wall read whose status read was refused, or found no
                # package that read needs, already reported this pass's
                # controller status failure: the exit read would report it again.
                unread = isinstance(reading, Failure) and reading.record["key"][1:] == ["refusal", "dependency"]
                status = recorded and self.exited_pending is None and (reading is None or "exited" in self.state and not unread)
                if not status and (self.exited_pending is None or self.exited_pending[0] != "read"):
                    # Held notices wait for a status read to be judged: a second exit replaces a held success.
                    self.release(now)
                kind = self.accept_wall(reading, now)
                # Read on every reading, so a wall's verdict ends the episode
                # before its recovery starts.
                provider = self.provider_stop(reading)
                rows = reading[4] if reading is not None and not isinstance(reading, Failure) else {}
                policy = rows["controller"] if rows.get("stop") == "managed-policy-failed" else None
                prior = self.state.get("policy-recovery_failure")
                if prior and not isinstance(reading, Failure) and prior.get("controller") != policy:
                    del self.state["policy-recovery_failure"]
                    self.save()
                if status:
                    self.exited_pending = ("read", passes.submit(self.exited), stopped)
                if kind is not None:
                    usage = []
                    requested = False
                    auth_wall = None
                    if kind == "usage":
                        memory = self.state["wall"]
                        usage = ["--usage-wall", memory["session"], memory["pane"]]
                        if memory["reset"] is not None and now >= memory["reset"]:
                            if "resume" in memory:
                                usage.extend(("--reset-passed", "--resume-cursor", str(memory["resume"]["turns_before"])))
                            elif not memory.get("resume_requested"):
                                # A child lost after launch might already have pasted.
                                memory["resume_requested"] = True
                                self.save()
                                requested = True
                                usage.append("--reset-passed")
                    else:
                        auth_wall = self.state["wall"].get("controller") or {}
                    self.wall_pending = ("succession", passes.submit(self.succeed, usage, auth_wall), requested)
                elif policy is not None:
                    self.wall_pending = ("policy", passes.submit(self.session, "policy-recovery", "succeed",
                                                                 "--policy-failed", json.dumps(policy)), policy)
                elif provider is not None:
                    self.wall_pending = ("provider", passes.submit(self.recover_provider, provider), provider)
        exited = self.exited_pending
        if exited is not None and exited[1].done():
            self.exited_pending = None
            memory = None
            if exited[0] == "restart":
                memory = self.accept_restart(exited[1].result(), now)
            elif not closing:
                answer = exited[1].result()
                memory = self.accept_exited(answer, now)
                self.stopped_wall = None
                if (exited[2] is not None and "exited" not in self.state and not isinstance(answer, Failure)
                        and not answer.get("unread") and (answer.get("state"), answer.get("reason")) in
                        (("stopped", "stopped"), ("off", "app-off"))):
                    self.stopped_wall = exited[2]
                self.release(now)
            if memory is not None:
                self.exited_pending = ("restart", passes.submit(self.restart, dict(memory)))
        if not closing and self.wall_pending is None and now >= self.next_wall:
            self.next_wall = now + 30
            if now // FULL_READ_SECS != self.wall_window:
                self.wall_window = now // FULL_READ_SECS
                self.wall_reading = self.stopped_wall = None
            self.wall_pending = ("read", passes.submit(self.wall))
        if self.satellite:
            # A satellite renews no fleet presence and owes no checkpoint;
            # it drains its forward outbox on the same executor instead.
            work = self.forward_pending
            if work is not None and work.done():
                result = work.result()
                interval = FORWARD_EVERY_SECS
                if isinstance(result, Failure):
                    self.accept_forward(result)
                    self.collected(result)
                else:
                    output, interval, reach = result
                    self.accept_forward(output)
                    self.collected(reach)
                self.next_forward = now + interval
                self.forward_pending = None
            if self.forward_pending is None:
                if self.forward_ready_due is not None:
                    self.next_forward = min(self.next_forward, self.forward_ready_due)
            if not closing and not self.forward_inherited and self.forward_pending is None and now >= self.next_forward:
                # This pass covers already-ingested deliveries. Later cursors
                # retain their earliest deadline while the worker runs.
                self.forward_ready_due = None
                self.next_forward = now + FORWARD_EVERY_SECS
                self.forward_pending = passes.submit(self.forward)
            sides = ()
        else:
            report = self.report_pending
            if report is not None and report.done():
                self.accept_report(report.result())
                self.report_pending = None
            if not closing and self.report_pending is None and now >= self.next_report:
                self.next_report = now + 30
                if self.ask_report(now):
                    self.report_pending = passes.submit(self.report)
            sides = tuple(target.key for target in self.destinations)
            for side in sides:
                if side == "local":
                    continue
                work = self.mail_pending.get(side)
                if work is not None and work.done():
                    self.accept(work.result())
                    del self.mail_pending[side]
                    self.next_host_mail[side] = time.monotonic() + HOST_MAIL_EVERY_SECS
                if not closing and side not in self.mail_pending and time.monotonic() >= self.next_host_mail.get(side, 0):
                    self.mail_pending[side] = passes.submit(self.acquire, now, side,
                                                           checks=self.host_mail_checks.setdefault(side, {}))
        for side in sides:
            work = self.presence_pending.get(side)
            if work is not None and work.done():
                self.accept_presence(side, work.result())
                del self.presence_pending[side]
            if not closing and side not in self.presence_pending and now >= self.next_presence.get(side, 0):
                self.next_presence[side] = now + 120
                self.presence_pending[side] = passes.submit(self.presence, side)
        if closing:
            if pending is not None and pending.done():
                self.tick(now, pending.result())
                return None
            self.batch(now)
            return pending
        if pending is None or pending.done():
            self.tick(now, pending.result() if pending is not None else [])
            if self.local_mail_scan is not None:
                self.local_mail_checks, self.local_mail_scan = self.local_mail_scan, None
            monotonic = time.monotonic()
            pending = None
            # Re-resolve topology, retry failures and age unread mail on the
            # fallback. Changed files can wake their mailbox earlier.
            if monotonic >= self.next_local_mail or any(check.stamp is not None and
                    mailbox_stamp(check.common) != check.stamp for check in self.local_mail_checks.values()):
                self.next_local_mail = monotonic + LOCAL_MAIL_EVERY_SECS
                self.local_mail_scan = dict(self.local_mail_checks)
                pending = passes.submit(self.acquire, now, checks=self.local_mail_scan)
        else:
            self.batch(now)
        return pending

    def recovery_pending(self):
        return any(work is not None and work[0] != "read" for work in (self.wall_pending, self.exited_pending))

    def failed_pass(self, side, cause, *, controller=None):
        side = self.destination_key(side)
        prior = self.state.get(side + "_failure", {})
        if controller is None:
            if prior.get("key") == cause["key"]:
                return
            report = cause
        else:
            keys = prior.get("keys", [])
            if cause["key"] in keys:
                return
            report = {"controller": controller, "keys": [*keys, cause["key"]]}
        self.append(pass_output(side, self.cursors.get(side, {}), [(None,
            event("root-unreachable", repo=side if side.startswith("ssh:") else self.home.name,
                  cause=cause["detail"]))]))
        self.state[side + "_failure"] = report
        self.save()

    def accept_presence(self, side, results):
        side = self.destination_key(side)
        failures = self.state.setdefault("presence_failures", {}).setdefault(side, {})
        # A machine that answered lists only roots, none at all included.
        if all(root is not None for root, _, _ in results):
            failures.pop(side, None)
        for root, status, cause in results:
            # A whole-side result has no target. Its storage key is scope,
            # never a root identity passed to the event serializer.
            scope = root if root is not None else side
            if status == "ok":
                failures.pop(scope, None)
            elif status == "failed":
                if scope not in failures:
                    self.append(pass_output(side, self.cursors.get(side, {}), [(root,
                        event("presence-renew-failed", repo=Path(root).name if root is not None else side,
                              side=side, cause=cause["detail"]))]))
                    failures[scope] = cause
            elif status not in ("skipped", "unclassified"):
                raise RuntimeError("presence-status-invalid")
        self.save()


def unit_word(value):
    # systemd.service(5) and systemd.exec(5) apply percent specifiers after
    # unquoting. The unit uses ':' to disable ExecStart dollar expansion.
    return json.dumps(value.replace("%", "%%"), ensure_ascii=False)


def install(bash, home, settings, print_only):
    from home import replace

    if not str(home).isprintable():
        raise Failure("watch-install", "refusal", "home-invalid", repr(str(home)))
    # Preserve only the paths used to find saved settings, the outbox and
    # the watch lock. Unset omitted paths so the manager cannot supply other
    # values. Read the saved role at every start, including after main-host --clear.
    path_keys = ("KENDEX_ENV_FILE", "XDG_STATE_HOME", "JARVIS_LOG_DIR")
    paths = {"HOME": str(Path.home())}
    paths.update({key: os.environ[key] for key in path_keys if key in os.environ})
    unset = ["JARVIS_MAIN_HOST", *(key for key in path_keys if key not in paths)]
    if "JARVIS_MAIN_HOST" in os.environ:
        saved = config(bash, home, env={key: value for key, value in os.environ.items() if key not in unset})
        if saved["JARVIS_MAIN_HOST"] != settings["JARVIS_MAIN_HOST"]:
            raise Failure("watch-install", "refusal", "main-host-not-persisted",
                          "Save the satellite binding with jarvis-session main-host --set before installing.")
    unit = LIB.parents[1] / "systemd/jarvis-watch.service"
    rendered = Template(unit.read_text()).substitute(
        directory=str(home).replace("%", "%%"), launcher=unit_word(str(WATCH_LAUNCHER)),
        home=unit_word(str(home)), environment=" ".join(unit_word(f"{key}={value}") for key, value in paths.items()),
        unset=" ".join(unset))
    if print_only:
        sys.stdout.write(rendered)
        return

    # loginctl(1): enable starts the unit with the user manager, while
    # lingering starts the user manager at boot and keeps it after logout.
    checked(["loginctl", "enable-linger", str(os.getuid())], operation="enable-linger")
    config_dir = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    target = config_dir / "systemd/user" / unit.name
    target.parent.mkdir(parents=True, exist_ok=True)
    replace(target, rendered)
    for args in (("daemon-reload",), ("enable", unit.name)):
        checked(["systemctl", "--user", *args], operation="systemctl-" + args[0])
    # Like slack install, confirm the unit is active. Type=notify makes
    # restart wait for initialization, so there is no fixed startup sleep.
    try:
        checked(["systemctl", "--user", "restart", unit.name], operation="systemctl-restart")
        checked(["systemctl", "--user", "is-active", "--quiet", unit.name], operation="systemctl-is-active")
    except Failure as error:
        raise Failure(*error.record["key"], f"{error}. Read journalctl --user -u {unit.name}") from error
    print("watch-loop: installed=" + str(target))


def validate_watch_settings(settings, home, satellite, installing=False):
    required = ("JARVIS_MAIN_HOST",) if installing else (
        "JARVIS_MAIN_HOST", "JARVIS_CONTROL_HOST", "JARVIS_LOG_DIR", "JARVIS_WAKE_SETTLE_SECS", "JARVIS_VOICE_REMIND_SECS")
    if (not isinstance(settings, dict) or not all(isinstance(value, str) for value in settings.values())
            or not all(field in settings for field in required)):
        raise ValueError("watch settings helper did not return the required string settings")
    if (installing or satellite) and role(settings).kind != "satellite":
        raise Failure("watch-loop", "refusal", "satellite-required", str(home))
    if not installing:
        destinations(settings)
        for field, cause in (("JARVIS_WAKE_SETTLE_SECS", "settle-invalid"),
                             ("JARVIS_VOICE_REMIND_SECS", "voice-remind-invalid")):
            if not re.fullmatch(r"0|[1-9][0-9]*", settings[field]):
                raise RuntimeError(cause)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=("loop", "pass", "install"))
    parser.add_argument("--bash", required=True)
    parser.add_argument("--home", default=".")
    parser.add_argument("--side", default="local")
    parser.add_argument("--cursor", default="{}")
    parser.add_argument("--marks", default="{}", help="the to-overseer count each root saves, as the loop owes it")
    pass_options = parser.add_mutually_exclusive_group()
    pass_options.add_argument("--mail-candidates", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--checks", action="store_true", help=argparse.SUPPRESS)
    pass_options.add_argument("--remote-home", type=Path, help="absolute home on the declared SSH destination")
    pass_options.add_argument("--presence", action="store_true")
    parser.add_argument("--satellite", action="store_true", help="require satellite settings at service start")
    parser.add_argument("--print", action="store_true", help="render the unit without installing it")
    parser.add_argument("--initial-pass", action="append", type=Path,
                        help="initialize fresh loop state from a reconciled public pass, then exit; repeat per destination")
    args = parser.parse_args()
    if args.initial_pass and args.mode != "loop":
        parser.error("--initial-pass requires loop mode")
    if args.print and args.mode != "install":
        parser.error("--print requires install mode")
    initial_passes = [path.absolute() for path in args.initial_pass] if args.initial_pass else None
    resume = globals().get("_WATCH_RESUME")
    home = Path(args.home) if resume is not None else home_root(args.home)
    if args.mode == "pass":
        if args.presence:
            def permitted():
                print(json.dumps({"kind":"permission"}), flush=True)
                return sys.stdin.readline() == "renew\n"
            print(json.dumps({"kind":"results", "results":presence_roots(permitted)}), flush=True)
        else:
            cursor, marks = json.loads(args.cursor), json.loads(args.marks)
            if args.mail_candidates:
                # Only this bundled producer reads the previous pass's checks.
                # The controller carries them per host without interpreting them.
                checks = None
                if args.checks:
                    with (LIB / MAIL_CHECKS_FILE).open(encoding="utf-8") as stream:
                        prior_checks = json.load(stream)
                    checks = {Path(root): MailCheck(Path(common), tuple(boxes),
                                                   None if stamp is None else tuple(
                                                       None if part is None else tuple(part) for part in stamp),
                                                   mark, tuple(batches), due)
                              for root, (common, boxes, stamp, mark, batches, due) in prior_checks.items()}
                payload = mail_candidates(args.bash, home, args.side, cursor, marks=marks, checks=checks)
                if checks is not None:
                    payload = (*payload, {str(root): (str(check.common), *check[1:]) for root, check in checks.items()})
                print(json.dumps(payload))
            elif args.side.startswith("ssh:"):
                if args.remote_home is None or not args.remote_home.is_absolute():
                    raise Failure("mail-pass", "refusal", "remote-home-required", args.side)
                destination = next((target for target in destinations(config(args.bash, home)) if target.key == args.side), None)
                if destination is None:
                    raise Failure("mail-pass", "refusal", "destination-unknown", args.side)
                print(remote_mail_pass(args.bash, home, destination, cursor, marks, args.remote_home), end="")
            else:
                if args.remote_home is not None:
                    raise Failure("mail-pass", "refusal", "destination-required", "--remote-home requires --side ssh:ALIAS")
                print(mail_pass(args.bash, home, args.side, cursor, marks=marks), end="")
    else:
        inherited = resume["lock"] if resume is not None else None
        if args.mode == "install":
            settings = config(args.bash, home)
            validate_watch_settings(settings, home, args.satellite, installing=True)
            return install(args.bash, home, settings, args.print)
        if resume is not None:
            active = WatchCode(resume["key"], None, None, resume["config_key"], resume["settings"])
            settings = active.settings
        elif initial_passes is not None:
            settings = config(args.bash, home)
            validate_watch_settings(settings, home, args.satellite)
        else:
            active = start_watch_code(args, home, globals().get("_WATCH_SOURCE"))
            settings = active.settings
        os.chdir(home)
        # A second launch can reach the same log through a repeated session
        # start. Hold the OS lock for this loop's whole lifetime.
        directory = Path(os.path.expanduser(settings["JARVIS_LOG_DIR"]))
        directory.mkdir(parents=True, exist_ok=True)
        lock_path = directory / "watch.lock"
        with (os.fdopen(inherited, "a") if inherited is not None else lock_path.open("a")) as lock:
            if inherited is not None:
                if not os.path.samestat(os.fstat(lock.fileno()), lock_path.stat()):
                    raise RuntimeError("watch lock changed during replacement: " + str(lock_path))
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            watch = Watch(home, args.bash, settings, initial_passes)
            if initial_passes is not None:
                return
            key = active.key
            if resume is not None:
                print(event("watch-replaced", **{"from": resume["previous"], "to": key}),
                      end="", file=sys.stderr, flush=True)
            if inherited is None and args.satellite and "NOTIFY_SOCKET" in os.environ:
                checked(["systemd-notify", "--ready"], operation="watch-ready")
            # Slow SSH and mailbox reads cannot extend an already-started
            # settle. Only this thread appends results or commits batch state.
            with WatchPasses(watch, resume["children"] if resume is not None else ()) as passes:
                pending = None
                stamps = None
                candidate = None
                retry_at = None
                while True:
                    watch.forward_inherited = passes.reap()
                    try:
                        installed = watch_stamps()
                        now = time.monotonic()
                        if installed != stamps:
                            stamps = installed
                            candidate, retry_at = None, now
                        if retry_at is not None and now >= retry_at:
                            candidate = read_watch_code(stamps, args, home, active=active)
                            retry_at = None
                            watch.outcomes.pop("watch-code", None)
                    except (OSError, ValueError, RuntimeError, SyntaxError, DestinationRefusal) as error:
                        candidate = None
                        retry_at = None if isinstance(error, WatchHandoffUnavailable) else time.monotonic() + WATCH_RETRY_SECS
                        watch.reported("watch-code", str(error), "watch-code-unread cause=" + str(error))
                    if candidate is None:
                        pending = watch._poll(passes, pending, int(time.time()))
                    else:
                        pending = watch._poll(passes, pending, int(time.time()), closing=True)
                        if not watch.recovery_pending():
                            try:
                                passes.replace(candidate, key, args, home, directory, lock)
                            except OSError as error:
                                watch.reported("watch-replace", str(error), "watch-replace-failed cause=" + str(error))
                                candidate = None
                                retry_at = time.monotonic() + WATCH_RETRY_SECS
                    delay = 1
                    if candidate is None and pending is None:
                        delay = min(delay, max(0, watch.next_local_mail - time.monotonic()))
                    time.sleep(delay)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, DestinationRefusal, subprocess.SubprocessError) as error:
        print("jarvis: failure=" + json.dumps(failure("pass", error).record), file=sys.stderr)
        sys.exit(1)

# jarvis-watch-handoff-v1
