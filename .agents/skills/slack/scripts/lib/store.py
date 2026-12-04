"""What one checkout keeps under tmp/slack/: the binding, the journal, the
status record, the relay and hold locks, and the files owners sent.

The journal is a transport ledger of identifiers, one JSON object per line,
replayed into `State` at start and appended to as the relay works. Its line
shapes are schemas/journal.md. Parent excerpts are the only message text
the journal stores.
"""

from __future__ import annotations

import contextlib
import datetime
import errno
import fcntl
import json
import os
import re
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import BinaryIO, Callable, Dict, FrozenSet, List, Optional, Set, Union
from urllib.parse import parse_qs, urlsplit

from refusals import LockRefusal, Refusal

DIR = "tmp/slack"
BINDING = "binding.json"
JOURNAL = "journal.jsonl"
STATUS = "status.json"
LOCK = "listen.lock"
JARVIS_LOCK = "jarvis-session.lock"
FILES = "files"
PRESENTATION_CLOSED_BEFORE_POST = "presentation-closed-before-post"
# `<id>-<name>` is cut to this many characters, each ASCII once substituted,
# so it stays inside the 255 bytes a file name may take.
NAME_CHARS = 200
LINE_KINDS = {
    "seen", "start", "hold", "resume", "in", "out", "resolved", "bound", "thread", "mark",
    "connect", "reconnect", "disconnect", "parent",
}
# The lines a Socket Mode connection's changes write; replay reads nothing
# from them, and `compact` drops one by its `at`.
CONNECTION_KINDS = {"connect", "reconnect", "disconnect"}
# Delivery and read receipt marks, as their `mark` lines record them.
SEEN = "eyes"
READ = "white_check_mark"
MARK_GIVEN_UP = "given_up"
AT_FORMAT = "%Y-%m-%dT%H:%M:%SZ"


def parse_at(at: str) -> float:
    """An envelope's `at`, the UTC second lane-mail stamps, as epoch
    seconds; ValueError when it is not one."""
    stamp = datetime.datetime.strptime(at, AT_FORMAT)
    return stamp.replace(tzinfo=datetime.timezone.utc).timestamp()


def format_at(epoch: float) -> str:
    """Epoch seconds as the UTC second lane-mail would stamp them."""
    return datetime.datetime.fromtimestamp(epoch, datetime.timezone.utc).strftime(AT_FORMAT)


def root_dir(root: Path) -> Path:
    return root / DIR


def ask_issue_id(ask_id: str) -> str:
    return f"{ask_id}:issue"


@dataclass
class Binding:
    """The channel/journal lifetime. `bound_at` stays until its journal resets;
    catch-up excludes older messages. Delivery positions advance separately.
    """

    channel: str
    channel_name: str
    bound_at: str
    owners: List[str]
    owner_ids: Dict[str, str]

    def to_json(self) -> Dict:
        return {
            "channel": self.channel,
            "channel_name": self.channel_name,
            "bound_at": self.bound_at,
            "owners": self.owners,
            "owner_ids": self.owner_ids,
        }


def read_binding(root: Path) -> Binding:
    path = root_dir(root) / BINDING
    if not path.is_file():
        raise Refusal("root-unbound", str(root))
    try:
        raw = json.loads(path.read_text())
        float(raw["bound_at"])
        return Binding(
            channel=str(raw["channel"]),
            channel_name=str(raw["channel_name"]),
            bound_at=str(raw["bound_at"]),
            owners=[str(o) for o in raw["owners"]],
            owner_ids={str(k): str(v) for k, v in raw["owner_ids"].items()},
        )
    except (ValueError, KeyError, TypeError, AttributeError) as err:
        raise Refusal("binding-invalid", str(path)) from err


def write_binding(root: Path, binding: Binding) -> None:
    path = root_dir(root) / BINDING
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(binding.to_json(), indent=2) + "\n")
    os.replace(tmp, path)


def save_file(root: Path, file_id: str, name: str, fill: Callable[[BinaryIO], None]) -> Path:
    """An owner's file at tmp/slack/files/<id>-<name>, the directory 700 and
    the file 600. Every character outside [A-Za-z0-9._-] becomes `_`, so the
    name is one path component, cut to NAME_CHARS. `fill` writes a temporary
    beside it, renamed only once `fill` returns, so the path never names part
    of a file: `fill` raises on a download that ended short."""
    directory = root_dir(root) / FILES
    directory.mkdir(parents=True, exist_ok=True)
    os.chmod(directory, 0o700)
    target = directory / re.sub(r"[^A-Za-z0-9._-]", "_", f"{file_id}-{name}")[:NAME_CHARS]
    fd, tmp = tempfile.mkstemp(dir=str(directory), prefix=".part-")
    try:
        with os.fdopen(fd, "wb") as out:
            fill(out)
        os.replace(tmp, target)
    except BaseException:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp)
        raise
    return target


@dataclass
class PresentationPost:
    """A delegated question posted as a reply inside another ask's thread."""

    ts: str
    channel: str
    permalink: str = ""
    open: bool = True


@dataclass
class Thread:
    """One bound Slack thread: the parent's ts and the envelope it carries."""

    ts: str
    envelope: str
    kind: str
    seen: str = "0"
    open: bool = False
    parent: Optional[Dict] = None
    active: float = 0.0
    missing: bool = False
    presenter: str = ""
    channel: str = ""
    permalink: str = ""
    presentations: Dict[str, PresentationPost] = field(default_factory=dict)
    # Per reader generation, the newest message of this thread it was delivered.
    reads: Dict[int, str] = field(default_factory=dict)
    # Answers deliver their own text, without the earlier thread context.
    answers: Dict[int, Set[str]] = field(default_factory=dict)



@dataclass(frozen=True)
class ClockFloor:
    """A `start` line written before mailbox positions: the UTC second `at`
    and the ids stamped in that second that it passed over."""

    at: str
    ids: FrozenSet[str]


@dataclass
class State:
    """The journal replayed: what was carried, what is bound, where to read."""

    seen_ts: str = "0"
    # Whether a `seen` line was replayed, the first line of the first
    # start's seeds; connection lines alone leave it False.
    history_seeded: bool = False
    # The `start` line replayed, the last of those seeds: the mailbox
    # store's committed position, or the clock floor of a journal seeded
    # before positions. None until it is written.
    start: Optional[Union[Dict, ClockFloor]] = None
    held: bool = False
    hold_at: str = ""

    carried: Set[str] = field(default_factory=set)
    resolutions: Set[str] = field(default_factory=set)
    delivered: Dict[str, str] = field(default_factory=dict)
    threads: Dict[str, Thread] = field(default_factory=dict)
    by_envelope: Dict[str, str] = field(default_factory=dict)
    unknown: Dict[str, str] = field(default_factory=dict)
    unknown_threads: Dict[str, str] = field(default_factory=dict)
    progress: Dict[str, Dict] = field(default_factory=dict)
    pending_files: Dict[str, str] = field(default_factory=dict)
    refused: Dict[str, str] = field(default_factory=dict)
    ignored: Dict[str, str] = field(default_factory=dict)
    marks: Dict[str, str] = field(default_factory=dict)

    @property
    def seeded(self) -> bool:
        return self.start is not None

    def post_thread(self, envelope_id: str) -> Optional[str]:
        """Select an outbound thread without discarding its journal provenance.
        A known-missing thread sends later posts to the channel instead."""
        thread_ts = self.by_envelope.get(envelope_id)
        if thread_ts is None:
            return None
        return None if self.threads[thread_ts].missing else thread_ts

    def replacement_before(self, thread_ts: str, reply_ts: str) -> Optional[str]:
        thread = self.threads.get(thread_ts)
        if thread is None:
            return None
        return max((env_id for env_id, post in thread.presentations.items() if float(post.ts) < float(reply_ts)),
                   key=lambda env_id: float(thread.presentations[env_id].ts), default=None)

    def open_asks(self) -> List[str]:
        return sorted(env_id for env_id, stamp in self.by_envelope.items()
                      for thread in (self.threads[stamp],)
                      if not thread.missing and
                      (thread.presentations[env_id].open if env_id in thread.presentations
                       else thread.envelope == env_id and thread.open))

    def apply(self, line: Dict) -> None:
        kind = line.get("t")
        if kind == "seen":
            self.seen_ts = str(line["ts"])
            self.history_seeded = True
        elif kind == "start":
            # A journal seeded before positions keeps its clock floor: a
            # position taken now would pass over mail it has not carried yet.
            self.start = (dict(line["position"]) if "position" in line
                          else ClockFloor(str(line["at"]), frozenset(str(i) for i in line["ids"])))
        elif kind == "hold":
            self.held = True
            self.hold_at = str(line["at"])
        elif kind == "resume":
            parse_at(str(line["at"]))
            self.held = False
            self.carried.update(str(env_id) for env_id in line["skipped"])
        elif kind == "in":
            ts = str(line["ts"])
            if line["kind"] == "ignored":
                self.ignored[ts] = str(line["reason"])
                return
            self.delivered[ts] = str(line["id"])
            self.carried.add(str(line["id"]))
            thread_ts = str(line["thread"])
            if thread_ts not in self.threads:
                self.threads[thread_ts] = Thread(ts=thread_ts, envelope=str(line["id"]), kind=line["kind"])
            self.threads[thread_ts].active = max(self.threads[thread_ts].active, float(ts))
            if "generation" in line:
                thread = self.threads[thread_ts]
                generation = int(line["generation"])
                if line["kind"] == "directive":
                    thread.reads[generation] = max(thread.reads.get(generation, ts), ts, key=float)
                    if generation in thread.answers:
                        thread.answers[generation] = {answer for answer in thread.answers[generation]
                                                      if float(answer) > float(thread.reads[generation])}
                elif line["kind"] == "answer" and float(ts) > float(thread.reads.get(generation, "0")):
                    thread.answers.setdefault(generation, set()).add(ts)
            self.by_envelope[str(line["id"])] = thread_ts
        elif kind == "out":
            env_id = str(line["id"])
            state = line["state"]
            parse_at(str(line["at"]))  # the age `compact` judges the line by
            if state in ("inflight", "unknown"):
                self.unknown[env_id] = str(line["kind"])
                if "thread" in line:
                    self.unknown_threads[env_id] = str(line["thread"])
                self.carried.add(env_id)
                return
            self.unknown.pop(env_id, None)
            self.unknown_threads.pop(env_id, None)
            if state == "retry":
                self.carried.discard(env_id)
                return
            if state == "progress":
                self.progress[env_id] = {"thread": str(line["thread"]), "next": int(line["next"]),
                                         "hash": str(line["hash"])}
                self.carried.discard(env_id)
                return
            self.progress.pop(env_id, None)
            self.carried.add(env_id)
            if state == "refused":
                self.refused[env_id] = str(line["reason"])
                return
            if state == "file":
                self.pending_files[str(line["file"])] = env_id
                return
            thread_ts = str(line["thread"])
            if "message_ts" in line:
                thread = self.threads.setdefault(thread_ts, Thread(ts=thread_ts, envelope="", kind="parent"))
                thread.active = max(thread.active, parse_at(str(line["at"])))
                thread.presentations[env_id] = PresentationPost(str(line["message_ts"]), str(line["channel"]),
                                                               str(line.get("permalink", "")), state == "open")
                self.by_envelope[env_id] = thread_ts
                return
            if thread_ts not in self.threads:
                self.threads[thread_ts] = Thread(ts=thread_ts, envelope=env_id, kind=line["kind"], open=state == "open")
            elif self.threads[thread_ts].kind == "parent" and "parent" in line:
                # Catch-up can discover a continuation's root before its
                # final part lands. Keep its context and delivery marks.
                thread = self.threads[thread_ts]
                thread.envelope, thread.kind, thread.open = env_id, line["kind"], state == "open"
            self.threads[thread_ts].active = max(self.threads[thread_ts].active, parse_at(str(line["at"])))
            if line.get("presenter"):
                self.threads[thread_ts].presenter = str(line["presenter"])
                self.threads[thread_ts].channel = str(line["channel"])
            if "permalink" in line:
                self.threads[thread_ts].permalink = str(line["permalink"])
            if "parent" in line:
                self.threads[thread_ts].parent = dict(line["parent"], **(self.threads[thread_ts].parent or {}))
            self.by_envelope[env_id] = thread_ts
        elif kind == "resolved":
            if "source" in line:
                self.resolutions.add(str(line["source"]))
            env_id = str(line["id"])
            thread_ts = self.by_envelope.get(env_id)
            if thread_ts in self.threads:
                thread = self.threads[thread_ts]
                if thread.envelope == env_id:
                    thread.open = False
                if env_id in thread.presentations:
                    thread.presentations[env_id].open = False
                if line.get("reason") == "thread_not_found":
                    thread.open = False
                    thread.missing = True
        elif kind == "bound":
            env_id = self.pending_files.pop(str(line["file"]), str(line["id"]))
            thread_ts = str(line["ts"])
            thread = self.threads.setdefault(thread_ts, Thread(ts=thread_ts, envelope=env_id, kind="notice"))
            thread.envelope = env_id
            thread.kind = "notice"
            if "parent" in line:
                thread.parent = line["parent"]
            self.by_envelope[env_id] = thread_ts
        elif kind == "parent":
            thread_ts = str(line["ts"])
            if thread_ts not in self.threads:
                self.threads[thread_ts] = Thread(ts=thread_ts, envelope="", kind="parent")
            self.threads[thread_ts].parent = line["parent"]
        elif kind == "thread":
            thread = self.threads.get(str(line["ts"]))
            if thread is not None:
                thread.seen = str(line["seen"])
        elif kind == "mark":
            self.marks[str(line["ts"])] = str(line["name"])
        elif kind in CONNECTION_KINDS:
            parse_at(str(line["at"]))  # the age `compact` judges the line by
        else:
            raise KeyError(kind)


def journal_exists(root: Path) -> bool:
    return (root_dir(root) / JOURNAL).is_file()


def read_journal(root: Path) -> State:
    state = State()
    path = root_dir(root) / JOURNAL
    try:
        handle = path.open()
    except FileNotFoundError:
        return state
    with handle:
        for number, raw in enumerate(handle, 1):
            if not raw.strip():
                continue
            try:
                state.apply(json.loads(raw))
            except (ValueError, KeyError, TypeError, AttributeError) as err:
                raise Refusal("journal-invalid", f"{path}:{number}") from err
    return state


def presentation_root(permalink: str, channel: str, stamp: str) -> Optional[str]:
    try:
        url = urlsplit(permalink)
    except ValueError:
        return None
    if (url.scheme != "https" or not url.netloc.endswith((".slack.com", ".slack-gov.com"))
            or url.netloc != url.hostname or url.fragment
            or url.path != f"/archives/{channel}/p{stamp.replace('.', '')}"):
        return None
    # CPython 3.8 and 3.9 reject an empty query under strict parsing.
    if not url.query:
        return stamp
    try:
        query = parse_qs(url.query, keep_blank_values=True, strict_parsing=True)
    except ValueError:
        return None
    root = query.get("thread_ts", [""])[0]
    if (query == {"thread_ts": [root], "cid": [channel]}
            and re.fullmatch(r"[0-9]+\.[0-9]{6}", root)
            and re.fullmatch(r"[0-9]+\.[0-9]{6}", stamp) and float(root) < float(stamp)):
        return root
    return None


def presentation_threads(root: Path) -> Dict:
    """Jarvis's local relay confirms the presentation message or its skip."""
    try:
        binding = read_binding(root)
        state = read_journal(root)
    except OSError as err:
        raise Refusal("root-unreadable", str(err)) from err
    except UnicodeError as err:
        raise Refusal("journal-invalid", str(root_dir(root) / JOURNAL)) from err
    posts = {}
    skipped = sorted(env_id for env_id, reason in state.refused.items()
                     if reason == PRESENTATION_CLOSED_BEFORE_POST
                     and env_id not in state.by_envelope and env_id not in state.unknown)
    if skipped:
        posts["skipped"] = skipped
    for thread in state.threads.values():
        if thread.missing:
            continue
        if (state.by_envelope.get(thread.envelope) == thread.ts
                and thread.channel == binding.channel and thread.presenter
                and presentation_root(thread.permalink, binding.channel, thread.ts) == thread.ts
                and (thread.kind == "notice" or thread.kind == "ask" and thread.presenter == "slack:" + binding.channel)):
            posts[thread.envelope] = {"ts": thread.ts, "presenter": thread.presenter, "url": thread.permalink}
        for env_id, post in thread.presentations.items():
            if (state.by_envelope.get(env_id) == thread.ts and post.channel == binding.channel
                    and presentation_root(post.permalink, post.channel, post.ts) == thread.ts):
                posts[env_id] = {"ts": post.ts, "presenter": env_id, "url": post.permalink}
    return posts


class Journal:
    def __init__(self, root: Path, state: State) -> None:
        self.path = root_dir(root) / JOURNAL
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.state = state

    def append(self, **line: object) -> None:
        if line.get("t") not in LINE_KINDS:
            raise KeyError(line.get("t"))
        with self.path.open("a") as handle:
            handle.write(json.dumps(line, sort_keys=True) + "\n")
            handle.flush()
            os.fsync(handle.fileno())
        self.state.apply(line)


def compact(root: Path, cutoff_ts: float) -> int:
    """Drop resolved and ignored lines older than the cutoff, every report
    upload and receipt mark older than it, every history position but the
    last, every hold line but a standing one, every resume line whose end
    is older than the cutoff, and every connection line older than it; keep every open thread, and the `in` and
    `mark` lines of a directive or answer with a pending mark, whatever its
    age. Keep each generation's latest context delivery and its individually
    delivered answers beyond that mark, with their receipt marks, so an
    old thread's later live reply does not repeat received messages.
    An unread delivery has no mark, which the relay marks SEEN on its next poll, or one
    marked SEEN, which it swaps for READ once the overseer reads it. A mark
    given up stays with any retained delivery so compaction cannot retry it.
    Returns the lines dropped. An `out` line and a `resume` line are judged
    by the `at` they journal. A resume's skipped ids stay carried while its
    line stays; its stamp is at least as recent as the notices it skips,
    so those notices cannot post once the line leaves."""
    path = root_dir(root) / JOURNAL
    state = read_journal(root)
    if not path.is_file():
        return 0
    with path.open() as handle:
        raws = [raw for raw in handle if raw.strip()]
    lines = [json.loads(raw) for raw in raws]
    last_seen = max((i for i, line in enumerate(lines) if line.get("t") == "seen"), default=-1)
    last_hold = max((i for i, line in enumerate(lines) if line.get("t") in ("hold", "resume")), default=-1)
    live = {ts for ts, thread in state.threads.items()
            if thread.presenter or thread.presentations or thread.open or max(float(ts), float(thread.seen), thread.active) >= cutoff_ts}
    # Keep synthetic issue receipts with the current ask binding. A fallback
    # still records the Slack thread where it actually landed.
    live_issue_receipts = {ask_issue_id(thread.envelope) for ts in live
                           for thread in (state.threads[ts],)
                           if thread.kind == "ask" and state.by_envelope.get(thread.envelope) == ts}
    # Live replies have no age limit. Keep only the context marks and the
    # answers beyond them, with their receipt marks, after history expires.
    received = {ts for thread in state.threads.values() for ts in thread.reads.values()}
    received.update(ts for thread in state.threads.values() for answers in thread.answers.values() for ts in answers)
    kept: List[str] = []
    dropped = 0
    retained_giveups: Set[str] = set()
    for index, (raw, line) in enumerate(zip(raws, lines)):
        kind = line.get("t")
        old = "ts" in line and _ts_float(str(line["ts"])) < cutoff_ts
        aged = (kind in ("out", "resume") or kind in CONNECTION_KINDS) and parse_at(str(line["at"])) < cutoff_ts
        pending = kind in ("in", "mark") and str(line["ts"]) in state.delivered and (
            state.marks.get(str(line["ts"])) not in (READ, MARK_GIVEN_UP)
        )
        retained = kind in ("in", "mark") and str(line["ts"]) in received
        drop = False
        if kind == "seen":
            drop = index != last_seen
        elif kind == "hold":
            drop = index != last_hold
        elif kind == "resume":
            drop = aged
        elif kind in CONNECTION_KINDS:
            drop = aged
        elif kind == "in":
            drop = old and (line["kind"] == "ignored" or not (pending or retained or str(line.get("thread", "")) in live))
            # A mark follows its delivery in the journal.
            if not drop and state.marks.get(str(line["ts"])) == MARK_GIVEN_UP:
                retained_giveups.add(str(line["ts"]))
        elif kind == "out" and line["state"] == "inflight":
            # A later outcome owns retention; its redundant pre-send line
            # must not become unknown when that outcome leaves the journal.
            drop = str(line["id"]) not in state.unknown
        elif kind == "out" and line["state"] == "progress":
            drop = aged or str(line["id"]) not in state.progress
        elif aged and line["state"] == "file":
            drop = True
        elif aged and line["state"] in ("open", "resolved"):
            issue_receipt = (line["kind"] == "notice" and line["state"] == "resolved"
                             and str(line["id"]) in live_issue_receipts)
            drop = str(line["thread"]) not in live and not issue_receipt
        elif kind == "resolved":
            thread_ts = state.by_envelope.get(str(line["id"]))
            # Drop consumption with the thread it closes. Without its
            # retained mapping the relay has no closure state left to update.
            drop = thread_ts not in live
        elif kind in ("bound", "thread", "parent") and old:
            drop = str(line["ts"]) not in live
        elif kind == "mark" and old:
            drop = not (pending or retained or str(line["ts"]) in retained_giveups and line["name"] == MARK_GIVEN_UP)
        if drop:
            dropped += 1
        else:
            kept.append(raw if raw.endswith("\n") else raw + "\n")
    tmp = path.with_suffix(".jsonl.tmp")
    tmp.write_text("".join(kept))
    os.replace(tmp, path)
    return dropped


def _ts_float(ts: str) -> float:
    try:
        return float(ts)
    except ValueError:
        return 0.0


def read_status(root: Path) -> Optional[Dict]:
    path = root_dir(root) / STATUS
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text())
    except ValueError:
        return None


def write_status(root: Path, record: Dict) -> None:
    path = root_dir(root) / STATUS
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(record, sort_keys=True) + "\n")
    os.replace(tmp, path)


class RelayLock:
    """An OS lock for a relay lifetime or its Jarvis session hold."""

    def __init__(self, root: Path, name: str = LOCK) -> None:
        self.path = root_dir(root) / name
        self.handle = None

    def acquire(self) -> None:
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            handle = self.path.open("a+")
        except OSError as err:
            raise Refusal("lock-failed", f"{self.path} ({err.strerror})") from err
        try:
            fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as err:
            handle.seek(0)
            holder = handle.read().strip() or "unknown"
            handle.close()
            if err.errno in (errno.EAGAIN, errno.EWOULDBLOCK):
                raise LockRefusal(self.path.name, f"{self.path.parent.parent.parent} pid={holder}") from err
            raise Refusal("lock-failed", f"{self.path} ({err.strerror})") from err
        handle.seek(0)
        handle.truncate()
        handle.write(str(os.getpid()))
        handle.flush()
        self.handle = handle

    def release(self) -> None:
        if self.handle is not None:
            try:
                self.handle.close()
            except OSError as err:
                raise Refusal("lock-failed", f"{self.path} ({err.strerror})") from err
            self.handle = None

    def held(self) -> bool:
        """Read ownership without rewriting the holder's record. A closed
        relay leaves a file behind, but no OS lock."""
        try:
            handle = self.path.open("r")
        except FileNotFoundError:
            return False
        except OSError as err:
            raise Refusal("lock-failed", f"{self.path} ({err.strerror})") from err
        with handle:
            try:
                fcntl.flock(handle.fileno(), fcntl.LOCK_SH | fcntl.LOCK_NB)
            except OSError as err:
                if err.errno in (errno.EAGAIN, errno.EWOULDBLOCK):
                    return True
                raise Refusal("lock-failed", f"{self.path} ({err.strerror})") from err
        return False
