#!/usr/bin/env python3
"""Run the production worker loop for one minute with an injected clock."""

import json
import os
import resource
import sqlite3
import subprocess
import sys
import tempfile
import time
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
assert mode in ("idle", "reconnect", "eyes", "projection", "snapshot")
settings = load()
start = time.time()
now = start
starts = []
polls = []
per_poll = []
connections = 0
original_popen = subprocess.Popen


def mailbox_rows(path, count, size, kind, sender, first, at, *, delivery_id=None):
    row_bytes, remainder = divmod(size, count)
    with path.open("ab") as stream:
        for index in range(count):
            row = {"id": f"{sender}-{first + index}", "kind": kind, "at": at,
                   "text": "", "from": sender, "to": "overseer"}
            if delivery_id is not None:
                row["delivery_id"] = delivery_id
            empty = json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode()
            # A non-BMP character widens CPython's decoded string. Every
            # mailbox row has one while the fixture's UTF-8 size stays exact.
            remaining = row_bytes + (index < remainder) - len(empty) - len("🧪\n".encode())
            row["text"] = "🧪" + "x" * remaining
            stream.write(json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode() + b"\n")


def number_compacted_rows(path, count, first):
    with path.with_suffix(".jsonl.numbering").open("w", encoding="utf-8") as index:
        index.write(f'{{"first":{json.dumps(first)},"lines":[')
        for number in range(2, count * 2 + 1, 2):
            index.write(("," if number > 2 else "") + str(number))
        index.write(f'],"dropped":{count}}}\n')


def projection_probe(scale):
    """Poll compacted outage-sized history, then append to both boxes."""
    settings.inbound = "queue"
    box = root / "tmp" / "lane-mail" / "overseer"
    box.mkdir(parents=True, exist_ok=True)
    over, lane = box / "to-overseer.jsonl", box / "to-lane.jsonl"
    over_size, lane_size = 5213460 * scale, 11334808 * scale
    over_count, lane_count = 4874 * scale, 3589 * scale
    mailbox_rows(over, over_count, over_size, "notice", "fixture-lane", 0, format_at(now))
    mailbox_rows(lane, lane_count, lane_size, "directive", "owner", 0, format_at(now))
    number_compacted_rows(over, over_count, "original-overseer")
    number_compacted_rows(lane, lane_count, "original-lane")
    assert (over.stat().st_size, lane.stat().st_size) == (over_size, lane_size)
    relay = Relay([root], settings, Slack(settings.token, settings.api_url), lambda: now)
    bound = relay.roots[0]
    try:
        assert relay.poll_queue() and relay.poll_once(), relay.root_errors
        mailbox_rows(over, 1, 1070, "notice", "fixture-lane", over_count, format_at(now))
        mailbox_rows(lane, 1, 3158, "directive", "owner", lane_count, format_at(now))
        assert relay.poll_queue() and relay.poll_once(), relay.root_errors
        assert f"fixture-lane-{over_count}" in bound.skipped and f"owner-{lane_count}" in bound.skipped
        unit = 1 if sys.platform == "darwin" else 1024
        rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * unit
        child_rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * unit

        # Parity is checked after sampling: the standalone CLI isn't the relay.
        rows, _ = bound.mail._read_events(stream=True)
        with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as expected:
            subprocess.run([str(bound.mail.script), "events", "--item", "overseer"], cwd=root, stdout=expected,
                           stderr=subprocess.PIPE, check=True, timeout=30)
            expected.seek(0)
            count = 0
            for row in rows:
                assert expected.readline() == json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n"
                count += 1
            assert count == over_count + lane_count + 2 and expected.read(1) == ""
        # The independent peaks can overestimate the concurrent peak, but
        # cannot hide jq growth behind a flat relay process.
        print(json.dumps({"history_bytes": over_size + lane_size, "rss_peak_bytes": rss,
                          "child_peak_bytes": child_rss, "sum_peak_bytes": rss + child_rss}))
    finally:
        bound.lock.release()
        bound.hold_lock.release()


def snapshot_probe():
    box = root / "tmp" / "lane-mail" / "overseer"
    box.mkdir(parents=True, exist_ok=True)
    lane = box / "to-lane.jsonl"
    # RootRelay.on_message keys ordinary Slack directives by channel:timestamp.
    delivery_id = "C001:1700000000.000001"
    mailbox_rows(lane, 1, 500, "directive", "owner", 0, format_at(now), delivery_id=delivery_id)
    mailbox_rows(lane, 1, 500, "directive", "owner", 1, format_at(now))
    number_compacted_rows(lane, 2, "original-lane")
    relay = Relay([root], settings, Slack(settings.token, settings.api_url), lambda: now)
    bound = relay.roots[0]
    bound.mail._load(time.monotonic() + 5)
    with tempfile.TemporaryDirectory(dir=root) as scratch:
        path = os.environ["PATH"]
        os.environ["PATH"] = scratch
        try:
            for reason in ("No such file or directory", "SIGTERM"):
                bound.seed_mailbox()
                assert bound.state.start is None
                assert bound.post_failed.key == "lane-mail-failed"
                assert reason in bound.post_failed.value and str(lane) + ".numbering" in bound.post_failed.value
                fake = Path(scratch) / "jq"
                fake.write_text('#!/bin/sh\nkill -TERM "$$"\n')
                fake.chmod(0o700)
        finally:
            os.environ["PATH"] = path
    bound.seed_mailbox()
    assert bound.state.start["to-lane"] == {"count": 4, "first": "original-lane"}

    view = bound.mail.event_view()
    db = view.rows.db
    iterating = iter(view)
    first = next(iterating)
    assert first["id"] == "owner-0" and bound.started_before(first)
    mailbox_rows(lane, 1, 500, "directive", "owner", 2, format_at(now))
    bound.mail.read_receipts(ids={"owner-2"})
    assert db is not bound.mail.snapshots["rows"].db
    del view
    assert next(iterating)["id"] == "owner-1"
    assert next(iterating, None) is None, "the reader retains the old snapshot, not the append"
    try:
        db.execute("SELECT 1")
    except sqlite3.ProgrammingError as error:
        assert "closed database" in str(error)
    else:
        raise AssertionError("the last reader released a snapshot without closing it")

    bound.post_pending()
    assert "owner-2" in bound.skipped
    rows = bound.mail.snapshots["rows"]
    assert any(header.get("delivery_id") == delivery_id for header in rows.headers("delivered"))
    sql = []
    rows.db.set_trace_callback(sql.append)
    try:
        bound.post_pending()
    finally:
        rows.db.set_trace_callback(None)
    assert bound.mail.snapshots["rows"] is rows
    assert any("AND delivered" in statement for statement in sql), sql
    assert not any("bodies" in statement for statement in sql), sql
    print(json.dumps({"numbering_refusal": True, "retired_connection_closed": True, "unchanged_body_reads": 0}))


if mode in ("projection", "snapshot"):
    if mode == "projection":
        projection_probe(int(sys.argv[4]))
    else:
        snapshot_probe()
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
