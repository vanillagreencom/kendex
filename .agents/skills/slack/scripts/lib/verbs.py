"""The verbs beside `listen`: setup, post, read, thread, compact, install and status."""

from __future__ import annotations

import itertools
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import List, Optional

from api import POST_CUSTOMIZE_SCOPE, Slack, markdown_checked
from markup import outbound, plain
from refusals import Refusal, keyed, notice
from relay import LAUNCHER, RECONNECT_BOUND_SECONDS, author_of, jarvis_session_held, mention, resolve_owner_ids
from secret import check as secret_check
from secret import checked_file
from settings import CALLER_ENV, Settings, load, load_post_identity, load_presence, user_handle
from store import Binding, RelayLock, compact, format_at, journal_exists, parse_at, read_binding, read_status, write_binding

UNIT = "slack-listen.service"
# Seconds between the restart and the read of the unit's state: long
# enough for a relay refusing its settings or its binding to have exited.
START_WAIT_SECONDS = 2
UNIT_TEMPLATE = Path(__file__).resolve().parents[2] / "systemd" / UNIT
CHANNEL_NAME = re.compile(r"[^a-z0-9_-]+")
TOLERATED_INVITE = {"already_in_channel", "cant_invite_self"}


# Seconds a command run from the root has to answer.
ANSWER_SECONDS = 30
# The line a runtime wrapper's stderr opens with while it builds the program
# it found absent.
SETUP_BUILDING = re.compile(r"[\w-]+: setup-building ")

# Slack's limit for conversations.setPurpose.
PURPOSE_LIMIT = 250
SIDE_PLACE = {"vm": "on the control VM", "local": "on a local machine"}
LINEAR_WORKSPACE = re.compile(r"https://linear\.app/([^/\s\"]+)/issue/")


def default_channel_name(root: Path, person: str, side: str) -> str:
    """`<person>-<repo>-<side>`, the owner's rule of 2026-09-30: channel names
    are unique per workspace, so the person and the side keep two overseers
    of one repository apart. Slack's 80-character cap shortens the repository
    alone, so the person and the side always stand."""
    head, tail = slug(person)[:40], slug(side)
    return f"{head}-{slug(repo_name(root))[:80 - len(head) - len(tail) - 2].strip('-')}-{tail}"


def slug(text: str) -> str:
    return CHANNEL_NAME.sub("-", text.lower()).strip("-")


def answer(root: Path, *args: str, forward_setup: bool = False) -> Optional[str]:
    """A command's stdout run from the root, None where it does not answer.
    With forward_setup a runtime wrapper's unbuilt answer passes through: its
    exit 69 with its stderr, and a call past the bound whose stderr opened
    with the wrapper's `setup-building` line, that stderr and exit 69."""
    try:
        proc = subprocess.run(
            list(args), cwd=str(root), env=CALLER_ENV, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE if forward_setup else subprocess.DEVNULL,
            text=True, timeout=ANSWER_SECONDS, check=False,
        )
    except subprocess.TimeoutExpired as exc:
        held = exc.stderr or b""
        text = held.decode(errors="replace") if isinstance(held, bytes) else held
        if forward_setup and SETUP_BUILDING.match(text):
            sys.stderr.write(text if text.endswith("\n") else text + "\n")
            raise SystemExit(69)
        return None
    except OSError:
        return None
    if forward_setup and proc.returncode == 69:
        sys.stderr.write(proc.stderr)
        raise SystemExit(proc.returncode)
    return proc.stdout.strip() if proc.returncode == 0 else None


def origin_url(root: Path) -> Optional[str]:
    """origin as a browsable URL: scp form as https, credentials and .git dropped."""
    url = answer(root, "git", "remote", "get-url", "origin")
    if not url:
        return None
    url = re.sub(r"^[^/@]+@([^:/]+):", r"https://\1/", url)
    url = re.sub(r"^(\w+://)[^/@]*@", r"\1", url)
    return re.sub(r"\.git$", "", url.rstrip("/"))


def repo_name(root: Path) -> str:
    url = origin_url(root)
    return url.rsplit("/", 1)[-1] if url else root.name


def lane_side(root: Path) -> str:
    """`vm` where the root's orch lane host is a hosted fleet, whose overseer
    runs on a control host; `local` where it resolves local or orch is absent."""
    script = root / ".agents" / "skills" / "orch" / "scripts" / "orch-runtime"
    if not script.is_file():
        return "local"
    host = answer(root, str(script), "host", "resolve", forward_setup=True)
    if host is None:
        raise Refusal("setting-invalid", f"root={root} orch-runtime=unanswered")
    return "local" if host == "local" else "vm"


def purpose_line(root: Path, side: str) -> str:
    """One line of at most PURPOSE_LIMIT characters: who oversees what where,
    the repository's own first sentence, and its repository and board links."""
    lead = f"{repo_name(root)} overseer {SIDE_PLACE[side]}."
    description = " ".join((answer(root, "gh", "repo", "view", "--json", "description", "-q", ".description") or "").split())
    sentence = re.match(r"(.+?[.!?])(?:\s|$)", description)
    sentence_text = sentence.group(1) if sentence else description
    url = origin_url(root)
    board = linear_board(root)
    line = ""
    for keep_sentence, keep_board in ((True, True), (False, True), (False, False)):
        links = [f"Repo: {url}"] if url else []
        if board and keep_board:
            links.append(f"Board: {board}")
        parts = [lead, sentence_text if keep_sentence else "", " | ".join(links)]
        line = " ".join(p for p in parts if p)
        if len(line) <= PURPOSE_LIMIT:
            return line
    return line[:PURPOSE_LIMIT]


def linear_board(root: Path) -> Optional[str]:
    """The team board where the root sets LINEAR_TEAM_PREFIX and the linear
    skill's cache names the workspace; the team read carries no workspace url."""
    prefix = answer(root, str(Path(os.environ["SLACK_ORCH_DIR"]) / "scripts" / "orch-env"), "LINEAR_TEAM_PREFIX", "")
    if not prefix:
        return None
    try:
        workspace = LINEAR_WORKSPACE.search((root / ".cache" / "linear" / "issues.json").read_text())
    except (OSError, UnicodeDecodeError):
        return None
    return f"https://linear.app/{workspace.group(1)}/team/{prefix}" if workspace else None


def write_purpose(api: Slack, root: Path, channel: str, side: str) -> None:
    """The channel's purpose where it is empty: a purpose already set, by hand
    or by an earlier setup, stands. A refusal here stops nothing."""
    try:
        purpose = api.get("conversations.info", channel=channel)["channel"].get("purpose") or {}
        if not purpose.get("value"):
            api.post("conversations.setPurpose", channel=channel, purpose=purpose_line(root, side))
    except Refusal as err:
        print(keyed("purpose-unset", f"{channel} error={err.error or err.key}"), file=sys.stderr, flush=True)


def api_for(settings: Settings) -> Slack:
    return Slack(settings.token, settings.api_url)


def setup(root: Path, name: Optional[str], take: Optional[str]) -> int:
    # A setup that restarts a Socket Mode listener needs its app token.
    settings = load(need_app_token=unit_stands())
    api = api_for(settings)
    ids = resolve_owner_ids(api, settings.owners)
    side = lane_side(root)
    if not name and not take:
        # A bound root keeps its channel, under whatever name it now has:
        # the default name changes with its inputs, the binding does not.
        try:
            take = read_binding(root).channel
        except Refusal as err:
            if err.key != "root-unbound":
                raise
    if take:
        info = api.get("conversations.info", channel=take)["channel"]
        if not info.get("is_private"):
            raise Refusal("slack-channel-public", f"{take} fix=take a private channel, or run setup without --take")
        if not info.get("is_member"):
            raise Refusal("slack-channel-unjoined", f"{take} fix=invite the app to the channel, then run setup again")
        channel, channel_name = str(info["id"]), str(info.get("name", take))
    else:
        channel_name = name or default_channel_name(root, user_handle(), side)
        found = None
        for item in api.paged("conversations.list", "channels", types="private_channel", exclude_archived="true"):
            if item.get("name") == channel_name:
                found = item
                break
        if found is not None:
            if not found.get("is_member", True):
                raise Refusal("slack-channel-unjoined", f"{found['id']} fix=invite the app to #{channel_name}, then run setup again")
            channel = str(found["id"])
        else:
            channel = str(api.post("conversations.create", name=channel_name, is_private=True)["channel"]["id"])
    try:
        api.post("conversations.invite", channel=channel, users=",".join(ids.values()))
    except Refusal as err:
        if err.key != "slack-api-failed":
            raise
        if err.error not in TOLERATED_INVITE:
            raise Refusal(
                "slack-invite-refused",
                f"{channel} error={err.error} owners={','.join(ids)}"
                f" fix=invite the owners to #{channel_name} in Slack, then run setup again",
            ) from err
    try:
        bound_before = read_binding(root) if journal_exists(root) else None
    except Refusal as err:
        # --take restores a binding lost beside its journal from the relay's
        # status record, which names the journal's channel and lifetime start.
        if err.key != "root-unbound" or not take:
            raise
        # A record without both names no identity, so the take is refused.
        record = read_status(root) or {}
        before = str(record["channel"]) if "channel" in record and "bound_at" in record else "unknown"
        bound_before = Binding(before, channel_name, str(record.get("bound_at")), [], {})
    if bound_before is not None and bound_before.channel != channel:
        raise Refusal(
            "channel-changed",
            f"{root} channel={bound_before.channel} new={channel}"
            " fix=stop the relay and move tmp/slack/journal.jsonl aside, then run setup again",
        )
    write_binding(root, Binding(channel, channel_name, bound_before.bound_at if bound_before else f"{time.time():.6f}", list(settings.owners), ids))
    write_purpose(api, root, channel, side)
    notice("bound", f"{channel} root={root} name={channel_name} owners={len(ids)}")
    restart_unit()
    return 0


def unit_stands() -> bool:
    """Whether the unit `install` wrote stands and systemctl can reach it."""
    return (unit_dir() / UNIT).is_file() and shutil.which("systemctl") is not None


def restart_unit() -> None:
    """A relay reads its settings at start, so a setup restarts the unit
    `install` wrote, where `unit_stands`."""
    if not unit_stands():
        return
    proc = subprocess.run(["systemctl", "--user", "try-restart", UNIT], check=False)
    if proc.returncode != 0:
        raise Refusal("systemctl-failed", f"systemctl --user try-restart {UNIT} exit={proc.returncode}")
    notice("restarted", UNIT)


def post(
    root: Path,
    channel: Optional[str],
    text: Optional[str],
    file: Optional[List[str]],
    mention_owners: bool,
    thread: Optional[str],
    update: Optional[str],

) -> int:
    settings = load(need_owners=False)
    api = api_for(settings)
    binding = None
    if channel is None or mention_owners:
        try:
            binding = read_binding(root)
        except Refusal:
            if channel is None:
                raise
    channel = channel or binding.channel
    prefix = ""
    if mention_owners:
        # The relay's hold: while a Jarvis session answers, the owners are not paged.
        presence = load_presence(root)
        if jarvis_session_held(root, presence, time.time()):
            notice("mention-held", f"{root} file={presence.jarvis_session_file}", file=sys.stderr)
        elif binding is not None and binding.owner_ids:
            prefix = mention(binding) + " "
        else:
            owners = load().owners
            prefix = " ".join(f"<@{i}>" for i in resolve_owner_ids(api, owners).values()) + " "
    body = prefix + (text or ", ".join(Path(path).name for path in file or []))
    body, body_arg = outbound(root, body, file_comment=bool(file), fallback=False)
    secret_check(body.encode(), "text")
    if file:
        files = [(Path(path).name, checked_file(path, f"file={path}")) for path in file]
        file_ids = api.upload_files(files, channel, body, thread)
        notice("uploaded", f"{','.join(file_ids)} channel={channel}")
        return 0
    if body_arg == "markdown_text":
        markdown_checked(body, "text")
    if update:
        api.post("chat.update", channel=channel, ts=update, **{body_arg: body})
        notice("updated", f"{update} channel={channel}")
        return 0
    post_identity = load_post_identity(root)
    answer = api.post("chat.postMessage", channel=channel, **{body_arg: body}, thread_ts=thread, **post_identity)
    notice("posted", f"{answer['ts']} channel={channel}")
    return 0


def read(channel: str, ts: Optional[str], latest: Optional[int]) -> int:
    settings = load(need_owners=False)
    api = api_for(settings)
    if ts is not None:
        selected_messages = api.paged("conversations.replies", "messages", channel=channel, ts=ts)
    else:
        messages = api.paged("conversations.history", "messages", channel=channel)
        # History includes replies broadcast to the channel. They must not
        # consume the caller's top-level message count.
        parents = (m for m in messages if not m.get("thread_ts") or m["thread_ts"] == m["ts"])
        selected_messages = itertools.islice(parents, latest)
    for message in sorted(selected_messages, key=lambda m: float(m["ts"])):
        edited = (message.get("edited") or {}).get("ts") or "-"
        author = f"bot={message['bot_id']}" if message.get("bot_id") else f"user={message.get('user') or '-'}"
        text = str(message.get("text") or "").replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r")
        notice("ts", f"{message['ts']} edited={edited} {author} text={text}")
    return 0


def thread(root: Path, ts: str, limit: Optional[int]) -> int:
    """Print an explicitly requested thread, oldest first, as plain text,
    each message headed by its author and UTC time. Another person's message
    is headed by their Slack user id."""
    settings = load(need_owners=False)
    api = api_for(settings)
    binding = read_binding(root)
    messages = api.paged("conversations.replies", "messages", channel=binding.channel, ts=ts)
    selected = itertools.islice(messages, limit) if limit is not None else messages
    for message in sorted(selected, key=lambda m: float(m["ts"])):
        author = author_of(message, binding.owner_ids.values()) or str(message.get("user", ""))
        print(f"[{author} {format_at(float(message['ts']))}] {plain(str(message.get('text') or ''), lambda user: user)}")
    return 0


def compact_roots(roots: List[Path]) -> int:
    """Every root's relay lock is held from before its read until the verb
    exits, so a running relay refuses it and no append of the relay's lands
    on a replaced file. The relay compacts under its own lock."""
    settings = load(need_token=False, need_owners=False)
    cutoff = settings.horizon(time.time())
    locks = [RelayLock(root) for root in roots]
    for lock in locks:
        lock.acquire()
    for root in roots:
        dropped = compact(root, cutoff)
        notice("compacted", f"{root} dropped={dropped}")
    return 0


def unit_dir() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME", "").strip() or str(Path.home() / ".config")
    return Path(base) / "systemd" / "user"


# The runtime cache roots agent-runtime reads from the environment alone
# (`agent_runtime_cache` in the agent-runtime skill's key.sh). The installed
# relay inherits the user manager's environment, not the installer's, so the
# lane-mail it runs would look in the default cache.
RUNTIME_CACHE_NAMES = ("AGENT_RUNTIME_CACHE", "XDG_CACHE_HOME")
# An absolute path systemd reads back unchanged from an unquoted Environment=
# line, which it unquotes and expands specifiers in, and where a space or `=`
# needs quotes (https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#Environment=):
# no space, `=`, quote, backslash or `%`.
UNIT_PATH = re.compile(r"/[A-Za-z0-9/._+,:~-]*")


def unit_environment() -> str:
    """One Environment= line per runtime cache root set where install ran,
    taken from the caller environment the launcher saved, never from a
    settings file. An empty value is unset, as `agent_runtime_cache` reads it."""
    lines = []
    for name in RUNTIME_CACHE_NAMES:
        value = CALLER_ENV.get(name, "")
        if not value:
            continue
        if not UNIT_PATH.fullmatch(value):
            raise Refusal("setting-invalid", f"{name}={value} fix=install with {name} an absolute path of letters,"
                                             " digits and / . _ + , : ~ -, which the unit holds unquoted")
        lines.append(f"Environment={name}={value}\n")
    return "".join(lines)


def install(roots: List[Path], print_only: bool) -> int:
    for root in roots:
        read_binding(root)
    environment = unit_environment()
    template = UNIT_TEMPLATE.read_text()
    exec_line = " ".join([str(LAUNCHER), "listen", *[f"--root {r}" for r in roots]])
    unit = (template.replace("@EXEC_START@", exec_line).replace("@WORKING_DIRECTORY@", str(roots[0]))
            .replace("@ENVIRONMENT@\n", environment))
    if print_only:
        sys.stdout.write(unit)
        return 0
    target = unit_dir() / UNIT
    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(unit)
    except OSError as err:
        raise Refusal("unit-unwritable", f"{target} ({err.strerror})") from err
    notice("installed", str(target))
    if shutil.which("systemctl") is None:
        raise Refusal(
            "systemctl-missing",
            f"run: systemctl --user daemon-reload && systemctl --user enable {UNIT} && systemctl --user restart {UNIT}",
        )
    # `restart` starts a stopped unit and replaces a running one, so a
    # reinstall that adds a root is served by a relay on the new ExecStart;
    # `enable --now` would leave a running relay on the old one.
    for args in (["daemon-reload"], ["enable", UNIT], ["restart", UNIT]):
        proc = subprocess.run(["systemctl", "--user", *args], check=False)
        if proc.returncode != 0:
            raise Refusal("systemctl-failed", f"systemctl --user {' '.join(args)} exit={proc.returncode}")
    notice("enabled", UNIT)
    # A simple unit's restart returns once the relay is forked, so a relay that
    # refuses at start is seen only by asking again after it had time to exit.
    time.sleep(START_WAIT_SECONDS)
    proc = subprocess.run(["systemctl", "--user", "is-active", UNIT], stdout=subprocess.PIPE, text=True, check=False)
    state = proc.stdout.strip() or f"exit={proc.returncode}"
    if state != "active":
        raise Refusal("unit-inactive", f"{UNIT} state={state} fix=journalctl --user -u {UNIT}")
    notice("active", UNIT)
    return 0


def status(roots: List[Path], now: float) -> int:
    for root in roots:
        record = read_status(root)
        try:
            (root / "tmp/slack/binding.json").read_bytes()
        except OSError as err:
            cause = "binding-missing" if isinstance(err, FileNotFoundError) else "binding-unreadable"
            channel = record["channel"] if record else "CHANNEL"
            print(keyed("slack-relay", f"{root} state=failing cause={cause}"
                        f" fix=slack setup --take {channel} --root {root}"))
            continue
        if record is None:
            print(keyed("slack-relay", f"{root} state=never fix=start the relay with `slack listen --root {root}`"))
            continue
        inbound = record.get("inbound", "socket")
        age = now - float(record["last_poll"])
        fresh = age <= 2 * int(record["poll_seconds"]) + 5
        # A record the pre-Socket-Mode relay wrote has no connection fields:
        # its state comes from freshness and last_poll_ok alone.
        last_poll_at = format_at(float(record["last_poll"]))
        connection = record.get("connection", "unknown")
        connection_since = record.get("connection_since", last_poll_at)
        # A connect refused past the bound keeps owner messages from
        # arriving though every poll succeeds.
        link_error = record.get("connection_error", "")
        if connection == "reconnecting" and now - parse_at(connection_since) <= RECONNECT_BOUND_SECONDS:
            link_error = ""
        missing_scope = f" missing_scope={POST_CUSTOMIZE_SCOPE}" if record.get("post_scope_missing") else ""
        if not fresh:
            state, fix = "stale", " fix=restart the relay and read its last lines"
        elif record.get("app_in_channel") is False:
            # No owner message in the channel reaches an app that is not in
            # it, whether its polls succeed or Slack refuses its reads and
            # posts there for the same reason; the invite is the fix either
            # way, and a refused poll's own error follows it. A record without
            # the field is an older relay's, read as before.
            refusal = "" if record["last_poll_ok"] else f"; last poll: {record.get('last_error') or 'read the relay log'}"
            state, fix = "failing", f" cause=app-not-in-channel fix=invite the relay's Slack app to the channel{refusal}"
        elif not record["last_poll_ok"]:
            state, fix = "failing", f" fix={record.get('last_error') or 'read the relay log'}"
        elif link_error:
            state, fix = "failing", f" fix={link_error}"
        elif missing_scope:
            state, fix = "failing", " fix=reinstall the Slack app with the requested scope and restart the relay"
        else:
            state, fix = "ok", ""
        # A stale record's relay is gone, whatever connection it recorded.
        if fresh:
            since = connection_since
        else:
            connection, since = "disconnected", last_poll_at
        # Queue records may carry a socket default, but queue mode opens no socket.
        connection_fields = " connection=none" if inbound == "queue" else f" connection={connection} connection_since={since}"
        unknown = record.get("unknown") or []
        held = f" held-by={record['held_by']}" if record.get("held_by") else ""
        print(
            keyed(
                "slack-relay",
                f"{root} state={state} channel={record['channel']} code={record.get('code') or '-'} last_poll_age={int(age)}s"
                f" inbound={inbound}{connection_fields}"
                f" last_delivered_ts={record.get('last_delivered_ts') or '-'}"
                f" open_asks={len(record.get('open_asks') or [])} oldest_unknown={unknown[0] if unknown else '-'}"
                f" refused={len(record.get('refused') or [])} calls_last_minute={record.get('calls_last_minute', 0)}"
                f"{held}{missing_scope}{fix}",
            )
        )
    return 0
