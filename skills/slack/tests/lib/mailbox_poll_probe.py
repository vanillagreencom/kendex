#!/usr/bin/env python3
"""Run the production worker loop for one minute with an injected clock."""

import json
import resource
import subprocess
import sys
import tempfile
import time
import tracemalloc
from pathlib import Path

if sys.argv[1] != "--child":
    result = subprocess.run([sys.executable, __file__, "--child", *sys.argv[1:]], timeout=60)
    sys.exit(result.returncode)
del sys.argv[1]

sys.path.insert(0, sys.argv[1])
from api import Slack
from relay import Relay
from settings import load
from store import format_at

root = Path(sys.argv[2])
mode = sys.argv[3] if len(sys.argv) > 3 else "idle"
assert mode in ("idle", "reconnect", "eyes", "projection", "projection-native")
settings = load()
start = time.time()
now = start
starts = []
polls = []
per_poll = []
connections = 0
original_popen = subprocess.Popen


def mailbox_rows(path, count, size, kind, sender, first, at):
    row_bytes, remainder = divmod(size, count)
    with path.open("ab") as stream:
        for index in range(count):
            row = {"id": f"{sender}-{first + index}", "kind": kind, "at": at,
                   "text": "", "from": sender, "to": "overseer"}
            empty = json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode()
            # A non-BMP character widens CPython's decoded string. Every
            # mailbox row has one while the fixture's UTF-8 size stays exact.
            remaining = row_bytes + (index < remainder) - len(empty) - len("🧪\n".encode())
            row["text"] = "🧪" + "x" * remaining
            stream.write(json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode() + b"\n")


def projection_probe(trace):
    """Run queue-mode polls against the actual mailbox sizes of the outage."""
    global now
    settings.inbound = "queue"
    box = root / "tmp" / "lane-mail" / "overseer"
    box.mkdir(parents=True, exist_ok=True)
    over, lane = box / "to-overseer.jsonl", box / "to-lane.jsonl"
    mailbox_rows(over, 4874, 5213460, "notice", "fixture-lane", 0, format_at(now))
    mailbox_rows(lane, 3589, 11334808, "directive", "owner", 0, format_at(now))
    assert (over.stat().st_size, lane.stat().st_size) == (5213460, 11334808)
    relay = Relay([root], settings, Slack(settings.token, settings.api_url), lambda: now)
    bound = relay.roots[0]
    try:
        if trace:
            tracemalloc.start()
        for poll in range(32):
            if poll % 8 == 7:
                mailbox_rows(over, 1, 1070, "notice", "fixture-lane", 4874 + poll, format_at(now))
                mailbox_rows(lane, 1, 3158, "directive", "owner", 3589 + poll, format_at(now))
            assert relay.poll_queue() and relay.poll_once(), relay.root_errors
            now += settings.poll_seconds
        peak = None
        if trace:
            _, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
        rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        if sys.platform != "darwin":
            rss *= 1024

        rows, _ = bound.mail._read_events()
        assert len(rows) == 8463 + 8, "the reader must retain every appended row"
        with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as expected:
            subprocess.run([str(bound.mail.script), "events", "--item", "overseer"], cwd=root, stdout=expected,
                           stderr=subprocess.PIPE, check=True, timeout=30)
            expected.seek(0)
            for row in rows:
                assert expected.readline() == json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n"
            assert expected.read(1) == ""
        measured_peak = peak if trace else rss
        print(json.dumps({"polls": 32, "traced_peak_bytes": peak, "rss_peak_bytes": rss,
                          "under_limit": measured_peak < 128 * 1024 * 1024}))
    finally:
        bound.lock.release()
        bound.hold_lock.release()


if mode in ("projection", "projection-native"):
    projection_probe(mode == "projection")
    sys.exit(0)


def traced_popen(args, *positional, **keywords):
    if isinstance(args, (list, tuple)) and Path(args[0]).name == "lane-mail":
        starts.append(args[1])
    return original_popen(args, *positional, **keywords)


class Finished(Exception):
    pass


def advance(seconds):
    global now
    assert seconds > 0, "worker must advance the injected clock"
    now += seconds
    if now >= start + 60:
        raise Finished


class DisconnectedRelay(Relay):
    def open(self, app_api):
        global connections
        if mode == "reconnect":
            self.socket = object()
            connections += 1
            for bound in self.roots:
                bound.due = set()
            return True
        return False

    def listen_until(self, deadline):
        # A transport fixture drops after one fake second. The production
        # worker decides when the successful reconnect makes a poll due.
        advance(1)
        self.socket = None

    def poll_once(self):
        before = len(starts)
        result = super().poll_once()
        assert result, "the real mailbox poll must pass"
        polls.append(now - start)
        per_poll.append(len(starts) - before)
        return result


subprocess.Popen = traced_popen
relay = DisconnectedRelay([root], settings, Slack(settings.token, settings.api_url), lambda: now, advance)
try:
    relay.run_connected(relay.api, now, now, 1)
except Finished:
    pass
finally:
    for bound in relay.roots:
        bound.lock.release()
        bound.hold_lock.release()
    subprocess.Popen = original_popen
assert now - start == 60, "the workload must cover a complete fake minute"
assert len(polls) == (60 if mode == "reconnect" else 60 // settings.poll_seconds), polls
assert sum(per_poll) == len(starts), "mailbox commands must belong to scheduled polls"
if mode != "eyes":
    assert not relay.roots[0].state.delivered and not relay.roots[0].state.carried, "the mailbox must stay idle"
else:
    assert relay.roots[0].state.delivered and set(relay.roots[0].state.marks.values()) == {"eyes"}
print(json.dumps({"seconds": now - start, "poll_seconds": settings.poll_seconds,
                  "polls": len(polls), "lane_mail_starts": len(starts),
                  "events_starts": starts.count("events"), "commands": starts,
                  "starts_per_poll": per_poll, "connections": connections, "mode": mode}))
