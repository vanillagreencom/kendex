"""The handoff form: progress-log writes and checks it, owner-unanswered reads it.

A record is one list item whose nested items are the fields of
references/long-session.md § Progress records, which also states the id form.
A value's later lines are indented four spaces. The archive INDEX line
of references/long-session.md § Handoff dates an archived file by its records.
A State entry is one line with its indented lines; the ids it names decide
whether `progress-log --check-state` lists it.
"""
from pathlib import Path
import json
import re
import stat

from sections import headings, section

DEFAULT_HANDOFF = Path("state/handoff.md")
HEAD = "Id and time"
FIELDS = ("Operation", "Observed result and source", "Decision", "State change")
# progress-log adds this line to Observed result once a next action reads back
# on its item, and refuses it in caller text, so only its own write holds it.
TRACKER_NEXT = "Tracker next action: "
INTERRUPTED = "  - Interrupted record: missing line ending"
_RECORD_ID = r"P-\d{8}T\d{6}Z(?:-\d+)?"
_HEAD = re.compile(r"^- " + HEAD + r": (" + _RECORD_ID + r") (\S+)$")
_FIELD = re.compile(r"^  - (" + "|".join(map(re.escape, FIELDS)) + r"): ?(.*)$")
_LEGACY = re.compile(r"^- (\d{2}:\d{2}Z) (.*)$")
INDEX = "INDEX.md"
UNREAD = "unread"
_INDEX_LINE = re.compile(r"- (\S+)(.*)")
_MINUTE = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}Z")
# jarvis-session succeed used UUID hex, with a generation prefix before the Rust controller.
_SUCCESSION_COPY = re.compile(r"handoff-(?:[0-9]+-)?[0-9a-f]{32}\.md")
_SUCCESSION_COPY_GRACE_SECS = 72 * 60 * 60
# skills/slack/schemas/journal.md: every relay delivery is keyed `channel:ts`,
# ts a Slack message stamp, the root a top-level message's replies name.
SLACK_KEY = re.compile(r"([A-Za-z0-9]+):(\d+\.\d+)")
# skills/mailbox lane-mail mints `<epoch>-<pid>-<random>`; ten epoch digits
# keep a YYYY-MM-DD date from binding a line.
_MAILBOX_ID = r"\d{10,}-\d+-\d+"
# Narrower than Linear's own identifier shape, which a mailbox id's first two
# parts would match; the alternation order reads a mailbox id whole first.
# Linear numbers issues from 1 unpadded, so HYPRLAND-0 or PP-06 is no id.
_TRACKER_ID = r"[A-Z][A-Z0-9]*-[1-9]\d*"
_ID = re.compile(r"(?<![\w-])(?:(?P<mailbox>%s)|(?P<slack>%s)|(?P<tracker>%s))(?![\w-])"
                 % (_MAILBOX_ID, SLACK_KEY.pattern, _TRACKER_ID))
# Checkpoint and predecessor pointers are session metadata
# (long-session.md Handoff), not addressable State entries.
_METADATA = r"^\s*(?:- )?(?:\*\*)?(?:%s)(?::\*\*|\*\*:|:)"
_STATE_METADATA = re.compile(_METADATA % r"Checkpoint|Predecessor(?: archive)?", re.I)
_CHECKPOINT = re.compile(_METADATA % "Checkpoint", re.I)
# The Linear package's closed states: formatters.sh state_type_closed.
CLOSED_TYPES = ("completed", "canceled", "duplicate")


def handoff_path(home, selected):
    """The handoff a --handoff value selects: an absolute path is itself, a relative one starts at the home root."""
    return home / selected


def archive_dir(handoff):
    """The archive beside a handoff, which holds its earlier generations."""
    return handoff.parent / "archive"


def expired_succession_copy(path, now):
    """The age of an unindexed copy directly in the selected archive, as judged by its caller."""
    if not _SUCCESSION_COPY.fullmatch(path.name):
        return False
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return False
    return stat.S_ISREG(metadata.st_mode) and metadata.st_mtime <= now - _SUCCESSION_COPY_GRACE_SECS


def record_id(stamp, taken):
    """P- and the UTC stamp, with -N added when the handoff already holds it."""
    base = "P-" + stamp.replace("-", "").replace(":", "")
    candidate, number = base, 1
    while candidate in taken:
        number += 1
        candidate = "%s-%d" % (base, number)
    return candidate


def format_record(identity, stamp, values):
    lines = ["- %s: %s %s" % (HEAD, identity, stamp)]
    for field in FIELDS:
        # A blank line would end the list item, so a value keeps no empty line.
        parts = [part for part in values[field].splitlines() if part.strip()] or [""]
        lines.append(("  - %s: %s" % (field, parts[0])).rstrip())
        lines.extend("    " + part for part in parts[1:])
    return "".join(line + "\n" for line in lines)


def records(text):
    """Every record in text as a dict of id, at, source line and its fields."""
    found, current, field = [], None, None
    opening = "- " + HEAD + ": "
    for number, raw in enumerate(text.splitlines(keepends=True), 1):
        line = raw.rstrip("\r\n")
        torn = not raw.endswith(("\r", "\n"))
        head = _HEAD.match(line)
        if head or line.startswith(opening.rstrip()) or (torn and line and opening.startswith(line)):
            identity = re.search(r"(?<!\S)" + _RECORD_ID + r"(?!\S)", line)
            stamp = head[2] if head and re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", head[2]) else UNREAD
            current = {"id": identity[0] if identity else UNREAD, "at": stamp, "line": number}
            found.append(current)
            if torn or stamp == UNREAD:
                current["interrupted"] = True
            field = None
            continue
        if line == INTERRUPTED:
            if current is None:
                current = {"id": UNREAD, "at": UNREAD, "line": number}
                found.append(current)
            current["interrupted"] = True
            field = None
            continue
        if current is None:
            continue
        match = _FIELD.match(line)
        if match:
            field = match[1]
            current[field] = match[2]
        elif field is not None and line.startswith("    ") and line.strip():
            current[field] += "\n" + line[4:]
        else:
            current, field = None, None
        if current is not None and torn:
            current["interrupted"] = True
    return found


def legacy_entries(text):
    """The text of each pre-cutover `- HH:MMZ ...` item and its indented lines.

    Retained archives still hold this form; nothing writes it, and a reader
    applies it to archive files only.
    """
    return [record["text"] for record in legacy_records(text)]


def legacy_records(text):
    """Pre-cutover entries with their source line; their full date and id are unread."""
    found, current = [], None
    for number, line in enumerate(text.splitlines(), 1):
        head = _LEGACY.match(line)
        if head:
            current = {"id": UNREAD, "at": UNREAD, "line": number, "time": head[1], "text": head[2]}
            found.append(current)
        elif current is not None and line[:1].isspace() and line.strip():
            current["text"] += "\n" + line.strip()
        else:
            current = None
    return found


def index_line(name, text):
    """The INDEX.md bullet for the archived file name: the minutes of its first and last record.

    An undated legacy entry leaves both endpoints unread, and so does a
    file with no record, so a reader reads the file.
    """
    dated, legacy = records(text), legacy_records(text)
    stamps = [record["at"] for record in dated]
    if not stamps or legacy or UNREAD in stamps:
        start = end = UNREAD
    else:
        # The fixed-width form sorts as time does.
        start, end = min(stamps)[:16] + "Z", max(stamps)[:16] + "Z"
    entries = []
    for record in sorted(dated + legacy, key=lambda row: row["line"]):
        source = "\n".join(record.get(field, "") for field in FIELDS) if "text" not in record else record["text"]
        tracker, messages = state_ids(source)
        operation = record.get("text", "\n".join(record.get(field, "") for field in ("Operation", "Decision")))
        sessions = list(dict.fromkeys(re.findall(r"(?<!\S)session=(\S+)", operation)))
        entries.append(dict(id=record["id"], line=record["line"], at=record["at"],
                            sessions=sessions or UNREAD, trackers=tracker or UNREAD, messages=messages or UNREAD))
        if "time" in record:
            entries[-1]["time"] = record["time"]
    return "- %s dates=%s..%s entries=%s\n" % (name, start, end, json.dumps(entries, separators=(",", ":")))


def enrich_index(held, line):
    """Enrich each retained row without changing its date or provenance fields."""
    name = _INDEX_LINE.fullmatch(line.rstrip("\n"))[1]
    entries = line.rstrip("\n").split(" entries=", 1)[1]
    rows, found = [], False
    for row in held.splitlines(keepends=True):
        item = _INDEX_LINE.fullmatch(row.rstrip("\r\n"))
        if item and item[1] == name:
            if re.search(r"(?<!\S)entries=\S+", row):
                row = re.sub(r"(?<!\S)entries=\S+", lambda _: "entries=" + entries, row)
            else:
                body = row.rstrip("\r\n")
                row = body + " entries=" + entries + row[len(body):]
            if not found:
                line = row.rstrip("\r\n") + "\n"
            found = True
        rows.append(row)
    if not found:
        rows.append(("\n" if held and not held.endswith("\n") else "") + line)
    return "".join(rows), line


def index_ends(text):
    """Each file an INDEX.md text lists to its END minute string, or None where END is unread.

    Only FILE and dates are read. A repeated line can only widen what is read,
    so the latest END wins and an unread END stays unread.
    """
    ends = {}
    for line in text.splitlines():
        item = _INDEX_LINE.fullmatch(line)
        if not item:
            continue
        fields = dict(field.split("=", 1) for field in item[2].split() if "=" in field)
        _, dots, end = fields.get("dates", "").partition("..")
        end = end if dots and _MINUTE.fullmatch(end) else None
        known = ends.get(item[1], end)
        ends[item[1]] = None if end is None or known is None else max(end, known)
    return ends


def ids(text):
    return {record["id"] for record in records(text)}


def state_entries(lines):
    """Each entry of the State section in keepends lines as (line number, text).

    An entry is a non-blank, non-heading line and the indented lines after it,
    so a parent and its child items are one entry. A State heading that is
    missing or repeated raises section's LookupError.
    """
    start, end = section(lines, "State")
    heads = {index for index, _, _ in headings(lines)}
    found, current = [], None
    for index in range(start + 1, end):
        line = lines[index]
        if index in heads or _STATE_METADATA.match(line):
            current = None
        elif not line.strip():
            continue
        elif current is not None and line[:1].isspace():
            current[1].append(line)
        else:
            current = (index + 1, [line])
            found.append(current)
    return [(number, "".join(text)) for number, text in found]


def state_key(token):
    """The key a typed or written State key token names.

    A trailing colon and enclosing backticks are spelling, so `KEY`, `KEY:`
    and a backticked KEY name one entry, and so do the stored openings
    `- KEY:: ` and `` - `KEY`: `` that homes already hold.
    """
    key = token.rstrip(":")
    if len(key) > 2 and key[0] == key[-1] == "`":
        key = key[1:-1].rstrip(":")
    return key


def named_entry(opening):
    """(key, rest) for a State opening line `- KEY: rest`, or (None, opening) when it names no key."""
    named = re.match(r"^- (\S+):(?: |$)", opening)
    key = named and state_key(named[1])
    return (key, opening[named.end():]) if key else (None, opening)


def session_identities(opening):
    """The explicit session identities a State entry's opening line names, in order.

    A `session=ID` token names one, and so does a `- SESSION ID` label.
    """
    named, rest = named_entry(opening)
    label = re.match(r"^- SESSION (\S+)", opening)
    # change_state writes the named key followed by a colon delimiter.
    text = opening if named is None else named + " " + rest
    found = re.findall(r"(?<![\w-])session=(\S+)", text) + ([label[1]] if label else [])
    return list(dict.fromkeys(found))


def checkpoint_session(line):
    """The session a Checkpoint line names as `session ID`, or None."""
    found = re.search(r"\bsession (\S+)", line)
    return found[1].rstrip(",;") if found else None


def tracker_readback(result):
    """Whether an Observed result value holds the line of a next action read back on its item."""
    return any(line.startswith(TRACKER_NEXT) for line in result.splitlines())


def complete(record):
    return (not record.get("interrupted") and all(record.get(field, "").strip() for field in FIELDS)
            and (record["State change"] == "none" or state_change_match(record["State change"]) is not None))


def confirmed(record, home_confirmed=()):
    """Whether a complete record has its retention confirmed.

    A State change other than none was applied to State in that write; a next
    action's tracker line was read back on its item. Other none records need
    the session's explicit home confirmation after reconciliation.
    """
    if not complete(record):
        return False
    change = record["State change"]
    if change != "none":
        return True
    return (tracker_readback(record["Observed result and source"])
            or record.get("id") in home_confirmed)


def checkpoint_index(lines):
    """The index of State's one Checkpoint line in keepends lines, or None when it has none.

    More than one raises ValueError checkpoint-ambiguous, since the writer
    cannot tell which line the successor reads.
    """
    start, end = section(lines, "State")
    found = [index for index in range(start + 1, end) if _CHECKPOINT.match(lines[index])]
    if len(found) > 1:
        raise ValueError("checkpoint-ambiguous", "State")
    return found[0] if found else None


def set_checkpoint(lines, identity, stamp, logged, sessions=(), home_confirmed=()):
    """Point State's Checkpoint line at record identity, written at stamp, after the confirmed records in logged.

    logged holds the records before this write. With no new identity, only
    logged records are eligible. Only live ids carry prior coverage forward.
    The first unconfirmed record stops coverage, including after reconciliation
    with the explicitly confirmed home ids.
    The line keeps its session unless
    sessions, the identities of the entry this record set, are given and it
    names none of them. A missing line is added at the end of State.
    """
    index = checkpoint_index(lines)
    held = lines[index] if index is not None else ""
    named = re.findall(_RECORD_ID, held)
    known = [record["id"] for record in logged]
    last_covered = named[-1] if named and named[-1] in known else None
    prior = last_covered
    if prior:
        gap = next((at for at, record in enumerate(logged[:known.index(prior) + 1]) if not complete(record)), None)
        if gap is not None:
            last_covered = known[gap - 1] if gap else None
    after = logged[known.index(last_covered) + 1:] if last_covered else logged
    unconfirmed = next((at for at, record in enumerate(after) if not confirmed(record, home_confirmed)), None)
    if unconfirmed is None:
        covered_to = identity or (known[-1] if known else None)
    else:
        covered_to = after[unconfirmed - 1]["id"] if unconfirmed else last_covered
    if identity is None and covered_to == prior:
        return lines
    if last_covered != prior:
        checked = re.search(r"\bchecked ([^;]+);", held)
        stamp = checked[1] if checked else UNREAD
    first = known[0] if known else identity
    if named and named[0] in known and (covered_to not in known or known.index(named[0]) <= known.index(covered_to)):
        first = named[0]
    session = checkpoint_session(held)
    if sessions and session not in sessions:
        session = sessions[0]
    line = "Checkpoint: checked %s; %slog %s\n" % (
        stamp, "session %s; " % session if session else "", "%s..%s" % (first, covered_to) if covered_to else "none")
    updated = list(lines)
    if index is not None:
        updated[index] = line
        return updated
    start, end = section(lines, "State")
    last = next((at for at in range(end - 1, start, -1) if lines[at].strip()), start)
    if not updated[last].endswith("\n"):
        updated[last] += "\n"
    updated[last + 1:last + 1] = ["\n" + line] if last == start else [line]
    return updated


def state_change_match(change):
    match = re.fullmatch(r"(set|remove) State (\S+)(?: ([^\r\n]+))?", change)
    if match and state_key(match[2]) and (match[1] == "set") == bool(match[3] and match[3].strip()):
        return match
    return None


def change_state(lines, change, identity, *, load_families=None):
    """Apply one progress record's replacement to State, using its shared entry reader.

    Successors replay the same recorded change with its original record id.
    Live writes can load the allowed families after the editor finds a new key.
    A legacy entry names its durable id on the opening line; indented account
    text belongs to that entry and is replaced with it.
    """
    if change == "none":
        return lines
    match = state_change_match(change)
    if not match:
        raise ValueError("state-change-invalid", change)
    key = state_key(match[2])
    action, _, next_action = match.groups()
    entries = state_entries(lines)
    token = re.compile(r"(?<![\w=:-])" + re.escape(key) + r"(?![\w=:-])")
    matches = []
    for number, text in entries:
        opening = text.splitlines()[0]
        named, _ = named_entry(opening)
        if named == key or (named is None and token.search(opening)):
            matches.append((number, text))
    if len(matches) > 1:
        raise ValueError("state-entry-ambiguous", key)
    if action == "remove" and not matches:
        raise ValueError("state-entry-missing", key)
    replacement = ["- %s: %s (record=%s)\n" % (key, next_action.strip(), identity)] if action == "set" else []
    updated = list(lines)
    if matches:
        number, text = matches[0]
        # state_entries omits blank separators; remove just the entry's own lines.
        occupied = sum(bool(line.strip()) for line in text.splitlines())
        end = number - 1
        while occupied:
            occupied -= bool(lines[end].strip())
            end += 1
        updated[number - 1:end] = replacement
    else:
        families = load_families() if load_families is not None else None
        if families is not None and not any(
            key.startswith(family) and len(key) > len(family) if family.endswith("=") else key == family
            for family in families
        ):
            raise ValueError("state-key-family", key)
        _, end = section(lines, "State")
        if end and not lines[end - 1].endswith("\n"):
            updated[end - 1] += "\n"
        updated[end:end] = replacement + ["\n"]
    return updated


def state_ids(text):
    """The tracker ids and the mailbox and Slack ids text names, in order and each once."""
    tracker, other = {}, {}
    for match in _ID.finditer(text):
        (tracker if match["tracker"] else other)[match[0]] = None
    return list(tracker), list(other)


def check_state(entries, reads, not_issue):
    """Each State entry to list as (kind, line number, ids), in entry order.

    reads maps a tracker id to its read (state name, state type); a tracker id
    with no read and not in not_issue is unread. An entry with an open tracker
    id stays unlisted, and an entry is closed only when every tracker id it
    names read closed. A not-issue ref binds nothing.
    """
    found = []
    for number, text in entries:
        tracker, other = state_ids(text)
        refused = [ref for ref in tracker if ref in not_issue]
        tracker = [ref for ref in tracker if ref not in not_issue]
        if refused:
            found.append(("not-issue", number, refused))
        if not tracker:
            if not other:
                found.append(("unbound", number, []))
            continue
        if any(ref in reads and reads[ref][1] not in CLOSED_TYPES for ref in tracker):
            continue
        unread = [ref for ref in tracker if ref not in reads]
        if unread:
            found.append(("unread", number, unread))
        else:
            found.append(("closed", number, ["%s:%s" % (ref, reads[ref][0]) for ref in tracker]))
    return found
