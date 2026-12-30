"""A satellite's forwards of owner requests to the main home, and their outbox.

The outbox is machine-local and is the one record of each forward. `forward`
checks the caller's record, enqueues the request and makes the first attempt.
The watch loop runs `forward-drain`, which retries delivery and reads the
main's answers. `forward-wait` reads one forward's outcome there and writes
nothing. `forward-answer` submits an immediate answer to an opt-in approval.
"""
import calendar
from contextlib import contextmanager
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import signal
import stat
import sys
import time

LIB = Path(__file__).resolve().parent
sys.path.insert(0, str(LIB))
import owner_note  # noqa: E402
import watch  # noqa: E402

# One deadline for every host call of a run, below the watch's 60 s bound on
# the drain, so a hung main still leaves time to record why.
DRAIN_SECONDS = 45
CONNECT_SECONDS = 10
CLOSED_KEEP_DAYS = 30
# How long a delivered forward waits for its answer. Past it, an answer the
# main's compaction dropped unread, or one sent without --ref, cannot be told
# from none, so the forward closes as answer-unseen and is read no more. The
# main keeps an answer row max(ORCH_RECORD_RETENTION_DAYS, SLACK_THREAD_DAYS)
# days, read or not, seven by default, a setting the satellite cannot read.
ANSWER_WAIT_DAYS = 7
RECORD_BYTES = 65536
WORDS_LIMIT = 300
# A caller that records how the owner confirmed, not his words: VGS records
# a spoken or an on-screen confirmation of the operation.
METHODS = ("voice", "physical")
# The record's reference sources are a closed set. An id holds no whitespace,
# quote or backslash, so it stands unescaped in the provenance line.
REFERENCE = re.compile(r"(vgs-audit|transcript|lane-mail):[A-Za-z0-9._:@#+/=-]{1,200}", re.ASCII)
# UTC with Z only: jq todate's form and JavaScript toISOString's.
INSTANT = re.compile(r"(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?Z", re.ASCII)
# A drain read past every line prints the header alone: the start of a read.
HEADER_ONLY = "2147483647"
HOST_SPOKEN = """spoken_on_here() {
    local settings
    settings="$("$BASH" "$1/.agents/skills/jarvis/scripts/lib/jarvis-env.sh" config "$1" 2>/dev/null)" &&
        jq -e '.JARVIS_SPOKEN_APPROVAL == "on"' >/dev/null <<<"$settings"
}
"""
HOST_READ = HOST_SPOKEN + """set -euo pipefail
cd -- "$1"
[ -f %(mail)s ] || { printf 'forward: mailbox-missing=%%s\\n' "$1" >&2; exit 2; }
if [ "${4:-off}" = on ] && spoken_on_here "$1"; then
    "$BASH" %(mail)s drain --item overseer --after "$2" ${3:+--receipts} --unanswered
    printf 'spoken_approval=on\\n'
else
    "$BASH" %(mail)s drain --item overseer --after "$2" ${3:+--receipts}
fi
""" % {"mail": owner_note.LANE_MAIL}
HOST_FORWARD = HOST_SPOKEN + """set -euo pipefail
root="$1" mode="$2"
shift 2
set -- "$root" "$@"
if [ "$mode" = on ] && spoken_on_here "$root"; then
    set -- "$@" --spoken-offer
fi
""" + owner_note.HOST_SEND
HOST_ANSWER = """set -euo pipefail
cd -- "$1"
shift
answer="$(mktemp)"
trap 'rm -f -- "$answer"' EXIT
cat >"$answer"
"$BASH" %s send --item overseer --file "$answer" "$@"
""" % owner_note.LANE_MAIL
# The host refusal keys a forward names as its cause; any other refusal takes
# the operation's own cause.
HOST_CAUSES = ("mailbox-missing", "overseer-absent", "overseer-unreadable")
# Causes the drain reports as `forward-failed`, including terminal refusals.
FAILURES = ("mailbox-missing", "send-failed", "setting-invalid", "receipts-missed", "answer-unseen", "stop",
            "destination-changed", "destination-unrecorded")
# The standard library has no portable file-change notice, so a wait reads
# the local outbox at this period while the watch loop collects answers.
WAIT_CHECK_SECONDS = 1
# A wait ended by the caller's timeout; a signal ends one with 128 + its number.
WAIT_TIMEOUT = 75
UNREACHABLE = "main-unreachable"
# The main printed its reached line and had not answered by the deadline.
MAIN_SLOW = "main-slow"
SESSION_ID = re.compile(r"vgs-voice:([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})", re.ASCII)
STANDING_KEY = re.compile(r"fleet\.forward:[0-9a-f]{64}")
STANDING_SETTING = "vgs.jarvis.alwaysAllow"
ENVELOPE_ID = re.compile(r"[A-Za-z0-9._-]+", re.ASCII)
SPOKEN_ASK = re.compile(r"spoken-ask-[0-9a-f]{12}", re.ASCII)
ANSWER_REFUSAL = re.compile(r"^lane-mail: (approval-off|setting-invalid|question-(?:unknown|changed|expired|answered|closed))=", re.M)
BOOT_ID = None


class Refusal(Exception):
    """KEY, then a detail line or "field=PATH": nothing was enqueued or sent."""


def iso(at):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at)) if at is not None else None


def nanoseconds(value):
    """A checked record time as integer nanoseconds since the epoch, or None when it names no instant."""
    match = INSTANT.fullmatch(value)
    if not match:
        return None
    try:
        moment = datetime.datetime(*map(int, match.groups()[:6]))
    except ValueError:
        return None
    return calendar.timegm(moment.timetuple()) * 10 ** 9 + int((match[7] or "").ljust(9, "0"))


def canonical_at(value):
    """A checked record time as YYYY-MM-DDTHH:MM:SS.fffffffffZ, so equal instants spell alike."""
    match = INSTANT.fullmatch(value)
    return "%s-%s-%sT%s:%s:%s." % match.groups()[:6] + (match[7] or "").ljust(9, "0") + "Z"


def read_record(path):
    try:
        with open(path, "rb") as source:
            data = source.read(RECORD_BYTES + 1)
        if len(data) > RECORD_BYTES:
            raise ValueError("over %d bytes" % RECORD_BYTES)
        record = json.loads(data.decode("utf-8"))
        if not isinstance(record, dict):
            raise ValueError("not one JSON object")
    except (OSError, ValueError, RecursionError) as error:
        raise Refusal("record-unreadable", str(error)) from error
    return record


def invalid(field, valid):
    if not valid:
        raise Refusal("record-invalid", "field=" + field)


def checked_record(path, confirm):
    """Read a forward record; CONFIRM or a scoped record requires its confirmation."""
    record = read_record(path)

    scoped = "session" in record
    confirmed = confirm or scoped or "confirmation" in record
    invalid("record", set(record) == {"v", "request", *(("confirmation",) if confirmed else ()),
                                      *(("session",) if scoped else ())}
            and type(record["v"]) is int and record["v"] == 1)
    # VGS records modality, not identity; its legacy records need no caller field.
    confirmation = record.get("confirmation")
    form = "method" if isinstance(confirmation, dict) and "method" in confirmation else "words"
    caller = ("caller",) if isinstance(confirmation, dict) and "caller" in confirmation else ()
    standing = confirm and isinstance(confirmation, dict) and confirmation.get("scope") == "standing"
    scope = ("scope", "key", "setting") if standing else ("scope",) if scoped else ()
    fields = {"request": ("ref", "at", "text")}
    if confirmed:
        fields["confirmation"] = ("ref", "at", form, *caller, *scope)
    for part, keys in fields.items():
        invalid(part, isinstance(record[part], dict) and set(record[part]) == set(keys))
        for key in keys:
            invalid(part + "." + key, isinstance(record[part][key], str))
    invalid("confirmation.caller", not confirmed or confirmation.get("caller", "unproved") == "unproved")
    invalid("confirmation.method", form == "words" or confirmation["method"] in METHODS)
    if standing:
        invalid("confirmation.scope", not scoped and form == "method")
        invalid("confirmation.key", STANDING_KEY.fullmatch(confirmation["key"]))
        invalid("confirmation.setting", confirmation["setting"] == STANDING_SETTING)
    if scoped:
        session = record["session"]
        invalid("session", isinstance(session, dict) and set(session) == {"id", "name", "main", "lease"})
        for field in session:
            invalid("session." + field, isinstance(session[field], str))
        identity = SESSION_ID.fullmatch(session["id"])
        invalid("session.id", identity)
        invalid("session.name", session["name"] == "Jarvis Voice " + identity[1])
        invalid("session.main", bool(session["main"]))
        invalid("session.lease", Path(session["lease"]).is_absolute()
                and Path(session["lease"]).name == identity[1] + ".json")
        invalid("confirmation.scope", confirmation["scope"] == "session" and form == "method")
    for part in fields:
        invalid(part + ".ref", REFERENCE.fullmatch(record[part]["ref"]))
    for part in fields:
        invalid(part + ".at", nanoseconds(record[part]["at"]) is not None)
    invalid("request.text", record["request"]["text"].strip())
    if not confirmed:
        return record
    invalid("confirmation.words", form == "method" or confirmation["words"].strip())
    # One record row may hold both turns, so the references may match and the times be equal.
    if not (scoped or standing) and nanoseconds(confirmation["at"]) < nanoseconds(record["request"]["at"]):
        raise Refusal("confirmation-early", "")
    if form == "words" and not confirms(confirmation["words"]):
        raise Refusal("confirmation-unclear", "")
    return record


def checked_answer(path):
    record = read_record(path)
    invalid("record", set(record) == {"v", "key", "question", "digest", "answer", "confirmation"}
            and type(record["v"]) is int and record["v"] == 1)
    for field in ("key", "question", "digest", "answer"):
        invalid(field, isinstance(record[field], str))
    invalid("key", ENVELOPE_ID.fullmatch(record["key"]))
    invalid("question", ENVELOPE_ID.fullmatch(record["question"]))
    invalid("digest", re.fullmatch(r"[0-9a-f]{64}", record["digest"]))
    invalid("answer", record["answer"] in ("yes", "no"))
    confirmation = record["confirmation"]
    invalid("confirmation", isinstance(confirmation, dict) and set(confirmation) == {"ref", "at", "method"})
    for field in ("ref", "at", "method"):
        invalid("confirmation." + field, isinstance(confirmation[field], str))
    invalid("confirmation.ref", REFERENCE.fullmatch(confirmation["ref"]))
    invalid("confirmation.at", nanoseconds(confirmation["at"]) is not None)
    invalid("confirmation.method", confirmation["method"] in METHODS)
    return record


def spoken_question(row, now):
    marker, wait = row.get("delivery_id"), row.get("wait")
    if (row.get("kind") != "ask" or row.get("from") != "overseer" or row.get("to") != "owner"
            or row.get("reserved") is not True or row.get("options") != ["yes", "no"]
            or row.get("ask_type", "decision") != "decision" or row.get("draft") is not None
            or not isinstance(marker, str) or not SPOKEN_ASK.fullmatch(marker)
            or type(wait) is not int or wait < 5):
        return None
    text, deadline = row.get("text"), row.get("deadline")
    if not isinstance(text, str) or not 1 <= len(text) <= 600 or not isinstance(deadline, str):
        return None
    expires = nanoseconds(deadline)
    if expires is None or expires <= now * 10 ** 9:
        return None
    return {"id": row["id"], "text": text, "digest": hashlib.sha256(text.encode("utf-8")).hexdigest(),
            "expires_at": deadline}


def standing_settings():
    """VGS's user layer, as set by shell/Commons/Paths.qml and shell/Core/Config.qml."""
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    return Path(os.path.abspath(config)) / "vgshell/shell.json" if config.is_absolute() else None


def saved_standing(path, confirmation):
    """Read the existing shell setting even when VGS is down. The saved confirmation binds one grant."""
    try:
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK), encoding="utf-8") as source:
            if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
                return False
            config = json.load(source)
    except (OSError, ValueError, RecursionError):
        return False
    plugins = config.get("plugins") if isinstance(config, dict) else None
    if not isinstance(plugins, list):
        return False
    jarvis = [plugin for plugin in plugins if isinstance(plugin, dict) and plugin.get("id") == "vgs.jarvis"]
    grants = jarvis[0].get("alwaysAllow") if len(jarvis) == 1 else None
    if not isinstance(grants, list):
        return False
    rows = [row for row in grants if isinstance(row, dict) and row.get("grant") == confirmation["key"]]
    if len(rows) != 1 or not isinstance(rows[0].get("label"), str):
        return False
    saved = rows[0].get("confirmation")
    return (isinstance(saved, dict) and set(saved) == {"ref", "at", "method"}
            and saved["ref"] == confirmation["ref"] and saved["method"] == confirmation["method"]
            and isinstance(saved["at"], str) and nanoseconds(saved["at"]) == nanoseconds(confirmation["at"]))


def live_session(session, main):
    """VGS's private lease admits this send; revocation cannot recall an admitted send.

    One lease content read and one process stat read per attempt. The boot
    identity is cached once per command; metadata checks cover only the file
    and its immediate parent, so a fresh grant's path cannot revive old work.
    """
    global BOOT_ID
    try:
        if session["main"] != main:
            return False
        path = Path(session["lease"])
        directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            mode = os.fstat(directory)
            if mode.st_uid != os.geteuid() or stat.S_IMODE(mode.st_mode) != 0o700:
                return False
            descriptor = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
            with os.fdopen(descriptor, "rb") as source:
                mode = os.fstat(source.fileno())
                if (not stat.S_ISREG(mode.st_mode) or mode.st_uid != os.geteuid()
                        or stat.S_IMODE(mode.st_mode) != 0o600):
                    return False
                lease = json.loads(source.read(RECORD_BYTES + 1))
        finally:
            os.close(directory)
        if not isinstance(lease, dict) or type(lease.get("v")) is not int or lease["v"] != 1:
            return False
        if lease.get("id") != session["id"] or lease.get("main") != session["main"]:
            return False
        owner = lease.get("owner")
        if (not isinstance(owner, dict) or type(owner.get("pid")) is not int or owner["pid"] <= 0
                or not isinstance(owner.get("start"), str) or not re.fullmatch(r"[0-9]+", owner["start"])):
            return False
        if BOOT_ID is None:
            boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
            if not SESSION_ID.fullmatch("vgs-voice:" + boot):
                return False
            BOOT_ID = boot
        if owner.get("boot") != BOOT_ID:
            return False
        fields = Path("/proc/%d/stat" % owner["pid"]).read_text().rsplit(")", 1)[1].split()
        return fields[0] not in ("Z", "X") and fields[19] == owner["start"]
    except (OSError, ValueError, AttributeError, IndexError):
        return False


def confirms(words):
    """A line `forward`, or a whole text `yes`, each after trimming, case folding and one trailing . or !"""
    def plain(text):
        text = text.strip().casefold()
        return text[:-1] if text.endswith((".", "!")) else text
    if len(words) > WORDS_LIMIT:
        return False
    return plain(words) == "yes" or any(plain(line) == "forward" for line in words.split("\n"))


class Outbox:
    """forward.json in the home's state DIRECTORY, beside its session record, under its own lock.

    `first` is the main to-overseer's first id, so a replaced mailbox is
    seen; each entry's `after` is the logical count past which its answer
    lies, None before its first send.
    """

    def __init__(self, home, directory):
        self.home = home
        self.path = directory / "forward.json"

    def read(self):
        try:
            value = json.loads(self.path.read_text())
        except FileNotFoundError:
            return {"v": 1, "home": self.home, "first": None, "collection": None, "last_answer": None, "entries": []}
        except (OSError, ValueError) as error:
            raise Refusal("outbox-unreadable", str(error)) from error
        if not (isinstance(value, dict) and value.get("v") == 1 and value.get("home") == self.home
                and isinstance(value.get("entries"), list)
                and all(isinstance(entry, dict) and isinstance(entry.get("key"), str) for entry in value["entries"])):
            raise Refusal("outbox-unreadable", "format")
        return value

    @contextmanager
    def locked(self):
        """The current outbox; what the block leaves in it is saved atomically, unless it raises."""
        self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (self.path.parent / "forward.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            state = self.read()
            yield state
            watch.atomic_json(self.path, state)


def entry_state(entry):
    if entry.get("closed_at") is not None:
        return "closed"
    if entry.get("forwarded") is None:
        return "queued"
    return "read" if entry.get("read") else "delivered"


def kept(entry, now):
    """True for an open entry, or a closed one inside CLOSED_KEEP_DAYS, which still refuses and reports."""
    return entry_state(entry) != "closed" or now - entry["closed_at"] < CLOSED_KEEP_DAYS * 86400


def find(state, key):
    return next((entry for entry in state["entries"] if entry["key"] == key), None)


def close(entry, now, cause=None):
    """A closed entry keeps only what answered-already, or its unseen answer's event, needs."""
    for field in list(entry):
        if field not in ("key", "request"):
            del entry[field]
    entry["closed_at"] = now
    if cause is not None:
        entry["cause"] = cause


def answer_expired(entry, now):
    return now - entry["delivered_at"] >= ANSWER_WAIT_DAYS * 86400


def replaced(state, first):
    """Record the main to-overseer's FIRST id; True when it names another mailbox.

    A replaced mailbox restarts its logical lines, so every open entry reads
    it whole.
    """
    if state["first"] and first != state["first"]:
        for entry in state["entries"]:
            if entry_state(entry) != "closed" and entry.get("after") is not None:
                entry["after"] = 0
                entry["spoken_after"] = 0
                entry.pop("question", None)
        state["first"] = first
        return True
    state["first"] = first
    return False


def host_call(role, deadline, script, args, data=None, reached=None):
    """Synchronous SSH call to the main, shared by forwards and a satellite's owner-ask operations.

    REACHED is a stderr line SCRIPT prints on the main before its work: a
    timeout after that line is MAIN_SLOW, and one before it UNREACHABLE."""
    remaining = deadline - time.monotonic()
    if remaining < 1:
        return UNREACHABLE, "budget-spent"
    try:
        command = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=%d" % CONNECT_SECONDS]
        control_dir = Path.home() / watch.SSH_CONTROL_CACHE
        if (control_dir.is_absolute() and len(os.fsencode(control_dir)) <= watch.SSH_CONTROL_DIR_MAX_BYTES
                and not watch.SSH_CONTROL_DIR_UNSAFE.search(str(control_dir))):
            control_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
            control_dir.chmod(0o700)
            control_path = str(control_dir).replace("%", "%%")
            command.extend(["-o", "ControlMaster=auto", "-o", "ControlPersist=60",
                            "-o", f'ControlPath="{control_path}/%C"',
                            "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"])
        command.extend([role.dest, "bash -c " + shlex.quote(script) + " forward " +
                        " ".join(map(shlex.quote, [role.home, *args]))])
        result = watch.run(command, data=data, operation="forward-host", timeout=remaining)
    except OSError as error:
        return "send-failed", str(error)
    except watch.Failure as error:
        if error.record["key"][1] == "timeout":
            # watch.run preserves the TimeoutExpired stderr as bytes.
            partial = (getattr(error.__cause__, "stderr", None) or b"").decode(errors="replace")
            return (MAIN_SLOW if reached is not None and reached in partial.split("\n") else UNREACHABLE), "timeout"
        return "send-failed", error.record["detail"]
    if result.returncode == 255:
        return UNREACHABLE, result.stderr.strip().split("\n", 1)[0]
    return "ok", result


class Forwarder:
    def __init__(self, bash, home, directory):
        self.bash, self.home = bash, home
        self.settings = watch.config(bash, home)
        self.role = watch.role(self.settings)
        self.destination = self.settings["JARVIS_MAIN_HOST"]
        confirmation = self.settings["JARVIS_FORWARD_CONFIRM"]
        self.forward_confirm = confirmation if confirmation in ("off", "on") else "invalid"
        self.spoken_approval = "on" if self.settings.get("JARVIS_SPOKEN_APPROVAL") == "on" else "off"
        self.outbox = Outbox(home, directory)
        self.deadline = time.monotonic() + DRAIN_SECONDS
        self.reach = None
        self.main_spoken = False

    def satellite(self):
        if self.role.kind == "main":
            raise Refusal("role-main", "")

    def active_standing(self, grant):
        """Verify the grant in the shell settings file selected by its originating forward."""
        if self.forward_confirm != "on":
            return False
        scope = (self.home + "\n" + self.destination).encode()
        key = "fleet.forward:" + hashlib.sha256(scope).hexdigest()
        confirmation = grant["confirmation"]
        return confirmation["key"] == key and saved_standing(grant["path"], confirmation)

    def host(self, script, args, data=None):
        """One call on the main: ("ok", result), or (cause, first diagnostic line)."""
        return host_call(self.role, self.deadline, script, args, data)

    @staticmethod
    def refusal(result, fallback):
        """A host call's refusal as (cause, first diagnostic line); FALLBACK names an unknown one."""
        error = watch.child_failure("forward-host", result)
        _, category, code = error.record["key"]
        cause = code if category == "refusal" and code in HOST_CAUSES else fallback
        return cause, error.record["detail"].split("\n", 1)[0][:200]

    def probe(self, outcome, detail):
        """Hold this call's reach as the run's; only the watch-loop's `forward-drain --collection` records it."""
        reachable = outcome == "ok"
        self.reach = {"reachable": reachable, "cause": None if reachable else UNREACHABLE,
                      "detail": None if reachable else detail}

    def read_header(self):
        outcome, result = self.host(HOST_READ, [HEADER_ONLY, "", self.spoken_approval])
        self.probe(outcome, result)
        return outcome, result

    def approval_mode(self, state):
        return ("on" if self.spoken_approval == "on" and self.role.kind != "invalid"
                and (self.role.kind == "main" or (state.get("collection") or {}).get("spoken_main") == self.destination)
                else "off")

    def take_cursor(self, keys):
        """Give the entries KEYS the main's current to-overseer end as their answer cursor.

        It is read before their first send, and an answer follows its
        directive, so a read from there misses none of theirs. Returns None,
        or the (cause, detail) that stopped it.
        """
        outcome, result = self.read_header()
        if outcome != "ok":
            return outcome, result
        if result.returncode:
            return self.refusal(result, "send-failed")
        header = watch.mailbox_header(result.stdout.split("\n", 1)[0])
        if not header:
            return "read-failed", "header-unread"
        with self.outbox.locked() as state:
            replaced(state, header[1])
            for entry in state["entries"]:
                if entry["key"] in keys and entry.get("after") is None:
                    entry["after"] = header[0]
                    entry["spoken_after"] = header[0]
        return None

    def send(self, keys=None):
        """Deliver each queued entry, oldest first, stopping at an unreachable main."""
        queued, refused = [], {}
        now = watch.epoch()
        for entry in self.outbox.read()["entries"]:
            if entry_state(entry) != "queued" or (keys is not None and entry["key"] not in keys):
                continue
            destination = entry.get("destination")
            if destination != self.destination:
                # A legacy row gives no evidence of which main was approved.
                refused[entry["key"]] = "destination-changed" if destination else "destination-unrecorded"
            elif (entry.get("last_attempt") is None
                  or now - entry["last_attempt"]["at"] >= watch.FORWARD_EVERY_SECS):
                queued.append(entry)
        if refused:
            with self.outbox.locked() as state:
                for entry in state["entries"]:
                    if entry["key"] in refused and entry_state(entry) == "queued":
                        close(entry, now, refused[entry["key"]])
        if not queued:
            return
        fresh = {entry["key"] for entry in queued if entry.get("after") is None}
        stopped = self.take_cursor(fresh) if fresh else None
        unreachable = False
        for entry in queued:
            if ((entry.get("session") and not live_session(entry["session"], self.destination))
                    or (entry.get("standing") and not self.active_standing(entry["standing"]))):
                with self.outbox.locked() as state:
                    current = find(state, entry["key"])
                    if current is not None and entry_state(current) == "queued":
                        close(current, watch.epoch(), "stop")
                continue
            # Cursor failure and an earlier unreachable send must not bypass
            # revocation of any later entry. Consent is checked here at each
            # send boundary, after any blocking cursor read.
            if stopped is not None:
                self.record([entry], *stopped)
                continue
            if unreachable:
                continue
            outcome, result = self.host(HOST_FORWARD, [self.spoken_approval, "--delivery-id", entry["key"]], entry["text"])
            self.probe(outcome, result)
            if outcome != "ok":
                self.record([entry], outcome, result)
                if outcome == UNREACHABLE:
                    unreachable = True
                continue
            receipt = watch.send_receipt(result, entry["key"])
            if receipt:
                self.record([entry], None, None, *receipt)
            else:
                self.record([entry], *self.refusal(result, "send-failed"))

    def record(self, entries, cause, detail, forwarded=None, repeated=False):
        at = watch.epoch()
        with self.outbox.locked() as state:
            for each in entries:
                entry = find(state, each["key"])
                if entry is None or entry_state(entry) != "queued":
                    continue
                entry["attempts"] = entry.get("attempts", 0) + 1
                entry.update(last_attempt={"at": at, "cause": cause}, cause=cause, detail=detail)
                if forwarded is not None:
                    entry.update(forwarded=forwarded, delivered_at=at, detail=None)
                if repeated:
                    # The directive landed at an unknown earlier point, perhaps
                    # before this entry's cursor: read its answer from the start.
                    entry["after"] = 0

    def read_main(self):
        """The main's answers and reader receipts, read while an open entry may have landed.

        A queued entry may have landed once a send was attempted, its
        receipt lost, so its answer is read too and closes it.
        """
        state = self.outbox.read()
        now = watch.epoch()
        # A different main cannot supply an answer, so expire those rows locally.
        expired = {entry["key"] for entry in state["entries"] if entry_state(entry) in ("delivered", "read")
                   and "destination" in entry and entry["destination"] != self.destination
                   and answer_expired(entry, now)}
        if expired:
            with self.outbox.locked() as current:
                for entry in current["entries"]:
                    if entry["key"] in expired and entry_state(entry) in ("delivered", "read"):
                        close(entry, now, "answer-unseen")

        # Bound forwards only read the mailbox they were sent to. An older
        # delivered row keeps its existing read path because it cannot retry.
        keys = {entry["key"] for entry in state["entries"] if entry_state(entry) != "closed"
                and entry.get("after") is not None and entry.get("attempts", 0) > 0
                and (entry.get("destination") == self.destination
                     or ("destination" not in entry and entry_state(entry) != "queued"))}
        if not keys:
            return
        after = min(min(entry["after"], entry.get("spoken_after", entry["after"]))
                    if self.spoken_approval == "on" else entry["after"]
                    for entry in state["entries"] if entry["key"] in keys)
        outcome, result = self.host(HOST_READ, [str(after), "receipts", self.spoken_approval])
        self.probe(outcome, result)
        header = receipts = None
        lines = []
        if outcome == "ok" and result.returncode:
            outcome = self.refusal(result, "read-failed")[0]
        elif outcome == "ok":
            lines = result.stdout.split("\n")
            header = watch.mailbox_header(lines[0])
            try:
                receipts = watch.mailbox_receipts(lines)
            except watch.Failure:
                # An unreadable receipts block leaves receipts None: the read is read-failed and no entry moves.
                pass
            if not (header and receipts):
                outcome = "read-failed"
        self.main_spoken = outcome == "ok" and "spoken_approval=on" in lines[receipts[0] + 1:]
        now = watch.epoch()
        with self.outbox.locked() as state:
            reading = [entry for entry in state["entries"] if entry["key"] in keys and entry_state(entry) != "closed"]
            if outcome != "ok":
                # A queued entry keeps the cause of its own send.
                for entry in reading:
                    if entry_state(entry) != "queued":
                        entry["cause"] = outcome
                return
            if replaced(state, header[1]):
                return
            index, cursor, _, listed = receipts
            # Keep the first final answer per key, and each request's oldest open question.
            answers, questions = {}, {}
            for place, row in enumerate(json.loads(line) for line in lines[1:index] if line):
                if row.get("kind") == "notice" and not row.get("progress") and isinstance(row.get("re_delivery_id"), str):
                    answers.setdefault(row["re_delivery_id"], (place, row))
                elif self.main_spoken and (question := spoken_question(row, now)) is not None:
                    questions.setdefault((row.get("re_delivery_id"), row.get("ref")), (row["line"], question))
            directives = {directive: line for line, directive, _ in listed}
            latest = None
            for entry in reading:
                if entry["key"] in answers:
                    place, answer = answers[entry["key"]]
                    if latest is None or place > latest[0]:
                        latest = (place, {"request": entry["request"], "forwarded": entry.get("forwarded"),
                                          "answer": answer["id"], "at": answer["at"]})
                    retained = {"request": entry["request"], "request_at": canonical_at(entry["request_at"]),
                                "key": entry["key"], "forwarded": entry.get("forwarded"),
                                "answer": answer["id"], "at": answer["at"], "text": answer["text"],
                                "closed_at": iso(now), "expires_at": iso(now + CLOSED_KEEP_DAYS * 86400)}
                    if answer.get("screen_only") is True:
                        retained["screen_only"] = True
                    close(entry, now)
                    entry["answer"] = retained
                    continue
                entry.setdefault("spoken_after", entry["after"])
                entry["after"] = header[0]
                if self.main_spoken:
                    open_question = questions.get((entry["key"], entry.get("forwarded")))
                    entry["spoken_after"] = open_question[0] - 1 if open_question else header[0]
                    entry["question"] = open_question[1] if open_question else None
                if entry_state(entry) == "queued":
                    continue
                line = directives.get(entry["forwarded"])
                entry["cause"] = None
                if cursor is None:
                    entry["cause"] = "receipts-missed"
                elif line is not None and line <= cursor:
                    entry["read"] = True
                elif line is not None:
                    entry["cause"] = "main-unread"
                if answer_expired(entry, now):
                    close(entry, now, "answer-unseen")
            if latest is not None:
                state["last_answer"] = latest[1]

    def events(self):
        """One forward-failed block per kept entry whose cause is in FAILURES, a closed answer-unseen one included,
        and one forward-unreachable block while the loop's last collection could not reach the main.

        The watch's pass cursor appends a printed block once, so a closed
        block prints on every drain until its keep ends, and a failed pass
        loses none. The header names the forward's key: a reused reference's
        later request is another forward, and its block another event.
        """
        state = self.outbox.read()
        now = watch.epoch()
        blocks = []
        collection = state.get("collection") or {}
        if self.role.kind == "satellite" and collection.get("reachable") is False:
            # The loop appends a header once while drains repeat it, so the
            # header names the outage and the diagnostic, which can change
            # within one outage, rides below it.
            detail = collection.get("detail")
            blocks.append(watch.event("forward-unreachable", cause=collection["cause"])
                          + (watch.line_value(detail, limit=200) + "\n" if detail else ""))
        for entry in state["entries"]:
            if kept(entry, now) and entry.get("answer"):
                blocks.append(watch.event("forward-answer", request=entry["request"], key=entry["key"],
                                          answer=entry["answer"]["answer"]))
            if kept(entry, now) and entry.get("cause") in FAILURES:
                fields = {"request": entry["request"], "key": entry["key"], "cause": entry["cause"]}
                if entry.get("detail"):
                    fields["detail"] = entry["detail"]
                blocks.append(watch.event("forward-failed", **fields))
        return "".join(blocks)

    def invalid(self):
        """An unparsable setting holds every open entry and reports it."""
        with self.outbox.locked() as state:
            for entry in state["entries"]:
                if entry_state(entry) != "closed":
                    entry.update(cause="setting-invalid", detail=None)

    def drain(self, collection=False):
        """COLLECTION marks the watch-loop's own drain, the only one whose reach status reports."""
        self.satellite()
        if self.role.kind == "invalid":
            self.invalid()
        else:
            self.send()
            self.read_main()
            if collection:
                if self.reach is None:
                    outcome, result = self.read_header()
                    self.main_spoken = (outcome == "ok" and result.returncode == 0
                                        and result.stdout.splitlines()[-1:] == ["spoken_approval=on"])
                # A forward call or a session's own drain can reach the main
                # from an environment the loop lacks. The old `probe` key
                # held such reach, so it is dropped, never read.
                with self.outbox.locked() as state:
                    state.pop("probe", None)
                    state["collection"] = dict(self.reach, at=watch.epoch(), drain=True,
                                               spoken_main=self.destination if self.main_spoken else None)
        return self.events()

    def forward(self, path, *, expected_destination=None, expected_mode=None):
        self.satellite()
        if self.role.kind == "invalid":
            raise Refusal("setting-invalid", "JARVIS_MAIN_HOST")
        if self.forward_confirm == "invalid":
            # The setting asks for the owner's step before a send, so a value
            # it cannot read sends nothing rather than dropping the step.
            raise Refusal("setting-invalid", "JARVIS_FORWARD_CONFIRM")
        # VGS Jarvis Voice judges consent before calling forward. Compare its
        # expectations against the same settings snapshot the enqueue uses.
        if expected_destination is not None and expected_destination != self.destination:
            raise Refusal("setting-changed", "field=JARVIS_MAIN_HOST")
        if expected_mode is not None and expected_mode != self.forward_confirm:
            raise Refusal("setting-changed", "field=JARVIS_FORWARD_CONFIRM")
        record = checked_record(path, self.forward_confirm == "on")
        request, confirmation = record["request"], record.get("confirmation")
        standing = None
        if confirmation and confirmation.get("scope") == "standing":
            settings_path = standing_settings()
            if settings_path is not None:
                standing = {"path": str(settings_path), "confirmation": confirmation}
            if standing is None or not self.active_standing(standing):
                raise Refusal("stop", request["ref"])
        # A forward with no confirmation turn cites none: `null` is no
        # reference or time a record can hold, and `none` no method.
        cited = confirmation or {"ref": "null", "at": "null", "method": "none"}
        # A reference reused with a new request time is a new request, with its own key.
        key = "forward-" + hashlib.sha256((self.home + "\n" + request["ref"] + "\n" +
                                           canonical_at(request["at"])).encode()).hexdigest()
        digest = hashlib.sha256(request["text"].encode()).hexdigest()
        # Every value but the last is whitespace-free; the words are one
        # ASCII-escaped JSON string, or null in the method form, last, so
        # they cannot fake a field.
        line = "forwarded-request: " + " ".join("%s=%s" % pair for pair in (
            ("satellite", watch.line_value(os.uname().nodename, True)), ("request-ref", request["ref"]),
            ("request-at", request["at"]), ("confirmation-ref", cited["ref"]),
            ("confirmed-at", cited["at"]), ("key", key),
            ("confirmation-method", cited.get("method", "words")),
            ("confirmation-text", json.dumps(cited.get("words"), ensure_ascii=True))))
        now = watch.epoch()
        with self.outbox.locked() as state:
            state["entries"] = [entry for entry in state["entries"] if kept(entry, now)]
            entry = find(state, key)
            if entry is not None and entry_state(entry) == "closed":
                raise Refusal(entry.get("cause") or "answered-already", request["ref"])
            # An open forward of this reference holds it, whatever its key.
            if any(entry_state(each) != "closed" and each["request"] == request["ref"]
                   and (each["request_sha256"], canonical_at(each["request_at"])) != (digest, canonical_at(request["at"]))
                   for each in state["entries"]):
                raise Refusal("request-conflict", request["ref"])
            if entry is None:
                # Freeze what the first confirmation covers: the bytes, key
                # and full main setting (SSH destination and absolute home).
                state["entries"].append({
                    "key": key, "request": request["ref"], "request_at": request["at"], "request_sha256": digest,
                    "destination": self.destination,
                    "confirmation": confirmation and confirmation["ref"],
                    "confirmed_at": confirmation and confirmation["at"],
                    "text": "forwarded-confirmation: caller=unproved\nrequest-text: "
                            + json.dumps(request["text"], ensure_ascii=True) + "\n\n" + line,
                    "queued_at": now, "attempts": 0,
                    "last_attempt": None, "cause": None, "detail": None, "forwarded": None,
                    "delivered_at": None, "read": False, "after": None, "closed_at": None})
                if "session" in record:
                    state["entries"][-1]["session"] = record["session"]
                if standing is not None:
                    state["entries"][-1]["standing"] = standing
        self.send([key])
        entry = find(self.outbox.read(), key)
        if entry_state(entry) == "closed":
            raise Refusal(entry.get("cause") or "answered-already", request["ref"])
        delivered = entry_state(entry) != "queued"
        if delivered:
            watch.forward_ready(self.settings, key, entry["delivered_at"])
        return {"v": 1, "request": request["ref"], "key": key, "state": "delivered" if delivered else "queued",
                "forwarded": entry.get("forwarded"), "cause": None if delivered else entry.get("cause")}

    def status(self, *, agent=False):
        if self.role.kind == "main":
            return {"v": 1, "role": "main", "forward_confirm": self.forward_confirm,
                    "spoken_approval": self.approval_mode({})}
        state = self.outbox.read()
        reach = state.get("collection") or {}
        mode = self.approval_mode(state)
        now = watch.epoch()
        requests = [{"request": entry["request"], "key": entry["key"], "state": entry_state(entry),
                     "cause": entry.get("cause"), "forwarded": entry.get("forwarded"),
                     "queued_at": iso(entry.get("queued_at")), "delivered_at": iso(entry.get("delivered_at")),
                     "attempts": entry.get("attempts", 0),
                     "question": self.live_question(entry, now) if mode == "on" else None}
                    for entry in state["entries"] if entry_state(entry) != "closed"]
        answers = sorted((entry["answer"] for entry in state["entries"]
                          if entry.get("answer") and kept(entry, now)),
                         key=lambda answer: (answer["closed_at"], answer["key"]))
        if agent and answers:
            answers = json.loads(watch.checked([self.bash, watch.lane_mail(), "agent-view"],
                                               data=json.dumps(answers), operation="agent-view"))
        return {"v": 1, "role": "satellite", "main": self.role.dest, "forward_confirm": self.forward_confirm,
                "spoken_approval": mode,
                "standing": {"forward": True, "drain": reach.get("drain")},
                "reachable": reach.get("reachable"), "checked_at": iso(reach.get("at")),
                "cause": "setting-invalid" if self.role.kind == "invalid" else reach.get("cause"),
                "last_answer": state.get("last_answer"), "requests": requests, "answers": answers}

    def submit_answer(self, path):
        record = checked_answer(path)
        if self.role.kind == "invalid":
            raise Refusal("setting-invalid", "field=JARVIS_MAIN_HOST")
        local = self.role.kind == "main"
        if not local and self.spoken_approval != "on":
            raise Refusal("approval-off", "")
        if not local:
            entry = find(self.outbox.read(), record["key"])
            if (entry is None or entry_state(entry) == "closed" or entry.get("destination") != self.destination
                    or (entry.get("question") or {}).get("id") != record["question"]):
                raise Refusal("question-unknown", "")
        confirmation = record["confirmation"]
        fields = {"computer": watch.line_value(os.uname().nodename, True), "question": record["question"],
                  "digest": record["digest"], "key": record["key"], "method": confirmation["method"],
                  "ref": confirmation["ref"], "at": confirmation["at"]}
        data = record["answer"] + "\ncaller=unproved " + " ".join(f"{key}={value}" for key, value in fields.items())
        args = ["--re", record["question"], "--spoken-answer", "local" if local else "forward", record["key"], record["digest"]]
        if local:
            try:
                result = watch.run([self.bash, "-c", HOST_ANSWER, "forward", self.home, *args], data=data,
                                   operation="forward-answer", timeout=DRAIN_SECONDS)
            except (OSError, watch.Failure):
                outcome, result = "send-failed", None
            else:
                outcome = "ok"
        else:
            outcome, result = self.host(HOST_ANSWER, args, data)
        output = {"v": 1, **{field: record[field] for field in ("key", "question", "answer")}}
        if outcome == "ok":
            receipt = watch.send_receipt(result, "spoken-answer-" + record["question"])
            if receipt is not None and not receipt[1]:
                return dict(output, state="accepted", envelope=receipt[0]), 0
            refusal = ANSWER_REFUSAL.search(result.stderr)
            if result.returncode == 2 and refusal is not None:
                raise Refusal(refusal[1], "")
            if result.returncode == 2 and "lane-mail: option-unknown=--spoken-answer" in result.stderr.splitlines():
                raise Refusal("approval-off", "")
            outcome = "send-failed"
        return dict(output, state="unconfirmed", cause=outcome), 75

    def live_question(self, entry, now):
        question = entry.get("question")
        if question is not None and entry.get("destination") == self.destination and question["expires_at"] > iso(now):
            return question
        return None

    def wait(self, key, timeout, seen=None):
        """KEY's outcome once the drain stores its answer or closes it unanswered, or its open state at TIMEOUT seconds.

        An open forward held on a cause in FAILURES is not final: a later
        drain can still deliver and answer it, so the wait goes on.
        The answer is its id, matched to `status --main`'s answers row; its
        text stays there. Returns (outcome, exit code).
        """
        self.satellite()
        deadline = None if timeout is None else time.monotonic() + timeout
        while True:
            state = self.outbox.read()
            entry = find(state, key)
            closed = entry is not None and entry_state(entry) == "closed"
            if entry is None or closed and not kept(entry, watch.epoch()):
                raise Refusal("key-unknown", "")
            outcome = {"v": 1, "key": key, "state": "failed", "answer": None, "cause": entry.get("cause")}
            if entry.get("answer"):
                if entry["answer"].get("screen_only") is True:
                    outcome["screen_only"] = True
                return dict(outcome, state="answered", answer=entry["answer"]["answer"], cause=None), 0
            if closed:
                # An entry closed before answers were kept holds neither answer nor cause.
                return dict(outcome, cause=entry.get("cause") or "answered-already"), 1
            if seen is not None and self.approval_mode(state) == "on":
                question = self.live_question(entry, watch.epoch())
                if question is not None and question["id"] != seen:
                    return dict(outcome, state="question", question=question, cause=None), 0
            remaining = None if deadline is None else deadline - time.monotonic()
            if remaining is not None and remaining <= 0:
                return dict(outcome, state=entry_state(entry)), WAIT_TIMEOUT
            time.sleep(WAIT_CHECK_SECONDS if remaining is None else min(WAIT_CHECK_SECONDS, remaining))


def interrupted(number, _):
    raise SystemExit(128 + number)


def main(args, home_state):
    """Run forward, forward-drain, forward-wait or status --main for the parsed ARGS; return the exit code.

    home_state(home) is the home's state directory, the session record's.
    """
    if args.verb == "forward-wait":
        # A caller's cancel is a status of its own, never a traceback.
        for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(number, interrupted)
    try:
        home = str(Path(args.home).resolve(strict=True))
        forwarder = Forwarder(os.environ["JARVIS_BASH"], home, home_state(home))
        if args.verb == "forward":
            answer = forwarder.forward(args.record, expected_destination=args.expected_destination,
                                       expected_mode=args.expected_mode)
            print(json.dumps(answer, separators=(",", ":")), flush=True)
            return 0 if answer["state"] == "delivered" else 75
        if args.verb == "forward-drain":
            sys.stdout.write(forwarder.drain(args.collection))
            return 0
        if args.verb in ("forward-wait", "forward-answer"):
            if args.verb == "forward-wait":
                outcome, code = forwarder.wait(args.key, args.timeout, args.question)
            else:
                outcome, code = forwarder.submit_answer(args.record)
            print(json.dumps(outcome, separators=(",", ":")), flush=True)
            return code
        print(json.dumps(forwarder.status(agent=args.agent), separators=(",", ":")), flush=True)
        return 0
    except Refusal as refusal:
        key, detail = refusal.args
        if detail.startswith("field="):
            print("jarvis-session: %s=refused cause=%s %s" % (args.verb, key, detail), file=sys.stderr)
        else:
            print("jarvis-session: %s=refused cause=%s" % (args.verb, key), file=sys.stderr)
            if detail:
                print(detail, file=sys.stderr)
        return 2
    except (OSError, ValueError, RuntimeError) as error:
        print("jarvis-session: %s=failed cause=%s" % (args.verb, watch.line_value(error, True)), file=sys.stderr)
        return 2
