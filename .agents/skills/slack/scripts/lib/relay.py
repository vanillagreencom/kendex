"""The listener: one process, every bound root, with one inbound source.
Queue mode uses the hosted receiver; Socket Mode owns one connection.

Slack sends each Events API envelope to one of an app's open connections,
with no pattern to which, so one relay holds its app's one connection for
every root on its machine and routes each message event by its channel. The
relay opens the connection with SLACK_APP_TOKEN, acknowledges each envelope
by its envelope_id as soon as its loop reads it, before the delivery, then
routes a message event to the root bound to its channel: a top-level
message, or an owner reply in any thread. One reader owns socket sends and
queues acknowledged envelopes. The worker owns journal, API and mailbox
calls, so their waits cannot block acknowledgements or pong replies.

The worker also answers the optional slash commands, through the one
COMMANDS table, and the Home tab: /lanes and /asks with the output of the
command line their setting names, /report with one directive to
SLACK_REPORT_ROOT's mailbox, each as one ephemeral reply to the payload's
response_url; an app_home_opened event publishes SLACK_HOME_COMMAND's
output as the opener's Home tab. SLACK_OWNERS gates both. Neither has a
catch-up: a command acknowledged and then lost to a stop is gone, and the
owner types it again.

An event moves no position. It writes no `seen` or `thread` line; the
catch-up writes both, and a start with no seeds writes the `seen` line of
the binding moment. The catch-up runs on the first poll after every connect
and reconnect, and on the next poll after an event whose delivery was
refused. Each root keeps refused live events in memory and retries them on
every poll, independently of the history lookback, until delivery succeeds
or Slack reports that their parent no longer exists.
It reads the
channel's history from the journal's position after initial discovery within
SLACK_THREAD_DAYS, delivers the top-level messages past the position, and
reads every open ask and every recently active thread, including parents
older than the history lookback. A refused thread read does not block the
other threads or outbound mail; a temporary refusal leaves catch-up due
on the next poll. So a message sent while the relay was disconnected, one whose
envelope never arrived, and one acknowledged before a stop cut its delivery
off land on a catch-up within that lookback, and lane-mail's delivery id judges any repeat.
The connection opens before the catch-up reads, so no message falls between
them. A rate limit ends a catch-up, which the first poll past Slack's
Retry-After resumes, newest thread first, past the threads it read.

Each poll, every SLACK_POLL_SECONDS, per root: re-resolve the owners when
the setting moved, retry pending live deliveries and run the catch-up when
due, then read the mailbox's events and post the owner-bound envelopes.
Use any remaining reaction calls to mark earlier deliveries and swap the
receipt marks of messages the overseer has read.

An owner message delivered as a directive or an answer carries a receipt
mark, a reaction and never a message: SEEN once it lands in the mailbox,
READ once the overseer's to-lane.cursor passes it. The journal judges each
mark on delivery and later polls, so a stop between the delivery and its
mark leaves the mark to a later poll. A delivery attempts eyes once when
the method and budget allow. New refusals wait for a later poll, and
permanent refusals are journaled and leave the backlog.

A first start seeds Slack once, from the binding moment, before its first
delivery, so a channel's earlier history is never delivered. It seeds the
mailbox before its first mailbox post, from the store's committed position:
each box's count of complete lines and its first id. A notice or answer on
a line at or below that count is never posted, and one appended after it
posts whatever second it is stamped in. A poll reads that position before
its deliveries, and so does the first pass that drains queued owner
messages, once; an owner message's own delivery never reads it. The
position read validates no envelope, so a damaged line defers no seed, and
a mailbox read that refuses holds posts alone, never an owner's message. A
position read that refuses all the same leaves the mailbox seed to the
first poll it succeeds on, and mail appended before that poll is not
posted. A journal seeded before positions keeps its clock floor. Open asks
are posted whatever their age inside SLACK_THREAD_DAYS, since they still want
an answer. A reserved ask, which no default closes, is posted once more in
its thread, naming the owner, on the first poll past its deadline while it
stays open; the journal's `overdue` line keeps that post from ever repeating.

Each root checks its presence pair at every poll through the settings reader
when its settings files change. Other settings need slack setup or a restart.
While SLACK_JARVIS_SESSION_FILE is younger than SLACK_JARVIS_SESSION_MAX_AGE a Jarvis session
answers the overseer, and the relay holds mailbox posts except replies to
messages the owner typed in the channel, which still post in their threads,
a notice whose --ref names a /report directive, which posts as a new
message, and forwarded notices allowed by the Slack steering contract.
The orch watch's report notice takes the ordinary hold route. The watch
sends none during ORCH_REPORT_QUIET_HOURS.
Reading the channel goes on. A reload that renames the file keeps the
replaced one: the hold stands while either is fresh, and the replaced file
is dropped once the new one is fresh or the replaced one stale. An emptied
setting ends the hold. When the file goes stale or
absent the relay resumes. The Jarvis session's watch writes, as one bare integer
in tmp/lane-mail/overseer/to-overseer.seen, the mailbox line count its passes
read once the session has drained the batch that carried them. A resume
skips notices and asks, including closed asks, on lines at or below that count, with no post and
no mention, and journals their ids. Later ones and replies eligible during
the hold still post. Quiet forwarded notices stay out of the resume's
skipped ids. A legacy unkeyed final on a quiet forward still posts on resume.
A missing or unreadable seen file skips nothing. The count is
clamped to the lines listed. Held answers
still post; closure records update thread state independently of post age.
`slack post --mention` checks the root's OS hold lock, including a renamed
file's hold. Its current presence file also holds a post between polls.

A relay imports its modules once, so a package update reaches a running relay
only through a new image. The relay fingerprints its code at start and again
on every poll. A reading that differs from the start one and matches the poll
before it is an update whose writer has finished: the poll completes, the
connection closes, the envelopes already acknowledged are delivered, and the
relay re-executes its launcher in the same process, which reads the settings
again as a fresh start does. A half-written update changes between two polls
and is never loaded. The reload waits while the relay reconnects, since the
new image's start would be refused in an outage, and while a refused live
delivery is held, since Slack resends no acknowledged envelope and the new
image's catch-up misses a reply under a thread past its lookback.
"""

from __future__ import annotations

import datetime
import hashlib
import json
import os
import queue
import re
import runpy
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from itertools import chain, islice
from pathlib import Path
from typing import Callable, Dict, Iterable, List, NoReturn, Optional, Set, Tuple, Union

from api import MARKDOWN_LIMIT, RETRIES, Slack, markdown_checked
from mailbox import (
    CommandSetupError, EventMembers, EventView, LANE_MAIL_TIMEOUT_SECONDS, MAILBOX_READ_FILES, MAILBOX_SCRIPTS,
    LaneMail, ScratchKeys, run_bounded,
)
from markup import Verbatim, continuations, escape, outbound, plain
from refusals import LockRefusal, Refusal, keyed, notice, print_refusal
from secret import check as secret_check
from secret import checked_file
from settings import CALLER_ENV, JARVIS_SESSION, RENAMED_SETTINGS, Presence, Settings, load_post_identity, load_presence
from store import (
    MARK_GIVEN_UP,
    PRESENTATION_CLOSED_BEFORE_POST,
    READ,
    SEEN,
    Binding,
    ClockFloor,
    Journal,
    RelayLock,
    LOCK,
    JARVIS_LOCK,
    State,
    Thread,

    ask_issue_id,
    compact,
    format_at,
    parse_at,
    presentation_root,
    read_binding,
    read_journal,
    read_status,
    save_file,
    write_binding,
    write_status,
)
from websocket import Closed, WebSocket

# Reload keeps the process alive; internal warning state must not reach
# configured commands or the root settings reader.
STATUS_RENAMED = os.environ.pop("_KENDEX_SLACK_RENAMED_STATUS", "0") == "1"
CALLER_ENV.pop("_KENDEX_SLACK_RENAMED_STATUS", None)

ROUTED_SUBTYPES = {None, "file_share", "thread_broadcast"}
# The package's code: the launcher and the modules it loads.
SCRIPTS = Path(__file__).resolve().parents[1]
LAUNCHER = SCRIPTS / "slack"
# The root's overseer generation, read from its fleet record as data.
GENERATION_READ = r'''
. "$1" || exit 1
fleet="$(mailbox_fleet_record full "$2")" || exit 1
exec jq -r '.controller.generation // 0' -- "$fleet"
'''
# Seconds the relay waits for Slack's `hello` on a new connection.
HELLO_SECONDS = 10
# Seconds of silence on the connection before it pings, and as many again
# before it reads itself as dropped: `WebSocket.recv` judges both.
IDLE_SECONDS = 30
# The wait before a failed connect is tried again, doubled per failure up to
# the second figure; a drop is answered with a connect at once.
RETRY_FIRST_SECONDS = 1
RETRY_MAX_SECONDS = 60
# Seconds a relay may stay reconnecting before `listen --status` reads it as
# failing: two of the longest waits between connects.
RECONNECT_BOUND_SECONDS = 2 * RETRY_MAX_SECONDS
# Seconds between reads of the channels the relay's own app is in. Every
# relay of one workspace app shares users.conversations' Tier 3 limit, 50+
# per minute (https://docs.slack.dev/reference/methods/users.conversations),
# so one read a minute leaves room for fifty relays and keeps an idle poll
# free of Slack calls.
MEMBERSHIP_SECONDS = 60
NOT_OWNER = "Only the channel's owners steer this session; this message is not routed."
NO_TEXT = "Only text and files are routed; this message has neither."
NOT_OWNER_COMMAND = "Only the relay's owners run its commands; nothing ran."
REPORT_TEXT = "The owner typed /report in Slack: send a progress report now."
# Slack wants a slash command acknowledged within 3 seconds, which the
# reader's acknowledgement meets; the worker answers through the payload's
# response_url (https://docs.slack.dev/interactivity/implementing-slash-commands).
# A configured command runs this many seconds before TERM and then KILL reach
# its process group; `run_bounded` states the stop's further bound, and the
# whole hold stays far inside the stall bound.
COMMAND_SECONDS = 10
# Four UTF-8 bytes per display character plus one read-chunk formatting
# margin. Each stream has this byte cap, before decoding or secret checking.
COMMAND_OUTPUT_BYTES = 4 * MARKDOWN_LIMIT + 4096
# chat.postMessage's recommended bound on a message's `text`, which a
# response_url reply carries (https://docs.slack.dev/reference/methods/chat.postMessage).
REPLY_CHARS = 4000
# A home view holds at most 100 blocks
# (https://docs.slack.dev/reference/views/home-tab-views) and a section's
# text at most 3000 characters
# (https://docs.slack.dev/reference/block-kit/blocks/section-block).
HOME_BLOCKS = 100
SECTION_CHARS = 3000
# Jarvis uses this stdout header for successful renders and legacy cause-only responses.
OWNER_ASKS_HEADER = "kendex-owner-asks-v1\n"
# A trigger_id keys /report's delivery. Slack documents no stability across
# a redelivery; one with whitespace or none at all is no key.
TRIGGER = re.compile(r"[0-9A-Za-z._-]{1,255}")
# The delivery id of a /report directive is its trigger_id under this
# prefix. `report` writes it and `RootRelay.routes` reads it as typed in
# Slack, so a notice whose --ref names the directive posts, held or not.
# The orch watch's report notice names no directive: an ordinary notice.
COMMAND_KEY = "command:"
OVERDUE_HISTORY_UNKNOWN = "overdue-history-unknown"
OVERDUE_ASK_TITLE = "Overdue, no default. Owner Task from "
# Jarvis keys each answer its session sends, the owner's words or its own
# ruling, with this prefix so its watch can pass over its own sends. Those
# words are a chat answer, as an unkeyed answer's are, never a program's
# record, so the ask's thread shows them.
JARVIS_ANSWER_KEY = "jarvis-answer-"
FORWARD_NOTICE_DELAY_SECONDS = 10 * 60
# A forwarded owner directive: a satellite Jarvis's `jarvis-session forward`
# sends the request under this delivery key, its text ending in one
# provenance line of these fields in this order. The request time decides
# when the answer needs Slack. The framing supplies the quoted request.
# Confirmation fields identify the provenance format. The satellite's
# `forward` and the main session judge the citation and the words.
# A forward sent without confirmation uses method `none` and null fields.
FORWARD_KEY = re.compile(r"forward-[0-9a-f]{64}")
FORWARD_LINE = re.compile(
    r"forwarded-request: satellite=(?P<satellite>\S+) request-ref=(?P<request_ref>\S+)"
    r" request-at=(?P<request_at>(?P<asked_second>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})(?:\.[0-9]{1,9})?Z)"
    r" confirmation-ref=(?P<confirmation_ref>\S+)"
    r" confirmed-at=(?P<confirmed_at>\S+) key=(?P<key>forward-[0-9a-f]{64})"
    r" confirmation-method=(?P<method>words|voice|physical|none) confirmation-text=(?P<words>\".*\"|null)")
# The framing `forward` puts above the provenance line since its caller
# became explicit: the request as one ASCII-escaped JSON string. A forward
# without it is legacy, its whole text the request.
FORWARD_FRAMING = "forwarded-confirmation: caller=unproved"
FORWARD_REQUEST = re.compile(r"request-text: (\".*\")")

# Slack's answer when each method finds the reaction already in the desired state.
MARK_SETTLED = {"reactions.add": "already_reacted", "reactions.remove": "no_reaction"}

# Use the lower reactions tier at the default 15-second cadence:
# https://docs.slack.dev/reference/methods/reactions.remove/ (Tier 2, 20+/min)
# https://docs.slack.dev/reference/methods/reactions.add/ (Tier 3, 50+/min)
MARK_CALLS_PER_POLL = 5

# Slack's reaction method references above identify malformed requests,
# missing scope and deleted messages. Mutable channel, thread and item
# states and ambiguous access or target refusals stay eligible for retry.
MARK_PERMANENT = {
    "bad_timestamp",
    "invalid_arg_name", "invalid_arguments", "invalid_array_arg", "invalid_charset",
    "invalid_form_data", "invalid_name", "invalid_post_type", "message_not_found",
    "missing_argument", "missing_post_type", "missing_scope", "no_item_specified",
}

# A thread read: the `oldest` it was read from, None for the whole thread,
# and the messages it returned.
Page = Tuple[Optional[str], List[Dict]]


def listen(roots: List[Path], settings: Settings, api: Slack, once: bool) -> int:
    """Own the worker's deadline even while startup or DNS cannot return."""
    bound = settings.poll_seconds + RECONNECT_BOUND_SECONDS
    condition = threading.Condition()
    stage, completed = "startup", time.monotonic()
    outcome: list = []

    def progress(current: str, done: bool = False) -> None:
        nonlocal stage, completed
        with condition:
            stage = current
            if done:
                completed = time.monotonic()
            condition.notify()

    def work() -> None:
        try:
            api.progress = progress
            relay = Relay(roots, settings, api)
            relay.progress = progress
            result = relay.run(once)
        except BaseException as err:
            result = err
        with condition:
            outcome.append(result)
            condition.notify()

    threading.Thread(target=work, daemon=True).start()
    with condition:
        while not outcome:
            age = time.monotonic() - completed
            remaining = bound - age
            if remaining <= 0:
                # A stuck worker cannot run cleanup. A normal exit can also
                # wait on its children, so end the whole process here.
                print(keyed("worker-stalled", f"{stage} age={age:.3f}s bound={bound}s"), file=sys.stderr, flush=True)
                os._exit(2)
            condition.wait(remaining)
    if isinstance(outcome[0], BaseException):
        raise outcome[0]
    return outcome[0]


def at_epoch(at: str) -> float:
    """An envelope's `at` as epoch seconds; lane-mail wrote it."""
    try:
        return parse_at(at)
    except ValueError as err:
        raise Refusal("lane-mail-failed", f"envelope at={at}") from err


def resolve_owner_ids(api: Slack, owners: List[str]) -> Dict[str, str]:
    ids = {}
    for email in owners:
        try:
            answer = api.get("users.lookupByEmail", email=email)
        except Refusal as err:
            if err.key == "slack-api-failed" and err.error == "users_not_found":
                raise Refusal("slack-owner-unknown", f"{email} fix=set SLACK_OWNERS to addresses this workspace knows") from err
            raise
        ids[email] = str(answer["user"]["id"])
    return ids


def clock_before(floor: ClockFloor, envelope: Dict) -> bool:
    """Whether an envelope is at or before a journal's clock floor."""
    if not floor.at:
        return False
    at, start = at_epoch(str(envelope["at"])), at_epoch(floor.at)
    return at < start or at == start and str(envelope["id"]) in floor.ids



def local_time(at: str) -> str:
    """An `at`-shaped stamp as Slack's date token, which each reader's Slack
    shows in that reader's own time zone and clock format; the stamp is the
    fallback a client that cannot render the token shows."""
    return f"<!date^{int(at_epoch(at))}^{{date_short_pretty}} at {{time}}|{at}>"


def deadline_clause(envelope: Dict) -> str:
    """The owner's deadline wording for a task, reserved ask or decision."""
    if envelope.get("reserved") is True:
        return f"No default: this decision waits for your reply in this thread, due {local_time(str(envelope['deadline']))}."
    if envelope.get("deadline"):
        if envelope.get("ask_type") == "task":
            return f"Due {local_time(str(envelope['deadline']))}."
        if envelope.get("draft"):
            deadline = local_time(str(envelope["deadline"]))
            return f"If you do not answer by {deadline}, the message will not be sent."
        return f"It stands at {local_time(str(envelope['deadline']))} unless you reply in this thread."
    return ""


def fingerprint() -> str:
    """Which code a relay runs: 12 hex characters of one sha256 over the
    launcher, every lib/*.py and the installed mailbox reader definitions."""
    digest = hashlib.sha256()
    path = SCRIPTS / "lib"
    try:
        for path in [LAUNCHER, *sorted(p for p in (SCRIPTS / "lib").iterdir() if p.suffix == ".py")]:
            digest.update(path.read_bytes())
        for path in MAILBOX_READ_FILES:
            digest.update(path.read_bytes())
    except OSError as err:
        raise Refusal("code-unreadable", f"{path} ({err.strerror})") from err
    return digest.hexdigest()[:12]


def bounded(text: str, limit: int) -> str:
    """`text` cut to `limit` characters, the cut marked where one was made."""
    if len(text) <= limit:
        return text
    marker = f"\n[cut at {limit} characters]"
    return text[: limit - len(marker)] + marker


def withheld(name: str, cause: str) -> str:
    """What a reply or the Home tab shows in place of a failed command's output."""
    return f"{name} failed ({cause}); its output is not shown."


def home_blocks(text: str) -> List[Dict]:
    """`text` as the mrkdwn sections of a home view, within Slack's block and
    section limits."""
    text = bounded(text, HOME_BLOCKS * SECTION_CHARS)
    return slack_sections(text[i : i + SECTION_CHARS] for i in range(0, len(text), SECTION_CHARS))


def slack_sections(texts: Iterable[str]) -> List[Dict]:
    return [{"type": "section", "text": {"type": "mrkdwn", "text": text}} for text in texts]


def owner_ask_line(row: Dict, label: str, limit: Optional[int] = None) -> str:
    details = [label, escape(row["age"]), escape(row["asker"])]
    if row["state"] == "checking":
        details.append("Checking")
    link = row["link"] or next(iter(row.get("links", [])), None)
    if link:
        url = escape(link["url"].replace("|", "%7C"))
        details.append(f"<{url}|{escape(link['label'])}>")
    if row["status"]:
        details.append(escape(row["status"]))
    question = f"• {escape(row['question'])}"
    footer = "\n  " + " · ".join(details)
    summary = row.get("summary") or ""
    preview = escape(summary)
    if link and limit is not None and len(question) + len(footer) + 3 + len(preview) > limit:
        room = limit - len(question) - len(footer) - 3
        # Cut at a source character so an escaped Slack entity is never split.
        parts = []
        remaining = room - 1
        for char in summary:
            part = escape(char)
            if len(part) > remaining:
                break
            parts.append(part)
            remaining -= len(part)
        preview = "".join(parts) + "…" if room > 0 else ""
    return question + (f"\n  {preview}" if preview else "") + footer


def owner_ask_unavailable(cause: str, limit: int) -> List[str]:
    return [bounded(f"Owner Tasks unavailable. {escape(cause)}", limit)]


def owner_ask_sections(output: str, limit: int, block_limit: int, hint: str = "") -> Optional[List[str]]:
    """Fit complete rows and count every row missing from the canonical views."""
    if not output.startswith(OWNER_ASKS_HEADER):
        return None
    try:
        document = json.loads(output[len(OWNER_ASKS_HEADER):])
        if "cause" in document:
            # A relay can still be paired with an older Jarvis during a refresh.
            return owner_ask_unavailable(document["cause"], limit)
        revision = document["revision"]
        if not re.fullmatch(r"[0-9a-f]{64}", revision):
            raise ValueError("revision")
        active, snoozed = document["activeCount"], document["snoozedCount"]
        omitted = {"active": active, "snoozed": snoozed}
        if any(type(count) is not int or count < 0 for count in omitted.values()):
            raise ValueError("counts")
        heading = (f"*Owner Tasks* · Read {escape(document['observedAt'])}\n"
                   f"Revision `{revision}`\n*Active* {active} · *Set aside* {snoozed}")
        unread = document.get("unread", [])
        if not isinstance(unread, list) or any(not isinstance(warning, str) for warning in unread):
            raise ValueError("unread destinations")
        if unread:
            warning = "\n".join(escape(item) for item in unread)
            heading += "\n*Unread destinations*\n" + bounded(warning, limit // 3)
        labels = {"active": "Active", "snoozed": "Set aside"}
        lines = [(row["view"], row, owner_ask_line(row, labels[row["view"]])) for row in document["rows"]]
        if any(count < sum(view == scope for view, _, _ in lines) for scope, count in omitted.items()):
            raise ValueError("rows exceed counts")
    except (KeyError, TypeError, ValueError, AttributeError):
        return ["Owner Tasks unavailable. The configured command returned an invalid task list."]

    def omission() -> str:
        return f"\n\nOmitted rows · {omitted['active']} active · {omitted['snoozed']} set aside.{hint}"

    sections = [heading]
    for view, row, line in lines:
        omitted[view] -= 1
        reserve = len(omission()) if any(omitted.values()) else 0
        available = limit - len(sections[-1]) - 2 - (reserve if len(sections) == block_limit else 0)
        if len(sections) < block_limit:
            available = max(available, limit - (reserve if len(sections) + 1 == block_limit else 0))
        if len(line) > available:
            line = owner_ask_line(row, labels[view], available)
        if len(sections[-1]) + 2 + len(line) <= limit - (reserve if len(sections) == block_limit else 0):
            sections[-1] += "\n\n" + line
        elif len(sections) < block_limit and len(line) <= limit - (reserve if len(sections) + 1 == block_limit else 0):
            sections.append(line)
        else:
            omitted[view] += 1
    if any(omitted.values()):
        if len(sections[-1]) + len(omission()) <= limit:
            sections[-1] += omission()
        else:
            sections.append(omission().strip())
    return sections


def checked_owner_ask_sections(output: str, name: str, setting: str, limit: int,
                               block_limit: int, hint: str = "", *, failed: bool = False) -> Optional[List[str]]:
    if failed:
        if not output:
            return None
        try:
            document = json.loads(output)
        except (ValueError, RecursionError):
            return None
        if (not isinstance(document, dict) or type(document.get("v")) is not int
                or document["v"] != 1 or document.get("kind") != "unavailable"):
            return None
        cause = document.get("cause")
        if not isinstance(cause, str) or not cause:
            return None
        sections = owner_ask_unavailable(cause, limit)
    else:
        sections = owner_ask_sections(output, limit, block_limit, hint)
    if sections is not None:
        # JSON decoding can change what the command capture's secret check sees.
        try:
            if failed:
                secret_check(output.encode(), f"command={setting}")
            secret_check("\n".join(sections).encode(), f"command={setting}")
        except UnicodeEncodeError:
            return None
        except Refusal as refusal:
            print_refusal(refusal)
            return [withheld(name, refusal.key)]
    return sections


def projected_ask_link(envelope: Dict) -> str:
    binding = (envelope.get("projection") or {}).get("binding") or {}
    url = binding.get("url")
    return f"[Owner Task issue]({url})" if isinstance(url, str) and re.fullmatch(r"https://[^()\s]+", url) else ""


def ask_issue(envelope: Dict) -> str:
    link = projected_ask_link(envelope)
    if link:
        return link
    if envelope.get("tracker_posted") is True:
        return str(envelope["issue"])
    return ""


def overdue_id(ask_id: str) -> str:
    """The journal id of a reserved ask's one post past its deadline."""
    return f"{ask_id}:overdue"


def touched_at(path: str) -> Optional[float]:
    """A presence file's mtime; None for an empty setting or an absent
    file, which is no Jarvis session."""
    if not path:
        return None
    try:
        return os.stat(path).st_mtime
    except FileNotFoundError:
        return None
    except OSError as err:
        raise Refusal("jarvis-session-file-unreadable", f"{path} ({err.strerror})") from err


def presence_fresh(touched: Optional[float], presence: Presence, now: float) -> bool:
    """Whether a presence file touched at `touched` holds posts at `now`."""
    return touched is not None and now - touched < presence.jarvis_session_max_age


def jarvis_session_held(root: Path, presence: Presence, now: float) -> bool:
    """The relay's OS lock retains a renamed file's hold. The current
    file can also start a hold between polls."""
    if RelayLock(root, JARVIS_LOCK).held():
        return True
    return presence_fresh(touched_at(presence.jarvis_session_file), presence, now)


def forwarded(envelope: Dict) -> Optional[Dict[str, str]]:
    """The satellite, request text and request time for a forwarded directive."""
    text = str(envelope.get("text", ""))
    head, _, last = text.rstrip("\n").rpartition("\n")
    line = FORWARD_LINE.fullmatch(last)
    delivery_id = str(envelope.get("delivery_id", ""))
    if (envelope.get("box") != "to-lane" or envelope.get("kind") != "directive"
            or not FORWARD_KEY.fullmatch(delivery_id) or line is None or line["key"] != delivery_id):
        return None
    request = head.rstrip("\n")
    framing, _, request_line = request.partition("\n")
    framed = FORWARD_REQUEST.fullmatch(request_line) if framing == FORWARD_FRAMING else None
    asked_at = line["asked_second"] + "Z"
    try:
        words = json.loads(line["words"])
        parse_at(asked_at)
        if framed is not None:
            request = json.loads(framed[1])
    except ValueError:
        return None
    if (line["method"] == "words") != isinstance(words, str):
        return None
    return dict(satellite=line["satellite"], request=request, asked_at=asked_at)


def forward_answer(citation: Dict[str, str], text: str, quote_limit: Optional[int] = None) -> str:
    request = citation["request"]
    if quote_limit is not None:
        request = request[:max(0, quote_limit - 1)].rstrip() + "…"
    quoted = "\n".join(f"> {line}" if line else ">" for line in request.splitlines())
    return (f"Forwarded from {citation['satellite']}, {local_time(citation['asked_at'])}"
            f"\n\n{quoted}\n\n{text}")


def mention(binding: Binding) -> str:
    return " ".join(f"<@{binding.owner_ids[o]}>" for o in binding.owners if o in binding.owner_ids)


def author_of(message: Dict, owner_ids: Iterable[str], bot_user: str = "") -> Optional[str]:
    """`app` for a bot's message, `owner` for an owner's, None for anyone
    else: the relay routes no other person's words."""
    if message.get("bot_id") or bot_user and message.get("user") == bot_user:
        return "app"
    return "owner" if message.get("user") in owner_ids else None


def owner_app_text(message: Dict, text: str) -> str:
    app_id = message.get("app_id") or message.get("bot_id")
    if not app_id:
        return text
    # Slack provides the display name through GenericMessageEvent.bot_profile:
    # https://docs.slack.dev/tools/node-slack-sdk/reference/types/interfaces/GenericMessageEvent/
    name = (message.get("bot_profile") or {}).get("name") or app_id
    return f"[Via {name}]\n{text}"


def reader_generation(root: Path) -> int:
    """The generation the root's registered overseer record names, read as
    lane-mail's own overseer check reads that record: from the root, in the
    relay's environment, the record file where the mailbox's own resolver
    places it. A record from before generations reads as 0. A failed read,
    an absent record among them, refuses as a refused lane-mail write does,
    so the message is read again on the next poll."""
    command = "fleet record .controller.generation"
    try:
        proc = subprocess.run(["bash", "-c", GENERATION_READ, "reader-generation", str(MAILBOX_READ_FILES[2]), str(root)],
                              cwd=str(root), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                              timeout=LANE_MAIL_TIMEOUT_SECONDS)
    except (OSError, subprocess.TimeoutExpired) as err:
        raise Refusal("lane-mail-failed", f"{command} ({err})") from err
    generation = proc.stdout.strip()
    if proc.returncode != 0 or not generation.isdigit():
        raise Refusal("lane-mail-failed", f"{command} {(proc.stderr.strip().splitlines() or [generation])[0]}")
    return int(generation)


def owner_notice(row: Dict) -> bool:
    return (row.get("box") == "to-overseer" and row.get("kind") == "notice"
            and row.get("from") == "overseer" and row.get("to") == "owner")


def notice_uses_thread(row: Dict) -> bool:
    return bool(row.get("ref")) and row.get("top_level") is not True


def spoken_ask(row: Dict) -> bool:
    return (row.get("box") == "to-overseer" and row.get("kind") == "ask" and row.get("to") == "owner"
            and re.fullmatch(r"spoken-ask-[0-9a-f]{12}", str(row.get("delivery_id", ""))) is not None)


def closes_ask(events: EventView, env_id: str) -> bool:
    return (any(row.get("box") == "to-lane" and row.get("mail_class") == "close"
                for row in events.find("re", env_id))
            or any(row.get("owner_followup") in ("resolution", "replacement")
                   for row in events.find("ref", env_id)))


class RootRelay:
    def __init__(self, path: Path, settings: Settings, presence: Presence, api: Slack, clock: Callable[[], float],
                 bot_user: str = "", *, bot_id: str = "",
                 owner_home: Optional[Path] = None,
                 post_identity: Optional[Union[Dict[str, str], Refusal]] = None) -> None:
        self.path = path
        self.owner_home = owner_home
        self.settings = settings
        self.presence = presence
        self.presence_files = self.presence_stamp()
        # The presence file a reload renamed away from, which still holds
        # until the new file is fresh or the replaced one is stale: a delegate
        # writes the new file only after the rename.
        self.replaced_session_file = ""
        self.api = api
        self.post_identity = post_identity or {}
        self.bot_user = bot_user
        self.bot_id = bot_id
        self.clock = clock
        self._mail: Optional[LaneMail] = None
        self.binding = read_binding(path)
        self.state: State = read_journal(path)
        self.journal = Journal(path, self.state)
        self.lock = RelayLock(path)
        self.hold_lock = RelayLock(path, JARVIS_LOCK)
        self.skipped = ScratchKeys()
        self.last_ok: Optional[float] = None
        self.post_failed: Optional[Refusal] = None
        self.refusal_reply_error: Optional[Refusal] = None
        self.names: Dict[str, str] = {}
        # Socket Mode acknowledges before delivery. History cannot recover
        # an old-thread reply, so its root retains the event until handled.
        self.pending_live: Dict[str, Dict] = {}
        # The threads the due catch-up has read; None once one has read the
        # channel since the last connect or the last refused event delivery.
        self.due: Optional[Set[str]] = set() if settings.inbound == "socket" else None
        self.catch_up_at = 0.0  # Slack's Retry-After, waited across polls
        self.mark_calls_left: Optional[int] = None
        self.unmarked_before_poll: Set[str] = set()
        self.discovered = False
        self.inbound_seed_tried = False
        # The status record carries the compaction day across restarts; the
        # journal holds deliveries and positions alone.
        record = read_status(path) or {}
        self.compacted_day: str = str(record.get("compacted_day", ""))
        # Whether the relay's own bot user is a member of the bound channel,
        # as the last poll read it; None before a read or after a refused one.
        self.app_in_channel: Optional[bool] = None


    def presence_stamp(self, names: Tuple[str, ...] = ()) -> tuple:
        stamps = []
        for name in names or ("kendex.settings.toml", ".kendex/settings.toml", self.presence.private_file):
            try:
                stat = (self.path / name).stat()
                stamps.append((stat.st_mtime_ns, stat.st_size))
            except FileNotFoundError:
                stamps.append(None)
            except OSError as err:
                raise Refusal("setting-invalid", f"root={self.path} settings-file={name} ({err})") from err
        return tuple(stamps)

    @property
    def channel(self) -> str:
        return self.binding.channel

    def post_message(self, **body: object) -> Dict:
        if isinstance(self.post_identity, Refusal):
            raise self.post_identity.with_traceback(None)
        return self.api.post("chat.postMessage", channel=self.channel, **self.post_identity, **body)

    @property
    def post_scope_missing(self) -> bool:
        return isinstance(self.post_identity, dict) and bool(self.post_identity) and self.api.post_scope_missing

    @property
    def presenter(self) -> str:
        return "slack:" + self.channel

    @property
    def mail(self) -> LaneMail:
        if self._mail is None:
            self._mail = LaneMail(self.path)
        return self._mail

    def owners_current(self) -> None:
        """The setting is the authority: a binding resolved from another
        owners list is re-resolved before anything more is delivered."""
        if self.binding.owners != self.settings.owners:
            ids = resolve_owner_ids(self.api, self.settings.owners)
            self.binding = Binding(
                self.channel, self.binding.channel_name, self.binding.bound_at, list(self.settings.owners), ids
            )
            write_binding(self.path, self.binding)

    def seed_history(self) -> None:
        """Slack's history past the binding moment, journaled once, before
        the first delivery, so a restart keeps it."""
        if not self.state.history_seeded:
            self.journal.append(t="seen", ts=self.binding.bound_at)

    def seed_before_inbound(self) -> None:
        """The first pass that drains queued owner messages tries the mailbox
        seed before them, once, so a reply to a request it accepts lands past
        the floor. The history seed goes first, since a written `start` ends
        every later history seed. A refused try leaves the seed to the next
        poll."""
        if not self.state.seeded and not self.inbound_seed_tried:
            self.inbound_seed_tried = True
            self.seed_history()
            self.seed_mailbox()

    def seed_mailbox(self) -> None:
        """The mailbox past the store's committed position now, journaled
        before the first post, so a restart keeps it. Mail on a line at or
        below that position never posts; mail appended after it does,
        whatever its stamp. The position read validates no envelope, so a
        damaged line defers no seed. A read that refuses all the same holds
        posts alone and leaves `start` to the next poll, since owner messages
        need only `seen`. `start` goes after `seen`, so a stop between the
        two lines seeds the mailbox again."""
        try:
            position = self.mail.position()
        except Refusal as err:
            self.post_failed = err
            return
        self.journal.append(t="start", position=position)

    def started_before(self, envelope: Dict) -> bool:
        """Whether the first start's `start` floor passed over an envelope."""
        start = self.state.start
        if start is None:
            return False
        if isinstance(start, ClockFloor):
            return clock_before(start, envelope)
        return self.mail.passed(start, envelope)

    # -- inbound: Slack to the mailbox --------------------------------------

    def ready(self) -> None:
        """What every delivery needs first: the owners as the setting names
        them, and the history seed of a start whose journal holds none: a
        journal of connection lines alone, which a connect writes before the
        first poll, is not seeded. A delivery reads no mailbox position."""
        self.owners_current()
        if not self.state.seeded:
            self.seed_history()

    def begin_poll(self) -> None:
        """Share one receipt allowance and backlog snapshot across queue drains and the poll."""
        if self.mark_calls_left is None:
            self.mark_calls_left = MARK_CALLS_PER_POLL
            self.unmarked_before_poll = self.state.delivered.keys() - self.state.marks.keys()

    def end_poll(self) -> None:
        self.mark_calls_left = None
        self.unmarked_before_poll.clear()

    def poll(self, bot_user: str) -> None:
        self.begin_poll()
        try:
            self._poll(bot_user)
        finally:
            self.end_poll()

    def _poll(self, bot_user: str) -> None:
        self.post_failed = None
        self.prepare_hold()
        self.ready()
        if not self.state.seeded:
            self.seed_mailbox()
        for message in list(self.pending_live.values()):
            try:
                self.on_message(message, bot_user)
            except Refusal as err:
                if err.key != "slack-api-failed" or err.error != "thread_not_found":
                    raise
                self.thread_refused(err, str(message.get("thread_ts") or message["ts"]))
                self.pending_live.pop(str(message["ts"]))
        if self.due is not None and self.clock() >= self.catch_up_at:
            try:
                self.catch_up(bot_user, self.due)
            except Refusal as err:
                if err.key != "slack-rate-limited":
                    raise
                print_refusal(err)
                self.catch_up_at = self.clock() + err.retry_after
        self.post_failed = self.post_failed or self.refusal_reply_error
        self.refusal_reply_error = None
        if self.post_failed is None:
            try:
                self.post_pending()
            except Refusal as err:
                if err.key == "slack-auth-failed":
                    raise
                self.post_failed = err
        if self.post_failed is not None and self.post_failed.key == "slack-auth-failed":
            raise self.post_failed
        try:
            self.mark_seen(self.unmarked_before_poll)
            self.mark_read()
        except OSError as err:
            if self.post_failed is not None:
                raise self.post_failed from err
            raise
        if self.post_failed is not None:
            raise self.post_failed
        self.last_ok = self.clock()

    def post_pending(self) -> None:
        # Keep queued mail eligible across a restart with repaired settings.
        if isinstance(self.post_identity, Refusal):
            raise self.post_identity.with_traceback(None)
        touched = self.refresh_hold()
        now = self.clock()
        if presence_fresh(touched, self.presence, now):
            if not self.state.held:
                self.journal.append(t="hold", at=format_at(touched))
            events = self.mail.event_view()
            routes = (routed for routed in self.routes(events, spoken_now=now)
                      if routed[1] in ("reply", "confirm", "presentation", "presentation-skipped", "owner-followup", "resolution")
                      or routed[1] == "pictures" and routed[0]["kind"] == "notice"
                      or routed[1] == "ask" and spoken_ask(routed[0]))
            with self.route_snapshot(events, routes) as replay:
                self.post_events(replay())
        else:
            events = self.mail.event_view()
            if self.state.held:
                self.resume(events, spoken_now=now)
            else:
                with self.route_snapshot(events, self.routes(events, spoken_now=now)) as replay:
                    self.post_events(replay())
            self.post_owner_unread(events)

    def prepare_hold(self) -> None:
        # Presence failures stop outbound posts. Inbound owner messages still
        # need delivery, so the post step reports a refusal from this read.
        try:
            self.refresh_hold()
        except Refusal as err:
            self.post_failed = err

    def refresh_hold(self) -> Optional[float]:
        """Publish the current or retained presence hold before Slack can wait.
        Status age reports health; OS ownership carries this hold until release."""
        stamp = self.presence_stamp()
        if stamp != self.presence_files:
            presence = load_presence(self.path)
            changed_private = presence.private_file != self.presence.private_file
            if presence.jarvis_session_file != self.presence.jarvis_session_file:
                # An emptied setting ends the hold; a renamed one keeps the old file.
                self.replaced_session_file = self.presence.jarvis_session_file if presence.jarvis_session_file else ""
            self.presence = presence
            self.presence_files = stamp[:2] + self.presence_stamp((presence.private_file,)) if changed_private else stamp
        touched = self.jarvis_session_touched()
        if presence_fresh(touched, self.presence, self.clock()):
            if self.hold_lock.handle is None:
                self.hold_lock.acquire()
        else:
            self.hold_lock.release()
        return touched

    def live(self, thread: Thread) -> bool:
        """Whether catch-up re-reads a known thread or a retained presentation."""
        return not thread.missing and (
            bool(thread.presenter or thread.presentations) or thread.open
            or max(float(thread.ts), thread.active) >= self.settings.horizon(self.clock()))

    def read_thread_root(self, thread_ts: str, retries: int = RETRIES, *,
                         channel: Optional[str] = None, metadata: bool = False) -> Optional[Dict]:
        messages = self.api.get("conversations.replies", retries=retries, channel=channel or self.channel,
                                ts=thread_ts, limit=1, include_all_metadata="true" if metadata else None)["messages"]
        return messages[0] if messages and str(messages[0]["ts"]) == thread_ts else None

    def parent_context(self, thread_ts: str, message: Optional[Dict] = None, retries: int = RETRIES) -> Dict:
        """Read a parent's small context once, persisting it across restarts."""
        thread = self.state.threads.get(thread_ts)
        parent = thread.parent if thread is not None else None
        if message is None and (parent is None or self.state.pending_files and not parent.get("envelope")):
            message = self.read_thread_root(thread_ts, retries)
            if message is None:
                raise Refusal("slack-api-failed", f"conversations.replies parent={thread_ts} missing", error="thread_not_found")
        if message is not None:
            self.bind_file_share(message)
            thread = self.state.threads.get(thread_ts)
            parent = thread.parent if thread is not None else None
        envelope = thread.envelope if thread is not None and thread.kind in {"ask", "notice"} else ""
        if parent is None:
            assert message is not None, "an uncached parent needs its Slack message"
            author = self.mail_author(message, self.bot_user)
            if author == "owner":
                message = dict(message, text=owner_app_text(message, str(message.get("text") or "")))
            parent = self.parent_of(message, "bot" if author == "app" else "owner", envelope)
        elif envelope and parent.get("envelope") != envelope:
            parent = dict(parent, envelope=envelope)
        else:
            return parent
        self.journal.append(t="parent", ts=thread_ts, parent=parent)
        return parent

    def parent_of(self, message: Dict, author: str, envelope: str = "") -> Dict:
        """The bounded parent pointer an owner directive carries."""
        parent = {"ts": str(message["ts"]), "author": author,
                  "excerpt": " ".join(str(message.get("text") or "")[:300].splitlines())}
        if envelope:
            parent["envelope"] = envelope
        return parent

    def thread_context(self, thread_ts: str, ts: str, generation: int, bot_user: str, retries: int,
                       page: Optional[Page] = None) -> Dict:
        """The parent pointer of the reply at `ts`, its `thread` every message
        up to that reply, both sides, which `generation` has not been
        delivered, oldest first. Individually delivered answers do not mark
        earlier context as received. One read supplies both, a catch-up's own `page` where it
        reaches back to the mark; the text is never journaled."""
        thread = self.state.threads.get(thread_ts)
        mark = thread.reads.get(generation) if thread is not None else None
        answers = thread.answers.get(generation, set()) if thread is not None else set()
        if page is not None and (page[0] is None or mark is not None and float(mark) >= float(page[0])):
            messages = page[1]
        else:
            # With no parent recorded, the whole thread supplies it in the same read.
            since = mark if thread is not None and thread.parent is not None else None
            messages = list(self.api.paged("conversations.replies", "messages", retries=retries, channel=self.channel,
                                           ts=thread_ts, oldest=since, include_all_metadata=self.reply_metadata()))
        messages = sorted(messages, key=lambda m: float(m["ts"]))
        root = next((m for m in messages if str(m["ts"]) == thread_ts), None)
        if self.reply_metadata():
            for message in messages:
                self.recover_presentation(message, bot_user)
        unseen = []
        for message in messages:
            author = self.mail_author(message, bot_user)
            if author is not None and float(mark or 0) < float(message["ts"]) <= float(ts) and str(message["ts"]) not in answers:
                text = plain(str(message.get("text") or ""), self.user_name)
                if author == "owner":
                    text = owner_app_text(message, text)
                unseen.append({"ts": str(message["ts"]), "author": author, "text": text})
        parent = dict(self.parent_context(thread_ts, root, retries), thread=unseen)
        replacement = self.state.replacement_before(thread_ts, ts)
        if replacement:
            parent["envelope"] = replacement
        return parent

    def catch_up(self, bot_user: str, due: Set[str]) -> None:
        """Discover parents once; retained eligible parents supply old-thread
        discovery on reconnect without repeating the channel lookback."""
        horizon = self.settings.horizon(self.clock())
        position = self.state.seen_ts
        oldest = position if self.discovered or float(position) <= horizon else f"{horizon:.6f}"
        messages = list(self.api.paged("conversations.history", "messages", retries=0, channel=self.channel, oldest=oldest,
                                       include_all_metadata="true" if self.state.unknown else None))
        for message in messages:
            self.recover_presentation(message, bot_user)
        messages.sort(key=lambda m: float(m["ts"]))
        new = [m for m in messages if float(m["ts"]) > float(position)]
        for message in new:
            self.bind_file_share(message)
            self.handle(message, bot_user)
        if not self.discovered:
            # A retained ask can fall outside the history window while its
            # thread still owes an offline reply.
            self.recover_confirmed_presentations()
        # A first reply can arrive after history advances past its parent.
        parents = {str(m["ts"]): m for m in messages if float(m["ts"]) >= horizon or m.get("latest_reply")}
        replied = {str(m["ts"]): float(m.get("latest_reply") or 0) for m in messages}
        complete = True
        for thread_ts in sorted({*parents, *self.state.threads} - due, key=float, reverse=True):
            if thread_ts not in self.state.threads:
                try:
                    self.parent_context(thread_ts, parents[thread_ts])
                except Refusal as err:
                    complete = self.thread_refused(err, thread_ts) and complete
                    continue
            thread = self.state.threads[thread_ts]
            if self.live(thread) and (
                thread.open or thread.ts not in replied or replied[thread.ts] > float(thread.seen)
            ):
                if self.read_replies(thread, bot_user):
                    due.add(thread_ts)
                else:
                    complete = False
        if new:
            self.journal.append(t="seen", ts=new[-1]["ts"])
        self.due = None if complete else due
        self.discovered = self.discovered or complete

    def thread_refused(self, err: Refusal, thread_ts: str) -> bool:
        """Report one thread's refusal without stopping the root. Slack's
        thread_not_found closes only the journal's ask, not lane-mail's ask.
        Authentication failure still stops the relay, and a rate limit the
        catch-up, not just one thread. Returns whether the refusal needs no
        later catch-up retry."""
        if err.key in ("slack-auth-failed", "slack-rate-limited"):
            raise err
        thread = self.state.threads.get(thread_ts)
        envelope = thread.envelope if thread is not None else ""
        notice("thread-read-failed", f"ts={thread_ts} id={envelope} reason={err.key} {err.value}")
        missing = err.key == "slack-api-failed" and err.error == "thread_not_found"
        if (missing and thread is not None and not thread.missing
                and (thread.open or thread.kind == "notice" or thread.presentations)):
            env_id = thread.envelope or next(iter(thread.presentations))
            self.journal.append(t="resolved", id=env_id, reason="thread_not_found")
        return missing

    def on_message(self, message: Dict, bot_user: str, active: bool = True, path: str = "live") -> None:
        """One message event, without a thread-age or parent-origin gate."""
        ts = str(message["ts"])
        thread_ts = str(message.get("thread_ts") or ts)
        if active and thread_ts == ts:
            self.bind_file_share(message)
        if active:
            self.recover_presentation(message, bot_user)
        self.handle(message, bot_user, path=path, active=active)
        if active:
            self.pending_live.pop(ts, None)

    def bind_file_share(self, message: Dict) -> None:
        for item in message.get("files") or []:
            file_id = str(item.get("id", ""))
            if file_id in self.state.pending_files:
                envelope = self.state.pending_files[file_id]
                self.journal.append(t="bound", file=file_id, id=envelope, ts=message["ts"],
                                    parent=self.parent_of(message, "bot", envelope))

    def read_replies(self, thread: Thread, bot_user: str) -> bool:
        """Read one thread; return whether catch-up can finish without retry."""
        # Binding owns the lower boundary; thread.seen owns delivery progress.
        oldest = max(thread.seen, self.binding.bound_at, key=float)
        # With no parent recorded, the whole page records it. Otherwise the
        # page reaches back to the reader generation's mark, so each reply it
        # delivers carries its thread context with no second read.
        mark = thread.reads.get(reader_generation(self.path))
        since = min(oldest, mark, key=float) if thread.parent and mark is not None else None
        try:
            replies = list(
                self.api.paged("conversations.replies", "messages", retries=0, channel=self.channel, ts=thread.ts,
                               oldest=since, include_all_metadata=self.reply_metadata())
            )
        except Refusal as err:
            return self.thread_refused(err, thread.ts)
        if self.reply_metadata():
            for reply in replies:
                self.recover_presentation(reply, bot_user)
        page = (since, list(replies))
        for parent in [r for r in replies if r["ts"] == thread.ts and thread.parent is None]:
            self.parent_context(thread.ts, parent)
        replies = [r for r in replies if r["ts"] != thread.ts and float(r["ts"]) > float(oldest)]
        replies.sort(key=lambda m: float(m["ts"]))
        for reply in replies:
            self.handle(reply, bot_user, page=page)
        if replies:
            self.journal.append(t="thread", ts=thread.ts, seen=replies[-1]["ts"])
        return True

    def ignore_message(self, ts: str, thread_ts: str, reason: str, reply: str) -> None:
        if not isinstance(self.post_identity, Refusal) and not self.post_scope_missing:
            try:
                self.post_message(thread_ts=thread_ts, text=reply)
            except Refusal as err:
                if err.key != "slack-api-failed" or err.error != "missing_scope":
                    raise
                # Report Slack's refusal in the poll after inbound delivery.
                self.refusal_reply_error = err.with_traceback(None)
        self.journal.append(t="in", channel=self.channel, ts=ts, kind="ignored", reason=reason)

    def is_own_post(self, message: Dict, bot_user: str) -> bool:
        # Customized bot messages can omit user. Match the posting token's
        # bot_id from https://docs.slack.dev/reference/methods/auth.test/#response.
        return bool((bot_user and message.get("user") == bot_user)
                    or (self.bot_id and message.get("bot_id") == self.bot_id))

    def mail_author(self, message: Dict, bot_user: str) -> Optional[str]:
        # The mailbox routes the bound owner's words even via another app.
        # Explicit Slack thread reads keep Slack's bot author classification.
        if self.is_own_post(message, bot_user):
            return "app"
        if message.get("user") in self.binding.owner_ids.values():
            return "owner"
        return author_of(message, self.binding.owner_ids.values(), bot_user)

    def handle(self, message: Dict, bot_user: str, path: str = "catch-up", page: Optional[Page] = None,
               active: bool = True) -> None:
        ts = str(message["ts"])
        # The journal skips a stamp it already carried; lane-mail's locked
        # check judges any stamp the journal lost, the crash between the
        # append and the mark, and answers it with the envelope that landed.
        if ts in self.state.delivered or ts in self.state.ignored:
            return
        if self.is_own_post(message, bot_user):
            return
        if message.get("subtype") not in ROUTED_SUBTYPES:
            return
        thread_ts = str(message.get("thread_ts") or ts)
        if path == "live":
            self.pending_live[ts] = message
            if not active:
                return
        if path in ("live", "queue"):
            self.ready()
        if self.mail_author(message, bot_user) != "owner":
            if not (message.get("app_id") or message.get("bot_id")):
                self.ignore_message(ts, thread_ts, "not-owner", NOT_OWNER)
            return
        text = plain((message.get("text") or "").strip(), self.user_name)
        lines = ([text] if text else []) + self.fetch_files(message)
        if not lines:
            self.ignore_message(ts, thread_ts, "no-text", NO_TEXT)
            return
        text = owner_app_text(message, "\n".join(lines))
        delivery = f"{self.channel}:{ts}"
        thread = self.state.threads.get(thread_ts) if thread_ts != ts else None
        if thread_ts != ts and (thread is None or thread.kind == "parent"):
            self.recover_reply_presentation(thread_ts, bot_user)
            thread = self.state.threads.get(thread_ts)
        generation = reader_generation(self.path)
        # The mailbox judges whether an ask is still open; the journal's own
        # flag only decides how often the thread is read.
        if thread is not None and thread.kind == "ask":
            if thread.presenter:
                outcome, answer_id = self.mail.answer(thread.envelope, text, delivery, thread.presenter)
                if outcome != "answered":
                    raise Refusal("lane-mail-failed", f"bound-answer-pending id={thread.envelope} delivery={delivery}")
            else:
                outcome, answer_id = self.mail.answer(thread.envelope, text, delivery)
            if outcome == "answered":
                self.journal.append(t="in", channel=self.channel, ts=ts, kind="answer", id=answer_id, thread=thread_ts,
                                    generation=generation)
                notice("delivered", f"ts={ts} id={answer_id} path={path}")
                self.mark_seen([ts])
                return
        # A directive's `in` line marks the thread up to it as delivered to
        # this reader generation. An answer marks only its own timestamp,
        # so earlier unseen messages still reach a later directive.
        parent = None
        if thread_ts != ts:
            parent = self.thread_context(thread_ts, ts, generation, bot_user,
                                         retries=0 if path == "catch-up" else RETRIES, page=page)
        envelope = self.mail.send_directive(text, delivery, parent)
        self.journal.append(t="in", channel=self.channel, ts=ts, kind="directive", id=envelope, thread=thread_ts,
                            generation=generation)
        notice("delivered", f"ts={ts} id={envelope} path={path}")
        self.mark_seen([ts])

    def can_react(self, method: str, calls: int = 1) -> bool:
        return (self.mark_calls_left is None or self.mark_calls_left >= calls) and self.api.method_ready(method)

    def react(self, method: str, ts: str, name: str) -> bool:
        """True when the reaction is settled. A permanent refusal records
        a terminal mark. Other refusals leave the receipt pending, except
        that a dead token still stops the relay."""
        if self.mark_calls_left is not None:
            self.mark_calls_left -= 1
        try:
            self.api.post(method, retries=0, channel=self.channel, timestamp=ts, name=name)
        except Refusal as err:
            if err.key == "slack-auth-failed":
                raise
            if err.error != MARK_SETTLED.get(method):
                if err.error in MARK_PERMANENT:
                    self.journal.append(t="mark", ts=ts, name=MARK_GIVEN_UP, method=method, error=err.error)
                print_refusal(err)
                return False
        return True

    def mark_seen(self, timestamps: Iterable[str]) -> None:
        """Attempt SEEN for these delivered messages without a journal mark.
        Delivery supplies its own timestamp. The poll supplies the backlog
        from before delivery, so it never retries a new refusal."""
        for ts in sorted(timestamps, key=float):
            if not self.can_react("reactions.add"):
                break
            if ts not in self.state.delivered or ts in self.state.marks:
                continue
            if self.react("reactions.add", ts, SEEN):
                self.journal.append(t="mark", ts=ts, name=SEEN)

    def mark_read(self) -> None:
        """Swap SEEN for READ on every directive and answer the overseer has
        read: its to-lane line at or below the cursor, or a directive the
        receipts rows list as read. Reserve room for both calls before removing
        eyes so the budget cannot leave the message halfway through a swap."""
        seen = [ts for ts, name in self.state.marks.items() if name == SEEN]
        if not seen or not self.can_react("reactions.remove", 2) or not self.can_react("reactions.add"):
            return
        try:
            read = self.read_membership()
        except Refusal as err:
            print_refusal(err)
            return
        for ts in seen:
            if not self.can_react("reactions.remove", 2) or not self.can_react("reactions.add"):
                break
            if self.state.delivered.get(ts) not in read:
                continue
            if self.react("reactions.remove", ts, SEEN) and self.react("reactions.add", ts, READ):
                self.journal.append(t="mark", ts=ts, name=READ)

    def read_membership(self, strict: bool = False, references: Iterable[Dict] = ()) -> Set[str]:
        references = tuple(references)
        ids = ({e["id"] for e in references} if strict else
               {self.state.delivered[ts] for ts, name in self.state.marks.items()
                if name == SEEN and ts in self.state.delivered})
        cursor, read = self.mail.read_receipts(strict=strict, ids=ids)
        events = self.mail.event_view()
        retained = (row for key in ids for row in events.find("id", key))
        # Compaction can remove a read original while its unread batch remains.
        # Its snapshot's logical position still belongs to this read cursor.
        return read | {e["id"] for e in chain(retained, references)
                       if e["box"] == "to-lane" and e["line"] is not None and e["line"] <= cursor}

    def post_owner_unread(self, events: EventView) -> None:
        """Consume Jarvis's delivered deadline decision; receipts only veto it.
        The mailbox remains the retained candidate store, including on refusal.
        """
        for batch in events.headers("delivered"):
            if (batch.get("box") != "to-lane" or batch.get("kind") != "directive"
                    or not re.fullmatch(r"jarvis-[0-9a-f]{64}", batch.get("delivery_id", ""))):
                continue
            batch = events.with_body(batch)
            # watch.py::line_value defines the producer's token encoding. Match
            # the serialized bound root without decoding literal escapes. Only
            # a page batch needs this metadata; idle and reaction reads do not.
            root = "".join({"\n": r"\n", "\r": r"\r", "\t": r"\t"}.get(char, "\\u%04x" % ord(char))
                           if ord(char) < 32 or 127 <= ord(char) < 160 or char.isspace() else char
                           for char in str(self.mail.box.parent.parent.parent))
            for line in batch["text"].split("\n"):
                if not line.startswith("EVENT owner-unread "):
                    continue
                fields = re.fullmatch(r"EVENT owner-unread id=(\S+) at=(\S+) destination=local root=(\S+)", line)
                if fields is None or fields[3] != root:
                    notice("owner-unread-unadmitted", f"batch={batch['id']} reason=event-binding")
                    continue
                original = events.get(fields[1], lambda e: e.get("box") == "to-lane"
                                      and e.get("mail_class") in ("owner-note", "resolution"))
                if original is None or original["at"] != fields[2]:
                    notice("owner-unread-unadmitted", f"batch={batch['id']} reason=original-missing")
                    continue
                page = dict(original, id="owner-unread:" + original["id"])
                if (page["id"] in self.state.carried or page["id"] in self.state.unknown
                        or at_epoch(original["at"]) < self.settings.horizon(self.clock())
                        or self.started_before(original)):
                    continue
                if original.get("line") is None:
                    self.post_failed = Refusal("lane-mail-failed", f"id={original['id']} field=line unavailable")
                    continue

                def admit() -> bool:
                    read = self.read_membership(strict=True, references=(original,))
                    touched = self.refresh_hold()
                    return (original["id"] not in read
                            and at_epoch(original["at"]) >= self.settings.horizon(self.clock())
                            and not presence_fresh(touched, self.presence, self.clock()))

                text = f"{mention(self.binding)} Owner message `{original['id']}` at `{original['at']}` remains unread."
                try:
                    landed = self._send(page, "notice", text, None, admission=admit)
                except Refusal as err:
                    if err.key == "slack-auth-failed":
                        raise
                    self.post_failed = err
                    continue
                if landed is not None:
                    self._out(page, "notice", "resolved", thread=landed)

    def user_name(self, user_id: str) -> str:
        """The name Slack shows for a user a message mentions, asked once
        per relay; the id itself when Slack refuses to say."""
        if user_id not in self.names:
            try:
                user = self.api.get("users.info", user=user_id)["user"]
            except Refusal as err:
                if err.key == "slack-auth-failed":
                    raise
                print_refusal(err)
                return user_id
            profile = user.get("profile") or {}
            self.names[user_id] = str(profile.get("display_name") or profile.get("real_name") or user.get("name") or user_id)
        return self.names[user_id]

    def fetch_files(self, message: Dict) -> List[str]:
        """One line per file of an owner's message: the path it was saved
        to, or `file <id> not fetched: <why>`, so the message lands whether
        or not its files do."""
        lines = []
        for item in message.get("files") or []:
            file_id = str(item.get("id", ""))
            # Slack sends a file hidden by the plan's limit, or deleted, with
            # no download url.
            url = str(item.get("url_private_download") or "")
            if not url:
                lines.append(f"file {file_id} not fetched: no download url")
                continue
            given = item.get("size")
            size = given if isinstance(given, int) else None
            try:
                saved = save_file(
                    self.path, file_id, str(item.get("name") or ""), lambda out: self.api.download(url, size, out)
                )
            except Refusal as err:
                lines.append(f"file {file_id} not fetched: {err.value}")
                continue
            except OSError as err:
                lines.append(f"file {file_id} not fetched: {err.strerror or err}")
                continue
            lines.append(str(saved))
        return lines

    # -- outbound: the mailbox to Slack --------------------------------------

    def jarvis_session_touched(self) -> Optional[float]:
        """SLACK_JARVIS_SESSION_FILE's mtime, or the replaced file's while it
        is fresh and the new one is not. Drop the replaced file when the
        new file is fresh or the replaced file is stale."""
        touched = touched_at(self.presence.jarvis_session_file)
        now = self.clock()
        if self.replaced_session_file and not presence_fresh(touched, self.presence, now):
            replaced = touched_at(self.replaced_session_file)
            if presence_fresh(replaced, self.presence, now):
                return replaced
        self.replaced_session_file = ""
        return touched

    def jarvis_session_read(self, events: EventView) -> Optional[int]:
        """The Jarvis session's seen line count, clamped to this mailbox snapshot;
        None when absent, unreadable or not a bare nonnegative integer."""
        assert self.mail.box is not None, "mailbox events must resolve the mailbox before its read marker"
        path = self.mail.box / "to-overseer.seen"
        try:
            text = path.read_text().strip()
            if not text.isascii() or not text.isdecimal():
                return None
            count = int(text)
        except (OSError, UnicodeError, ValueError):
            return None
        all_counts = (e["count"] for e in events.headers() if e["box"] == "to-overseer")
        lines = 0
        while counts := list(islice(all_counts, 128)):
            if None in counts:
                return None
            lines = max(lines, max(counts))
        return min(count, lines)

    @contextmanager
    def route_snapshot(self, events: EventView, routes):
        # Freeze routing before Slack posts or journal writes change thread
        # state. Presentation predecessors still resolve against this same view.
        with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as spool:
            for envelope, route, record in routes:
                if route in ("skip", "seen"):
                    envelope = {"id": envelope["id"]}
                spool.write(json.dumps((envelope, route, None if route == "presentation" else record)) + "\n")

            def replay():
                spool.seek(0)
                for raw in spool:
                    envelope, route, record = json.loads(raw)
                    yield envelope, route, events if route == "presentation" else record

            yield replay

    def resume(self, events: EventView | List[Dict], *, spoken_now: Optional[float] = None) -> None:
        """End a hold, post unread notices and asks, then journal the seen
        count, skipped notice and ask ids and asks whose posts landed."""
        if not isinstance(events, EventView):
            events = EventView(self.mail, events)
        seen = self.jarvis_session_read(events)
        with self.route_snapshot(events, self.routes(events, seen or 0, spoken_now=spoken_now)) as replay:
            skipped = [str(envelope["id"]) for envelope, route, _ in replay() if route == "seen"]
            asks: List[str] = []
            # Stamp the resume now, not when presence expired: skipped notices
            # can be newer, and must stay carried until their age bars a post.
            at = format_at(self.clock())
            # A dead token can stop before a read notice; suppression is complete
            # before any post, while asks records only the posts that landed.
            try:
                self.post_events(replay(), asks)
            finally:
                self.journal.append(
                    t="resume", from_at=self.state.hold_at, at=at,
                    seen=seen if seen is not None else "none", skipped=skipped, asks=asks
                )

    def routes(self, events: EventView | List[Dict], seen: int = 0, *,
               spoken_now: Optional[float] = None) -> Iterable[Tuple[Dict, str, Dict | EventView]]:
        """Each envelope not yet carried and what it takes: `ask`, `notice`, `reply`,
        `answer`, `resolution`, `seen` for an ask or notice the Jarvis session read on resume,
        `confirm` for a recorded presentation thread,
        `pictures` for a landed question whose group is still owed,
        `presentation-skipped` for a presentation closed before posting,
        `overdue` for a posted reserved ask open past its deadline, or `skip`
        for another that never posts; answers carry their ask's record, and a
        reply to a forwarded directive carries its citation."""
        if not isinstance(events, EventView):
            events = EventView(self.mail, events)
        horizon = self.settings.horizon(self.clock())
        spoken_now = self.clock() if spoken_now is None else spoken_now
        state = self.state
        pending_files = set(state.pending_files.values())
        forward_headers = None
        quiet_forwards = set()
        posting_progress = set()

        # Only resolve notes lose their outbound post after a Slack answer,
        # never independent send revisions.
        slack_answered = events.members("re", lambda row: row.get("box") == "to-lane"
                                        and row.get("kind") == "answer"
                                        and str(row.get("delivery_id", "")).startswith(self.channel + ":"))
        answered = events.members("re", lambda row: row.get("box") == "to-lane"
                                  and row.get("mail_class") == "resolution")
        any_answer = events.members("re", lambda row: row.get("box") == "to-lane" and row.get("kind") == "answer")
        replacements = events.members("ref", lambda row: owner_notice(row) and (row.get("presentation") or {}).get("route"))
        closed = EventMembers(lambda key: closes_ask(events, key) or key in replacements)

        def unread_child(env_id):
            return any(owner_notice(row) and notice_uses_thread(row)
                       and row["id"] not in state.carried and row["id"] not in self.skipped
                       and (row["line"] is None or row["line"] > seen)
                       and at_epoch(str(row["at"])) >= horizon and not self.started_before(row)
                       for row in events.headers("ref", env_id))

        for envelope in events.headers():
            env_id = str(envelope["id"])
            presentation = envelope.get("presentation") or {}
            presenting = envelope.get("kind") == "notice" and "route" in presentation
            thread = state.threads.get(state.by_envelope.get(env_id, ""))
            post = thread.presentations.get(env_id, thread) if thread is not None else None
            spoken = spoken_ask(envelope)
            # Judge the deadline against a clock sampled before the mailbox
            # read. An answer can still land in a snapshot taken before expiry.
            if spoken and (at_epoch(envelope.get("deadline", "")) > spoken_now
                           or env_id in closed or env_id in any_answer):
                continue
            pictures = presentation.get("question", {}).get("pictures") if presenting else envelope.get("pictures")
            if (pictures and envelope.get("box") == "to-overseer" and envelope.get("to") == "owner"
                    and (presenting or envelope["kind"] == "ask") and thread is not None and not thread.missing
                    and env_id + ":pictures" not in state.carried and env_id not in closed
                    and at_epoch(str(envelope["at"])) >= horizon):
                yield events.with_body(envelope), "pictures", {}
            legacy_ask = (envelope.get("kind") == "ask" and not presentation
                          and thread is not None and thread.kind == "ask" and env_id not in closed)
            if (thread is not None and not thread.missing
                    and (presentation.get("thread_ts") != post.ts or not post.permalink)
                    and (presenting or presentation.get("presenter") == self.presenter
                         or legacy_ask and self.mail.retains_presentations())):
                yield events.with_body(envelope), "confirm", {}
            if presenting:
                # New notices were admitted by the delegate's retention check.
                # An old notice can recover its confirmed binding above.
                if (re.fullmatch(r"jarvis-[0-9a-f]{64}", env_id) and presentation.get("presenter") == env_id
                        and env_id not in state.carried):
                    if env_id in closed:
                        # The carried check includes posts awaiting Slack readback.
                        # A presentation outside this journal's window may have posted before a reset.
                        if (state.seeded and (isinstance(state.start, ClockFloor) or envelope["line"] is not None)
                                and not self.started_before(envelope) and env_id not in state.progress
                                and not presentation.get("thread_ts") and not presentation.get("thread")):
                            yield events.with_body(envelope), "presentation-skipped", {}
                    elif at_epoch(str(envelope["at"])) >= horizon:
                        yield events.with_body(envelope), "presentation", events
                continue
            if (envelope.get("owner_followup") in ("resolution", "replacement") and env_id not in state.resolutions
                    and state.post_thread(str(envelope.get("ref"))) is not None):
                yield dict(events.with_body(envelope), re=envelope["ref"]), "resolution", {}
            if envelope.get("kind") == "ask" and post is not None and env_id not in closed:
                link = projected_ask_link(envelope)
                link_id = ask_issue_id(env_id)
                if link and link_id not in state.carried:
                    followup = dict(envelope, id=link_id, ref=env_id, text=link, owner_followup="issue")
                    yield followup, "owner-followup", {"question": events.with_body(envelope)}
            if envelope.get("box") == "to-lane" and envelope.get("mail_class") == "close":
                thread_ts = state.by_envelope.get(str(envelope.get("re", "")))
                if thread_ts in state.threads and env_id not in state.resolutions:
                    yield events.with_body(envelope), "resolution", {}
                if envelope["kind"] == "resolution":
                    continue
            # The original post must be confirmed before a reminder can post.
            if (envelope.get("reserved") is True and env_id in state.carried and env_id not in closed and not spoken
                    and env_id in state.by_envelope
                    and env_id not in answered and overdue_id(env_id) not in state.carried
                    and at_epoch(str(envelope["deadline"])) <= self.clock()):
                yield events.with_body(envelope), "overdue", {}
            # An unread follow-up keeps its parent eligible even if an earlier
            # hold already carried that parent as read by the Jarvis session.
            parent_needed = (owner_notice(envelope) and env_id not in state.by_envelope
                             and env_id not in state.unknown and env_id not in state.refused
                             and env_id not in pending_files and unread_child(env_id))
            carried = env_id in state.carried and not parent_needed
            if carried and not (owner_notice(envelope) and envelope.get("progress") is True):
                continue
            at = at_epoch(str(envelope["at"]))
            box = envelope.get("box")
            kind = envelope.get("kind")
            owner = box == "to-overseer" and envelope.get("to") == "owner"
            ref = envelope.get("ref")
            forward_key = str(envelope.get("re_delivery_id") or "")
            forward_ref = ""
            citation = None
            quiet = False
            if owner and kind == "notice":
                if FORWARD_KEY.fullmatch(forward_key):
                    if forward_headers is None:
                        forward_headers = {row["delivery_id"]: row for row in events.headers("delivered")
                                           if row.get("box") == "to-lane" and row.get("kind") == "directive"
                                           and FORWARD_KEY.fullmatch(str(row.get("delivery_id", "")))}
                    header = forward_headers.get(forward_key)
                    if header is not None:
                        forward_ref = str(header["id"])
                        citation = forwarded(events.with_body(header))
                progress = envelope.get("progress") is True
                if citation is None:
                    quiet_candidate = not forward_key and progress and ref in quiet_forwards
                else:
                    quiet_candidate = progress or at - at_epoch(citation["asked_at"]) <= FORWARD_NOTICE_DELAY_SECONDS
                if notice_uses_thread(envelope) and not envelope.get("attach"):
                    quiet = (quiet_candidate and ref not in posting_progress
                             and state.post_thread(env_id) is None and state.post_thread(str(ref)) is None
                             and state.post_thread(forward_ref) is None)
                if quiet:
                    quiet_forwards.add(env_id)
            # Previously read progress still supplies provenance for a new
            # follow-up, even though the journal has already carried it.
            if carried or (env_id in self.skipped and not parent_needed):
                continue
            # The satellite reads a keyed answer in its conversation. Keep
            # quiet forwards out of Slack and the resume's read skips.
            if quiet:
                yield envelope, "skip", {}
                continue
            ordinary_reference = citation is None or envelope.get("owner_followup")
            reference = (events.get(ref) or {}) if owner and kind == "notice" and ref and ordinary_reference else {}
            # A notice whose ref is a directive the owner typed in Slack:
            # send_directive writes a message's thread pointer and channel:ts,
            # `report` a /report's COMMAND_KEY. It is a reply, posted while
            # held, and the Jarvis session reading it is no reason to skip it
            # on resume, since only Slack shows it to the owner who typed there.
            # post_notice threads it under the message by default. A /report
            # has no thread and gets a new message.
            if owner and kind == "notice" and envelope.get("owner_followup"):
                # The delegate copies this follow-up into the home mailbox
                # when its own presentation owns the Slack thread.
                recorded = reference.get("presentation") or {}
                if envelope["owner_followup"] == "issue":
                    if at < horizon:
                        continue
                    question = None
                    if recorded.get("route"):
                        pending = ref not in state.carried and at_epoch(str(reference["at"])) >= horizon
                        if ref not in state.by_envelope and ref not in closed and (pending or ref in state.unknown):
                            continue
                        question = self.presentation_question(reference)
                    yield events.with_body(envelope), "owner-followup", {"question": question}
                elif reference.get("kind") != "ask" or not recorded.get("presenter", "").startswith("jarvis-"):
                    if self.state.post_thread(str(ref)) is not None and at >= horizon:
                        yield events.with_body(envelope), "owner-followup", {}
                continue
            delivery_id = str(reference.get("delivery_id", ""))
            previous_notice = events.get(ref, owner_notice) if owner and kind == "notice" and ref and citation is None else None
            notice_parent = previous_notice is not None or envelope.get("re_owner_notice") is True
            reply = owner and kind == "notice" and bool(
                citation is not None or reference.get("thread_ts") or delivery_id.startswith(COMMAND_KEY)
                or re.fullmatch(r"[CDG][A-Z0-9]+:[0-9]+\.[0-9]+", delivery_id))
            # An older unkeyed final has no route back to the satellite, even
            # when the Jarvis session has already read it on this host.
            unkeyed_final = (owner and kind == "notice" and not forward_key
                             and envelope.get("progress") is not True and ref in quiet_forwards)
            if (owner and kind in ("notice", "ask") and not spoken and not reply and not unkeyed_final
                    and envelope["line"] is not None and envelope["line"] <= seen and not parent_needed):
                route = "seen"
            # The native spoken fallback keeps its presentation receipt with
            # the ask. Its deadline may be later than the ordinary horizon.
            # Other posts age out with their journal receipts.
            elif at < horizon and not spoken:
                route = "skip"
            elif owner and kind == "ask":
                route = "skip" if (env_id in closed or presentation.get("thread")
                                   or presentation.get("presenter", self.presenter) != self.presenter) else "ask"
            elif self.started_before(envelope):
                route = "skip"
            elif reply:
                route = "reply"
            elif owner and kind == "notice":
                # Owner asks originate here too, so their rulings still post.
                owner_ask = reference.get("kind") == "ask" and reference.get("to") == "owner"
                unkeyed_forward = not forward_key and FORWARD_KEY.fullmatch(delivery_id) and forwarded(reference) is not None
                route = "notice" if not ref or owner_ask or notice_parent or unkeyed_forward else "skip"
            elif box == "to-lane" and kind == "answer":
                route = "skip" if (envelope.get("answer_source") == "resolve"
                                   and envelope.get("re") in slack_answered) else "answer"
            else:
                route = "skip"
            if route == "answer":
                record = events.get(envelope.get("re")) or {}
            elif route == "reply" and citation is not None:
                # Replay may open a progress thread before sending its final.
                # The final stays eligible even if Slack refuses the progress.
                if envelope.get("progress") is True:
                    posting_progress.add(env_id)
                record = {"citation": citation, "forward_ref": forward_ref}
            elif route == "notice" and notice_parent and ref not in quiet_forwards:
                record = {"notice_parent": previous_notice is not None}
            else:
                record = {}
            if route in ("skip", "seen"):
                yield envelope, route, record
            elif route in ("notice", "reply") and envelope.get("screen_only") is True:
                source = record.pop("citation", None)
                text = (f"Your answer is on {source['satellite']}’s screen." if source is not None
                        else "Your answer is on the screen of the computer where you asked.")
                yield dict(envelope, text=text, attach=""), route, record
            else:
                yield events.with_body(envelope), route, record

    def post_events(
        self, routed: Iterable[Tuple[Dict, str, Dict | EventView]], landed: Optional[List[str]] = None
    ) -> None:
        """Posts what `routes` gives each envelope; `landed`, when given,
        collects the ids of the asks whose post landed."""
        pictures = []
        for envelope, route, record in routed:
            if route == "ask":
                if self.post_ask(envelope) and landed is not None:
                    landed.append(str(envelope["id"]))
                if envelope.get("pictures"):
                    pictures.append(envelope)
            elif route == "overdue":
                self.post_overdue(envelope)
            elif route == "confirm":
                self.confirm_presentation(envelope)
            elif route == "presentation":
                self.post_presentation(envelope, record)
                if envelope["presentation"]["question"].get("pictures"):
                    pictures.append(envelope)
            elif route == "pictures":
                pictures.append(envelope)
            elif route == "presentation-skipped":
                self._out(envelope, "presentation", "refused", reason=PRESENTATION_CLOSED_BEFORE_POST)
            elif route == "owner-followup":
                if "question" in record:
                    self.post_ask_issue(envelope, record["question"])
                else:
                    self.post_notice(envelope)
            elif route in ("notice", "reply"):
                self.skipped.discard(str(envelope["id"]))
                self.post_notice(envelope, record)
            elif route == "answer":
                self.post_answer(envelope, record)
            elif route == "resolution":
                self.journal.append(t="resolved", id=str(envelope["re"]), source=str(envelope["id"]))
            elif route in ("skip", "seen"):
                self.skipped.add(str(envelope["id"]))
            else:
                raise AssertionError(f"route={route}")
        for envelope in pictures:
            self.post_question_pictures(envelope)

    def _out(self, envelope: Dict, kind: str, state: str, **fields: object) -> None:
        """One `out` line. Each carries the envelope's `at`, the age
        `store.compact` judges the line by."""
        self.journal.append(
            t="out", channel=self.channel, id=str(envelope["id"]), kind=kind, state=state, at=str(envelope["at"]), **fields
        )

    def post_question_pictures(self, envelope: Dict) -> None:
        env_id = str(envelope["id"])
        group = dict(envelope, id=env_id + ":pictures")
        thread = self.state.post_thread(env_id)
        if not thread or group["id"] in self.state.carried:
            return
        route = (envelope.get("presentation") or {}).get("route") if envelope["kind"] == "notice" else None
        question = self.presentation_question(envelope) if route else envelope
        self.post_picture_group(group, question, thread, route)

    def post_picture_group(self, group: Dict, question: Dict, thread: str, route: Optional[Dict]) -> None:
        kind = "ask-pictures"
        try:
            pieces = self.ask_pieces(question, self.ask_header(question))
            body, _ = outbound(self.path, pieces)
            secret_check(body.encode(), f"id={group['id']}")
        except Refusal as err:
            self._out(group, kind, "refused", reason=err.key)
            print_refusal(err)
            return

        def clean(data):
            try:
                secret_check(data, f"id={group['id']}")
                return True
            except Refusal:
                return False

        try:
            support = runpy.run_path(str(MAILBOX_SCRIPTS / "lib/owner-ask-pictures.py"))
            pictures = support["manifest"](question["pictures"])
        except (OSError, ValueError):
            self._out(group, kind, "refused", reason="picture-list")
            return
        files, labels, comments = [], [], []
        for index, picture in enumerate(pictures, 1):
            allowed = self.picture_is_local(picture["path"], route)
            name, caption, data = support["outbound_picture"](picture, index, clean, allowed)
            labels.append(name)
            if data is None:
                comments.append(f"{name} is unavailable.")
            else:
                files.append((name, data))
                comments.append(f"{name} ({caption})" if caption else name)
        previous = self.state.progress.get(group["id"], {})
        attempts = previous.get("next", 0)
        sharing = []

        def before_share(ids):
            self._out(group, kind, "inflight", thread=thread, files=ids)
            sharing.extend(ids)

        def remember_attempts(count):
            digest = hashlib.sha256(json.dumps(pictures).encode()).hexdigest()
            self._out(group, kind, "progress", thread=thread, next=count, hash=digest)

        if files and attempts <= RETRIES:
            try:
                _, comment, _ = self.outbound_body(group, kind, "\n".join(comments), attach="pictures")
                ids = self.api.upload_files(files, self.channel, comment, thread, before_share=before_share)
                self._out(group, kind, "resolved", thread=thread, files=ids)
                return
            except Refusal as err:
                definite = (err.key in ("slack-auth-failed", "slack-rate-limited")
                            or (err.error and err.error not in ("internal_error", "fatal_error", "unknown"))
                            or re.search(r" http=4[0-9]{2}$", err.value))
                if sharing and not definite:
                    self._out(group, kind, "unknown", thread=thread, files=sharing)
                    print_refusal(err)
                    return
                if not sharing and attempts < RETRIES:
                    remember_attempts(attempts + 1)
                    self.post_refused(err, group, kind, read=True)
                    return
                print_refusal(err)
                remember_attempts(RETRIES + 1)

        text = f"Slack could not share {', '.join(labels)}. The Linear issue may show these pictures."
        if ask_issue(question):
            text += "\n\n" + ask_issue(question)
        try:
            _, comment, body_arg = self.outbound_body(group, kind, text)
            self._out(group, kind, "inflight", thread=thread)
            self.post_message(thread_ts=thread, **{body_arg: comment})
            self._out(group, kind, "resolved", thread=thread)
        except Refusal as err:
            self.post_refused(err, group, kind)

    def picture_is_local(self, path: str, route: Optional[Dict]) -> bool:
        if route is not None and route.get("destination") != "local":
            return False
        root = Path(route["root"]) if route else self.path
        try:
            checked = run_bounded([str(MAILBOX_SCRIPTS / "lane-mail"), "attach-check", "--attach", path],
                                  root, LANE_MAIL_TIMEOUT_SECONDS)
        except (OSError, subprocess.TimeoutExpired):
            return False
        return checked.returncode == 0 and checked.stdout == f"lane-mail: attach={path}\n"

    def post_refused(self, err: Refusal, envelope: Dict, kind: str, *, read: bool = False) -> None:
        """A failure preparing or sending one post: a lost write response is
        journaled unknown and never repeated. A read cannot have posted the
        envelope, so its lost response can retry. A dead token stops the relay;
        anything else journals retry, fails this poll and leaves the envelope for the next."""
        # Slack documents that internal_error and fatal_error can follow a
        # successful chat.postMessage write, just like a lost response.
        ambiguous = (err.error in ("internal_error", "fatal_error")
                     and err.value.startswith("chat.postMessage ")
                     and (kind in ("ask", "overdue", "presentation", "replacement-notice", "ask-pictures")
                          or envelope.get("owner_followup") == "issue" or envelope.get("screen_only") is True))
        if not read and (err.key == "slack-response-lost" or ambiguous):
            self._out(envelope, kind, "unknown")
            print_refusal(err)
            return
        self._out(envelope, kind, "retry", reason=err.key)
        self.fail_post(err, envelope)

    def fail_post(self, err: Refusal, envelope: Dict) -> None:
        failure = Refusal(err.key, f"{err.value} id={envelope['id']}", *err.extra_keyed,
                          error=err.error, retry_after=err.retry_after)
        if err.key == "slack-auth-failed":
            raise failure from err
        if self.post_failed is None:
            self.post_failed = failure

    def outbound_body(
        self, envelope: Dict, kind: str, text: Union[str, List[Union[str, Verbatim]]],
        attach: str = "", ask_post: Optional[Tuple[Dict, str]] = None, conversation_link: str = "",
        issue_link: Optional[str] = None,
    ) -> Tuple[Union[str, List[Union[str, Verbatim]]], str, str]:
        env_id = str(envelope["id"])
        written = text
        text, body_arg = outbound(self.path, text, file_comment=bool(attach))
        secret_check(text.encode(), f"id={env_id}")
        if kind in ("ask", "overdue", "presentation"):
            if len(text) > MARKDOWN_LIMIT and ask_post is not None:
                ask, header = ask_post
                link = ask_issue(ask) if issue_link is None else issue_link
                if link:
                    question = ask.get("text", "").split("\n", 1)[0]
                    readback = ("Ask for a readback of the exact action before approving."
                                if ask.get("reserved") or ask.get("draft") else "")
                    tail = (link, deadline_clause(ask), readback)
                    written = " ".join(part for part in (header, question, *tail) if part) + conversation_link
                    text, body_arg = outbound(self.path, written)
                    if len(text) > MARKDOWN_LIMIT:
                        written = " ".join(part for part in (header, *tail) if part) + conversation_link
                        text, body_arg = outbound(self.path, written)
                    secret_check(text.encode(), f"id={env_id}")
            markdown_checked(text, f"id={env_id} kind={kind} fix=shorten-question-or-link-detail-in-file-issue-or-report")
        return written, text, body_arg

    def _send(self, envelope: Dict, kind: str, text: Union[str, List[Union[str, Verbatim]]], thread_ts: Optional[str],
              attach: str = "", admission: Optional[Callable[[], bool]] = None,
              notice_followup: bool = False, presentation: bool = False,
              ask_post: Optional[Tuple[Dict, str]] = None, conversation_link: str = "",
              forward_citation: Optional[Dict[str, str]] = None) -> Optional[str]:
        """The one outbound rule: the text and any attached file pass the
        secret-value check, a refusal there journaled refused and printed;
        then an in-flight line is synced before the file is uploaded with
        the text as its comment, or the text posted as standard Markdown.
        Slack's refusal goes to `post_refused`. Questions must fit one
        message. A tracker-backed ask or reminder can use a short form after its full
        text passes the secret check. Long reports continue under the original root,
        with acknowledged progress synced after each part. An ambiguous
        write never retries. Returns the
        message ts or the upload's file id; None when nothing landed."""
        env_id = str(envelope["id"])
        try:
            written, text, body_arg = self.outbound_body(envelope, kind, text, attach, ask_post, conversation_link)
            data = checked_file(attach, f"id={env_id} file={attach}") if attach else None
            if forward_citation is not None and not attach and len(text) > MARKDOWN_LIMIT:
                # The full body has passed the secret check. Give the quote's
                # space to the answer before the ordinary continuation path runs.
                excess = len(text) - MARKDOWN_LIMIT
                quote_limit = len(forward_citation["request"]) - excess
                shortened = forward_answer(forward_citation, envelope.get("text", ""), quote_limit)
                written, text, body_arg = self.outbound_body(envelope, kind, shortened)
            parts = [text] if attach else continuations(text)
            digest = hashlib.sha256(json.dumps([thread_ts, parts], ensure_ascii=False).encode()).hexdigest()
            progress = self.state.progress.get(env_id)
        except Refusal as err:
            self._out(envelope, kind, "refused", reason=err.key)
            print_refusal(err)
            return None
        if progress is not None and progress["hash"] != digest:
            self._out(envelope, kind, "refused", reason="continuation-changed")
            notice("continuation-changed", f"id={env_id} reason=hash-mismatch")
            return None
        if env_id in self.state.unknown:
            return None
        if admission is not None and not admission():
            return None
        try:
            if data is not None:
                self._out(envelope, kind, "inflight")
                return self.api.upload(Path(attach).name, data, self.channel, text, thread_ts)
            root = progress["thread"] if progress else thread_ts
            start = progress["next"] if progress else 0
            metadata = None
            screen_only = envelope.get("screen_only") is True
            if presentation or screen_only:
                payload = {"id": env_id}
                if screen_only:
                    payload["screen_only"] = True
                if kind == "ask" and projected_ask_link(envelope):
                    payload["issue_link"] = True
                metadata = {"event_type": "kendex_owner_presentation", "event_payload": payload}
            for index in range(start, len(parts)):
                fields = {"thread": root} if (kind == "presentation" or screen_only) and root else {}
                self._out(envelope, kind, "inflight", **fields)
                ts = str(self.post_message(thread_ts=root, metadata=metadata, **{body_arg: parts[index]})["ts"])
                root = root or ts
                if len(parts) > 1:
                    self._out(envelope, kind, "progress", thread=root, next=index + 1, hash=digest)
        except Refusal as err:
            if notice_followup and thread_ts is not None and err.error == "thread_not_found":
                self.thread_refused(err, thread_ts)
            self.post_refused(err, envelope, kind)
            return None
        if ask_post is not None and root is not None and thread_ts is None:
            ask, _ = ask_post
            excerpt = written if isinstance(written, str) else "".join(
                piece if isinstance(piece, str) else piece.text for piece in written)
            binding = "presentation" if kind == "presentation" else "ask"
            self.bind_presentation(ask, {"ts": root, "text": excerpt}, binding, presentation)
        elif kind == "presentation" and thread_ts is not None:
            self._out(envelope, "notice", "open", thread=thread_ts, message_ts=ts)
        return root

    def reply_metadata(self) -> Optional[str]:
        return "true" if any(kind in ("presentation", "replacement-notice")
                             or kind == "notice" and env_id in self.state.unknown_threads
                             for env_id, kind in self.state.unknown.items()) else None

    def recover_presentation(self, message: Dict, bot_user: str) -> None:
        """Rebind an accepted post after a stop before its Slack stamp was saved."""
        if not self.is_own_post(message, bot_user):
            return
        metadata = message.get("metadata") or {}
        if metadata.get("event_type") != "kendex_owner_presentation":
            return
        payload = metadata.get("event_payload") or {}
        env_id = payload.get("id")
        if not isinstance(env_id, str):
            return
        kind = self.state.unknown.get(env_id)
        at = format_at(float(message["ts"]))
        thread_ts = str(message.get("thread_ts") or message["ts"])
        if kind == "notice" and payload.get("screen_only") is True:
            self.record_notice_post({"id": env_id, "at": at}, thread_ts,
                                    message if thread_ts == str(message["ts"]) else None)
            return
        if thread_ts != str(message["ts"]):
            if kind == "presentation":
                self._out({"id": env_id, "at": at}, "notice", "open", thread=thread_ts, message_ts=message["ts"])
            elif kind == "replacement-notice":
                self._out({"id": env_id, "at": at}, "notice", "resolved", thread=thread_ts)
            return
        if kind in ("ask", "presentation"):
            envelope = {"id": env_id, "at": at}
            self.bind_presentation(envelope, message, kind)
            if kind == "ask" and payload.get("issue_link") is True:
                self._out(dict(envelope, id=ask_issue_id(env_id)), "notice", "resolved", thread=message["ts"])
        elif kind == "overdue" and env_id.endswith(":overdue"):
            self.bind_presentation({"id": env_id[:-len(":overdue")], "at": at}, message, "ask")
            self._out({"id": env_id, "at": at}, "overdue", "resolved", thread=message["ts"])

    def recover_reply_presentation(self, thread_ts: str, bot_user: str) -> None:
        self.recover_confirmed_presentations(thread_ts)
        thread = self.state.threads.get(thread_ts)
        if thread is not None and thread.kind == "ask":
            return
        if any(kind in ("ask", "presentation", "overdue") for kind in self.state.unknown.values()):
            # Queue mode has no channel history scan for unconfirmed posts.
            root = self.read_thread_root(thread_ts, metadata=True)
            if root is not None:
                self.recover_presentation(root, bot_user)

    def recover_confirmed_presentations(self, thread_ts: Optional[str] = None) -> None:
        # The originating mailbox keeps a confirmed binding even when the
        # relay has lost its journal. A refused read leaves the reply due.
        events = self.mail.event_view()
        for envelope in events:
            if envelope["box"] != "to-overseer" or envelope.get("to") != "owner":
                continue
            presentation = envelope.get("presentation") or {}
            delegated = envelope["kind"] == "notice" and "route" in presentation
            if envelope["kind"] != "ask" and not delegated:
                continue
            ts = presentation.get("thread_ts")
            presenter = str(envelope["id"]) if delegated else self.presenter
            if presentation.get("presenter") != presenter or not ts or not presentation.get("thread"):
                continue
            root = presentation_root(presentation["thread"], self.channel, ts) if delegated and envelope.get("ref") else ts
            if root is None or (thread_ts is not None and root != thread_ts):
                continue
            thread = self.state.threads.get(root)
            if root != ts:
                if thread is None or envelope["id"] not in thread.presentations:
                    self.retain_picture_history(envelope, presentation.get("question", {}))
                    state = "resolved" if closes_ask(events, envelope["id"]) else "open"
                    self._out(envelope, "notice", state, thread=root, message_ts=ts)
                continue
            if thread is None or thread.kind == "parent":
                env_id = envelope["id"]
                self.retain_picture_history(envelope, presentation.get("question", {}) if delegated else envelope)
                reminder = overdue_id(env_id)
                closed = closes_ask(events, env_id)
                if (envelope.get("reserved") is True and not closed and not spoken_ask(envelope)
                        and reminder not in self.state.carried and at_epoch(str(envelope["deadline"])) <= self.clock()):
                    # The lost journal may have recorded a reminder. Refuse
                    # its resend before this binding makes it eligible.
                    self._out(dict(envelope, id=reminder), "overdue", "refused", reason=OVERDUE_HISTORY_UNKNOWN)
                # Link publication still requires a Slack permalink read.
                kind = "presentation" if delegated else "ask"
                self.bind_presentation(envelope, {"ts": ts}, kind, closed=closed)

    def retain_picture_history(self, envelope: Dict, question: Dict) -> None:
        # A mailbox thread receipt can outlive the Slack journal. It proves
        # the question posted, but cannot establish that its files did not.
        group = dict(envelope, id=str(envelope["id"]) + ":pictures")
        if question.get("pictures") and group["id"] not in self.state.carried:
            self._out(group, "ask-pictures", "refused", reason="picture-history-unavailable")

    def bind_presentation(self, envelope: Dict, message: Dict, kind: str, retained: bool = True,
                          *, closed: bool = False) -> None:
        ask = kind == "ask"
        presenter = (self.presenter if ask else str(envelope["id"])) if retained else ""
        self._out(envelope, "ask" if ask else "notice", "resolved" if closed else "open",
                  thread=message["ts"], presenter=presenter,
                  parent=self.parent_of(message, "bot", str(envelope["id"])))

    def confirm_presentation(self, envelope: Dict) -> None:
        thread = self.state.post_thread(str(envelope["id"]))
        if thread is not None:
            try:
                presentation = envelope.get("presentation")
                if presentation is None:
                    # A previous relay already posted this ask and retained its
                    # binding. Give that binding a receipt without posting again.
                    presentation = self.mail.present(str(envelope["id"]), self.presenter)
                    if presentation is None or presentation.get("presenter") != self.presenter:
                        return
                    self.bind_presentation(envelope, {"ts": thread}, "ask")
                bound = self.state.threads[thread]
                replacement = bound.presentations.get(str(envelope["id"]))
                if replacement is not None:
                    permalink = replacement.permalink
                    if not permalink:
                        permalink = self.api.get("chat.getPermalink", channel=self.channel,
                                                 message_ts=replacement.ts)["permalink"]
                        if presentation_root(permalink, self.channel, replacement.ts) != thread:
                            raise Refusal("slack-api-failed", f"chat.getPermalink ts={replacement.ts} root={thread}")
                        state = "open" if replacement.open else "resolved"
                        self._out(envelope, "notice", state, thread=thread, message_ts=replacement.ts, permalink=permalink)
                    self.mail.present(str(envelope["id"]), presentation["presenter"], permalink, replacement.ts)
                    return
                if not bound.permalink:
                    permalink = self.api.get("chat.getPermalink", channel=self.channel, message_ts=thread)["permalink"]
                    self._out(envelope, bound.kind, "open" if bound.open else "resolved", thread=thread,
                              presenter=bound.presenter, permalink=permalink)
                self.mail.present(str(envelope["id"]), presentation["presenter"], bound.permalink, thread)
            except Refusal as err:
                # Confirming an existing post must never make it postable again.
                self.fail_post(err, envelope)

    def ask_pieces(self, envelope: Dict, header: str, issue_link: Optional[str] = None) -> List[Union[str, Verbatim]]:
        options = ", ".join(envelope.get("options") or [])
        question = envelope.get("text", "")
        action = envelope.get("do") if envelope.get("ask_type") == "task" else None
        lines = [header]
        if (action and action != question
                and re.sub(r"\r\Z", "", action) != re.sub(r"\r\Z", "", question.split("\n", 1)[0])):
            lines.append(action)
        lines.append(question)
        link = ask_issue(envelope) if issue_link is None else issue_link
        if link:
            lines.append(link)
        if envelope.get("evidence"):
            lines.append("Required evidence: " + envelope["evidence"])
        draft = envelope.get("draft")
        if draft:
            # The owner approves this exact text, so it is posted whole and
            # as typed: a Markdown link would hide its URL.
            lines += [f"Draft to {draft['recipient']} by {draft['medium']}:",
                      Verbatim(draft["text"], f"id={envelope['id']} draft")]
        tail = []
        if options:
            tail.append(f"Options: {options}.")
        if envelope.get("recommend") and not draft:
            tail.append(f"Recommended: {envelope['recommend']}.")
        deadline = deadline_clause(envelope)
        if deadline:
            tail.append(deadline)
        if tail:
            lines.append(" ".join(tail))
        pieces: List[Union[str, Verbatim]] = []
        for line in lines:
            if pieces:
                pieces.append("\n\n")
            pieces.append(line)
        return pieces

    def post_ask(self, envelope: Dict) -> bool:
        """Whether the ask landed and its `open` line was journaled."""
        spoken = spoken_ask(envelope)
        established = (envelope.get("presentation") or {}).get("presenter") == self.presenter
        retained = spoken or established or self.mail.retains_presentations()
        if retained:
            receipt = self.mail.present(str(envelope["id"]), self.presenter)
            if receipt is None or receipt.get("presenter") != self.presenter:
                return False
            envelope = dict(envelope, presentation={"presenter": self.presenter})
        try:
            pieces, header, conversation_link = self.ask_post_content(envelope)
        except Refusal as err:
            self.post_refused(err, envelope, "ask", read=True)
            return False
        ts = self._send(envelope, "ask", pieces, None, presentation=retained,
                        ask_post=(envelope, header), conversation_link=conversation_link)
        if ts is None:
            return False
        if projected_ask_link(envelope):
            self._out(dict(envelope, id=ask_issue_id(str(envelope["id"]))), "notice", "resolved", thread=ts)
        if retained:
            self.confirm_presentation(envelope)
        # A reserved ask first posted past its deadline is its own reminder.
        if envelope.get("reserved") is True and at_epoch(str(envelope["deadline"])) <= self.clock() and not spoken:
            self._out(dict(envelope, id=overdue_id(str(envelope["id"]))), "overdue", "resolved", thread=ts)
        return True

    def ask_header(self, envelope: Dict, *, overdue: bool = False) -> str:
        title = OVERDUE_ASK_TITLE if overdue else "Owner Task from "
        route = (envelope.get("presentation") or {}).get("route")
        root = Path(route["root"]) if route else self.path
        if root == self.owner_home and (route is None or route["destination"] == "local"):
            asker = "Jarvis"
        else:
            segment = "".join(char if char.isprintable() else ascii(char)[1:-1] for char in root.name)
            asker = segment + " overseer"
        return f"{mention(self.binding)} {title}{escape(asker)}:"

    def ask_post_content(
        self, envelope: Dict, issue_link: Optional[str] = None, *, overdue: bool = False,
    ) -> Tuple[List[Union[str, Verbatim]], str, str]:
        header = self.ask_header(envelope, overdue=overdue)
        pieces = self.ask_pieces(envelope, header, issue_link)
        ref = envelope.get("ref")
        thread_ts = self.state.post_thread(str(ref)) if ref and not overdue else None
        conversation_link = ""
        if thread_ts is not None:
            try:
                permalink = self.api.get("chat.getPermalink", channel=self.channel, message_ts=thread_ts)["permalink"]
            except Refusal as err:
                # A deleted reference must not keep the issue off an existing ask.
                if issue_link is None or err.key != "slack-api-failed" or err.error != "message_not_found":
                    raise
            else:
                # The ask needs its own thread so an owner reply answers this ask.
                conversation_link = f"\n\n[Referenced conversation]({permalink})"
                pieces.append(conversation_link)
        return pieces, header, conversation_link

    def overdue_presentation(self, thread: Thread, ask_id: str) -> bool:
        excerpt = (thread.parent or {}).get("excerpt", "")
        if not excerpt and not thread.missing:
            # Mailbox binding recovery knows the stamp, but may have no parent text.
            try:
                message = self.read_thread_root(thread.ts, channel=thread.channel, metadata=True)
            except Refusal as err:
                if err.key == "slack-api-failed" and err.error == "thread_not_found":
                    self.thread_refused(err, thread.ts)
                    return False
                raise
            if message is None:
                raise Refusal("slack-api-failed", f"conversations.replies missing root={thread.ts}")
            metadata = message.get("metadata") or {}
            if metadata.get("event_type") == "kendex_owner_presentation":
                posted_id = (metadata.get("event_payload") or {}).get("id")
                if posted_id:
                    return posted_id == overdue_id(ask_id)
            excerpt = message.get("text") or ""
        # Retained Slack posts may still carry the previous overdue title.
        return re.sub(r"^(?:<@[^>]+> )*", "", excerpt).startswith(
            (OVERDUE_ASK_TITLE, "Overdue, no default. Question from "))

    def post_ask_issue(self, followup: Dict, question: Optional[Dict]) -> None:
        ref = str(followup["ref"])
        thread = self.state.threads.get(self.state.by_envelope.get(ref, ""))
        if thread is None or question is None:
            self._out(followup, "notice", "refused", reason="presentation-unavailable")
            return
        post = thread.presentations.get(ref, thread)
        link = followup["text"]
        try:
            overdue = (question.get("reserved") is True and post is thread
                       and self.overdue_presentation(thread, ref))
            pieces, header, conversation_link = self.ask_post_content(question, link, overdue=overdue)
        except Refusal as err:
            self.post_refused(err, followup, "notice", read=True)
            return
        try:
            _, body, body_arg = self.outbound_body(question, "ask", pieces, ask_post=(question, header),
                                                  conversation_link=conversation_link, issue_link=link)
        except Refusal as err:
            self._out(followup, "notice", "refused", reason=err.key)
            print_refusal(err)
            return
        self._out(followup, "notice", "inflight")
        try:
            self.api.post("chat.update", channel=post.channel or self.channel, ts=post.ts, **{body_arg: body})
        except Refusal as err:
            if err.key == "slack-api-failed":
                # An ambiguous edit can have applied before Slack returned an error.
                # https://docs.slack.dev/reference/methods/chat.update/#errors
                if not err.error or err.error in ("unknown", "internal_error", "fatal_error"):
                    self._out(followup, "notice", "unknown")
                    print_refusal(err)
                    return
                if err.error not in ("request_timeout", "service_unavailable", "ratelimited"):
                    self._out(followup, "notice", "refused", reason=err.key, error=err.error)
                    return
            self.post_refused(err, followup, "notice")
            return
        self._out(followup, "notice", "resolved", thread=thread.ts)

    def predecessor_thread(self, predecessor: str, notices: EventView) -> Optional[str]:
        seen = ScratchKeys()
        while predecessor and predecessor not in seen:
            seen.add(predecessor)
            thread = self.state.post_thread(predecessor)
            if thread:
                return thread
            previous = notices.get(predecessor, owner_notice)
            if previous is None:
                return None
            if predecessor in self.state.unknown:
                # An unknown write stays deduplicated even when a complete Slack read finds no post.
                root = self.state.unknown_threads.get(predecessor)
                method = "conversations.replies" if root else "conversations.history"
                try:
                    messages = list(self.api.paged(method, "messages", channel=self.channel, ts=root,
                                                   oldest=str(at_epoch(previous["at"])), include_all_metadata="true"))
                except Refusal as err:
                    if not root or err.error != "thread_not_found":
                        raise
                    messages = []
                for message in messages:
                    self.recover_presentation(message, self.bot_user)
            thread = self.state.post_thread(predecessor)
            if thread:
                return thread
            predecessor = previous.get("ref")
        return None

    def presentation_question(self, envelope: Dict) -> Dict:
        presentation = envelope["presentation"]
        return dict(presentation["question"], id=envelope["id"], at=envelope["at"],
                    presentation={"route": presentation["route"]})

    def post_presentation(self, envelope: Dict, notices: EventView) -> None:
        question = self.presentation_question(envelope)
        header = self.ask_header(question)
        pieces = self.ask_pieces(question, header)
        predecessor = envelope.get("ref")
        saved = envelope["presentation"].get("thread_ts")
        if predecessor and (predecessor not in self.state.by_envelope or saved):
            self.recover_confirmed_presentations()
            if saved:
                self.confirm_presentation(envelope)
                return
        try:
            thread = self.predecessor_thread(predecessor, notices) if predecessor else None
        except Refusal as err:
            self.fail_post(err, envelope)
            return
        if self._send(envelope, "presentation", pieces, thread, presentation=True, ask_post=(question, header),
                      notice_followup=thread is not None):
            self.confirm_presentation(envelope)

    def post_overdue(self, envelope: Dict) -> None:
        """A reserved ask past its deadline gets one reminder in its thread,
        under its own journal id so no later poll posts it again. If Slack
        deleted the thread, the reminder's thread takes over its binding."""
        ask_id = str(envelope["id"])
        reminder = dict(envelope, id=overdue_id(ask_id))
        thread_ts = self.state.post_thread(ask_id)
        if thread_ts is not None:
            text = f"{mention(self.binding)} This Owner Task is overdue and still waiting for your answer."
            link = ask_issue(envelope)
            if link:
                text = f"{text} {link}"
            if self._send(reminder, "overdue", text, thread_ts) is not None:
                self._out(reminder, "overdue", "resolved", thread=thread_ts)
            return
        header = self.ask_header(envelope, overdue=True)
        # A new thread may be the owner's first sight of the question, so it
        # gets the full presentation when it fits.
        binding = self.state.threads.get(self.state.by_envelope.get(ask_id, ""))
        established = (envelope.get("presentation") or {}).get("presenter") == self.presenter or (
            binding is not None and binding.presenter == self.presenter)
        retained = established or self.mail.retains_presentations()
        if retained and not envelope.get("presentation"):
            receipt = self.mail.present(ask_id, self.presenter)
            if receipt is None or receipt["presenter"] != self.presenter:
                return
            envelope = dict(envelope, presentation={"presenter": self.presenter})
        landed = self._send(reminder, "overdue", self.ask_pieces(envelope, header), None, presentation=retained,
                            ask_post=(envelope, header))
        if landed is None:
            return
        if retained:
            self.confirm_presentation(envelope)
        self._out(reminder, "overdue", "resolved", thread=landed)

    def post_notice(self, envelope: Dict, record: Optional[Dict] = None) -> None:
        """Resolve the reference's thread only when the notice uses it."""
        thread_ts = None
        followup = False
        citation = None
        text = envelope.get("text", "")
        if notice_uses_thread(envelope):
            ref = envelope["ref"]
            thread_ts = self.state.post_thread(str(ref))
            if thread_ts is None and record and "forward_ref" in record:
                thread_ts = self.state.post_thread(record["forward_ref"])
                if thread_ts is None:
                    citation = record.get("citation")
            followup = record is not None and "notice_parent" in record
            if followup and thread_ts is None:
                parent = record["notice_parent"]
                state = self.state
                if (parent and ref not in state.by_envelope and ref not in state.unknown
                        and ref not in state.refused and ref not in self.skipped):
                    return
                notice("notice-parent-unavailable", f"id={envelope['id']} ref={ref}", file=sys.stderr)
        attach = str(envelope.get("attach") or "")
        replacement = envelope.get("owner_followup") == "replacement"
        kind = "replacement-notice" if replacement else "notice"
        body = forward_answer(citation, text) if citation is not None else text
        landed = self._send(envelope, kind, body, thread_ts, attach,
                            notice_followup=followup or bool(envelope.get("owner_followup")), presentation=replacement,
                            forward_citation=citation)
        if landed is None:
            return
        if attach:
            self._out(envelope, "notice", "file", file=landed)
        else:
            parent = None if thread_ts else {"ts": landed, "text": body}
            self.record_notice_post(envelope, thread_ts or landed, parent)

    def record_notice_post(self, envelope: Dict, thread_ts: str, parent: Optional[Dict]) -> None:
        fields = {} if parent is None else {"parent": self.parent_of(parent, "bot", str(envelope["id"]))}
        self._out(envelope, "notice", "resolved", thread=thread_ts, **fields)

    def post_answer(self, envelope: Dict, ask: Dict) -> None:
        ask_id = str(envelope.get("re", ""))
        if ask_id not in self.state.by_envelope:
            self.skipped.add(str(envelope["id"]))
            return
        thread_ts = self.state.post_thread(ask_id)
        if envelope.get("by") == "default":
            text = f"No answer by the deadline: {envelope.get('text', '')} stands."
        elif envelope.get("delivery_id") and not str(envelope["delivery_id"]).startswith(JARVIS_ANSWER_KEY):
            # The writer's record belongs in lane-mail; the ask owns the choices.
            option = next((line for line in envelope.get("text", "").splitlines()
                           if line in ask.get("options", [])), None)
            text = f"Answered: {option}." if option is not None else "Answered outside the chat."
        else:
            text = f"Answered in the chat: {envelope.get('text', '')}"
        landed = self._send(envelope, "answer", text, thread_ts)
        if landed is not None:
            fields = {} if thread_ts else {"parent": self.parent_of(
                {"ts": landed, "text": text}, "bot", str(envelope["id"]))}
            self._out(envelope, "answer", "resolved", thread=thread_ts or landed, **fields)


    # -- the record --status reads --------------------------------------------

    def compact_daily(self, today: str) -> None:
        """Once a day, on the first poll of a new UTC day; the first start
        only records the day, so `slack compact` is what compacts sooner."""
        if self.compacted_day == today:
            return
        if self.compacted_day:
            compact(self.path, self.settings.horizon(self.clock()))
            self.state = read_journal(self.path)
            self.journal = Journal(self.path, self.state)
        self.compacted_day = today

    def record_status(self, ok: bool, error: str, code: str, connection: str, since: str, connection_error: str) -> None:
        delivered = max(self.state.delivered, key=float, default="")
        write_status(
            self.path,
            {
                "pid": os.getpid(),
                "code": code,
                "compacted_day": self.compacted_day,
                "channel": self.channel,
                "bound_at": self.binding.bound_at,
                "poll_seconds": self.settings.poll_seconds,
                "inbound": self.settings.inbound,
                "last_poll": self.clock(),
                "last_poll_ok": ok,
                "last_error": error,
                "last_delivered_ts": delivered,
                "seen_ts": self.state.seen_ts,
                "unknown": sorted(self.state.unknown),
                "refused": sorted(env_id for env_id, reason in self.state.refused.items()
                                  if reason not in (OVERDUE_HISTORY_UNKNOWN, PRESENTATION_CLOSED_BEFORE_POST)),
                "open_asks": self.state.open_asks(),
                "calls_last_minute": self.api.calls_last_minute(),
                "connection": connection,
                "connection_since": since,
                "connection_error": connection_error,
                "held_by": JARVIS_SESSION if self.state.held else "",
                "app_in_channel": self.app_in_channel,
                "post_scope_missing": self.post_scope_missing,
            },
        )


class Relay:
    def __init__(
        self,
        roots: List[Path],
        settings: Settings,
        api: Slack,
        clock: Callable[[], float] = time.time,
        sleep: Callable[[float], None] = time.sleep,
    ) -> None:
        # The code this image runs, read before anything else so that the
        # window between the imports and the reading stays short; `reading`
        # is the last poll's reading of the code on disk.
        self.code = fingerprint()
        self.reading = self.code
        self.settled = False
        self.settings = settings
        self.api = api
        self.clock = clock
        self.sleep = sleep
        self.progress: Callable = lambda stage, done=False: None
        self.paths = roots
        self.report_root = self.served("SLACK_REPORT_ROOT", settings.report_root)
        self.owner_home = self.configured_owner_home()
        # SLACK_OWNERS as Slack ids for commands and the Home tab, resolved
        # on first use; a root's binding can hold an owner since removed.
        self.owner_set: Optional[Set[str]] = None
        self.status_renamed = STATUS_RENAMED
        self.home_off = False
        self.roots: List[RootRelay] = []
        self.by_channel: Dict[str, RootRelay] = {}
        self.root_errors: Dict[Path, str] = {}
        self.channels: Dict[Path, str] = {}
        # Two roots on one channel would each deliver every owner message
        # into their own mailbox and both post there.
        for path in roots:
            self.claim_channel(path, read_binding(path).channel)
        auth = api.get("auth.test")
        self.bot_user = str(auth["user_id"])
        self.bot_id = str(auth.get("bot_id") or "")
        # The channels the bot user is in, or the refusal of the last read;
        # None before the first.
        self.joined: Optional[Union[Set[str], Refusal]] = None
        self.joined_at = 0.0
        self.socket: Optional[WebSocket] = None
        # `connected`, `reconnecting` while the relay tries to open a
        # connection, or `disconnected` for a run that opens none; `since`
        # is the UTC second the state began.
        self.connection = "disconnected"
        self.since = format_at(clock())
        # The last refused connect or drop while the relay reconnects; empty
        # once a connection opens.
        self.connection_error = ""
        self.opened = False
        self.incoming: queue.Queue = queue.Queue()
        self.stop_reader = threading.Event()
        self.reader: Optional[threading.Thread] = None
        for path in self.paths:
            self.start_root(path)

    def configured_owner_home(self) -> Optional[Path]:
        for argv in (self.settings.asks_command, self.settings.home_command):
            if not argv or Path(argv[0]).name != "jarvis-session" or argv[1:3] != ("owner-asks", "render"):
                continue
            if len(argv) == 5 and argv[3] == "--home" and argv[4]:
                return Path(os.path.realpath(argv[4]))
            if len(argv) == 4 and argv[3].startswith("--home=") and argv[3][7:]:
                return Path(os.path.realpath(argv[3][7:]))
        return None

    def served(self, name: str, path: Optional[Path]) -> Optional[Path]:
        """A setting's checkout as the root this relay serves under that
        path, refused at start when it is none of them: an overseer the
        relay does not serve would answer into a channel no relay posts."""
        if path is None:
            return None
        real = Path(os.path.realpath(path))
        if real not in self.paths:
            raise Refusal("setting-invalid", f"{name}={path} fix=name a checkout this relay's --root serves")
        return real

    def claim_channel(self, path: Path, channel: str) -> None:
        for other, bound in self.channels.items():
            if bound == channel and other != path:
                raise Refusal(
                    "channel-shared", f"{channel} roots={other},{path} fix=run `slack setup --name NAME` in one of them"
                )
        self.channels[path] = channel

    def start_root(self, path: Path) -> bool:
        root = None
        try:
            previous = self.by_channel.get(self.channels[path])
            post_identity: Union[Dict[str, str], Refusal]
            try:
                post_identity = load_post_identity(path)
            except Refusal as err:
                post_identity = err.with_traceback(None)
            root = RootRelay(path, self.settings, load_presence(path), self.api, self.clock, self.bot_user,
                             bot_id=self.bot_id, owner_home=self.owner_home, post_identity=post_identity)
            if previous is not None:
                root.pending_live = previous.pending_live
            self.claim_channel(path, root.channel)
            # Keep event acceptance and held deliveries at their root even
            # when its mailbox command is absent during an install update.
            self.by_channel[root.channel] = root
            root._mail = LaneMail(path)
            root.lock.acquire()
            root.prepare_hold()
            if self.socket is not None:
                root.journal.append(t="connect", at=self.since)
        except Refusal as err:
            if root is not None:
                root.hold_lock.release()
                root.lock.release()
            self.root_failed(path, err)
            return False
        self.roots.append(root)
        self.by_channel[root.channel] = root
        return True

    def poll_once(self) -> bool:
        """One poll of every root; False when any root's poll was refused
        or the code on disk could not be read."""
        code_error = self.read_code()
        clean = code_error == ""
        today = datetime.datetime.fromtimestamp(self.clock(), datetime.timezone.utc).date().isoformat()
        active = {root.path for root in self.roots}
        for path in self.paths:
            if path not in active and not self.start_root(path):
                clean = False
        if self.clock() - self.joined_at >= MEMBERSHIP_SECONDS:
            self.read_joined()
        for root in self.roots:
            try:
                root.app_in_channel = root.channel in self.joined if isinstance(self.joined, set) else None
                root.compact_daily(today)
                root.poll(self.bot_user)
                # A refused membership read holds no post back; it fails the
                # poll's record after the posts, so --status names it.
                if isinstance(self.joined, Refusal):
                    raise self.joined
                root.record_status(code_error == "", code_error, self.code, self.connection, self.since, self.connection_error)
                self.root_errors.pop(root.path, None)
            except Exception as err:
                root.end_poll()
                self.root_failed(root, err)
                clean = False
        return clean

    def read_joined(self) -> None:
        """The private channels the relay's own bot user is a member of,
        from one complete read, or the refusal of that read. Slack lists a
        private channel to a member alone
        (https://docs.slack.dev/reference/methods/users.conversations), so
        a bound channel absent from it is one whose messages the app never
        hears. The read runs on the worker every root's poll waits on, so a
        429 ends it unretried and the last answer or refusal stands until
        Slack's Retry-After has passed."""
        if not self.api.method_ready("users.conversations"):
            return
        try:
            self.joined = {str(item["id"]) for item in self.api.paged(
                "users.conversations", "channels", retries=0, user=self.bot_user, types="private_channel")}
        except Refusal as err:
            self.joined = err
        self.joined_at = self.clock()

    def read_code(self) -> str:
        """One reading of the code on disk; `settled` once it differs from
        the running code and matches the last poll's reading. An unreadable
        file keeps the running code and returns its keyed refusal for the
        status record."""
        try:
            reading = fingerprint()
        except Refusal as err:
            print_refusal(err)
            return f"{err.key}={err.value}"
        self.settled = reading != self.code and reading == self.reading
        self.reading = reading
        return ""

    def root_failed(self, root: Union[Path, RootRelay], err: Exception) -> None:
        """Record one root's failure without letting its status write stop
        other roots. A dead token still stops the shared relay."""
        if isinstance(err, Refusal) and (
            err.key in ("slack-auth-failed", "root-unbound", "binding-invalid", "channel-shared")
            or isinstance(err, LockRefusal) and err.lock_name == LOCK
        ):
            raise err
        path = root if isinstance(root, Path) else root.path
        error = f"{err.key}={err.value}" if isinstance(err, Refusal) else f"{type(err).__name__}: {err}"
        status_error = ""
        try:
            if isinstance(root, RootRelay):
                root.record_status(False, error, self.code, self.connection, self.since, self.connection_error)
        except Exception as status_err:
            # A broken root can also refuse its status write. Keep the
            # primary diagnostic and continue serving the other roots.
            status_error = f" status={type(status_err).__name__}: {status_err}"
        if self.root_errors.get(path) != error:
            failure = Refusal(err.key, f"{err.value} root={path}{status_error}") if isinstance(err, Refusal) else Refusal(
                "root-poll-failed", f"{path} cause={error}{status_error}"
            )
            print(keyed(failure.key, failure.value), file=sys.stderr, flush=True)
            self.root_errors[path] = error

    def run(self, once: bool) -> int:
        """`--once` is one poll of every root with no connection, its
        catch-up included; otherwise the connection loop, which a dead token
        or a settled code update alone ends."""
        print(keyed("listening", f"{len(self.paths)} poll_seconds={self.settings.poll_seconds}"), flush=True)
        # At start, beside the bot user's own read, so the first status record
        # carries the answer and no poll waits on it.
        self.read_joined()
        if once:
            self.progress("poll")
            queue_ok = self.poll_queue() if self.settings.inbound == "queue" else True
            result = 0 if self.poll_once() and queue_ok else 1
            self.progress("poll", True)
            return result
        if self.settings.inbound == "queue":
            self.run_queue()
            self.reexec()
        app_api = Slack(self.settings.app_token, self.settings.api_url, token_name="SLACK_APP_TOKEN", scope="connections:write",
                        progress=self.progress)
        next_poll = retry_at = self.clock()
        delay = RETRY_FIRST_SECONDS
        try:
            self.run_connected(app_api, next_poll, retry_at, delay)
        finally:
            self.progress("reader-stop")
            self.stop_reader.set()
            if self.reader is not None:
                self.reader.join()
        self.progress("reload")
        self.reexec()

    def run_queue(self) -> None:
        """The queue owns inbound work; no socket or history source exists."""
        next_poll = self.clock()
        while True:
            self.progress("queue")
            self.poll_queue()
            self.progress("queue", True)
            if self.clock() >= next_poll:
                self.progress("poll")
                self.poll_once()
                self.progress("poll", True)
                if self.settled:
                    return
                next_poll = self.clock() + self.settings.poll_seconds
            self.sleep(1)

    def poll_queue(self) -> bool:
        from inbound import drain

        clean = True
        for root in self.roots:
            try:
                root.begin_poll()
                root.seed_before_inbound()
                drain(root, self.bot_user)
            except Exception as err:
                self.root_failed(root, err)
                clean = False
        return clean

    def reexec(self) -> NoReturn:
        """This image replaced by the launcher on the code on disk: the same
        process id and arguments, and the caller's own environment, so the
        launcher reads the settings again from the layers a fresh start
        reads. The lock file closes with this image and the new one takes
        it again; its connect runs the catch-up for the gap."""
        notice("reloading", f"{self.reading} running={self.code}")
        sys.stderr.flush()
        try:
            os.execve(str(LAUNCHER), [str(LAUNCHER), *sys.argv[1:]], {
                **CALLER_ENV, "_KENDEX_SLACK_RENAMED_SETTINGS": json.dumps(sorted(RENAMED_SETTINGS)),
                "_KENDEX_SLACK_RENAMED_STATUS": "1" if self.status_renamed else "0",
            })
        except OSError as err:
            raise Refusal("reexec-failed", f"{LAUNCHER} ({err.strerror})") from err

    def run_connected(self, app_api: Slack, next_poll: float, retry_at: float, delay: float) -> None:
        """Worker loop; all persistent state and API calls stay here. It
        returns after the poll that finds a settled code update the relay
        can reload onto."""
        while True:
            if self.socket is None and self.clock() >= retry_at:
                self.progress("connect")
                opened = self.open(app_api)
                self.progress("connect", True)
                if opened:
                    delay = RETRY_FIRST_SECONDS
                    next_poll = self.clock()
                else:
                    retry_at = self.clock() + delay
                    delay = min(2 * delay, RETRY_MAX_SECONDS)
            if self.clock() >= next_poll:
                self.progress("poll")
                self.poll_once()
                self.progress("poll", True)
                if self.settled and self.close_for_reload():
                    return
                next_poll = self.clock() + self.settings.poll_seconds
            if self.socket is None:
                self.progress("reconnect-wait")
                self.sleep(max(0.0, min(next_poll, retry_at) - self.clock()))
                continue
            self.progress("socket-wait")
            self.listen_until(next_poll)
            if self.socket is None:
                retry_at = self.clock()

    def close_for_reload(self) -> bool:
        """Whether the connection closed with nothing acknowledged left
        undelivered, so the relay can re-execute. A relay reconnecting or
        holding a refused live delivery keeps its connection state and
        waits for a later poll. The reader stops before the queue is
        delivered, so nothing is acknowledged after; a delivery refused then
        leaves the connection closed for the loop to open again."""
        if self.socket is None or any(root.pending_live for root in self.by_channel.values()):
            return False
        assert self.reader is not None, "an open connection has a reader"
        self.stop_reader.set()
        self.reader.join()
        closed: Optional[Closed] = None
        while not self.incoming.empty():
            envelope = self.incoming.get_nowait()
            if isinstance(envelope, Closed):
                closed = envelope
            else:
                self.deliver(envelope)
        if closed is not None:
            self.drop(str(closed))
            return False
        self.socket = None
        self.set_connection("reconnecting")
        for root in self.roots:
            root.journal.append(t="disconnect", at=self.since, reason="reload")
        return not any(root.pending_live for root in self.by_channel.values())

    def set_connection(self, connection: str) -> None:
        """The connection state as the next status record shows it; `since`
        moves only when the state changes."""
        if connection != self.connection:
            self.connection = connection
            self.since = format_at(self.clock())

    def refused(self, err: Refusal) -> None:
        """A connect refused or a connection dropped: printed, and carried
        as the connection error while the relay reconnects."""
        print_refusal(err)
        self.connection_error = f"{err.key}={err.value}"
        self.set_connection("reconnecting")

    def open(self, app_api: Slack) -> bool:
        """A new connection, ready once Slack's `hello` arrives: journaled
        `connect` the first time and `reconnect` after, every root's
        catch-up then due. False, with the refusal printed, when Slack or
        the network refused it; a token no retry mends stops the relay."""
        try:
            url = str(app_api.post("apps.connections.open")["url"])
            self.progress("connect")
            socket = WebSocket.connect(url, IDLE_SECONDS)
        except Refusal as err:
            if err.key == "slack-auth-failed":
                raise
            self.refused(err)
            return False
        except Closed as err:
            self.refused(Refusal("socket-lost", str(err)))
            return False
        try:
            hello = json.loads(socket.recv(HELLO_SECONDS) or "{}")
            if not isinstance(hello, dict) or hello.get("type") != "hello":
                raise Closed("no hello")
        except (Closed, ValueError) as err:
            socket.close()
            self.refused(Refusal("socket-lost", f"hello ({err})"))
            return False
        self.socket = socket
        self.stop_reader.clear()
        self.reader = threading.Thread(target=self.read_socket, args=(socket,), daemon=True)
        self.reader.start()
        self.set_connection("connected")
        self.connection_error = ""
        kind = "reconnect" if self.opened else "connect"
        self.opened = True
        for root in self.roots:
            root.journal.append(t=kind, at=self.since)
            root.due = set()
        notice(kind + "ed", self.since)
        return True

    def drop(self, reason: str) -> None:
        """The connection closed, journaled `disconnect` with `reason`."""
        assert self.socket is not None, "drop needs an open connection"
        assert self.reader is not None, "drop needs a reader"
        self.reader.join()
        self.socket = None
        self.set_connection("reconnecting")
        for root in self.roots:
            root.journal.append(t="disconnect", at=self.since, reason=reason)
        self.refused(Refusal("socket-lost", reason))

    def listen_until(self, deadline: float) -> None:
        """Envelopes off the connection until `deadline` or a drop, the
        silent drop `WebSocket.recv` finds among them."""
        assert self.socket is not None, "listen needs an open connection"
        while self.clock() < deadline:
            try:
                envelope = self.incoming.get(timeout=max(0.0, deadline - self.clock()))
            except queue.Empty:
                return
            if isinstance(envelope, Closed):
                self.progress("reader-stop")
                self.drop(str(envelope))
                return
            self.progress("delivery")
            self.deliver(envelope)
            self.progress("socket-wait")

    def read_socket(self, socket: WebSocket) -> None:
        """The single reader owns sends and closes; it never calls the worker."""
        try:
            while not self.stop_reader.is_set():
                text = socket.recv(1.0)
                if text is not None:
                    self.envelope(socket, text)
        except Exception as err:
            self.incoming.put(Closed(str(err)))
        finally:
            socket.close()

    def envelope(self, socket: WebSocket, text: str) -> None:
        """One envelope: acknowledged by its envelope_id before anything
        else. For a message event, the catch-up covers a stop after the
        acknowledgement within its lookback, and the journal skips an
        envelope Slack sent again; a slash command or Home event lost after
        its acknowledgement is not recovered. A `disconnect` drops the
        connection for a new one; other envelopes enter the worker queue
        without any API, journal or mailbox call."""
        try:
            envelope = json.loads(text)
        except ValueError as err:
            raise Closed("envelope not JSON") from err
        if not isinstance(envelope, dict):
            raise Closed("envelope not an object")
        if envelope.get("envelope_id"):
            socket.send_text(json.dumps({"envelope_id": envelope["envelope_id"]}))
        if envelope.get("type") == "disconnect":
            raise Closed(f"slack-{envelope.get('reason', 'unknown')}")
        self.incoming.put(envelope)

    def deliver(self, envelope: Dict) -> None:
        """Route an acknowledged envelope on the worker: a slash command, an
        opened Home tab, or a message event by its channel."""
        payload = envelope.get("payload") or {}
        if envelope.get("type") == "slash_commands":
            self.command(payload)
            return
        if envelope.get("type") != "events_api":
            return
        event = payload.get("event") or {}
        if event.get("type") == "app_home_opened":
            if event.get("tab") == "home":
                self.home(str(event.get("user") or ""))
            return
        root = self.by_channel.get(str(event.get("channel", "")))
        if event.get("type") != "message" or root is None:
            return
        try:
            root.on_message(event, self.bot_user, active=root in self.roots)
        except Refusal as err:
            self.root_failed(root, err)
            root.due = set()

    # -- slash commands and the Home tab --------------------------------------

    def owner_ids(self) -> Set[str]:
        """The one owner gate of commands and the Home tab: SLACK_OWNERS,
        which a running relay never rereads, resolved once it resolves."""
        if self.owner_set is None:
            self.owner_set = set(resolve_owner_ids(self.api, self.settings.owners).values())
        return self.owner_set

    def command(self, payload: Dict) -> None:
        """One slash command, answered by one ephemeral reply to its
        response_url. A dead token stops the relay; any other refusal is
        printed and the relay goes on."""
        name = str(payload.get("command") or "")
        url = str(payload.get("response_url") or "")
        if not url:
            print(keyed("command-unanswerable", name or "-"), file=sys.stderr, flush=True)
            return
        try:
            text = self.command_reply(name, payload)
            self.api.respond(url, {"response_type": "ephemeral", "text": text})
        except Refusal as err:
            if err.key == "slack-auth-failed":
                raise
            print_refusal(err)

    def command_reply(self, name: str, payload: Dict) -> str:
        handler = COMMANDS.get(name)
        if handler is None:
            return f"{name} is not a command this relay answers."
        try:
            if str(payload.get("user_id") or "") not in self.owner_ids():
                return NOT_OWNER_COMMAND
            if name == "/status" and not self.status_renamed:
                notice("command-renamed", "/status fix=/lanes remove-in=2.0.0", file=sys.stderr)
                self.status_renamed = True
            return handler(self, payload)
        except Refusal as err:
            if err.key == "slack-auth-failed":
                raise
            print_refusal(err)
            return f"{name} failed ({err.key}); nothing more is shown here."

    def command_output(self, setting: str, argv: Tuple[str, ...]) -> Tuple[str, str, str]:
        """A configured command's stdout, output-limit annotation and failure
        cause. Only the owner-ask renderer receives candidate failure stdout.
        The cause is `start`, `timeout`, `exit-N` or `empty`, printed as
        `command-failed`, or the refusal key of the secret-value
        check, printed as that refusal. No payload field reaches its argv,
        environment or stdin. It runs in the directory the relay started
        in, with the caller's own environment, which holds no setting the
        launcher loaded from the checkout's files, and its stderr goes to
        the relay's stderr, never to Slack."""
        self.progress("command:" + setting)
        out, err = "", ""
        result = None
        setup = ""
        try:
            result = run_bounded(list(argv), Path.cwd(), COMMAND_SECONDS, env=CALLER_ENV,
                                 command_output_limit=COMMAND_OUTPUT_BYTES)
            out, err = result.stdout, result.stderr
            cause = "" if result.returncode == 0 else f"exit-{result.returncode}"
        except subprocess.TimeoutExpired as exc:
            result = exc.result
            err = exc.stderr
            cause = "timeout"
        except CommandSetupError as exc:
            result = exc.result
            err = result.stderr
            cause = "start"
            setup = f" operation={exc.operation} errno={exc.errno}"
        except OSError:
            cause = "start"
        finally:
            self.progress("command:" + setting, True)
        if err:
            sys.stderr.write(err)
        cuts = []
        if result is not None:
            if result.scoring == "absent":
                notice("command-score-unavailable", f"{setting} cause=absent", file=sys.stderr)
            cuts = [stream for stream in ("stdout", "stderr") if getattr(result, stream + "_cut")]
            if result.stderr_cut:
                notice("command-output-cut", f"{setting} stream=stderr bytes={COMMAND_OUTPUT_BYTES}", file=sys.stderr)
        annotation = f"{', '.join(cuts)} output cut at {COMMAND_OUTPUT_BYTES} bytes. " if cuts else ""
        out = out.strip()
        if not cause and not out and not (result and result.stdout_cut):
            cause = "empty"
        if cause:
            print(keyed("command-failed", f"{setting} cause={cause}{setup}"), file=sys.stderr, flush=True)
            # The owner views accept a versioned unavailable response on exit 1.
            # The renderer validates and screens the complete capture before display.
            if (cause == "exit-1" and setting in ("SLACK_ASKS_COMMAND", "SLACK_HOME_COMMAND")
                    and not result.stdout_cut):
                return out, annotation, cause
            return "", annotation, cause
        try:
            secret_check(out.encode(), f"command={setting}", complete=not result.stdout_cut)
        except Refusal as refusal:
            print_refusal(refusal)
            if result.stdout_cut:
                annotation += "Whole-output secret checking is unavailable. "
            return "", annotation, refusal.key
        return out, annotation, ""

    def answer_with(self, name: str, setting: str, argv: Tuple[str, ...]) -> str:
        """The reply of a command that shows a configured command's output."""
        if not argv:
            return f"{name} is not enabled on this relay; {setting} turns it on."
        text, annotation, cause = self.command_output(setting, argv)
        if name == "/asks":
            rendered = checked_owner_ask_sections(text, name, setting, REPLY_CHARS, 1, " Open App Home for more.",
                                                  failed=bool(cause))
            if rendered is not None:
                return rendered[0]
        if cause:
            return annotation + withheld(name, cause)
        return bounded(annotation + text, REPLY_CHARS)

    def report(self, payload: Dict) -> str:
        """/report: one directive to SLACK_REPORT_ROOT's overseer, keyed by
        the command's trigger_id, so a payload Slack sends again lands
        nothing twice. lane-mail judges whether an overseer is recorded."""
        root = self.report_root
        if root is None:
            return "/report is not enabled on this relay; SLACK_REPORT_ROOT turns it on."
        trigger = payload.get("trigger_id")
        if not isinstance(trigger, str) or not TRIGGER.fullmatch(trigger):
            return "/report carried no usable trigger_id; nothing was sent."
        outcome, value = LaneMail(root).directive(REPORT_TEXT, f"{COMMAND_KEY}{trigger}")
        if outcome == "absent":
            return f"No overseer is recorded at {root}; nothing was sent."
        return f"Report requested from the overseer at {root} (id={value})."

    def home(self, user: str) -> None:
        """The Home tab of an owner who opened it: SLACK_HOME_COMMAND's
        output, published by views.publish on each app_home_opened, and
        nothing polls to keep it fresh. A failed command publishes its
        cause in place of the output, since Slack keeps showing the last
        view published. An unset setting and Slack's not_enabled are one
        outcome, Home off for this process, printed once."""
        if self.home_off:
            return
        if not self.settings.home_command:
            self.home_disabled("setting")
            return
        try:
            if user not in self.owner_ids():
                return
            setting = "SLACK_HOME_COMMAND"
            text, annotation, cause = self.command_output(setting, self.settings.home_command)
            rendered = checked_owner_ask_sections(text, setting, setting, SECTION_CHARS, HOME_BLOCKS, failed=bool(cause))
            blocks = slack_sections(rendered) if rendered is not None else home_blocks(
                annotation + (withheld("SLACK_HOME_COMMAND", cause) if cause else text))
            # views.publish takes `view` as a JSON-encoded string
            # (https://docs.slack.dev/reference/methods/views.publish).
            self.api.post("views.publish", user_id=user, view=json.dumps({"type": "home", "blocks": blocks}))
        except Refusal as err:
            if err.key == "slack-auth-failed":
                raise
            if err.error == "not_enabled":
                self.home_disabled("slack")
                return
            print_refusal(err)

    def home_disabled(self, cause: str) -> None:
        self.home_off = True
        print(keyed("home-not-enabled", cause), file=sys.stderr, flush=True)


# The one command dispatch table: each slash command the relay answers and
# the reply its worker builds.
COMMANDS: Dict[str, Callable[[Relay, Dict], str]] = {
    "/lanes": lambda relay, payload: relay.answer_with("/lanes", "SLACK_STATUS_COMMAND", relay.settings.status_command),
    "/asks": lambda relay, payload: relay.answer_with("/asks", "SLACK_ASKS_COMMAND", relay.settings.asks_command),
    "/report": lambda relay, payload: relay.report(payload),
}
# Retired consumer name remains readable until kendex 2.0.0.
COMMANDS["/status"] = COMMANDS["/lanes"]
