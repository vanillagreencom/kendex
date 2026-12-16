"""Numbered mailbox snapshots and retention plans for lane-mail's locked files.

The shell owns the inode locks. Mailbox reads and rewrites use inherited file
descriptors. Cursor replacement runs under the caller's cursor lock.
A numbering record maps retained physical rows to their
original logical lines; subsequent appends continue after the logical count.
"""

import json
import errno
import os
import selectors
import sqlite3
from contextlib import ExitStack, closing
from pathlib import Path
import stat
import sys
import subprocess
import tempfile
import time
import uuid
import zlib


# The shared class and timestamp definitions come from mailbox-append.sh.
OBJECTS_JQ = r'''
def mailbox_directive_receipt:
  .kind == "directive" and ((.id | type) == "string") and (.id | test("^[A-Za-z0-9._-]+$"));
def numbered_objects($box):
  [range(0; $box.raw | length) as $i
    | ($box.raw[$i] | (fromjson? // empty) | objects)
    | {line: $box.numbers[$i], envelope: .}];
def fold_objects($rows; $after):
  ([$rows[].envelope] | owner_private_by_re) as $by_re
  | [$rows[] | select(.line > $after)
    | .line as $line | .envelope | owner_tracker_fold($by_re) | {line: $line, envelope: .}];
def objects($box): fold_objects(numbered_objects($box); 0);
def damaged_lines($box):
  [range(0; $box.raw | length) as $i | select($box.raw[$i] | mailbox_line_invalid) | $box.numbers[$i]];
'''
READ_JQ = OBJECTS_JQ + r'''
def replied($replies): (.id | type) == "string" and $replies[.id] == true;
def damaged($box; $after): first(damaged_lines($box)[] | select(. > $after)) // null;
def event_header($box): "count=\($box.count) first=\($box.first)";
def resume_after($box; $cursor):
  $cursor.count | select(. <= $box.count and (. == 0 or $cursor.first == $box.first));
def event_damage($box; $name; $after; $floors):
  $floors[$name] as $floor
  | damaged($box; [$after // 0, $floor // 0] | max) as $line
  | if $line == null then null
    elif $floor == null then {floor: $name}
    else {damaged: {box: $name, line: $line}} end;
def event_rows($box; $name; $rows; $after):
  [event_header($box),
    ($rows[] | select(.line > ($after // 0)) | .line as $line | .envelope
     | . + {box: $name, line: $line, count: $box.count}
       + (if $name == "to-lane" then {mail_class: overseer_mail_class} else {} end)
     | tojson), ""] | join("\n");
def owner_evidence($in; $lane; $over; $pending):
  $in.continuation as $request
  | ($request.wanted - [$pending[].id] | length > 0) as $missing
  | (if $missing then null else resume_after($in.lane; $request.inward) // null end) as $in_after
  | (if $request.mode == "outward" then null
     else event_damage($in.lane; "to-lane"; $in_after; $request.floors) end) as $in_damage
  | if $in_damage != null then $in_damage else
    # A fresh close or answer can refer to an older ask whose private rows
    # changed after the last read. Rewind before checking outward damage.
    (any($lane[] | select($request.mode != "outward" and .line > ($in_after // 0)) | .envelope;
         overseer_mail_class == "close" or ($request.mode == "answers" and .kind == "answer"))) as $rewind
    | (if $missing or $rewind then null else resume_after($in.over; $request.outward) // null end) as $out_after
    | event_damage($in.over; "to-overseer"; $out_after; $request.floors) as $out_damage
    | if $out_damage != null then $out_damage else
      {output: [{pending: [($pending[] | tojson), ""] | join("\n"),
                 outward: event_rows($in.over; "to-overseer"; $over; $out_after),
                 inward: (if $request.mode == "outward" then ""
                          else event_rows($in.lane; "to-lane"; $lane; $in_after) end),
                 outwardAfter: ($out_after // "" | tostring),
                 inwardAfter: ($in_after // "" | tostring),
                 inwardHeader: (if $request.mode == "outward" then "" else event_header($in.lane) end)}
                | tojson], cursor: null, lowered: null, clamped: null}
      end
    end;
. as $in
| (if $in.after == "" then 0 else ($in.after | tonumber) end) as $after
# A read that would hand a damaged line over, or carry a position past it,
# stops in front of it: mailbox_line_invalid judges the line, as the writer
# that marks a killed writer's fragment and every lane-mail reader do. Damage
# at or below the box's consumer's own count, to-lane.cursor or the Jarvis
# read's to-overseer.seen, was passed before this rule held, so a read from a
# lower --after steps over it.
| (if $in.verb == "inbox" then {box: "to-lane", line: damaged($in.lane; $in.seen)}
   elif $in.verb == "drain" then
     # A saved count can span damaged rows restored after compact --set-aside,
     # even with the same first ID and logical count.
     {box: "to-overseer",
      line: damaged($in.over; [if $in.check_unseen then 0 else $after end, $in.over_seen] | max)}
   else {line: null} end) as $damaged
| if $damaged.line != null then {damaged: $damaged} else
objects(.lane) as $lane | numbered_objects(.over) as $over_rows
| fold_objects($over_rows; $after) as $over
| [$lane[].envelope | select(.kind == "answer") | .re // empty] as $answered
| [$lane[].envelope | select(owner_response) | .re // empty] as $owner_responses
| [$lane[].envelope | select(overseer_mail_class == "close") | .re] as $closed
# The overseer's own reply to a line it received, a `--ref` notice or a peer
# answer, is its read of that line, past the cursor too. A lane's box records
# no such reply. inbox and pending take only a final reply: a `--progress`
# notice marks no line read, so a request past the cursor stays listed.
# Replies are public and the fold leaves their kind and references intact.
# Include replies before the output offset when filtering directive receipts.
| (if $in.item == "overseer" then [$over_rows[].envelope] else [] end) as $outbound
| ($outbound | mailbox_answers) as $replies
| ([$outbound[] | select(.progress != true)] | mailbox_answers) as $finished
| (if $in.seen > $in.lane.count and $in.lane.count > 0 then $in.lane.count else $in.seen end) as $seen
| (if $in.verb == "inbox" then
    ([$lane[] | select(.line > $in.seen and .envelope.halt == true) | .line - 1] | first) as $halt
    | ([($in.ack // $in.lane.count), $in.lane.count] | min) as $bound
    | (if $halt != null and $in.ack != null then [$bound, $halt] | min else $bound end) as $ack
    | {output: (if $in.ack != null then [] else
          (if $in.peek then ["count=\($in.lane.count) first=\($in.lane.first)"] else [] end)
          + [$lane[] | select(.line > $in.seen) | .envelope | select(replied($finished) | not) | tojson] end),
       cursor: (if $in.ack != null then
          if $in.seen > $in.lane.count or $ack > $in.seen then $ack else null end
        elif $in.peek then if $in.seen > $in.lane.count then $in.lane.count else null end
        elif $in.seen != $in.lane.count then $in.lane.count else null end),
       lowered: (if ($in.peek or $in.ack != null) and $in.seen > $in.lane.count then $ack else null end),
       clamped: (if $in.ack != null and $in.ack > $in.lane.count then $ack else null end)}
  else
    [$over[] | .line as $line | .envelope | . as $envelope
        | select($in.verb == "drain" or .kind == "ask")
        | select(.kind != "ask" or
          ((if .to == "owner" then $closed else $closed + $answered end) | index($envelope.id) | not))
        | select($in.to == "" or .to == $in.to)
        | select($in.unanswered == false or ($owner_responses | index($envelope.id) | not))
        | select($in.due == false or (.reserved != true and .ask_type != "task" and .clarification == null and
          ((.deadline // "" | at_epoch) as $d | $d != null and $d <= now)))
        | (if $in.verb == "drain" then . + {line: $line} else . end)] as $pending
    | if $in.verb == "owner-evidence" then owner_evidence($in; $lane; $over; $pending) else
    {output: ((if $in.verb == "drain" then ["count=\($in.over.count) first=\($in.over.first)"] else [] end)
      + [$pending[] | tojson]
      + (if $in.receipts then
          ["receipts cursor=\($in.receipt) count=\($in.lane.count) first=\($in.lane.first)"]
          + [$lane[] | .envelope as $e | select($e | mailbox_directive_receipt)
              | select(.line <= $seen or ($e | replied($replies) | not))
              | "\(.line) \($e.id) \(($e.at | at_epoch) // "")"]
        # A peer's inbound ask stays listed, read or not, until a final
        # `peer send --re` reply in the outbound box names it.
        elif $in.directives then [$lane[] | select(.line > $seen and .envelope.kind == "directive"
            or (.envelope.kind == "ask" and (.envelope | overseer_mail_class) == "peer")) | .envelope
          | select(replied($finished) | not) | tojson]
        else [] end)), cursor: null, lowered: null, clamped: null}
    end
  end) end
'''


class StoreRefusal(ValueError):
    """`line`, a damaged logical line, selects lane-mail's envelope-invalid
    form: the path follows ` path=` and ` line=N` closes it."""

    def __init__(self, key, path, detail="", line=None):
        self.key, self.path = key, path
        self.detail = detail
        super().__init__(f"lane-mail: {key}={path}" if line is None
                         else f"lane-mail: {key} path={path} line={line}")


def validate_mailbox(box):
    """The path rule shared by lane-mail and in-process mailbox readers.

    Only a missing path reads as absent. Any other lstat error, such as a
    folder the reader cannot search, raises for the caller's unreadable
    refusal: pathlib's is_symlink and exists return False for it on 3.14.
    """
    for path in (box.parent, box, box / "to-overseer.jsonl", box / "to-lane.jsonl",
                 box / "to-overseer.jsonl.numbering", box / "to-lane.jsonl.numbering",
                 box / "to-overseer.jsonl.set-aside", box / "to-lane.jsonl.set-aside",
                 box / "to-lane.cursor", box / "to-lane.cursor.lock", box / "to-lane.watch", box / "origin"):
        try:
            mode = os.lstat(path).st_mode
        except (FileNotFoundError, NotADirectoryError):
            continue
        directory = path in (box.parent, box)
        if not (stat.S_ISDIR(mode) if directory else stat.S_ISREG(mode)):
            raise StoreRefusal("mailbox-unsafe", path)


def cached_path(path, files):
    if files is None:
        return path
    status, source = files[path]
    if status == 2:
        return None
    if status:
        detail = Path(str(source) + ".error").read_text()
        raise StoreRefusal("mail-read-failed", path.parent.name,
                           detail + f"lane-host-read: file-failed item={path.parent.name} path={path} status={status}\n")
    if not source.is_file():
        raise FileNotFoundError(source)
    return source


def read_cursor(box, enabled=True, files=None):
    cursor = box / "to-lane.cursor"
    source = cached_path(cursor, files) if enabled else cursor
    absent = source is None or not source.exists()
    value = (source.read_bytes().split(b"\n", 1)[0].decode(errors="replace")
             if enabled and not absent else "")
    if value and (not value.isascii() or not value.isdecimal()):
        raise StoreRefusal("cursor-invalid", cursor)
    return value, int(value or "0"), absent


def lock_clock_ns():
    return time.clock_gettime_ns(getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC))


def validate_and_lock_pair(box, paths, deadline_ns=None):
    """Keep locks on the shell's inherited descriptors after this helper exits."""
    import fcntl
    validate_mailbox(box)
    for fd, path in zip((8, 9), paths):
        if not path.is_file():
            continue
        if deadline_ns is None:
            deadline = time.monotonic() + 30
        while True:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except OSError as error:
                refuse = error.errno not in (errno.EACCES, errno.EAGAIN)
                expiry = False
                if deadline_ns is None:
                    refuse = refuse or time.monotonic() >= deadline
                    left = 0 if refuse else max(0, deadline - time.monotonic())
                else:
                    left = (deadline_ns - lock_clock_ns()) / 1_000_000_000
                    expiry = not refuse and left <= 0
                if expiry:
                    raise StoreRefusal("lock-deadline-expired", path) from error
                if refuse:
                    raise StoreRefusal("lock-failed", path) from error
                time.sleep(min(0.1, left))


def receipt_cursor(box, value, seen, absent, count, files=None):
    lock = cached_path(box / "to-lane.cursor.lock", files) if absent else None
    if seen > 0 and count == 0 or absent and lock is not None and lock.exists():
        return "missed"
    return str(count) if seen > count else value or "0"


BOXES = ("to-overseer", "to-lane")


# Keep JQ's deployed predicates authoritative, including what counts as
# damage. Private records may follow the public row they modify.
CLASSIFY_EVENTS_JQ = r'''
inputs as [$box, $line, $raw]
| ($raw | mailbox_line_invalid) as $damaged
| (if $damaged then [$box, $line, null, null] else empty end),
  ($raw | fromjson? | objects
    | if owner_private then [$box, $line, true, (.re | tojson)]
      elif $damaged then empty else [$box, $line, false, (.id | tojson)] end)
'''
EVENTS_JQ = r'''
inputs as [$box, $line, $row, $own]
| $row | owner_tracker_fold({($row.id | tojson): $own})
| . + {box: (if $box == 0 then "to-overseer" else "to-lane" end), line: $line, count: $counts[$box]}
| if $box == 1 then . + {mail_class: overseer_mail_class} else . end
| [$box, $line, ([owner_tracker_snapshot($now)] | first),
   (if $box == 0 then ([.] | mailbox_answers | keys_unsorted | first) else null end),
   (if $box == 1 and (.id | type) == "string" then .id else null end),
   ($box == 1 and mailbox_directive_receipt),
   (if .tracker_pending == true then [owner_tracker_release_at | select(. > $now)] | first else null end)]
'''


def scratch_db():
    # The mailbox is the durable store. SQLite's unnamed temporary database
    # lets a snapshot outlive a poll without keeping its bodies in RAM.
    db = sqlite3.connect("")
    try:
        db.execute("PRAGMA temp_store=FILE")
    except BaseException:
        db.close()
        raise
    return db


def unpack_event(header, body):
    row = json.loads(header)
    if body is not None:
        text = zlib.decompress(body)
        row["text"] = text.decode("utf-8") if isinstance(row["text"], str) else json.loads(text)
    return row


class EventRows:
    def __init__(self, db):
        self.db = db

    def __del__(self):
        self.db.close()

    def __iter__(self):
        return self.find()

    def find(self, field=None, value=None):
        column = {None: None, "id": "id", "ref": "ref", "re": "reply"}[field]
        where = f" AND {column} = ?" if column else ""
        args = (value,) if column else ()
        query = """SELECT header, body FROM events LEFT JOIN bodies USING (box, line)
                   WHERE header IS NOT NULL"""
        for header, body in self.db.execute(query + where + " ORDER BY events.box, events.line", args):
            yield unpack_event(header, body)

    def headers(self, field=None, value=None):
        where, args = {
            None: ("", ()),
            "ref": (" AND ref = ?", (value,)),
            "delivered": (" AND box = 1 AND delivered", ()),
        }[field]
        for header, in self.db.execute("SELECT header FROM events WHERE header IS NOT NULL" + where + " ORDER BY box, line", args):
            yield json.loads(header)

    def body(self, box, line):
        index = BOXES.index(box)
        found = self.db.execute("SELECT body FROM bodies WHERE box = ? AND line = ?", (index, line)).fetchone()
        return zlib.decompress(found[0]).decode("utf-8") if found else ""


def text_field(row, field):
    value = row.get(field) if row is not None else None
    return value if isinstance(value, str) else None


def stable_snapshots(box, deadline, cached=lambda stamp: False, spool=None):
    """Both committed positions, read under their shared flocks, or the
    stamp alone with None while `cached` accepts it. Spool numbered rows
    only for a caller rebuilding its projection.

    flock writers hold the file inode. Directory-mutex writers on macOS
    publish their mutex before changing bytes or numbering. A snapshot is
    usable only with unchanged stamps and no such writer during the read.
    """
    import fcntl
    paths = [box / f"{name}.jsonl" for name in BOXES]

    def stamp():
        result = []
        for path in paths:
            for member in (path, Path(str(path) + ".numbering")):
                try:
                    info = member.stat()
                    result.append((info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns))
                except FileNotFoundError:
                    result.append(None)
        return tuple(result)

    def writer():
        return any(Path(str(path) + ".d").exists() for path in paths)

    while True:
        before = stamp()
        if cached(before) and not writer():
            return before, None
        if time.monotonic() >= deadline:
            raise StoreRefusal("lock-failed", box)
        if writer():
            time.sleep(min(0.1, max(0, deadline - time.monotonic())))
            continue
        snapshots = []
        retry = False
        output = spool() if spool is not None else None
        if output is not None:
            output.execute("DELETE FROM source")
        for index, path in enumerate(paths):
            try:
                stream = path.open("rb")
            except FileNotFoundError:
                snapshots.append({"count": 0, "first": ""})
                continue
            try:
                with stream:
                    try:
                        fcntl.flock(stream.fileno(), fcntl.LOCK_SH | fcntl.LOCK_NB)
                    except OSError as error:
                        if error.errno not in (errno.EACCES, errno.EAGAIN):
                            raise
                        retry = True
                        break
                    snapshots.append(scan_committed(stream, path, index, (output, deadline)))
            except (OSError, ValueError, KeyError, TypeError):
                if writer() or before != stamp():
                    retry = True
                    break
                raise
        if retry or writer() or before != stamp():
            time.sleep(min(0.1, max(0, deadline - time.monotonic())))
            continue
        return before, snapshots


def spool_numbering(path, numbers, deadline):
    try:
        metadata = path.open("rb")
    except FileNotFoundError:
        return None
    invalid = f"invalid numbering: {path}"
    dropped = first = None
    count = last = 0
    saw_lines = ended = False
    # Compaction's one JSON array can name every retained row. Stream its
    # entries to a spool rather than holding the line map beside the mail.
    with metadata, tempfile.TemporaryFile(mode="w+", encoding="utf-8") as events:
        try:
            subprocess.run(["jq", "-nc", "--stream", "inputs"], stdin=metadata, stdout=events,
                           stderr=subprocess.PIPE, check=True, timeout=max(0, deadline - time.monotonic()),
                           env={key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ})
        except subprocess.TimeoutExpired as error:
            raise StoreRefusal("snapshot-timeout", path) from error
        except (OSError, subprocess.CalledProcessError) as error:
            stderr = (getattr(error, "stderr", None) or b"").decode(errors="replace").strip()
            raise ValueError(f"numbering reader: {path}: {error}" + (f": {stderr}" if stderr else "")) from error
        events.seek(0)
        for raw in events:
            keys, *value = json.loads(raw)
            if ended or not keys:
                raise ValueError(invalid)
            if not value:
                ended = len(keys) == 1
                continue
            key, *tail = keys
            item = value[0]
            if key == "dropped" and not tail:
                dropped = item
            elif key == "first" and not tail:
                first = item
            elif key == "lines":
                saw_lines = True
                if not tail and item == [] and count == 0:
                    continue
                if tail != [count] or type(item) is not int or item <= last:
                    raise ValueError(invalid)
                count += 1
                last = item
                numbers.write(f"{item}\n")
    if (not ended or not saw_lines or type(dropped) is not int or dropped < 0
            or not valid_first_id(first) or last > count + dropped):
        raise ValueError(invalid)
    numbers.seek(0)
    return first, dropped, count


def scan_committed(stream, path, box_index, projection):
    output, deadline = projection
    record_path = Path(str(path) + ".numbering")
    with ExitStack() as files:
        numbers = files.enter_context(tempfile.TemporaryFile(mode="w+", encoding="ascii")) if record_path.exists() else None
        record = spool_numbering(record_path, numbers, deadline) if numbers is not None else None
        first, dropped, numbered = ("", 0, 0) if record is None else record
        count = 0
        for raw in stream:
            if not raw.endswith(b"\n"):
                break
            count += 1
            if count == 1 and record is None:
                first = first_envelope_id(raw)
            if output is not None:
                number = int(numbers.readline()) if count <= numbered else count + dropped
                output.execute("INSERT INTO source VALUES (?, ?, ?)", (box_index, number, zlib.compress(raw, 1)))
    if numbered > count:
        raise ValueError(f"invalid numbering: {record_path}")
    return {"count": count + dropped, "first": first}


def committed(box, timeout=30):
    """Each box's committed position: its `count` of complete logical lines,
    compacted rows included, and its `first` id: the one its `.numbering`
    record carries, or else the id on its first line.

    No envelope is validated, so a damaged line that refuses read_events
    never refuses this read. A writer's unterminated fragment is not committed:
    its line is past the count once the writer completes it. Slack's relay
    journals this reading as its first start's mailbox floor.
    """
    validate_mailbox(box)
    _, snapshots = stable_snapshots(box, time.monotonic() + timeout)
    return {name: {"count": snapshot["count"], "first": snapshot["first"]}
            for name, snapshot in zip(BOXES, snapshots)}


def passed(position, row, previous):
    """Whether a read_events row was already committed at `position`, a
    committed() reading: on a line at or below its box's count in the box
    counted, never a replacement box that opens with another first id.
    `previous` is the read_events cache the row was read into; the rows
    carry no first id, since they match `lane-mail events` output. A row
    whose line is unknown was not passed."""
    taken = position.get(row.get("box"))
    line = row.get("line")
    return (taken is not None and previous.get("firsts", {}).get(row["box"]) == taken["first"]
            and type(line) is int and line <= taken["count"])


def read_events(box, jq_defs, previous, receipts=False, timeout=30, strict_receipts=False,
                stream=False, receipt_ids=None):
    """Cache numbered snapshots; read cursor changes without launching lane-mail.

    strict_receipts lets a paging caller refuse a missed receipt instead of
    using the legacy zero fallback; receipt_cursor owns that judgement.

    The caller hands both boxes over, so a damaged line past the count the
    box's own consumer keeps, to-lane.cursor or to-overseer.seen, refuses
    envelope-invalid as `events --box` does. That count moves without a
    mailbox write, so it is read on every call that holds damage, and only
    then.
    """
    validate_mailbox(box)
    # The caller's package supplies jq_defs and installs apart from this
    # one: a caller from before the damaged-line rule hands no
    # mailbox_line_invalid over, and jq's compile error would not name it.
    if "def mailbox_line_invalid:" not in jq_defs:
        raise StoreRefusal("definition-unavailable", "mailbox_line_invalid")
    deadline = time.monotonic() + timeout

    def cached(stamp):
        # A missing tracker outcome can expire without a writer changing a file.
        release_at = previous.get("release_at")
        if "stamp" in previous and previous["stamp"] == stamp and (release_at is None or time.time() < release_at):
            return True
        return False

    with ExitStack() as files:
        source = None

        def spool():
            nonlocal source
            if source is None:
                source = files.enter_context(closing(scratch_db()))
                source.executescript("""
                    CREATE TABLE source (box, line, raw, PRIMARY KEY(box, line)) WITHOUT ROWID;
                    CREATE TABLE public (box, line, key, PRIMARY KEY(box, line)) WITHOUT ROWID;
                    CREATE TABLE private (box, key, line, PRIMARY KEY(box, key, line)) WITHOUT ROWID;
                """)
            return source

        before, snapshots = stable_snapshots(box, deadline, cached, spool)
        if snapshots is not None:
            counts = [snapshot["count"] for snapshot in snapshots]
            projected = project_events(source, jq_defs, counts, deadline)
            previous.update(stamp=before, count=counts[1],
                            firsts={name: snapshot["first"] for name, snapshot in zip(BOXES, snapshots)},
                            **projected)
    rows = previous["rows"]
    db = rows.db
    floors = (lambda: read_seen(box), lambda: read_cursor(box)[1])
    for index, (name, floor) in enumerate(zip(BOXES, floors)):
        if db.execute("SELECT 1 FROM damage WHERE box = ? LIMIT 1", (index,)).fetchone():
            past = db.execute("SELECT line FROM damage WHERE box = ? AND line > ? ORDER BY line LIMIT 1",
                              (index, floor())).fetchone()
            if past:
                raise StoreRefusal("envelope-invalid", box / f"{name}.jsonl", line=past[0])
    receipt = None
    if receipts:
        value, seen, absent = read_cursor(box)
        cursor = receipt_cursor(box, value, seen, absent, previous["count"])
        # Slack's unread page cannot treat lost evidence of a read as unread.
        if strict_receipts and cursor == "missed":
            raise StoreRefusal("receipt-missed", box / "to-lane.cursor")
        count = 0 if cursor == "missed" else int(cursor)
        query = """SELECT lane_id FROM events WHERE lane_id IS NOT NULL
                   AND ((directive AND line <= ?) OR EXISTS (SELECT 1 FROM events AS reply
                       WHERE reply.answer = events.lane_id))"""
        if receipt_ids is None:
            read = {key for key, in db.execute(query, (count,))}
        else:
            read = {key for key in receipt_ids if db.execute(query + " AND lane_id = ? LIMIT 1",
                                                             (count, key)).fetchone()}
        receipt = count, read
    return (rows if stream else list(rows)), receipt


def projection_lines(args, chunks, deadline):
    # Drain jq while feeding it: either pipe may fill before jq reads or
    # writes another envelope. Keep only the unfinished row and bounded I/O.
    env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          bufsize=0, env=env) as child, selectors.DefaultSelector() as ready:
        try:
            for stream, mask in ((child.stdin, selectors.EVENT_WRITE), (child.stdout, selectors.EVENT_READ),
                                 (child.stderr, selectors.EVENT_READ)):
                os.set_blocking(stream.fileno(), False)
                ready.register(stream, mask)
            pending = memoryview(b"")
            partial = bytearray()
            stderr = bytearray()
            while ready.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise subprocess.TimeoutExpired(args, 0)
                for entry, _ in ready.select(remaining):
                    stream = entry.fileobj
                    try:
                        if stream is child.stdin:
                            if not pending:
                                pending = memoryview(next(chunks, b""))
                            if pending:
                                pending = pending[os.write(entry.fd, pending[:65536]):]
                                continue
                        else:
                            data = os.read(entry.fd, 65536)
                            if data:
                                if stream is child.stderr:
                                    stderr.extend(data[:max(0, 4096 - len(stderr))])
                                else:
                                    lines = data.split(b"\n")
                                    partial.extend(lines[0])
                                    if len(lines) > 1:
                                        yield bytes(partial)
                                        yield from lines[1:-1]
                                        partial = bytearray(lines[-1])
                                continue
                    except BlockingIOError:
                        continue
                    except BrokenPipeError:
                        pass
                    ready.unregister(stream)
                    stream.close()
            code = child.wait(timeout=max(0, deadline - time.monotonic()))
            if code:
                raise ValueError(f"event projection: jq exited {code}: {stderr.decode(errors='replace').strip()}")
            if partial:
                raise ValueError("event projection: incomplete jq output")
        finally:
            if child.poll() is None:
                child.kill()


def numbered_input(source):
    for box, line, compressed in source.execute("SELECT * FROM source ORDER BY box, line"):
        raw = zlib.decompress(compressed).decode(errors="replace").rstrip("\n")
        yield json.dumps((box, line, raw), ensure_ascii=False).encode("utf-8") + b"\n"


def fold_input(source):
    for box, line, key, raw in source.execute("SELECT box, line, key, raw FROM public JOIN source USING (box, line) ORDER BY box, line"):
        yield f"[{box},{line},".encode("ascii") + snapshot_row(raw) + b",["
        sep = b""
        query = """SELECT raw FROM private JOIN source USING (box, line)
                   WHERE box = ? AND key = ? ORDER BY line"""
        for record, in source.execute(query, (box, key)):
            yield sep + snapshot_row(record)
            sep = b","
        yield b"]]\n"


def snapshot_row(compressed):
    return zlib.decompress(compressed).decode(errors="replace").encode("utf-8")


def project_events(source, jq_defs, counts, deadline):
    """Fold the compressed snapshot without materializing jq's input or output."""
    now = str(time.time())

    def run(script, chunks):
        return closing(projection_lines(["jq", "-nc", "--argjson", "now", now, "--argjson", "counts",
                                         json.dumps(counts), jq_defs + OBJECTS_JQ + script], chunks, deadline))

    release_at = None
    db = scratch_db()
    try:
        db.executescript("""
            CREATE TABLE damage (box, line, PRIMARY KEY(box, line)) WITHOUT ROWID;
            CREATE TABLE events (box, line, id, ref, reply, header, answer, lane_id, directive, delivered,
                                 PRIMARY KEY(box, line)) WITHOUT ROWID;
            CREATE TABLE bodies (box, line, body, PRIMARY KEY(box, line)) WITHOUT ROWID;
            CREATE INDEX events_id ON events (id);
            CREATE INDEX events_ref ON events (ref);
            CREATE INDEX events_reply ON events (reply);
            CREATE INDEX events_answer ON events (answer);
            CREATE INDEX events_lane_id ON events (lane_id);
        """)
        with run(CLASSIFY_EVENTS_JQ, numbered_input(source)) as output:
            for raw in output:
                box, line, private, key = json.loads(raw)
                if private is None:
                    db.execute("INSERT INTO damage VALUES (?, ?)", (box, line))
                elif private:
                    source.execute("INSERT INTO private VALUES (?, ?, ?)", (box, key, line))
                else:
                    source.execute("INSERT INTO public VALUES (?, ?, ?)", (box, line, key))
        with run(EVENTS_JQ, fold_input(source)) as output:
            for raw in output:
                box, line, row, answer, lane_id, directive, release = json.loads(raw)
                if row is not None and "text" in row:
                    text = row["text"]
                    if isinstance(text, str) and text:
                        db.execute("INSERT INTO bodies VALUES (?, ?, ?)", (box, line, zlib.compress(text.encode(), 1)))
                        row["text"] = ""
                    elif not isinstance(text, str):
                        db.execute("INSERT INTO bodies VALUES (?, ?, ?)", (box, line, zlib.compress(json.dumps(text).encode(), 1)))
                        row["text"] = None
                delivered = row is not None and row.get("kind") == "directive" and "delivery_id" in row
                db.execute("INSERT INTO events VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                           (box, line, text_field(row, "id"), text_field(row, "ref"), text_field(row, "re"),
                            json.dumps(row, ensure_ascii=False) if row is not None else None, answer, lane_id, directive, delivered))
                if release is not None and (release_at is None or release < release_at):
                    release_at = release
        db.commit()
    except BaseException:
        db.close()
        raise
    return {"rows": EventRows(db), "release_at": release_at}


def read_snapshot(fd, path, files=None):
    try:
        if files is not None:
            source = cached_path(path, files)
            if source is None:
                return {"raw": [], "numbers": [], "count": 0, "first": ""}
            with source.open("rb") as stream:
                rows, numbers, record, _ = read_box(stream.fileno(), path, files)
        else:
            rows, numbers, record, _ = read_box(fd, path)
    except (OSError, ValueError, KeyError, TypeError) as error:
        error.mailbox_path = path
        raise
    return {"raw": [row.decode(errors="replace").rstrip("\n") for row in rows],
            "numbers": numbers, "count": len(rows) + record["dropped"], "first": record["first"]}


def put_line(path, value):
    """Atomically write a metadata line without replacing any lock inode."""
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as stream:
        scratch = Path(stream.name)
        try:
            stream.write(f"{value}\n")
            stream.close()
            os.replace(scratch, path)
        finally:
            scratch.unlink(missing_ok=True)


def mailbox_origin(box):
    """Load or create the origin under the existing to-overseer file lock."""
    path = box / "origin"
    try:
        value = uuid.UUID(path.read_text().strip())
    except FileNotFoundError:
        value = uuid.uuid4()
        put_line(path, value)
    return value


def read_seen(box):
    """The count the Jarvis read saved in to-overseer.seen (events --mark-read).

    That read is local, so a hosted or cached read has none. An absent count,
    or one that is not a count, is 0: it holds no floor, and the read refuses
    as if no consumer had passed the line."""
    try:
        value = (box / "to-overseer.seen").read_bytes().split(b"\n", 1)[0].decode(errors="replace")
    except FileNotFoundError:
        return 0
    return int(value) if value.isascii() and value.isdecimal() else 0


def read_continuation(path):
    """Read Jarvis's mode, two count/first pairs, and optional wanted ask IDs."""
    mode, out_count, out_first, in_count, in_first, *wanted = path.read_text().splitlines()
    if mode not in ("outward", "answers", "to-lane"):
        raise ValueError(f"invalid continuation mode: {mode}")

    def cursor(count, first):
        if (count and not (count.isascii() and count.isdecimal())) or not valid_first_id(first):
            raise ValueError(f"invalid continuation cursor: {count} {first}")
        return {"count": int(count) if count else None, "first": first}

    return {"mode": mode, "outward": cursor(out_count, out_first), "inward": cursor(in_count, in_first),
            "wanted": wanted, "floors": {}}


def read_mail(box, item, verb, after, receipts, to, due, peek, ack, jq_defs, deliver, unanswered="0",
              check_unseen="0", request="", snapshot=None):
    """Read both inherited locked mailboxes and classify them with one jq."""
    cursor = box / "to-lane.cursor"
    files = None
    if snapshot is not None:
        directory = Path(snapshot)
        files = {}
        for row in (directory / "index").read_text().splitlines():
            lane, path, status, number = row.split("\t")
            if lane == item:
                files[Path(path)] = int(status), directory / number
    directives = verb == "pending" and not to and due == "0"
    reads_cursor = verb == "inbox" or directives or receipts == "1"
    value, seen, absent = read_cursor(box, reads_cursor, files)
    if verb == "inbox" and not value:
        try:
            put_line(cursor, 0)
        except OSError:
            if peek != "1":
                print(f"error\x1fwrite-failed\x1f{cursor}\x1f")
                return
            try:
                cursor.touch(exist_ok=True)
            except OSError:
                # A peek moves no cursor, so a failed touch changes no result.
                pass
    lane = read_snapshot(9, box / "to-lane.jsonl", files)
    # An overseer inbox reads its outbound box for the replies that count a line read.
    over = (read_snapshot(8, box / "to-overseer.jsonl", files) if verb != "inbox" or item == "overseer" else
            {"raw": [], "numbers": [], "count": 0, "first": ""})
    receipt = receipt_cursor(box, value, seen, absent, lane["count"], files) if reads_cursor else "0"
    over_seen = read_seen(box) if verb == "drain" and files is None else 0
    if verb == "pending" and directives and receipt == "missed":
        print(f"error\x1fmail-read-failed\x1f{item}\x1fcursor=missed")
        return
    data = {"lane": lane, "over": over, "item": item, "verb": verb, "after": after,
            "receipts": receipts == "1", "to": to, "due": due == "1", "peek": peek == "1",
            "ack": int(ack) if ack else None, "seen": seen, "over_seen": over_seen, "receipt": receipt,
            "directives": directives, "unanswered": unanswered == "1", "check_unseen": check_unseen == "1"}
    if verb == "owner-evidence":
        # The paired reader opens missing files as /dev/null. An initial
        # ask and answer can create both boxes between those opens.
        if lane["count"] and not stat.S_ISREG(os.fstat(8).st_mode) and (box / "to-overseer.jsonl").exists():
            raise StoreRefusal("file-unreadable", box / "to-overseer.jsonl", "outward box appeared during snapshot")
        data["continuation"] = read_continuation(Path(request))
    jq_env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
    while True:
        process = subprocess.run(["jq", "-c", jq_defs + READ_JQ], input=json.dumps(data).encode(),
                                 capture_output=True, check=True, env=jq_env)
        result = json.loads(process.stdout)
        if "floor" not in result:
            break
        # Read the box's own floor only when the chosen suffix crosses damage.
        name = result["floor"]
        data["continuation"]["floors"][name] = read_cursor(box)[1] if name == "to-lane" else read_seen(box)
    if "damaged" in result:
        damaged = result["damaged"]
        print(f"error\x1fenvelope-invalid\x1f{box / (damaged['box'] + '.jsonl')}\x1fline={damaged['line']}")
        return
    lowered = result["lowered"]
    if deliver == "1":
        # The caller's stdout bypasses its control-result capture. A failed or
        # interrupted flush leaves these lines unread under the same locks.
        try:
            with os.fdopen(os.dup(6), "w", encoding="utf-8") as output:
                for line in result["output"]:
                    output.write(line + "\n")
                output.flush()
        except OSError as error:
            print("error\x1fwrite-failed\x1f/dev/stdout\x1f")
            print(error)
            return
    if verb == "inbox":
        try:
            if result["cursor"] is not None:
                put_line(cursor, result["cursor"])
        except OSError:
            if peek != "1":
                print(f"error\x1fwrite-failed\x1f{cursor}\x1f")
                return
            lowered = None
    print("ok\x1f" + "\x1f".join(str(n) if n is not None else "" for n in
          (lowered, seen, result["clamped"], ack)))
    if deliver != "1":
        for line in result["output"]:
            print(line)


def envelope(raw):
    """Return a complete row's object, or None for a writer's broken row."""
    try:
        value = json.loads(raw)
    except (ValueError, UnicodeDecodeError):
        return None
    return value if isinstance(value, dict) else None


def valid_first_id(value):
    """Use the envelope ID alphabet. An empty mailbox may have no first ID."""
    return isinstance(value, str) and all(
        c in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-" for c in value
    )


def first_envelope_id(raw):
    first = envelope(raw)
    first_id = first.get("id", "") if first else ""
    return first_id if valid_first_id(first_id) else ""


def numbering_record(path):
    if path is None or not path.exists():
        return None
    record = json.loads(path.read_text())
    lines = record["lines"]
    if (type(record["dropped"]) is not int or record["dropped"] < 0
            or not valid_first_id(record["first"])
            or not isinstance(lines, list)
            or any(type(n) is not int or n <= 0 for n in lines)
            or lines != sorted(set(lines))
            or (lines and lines[-1] > len(lines) + record["dropped"])):
        raise ValueError(f"invalid numbering: {path}")
    return record


def read_box(fd, path, files=None):
    """Read bytes and numbering while the caller holds this file's lock."""
    os.lseek(fd, 0, os.SEEK_SET)
    with os.fdopen(os.dup(fd), "rb") as stream:
        raw = stream.read()
    end = raw.rfind(b"\n") + 1
    rows = [line + b"\n" for line in raw[:end].split(b"\n")[:-1]]
    record_path = cached_path(Path(str(path) + ".numbering"), files)
    record = numbering_record(record_path)
    if record is None:
        record = {"dropped": 0, "first": first_envelope_id(rows[0]) if rows else "", "lines": []}
    elif len(record["lines"]) > len(rows):
        raise ValueError(f"invalid numbering: {record_path}")
    numbers = record["lines"] + list(range(
        len(record["lines"]) + record["dropped"] + 1, len(rows) + record["dropped"] + 1))
    return rows, numbers, record, raw[end:]


def snapshot(fd, path, dest, complete=False):
    """Publish one paired snapshot for lane-mail readers."""
    rows, numbers, record, fragment = read_box(fd, path)
    Path(dest).write_bytes(b"".join(rows) + (b"" if complete else fragment))
    # lane-mail's terminated-prefix reader decides whether this provisional
    # number becomes readable. Compaction never stores it as a retained row.
    count = len(rows) + record["dropped"]
    if fragment and not complete:
        count += 1
        numbers.append(count)
    Path(dest + ".index").write_text("".join(f"{n}\n" for n in numbers))
    Path(dest + ".header").write_text(f"count={count} first={record['first']}\n")


def row_metadata(rows, jq_defs):
    """Use lane-mail's stamp parser and mailbox classifier in one jq call."""
    program = jq_defs + ''' split("\\n")[:-1] | map(mailbox_line_invalid as $invalid | (fromjson? // null)
        | if type == "object" then
            {epoch: (.at // "" | at_epoch), class: overseer_mail_class, invalid: false}
          else {epoch: null, class: null, invalid: $invalid} end)'''
    result = subprocess.run(["jq", "-Rs", program], input=b"".join(rows),
                            capture_output=True, check=True)
    return json.loads(result.stdout)


def row_links(obj):
    """The ids a row keeps or is kept by: its own, the ask it answers or
    closes, the note it refers to, and each ask it replaced, so an open
    replacement keeps the exchange of every question a reply can still reach
    it through."""
    ids = {obj[key] for key in ("id", "re", "ref") if isinstance(obj.get(key), str)}
    replaced = obj.get("replaces")
    if isinstance(replaced, list):
        ids.update(entry["id"] for entry in replaced
                   if isinstance(entry, dict) and isinstance(entry.get("id"), str))
    return ids


def plan(box, dest, cutoff, seen, jq_defs, set_aside=False):
    """Keep unread rows, needed exchanges and the current halt directive.

    With set_aside, every damaged row leaves its box for the set-aside file
    beside it instead, its text kept whatever archive the caller has."""
    boxes = [read_box(8, box / "to-overseer.jsonl"), read_box(9, box / "to-lane.jsonl")]
    objects = [[envelope(row) for row in data[0]] for data in boxes]
    directives = [(i, obj) for i, obj in enumerate(objects[1])
                  if obj and obj.get("kind") == "directive"]
    # Acknowledgment does not lift a halt. Keep the latest directive while a
    # halt is in the box so an older retained halt cannot outlive its lift.
    directive_to_keep = directives[-1][0] if any(
        obj.get("halt") is True for _, obj in directives) else None
    metadata = [row_metadata(data[0], jq_defs) for data in boxes]
    answers = {obj.get("re") for group in objects for obj in group
               if obj and obj.get("kind") == "answer" and isinstance(obj.get("re"), str)}
    owner_closed = {obj.get("re") for obj, row in zip(objects[1], metadata[1])
                    if obj and row["class"] == "close" and isinstance(obj.get("re"), str)}
    progress_refs, final_refs = set(), set()
    progress_roots = {}
    # notice --ref verifies the referenced row before appending, so a reply
    # to a progress notice can use the root already found for that notice.
    for obj in objects[0]:
        if not obj or obj.get("kind") != "notice" or obj.get("to") != "owner":
            continue
        ref = obj.get("ref")
        if not isinstance(ref, str):
            continue
        root = progress_roots.get(ref, ref)
        if obj.get("progress") is True:
            progress_refs.add(root)
            if isinstance(obj.get("id"), str):
                progress_roots[obj["id"]] = root
        else:
            final_refs.add(root)
    # A progress notice leaves an answer owed even after the owner message
    # was read. Keep the message so the link pass keeps its progress notices.
    partly_answered = progress_refs - final_refs - answers - owner_closed
    presentations = {obj["id"] for obj in objects[0]
                     if obj and obj.get("kind") == "notice" and "presentation" in obj and isinstance(obj.get("id"), str)}
    presented_asks = {obj["re"] for obj in objects[0]
                      if obj and obj.get("kind") == "owner-presentation" and isinstance(obj.get("re"), str)}
    delivered = {obj.get("re") for obj in objects[1]
                 if obj and obj.get("kind") == "owner-delivered" and isinstance(obj.get("re"), str)}
    projected_asks = {obj["re"] for obj in objects[0]
                      if obj and obj.get("kind") == "owner-projection" and isinstance(obj.get("re"), str)}
    # An unconfirmed old publication can still have a replyable comment.
    legacy_asks = {obj["re"] for obj in objects[0] if obj and isinstance(obj.get("re"), str)
                   and (obj.get("kind") in ("owner-legacy-alias", "owner-legacy-settlement", "tracker-failed") or
                        obj.get("kind") == "tracker-posted" and obj.get("tracker_comment"))}
    protected = set()
    links = []
    keep = []
    for b, group in enumerate(objects):
        selected = []
        for i, obj in enumerate(group):
            at = metadata[b][i]["epoch"]
            unread = b == 1 and boxes[b][1][i] > seen
            open_ask = obj and obj.get("kind") == "ask" and (
                not isinstance(obj.get("id"), str) or obj["id"] not in (
                    owner_closed if obj.get("to") == "owner" else owner_closed | answers))
            parent = (obj.get("parent") or {}) if obj and obj.get("kind") == "directive" else {}
            presented = parent.get("envelope") if isinstance(parent, dict) else None
            awaiting_delivery = (isinstance(presented, str) and presented in presentations
                                 and obj.get("id") not in delivered)
            # A bound conversation or an interrupted publication may need
            # the closed exchange after the usual retention window.
            legacy_pending = (obj and obj.get("kind") == "ask" and obj.get("to") == "owner"
                              and obj.get("tracker_pending") is True)
            bound = (b == 0 and obj and
                     (isinstance(obj.get("id"), str) and
                      (obj["id"] in presented_asks or obj["id"] in presentations or
                       obj["id"] in projected_asks or obj["id"] in legacy_asks or
                       obj.get("projection_requested") is True or legacy_pending)))
            owes_reply = obj and isinstance(obj.get("id"), str) and obj["id"] in partly_answered
            retain = (at is None or at >= cutoff or unread or open_ask or owes_reply or awaiting_delivery or bound
                      or (b == 1 and i == directive_to_keep))
            selected.append(retain)
            if obj:
                ids = row_links(obj)
                links.append((b, i, ids))
                if retain:
                    protected.update(ids)
        keep.append(selected)
    # A kept ask must not lose its answer and become pending again. References
    # also keep the owner note an open exchange needs for its eventual reply.
    changed = True
    while changed:
        changed = False
        for b, i, ids in links:
            if ids & protected and not keep[b][i]:
                keep[b][i] = True
                protected.update(ids)
                changed = True
    counts = {"set-aside": {}}
    for b, name in enumerate(("to-overseer", "to-lane")):
        rows, numbers, record, fragment = boxes[b]
        # A damaged row has no stamp, so retention always keeps it: only the
        # set-aside takes it out.
        aside = {i for i in range(len(rows)) if set_aside and metadata[b][i]["invalid"]}
        removed = [row for i, row in enumerate(rows) if not keep[b][i]]
        retained = [row for i, row in enumerate(rows) if keep[b][i] and i not in aside]
        logical = [n for i, n in enumerate(numbers) if keep[b][i] and i not in aside]
        dropped = record["dropped"] + len(removed) + len(aside)
        # The last logical line can have been removed too. The count, rather
        # than the last retained line, sets where a waiting writer continues.
        record = {"dropped": dropped, "first": record["first"], "lines": logical}
        (dest / (name + ".kept")).write_bytes(b"".join(retained) + fragment)
        (dest / (name + ".jsonl")).write_bytes(b"".join(removed))
        (dest / (name + ".numbering")).write_text(json.dumps(record) + "\n")
        (dest / (name + ".set-aside")).write_text("".join(
            json.dumps({"line": numbers[i], "text": rows[i][:-1].decode(errors="replace")}) + "\n"
            for i in sorted(aside)))
        counts[name] = len(removed)
        counts["set-aside"][name] = len(aside)
    (dest / "counts.json").write_text(json.dumps(counts) + "\n")


def rewrite(fd, path, dest, name):
    """Rewrite through the locked inode, so an already waiting writer survives.

    Set-aside rows land durably beside the box before the rewrite drops them:
    a failure between leaves a row in both places, never in neither."""
    aside = (dest / (name + ".set-aside")).read_bytes()
    if aside:
        # The rows keep mail text, and a hosted provider makes mailbox files
        # 0600: the sidecar is created no wider, whatever the umask.
        descriptor = os.open(str(path) + ".set-aside", os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
        with os.fdopen(descriptor, "ab") as stream:
            stream.write(aside)
            stream.flush()
            os.fsync(stream.fileno())
    kept = (dest / (name + ".kept")).read_bytes()
    os.lseek(fd, 0, os.SEEK_SET)
    with os.fdopen(os.dup(fd), "r+b") as stream:
        stream.write(kept)
        stream.truncate()
        stream.flush()
        os.fsync(stream.fileno())
    Path(str(path) + ".numbering").write_bytes((dest / (name + ".numbering")).read_bytes())


def main():
    """Run the operation selected by lane-mail, reporting filesystem failures."""
    op = sys.argv[1]
    if op == "presentation-retention":
        # The relay enables presentation writes only when the installed
        # compactor keeps the original ask and its late-delivery binding.
        print("owner-presentation")
    elif op == "plain":
        try:
            validate_mailbox(Path(sys.argv[2]))
        except StoreRefusal as error:
            print(error.path)
    elif op == "plain-lock":
        try:
            deadline_ns = int(sys.argv[5]) if len(sys.argv) > 5 else None
            validate_and_lock_pair(Path(sys.argv[2]), [Path(path) for path in sys.argv[3:5]], deadline_ns)
        except StoreRefusal as error:
            print(f"{error.key}\x1f{error.path}")
    elif op == "snapshot":
        snapshot(int(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], complete=sys.argv[5:] == ["complete"])
    elif op == "cursor-put":
        put_line(Path(sys.argv[2]), int(sys.argv[3]))
    elif op == "origin":
        print(mailbox_origin(Path(sys.argv[2])))
    elif op in ("read", "read-cached"):
        args = sys.argv[2:]
        snapshot_dir = args.pop(0) if op == "read-cached" else None
        try:
            read_mail(Path(args[0]), *args[1:], snapshot=snapshot_dir)
        except StoreRefusal as error:
            print(f"error\x1f{error.key}\x1f{error.path}\x1f")
            print(error.detail, end="")
        except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
            path = getattr(error, "mailbox_path", getattr(error, "filename", None)) or sys.argv[2]
            print(f"error\x1ffile-unreadable\x1f{path}\x1f")
            if isinstance(error, subprocess.CalledProcessError):
                print(error.stderr.decode(errors="replace"), end="")
            else:
                print(error)
    elif op == "plan":
        plan(Path(sys.argv[2]), Path(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), sys.argv[6],
             sys.argv[7] == "1")
    elif op == "rewrite":
        box, dest = Path(sys.argv[2]), Path(sys.argv[3])
        counts = json.loads((dest / "counts.json").read_text())
        for fd, name in ((8, "to-overseer"), (9, "to-lane")):
            if counts[name] or counts["set-aside"][name]:
                rewrite(fd, box / (name + ".jsonl"), dest, name)
    else:
        raise ValueError(f"unknown operation: {op}")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        print(f"lane-mail-store: operation={sys.argv[1]} jq-exit={error.returncode}\n"
              + error.stderr.decode(errors="replace"), file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"lane-mail-store: operation={sys.argv[1]}\n{error}", file=sys.stderr)
        sys.exit(2)
