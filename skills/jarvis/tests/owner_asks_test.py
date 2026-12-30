"""Request identity, source evidence and the actual page/action operations."""
import argparse
import base64
import copy
from contextlib import contextmanager, nullcontext, redirect_stderr, redirect_stdout
import errno
import io
import itertools
import json
import os
import runpy
import shlex
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from urllib.request import Request, urlopen

from mail_world import BASH, LANE_MAIL, MailWorld, REPO, control_account, entry, listing, make_project

LIB = Path(os.environ.get("JARVIS_TEST_SKILLS", str(REPO / "skills"))) / "jarvis/scripts/lib"
os.environ["JARVIS_BASH"] = BASH
sys.path.insert(0, str(LIB))
import home
import owner_asks
import session as session_module
from session import Refusal, Session


FAILURE_PREFIX = "jarvis-session: owner-asks-failure="
DEADLINE_READING = "Deadline: {}. If you do not answer by then, the recommended answer stands."
DRAFT_DEADLINE_READING = "Deadline: {}. If you do not answer by then, the message will not be sent."


def failure_records(stderr):
    return [json.loads(line.removeprefix(FAILURE_PREFIX)) for line in stderr.splitlines() if line.startswith(FAILURE_PREFIX)]


def request_comment(key="request-1", text="Question"):
    return {"id": key, "body": text, "user_id": "requester", "user": "Original asker",
            "user_email": "asker@example.test", "created_at": "2026-11-01T03:00:00Z",
            "updated_at": "2026-11-01T03:00:00Z", "parent_id": None,
            "url": "https://linear.app/example/issue/KEN-1#comment-" + key}


def projection(home, count=1):
    asks = [{"id": f"ask-{i:03d}", "text": f"Question {i}", "kind": "ask",
             "from": "Original asker", "at": "2026-11-01T03:00:00Z",
             "projection": {"binding": {"url": f"https://linear.app/example/issue/BRAD-{i + 1}"}}}
            for i in range(count)]
    return {"mailboxes": [{"destination": "local", "root": home, "own": True, "asks": asks,
                           "outward": {"rows": asks.copy()}}]}


def mailbox_projection(home):
    ask = {"id": "mail-ask", "from": "overseer:repo", "at": "2026-11-01T02:00:00Z",
           "text": "Mailbox question"}
    return {"mailboxes": [{"destination": "local", "root": "/canonical/repo", "own": True,
                           "asks": [ask], "outward": {"rows": [ask]}}]}


# A fake Linear request route for a saved pre-migration reply. Any access
# leaves a log, including an unexpected fresh tracker read.
TRACKER_API = r'''
import json, os, sys
from pathlib import Path
config = sys.stdin.read()
payload = json.loads(json.loads(next(line[7:] for line in config.splitlines() if line.startswith('data = '))))
query, variables = payload['query'], payload.get('variables') or {}
path = Path(os.environ['TRACKER_DATABASE'])
with path.with_suffix('.log').open('a') as log:
    log.write(query.splitlines()[0] + '\n')
if 'CreateComment' in query:
    fields = variables['input']
    with path.with_suffix('.writes').open('a') as writes:
        writes.write(json.dumps({'input': fields}) + '\n')
    comment = {'id': fields['id'], 'body': fields['body'], 'parent_id': fields.get('parentId')}
    records = json.loads(path.read_text())
    records.append(comment)
    path.write_text(json.dumps(records))
    data = {'commentCreate': {'success': True, 'comment': {
        'id': fields['id'], 'body': fields['body'],
        'createdAt': '2026-11-02T00:00:00Z', 'updatedAt': '2026-11-02T00:00:00Z',
        'user': {'name': 'Owner', 'email': 'owner@example.test'}, 'issue': {'identifier': 'KEN-1'}}}}
elif 'OwnerReply' in query:
    stored = next((record for record in json.loads(path.read_text()) if record['id'] == variables['id']), None)
    if stored is None:
        print(json.dumps({'errors': [{'message': 'Entity not found: Comment'}]}) + '___HTTP_CODE___200', end='')
        sys.exit(0)
    data = {'comment': {'id': stored['id'], 'parent': {'id': stored['parent_id']}, 'issue': {'id': 'KEN-1-uuid'}}}
elif 'GetIssue' in query:
    data = {'issue': {'id': 'KEN-1-uuid'}}
else:
    raise RuntimeError(query)
print(json.dumps({'data': data}) + '___HTTP_CODE___200', end='')
'''


class CanonicalFixture:
    """The public source projection, and the delivery owner's answers: each
    OUTCOMES entry, True, False or an exception, answers one delivery."""
    def __init__(self, home, count=1):
        self.data = projection(home, count)
        self.settings = {}
        self.collections = self.rereads = 0
        self.deliveries, self.outcomes = [], []

    def collect(self, requests=(), *, partial=False, answers=False):
        self.collections += 1
        data = copy.deepcopy(self.data)
        if not answers:
            for mailbox in data["mailboxes"]:
                mailbox.pop("answered", None)
        return data

    def reread(self, mailbox):
        self.rereads += 1
        place = mailbox["destination"], mailbox["root"]
        found = copy.deepcopy(next((entry for entry in self.data["mailboxes"]
                                    if (entry["destination"], entry["root"]) == place), None))
        if found is not None:
            found.pop("answered", None)
        return found

    def deliver(self, route, body, key, retry):
        self.deliveries.append({"route": route, "body": body, "key": key, "retry": retry})
        outcome = self.outcomes.pop(0) if self.outcomes else True
        if isinstance(outcome, Exception):
            raise outcome
        return outcome


class OwnerAsksContract(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.home = Path(self.scratch.name).resolve()
        self.now = 1793494800
        self.source = CanonicalFixture(str(self.home))
        self.environment = patch.dict(os.environ, {"XDG_STATE_HOME": str(self.home / "runtime")})
        self.environment.start()
        self.addCleanup(self.environment.stop)
        self.owner = self.new_owner()

    def new_owner(self):
        session = Session(str(self.home))
        session.path = session.path.with_name("owner-asks.json")
        return owner_asks.OwnerAsks(session, self.source, lambda: self.now)

    def page(self, view="active", cursor=None, owner=None):
        owner = owner or self.owner
        with owner.session.locked():
            page = owner.page(owner.read(), view, cursor)
        for row in page["rows"]:
            self.assertEqual(row.keys() - owner_asks.PAGE_ROW_FIELDS.keys(), set())
        return page

    def act(self, action, row, request_id, owner=None, **fields):
        owner = owner or self.owner
        request = {"requestId": request_id, "expectedRevision": row["revision"], **fields}
        with owner.session.locked():
            return owner.act(owner.read(), action, row["id"], request)

    def later(self, row, request_id, owner=None, **fields):
        return self.act("later", row, request_id, owner, **fields)

    def test_mailbox_ask_links_are_its_projected_issue_or_null(self):
        issue = "https://linear.app/example/issue/BRAD-1"
        neighbour_issue = "https://linear.app/example/issue/BRAD-2"
        cases = [("bound", {"url": issue}, issue), ("unposted", None, None),
                 ("not-http", {"url": "javascript:alert(1)"}, owner_asks.Unavailable)]
        for name, link, expected in cases:
            with self.subTest(link=name):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data = data = mailbox_projection(str(self.home))
                mailbox = data["mailboxes"][0]
                beside = dict(mailbox["asks"][0], id="beside-ask", text="Linked neighbour")
                mailbox["asks"].append(beside)
                beside["projection"] = {"binding": {"url": neighbour_issue}}
                if link is not None:
                    mailbox["asks"][0]["projection"] = {"binding": link}
                if expected is owner_asks.Unavailable:
                    with self.assertRaises(owner_asks.Unavailable):
                        self.page()
                    continue
                rows = {row["what"]: row for row in self.page()["rows"]}
                for question, url in (("Mailbox question", expected), ("Linked neighbour", neighbour_issue)):
                    self.assertEqual(rows[question]["link"] and rows[question]["link"]["url"], url)
                    if url:
                        self.assertEqual(rows[question]["links"], [{"kind": "linear", "label": "Owner Task issue", "url": url}])
                    else:
                        self.assertNotIn("links", rows[question])

    def test_owner_task_issue_status_and_saved_answer_labels(self):
        self.source.data = data = mailbox_projection(str(self.home))
        ask = data["mailboxes"][0]["asks"][0]
        ask["projection"] = {"binding": None, "cause": "fixture-unavailable"}
        row, = self.page()["rows"]
        self.assertEqual(row["statusText"], "The Owner Task issue is unconfirmed. fixture-unavailable")
        self.assertNotIn("links", row)

        url = "https://linear.app/example/issue/BRAD-1"
        ask["projection"] = {"binding": {"url": url}}
        self.now += owner_asks.COLLECTION_SECONDS
        row, = self.page()["rows"]
        self.assertEqual(self.act("reply", row, "old-label-answer", text="Proceed")["kind"], "accepted")
        issue = {"label": "Owner Task issue", "url": url}
        slack = {"kind": "slack", "label": "Slack thread", "url": "https://example.slack.com/archives/C123/p1000001"}
        for old_links in (None, [slack, {"kind": "linear", "label": "Ask issue", "url": url}]):
            with self.subTest(had_links=old_links is not None):
                # Simulate retained answer records from before the link list
                # and from the release that stored the old link label.
                with self.owner.session.locked():
                    state = self.owner.read()
                    saved = state["answered"][row["id"]]["row"]
                    saved["link"] = {"label": "Ask issue", "url": url}
                    if old_links is None:
                        saved.pop("links", None)
                    else:
                        saved["links"] = copy.deepcopy(old_links)
                    self.owner.session.write(state)
                answered, = self.page("answered")["rows"]
                self.assertEqual(answered["link"], issue)
                expected = [dict(issue, kind="linear")] if old_links is None else [slack, dict(issue, kind="linear")]
                self.assertEqual(answered["links"], expected)

    def test_an_open_copy_in_the_home_mailbox_replaces_the_original_it_names(self):
        def ref(*parts):
            return json.dumps(["mailbox", *parts], separators=(",", ":"))

        def ask(key, text, **fields):
            return dict({"id": key, "text": text, "from": "overseer:kendex", "at": "2026-11-01T02:00:00Z",
                         "projection": {"binding": {"url": "https://linear.app/example/issue/BRAD-1"}}}, **fields)

        remote = "/home/overseer/dev/kendex"
        # (original, the source_ref of a copy in the home's own mailbox or
        # None, the same in another mailbox or None, whether the owner sees the original)
        cases = (
            (ask("placed", "Placed original"), ref("ssh:fixture", remote, "placed"), None, False),
            (ask("origined", "Origined original", origin="origin-uuid"), ref("origin-uuid", "origined"), None, False),
            (ask("inferred", "Inferred original", origin="inferred-uuid", origin_inferred=True),
             ref("ssh:fixture", remote, "inferred"), None, False),
            (ask("foreign", "Foreign-named original"), None, ref("ssh:fixture", remote, "foreign"), True),
            (ask("other", "Other original"), ref("ssh:fixture", remote, "elsewhere"), None, True),
        )
        own, other, originals = [], [], []
        for index, (original, home_ref, other_ref, _) in enumerate(cases):
            originals.append(original)
            if home_ref is not None:
                own.append(ask(f"copy-{index}", f"Home copy {index}", source_ref=home_ref))
            if other_ref is not None:
                other.append(ask(f"other-{index}", f"Other copy {index}", source_ref=other_ref))
        self.source.data = {"mailboxes": [
            {"destination": "local", "root": str(self.home), "own": True, "asks": own, "outward": {"rows": []}},
            {"destination": "ssh:fixture", "root": remote, "own": False, "asks": originals, "outward": {"rows": []}},
            {"destination": "ssh:fixture", "root": "/home/overseer/dev/other", "own": False, "asks": other,
             "outward": {"rows": []}},
        ]}
        askers = {row["what"]: row["askedBy"]["name"] for row in self.page()["rows"]}
        for original, home_ref, other_ref, expected in cases:
            with self.subTest(original=original["id"]):
                self.assertEqual(original["text"] in askers, expected)
        self.assertLessEqual({row["text"] for row in own + other}, askers.keys())
        # A home copy names its original's repository overseer, or Jarvis
        # when the original is not in the read. Every other ask names the
        # repository whose mailbox holds it.
        self.assertEqual(askers, {
            "Home copy 0": "kendex overseer", "Home copy 1": "kendex overseer", "Home copy 2": "kendex overseer",
            "Home copy 4": "Jarvis", "Other copy 3": "other overseer",
            "Foreign-named original": "kendex overseer", "Other original": "kendex overseer"})

    def test_task_preview_and_identity_survive_an_origin_move(self):
        self.source.data = data = mailbox_projection(str(self.home))
        mailbox, = data["mailboxes"]
        ask, = mailbox["asks"]
        ask.update(ask_type="task", do="Read the monitor test.", evidence="The current display status.",
                   projection={"binding": {"url": "https://linear.app/example/issue/BRAD-1"}})
        before, = owner_asks.source_rows(data)[0].values()
        ask.update(origin="origin-id", origin_inferred=True)
        inferred, = owner_asks.source_rows(data)[0].values()
        self.assertEqual(inferred["id"], before["id"])
        del ask["origin_inferred"]
        registered, = owner_asks.source_rows(data)[0].values()
        mailbox.update(destination="ssh:new-host", root="/moved/repo",
                       own=False)
        ask["presentation"] = {"presenter": "slack:C123"}
        moved, = self.page()["rows"]
        self.assertEqual(moved["id"], registered["id"])
        self.assertEqual((moved["title"], moved["summary"], moved["askType"]),
                         ("Read the monitor test.", "Read the monitor test.\n\nMailbox question\n\nCompletion evidence: The current display status.", "task"))

    def test_owner_ask_page_shows_the_reply_requested_in_slack(self):
        self.source.data = data = mailbox_projection(str(self.home))
        mailbox = data["mailboxes"][0]
        template = mailbox["asks"][0]
        presenter, ts = "slack:C123", "1.000001"
        url = "https://example.slack.com/archives/C123/p1000001"
        confirmation = "Type yes in the Slack thread after the asker reads back the exact action."
        cases = [
            ("Which scope should I archive?", {"reserved": True, "options": ["A", "B"]}, url,
             "Reply in the Slack thread with one of the offered options."),
            ("Archive the old project folder?", {"reserved": True, "options": ["yes", "no"]}, url, confirmation),
            ("Send the approved draft?", {"draft": {"recipient": "C123", "medium": "slack-channel", "text": "Ready"},
                                          "options": ["approve", "deny"]}, url, confirmation),
            ("Which folder should I archive?", {"reserved": True, "options": ["A", "B"]}, None,
             "The Slack approval thread is unconfirmed. Wait for the asker to read back the exact action."),
        ]
        mailbox["asks"] = [
            dict(template, id=f"ask-{index}", text=question, kind="ask",
                 presentation={"presenter": presenter, "thread_ts": ts}, **fields)
            for index, (question, fields, _, _) in enumerate(cases)
        ]
        mailbox["outward"]["rows"] = mailbox["asks"]
        mailbox["relay_threads"] = {
            ask["id"]: {"presenter": presenter, "ts": ts, "url": link}
            for ask, (_, _, link, _) in zip(mailbox["asks"], cases) if link
        }
        shown = {row["what"]: row for row in self.page()["rows"]}
        for question, _, link, status in cases:
            with self.subTest(question=question):
                self.assertEqual(shown[question]["link"], {"label": "Slack thread", "url": link} if link else None)
                self.assertEqual(shown[question]["statusText"], status)

    def test_complete_row_and_byte_paging_and_stale_cursors(self):
        self.source.data = projection(str(self.home), 70)
        first = self.page()
        self.now += 1
        changed = self.source.data["mailboxes"][0]["asks"].pop()
        ids = []
        pages = [first]
        while not pages[-1]["complete"] and len(pages) < 70:
            cursor = pages[-1]["nextCursor"]
            self.assertIsNotNone(cursor)
            pages.append(self.page(cursor=cursor, owner=self.new_owner()))
            self.assertNotEqual(pages[-1]["nextCursor"], cursor)
        self.assertEqual(self.source.collections, 1)
        for page in pages:
            self.assertTrue(page["rows"])
            self.assertLessEqual(len(page["rows"]), 32)
            self.assertLessEqual(len(owner_asks.encoded(page).encode()) + 1, 16 * 1024)
            self.assertEqual(page["activeCount"], 70)
            self.assertEqual(page["revision"], first["revision"])
            self.assertEqual(page["observedAt"], first["observedAt"])
            ids.extend(row["id"] for row in page["rows"])
        self.assertTrue(all(not page["complete"] for page in pages[:-1]))
        self.assertTrue(pages[-1]["complete"])
        self.assertIsNone(pages[-1]["nextCursor"])
        self.assertEqual(len(ids), 70)
        self.assertEqual(len(set(ids)), 70)
        self.source.data["mailboxes"][0]["asks"].append(changed)
        self.assertEqual(self.page("snoozed")["revision"], first["revision"])
        self.assertEqual(self.page(cursor=first["nextCursor"]), pages[1])

        # Another reader's refresh that reads the same revision again leaves
        # every walk in progress reading on; a changed revision ends them.
        self.now += owner_asks.COLLECTION_SECONDS
        refreshed = self.page()
        self.assertEqual(refreshed["revision"], first["revision"])
        for previous, expected in zip(pages, pages[1:]):
            cursor = previous["nextCursor"]
            continued = self.page(cursor=cursor, owner=self.new_owner())
            self.assertEqual(continued, dict(expected, observedAt=refreshed["observedAt"]))
        self.assertEqual(self.source.collections, 2)

        self.now += owner_asks.COLLECTION_SECONDS
        self.source.data["mailboxes"][0]["asks"].pop()
        other_view = self.page("snoozed")
        self.assertEqual(other_view["activeCount"], 69)
        self.assertNotEqual(other_view["revision"], refreshed["revision"])
        self.assertEqual(self.source.collections, 3)
        for stale in [page["nextCursor"] for page in pages[:-1]]:
            with self.subTest(invalidated_by="revision", cursor=stale):
                with self.assertRaises(owner_asks.Unavailable) as refusal:
                    self.page(cursor=stale)
                self.assertEqual(refusal.exception.fields.get("reason"), "stale-cursor")
        self.assertEqual(self.source.collections, 3)

        updated = self.page()
        self.assertEqual(updated["revision"], other_view["revision"])
        snooze = self.later(updated["rows"][0], "hide-row", until=owner_asks.iso(self.now + 3600))
        self.assertEqual(snooze["kind"], "accepted")
        self.assertEqual((self.source.collections, self.source.rereads), (3, 2))
        with self.subTest(invalidated_by="Later"):
            with self.assertRaises(owner_asks.Unavailable) as refusal:
                self.page(cursor=updated["nextCursor"])
            self.assertEqual(refusal.exception.fields.get("reason"), "stale-cursor")
        self.assertEqual(self.source.collections, 3)

        self.now += owner_asks.COLLECTION_SECONDS
        self.source.data = projection(str(self.home))
        oversized = self.source.data["mailboxes"][0]["asks"][0]
        # Keep the oversized row visible even when ask-000 was snoozed.
        oversized["id"] = "oversized-ask"
        oversized["text"] = "x" * (16 * 1024)
        oversized.pop("projection")
        with self.assertRaises(owner_asks.Unavailable) as refusal:
            self.page()
        self.assertNotIn("reason", refusal.exception.fields)

    def test_bound_task_page_and_answer_history_bound_the_rendered_body(self):
        self.source.data = projection(str(self.home))
        ask, = self.source.data["mailboxes"][0]["asks"]
        detail = "四" * owner_asks.PAGE_BYTES
        ask.update(ask_type="task", do="Read the monitor.", text=detail, evidence="Display status.")
        row, = self.page()["rows"]
        full_body = "Read the monitor.\n\n" + detail + "\n\nCompletion evidence: Display status."
        self.assertEqual(row["title"], "Read the monitor.")
        self.assertEqual(row["summary"], row["what"])
        self.assertTrue(row["summary"].endswith("…") and full_body.startswith(row["summary"][:-1]))
        self.assertLessEqual(len(owner_asks.encoded(self.page()).encode()) + 1, owner_asks.PAGE_BYTES)
        with self.owner.session.locked():
            rendered, = self.owner.render(self.owner.read())["rows"]
        self.assertEqual((rendered["question"], rendered["summary"]), (row["title"], row["summary"]))
        self.assertEqual(self.act("done", row, "long-task", text="Monitor read.")["kind"], "accepted")
        answered, = self.page("answered")["rows"]
        self.assertEqual(answered["what"], answered["summary"])
        self.assertLessEqual(len(answered["summary"]), owner_asks.ANSWER_CHARS)

    def test_render_refuses_mixed_views_when_later_expires_between_pages(self):
        expires = self.now + 60
        row, = self.page()["rows"]
        self.assertEqual(self.later(row, "expires-during-render", until=owner_asks.iso(expires))["state"], "snoozed")
        page = self.owner.page

        def read_page(state, view, cursor, **options):
            reading = page(state, view, cursor, **options)
            if view == "active":
                self.assertEqual((reading["activeCount"], reading["snoozedCount"]), (0, 1))
                self.now = expires
            else:
                self.assertEqual((reading["activeCount"], reading["snoozedCount"]), (1, 0))
            return reading

        with self.owner.session.locked(), patch.object(self.owner, "page", side_effect=read_page):
            with self.assertRaises(owner_asks.Unavailable):
                self.owner.render(self.owner.read())

    def test_a_source_change_no_row_shows_keeps_the_revision_and_its_walks(self):
        self.source.data = projection(str(self.home), 40)
        first = self.page()
        self.assertFalse(first["complete"])
        # An outward record that adds no open ask leaves the revision stable.
        self.source.data["mailboxes"][0]["outward"]["rows"].append({"id": "unrelated"})
        self.now += owner_asks.COLLECTION_SECONDS
        refreshed = self.page(owner=self.new_owner())
        self.assertEqual(self.source.collections, 2)
        self.assertEqual(refreshed["revision"], first["revision"])
        following = self.page(cursor=first["nextCursor"], owner=self.new_owner())
        self.assertTrue(following["complete"])
        ids = [row["id"] for row in first["rows"] + following["rows"]]
        self.assertEqual(len(set(ids)), 40)

    def test_first_pages_inside_a_window_share_its_collection(self):
        first = self.page()
        self.assertEqual(self.source.collections, 1)
        # A change inside the window shows on the first page after it.
        self.source.data["mailboxes"][0]["asks"].pop()
        self.now += owner_asks.COLLECTION_SECONDS - 1
        for view in ("active", "snoozed"):
            self.assertEqual(self.page(view, owner=self.new_owner())["revision"], first["revision"])
        self.assertEqual(self.source.collections, 1)
        self.now += 1
        self.assertEqual(self.page()["activeCount"], 0)
        self.assertEqual(self.source.collections, 2)

        # An action's own read is the next first page's collection: a list
        # it refused as changed lists at the revision that refusal judged.
        self.source.data = projection(str(self.home), 2)
        self.now += owner_asks.COLLECTION_SECONDS
        listed = self.page()
        removed = self.source.data["mailboxes"][0]["asks"].pop()
        retained, = [row for row in listed["rows"] if row["what"] != removed["text"]]
        stale = self.act("reply", retained, "stale-reply", text="Yes")
        self.assertEqual((stale["kind"], stale["state"]), ("refused", "open"))
        self.assertEqual((self.source.collections, self.source.rereads), (3, 2))
        current = self.page()
        self.assertEqual(self.source.collections, 3)
        self.assertEqual(current["activeCount"], 1)
        # A delivery settles only in a new read, so the next first page reads
        # the sources inside the window, and an action from that page and the
        # list after it take that read.
        self.assertEqual(self.act("reply", current["rows"][0], "reply", text="Yes")["kind"], "accepted")
        self.assertEqual((self.source.collections, self.source.rereads), (3, 4))
        answered = self.page()
        self.assertEqual((self.source.collections, answered["rows"][0]["state"]), (4, "checking"))
        snooze = self.later(answered["rows"][0], "after-reply", until=owner_asks.iso(self.now + 3600))
        self.assertEqual((snooze["kind"], snooze["state"]), ("accepted", "snoozed"))
        self.assertEqual((self.source.collections, self.source.rereads), (4, 6))
        self.page()
        self.assertEqual(self.source.collections, 4)

    def test_a_moved_change_record_ends_the_collection_window(self):
        # The main's watch, with only the fields its record writer reads.
        main_watch = SimpleNamespace(owner_asks_changed=home.home_state(str(self.home)) / owner_asks.watch.OWNER_ASKS_CHANGED,
                                     owner_asks_owed=True, outcomes={}, reported=None)

        def publish():
            owner_asks.watch.Watch.publish_owner_asks(main_watch)

        def unreadable():
            main_watch.owner_asks_changed.unlink()
            main_watch.owner_asks_changed.mkdir()

        def page_and_act():
            row, = self.page()["rows"]
            publish()
            # An action rereads its own mailbox alone, so its collection keeps
            # the change record of the reading it updates.
            self.assertEqual(self.later(row, "set-aside", until=owner_asks.iso(self.now + 3600))["kind"], "accepted")

        # (step, what happens before the first page, collections after it)
        steps = [
            ("first-page", None, 1),
            ("same-window", None, 1),
            ("record-moved", publish, 2),
            ("record-unchanged", None, 2),
            ("action-after-move", page_and_act, 3),
            ("record-unreadable", unreadable, 4),
            ("still-unreadable", None, 5),
            ("record-removed", main_watch.owner_asks_changed.rmdir, 5),
        ]
        with redirect_stderr(io.StringIO()):
            for step, before, collections in steps:
                with self.subTest(step=step):
                    if before is not None:
                        before()
                    self.page(owner=self.new_owner())
                    self.assertEqual(self.source.collections, collections)

    def test_partial_collection_warnings_survive_a_page_walk(self):
        self.source.data = projection(str(self.home), 40)
        unlinked_ask = self.source.data["mailboxes"][0]["asks"][-1]
        unlinked_ask.pop("projection")
        unlinked_ask["at"] = "2026-11-01T04:00:00Z"
        self.source.data["failedDestinations"] = ["ssh:fixture"]
        self.source.data["readFailures"] = [
            {"destination": "ssh:fixture", "key": ["mailbox/lane-mail", "refusal", "lock-failed"]}
        ]

        first = self.page()
        self.assertEqual(len(first["unread"]), 1)
        self.assertIn("ssh:fixture", first["unread"][0])
        # A saved continuation from the prior representation may hold [].
        with self.owner.session.locked():
            state = self.owner.read()
            saved = next(row for row in state["pageSnapshots"]["active"]["rows"] if row["what"] == "Question 39")
            saved["links"] = []
            self.owner.session.write(state)
        final = self.page(cursor=first["nextCursor"], owner=self.new_owner())
        self.assertTrue(final["complete"])
        self.assertEqual(final["unread"], first["unread"])
        unlinked = next(row for row in final["rows"] if row["what"] == "Question 39")
        self.assertNotIn("links", unlinked)

    def test_partial_page_names_unread_places_on_each_page(self):
        self.source.data = data = projection(str(self.home), 40)
        self.source.settings = {"JARVIS_CONTROL_HOST": "operator@control-host", "JARVIS_REMOTE_HOSTS": "user@px13"}
        mailbox, = data["mailboxes"]
        mailbox["answered"] = [{"ask": ask, "answer": {"text": "Yes", "at": owner_asks.iso(self.now),
                                                          "delivery_id": "linear:" + ask["id"]}}
                               for ask in mailbox["asks"]]
        destinations = ["local", "ssh:operator@control-host", "ssh:user@px13"]
        data["failedDestinations"] = destinations
        data["readFailures"] = [{"destination": destination, "key": ["mailbox/lane-mail", "refusal", "lock-failed"]}
                                for destination in destinations]
        expected_warnings = [f"{destination} · mailbox/lane-mail · refusal lock-failed" for destination in destinations]
        with redirect_stderr(io.StringIO()):
            for view in ("active", "answered"):
                page = self.page(view)
                self.assertIsNotNone(page["nextCursor"])
                while True:
                    with self.subTest(view=view, complete=page["complete"]):
                        if view == "active":
                            self.assertEqual(page.get("unreadPlaces"), ["Jarvis main", "the control computer", "px13"])
                        else:
                            self.assertNotIn("unreadPlaces", page)
                        self.assertEqual(page["unread"], expected_warnings)
                    if page["complete"]:
                        break
                    page = self.page(view, cursor=page["nextCursor"], owner=self.new_owner())

        del data["failedDestinations"], data["readFailures"]
        self.assertNotIn("unreadPlaces", self.page())

    def test_unread_places_require_a_warning_that_fits(self):
        data = self.source.data
        ask, = data["mailboxes"][0]["asks"]
        ask.pop("projection")
        ask.update(ask_type="task", do="x" * 15526, evidence="Evidence")
        self.source.settings["JARVIS_REMOTE_HOSTS"] = "r1"
        data["failedDestinations"] = ["ssh:r1"]
        data["readFailures"] = [{"destination": "ssh:r1", "key": ["mailbox/lane-mail", "refusal", "lock-failed"],
                                 "roots": ["/known"], "unchecked_roots": ["/unchecked"]}]

        with redirect_stderr(io.StringIO()):
            page = self.page()
        row, = page["rows"]
        self.assertEqual(row["what"], ask["do"] + "\n\nRequired evidence: Evidence")
        self.assertNotIn("unread", page)
        self.assertNotIn("unreadPlaces", page)

    def test_first_page_retries_a_partial_collection_inside_the_window(self):
        data = self.source.data
        recovered = copy.deepcopy(data["mailboxes"][0])
        recovered.update(destination="ssh:fixture", root="/remote/repo", own=False)
        recovered["asks"][0].update(id="recovered-ask", text="Recovered question?")
        data["failedDestinations"] = ["ssh:fixture"]
        data["readFailures"] = [{"destination": "ssh:fixture", "key": ["mailbox/lane-mail", "timeout", "None"]}]
        first = self.page()
        self.assertEqual(first["activeCount"], 1)
        self.assertIn("unread", first)

        data["mailboxes"].append(recovered)
        del data["failedDestinations"], data["readFailures"]
        retried = self.page(owner=self.new_owner())
        self.assertEqual(self.source.collections, 2)
        self.assertCountEqual([row["what"] for row in retried["rows"]], ["Question 0", "Recovered question?"])
        self.assertNotIn("unread", retried)
        self.assertEqual(self.page(owner=self.new_owner()), retried)
        self.assertEqual(self.source.collections, 2)

    def test_overlapping_first_pages_share_one_collection(self):
        collecting, waiting = threading.Event(), threading.Event()
        collect = self.source.collect

        def slow_collect(requests=(), *, partial=False, answers=False):
            collecting.set()
            # The second first page waits on the home's lock before this collection ends.
            if not waiting.wait(timeout=10):
                raise AssertionError("second-page-not-waiting")
            return collect(requests, partial=partial, answers=answers)

        class LockClock:
            def __getattr__(self, name):
                return getattr(time, name)

            @staticmethod
            def sleep(seconds):
                waiting.set()
                time.sleep(seconds)

        pages, failures = [], []

        def read():
            try:
                pages.append(self.page(owner=self.new_owner()))
            except BaseException as error:
                failures.append(error)

        with patch.object(self.source, "collect", side_effect=slow_collect), patch.object(session_module, "time", LockClock()):
            threads = [threading.Thread(target=read)]
            threads[0].start()
            self.assertTrue(collecting.wait(timeout=10))
            threads.append(threading.Thread(target=read))
            threads[1].start()
            for thread in threads:
                thread.join(timeout=20)
                self.assertFalse(thread.is_alive())
        self.assertEqual(failures, [])
        self.assertEqual(self.source.collections, 1)
        self.assertEqual(pages[0], pages[1])

    def test_later_receipt_replay_precedes_revision(self):
        row = self.page()["rows"][0]
        until = owner_asks.iso(self.now + 3600)
        first = self.later(row, "same-request", until=until)
        self.assertEqual((first["kind"], first["state"]), ("accepted", "snoozed"))
        # The accepted snooze moved the revision; the retry still answers its receipt.
        self.assertEqual(self.later(row, "same-request", until=until), first)
        conflict = self.later(row, "same-request", until=owner_asks.iso(self.now + 7200))
        self.assertEqual((conflict["kind"], conflict["state"]), ("refused", None))
        stale = self.later(row, "other-request", until=until)
        self.assertEqual((stale["kind"], stale["state"]), ("refused", "snoozed"))

    def test_reply_and_done_go_once_through_the_rows_own_conversation(self):
        worlds = [("projected", projection,
                   {"source": "mailbox", "destination": "local", "root": str(self.home), "ask": "ask-000"}),
                  ("mailbox", mailbox_projection,
                   {"source": "mailbox", "destination": "local", "root": "/canonical/repo", "ask": "mail-ask"})]
        # The widest character JSON emits: six bytes as a \u escape.
        long = "\x01" * owner_asks.PAGE_BYTES
        shortened = "\x01" * (owner_asks.ANSWER_CHARS - 1) + "…"
        actions = [("reply", "Use the second option.\nThen merge.", "Use the second option.\nThen merge.",
                    "Use the second option.\nThen merge."),
                   ("reply", long, long, shortened),
                   ("done", "Merged as abc123.", owner_asks.DONE_CLAIM + "\n\nMerged as abc123.", "Merged as abc123."),
                   ("done", "", owner_asks.DONE_CLAIM, "")]
        for (name, world, route), (action, text, body, words) in itertools.product(worlds, actions):
            with self.subTest(source=name, action=action, text=text[:40]):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data, self.source.deliveries = world(str(self.home)), []
                row = self.page()["rows"][0]
                receipt = self.act(action, row, "act-" + action, text=text)
                self.assertEqual((receipt["kind"], receipt["state"], receipt["cause"]), ("accepted", "checking", ""))
                delivery, = self.source.deliveries
                self.assertEqual((delivery["route"], delivery["body"], delivery["retry"]), (route, body, False))
                # An acknowledged request answers its receipt again and sends nothing.
                self.assertEqual(self.act(action, row, "act-" + action, text=text), receipt)
                self.assertEqual(len(self.source.deliveries), 1)
                # The fake delivery leaves the ask open in its mailbox. A main
                # restarted after the collection window reads the answered row
                # with the owner's words from its own record.
                self.now += owner_asks.COLLECTION_SECONDS
                after, = self.page(owner=self.new_owner())["rows"]
                self.assertEqual((after["id"], after["state"], after["answer"]),
                                 (row["id"], "checking", {"text": words, "at": owner_asks.iso(self.now - owner_asks.COLLECTION_SECONDS)}))
        refusals = [("blank reply", "reply", {"text": " \n"}, True, "open"),
                    ("text not a string", "done", {"text": 7}, True, "open"),
                    ("stale revision", "reply", {"text": "Yes", "expectedRevision": "older"}, True, "open"),
                    ("closed first", "reply", {"text": "Yes"}, False, "closed")]
        for name, action, fields, outcome, shown in refusals:
            with self.subTest(refusal=name):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data, self.source.deliveries, self.source.outcomes = mailbox_projection(str(self.home)), [], [outcome]
                row = self.page()["rows"][0]
                request = dict({"requestId": name, "expectedRevision": row["revision"]}, **fields)
                with self.owner.session.locked():
                    receipt = self.owner.act(self.owner.read(), action, row["id"], request)
                self.assertEqual((receipt["kind"], receipt["state"]), ("refused", shown))
                self.assertTrue(owner_asks.printable(receipt["cause"]))
                self.assertEqual(len(self.source.deliveries), int(outcome is False))
        # A row that cannot fit a page whole shortens its answer, never its
        # request text, or leaves the answer out.
        reply = "\x01" * owner_asks.ANSWER_CHARS
        for room, kept in ((3000, True), (40, False)):
            with self.subTest(room=room):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data, self.source.deliveries = mailbox_projection(str(self.home)), []
                bare = len(owner_asks.encoded(self.page()).encode()) + 1
                ask = self.source.data["mailboxes"][0]["asks"][0]
                ask["text"] += "x" * (owner_asks.PAGE_BYTES - bare - room)
                self.now += owner_asks.COLLECTION_SECONDS
                row, = self.page()["rows"]
                self.assertEqual(self.act("reply", row, "near-limit", text=reply)["state"], "checking")
                for view in ("active", None):
                    page = self.page() if view else None
                    if page is None:
                        with self.owner.session.locked():
                            page = self.owner.render(self.owner.read())
                    answered, = page["rows"]
                    self.assertLessEqual(len(owner_asks.encoded(page).encode()) + 1,
                                         owner_asks.PAGE_BYTES if view else owner_asks.RENDER_BYTES)
                    self.assertEqual(answered["state"], "checking")
                    if view:
                        self.assertEqual(answered["what"], ask["text"])
                        text = answered.get("answer", {}).get("text")
                        if kept:
                            self.assertTrue(text.endswith("…") and reply.startswith(text[:-1]) and len(text) < len(reply), text[:20])
                        else:
                            self.assertNotIn("answer", answered)

    def test_uncertain_delivery_settles_only_by_its_own_identity(self):
        for action in ("reply", "done"):
            with self.subTest(action=action):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data, self.source.deliveries = projection(str(self.home)), []
                self.source.outcomes = [owner_asks.Unavailable(owner_asks.DELIVERY_UNCONFIRMED)]
                row = self.page()["rows"][0]
                with self.assertRaises(owner_asks.Unavailable):
                    self.act(action, row, "uncertain", text="Yes")
                self.assertIsNone(self.owner.read()["requests"].get("uncertain", {}).get("receipt", "unsaved"))
                # The list moved on meanwhile; the retry still names the saved
                # delivery, with its identity, and no revision test.
                self.source.data["mailboxes"][0]["asks"][0]["text"] += " edited"
                receipt = self.act(action, row, "uncertain", text="Yes")
                self.assertEqual(receipt["kind"], "accepted")
                # The settled retry lands the question it was asked with.
                self.assertEqual([(answered["what"], answered["answer"]["channel"]) for answered in self.page("answered")["rows"]],
                                 [(row["what"], "console")])
                first, retry = self.source.deliveries
                self.assertEqual((retry["key"], retry["body"], retry["route"], retry["retry"]),
                                 (first["key"], first["body"], first["route"], True))
                # Another payload under the identity refuses and sends nothing.
                self.assertEqual(self.act(action, row, "uncertain", text="No")["kind"], "refused")
                self.assertEqual(len(self.source.deliveries), 2)

    def test_answer_checking_survives_later_and_ends_with_membership(self):
        for action in ("reply", "done"):
            with self.subTest(action=action):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data = projection(str(self.home))
                row = self.page()["rows"][0]
                self.assertEqual(self.later(row, "snooze", until=owner_asks.iso(self.now + 60))["state"], "snoozed")
                snoozed = self.page("snoozed")["rows"][0]
                # An answer on a snoozed ask replaces the snooze.
                self.assertEqual(self.act(action, snoozed, "answer", text="Shipped")["state"], "checking")
                checking = self.page()["rows"][0]
                answer = {"text": "Shipped", "at": owner_asks.iso(self.now)}
                self.assertEqual((checking["state"], checking["snoozedUntil"], checking["answer"]), ("checking", None, answer))
                self.assertEqual(self.later(checking, "snooze-answer", until=owner_asks.iso(self.now + 60))["state"], "snoozed")
                self.assertEqual(self.page("snoozed")["rows"][0]["answer"], answer)
                self.now += 60
                self.assertEqual(self.page()["rows"][0]["state"], "checking")
                self.now += owner_asks.COLLECTION_SECONDS
                self.source.data["mailboxes"][0]["asks"] = []
                self.assertEqual(self.page()["rows"], [])
                self.assertEqual(self.owner.read()["deltas"], {})

    def test_active_and_snoozed_rows_show_whose_turn_it_is(self):
        cases = [
            ("no answer", None, None, False, "owner"),
            ("console reply", "console", None, False, "asker"),
            ("Slack answer on an open task", "slack", None, False, "asker"),
            ("bare close after answer", "slack", ("closed-without-answer", -10), False, "owner"),
            ("answer after bare close", "slack", ("closed-without-answer", -30), False, "asker"),
            ("answer under review", "slack", ("awaiting-answer-review", -10), False, "asker"),
            ("reserved console approval", "console", None, True, "owner"),
            ("reserved Slack approval", "slack", None, True, "asker"),
        ]
        for name, channel, clarification, reserved, expected in cases:
            with self.subTest(case=name):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data = mailbox_projection(str(self.home))
                mailbox, = self.source.data["mailboxes"]
                ask, = mailbox["asks"]
                if reserved:
                    ask.update(reserved=True, options=["yes", "no"])
                else:
                    ask.update(ask_type="task", do="Ship the build", evidence="The release URL")
                if clarification:
                    cause, seconds = clarification
                    ask["clarification"] = {"cause": cause, "at": owner_asks.iso(self.now + seconds)}
                if channel == "slack":
                    # The Slack relay writes an owner answer using its channel:ts delivery identity.
                    mailbox["answered"] = [{"ask": ask, "answer": {"text": "Yes", "at": owner_asks.iso(self.now - 20),
                                                                     "delivery_id": "C0ABC123:1793494780.000100"}}]
                if channel == "console":
                    row, = self.page()["rows"]
                    self.assertEqual(self.act("reply", row, "reply", text="Yes")["kind"], "accepted")

                row, = self.page()["rows"]
                self.assertEqual(row.get("waitsOn"), expected)
                until = owner_asks.iso(self.now + 60)
                self.assertEqual(self.later(row, "later", until=until)["kind"], "accepted")
                snoozed, = self.page("snoozed")["rows"]
                self.assertEqual(snoozed.get("waitsOn"), expected)

    def test_bare_close_uses_send_times_for_kept_and_checking_replies(self):
        arrival = self.now
        cases = [
            ("Slack reply before close", -20, False, False, "owner"),
            ("Slack reply after close", -5, False, False, "asker"),
            ("checking reply after close with older Slack reply", -20, True, False, "asker"),
            ("reserved checking reply with older Slack reply", -20, True, True, "owner"),
        ]
        for name, slack_offset, console_reply, reserved, expected in cases:
            with self.subTest(case=name):
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data = mailbox_projection(str(self.home))
                mailbox, = self.source.data["mailboxes"]
                ask, = mailbox["asks"]
                ask["clarification"] = {"cause": "closed-without-answer", "at": owner_asks.iso(arrival - 10)}
                if reserved:
                    ask.update(reserved=True, options=["yes", "no"])
                if console_reply:
                    self.now = arrival - 5
                    row, = self.page()["rows"]
                    self.assertEqual(self.act("reply", row, "reply", text="Shipped")["state"], "checking")
                self.now = arrival
                answer = {"text": "Yes", "at": owner_asks.iso(arrival),
                          "delivery_id": f"C0ABC123:{arrival + slack_offset}.000100"}
                mailbox["answered"] = [{"ask": ask, "answer": answer}]

                row, = self.page()["rows"]
                if console_reply:
                    self.assertEqual(row["state"], "checking")
                    self.assertEqual(row["answer"], {"text": "Shipped", "at": owner_asks.iso(arrival - 5)})
                else:
                    self.assertEqual(row["statusText"], "Please say what you decided or did.")
                self.assertEqual(row["waitsOn"], expected)
                answered, = self.page("answered")["rows"]
                self.assertEqual(answered["answer"], {"text": "Yes", "at": owner_asks.iso(arrival), "channel": "slack"})

    def test_waiting_after_answer_history_expires_uses_only_qualifying_console_evidence(self):
        answered_at = self.now
        cases = [
            ("checking console reply", "console", False, None, "asker"),
            ("console reply after clarification", "console", False, -1, "asker"),
            ("console reply before clarification", "console", False, 1, "owner"),
            ("reserved console reply", "console", True, None, "owner"),
            ("Slack reply without a console record", "slack", False, None, "owner"),
        ]
        for name, channel, reserved, closed_offset, expected in cases:
            with self.subTest(case=name):
                self.owner.session.path.unlink(missing_ok=True)
                self.now = answered_at
                self.source.data = mailbox_projection(str(self.home))
                mailbox, = self.source.data["mailboxes"]
                ask, = mailbox["asks"]
                if reserved:
                    ask.update(reserved=True, options=["yes", "no"])
                if channel == "console":
                    row, = self.page()["rows"]
                    self.assertEqual(self.act("reply", row, "reply", text="Yes")["state"], "checking")
                else:
                    answer = {"text": "Yes", "at": owner_asks.iso(self.now), "delivery_id": f"C0ABC123:{self.now}.000100"}
                    mailbox["answered"] = [{"ask": ask, "answer": answer}]
                self.assertEqual(len(self.page("answered")["rows"]), 1)
                if closed_offset is not None:
                    ask["clarification"] = {"cause": "closed-without-answer", "at": owner_asks.iso(self.now + closed_offset)}

                self.now += owner_asks.ANSWERED_SECONDS + 1
                self.assertEqual(self.page("answered")["rows"], [])
                row, = self.page()["rows"]
                self.assertEqual(row["waitsOn"], expected)

    def test_replayed_console_delivery_keeps_its_original_reply_time(self):
        self.source.data = mailbox_projection(str(self.home))
        mailbox, = self.source.data["mailboxes"]
        ask, = mailbox["asks"]
        sent_at = self.now
        row, = self.page()["rows"]
        self.assertEqual(self.act("reply", row, "reply", text="Shipped")["state"], "checking")
        delivery = owner_asks.CONSOLE_DELIVERY + self.source.deliveries[-1]["key"]
        ask["clarification"] = {"cause": "closed-without-answer", "at": owner_asks.iso(sent_at)}
        replay = {"text": "Shipped", "at": owner_asks.iso(sent_at + 5), "delivery_id": delivery}
        self.now += 5
        mailbox["answered"] = [{"ask": ask, "answer": replay}]
        row, = self.page()["rows"]
        self.assertEqual(row["waitsOn"], "owner")
        displayed, = self.page("answered")["rows"]
        self.assertEqual(displayed["answer"]["at"], owner_asks.iso(sent_at))

        self.now += owner_asks.COLLECTION_SECONDS
        slack = {"text": "Earlier reply", "at": owner_asks.iso(self.now),
                 "delivery_id": f"C0ABC123:{sent_at - 10}.000100"}
        mailbox["answered"] = [{"ask": ask, "answer": slack, "replies": [slack, replay]}]
        row, = self.page()["rows"]
        self.assertEqual(row["waitsOn"], "owner")
        displayed, = self.page("answered")["rows"]
        self.assertEqual(displayed["answer"], {"text": "Earlier reply", "at": slack["at"], "channel": "slack"})

        ask.update(reserved=True, options=["yes", "no"])
        self.now += owner_asks.COLLECTION_SECONDS
        slack = {"text": "Approval after clarification", "at": owner_asks.iso(self.now),
                 "delivery_id": f"C0ABC123:{sent_at + 2}.000100"}
        mailbox["answered"] = [{"ask": ask, "answer": slack, "replies": [slack, replay]}]
        for read in ("first", "repeat"):
            with self.subTest(read=read):
                row, = self.page()["rows"]
                self.assertEqual(row["waitsOn"], "asker")
            self.now += owner_asks.COLLECTION_SECONDS

    def test_answered_view_keeps_one_answer_per_ask_newest_first_within_its_bound(self):
        self.source.data = data = mailbox_projection(str(self.home))
        mailbox, = data["mailboxes"]
        open_ask, = mailbox["asks"]

        def asked(key):
            return {"id": key, "kind": "ask", "to": "owner", "from": "overseer", "at": "2026-11-01T01:00:00Z",
                    "text": "Question " + key}

        def answered(ask, text, ago, delivery):
            return {"ask": ask, "answer": {"text": text, "at": owner_asks.iso(self.now - ago), "delivery_id": delivery}}

        def view():
            self.now += owner_asks.COLLECTION_SECONDS
            page = self.page("answered")
            rows = page["rows"]
            while not page["complete"]:
                page = self.page("answered", page["nextCursor"])
                rows += page["rows"]
            return [(row["what"], row["answer"]["text"], row["answer"]["channel"]) for row in rows]

        # Real delivery identities: the Slack relay's channel:ts, the
        # console's, owner-answers' linear:<comment>, and an unnamed one.
        # The ask still open and two the asker closed each keep one answer.
        first = answered(open_ask, "Ship it", 30, "C0ABC123:1793494770.000100")
        mailbox["answered"] = [first,
                               answered(asked("closed-a"), "Use the second", 20, "linear:comment-1"),
                               answered(asked("closed-b"), "Later", 10, None)]
        expected = [("Question closed-b", "Later", "other"), ("Question closed-a", "Use the second", "linear"),
                    ("Mailbox question", "Ship it", "slack")]
        self.assertEqual(view(), expected)
        # A second read of the same answers keeps each once.
        self.assertEqual(view(), expected)
        row, = self.page("answered", None)["rows"][-1:]
        self.assertEqual((row["askedBy"]["name"], row["askedAt"], row["state"], row["answer"]["at"]),
                         ("Jarvis", open_ask["at"], "answered", first["answer"]["at"]))
        self.assertNotIn("links", row)
        with self.owner.session.locked():
            state = self.owner.read()
            state["answered"][row["id"]]["row"]["links"] = []
            self.owner.session.write(state)
        row, = self.page("answered")["rows"][-1:]
        self.assertNotIn("links", row)
        self.assertNotIn("links", self.owner.read()["answered"][row["id"]]["row"])

        # A satellite's console Reply lands at once. The read that finds the
        # same answer in the mailbox keeps the channel it was sent from.
        active, = self.page()["rows"]
        with patch.dict(os.environ, {"JARVIS_OWNER_ASK_MAIN": "1"}):
            self.assertEqual(self.act("reply", active, "console-reply", text="Ship it today")["kind"], "accepted")
        delivery = owner_asks.CONSOLE_DELIVERY + self.source.deliveries[-1]["key"]
        console = ("Mailbox question", "Ship it today", "another-computer")
        self.assertEqual(self.page("answered")["rows"][0]["answer"]["channel"], "another-computer")
        mailbox["answered"][0] = answered(open_ask, "Ship it today", -1, delivery)
        self.assertEqual(view(), [console, *expected[:2]])
        # A later answer from another channel replaces it; the closed ask's
        # answer stays once its mailbox no longer holds it.
        mailbox["answered"][0] = answered(open_ask, "No, hold it", -2 * owner_asks.COLLECTION_SECONDS, "C0ABC123:1793494990.000100")
        del mailbox["answered"][1:]
        self.assertEqual(view(), [("Mailbox question", "No, hold it", "slack"), *expected[:2]])
        # A chat answer sent with --sender owner carries no delivery identity.
        # A later keyless answer replaces an earlier keyless one.
        mailbox["answered"].append(answered(asked("closed-b"), "No, use B", -3 * owner_asks.COLLECTION_SECONDS, None))
        self.assertEqual(view(), [("Question closed-b", "No, use B", "other"),
                                  ("Mailbox question", "No, hold it", "slack"), expected[1]])

        # The bound: the newest ANSWERED_ROWS answers, none older than ANSWERED_SECONDS.
        self.owner.session.path.unlink()
        many = [answered(asked(f"bulk-{index:03d}"), f"Answer {index}", index, "C0ABC123:1.%06d" % index)
                for index in range(owner_asks.ANSWERED_ROWS + 1)]
        mailbox["answered"] = many
        kept = view()
        self.assertEqual(len(kept), owner_asks.ANSWERED_ROWS)
        self.assertEqual((kept[0][1], kept[-1][1]), ("Answer 0", f"Answer {owner_asks.ANSWERED_ROWS - 1}"))
        mailbox["answered"] = []
        # The first answers were 60 seconds old; the next read is 60 later.
        self.now += owner_asks.ANSWERED_SECONDS - 49 - 2 * owner_asks.COLLECTION_SECONDS
        self.assertEqual([text for _, text, _ in view()], [f"Answer {index}" for index in range(50)])

    def test_snooze_restores_and_follows_complete_current_view_membership(self):
        row = self.page()["rows"][0]
        self.assertEqual(row["actions"], {name: {"allowed": True, "reason": ""} for name in ("reply", "done", "later")})
        for until in ("2026-11-01T10:00:00", "2020-01-01T00:00:00Z", "not-time"):
            self.assertEqual(self.later(row, until, until=until)["kind"], "refused")
        later = owner_asks.iso(self.now + 3600)
        self.assertEqual(self.later(row, "later", until=later)["state"], "snoozed")
        self.assertEqual(self.page()["activeCount"], 0)
        snoozed = self.page("snoozed")["rows"][0]
        self.assertEqual(snoozed["snoozedUntil"], later)
        self.now += 3600
        restored = self.page()["rows"][0]
        self.assertEqual((restored["state"], restored["snoozedUntil"]), ("open", None))
        self.assertEqual((restored["id"], restored["askedAt"], restored["link"]), (snoozed["id"], row["askedAt"], row["link"]))
        # A complete read alone owns membership.
        omissions = [
            ("mailbox-closed", mailbox_projection, lambda data: data["mailboxes"][0].update(asks=[])),
            ("mailbox-root-unread", mailbox_projection, lambda data: data.update(mailboxes=[])),
        ]
        for (name, world, omit), action in itertools.product(omissions, (None, "later")):
            with self.subTest(source=name, action=action):
                # Each row starts from an empty action record of its own.
                self.owner.session.path.unlink(missing_ok=True)
                self.source.data = world(str(self.home))
                row = self.page()["rows"][0]
                if action:
                    receipt = self.later(row, "membership-" + name, until=owner_asks.iso(self.now + 3600))
                    self.assertEqual((receipt["kind"], receipt["state"]), ("accepted", "snoozed"))
                else:
                    self.assertEqual(self.owner.read()["deltas"], {})
                self.now += owner_asks.COLLECTION_SECONDS
                before = self.owner.session.path.read_bytes()
                # The canonical reader refuses failed/incomplete traversals;
                # neither refusal supplies an empty membership result.
                with patch.object(self.source, "collect", side_effect=owner_asks.Unavailable("Source traversal incomplete")):
                    with self.assertRaises(owner_asks.Unavailable):
                        self.page()
                self.assertEqual(self.owner.session.path.read_bytes(), before)
                omit(self.source.data)
                for view in ("active", "snoozed"):
                    page = self.page(view)
                    self.assertEqual((page["activeCount"], page["snoozedCount"], page["rows"], page["complete"]),
                                     (0, 0, [], True))
                self.assertEqual(self.owner.read()["deltas"], {})

    def test_overlapping_actions_have_one_winner(self):
        row = self.page()["rows"][0]
        barrier, answers = threading.Barrier(2), []
        failures = []
        def act(key):
            try:
                owner = self.new_owner()
                barrier.wait(timeout=5)
                answers.append(self.later(row, key, owner=owner, until=owner_asks.iso(self.now + 60)))
            except BaseException as error:
                failures.append(error)
        threads = [threading.Thread(target=act, args=(str(i),)) for i in range(2)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join(timeout=20)
            self.assertFalse(thread.is_alive())
        self.assertEqual(failures, [])
        self.assertEqual(sorted(answer["kind"] for answer in answers), ["accepted", "refused"])

    def test_required_dependency_diagnostics_preserve_safe_cause(self):
        session = self.owner.session
        session.deadline = owner_asks.time.monotonic() + 10
        sources = owner_asks.Sources(session, {})
        secret = "sk-" + "a" * 30
        failures = [
            (None, owner_asks.watch.Failure("lane-mail", "timeout", None, "deadline"),
             ["lane-mail", "timeout", "None"]),
            (None, OSError(13, "permission denied"), ["mailbox/lane-mail", "PermissionError", "13"]),
            ("remote", subprocess.CompletedProcess([], 255, "", "ssh: connect to host remote refused " + secret),
             ["mailbox/lane-mail", "exit", "255"]),
            (None, subprocess.CompletedProcess([], 7, "", "lane-mail: mailbox-unreadable=" + secret),
             ["mailbox/lane-mail", "refusal", "mailbox-unreadable"]),
        ]
        for host, failure, key in failures:
            with self.subTest(host=host, failure=type(failure).__name__):
                target = owner_asks.watch.Destination("ssh:remote" if host else "local", host, None)
                dependency = patch.object(owner_asks.watch, "run", **({"side_effect": failure} if isinstance(failure, Exception)
                                                                   else {"return_value": failure}))
                with dependency, self.assertRaises(owner_asks.Unavailable) as raised:
                    sources.call(target, str(self.home), "mailbox", "lane-mail", ["pending"])
                with redirect_stderr(io.StringIO()) as output:
                    owner_asks.diagnostic(raised.exception, "owner-asks-list")
                lines = output.getvalue().splitlines()
                self.assertEqual(len(lines), 1)
                record = json.loads(lines[0].split("=", 1)[1])
                self.assertEqual(record["destination"], target.key + ":" + str(self.home))
                self.assertEqual(record["key"], key)
                self.assertNotIn(secret, lines[0])

    def test_formatter_failure_keeps_redacted_operator_cause(self):
        secret = "sk-" + "a" * 30
        cases = [
            (owner_asks.watch.Failure("mailbox/owner-ask-text", "FileNotFoundError", 2, "jq unavailable"), "FileNotFoundError"),
            (owner_asks.watch.Failure("mailbox/owner-ask-text", "timeout", None, "jq timeout"), "timeout"),
            (subprocess.CompletedProcess([], 3, "", "jq error " + secret), "exit"),
            (subprocess.CompletedProcess([], 0, "[]", ""), "incomplete"),
        ]
        for failure, category in cases:
            with self.subTest(category=category):
                dependency = patch.object(owner_asks.watch, "run", **({"side_effect": failure} if isinstance(failure, Exception)
                                                                       else {"return_value": failure}))
                with dependency, self.assertRaises(owner_asks.Unavailable) as raised:
                    owner_asks.ask_readings(mailbox_projection(str(self.home))["mailboxes"])
                record = owner_asks.diagnostic_record(raised.exception, "owner-asks-list")
                self.assertEqual(record["key"][:2], ["mailbox/owner-ask-text", category])
                self.assertNotIn(secret, json.dumps(record))
                self.assertEqual(str(raised.exception), "Could not load all owner requests." if category == "incomplete"
                                 else "Could not read the owner requests.")

    def test_mailbox_deadline_names_the_last_complete_phase(self):
        session = self.owner.session
        session.deadline = 114.0
        sources = owner_asks.Sources(session, {})
        target = owner_asks.watch.Destination("ssh:control", "control", "overseer")
        marker = b"owner-asks: phase="
        observed = b""
        expected = {}
        caller = threading.get_ident()
        for phase, label in [("ssh-start", "SSH session startup"), ("login-shell", "sudo and the login shell"),
                             ("package-start", "mailbox reader startup"), ("mailbox-read", "mailbox read")]:
            with self.subTest(phase=phase):
                if phase != "ssh-start":
                    observed += marker + phase.encode() + b"\n"
                # A deadline can cut stderr off before the next marker's LF.
                partial = observed + marker + b"mailbox-read"
                def expire(argv, *, input, text, stdout, stderr, timeout):
                    stderr.write(partial.decode())
                    stderr.flush()
                    raise subprocess.TimeoutExpired(argv, timeout)

                # Both threads read one monotonic clock. Give the launcher
                # and observer their readings independently of scheduling.
                launch_times = iter((100.0, 100.0, 100.0, 100.0, 104.0))
                marker_times = iter((101.0, 102.0, 103.0))
                with patch.object(owner_asks, "time") as clock:
                    clock.monotonic.side_effect = lambda: next(launch_times if threading.get_ident() == caller else marker_times)
                    with patch.object(owner_asks.subprocess, "run", side_effect=expire), self.assertRaises(owner_asks.Unavailable) as raised:
                        sources.mailboxes(target, [str(self.home)])
                failure = raised.exception.diagnostic
                self.assertEqual(failure["phase"], phase)
                self.assertEqual(failure["elapsed_seconds"], {**expected, phase: 4.0 - len(expected)})
                # The VGS page displays the unavailable cause returned by the CLI.
                self.assertIn(label, str(raised.exception))
                expected[phase] = 1.0

    def test_timeout_warning_names_only_unread_mailboxes(self):
        session = self.owner.session
        session.deadline = owner_asks.time.monotonic() + 10
        session.env["JARVIS_BASH"] = BASH
        sources = owner_asks.Sources(session, {"JARVIS_MAIN_HOST": "", "JARVIS_REMOTE_HOSTS": "fixture"})
        roots = ["/repos/read", "/repos/carriage\rreturn", "/repos/trailing\n"]
        registrations = [dict(registered=root, mailbox=root) for root in roots]
        completed = dict(root=roots[0], pending="", outward="count=0 first=\n")

        def frames(*records):
            return b"".join(json.dumps(record).encode() + b"\n" for record in records)

        alias, folder = "/linked/checkout", "/repos/folder"
        scan = frames(registrations[0], dict(registered=alias, mailbox=roots[0]),
                      dict(registered=folder, mailbox=None))
        refused = frames(dict(registered=folder, mailbox=None, missing=False,
                              failure=dict(status=1, stdout="", stderr="permission denied")))
        local = json.dumps(dict(registered=session.home, mailbox=None)) + "\n"
        local_read = subprocess.CompletedProcess([], 0, local, "")

        escaped = [r"/repos/carriage\rreturn", r"/repos/trailing\n"]
        cases = [
            ("partial", roots, frames(*registrations, completed) + b"{", roots[:1], roots[1:], [], escaped),
            ("empty", roots, None, [], [], roots,
             ["unchecked registrations " + ", ".join([roots[0], *escaped])]),
            ("incomplete-registration", roots, frames(registrations[0]).rstrip(b"\n"), [], [], roots,
             ["unchecked registrations " + ", ".join([roots[0], *escaped])]),
            ("registration-prefix", [roots[0], alias, folder, roots[1]], scan, [], roots[:1], roots[1:2],
             [roots[0], "unchecked registrations " + escaped[0]]),
            ("saved-path-refusal", [roots[0], folder, roots[1]], frames(registrations[0]) + refused,
             [], roots[:1], [folder, roots[1]], [roots[0], f"unchecked registrations {folder}, {escaped[0]}"]),
        ]
        for case, paths, capture, read_roots, unread_roots, unchecked, labels in cases:
            with self.subTest(case=case):
                def expire(argv, *, input, text, stdout, stderr, timeout):
                    stderr.write("owner-asks: phase=mailbox-read\n")
                    stderr.flush()
                    raise subprocess.TimeoutExpired(argv, timeout, output=capture)

                with patch.object(sources, "registered", side_effect=lambda target: paths if target.host else []), \
                        patch.object(owner_asks.watch, "run", return_value=local_read), \
                        patch.object(owner_asks.subprocess, "run", side_effect=expire) as remote_read:
                    if case == "saved-path-refusal":
                        _, saved, failure = sources.read_presentation_groups("ssh:fixture", dict.fromkeys(paths, ()),
                                                                            (), ())
                        source = {"mailboxes": list(saved.values()), "readFailures": [failure.diagnostic]}
                    else:
                        source = sources.collect(partial=True)
                remote_read.assert_called_once()
                self.assertEqual([mailbox["root"] for mailbox in source["mailboxes"]], read_roots)
                failures = source["readFailures"]
                self.assertEqual([root for failure in failures for root in
                                  ([failure["root"]] if "root" in failure else failure.get("roots", []))], unread_roots)
                self.assertEqual([root for failure in failures for root in failure.get("unchecked_roots", [])],
                                 unchecked)
                warnings = owner_asks.unread_warnings(failures)
                self.assertEqual([label for warning in warnings for label in warning.split(" · ")[3:]], labels)
                self.assertTrue(all(warning.startswith("ssh:fixture · mailbox-read · timeout") for warning in warnings))

    def test_timeout_warning_counts_paths_in_truncated_warning_and_summary(self):
        failure = {
            "key": ["mailbox/lane-mail", "timeout", "None"],
            "destination": "ssh:fixture",
            "phase": "mailbox-read",
            "roots": ["/repos/confirmed-" + "a" * 160],
            "unchecked_roots": ["/repos/unchecked"],
        }
        warning, = owner_asks.unread_warnings([failure])
        self.assertLessEqual(len(warning), 160)
        self.assertNotIn("/repos/", warning)
        fields = warning.split(" · ")
        self.assertIn("1 unread mailbox root", fields)
        self.assertIn("1 unchecked registration", fields)
        summary, = owner_asks.unread_warnings([failure], limit=0)
        self.assertEqual(summary, "1 more unread sources and 1 more unchecked registration")

    def test_reads_run_caller_code_as_the_destination_account(self):
        session = self.owner.session
        session.env["JARVIS_BASH"] = BASH
        session.deadline = owner_asks.time.monotonic() + 10
        packages = owner_asks.watch.LIB.parents[2]
        caller = base64.b64encode((packages / "mailbox/scripts/lane-mail").read_bytes()).decode()
        installed = self.home / ".agents/skills/mailbox/scripts/lane-mail"
        root = str(self.home)
        answers = [{"registered": root, "mailbox": root}, {"root": root, "pending": "", "outward": "count=0 first=\n"}]

        def answer(argv, cwd=None, data=None, operation=None, timeout=60):
            return subprocess.CompletedProcess(argv, 0, "".join(json.dumps(line) + "\n" for line in answers), "")

        cases = [
            ("local", None, {}, False),
            ("ssh:remote", "remote", {"JARVIS_REMOTE_HOSTS": "remote"}, False),
            ("ssh:control", "control", {"JARVIS_CONTROL_HOST": "control", "JARVIS_CONTROL_USER": "overseer"}, True),
        ]
        for destination, host, settings, control in cases:
            with self.subTest(destination=destination):
                sources = owner_asks.Sources(session, dict(settings, JARVIS_MAIN_HOST=""))
                target = next(target for target in owner_asks.watch.destinations(sources.settings)
                              if target.key == destination)
                module, method = (owner_asks, "timed_mailbox_read") if host else (owner_asks.watch, "run")
                with patch.object(module, method, side_effect=answer) as transport:
                    self.assertEqual([record["root"] for record in sources.mailboxes(target, [root])], [root])
                # The read reaches one account in one call and runs the
                # caller's lane-mail, never the one installed in the checkout.
                call, = transport.call_args_list
                argv = list(map(str, call.args[0]))
                self.assertNotIn(str(installed), " ".join(argv))
                if host:
                    self.assertEqual((argv[0], argv[-2]), ("ssh", host))
                    self.assertEqual("sudo -n -H -u overseer -- bash -l -c " in argv[-1], control)
                    # The closure is the stream's last line, after the command's.
                    payload = call.kwargs["data"].rsplit("\n", 1)[1]
                    self.assertEqual(json.loads(payload)["files"]["mailbox/scripts/lane-mail"], caller)
                else:
                    self.assertEqual(argv[0], BASH)
                    self.assertIn(str(packages / "mailbox/scripts/lane-mail"), argv)

    def test_mailbox_destinations_are_read_side_by_side(self):
        # A sequential read waits out its bound before the other destination starts.
        session = self.owner.session
        session.deadline = owner_asks.time.monotonic() + 60
        sources = owner_asks.Sources(session, {"JARVIS_MAIN_HOST": "", "JARVIS_REMOTE_HOSTS": "r1"})
        started = {chain: threading.Event() for chain in ("local", "ssh:r1")}
        waited = []

        def meet(own):
            started[own].set()
            bound = owner_asks.time.monotonic() + 5
            if not all(event.wait(max(0, bound - owner_asks.time.monotonic())) for event in started.values()):
                waited.append(own)

        def registered(target):
            meet(target.key)
            return []

        with patch.object(sources, "caller", side_effect=AssertionError("unexpected tracker read")), patch.object(sources, "registered", side_effect=registered):
            with patch.object(sources, "mailboxes", return_value=[]):
                self.assertEqual(sources.collect()["mailboxes"], [])
        self.assertEqual(waited, [])

    def test_controls_reject_each_guarded_regression(self):
        # Keep the mutant outside the worktree and acquire only its own
        # scratch directory. The original suite supplies all test fixtures.
        directory = REPO.parent / "tmp"
        directory.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="owner-asks-control-", dir=directory) as allocation:
            skills = Path(allocation).resolve() / "skills"
            for package in ("jarvis", "orch", "mailbox", "linear", "slack"):
                shutil.copytree(REPO / "skills" / package / "scripts", skills / package / "scripts")
            references = skills / "orch/references"
            references.mkdir()
            shutil.copyfile(REPO / "skills/orch/references/secret-value.ere", references / "secret-value.ere")
            mutations = [
                ("jarvis/scripts/lib/owner_asks.py", 'previous = state["requests"].get(request["requestId"])', 'previous = None',
                 "OwnerAsksContract.test_later_receipt_replay_precedes_revision", None),
                ("jarvis/scripts/lib/owner_asks.py", 'PAGE_BYTES = 16 * 1024', 'PAGE_BYTES = 32 * 1024',
                 "OwnerAsksContract.test_complete_row_and_byte_paging_and_stale_cursors", None),
                ("jarvis/scripts/lib/owner_asks.py", 'closed_keys = [key for key in state["deltas"] if key not in rows]', "closed_keys = []",
                 "OwnerAsksContract.test_snooze_restores_and_follows_complete_current_view_membership",
                 "source='mailbox-root-unread'"),
                # A plain ssh login, the account a control host's reads took
                # before they went through watch.host_args.
                ("jarvis/scripts/lib/owner_asks.py",
                 'argv = watch.host_args(target, shell)',
                 'argv = ["ssh", target.host, "bash -s"]',
                 "OwnerAsksContract.test_reads_run_caller_code_as_the_destination_account", "(destination='ssh:control')"),
                # The command quoted through the host's login shell, the
                # route a host read took before it went to bash -s.
                ("jarvis/scripts/lib/owner_asks.py",
                 'data = command + "\\n" + payload',
                 'argv = watch.host_args(target, "bash -c " + shlex.quote(command))\n                    data = payload',
                 "PublicOwnerAsks.test_remote_read_answers_alike_under_each_login_shell", "(login='fish')"),
                ("jarvis/scripts/lib/owner_asks.py", 'phases.setdefault(phase, time.monotonic())', 'phases.setdefault("ssh-start", time.monotonic())',
                 "OwnerAsksContract.test_mailbox_deadline_names_the_last_complete_phase", "(phase='mailbox-read')"),
                ("jarvis/scripts/lib/owner_asks.py", 'result.stderr = "\\n".join(line for line in stderr.read().split("\\n")\n'
                 '                                  if read_phase(line) is None and not line.startswith(READ_TIMING_PREFIX))',
                 'result.stderr = stderr.read()',
                 "PublicOwnerAsks.test_mailbox_read_names_a_typed_lock_refusal_after_trace_output", None),
                # The checkout's installed lane-mail, the route a read took
                # before Sources carried its own.
                ("jarvis/scripts/lib/owner_asks.py", '"$BASH" "$mail" "$@") 2>"$job.read.err"',
                 '"$BASH" .agents/skills/mailbox/scripts/lane-mail "$@") 2>"$job.read.err"',
                 "PublicOwnerAsks.test_remote_list_runs_caller_code_on_checkout_data", "(checkout_code=True)"),
                ("jarvis/scripts/lib/owner_asks.py", "    0:false:* | '128::fatal: not a git repository (or any '*)",
                 "    '128::fatal: not a git repository (or any '*)",
                 "PublicOwnerAsks.test_each_registered_folder_answers_through_its_own_mailbox", "(folder='git-metadata')"),
                ("jarvis/scripts/lib/owner_asks.py", "    0:false:* | '128::fatal: not a git repository (or any '*)",
                 "    0:false:* | 128::*)",
                 "PublicOwnerAsks.test_each_registered_folder_answers_through_its_own_mailbox", "(folder='dangling-gitfile')"),
                ("jarvis/scripts/lib/owner_asks.py", 'common="$(mailbox_common_root "$root" 2>"$work/probe" && printf .)"',
                 'common="$(mailbox_common_root "$root" 2>"$work/probe")"',
                 "PublicOwnerAsks.test_each_registered_folder_answers_through_its_own_mailbox", "(folder='trailing\\n')"),
                ("jarvis/scripts/lib/owner_asks.py", 'or link is not None and not http(link["url"]))', 'or False)',
                 "OwnerAsksContract.test_mailbox_ask_links_are_its_projected_issue_or_null", "(link='not-http')"),
                # One chain waits for a worker until another chain ends.
                ("jarvis/scripts/lib/owner_asks.py", "max_workers=len(targets)", "max_workers=1",
                 "OwnerAsksContract.test_mailbox_destinations_are_read_side_by_side", None),
                # The main runs its own full deadline inside the satellite's.
                ("jarvis/scripts/lib/owner_asks.py", 'JARVIS_OWNER_ASK_BUDGET="$budget" ', "",
                 "PublicOwnerAsks.test_satellite_returns_the_main_answer_given_inside_its_budget",
                 "['main-home', 'transport', 'main-slow']"),
                # A fresh delivery identity on every send: a retry after a
                # lost acknowledgement appends the answer twice.
                ("jarvis/scripts/lib/owner_asks.py", 'delivery = CONSOLE_DELIVERY + key', 'delivery = CONSOLE_DELIVERY + str(uuid.uuid4())',
                 "PublicOwnerAsks.test_mailbox_answers_land_once_in_the_asks_own_mailbox", "(destination='ssh:fixture')"),
                ("jarvis/scripts/lib/owner_asks.py", 'self.answer(route, reply["text"], None, delivery)',
                 'self.answer(route, reply["text"], None, str(uuid.uuid4()))',
                 "PublicOwnerAsks.test_presented_reply_recovers_at_both_delivery_boundaries", None),
                ("jarvis/scripts/lib/owner_asks.py", 'IN("projection", "clarification")', 'IN("clarification")',
                 "PublicOwnerAsks.test_presented_delivery_reads_only_the_sources_with_pending_work", "(scenario='open')"),
                # A host shell left running after the bootstrap, which reads
                # the owner's text that follows the command as script.
                ("jarvis/scripts/lib/watch.py", 'command = ("exec python3 -I -c "', 'command = ("python3 -I -c "',
                 "PublicOwnerAsks.test_failed_answer_runs_none_of_its_text", None),
                # The intent written only after the send.
                ("jarvis/scripts/lib/owner_asks.py", "        self.session.write(state)\n        return self.deliver(state, entry, retry=False)",
                 "        return self.deliver(state, entry, retry=False)",
                 "OwnerAsksContract.test_uncertain_delivery_settles_only_by_its_own_identity", "(action='reply')"),
                # A saved delivery judged again as a new request.
                ("jarvis/scripts/lib/owner_asks.py", "            return self.deliver(state, previous, retry=True)", "            pass",
                 "OwnerAsksContract.test_uncertain_delivery_settles_only_by_its_own_identity", "(action='reply')"),
                ("jarvis/scripts/lib/owner_asks.py", 'state["deltas"][key] = {"checking": True, "answer": answer}',
                 'state["deltas"][key] = {"answer": answer}',
                 "OwnerAsksContract.test_answer_checking_survives_later_and_ends_with_membership", None),
                ("jarvis/scripts/lib/owner_asks.py", "if result.returncode == 2 and CLOSED.match(result.stderr):", "if False:",
                 "PublicOwnerAsks.test_late_reply_reaches_a_closed_ask_and_an_unknown_ask_is_refused",
                 "(ask_state='unknown')"),
                ("jarvis/scripts/lib/owner_asks.py",
                 'for name in $(compgen -e); do case $name in (GIT_TRACE*) unset "$name" ;; esac; done\n    ', "",
                 "PublicOwnerAsks.test_each_registered_folder_answers_through_its_own_mailbox", "(folder='outside-git-traced')"),
                ("jarvis/scripts/lib/forward.py", 'reached is not None and reached in partial.split("\\n")', "False",
                 "PublicOwnerAsks.test_satellite_names_a_slow_main_apart_from_an_unreachable_one", "(main='reached')"),
                ("slack/scripts/lib/settings.py", 'exec "$reader" -I -c', 'exec "$reader" -c',
                 "PublicOwnerAsks.test_carried_presence_preserves_root_settings_and_permission", "(name='renew')"),
            ]
            for name, old, replacement, case, row in mutations:
                with self.subTest(case=case, mutant=replacement):
                    path = skills / name
                    original = path.read_text()
                    self.assertEqual(original.count(old), 1)
                    mutant = original.replace(old, replacement)
                    self.assertNotEqual(mutant, original)
                    path.write_text(mutant)
                    try:
                        env = dict(os.environ, JARVIS_TEST_SKILLS=str(skills))
                        result = subprocess.run([BASH, str(REPO / "skills/jarvis/tests/owner-asks.test.sh"), case],
                                                env=env, capture_output=True, text=True, timeout=300)
                    finally:
                        path.write_text(original)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("FAILED (failures=", result.stderr)
                    self.assertNotIn("ERROR:", result.stderr)
                    if row is not None:
                        self.assertIn(row, result.stderr)


class PublicOwnerAsks(MailWorld):
    def setUp(self):
        super().setUp()
        self.home = make_project(self.root / "main")
        for package in ("jarvis", "linear", "slack"):
            directory = self.home / ".agents/skills" / package
            directory.symlink_to(REPO / "skills" / package, target_is_directory=True)
        self.register(self.registry, self.home)
        self.env.update(XDG_STATE_HOME=str(self.root / "runtime"), REMOTE_CACHE=str(self.root / "account-cache"))
        self.env.pop("PYTHONPATH", None)

    def ssh(self, text):
        """The ssh client, whose destination side TEXT runs as another account:
        with that account's agent-runtime cache, REMOTE_CACHE, never the caller's."""
        destination = self.root / "ssh-destination"
        destination.write_text(text)
        destination.chmod(0o755)
        return self.executable("ssh", '#!/bin/sh\nexport AGENT_RUNTIME_CACHE="${REMOTE_CACHE:?}"\n'
                               'while [ "$1" = -o ]; do shift 2; done\n'
                               'exec ' + shlex.quote(str(destination)) + ' "$@"\n')

    @staticmethod
    def register(registry, *folders, state="ok", main=None):
        registry.write_text(listing(*(entry(folder, state, main=main) for folder in folders)))

    def elapse_window(self):
        """Ends the window of the main home's saved collection, as a console's
        next poll after it would find it, so each list here reads its sources
        again. It writes as Session.write does, and only a change."""
        with patch.dict(os.environ, {"XDG_STATE_HOME": self.env["XDG_STATE_HOME"]}):
            path = Session(str(self.home), env=self.env).path.with_name("owner-asks.json")
        if path.exists():
            state = json.loads(path.read_text())
            collections = [state[name] for name in ("collection", "partialCollection") if name in state]
            if any(collection["at"] != 0 for collection in collections):
                for collection in collections:
                    collection["at"] = 0
                path.write_text(json.dumps(state, separators=(",", ":")) + "\n")

    def run_cli(self, action="list", home=None, payload=None, *args, view="active", skills=None):
        script = (skills / "jarvis/scripts" if skills else LIB.parent) / "jarvis-session"
        command = [BASH, script, "owner-asks", action, "--home", home or self.home, *args]
        if action == "list":
            command += ["--view", view]
            self.elapse_window()
        result = subprocess.run(list(map(str, command)), env=self.env, text=True, input=payload,
                                capture_output=True, cwd=self.home, timeout=20)
        output = result.stdout
        if action == "render" and result.returncode == 0:
            self.assertTrue(output.startswith(owner_asks.RENDER_HEADER), result.stderr + output)
            output = output.removeprefix(owner_asks.RENDER_HEADER)
        return result, json.loads(output)

    def test_canonical_empty_absence_and_unreadable_source(self):
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual((page["activeCount"], page["snoozedCount"], page["rows"], page["complete"]), (0, 0, [], True))
        prefix = "jarvis-session: owner-asks-read-timing="
        timing, = [json.loads(line.removeprefix(prefix)) for line in result.stderr.splitlines() if line.startswith(prefix)]
        mailbox, = timing["mailboxes"]
        self.assertEqual((mailbox["destination"], mailbox["root"], mailbox["exit_status"]), ("local", str(self.home), 0))
        self.assertLessEqual(mailbox["start_received_s"], mailbox["output_received_s"])
        self.assertGreaterEqual(mailbox["seconds"], 0)
        result, document = self.run_cli("render")
        self.assertEqual((result.returncode, document["revision"], document["rows"]), (0, page["revision"], []))
        help_result = self.command([BASH, LIB.parent / "jarvis-session", "owner-asks", "render", "--help"], self.home)
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        self.assertIn("--home HOME", help_result.stdout)
        self.executable("kendex", "#!/bin/sh\nprintf 'kendex: registry=unreadable\\n' >&2\nexit 1\n")
        result, error = self.run_cli()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(error["kind"], "unavailable")
        self.assertNotIn("activeCount", error)
        record, timing = failure_records(result.stderr)
        self.assertEqual(record["key"], ["project-list", "refusal", "registry"])
        self.assertEqual(record["destination"], "local")
        self.assertIn("read_timing", timing)
        result, unavailable = self.run_cli("render")
        self.assertEqual((result.returncode, unavailable), (1, error), result.stderr)

    def test_public_list_refuses_a_malformed_cursor(self):
        result, response = self.run_cli("list", None, None, "--cursor", "!")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(response, {"v": 1, "kind": "unavailable", "reason": "stale-cursor",
                                    "cause": "The page cursor is stale or invalid; refresh from the first page."})

    def test_mailbox_compaction_keeps_open_owner_questions_across_roots(self):
        origin, _ = self.remote_origin("compacted")
        self.env["ORCH_ARCHIVE_ROOT"] = str(self.root / "archive")
        self.executable("date", '#!/bin/sh\n'
                        'if [ "$*" = "-u +%s" ] && [ -n "${MAIL_FIXTURE_EPOCH:-}" ]; then\n'
                        '  echo "$MAIL_FIXTURE_EPOCH"\n'
                        'else exec ' + shlex.quote(shutil.which("date")) + ' "$@"; fi\n')
        with patch.dict(self.env, {"MAIL_FIXTURE_EPOCH": "946684800"}):
            expired = self.mail(origin, "notice", "Expired notice", "--to", "owner")
            retained = self.mail(origin, "ask", "Old open question?", "--to", "owner", "--options", "yes,no", "--reserved")
        self.mail(self.home, "ask", "Home question?", "--to", "owner", "--options", "yes,no", "--reserved")
        self.assertIn(expired, [row["id"] for row in self.box(origin, "to-overseer")])

        def read():
            result, page = self.run_cli()
            self.assertEqual(result.returncode, 0, result.stderr)
            prefix = "jarvis-session: owner-asks-read-timing="
            timing, = [json.loads(line.removeprefix(prefix)) for line in result.stderr.splitlines() if line.startswith(prefix)]
            self.assertCountEqual([(row["destination"], row["root"], row["exit_status"]) for row in timing["mailboxes"]],
                                  [("local", str(self.home), 0), ("ssh:fixture", str(origin), 0)])
            return [(row["id"], row["what"], row["state"], row["askedAt"]) for row in page["rows"]]

        before = read()
        self.assertCountEqual([(what, state) for _, what, state, _ in before],
                              [("Old open question?", "open"), ("Home question?", "open")])
        compacted = self.command([LANE_MAIL, "compact", "--item", "overseer", "--root", origin], origin)
        self.assertEqual(compacted.returncode, 0, compacted.stderr)
        remaining = [row["id"] for row in self.box(origin, "to-overseer")]
        self.assertNotIn(expired, remaining)
        self.assertIn(retained, remaining)
        self.assertCountEqual(read(), before)

    def test_unread_mailbox_keeps_the_open_reserved_ask_in_a_readable_mailbox(self):
        origin = make_project(self.root / "origin")
        unread = make_project(self.root / "unread", overseer=False)
        self.register(self.registry, self.home, unread, origin)
        question = "Approve the archive?"
        self.mail(origin, "ask", question, "--to", "owner", "--options", "yes,no", "--reserved")
        (unread / "tmp/lane-mail/overseer/to-overseer.jsonl").mkdir(parents=True)

        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual((page["activeCount"], [row["what"] for row in page["rows"]]), (1, [question]))

    def test_partial_page_preserves_near_limit_reserved_asks(self):
        unread = make_project(self.root / "unread", overseer=False)
        (unread / "tmp/lane-mail/overseer/to-overseer.jsonl").mkdir(parents=True)
        for length, expects_overflow, linked in ((15450, True, False), (15481, False, False), (15481, False, True)):
            with self.subTest(length=length, linked=linked):
                self.register(self.registry, self.home)
                question = ("y" if linked else "x") * length
                ask = self.mail(self.home, "ask", question, "--to", "owner", "--options", "yes,no", "--reserved")
                expected_links = []
                if linked:
                    issue_url = self.project_owner_ask(self.home, ask)
                    expected_links = [{"kind": "linear", "label": "Owner Task issue", "url": issue_url}]

                def check_question(page):
                    row, = page["rows"]
                    if linked:
                        self.assertEqual(row["links"], expected_links)
                        self.assertTrue(row["what"].endswith("…") and question.startswith(row["what"][:-1]))
                        self.assertEqual(row["summary"], row["what"])
                        self.assertEqual(row["title"], question[:254] + "…")
                        original = next(entry for entry in self.box(self.home, "to-overseer") if entry["id"] == ask)
                        self.assertEqual(original["text"], question)
                    else:
                        self.assertNotIn("links", row)
                        self.assertEqual(row["what"], question)
                    return row

                result, complete = self.run_cli()
                self.assertEqual((result.returncode, complete.get("activeCount")), (0, 1), result.stderr)
                original_row = check_question(complete)
                self.register(self.registry, self.home, unread)
                try:
                    result, page = self.run_cli()
                    self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                    row = check_question(page)
                    self.assertEqual(row["id"], original_row["id"])
                    self.assertLessEqual(len(result.stdout.encode()), 16 * 1024)
                    if expects_overflow:
                        self.assertEqual(page["unread"], ["1 more unread sources"])
                    else:
                        self.assertNotIn("unread", page)
                    self.assertNotIn("unreadPlaces", page)
                    result, document = self.run_cli("render")
                    self.assertEqual((result.returncode, document.get("activeCount")), (0, 1), result.stderr)
                    self.assertTrue(document["unread"])
                    rendered, = document["rows"]
                    if linked:
                        self.assertEqual(rendered["links"], expected_links)
                        self.assertEqual(rendered["summary"], row["summary"])
                        self.assertEqual(rendered["question"], row["title"])
                    else:
                        self.assertNotIn("links", rendered)
                    # An answer leaves the near-limit row on the list: the
                    # page has no room for its copy of the owner's words.
                    result, receipt = self.act_cli("reply", row, "near-limit-" + str(length) + str(linked), text="Yes, ship the second option.")
                    self.assertEqual((result.returncode, receipt.get("state")), (0, "checking"), result.stderr + result.stdout)
                    result, page = self.run_cli()
                    self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                    checking = check_question(page)
                    self.assertEqual((checking["id"], checking["state"], "answer" in checking), (row["id"], "checking", False))
                    self.assertLessEqual(len(result.stdout.encode()), 16 * 1024)
                    result, document = self.run_cli("render")
                    self.assertEqual((result.returncode, document.get("activeCount")), (0, 1), result.stderr + result.stdout)
                finally:
                    self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", ask], self.home).check_returncode()

    def test_unlinked_recommended_question_keeps_full_text_at_prior_page_capacity(self):
        question = "x" * 15614
        self.mail(self.home, "ask", question, "--to", "owner", "--options", "a,b", "--recommend", "a", "--effect", "none")
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        row, = page["rows"]
        self.assertEqual((row["what"], row["link"]), (question, None))
        self.assertNotIn("summary", row)
        self.assertLessEqual(len(result.stdout.encode()), owner_asks.PAGE_BYTES)
        result, document = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr)
        rendered, = document["rows"]
        self.assertEqual(rendered["question"], question)
        self.assertEqual(rendered["summary"], "")

    def test_unlinked_task_preserves_full_action_at_prior_page_capacity(self):
        action = "x" * 15571
        evidence = "Evidence"
        expected = action + "\n\nRequired evidence: " + evidence
        self.mail(self.home, "ask", "Complete the task.", "--to", "owner", "--ask-type", "task",
                  "--do", action, "--evidence", evidence)
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertLessEqual(len(result.stdout.encode()), 16 * 1024)
        row, = page["rows"]
        self.assertEqual((row["askType"], row["what"], row["link"]), ("task", expected, None))
        self.assertNotIn("links", row)
        result, document = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr)
        rendered, = document["rows"]
        self.assertEqual((rendered["id"], rendered["question"], rendered["link"]), (row["id"], expected, None))
        self.assertNotIn("links", rendered)

    def test_console_and_slack_answers_each_land_once_in_the_answered_view(self):
        questions = {"console": "Ship the console build?", "slack": "Ship the Slack build?",
                     "ruling": "Ship the delegated build?"}
        asks = {channel: self.mail(self.home, "ask", question, "--to", "owner", "--options", "yes,no", "--reserved")
                for channel, question in questions.items()}
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        row, = [row for row in page["rows"] if row["what"] == questions["console"]]
        result, receipt = self.act_cli("reply", row, "console-answer", text="yes")
        self.assertEqual((result.returncode, receipt.get("kind")), (0, "accepted"), result.stderr + result.stdout)
        # The Slack relay lands a thread reply as the ask's answer, as the
        # owner's, under its channel:ts delivery identity.
        self.mail(self.home, "send", "no", "--re", asks["slack"], "--sender", "owner",
                  "--delivery-id", "C0ABC123:1793494770.000100")
        # A ruling Jarvis gives under delegated authority is not the owner's answer.
        self.mail(self.home, "send", "yes", "--re", asks["ruling"], "--sender", "jarvis")
        for ask in asks.values():
            self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", ask], self.home).check_returncode()
        expected = sorted([(questions["console"], "Jarvis", "yes", "console"), (questions["slack"], "Jarvis", "no", "slack")])
        for read in ("first", "again"):
            with self.subTest(read=read):
                result, page = self.run_cli(view="answered")
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertEqual(sorted((row["what"], row["askedBy"]["name"], row["answer"]["text"], row["answer"]["channel"])
                                        for row in page["rows"]), expected)
        result, page = self.run_cli()
        self.assertEqual((result.returncode, page.get("rows")), (0, []), result.stderr + result.stdout)

    def test_older_page_actions_borrow_only_the_unread_root(self):
        for move, expected in ((True, "accepted"), (False, "refused")):
            with self.subTest(move=move):
                origin, registry = self.remote_origin("origin-" + str(move))
                prior = make_project(self.root / ("prior-" + str(move)))
                self.register(registry, prior, origin)
                for root, question in ((prior, "Earlier question?"), (origin, "Recovered question?")):
                    self.mail(root, "ask", question, "--to", "owner", "--options", "yes,no", "--reserved")
                result, complete = self.run_cli()
                self.assertEqual((result.returncode, complete.get("activeCount")), (0, 2), result.stderr)
                row = next(row for row in complete["rows"] if row["what"] == "Recovered question?")
                roots = [origin]
                if move:
                    roots.insert(0, prior.rename(prior.with_name("moved")))
                self.register(registry, *roots)
                box = origin / "tmp/lane-mail/overseer/to-overseer.jsonl"
                saved = box.rename(box.with_suffix(".saved"))
                box.mkdir()
                result, partial = self.run_cli()
                self.assertEqual((result.returncode, partial.get("activeCount")), (0, int(move)), result.stderr)
                box.rmdir()
                saved.rename(box)
                result, receipt = self.act_cli("later", row, "older-" + str(move), until="2099-01-01T00:00:00Z")
                self.assertEqual((result.returncode, receipt.get("kind")), (0, expected), result.stderr + result.stdout)

    def test_partial_page_reports_every_refused_root_on_an_unread_destination(self):
        origin, registry = self.remote_origin("first-refusal")
        other = make_project(self.root / "second-refusal", overseer=False)
        self.register(registry, origin, other)
        for root in (origin, other):
            (root / "tmp/lane-mail/overseer/to-overseer.jsonl").mkdir(parents=True)
        result, page = self.run_cli("render")
        self.assertEqual((result.returncode, page.get("activeCount")), (0, 0), result.stderr)
        *records, timing = failure_records(result.stderr)
        self.assertEqual([record["root"] for record in records], list(map(str, (origin, other))))
        self.assertEqual(len(page["unread"]), 2)
        self.assertIn("read_timing", timing)
        with patch.dict(os.environ, {"XDG_STATE_HOME": self.env["XDG_STATE_HOME"]}):
            state = Session(str(self.home), env=self.env).path.with_name("owner-asks.json")
        self.assertNotIn('"read_timing"', state.read_text())
        retry, retried = self.run_cli("render")
        self.assertEqual((retry.returncode, retried["unread"]), (0, page["unread"]), retry.stderr)
        *retry_records, retry_timing = failure_records(retry.stderr)
        self.assertEqual(retry_records, records)
        self.assertIn("read_timing", retry_timing)
        (self.home / "tmp/lane-mail/overseer/to-overseer.jsonl").mkdir(parents=True)
        result, error = self.run_cli()
        self.assertEqual((result.returncode, error.get("kind")), (1, "unavailable"), result.stderr)
        *records, timing = failure_records(result.stderr)
        self.assertCountEqual([record["root"] for record in records], list(map(str, (self.home, origin, other))))
        self.assertIn("read_timing", timing)
        self.assertTrue(all("read_timing" not in root for root in records))

    def test_mailbox_warnings_fit_the_slack_stderr_capture_before_timing(self):
        self.remote_origin("unread")
        slack_lib = REPO / "skills/slack/scripts/lib"
        size = self.command([sys.executable, "-I", "-B", "-c", "import sys; sys.path.insert(0, sys.argv[1]); "
                             "from relay import COMMAND_OUTPUT_BYTES; print(COMMAND_OUTPUT_BYTES)", slack_lib], self.home)
        size.check_returncode()
        limit = int(size.stdout)
        roots = [f"/control/projects/repo-{number:03}" for number in range(109)]
        warning = {"key": ["mailbox/lane-mail", "timeout", "None"], "phase": "mailbox-read",
                   "destination": "ssh:fixture", "root": roots[0], "detail": ""}
        line_bytes = len((FAILURE_PREFIX + owner_asks.encoded(warning) + "\n").encode())
        row_size, remainder = divmod(limit - 1, len(roots))
        warning["detail"] = "x" * (row_size - line_bytes)
        expected = [dict(warning, root=root) for root in roots]
        expected[-1]["detail"] += "x" * remainder

        def destination(target, **_):
            unread = [(owner_asks.Unavailable("Mailbox read timed out", record), False) for record in expected] if target.host else []
            return [], unread

        args = argparse.Namespace(action="render", home=str(self.home))
        stderr = io.StringIO()
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH), clear=True), \
                patch.object(owner_asks.Sources, "destination", side_effect=destination), \
                redirect_stdout(io.StringIO()), redirect_stderr(stderr):
            self.assertEqual(owner_asks.main(args, Session, Refusal), 0)
        trace = stderr.getvalue().encode()
        self.assertGreater(len(trace), limit)
        # Slack retains the first limit bytes. The final JSON record may be partial.
        complete, _, _ = trace[:limit].rpartition(b"\n")
        self.assertEqual(failure_records(complete.decode()), expected)
        self.assertIn("read_timing", failure_records(stderr.getvalue())[-1])

    def test_mailbox_worker_duration_survives_buffered_ssh_stderr(self):
        origin, _ = self.remote_origin("buffered")
        self.mail(origin, "ask", "Read after a hold?", "--to", "owner", "--options", "yes,no", "--reserved")
        self.env.update(BUFFERED_ROOT=str(origin), BUFFERED_STDERR=str(self.root / "ssh.stderr"))
        self.ssh('#!' + BASH + '\n'
                 'if [ "$2" = "kendex project list --json" ]; then exec cat "$REMOTE_REGISTRY"; fi\n'
                 'status=0\n"$BASH" -c "$2" 2>"$BUFFERED_STDERR" || status=$?\n'
                 'cat "$BUFFERED_STDERR" >&2\nexit "$status"\n')
        self.executable("jq", '#!/bin/sh\n'
                        'if [ "$1 $2 $3" = "-cn --arg root" ] && [ "$4" = "$BUFFERED_ROOT" ] && [ "$5" = --rawfile ]; then\n'
                        '  sleep 0.5\nfi\nexec ' + shlex.quote(shutil.which("jq")) + ' "$@"\n')
        result, page = self.run_cli()
        self.assertEqual((result.returncode, [row["what"] for row in page["rows"]]), (0, ["Read after a hold?"]), result.stderr)
        prefix = "jarvis-session: owner-asks-read-timing="
        timing, = [json.loads(line.removeprefix(prefix)) for line in result.stderr.splitlines() if line.startswith(prefix)]
        mark, = [row for row in timing["mailboxes"] if row["root"] == str(origin)]
        self.assertGreaterEqual(mark["seconds"], 0.4)

    def test_deadline_preserves_complete_mailbox_frames(self):
        first, registry = self.remote_origin("first")
        held = make_project(self.root / "held")
        late = make_project(self.root / "late", overseer=False)
        finished = make_project(self.root / "finished %0A\n", overseer=False)
        self.register(registry, first, held, late, finished)
        self.mail(first, "ask", "Readable question?", "--to", "owner", "--options", "yes,no", "--reserved")
        self.mail(held, "ask", "Locked question?", "--to", "owner", "--options", "yes,no", "--reserved")
        self.executable("getconf", "#!/bin/sh\necho 4\n")
        # Stall the third worker. The fourth can finish its read, but its
        # frame waits behind the third in the ordered join.
        self.env.update(LATE_ROOT=str(late), JARVIS_OWNER_ASK_BUDGET="7")
        self.executable("jq", '#!/bin/sh\n'
                        'if [ "$1 $2 $3" = "-cn --arg root" ] && [ "$4" = "$LATE_ROOT" ] && [ "$5" = --rawfile ]; then\n'
                        '  exec sleep 9\nfi\nexec ' + shlex.quote(shutil.which("jq")) + ' "$@"\n')
        with self.held_mailbox(held):
            result, page = self.run_cli()
        self.assertEqual((result.returncode, [row["what"] for row in page.get("rows", [])]), (0, ["Readable question?"]),
                         result.stderr + result.stdout)
        *records, diagnostic = failure_records(result.stderr)
        self.assertEqual([(record["root"], record["key"][1:]) for record in records],
                         [(str(held), ["refusal", "lock-failed"]), (str(late), ["timeout", "None"]),
                          (str(finished), ["timeout", "None"])])
        timing = diagnostic["read_timing"]
        remote = {mark["root"]: mark for mark in timing["mailboxes"] if mark["destination"] == "ssh:fixture"}
        self.assertEqual(set(remote), set(map(str, (first, held, late, finished))))
        self.assertIn(("ssh:fixture", "resolve-mailbox-roots"), {(step["destination"], step["step"]) for step in timing["steps"]})
        self.assertEqual((remote[str(first)]["exit_status"], remote[str(finished)]["exit_status"]), (0, 0))
        self.assertIsNotNone(remote[str(first)]["output_received_s"])
        self.assertIsNone(remote[str(finished)]["output_received_s"])
        self.assertIsNone(remote[str(late)]["exit_status"])
        self.assertIsNone(remote[str(late)]["seconds"])

    def test_public_read_verbs_return_the_same_mailbox_deadline_response(self):
        attempts = self.root / "read-attempts"
        scratch = self.root / "tmp"
        scratch.mkdir()
        self.env.update(TMPDIR=str(scratch), MAILBOX_ROOT=str(self.home), READ_ATTEMPTS=str(attempts),
                        JARVIS_OWNER_ASK_BUDGET="3")
        # Stall the real mailbox reader's working-tree probe past the request budget.
        self.executable("git", '#!/bin/sh\n'
                        'if [ "$#" -eq 4 ] && [ "$1" = -C ] && [ "$2" = "$MAILBOX_ROOT" ] &&\n'
                        '   [ "$3" = rev-parse ] && [ "$4" = --is-inside-work-tree ]; then\n'
                        '  printf "read\\n" >> "$READ_ATTEMPTS"\n'
                        '  exec sleep 5\n'
                        'fi\n'
                        f'exec {shlex.quote(shutil.which("git"))} "$@"\n')
        listed, document = self.run_cli()
        rendered, response = self.run_cli("render")
        self.assertEqual(attempts.read_text().splitlines(), ["read", "read"])
        self.assertEqual(listed.returncode, 1, listed.stderr)
        self.assertEqual(document, {"v": 1, "kind": "unavailable",
                                   "cause": "The request reached its deadline during mailbox/lane-mail at local."})
        self.assertEqual((rendered.returncode, response), (listed.returncode, document),
                         rendered.stderr + rendered.stdout)

    def test_public_page_and_render_keep_choice_and_approval_reply_routes(self):
        draft = self.root / "draft.json"
        draft.write_text(json.dumps({"medium": "email", "recipient": "owner@example.test", "text": "Approved wording."}))
        cases = (
            ("Which archive should we use?", ("--options", "A,B", "--reserved"), "jarvis-ask",
             "Reply in the Slack thread with one of the offered options.", "A"),
            ("Send the approved draft?", ("--draft", draft), "fleet-approval",
             "Type yes in the Slack thread after the asker reads back the exact action.", "yes"),
        )
        relay = self.home / "tmp/slack"
        relay.mkdir(parents=True)
        channel, presenter = "C123", "slack:C123"
        (relay / "binding.json").write_text(json.dumps({
            "channel": channel, "channel_name": "owner", "bound_at": "1793498400.000000",
            "owners": ["owner@example.test"], "owner_ids": {"owner@example.test": "U001"},
        }))
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        posts, expected = [], {}
        for index, (question, flags, kind, status, answer) in enumerate(cases, start=1):
            ask = self.mail(self.home, "ask", question, "--to", "owner", *map(str, flags))
            self.direct_presentation(self.home, ask)
            stamp = f"1793498400.{index:06d}"
            url = f"https://workspace.slack.com/archives/{channel}/p{stamp.replace('.', '')}"
            self.command([mail, "present", "--item", "overseer", "--id", ask, "--presenter", presenter,
                          "--thread-url", url, "--thread-ts", stamp], self.home).check_returncode()
            posts.append({"t": "out", "id": ask, "kind": "ask", "state": "open", "at": "2026-11-01T02:00:00Z",
                          "thread": stamp, "presenter": presenter, "channel": channel, "permalink": url})
            expected[question] = (ask, kind, {"label": "Slack thread", "url": url}, status, answer)
        (relay / "journal.jsonl").write_text("".join(json.dumps(post) + "\n" for post in posts))

        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual({row["what"]: (row["kind"], row["link"], row["statusText"]) for row in page["rows"]},
                         {question: (kind, link, status) for question, (_, kind, link, status, _) in expected.items()})
        self.assertEqual(len({row["threadRef"] for row in page["rows"]}), 2)
        result, rendered = self.run_cli("render")
        self.assertEqual((result.returncode, rendered["revision"]), (0, page["revision"]), result.stderr)
        self.assertEqual({row["question"]: (row["link"], row["status"]) for row in rendered["rows"]},
                         {question: (link, status) for question, (_, _, link, status, _) in expected.items()})
        draft_ask = next(row for row in self.box(self.home, "to-overseer") if row.get("draft"))
        approval = next(row for row in rendered["rows"] if row["question"] == draft_ask["text"])
        self.assertEqual(approval["summary"], DRAFT_DEADLINE_READING.format(draft_ask["deadline"]))

        first_ask, _, first_link, _, _ = expected[cases[0][0]]
        args = ("--destination", "local", "--root", self.home, "--id", first_ask)
        result, receipt = self.run_cli("present", None, None, *args)
        self.assertEqual((result.returncode, receipt["delivery"], receipt["thread"]), (0, "confirmed", first_link["url"]), result.stderr)
        with (relay / "journal.jsonl").open("a") as journal:
            journal.write(json.dumps({"t": "resolved", "id": first_ask, "reason": "thread_not_found"}) + "\n")
        result, receipt = self.run_cli("present", None, None, *args)
        self.assertEqual((result.returncode, receipt["delivery"], receipt["thread"]), (0, "unconfirmed", None), result.stderr)
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)

        for index, (question, (ask, _, _, _, answer)) in enumerate(expected.items()):
            row = next(row for row in page["rows"] if row["what"] == question)
            result, receipt = self.act_cli("reply", row, f"mixed-page-{index}", text=answer)
            self.assertEqual((result.returncode, receipt["kind"]), (0, "accepted"), result.stderr)
            result, page = self.run_cli()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual([listed["state"] for listed in page["rows"] if listed["id"] == row["id"]], ["checking"])
            pending = self.command([mail, "pending", "--item", "overseer", "--to", "owner"], self.home)
            pending.check_returncode()
            self.assertIn(ask, {json.loads(line)["id"] for line in pending.stdout.splitlines()})
            self.command([mail, "resolve", "--item", "overseer", "--id", ask], self.home).check_returncode()
            result, page = self.run_cli()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(any(row["what"] == question for row in page["rows"]))
        self.assertEqual({row["re"]: row["text"] for row in self.box(self.home, "to-lane") if row["kind"] == "answer"},
                         {ask: answer for ask, _, _, _, answer in expected.values()})

    def test_public_reserved_choice_status_follows_the_reply(self):
        options_status = "Reply in the Slack thread with one of the offered options."
        cases = [
            ("Before any answer", None, False, "owner", options_status),
            ("Free-word Slack reply", "slack", False, "asker", "The asker is reviewing your answer."),
            ("Bare close after Slack reply", "slack", True, "owner", "Please say what you decided or did. " + options_status),
            ("Console reply alone", "console", False, "owner", options_status),
        ]
        channel, presenter = "C123", "slack:C123"
        started = int(time.time())
        relay = self.home / "tmp/slack"
        relay.mkdir(parents=True)
        (relay / "binding.json").write_text(json.dumps({
            "channel": channel, "channel_name": "owner", "bound_at": f"{started}.000000",
            "owners": ["owner@example.test"], "owner_ids": {"owner@example.test": "U001"},
        }))
        reply = "test it in a couple of hours"
        links, posts = {}, []
        for index, (question, source, closed, _, _) in enumerate(cases, start=1):
            ask = self.mail(self.home, "ask", question, "--to", "owner", "--options", "A,B", "--reserved")
            self.direct_presentation(self.home, ask)
            stamp = f"{started}.{index:06d}"
            url = f"https://workspace.slack.com/archives/{channel}/p{stamp.replace('.', '')}"
            self.command([LANE_MAIL, "present", "--item", "overseer", "--id", ask, "--presenter", presenter,
                          "--thread-url", url, "--thread-ts", stamp], self.home).check_returncode()
            links[question] = {"label": "Slack thread", "url": url}
            original, = [row for row in self.box(self.home, "to-overseer") if row["id"] == ask]
            posts.append({"t": "out", "id": ask, "kind": "ask", "state": "open", "at": original["at"],
                          "thread": stamp, "presenter": presenter, "channel": channel, "permalink": url})
            if source == "slack":
                sent = int(time.time())
                delivery = f"{channel}:{sent}.{index:06d}"
                answer_id = self.mail(self.home, "send", reply, "--re", ask, "--sender", "owner",
                                      "--delivery-id", delivery, "--presenter", presenter)
                answer, = [row for row in self.box(self.home, "to-lane") if row["id"] == answer_id]
                self.assertEqual((answer["sender"], answer["delivery_id"], answer["closes"], answer["text"]),
                                 ("owner", delivery, False, reply))
                if closed:
                    # lane-mail imports a bare Linear close as this clarification receipt.
                    closed_at = owner_asks.iso(sent + 1).replace("+00:00", "Z")
                    record = {"id": ask + "-close", "kind": "owner-clarification", "re": ask, "at": closed_at, "text": "",
                              "clarification": {"cause": "closed-without-answer", "at": closed_at, "restored": True,
                                                "delivery_id": "linear:bare-close"}}
                    with (self.home / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as stream:
                        stream.write(json.dumps(record) + "\n")
        (relay / "journal.jsonl").write_text("".join(json.dumps(post) + "\n" for post in posts))

        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        console, = [question for question, source, *_ in cases if source == "console"]
        row = next(row for row in page["rows"] if row["what"] == console)
        result, receipt = self.act_cli("reply", row, "console-reserved-choice", text=reply)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "accepted"), result.stderr + result.stdout)
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        listed = {row["what"]: row for row in page["rows"]}
        result, render = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        rendered = {row["question"]: row for row in render["rows"]}
        for question, _, _, waits_on, status in cases:
            with self.subTest(case=question):
                row, reading = listed[question], rendered[question]
                self.assertEqual((row["link"], reading["link"], reading["id"]), (links[question], links[question], row["id"]))
                self.assertEqual({"waitsOn": row["waitsOn"], "list": row["statusText"], "render": reading["status"]},
                                 {"waitsOn": waits_on, "list": status, "render": status})

    def test_render_matches_actual_linear_projection_and_deadline_semantics(self):
        draft = self.root / "approval.json"
        draft.write_text(json.dumps({"medium": "email", "recipient": "owner@example.test", "text": "Approved wording."}))
        decision = ["--options", "A,B", "--recommend", "A", "--effect", "none"]
        long_prefix = ("Review the plan and " * 12).rstrip()
        cases = [
            ("Read the monitor.", "Look at the display.\nReport its status.",
             ["--ask-type", "task", "--do", "Read the monitor.", "--evidence", "The display status.",
              "--source-ref", "fixture source"], False, False),
            ("Which archive?", "Which archive?\nBoth are available.", decision, True, False),
            ("Approve deletion?", "Approve deletion?", ["--options", "yes,no", "--reserved"], False, False),
            ("Reserved after sending?", "Reserved after sending?", decision, False, False),
            ("Send this draft?", "\nSend this draft?", ["--draft", draft, "--source-ref", "private source"], True, True),
            ("Remember this?", "Remember this?", ["--purpose", "memory", "--options", "memory-choice-a,memory-choice-b", "--reserved"], False, True),
            ("Remember the preferred plan?", "Remember the preferred plan?",
             ["--purpose", "memory", "--options", "memory-choice-a,memory-choice-b", "--recommend", "memory-choice-a",
              "--effect", "none", "--source-ref", "private source"], True, True),
            ("Choose the next plan.", "Which plan? Choose today.", [*decision, "--do", "Choose the next plan."], True, False),
            ("[KEN-1] asks for approval.",
             "**[\\[KEN-1\\]](https://linear.app/fixture/issue/KEN-1)** asks for approval.\nDetails follow.", decision, True, False),
            (long_prefix + "…", long_prefix + " internationalization details. Another sentence.", decision, True, False),
            ("Owner Task: Review the request in the originating conversation", " \n", ["--draft", draft], True, True),
        ]
        ids = [self.mail(self.home, "ask", text, "--to", "owner", *flags) for _, text, flags, _, _ in cases]
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        adapter = LIB.parents[2] / "linear/scripts/linear.sh"
        self.command([mail, "reserve", "--item", "overseer", "--id", ids[3]], self.home).check_returncode()
        for ask_id in ids:
            self.direct_presentation(self.home, ask_id)
        self.env.update(OWNER_ASK_FIXTURE=str(self.root / "projection.db"), LINEAR_API_KEY_OVERRIDE="fixture",
                        LINEAR_OWNER_ASK_TEAM="11111111-1111-4111-a111-111111111111",
                        LINEAR_OWNER_ASK_PROJECT="22222222-2222-4222-a222-222222222222",
                        OVERSEE_WATCH_TRACKER=str(adapter), ORCH_OWNER_EMAIL="owner@example.test",
                        LINEAR_APP_TOKEN="", LINEAR_CLIENT_ID="", LINEAR_CLIENT_SECRET="")
        fixture = REPO / "skills/linear/tests/lib/owner-ask-fixture.py"
        self.executable("curl", fixture.read_text())
        self.command([sys.executable, fixture, "init"], self.home).check_returncode()
        asks = {record["id"]: record for record in self.box(self.home, "to-overseer") if record["kind"] == "ask"}

        def pending():
            result = self.command([mail, "pending", "--item", "overseer", "--to", "owner"], self.home)
            result.check_returncode()
            return {row["id"]: row for row in map(json.loads, result.stdout.splitlines())}

        def project():
            result = self.command([mail, "owner-answers", "--item", "overseer"], self.home)
            self.assertEqual((result.returncode, result.stdout.splitlines()[-1]), (0, "owner-answers: read=read"), result.stderr)

        def stored_issue(binding):
            result = self.command([sys.executable, fixture, "issue", binding["issue_id"]], self.home)
            result.check_returncode()
            return json.loads(result.stdout)

        project()
        folded = pending()
        self.assertEqual((folded[ids[3]]["reserved"], folded[ids[3]]["recommend"]), (True, "A"))
        self.assertTrue(folded[ids[4]]["text"].startswith("\n"))
        self.assertFalse(folded[ids[-1]]["text"].strip())
        result, document = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr)
        rendered = {row["question"]: row for row in document["rows"]}
        self.assertEqual(set(rendered), {title for title, *_ in cases})
        for ask_id, (title, text, _, shows_deadline, private) in zip(ids, cases):
            with self.subTest(title=title):
                ask = folded[ask_id]
                binding = ask["projection"]["binding"]
                issue = stored_issue(binding)
                self.assertEqual(issue["title"], "Owner Task: Review the request in the originating conversation" if private else title)
                footer = f"`kendex-owner-ask: {binding['issue_id']}`"
                if ask.get("source_ref") and not private:
                    footer = "Source reference: " + ask["source_ref"] + "\n\n" + footer
                self.assertTrue(issue["description"].endswith("\n\n" + footer))
                body = issue["description"].removesuffix("\n\n" + footer)
                console = rendered[title]["summary"]
                for reading in (body, console):
                    self.assertEqual("Deadline:" in reading, shows_deadline)
                    if ask.get("draft"):
                        self.assertIn(DRAFT_DEADLINE_READING.format(ask["deadline"]), reading.splitlines())
                        self.assertNotIn("Recommendation:", reading)
                        self.assertNotIn("the recommended answer stands", reading)
                    elif shows_deadline:
                        self.assertIn(DEADLINE_READING.format(ask["deadline"]), reading.splitlines())
                        if not private:
                            self.assertIn("Recommendation: " + ask["recommend"], reading.splitlines())
                self.assertIn(text.strip(), console)
                if private:
                    for value in filter(None, (text.strip(), "Approved wording.", "private source", "owner@example.test")):
                        self.assertNotIn(value, issue["description"])
                    if ask.get("purpose") == "memory":
                        self.assertNotIn("Recommendation:", body)
                        self.assertNotIn("Options", body)
                        for option in ask["options"]:
                            self.assertNotIn(option, body)
                            self.assertIn(option, console)
                        if shows_deadline:
                            self.assertIn("Recommendation: " + ask["recommend"], console)
                else:
                    self.assertEqual(console, body)
                if ask.get("ask_type") == "task":
                    self.assertIn("Completion evidence: The display status.", body)

        # A bare close creates a clarification through the real mailbox import.
        # The existing issue description stays as published, while the current
        # reading omits the deadline that no longer permits a default.
        binding = folded[ids[1]]["projection"]["binding"]
        before = stored_issue(binding)["description"]
        self.command([sys.executable, fixture, "owner-bare-close", binding["issue_id"], folded[ids[1]]["at"]], self.home).check_returncode()
        project()
        clarified = pending()[ids[1]]
        self.assertEqual(clarified["clarification"]["cause"], "closed-without-answer")
        self.assertEqual(clarified["recommend"], "A")
        self.assertEqual(clarified["deadline"], asks[ids[1]]["deadline"])
        self.assertEqual(stored_issue(binding)["description"], before)
        self.elapse_window()
        result, document = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr)
        clarified_row = next(row for row in document["rows"] if row["question"] == "Which archive?")
        self.assertNotIn("Deadline:", clarified_row["summary"])
        self.assertTrue(clarified_row["status"])
        self.assertEqual({record["id"]: record for record in self.box(self.home, "to-overseer") if record["kind"] == "ask"}, asks)

    def test_render_lists_confirmed_thread_and_bound_issue_for_overseer_ask(self):
        origin, ask, presenter = self.owner_presentation(stable=True)
        issue_url = self.project_owner_ask(origin, ask, issue="fixture-overseer-issue",
                                           url="https://linear.app/fixture/issue/FIX-1", completed=True, state_type="completed",
                                           outcome_id="fixture-outcome", origin_identifier="HT-2788")
        issue = {"kind": "linear", "label": "Owner Task issue", "url": issue_url}
        decision = ("--to", "owner", "--options", "a,b", "--recommend", "a", "--effect", "none")
        only_issue = self.mail(self.home, "ask", "Issue only", *decision)
        only_issue_url = self.project_owner_ask(self.home, only_issue, issue="fixture-local-issue",
                                                url="https://linear.app/fixture/issue/FIX-2")
        only_thread = self.mail(self.home, "ask", "Thread only", *decision)
        self.direct_presentation(self.home, only_thread)
        both = self.mail(self.home, "ask", "Both unreserved", *decision)
        self.direct_presentation(self.home, both)
        both_issue_url = self.project_owner_ask(self.home, both, issue="fixture-both-issue",
                                                url="https://linear.app/fixture/issue/FIX-3")

        relay = self.home / "tmp/slack"
        relay.mkdir(parents=True)
        channel = "C123"
        (relay / "binding.json").write_text(json.dumps({
            "channel": channel, "channel_name": "owner", "bound_at": "1793498400.000000",
            "owners": ["owner@example.test"], "owner_ids": {"owner@example.test": "U001"},
        }))
        posts, links = [], []
        for index, (envelope, actor, kind) in enumerate(((presenter, presenter, "notice"),
                                                        (only_thread, "slack:C123", "ask"),
                                                        (both, "slack:C123", "ask")), start=1):
            stamp = f"1793498400.{index:06d}"
            url = f"https://workspace.slack.com/archives/{channel}/p{stamp.replace('.', '')}"
            self.command([LANE_MAIL, "present", "--item", "overseer", "--id", envelope, "--presenter", actor,
                          "--thread-url", url, "--thread-ts", stamp], self.home).check_returncode()
            posts.append({"t": "out", "id": envelope, "kind": kind, "state": "open", "at": "2026-11-01T02:00:00Z",
                          "thread": stamp, "presenter": actor, "channel": channel, "permalink": url})
            links.append({"kind": "slack", "label": "Slack thread", "url": url})
        (relay / "journal.jsonl").write_text("".join(json.dumps(post) + "\n" for post in posts))
        expected = {"Which option?": [links[0], issue], "Thread only": [links[1]],
                    "Issue only": [dict(issue, url=only_issue_url)],
                    "Both unreserved": [links[2], dict(issue, url=both_issue_url)]}
        result, rendered = self.run_cli("render")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual({row["question"]: row["links"] for row in rendered["rows"]}, expected)
        thread_ask = next(row for row in self.box(self.home, "to-overseer") if row["id"] == only_thread)
        thread_row = next(row for row in rendered["rows"] if row["question"] == thread_ask["text"])
        self.assertEqual(thread_row["summary"], DEADLINE_READING.format(thread_ask["deadline"]))
        legacy = {question: {k: v for k, v in items[0].items() if k != "kind"} for question, items in expected.items()}
        legacy["Both unreserved"] = {"label": "Owner Task issue", "url": both_issue_url}
        self.assertEqual({row["question"]: row["link"] for row in rendered["rows"]}, legacy)
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        row = next(row for row in page["rows"] if row.get("title") == "Which option?")
        result, receipt = self.act_cli("reply", row, "both-links", text="Use A")
        self.assertEqual((result.returncode, receipt["kind"]), (0, "accepted"), result.stderr)
        result, page = self.run_cli(view="answered")
        self.assertEqual(result.returncode, 0, result.stderr)
        answered, = page["rows"]
        self.assertEqual(answered["links"], expected["Which option?"])

    def test_complete_discovery_preserves_registration_outcomes(self):
        for state in ("folder-not-found", "not-a-folder", "unreadable"):
            with self.subTest(state=state):
                self.register(self.registry, self.home, state=state)
                result, error = self.run_cli()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(error["kind"], "unavailable")
                record, _ = failure_records(result.stderr)
                self.assertEqual(record["key"], ["project-list", "registration-unreadable", state])
                self.assertNotIn("activeCount", error)

    def tracker_api(self, comments):
        database = self.root / "tracker.json"
        database.write_text(json.dumps(comments))
        self.env.update(TRACKER_DATABASE=str(database), LINEAR_API_KEY_OVERRIDE="fixture", LINEAR_FORMAT="raw")
        self.executable("curl", "#!" + sys.executable + "\n" + TRACKER_API)
        return database

    @staticmethod
    def mirror(root, ask, comment):
        """The tracker-posted record lane-mail appends once owner_tracker_ask retains COMMENT: the ask's link."""
        path = root / "tmp/lane-mail/overseer/to-overseer.jsonl"
        # jq -c leaves U+2028/U+2029 raw inside its JSON lines: split at LF only.
        records = [json.loads(line) for line in path.read_text().split("\n") if line]
        envelope = next(record for record in records if record["id"] == ask)
        envelope["issue"] = "KEN-1"
        records.append({"id": ask + "-tracker", "kind": "tracker-posted", "at": envelope["at"],
                        "from": envelope["from"], "re": ask, "issue": "KEN-1", "tracker_label": "owner-waiting",
                        "tracker_comment": comment, "text": ""})
        path.write_text("".join(json.dumps(record) + "\n" for record in records))

    def test_each_registered_folder_answers_through_its_own_mailbox(self):
        self.tracker_api([request_comment("mirror", "Tracker copy")])
        # Folder names reach the reads exactly: a carriage return and a
        # trailing line feed are path bytes. Only a work tree holds a
        # mailbox: a folder outside any git repository, or git metadata with
        # no work tree, adds no asks. lane-mail itself refuses an ask there,
        # and so it does under a trailing line feed. A repository git cannot
        # read may hold asks, so it makes the list unavailable. Git's trace
        # output ahead of its die text leaves the outcome as it was.
        cases = [("outside-git", "plain", False, None), ("outside-git-traced", "plain", False, None),
                 ("git-metadata", "bare", False, None),
                 ("carriage\rreturn", "project", True, "carriage\\rreturn overseer"),
                 ("trailing\n", "project", False, None), ("dangling-gitfile", "dangling", None, None)]
        for name, kind, asked, shown in cases:
            with self.subTest(folder=name):
                folder = self.root / "registered" / name
                if kind == "project":
                    make_project(folder)
                else:
                    folder.mkdir(parents=True)
                if kind == "bare":
                    self.command(["git", "init", "-q", "--bare", folder], folder).check_returncode()
                if kind == "dangling":
                    (folder / ".git").write_text("gitdir: " + str(self.root / "gone") + "\n")
                expected = []
                if asked:
                    expected.append("Asked in " + name)
                    ask = self.mail(folder, "ask", expected[0], "--to", "owner", "--options", "a,b", "--reserved")
                    self.mirror(folder, ask, "mirror")
                    self.direct_presentation(folder, ask)
                self.register(self.registry, self.home, folder)
                traced = {"GIT_TRACE": "1", "GIT_TRACE2": "1"} if name.endswith("-traced") else {}
                with patch.dict(self.env, traced):
                    result, page = self.run_cli()
                if asked is None:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(page["kind"], "unavailable")
                    continue
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertNotIn("unread", page)
                self.assertEqual([row["what"] for row in page["rows"]], expected)
                # The name a page row shows escapes what it cannot carry.
                self.assertEqual([row["askedBy"]["name"] for row in page["rows"]],
                                 [shown] * len(expected))

    def test_checkout_supplies_data_never_code_or_settings(self):
        # The folder ends like a plain-row worktree note; the registry's
        # folder field names it exactly.
        local = make_project(self.root / "local ' source;$  (worktree)")
        self.register(self.registry, local)
        # lane-mail's jq -c leaves U+2028/U+2029 raw inside its JSON lines.
        what = "Local original second line next paragraph"
        ask = self.mail(local, "ask", what, "--to", "owner", "--options", "a,b", "--reserved")
        self.tracker_api([request_comment("mirror", "Tracker copy")])
        self.mirror(local, ask, "mirror")
        self.direct_presentation(local, ask)
        marker = self.root / "executed-local-checkout"
        planted = 'from pathlib import Path\nPath(' + repr(str(marker)) + ').touch()\nraise SystemExit(91)\n'
        for module in ("json", "base64"):
            (local / (module + ".py")).write_text(planted)
        pythonpath = local / "checkout-python"
        pythonpath.mkdir()
        for module in ("argparse", "verbs", "http"):
            (pythonpath / (module + ".py")).write_text(planted)
        cases = [
            ("cwd", {}),
            ("pythonpath", {"PYTHONPATH": "./checkout-python"}),
            ("invalid", {"LINEAR_API_KEY": "invalid", "ORCH_STATE_DIR": "/nonexistent"}),
        ]
        for name, values in cases:
            with self.subTest(setting=name):
                (local / "kendex.settings.toml").write_text(
                    "[env]\n" + "".join(key + "=" + json.dumps(value) + "\n" for key, value in values.items()))
                result, page = self.run_cli()
                self.assertFalse(marker.exists(), "local-source-checkout-executed: " + name)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                row, = page["rows"]
                self.assertEqual((row["what"], row["askedAt"]), (what, next(row["at"] for row in self.box(local, "to-overseer") if row["kind"] == "ask")))
                self.assertIsNone(row["link"])

    def test_remote_list_runs_caller_code_on_checkout_data(self):
        remote = make_project(self.root / "remote (owner)")
        self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                      "commit", "--allow-empty", "-m", "fixture"], remote).check_returncode()
        linked = self.root / "linked"
        self.command(["git", "worktree", "add", "-q", "-b", "linked", linked], remote).check_returncode()
        remote_registry = self.root / "remote-registry"
        log = self.root / "ssh.log"
        self.env.update(REMOTE_REGISTRY=str(remote_registry), SSH_LOG=str(log))
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        # The shim passes HOST and COMMAND to the destination, which logs each call.
        self.ssh('#!' + BASH + '\nset -euo pipefail\n[ "$#" = 2 ] && [ "$1" = fixture ] || exit 96\n' +
                        'printf "%s\\n" "${2:0:40}" >>"$SSH_LOG"\n' +
                        'if [ "$2" = "kendex project list --json" ]; then cat "$REMOTE_REGISTRY"; exit; fi\n' +
                        'exec ' + BASH + ' -c "$2"\n')
        ask = self.mail(remote, "ask", "Remote original", "--to", "owner", "--options", "a,b", "--reserved")
        self.tracker_api([request_comment("mirror", "Tracker copy")])
        self.mirror(remote, ask, "mirror")
        self.direct_presentation(remote, ask)
        # The host's transport cost is per destination: a worktree beside its
        # main checkout adds no call.
        calls = []
        for folders in ((remote,), (linked, remote)):
            self.register(remote_registry, *folders, main=remote if len(folders) > 1 else None)
            log.write_text("")
            result, page = self.run_cli()
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
            self.assertEqual(page["activeCount"], 1)
            calls.append(len(log.read_text().splitlines()))
        self.assertEqual(calls[0], calls[1])
        executed = self.root / "executed-checkout-code"
        marker = 'from pathlib import Path\nPath(' + repr(str(executed)) + ').touch()\nraise SystemExit(91)\n'
        for checkout_code in (False, True):
            with self.subTest(checkout_code=checkout_code):
                if checkout_code:
                    for module in ("base64", "json"):
                        (remote / (module + ".py")).write_text(marker)
                    for package, entry in (("jarvis", "lib/jarvis-env.sh"), ("mailbox", "lane-mail"),
                                           ("mailbox", "lib/common-root.sh"), ("linear", "linear.sh")):
                        scripts = remote / ".agents/skills" / package / "scripts"
                        if scripts.is_symlink():
                            scripts.unlink()
                        path = scripts / entry
                        path.parent.mkdir(parents=True, exist_ok=True)
                        path.write_text('#!' + BASH + '\ntouch "' + str(executed) + '"\nexit 91\n')
                        path.chmod(0o755)
                    pythonpath = remote / "checkout-python"
                    pythonpath.mkdir()
                    for module in ("argparse", "verbs"):
                        (pythonpath / (module + ".py")).write_text(marker)
                    (remote / "kendex.settings.toml").write_text('[env]\nPYTHONPATH="./checkout-python"\n')
                result, page = self.run_cli()
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertFalse(executed.exists(), "checkout-code-executed")
                self.assertEqual([(row["what"], row["link"]) for row in page["rows"]], [("Remote original", None)], result.stderr)

    # The shim passes HOST and COMMAND, with COMMAND parsed by
    # the host's login shell LOGIN_SHELL. fish's language docs, § Quotes: in
    # single quotes only \' and \\ are escapes; in double quotes only \", \$,
    # \\ and a backslash-newline; fish 3.7.0 reads 'a\\b' as a\b where sh
    # keeps both backslashes. Syntax the model leaves out exits 98, so the
    # model never reads a command differently from fish unseen.
    LOGIN_SSH = r'''
import os, sys

def fish_words(text):
    words, word, quote, started, i = [], "", None, False, 0
    while i < len(text):
        c = text[i]
        escapes = {"'": "\\'", '"': '\\"$'}.get(quote, "")
        if quote is None and c in " \t\n":
            if started:
                words.append(word)
            word, started = "", False
        elif quote is None and c in "'\"":
            quote, started = c, True
        elif quote is None and (c.isalnum() or c in "-_./,:=@%+"):
            word, started = word + c, True
        elif quote is not None and c == quote:
            quote = None
        elif quote is not None and c == "\\" and i + 1 < len(text) and text[i + 1] in escapes:
            word, i = word + text[i + 1], i + 1
        elif quote == '"' and (c == "$" or text[i:i + 2] == "\\\n"):
            sys.exit(98)
        elif quote is not None:
            word += c
        else:
            sys.exit(98)
        i += 1
    if quote is not None:
        sys.exit(98)
    return words + [word] if started else words

if len(sys.argv) != 3 or sys.argv[1] != "fixture":
    sys.exit(96)
command = sys.argv[2]
if command == "kendex project list --json":
    with open(os.environ["REMOTE_REGISTRY"]) as registry:
        sys.stdout.write(registry.read())
    sys.exit()
argv = ["sh", "-c", command] if os.environ["LOGIN_SHELL"] == "sh" else fish_words(command)
os.execvp(argv[0], argv)
'''

    def test_remote_read_answers_alike_under_each_login_shell(self):
        remote = make_project(self.root / "remote")
        remote_registry = self.root / "remote-registry"
        self.register(remote_registry, remote)
        self.env.update(REMOTE_REGISTRY=str(remote_registry))
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh("#!" + sys.executable + "\n" + self.LOGIN_SSH)
        ask = self.mail(remote, "ask", "Remote original", "--to", "owner", "--options", "a,b", "--reserved")
        self.direct_presentation(remote, ask)
        self.tracker_api([])
        rows = {}
        for login in ("sh", "fish"):
            with self.subTest(login=login):
                self.env["LOGIN_SHELL"] = login
                result, page = self.run_cli()
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                rows[login] = page["rows"]
                self.assertEqual([row["what"] for row in rows[login]], ["Remote original"])
                self.assertEqual(rows[login], rows["sh"])

    @contextmanager
    def held_mailbox(self, root):
        path = root / "tmp/lane-mail/overseer/to-overseer.jsonl"
        if shutil.which("flock", path=self.env["PATH"]):
            import fcntl
            with path.open("rb") as locked:
                fcntl.flock(locked, fcntl.LOCK_EX | fcntl.LOCK_NB)
                yield
        else:
            mutex = Path(str(path) + ".d")
            mutex.mkdir()
            try:
                yield
            finally:
                mutex.rmdir()

    def test_local_read_preserves_the_refusal_margin_with_a_process_local_clock(self):
        self.mail(self.home, "ask", "Local ask", "--to", "owner", "--options", "a,b", "--reserved")
        target = owner_asks.watch.Destination("local", None, None)
        env = dict(self.env, JARVIS_BASH=BASH)
        host_clock = getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC)
        with self.held_mailbox(self.home), patch.dict(os.environ, env, clear=True), \
                patch.object(owner_asks, "time", wraps=time) as clock:
            session = Session(str(self.home), env=env)
            # Move only the request clock's origin, not the mailbox's clock or timeout.
            clock.monotonic.side_effect = lambda: time.clock_gettime_ns(host_clock) / 1_000_000_000 + 60
            session.deadline = clock.monotonic() + 3
            with self.assertRaises(owner_asks.Unavailable) as refusal:
                owner_asks.Sources(session, {}).mailboxes(target, [str(self.home)])
        self.assertEqual(refusal.exception.diagnostic["key"], ["mailbox/lane-mail", "refusal", "lock-failed"])

    def test_mailbox_read_names_a_typed_lock_refusal_after_trace_output(self):
        self.mail(self.home, "ask", "Local original", "--to", "owner", "--options", "a,b", "--reserved")
        remote = make_project(self.root / "remote")
        registry = self.root / "remote-registry"
        self.register(registry, remote)
        self.mail(remote, "ask", "Remote original", "--to", "owner", "--options", "a,b", "--reserved")
        self.env.update(REMOTE_REGISTRY=str(registry), GIT_TRACE="1", LOGIN_SHELL="sh", JARVIS_OWNER_ASK_BUDGET="4")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh("#!" + sys.executable + "\n" + self.LOGIN_SSH.replace(
            "os.execvp(argv[0], argv)", 'print("SSH startup warning", file=sys.stderr, flush=True)\nos.execvp(argv[0], argv)'))
        with self.held_mailbox(remote):
            result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((page["activeCount"], [row["what"] for row in page["rows"]]), (1, ["Local original"]))
        record = json.loads(next(line.split("=", 1)[1] for line in result.stderr.splitlines()
                                 if line.startswith("jarvis-session: owner-asks-failure=")))
        self.assertEqual(record["key"], ["mailbox/lane-mail", "refusal", "lock-failed"])
        self.assertEqual(record["phase"], "mailbox-lock-wait")
        self.assertEqual(record["destination"], "ssh:fixture")
        self.assertIn("SSH startup warning", record["detail"])
        self.assertIn("trace: built-in: git", record["detail"])
        self.assertNotIn("owner-asks: phase=", record["detail"])

    def test_delivery_traces_expiry_of_a_held_mailbox_lock(self):
        origin, _, notice = self.owner_presentation(stable=True)
        reply = self.queue_notice_reply(notice, 2)
        with self.held_mailbox(origin), patch.dict(self.env, {"JARVIS_OWNER_ASK_BUDGET": "7"}):
            result, deliveries = self.run_cli("deliver")
        self.assertEqual((result.returncode, deliveries["delivered"], [row["id"] for row in deliveries["undelivered"]]),
                         (1, [], [notice]), result.stderr)
        failure, = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                    if line.startswith("jarvis-session: owner-asks-failure=")]
        self.assertEqual(failure["key"], ["mailbox/lane-mail", "refusal", "lock-failed"])
        self.assertEqual(failure["phase"], "mailbox-lock-wait")
        trace, = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                  if line.startswith("jarvis-session: owner-asks-timeout=")]
        self.assertLess(trace["duration_s"], trace["deadline_s"])
        read, = [row for row in trace["steps"] if row["step"] == "read-mailboxes"]
        self.assertEqual((read["destination"], read["deadline_s"]), ("local", trace["origin_deadline_s"]))

        result, deliveries = self.run_cli("deliver")
        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                         (0, [reply], []), result.stderr)

    def test_delivery_distinguishes_directory_mutex_contention_from_creation_error(self):
        origin, _, notice = self.owner_presentation(stable=True)
        reply = self.queue_notice_reply(notice, 2)
        mailbox = origin / "tmp/lane-mail/overseer"
        mutex = mailbox / "to-overseer.jsonl.d"
        startup = self.root / "no-flock.sh"
        startup.write_text('command() {\n'
                           '  if [ "$#" -eq 2 ] && [ "$1:$2" = -v:flock ]; then return 1; fi\n'
                           '  builtin command "$@"\n'
                           '}\n')
        prefix = "jarvis-session: owner-asks-timeout="

        def refused_delivery():
            result, deliveries = self.run_cli("deliver")
            self.assertEqual((result.returncode, deliveries["delivered"], [row["id"] for row in deliveries["undelivered"]]),
                             (1, [], [notice]), result.stderr)
            failure, = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                        if line.startswith("jarvis-session: owner-asks-failure=")]
            self.assertEqual(failure["key"], ["mailbox/lane-mail", "refusal", "lock-failed"])
            return result.stderr, failure

        with patch.dict(self.env, {"BASH_ENV": str(startup), "JARVIS_OWNER_ASK_BUDGET": "7"}):
            with self.subTest(lock="creation-error"):
                mode = mailbox.stat().st_mode & 0o777
                mailbox.chmod(0o555)
                try:
                    # Root can bypass the permission check. A file at the
                    # mutex path is also a real creation error on that host.
                    writable = os.access(mailbox, os.W_OK)
                    if writable:
                        mutex.touch()
                    stderr, failure = refused_delivery()
                    cause = errno.EEXIST if writable else errno.EACCES
                    self.assertIn(f"[Errno {cause}]", failure["detail"])
                    self.assertNotIn(prefix, stderr)
                finally:
                    mailbox.chmod(mode)
                    if mutex.is_file():
                        mutex.unlink()
            with self.subTest(lock="held-directory"):
                mutex.mkdir()
                try:
                    stderr, _ = refused_delivery()
                    self.assertIn(prefix, stderr)
                finally:
                    mutex.rmdir()

            result, deliveries = self.run_cli("deliver")
            self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                             (0, [reply], []), result.stderr)
            self.assertNotIn(prefix, result.stderr)

    def test_slow_destination_keeps_list_render_and_healthy_action(self):
        local = self.mail(self.home, "ask", "Local question", "--to", "owner", "--options", "a,b", "--reserved")
        remote, _ = self.remote_origin("remote")
        self.mail(remote, "ask", "Remote question", "--to", "owner", "--options", "a,b", "--reserved")
        result, full = self.run_cli()
        self.assertEqual((result.returncode, full["activeCount"]), (0, 2), result.stderr)
        remote_row, = [row for row in full["rows"] if row["what"] == "Remote question"]
        result, receipt = self.act_cli("later", remote_row, "remote-later", until=owner_asks.iso(time.time() + 3600))
        self.assertEqual((result.returncode, receipt.get("state")), (0, "snoozed"), result.stderr)

        ssh = (self.bin / "ssh").read_text()
        self.executable("ssh", '#!/bin/sh\nwhile [ "$1" = -o ]; do shift 2; done\n'
                        '[ "$2" = "kendex project list --json" ] || exit 96\nexec sleep 30\n')
        with patch.dict(self.env, {"JARVIS_OWNER_ASK_BUDGET": "4"}):
            for action, field in (("list", "what"), ("render", "question")):
                with self.subTest(action=action):
                    self.elapse_window()
                    result, page = self.run_cli(action)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual((page["activeCount"], page["snoozedCount"], [row[field] for row in page["rows"]]),
                                     (1, 0, ["Local question"]))
                    record, _ = failure_records(result.stderr)
                    self.assertEqual((record["destination"], record["key"][:2]), ("ssh:fixture", ["project-list", "timeout"]))
                    if action == "list":
                        row, = page["rows"]
            result, receipt = self.act_cli("done", row, "local-done")
            self.assertEqual((result.returncode, receipt.get("state")), (0, "checking"), result.stderr)
            answer, = [entry for entry in self.box(self.home, "to-lane") if entry["kind"] == "answer"]
            self.assertEqual(answer["re"], local)
        self.executable("ssh", ssh)
        result, recovered = self.run_cli(view="snoozed")
        self.assertEqual((result.returncode, [row["id"] for row in recovered["rows"]]), (0, [remote_row["id"]]), result.stderr)

    def test_recovered_route_uses_exact_destination_and_the_latest_readable_rows(self):
        local = self.mail(self.home, "ask", "Local question", "--to", "owner", "--options", "a,b", "--reserved")
        remote, _ = self.remote_origin("remote")
        ask = self.mail(remote, "ask", "Remote question", "--to", "owner", "--options", "a,b", "--reserved")
        ssh = (self.bin / "ssh").read_text()
        kendex = (self.bin / "kendex").read_text()
        for closed, expected in ((False, "accepted"), (True, "refused")):
            with self.subTest(closed=closed):
                self.executable("kendex", kendex)
                result, full = self.run_cli()
                self.assertEqual(result.returncode, 0, result.stderr)
                remote_row, = [row for row in full["rows"] if row["what"] == "Remote question"]
                if closed:
                    self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", local], self.home).check_returncode()
                self.executable("ssh", "#!/bin/sh\nexit 255\n")
                with patch.dict(self.env, {"FIXTURE_TOKEN": "fixture"}):
                    result, partial = self.run_cli()
                self.assertEqual((result.returncode, partial["activeCount"]), (0, int(not closed)), result.stderr)
                self.assertIn('"destination":"ssh:[redacted]"', result.stderr)
                self.executable("ssh", ssh)
                self.executable("kendex", "#!/bin/sh\nexit 1\n")
                result, receipt = self.act_cli("reply", remote_row, f"recovered-{closed}", text="Choose a.")
                self.assertEqual((result.returncode, receipt.get("kind")), (0, expected), result.stderr)
        answer, = [row for row in self.box(remote, "to-lane") if row["kind"] == "answer"]
        self.assertEqual(answer["re"], ask)

    def test_plain_ssh_marks_package_start_before_bash_initializes(self):
        startup = self.root / "bash-env"
        startup.write_text("exit 87\n")
        self.ssh("#!" + sys.executable + "\n" + self.LOGIN_SSH)
        run = subprocess.run
        target = owner_asks.watch.Destination("ssh:fixture", "fixture", None)

        def expire(argv, **kwargs):
            result = run(argv, **kwargs)
            self.assertEqual(result.returncode, 87)
            raise subprocess.TimeoutExpired(argv, kwargs["timeout"])

        for login in ("sh", "fish"):
            with self.subTest(login=login), patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH,
                                                                       BASH_ENV=str(startup), LOGIN_SHELL=login), clear=True):
                reader = owner_asks.Sources(Session(str(self.home)), {})
                with patch.object(owner_asks.subprocess, "run", side_effect=expire), self.assertRaises(owner_asks.Unavailable) as raised:
                    reader.mailboxes(target, [str(self.home)])
                self.assertEqual(raised.exception.diagnostic["phase"], "package-start")

    def test_control_ssh_stops_when_the_account_home_is_unreadable(self):
        self.ssh("#!/bin/sh\nexec sh -c \"$2\"\n")
        # The sudo shim preserves the -c payload. Skip the machine's login
        # profile so only the test account's deliberately absent HOME matters.
        self.executable("sudo", '#!/bin/sh\nshift 5\nHOME="$MISSING_HOME" exec "$1" -c "$4"\n')
        target = owner_asks.watch.Destination("ssh:fixture", "fixture", "overseer")
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH, MISSING_HOME=str(self.root / "absent")), clear=True):
            reader = owner_asks.Sources(Session(str(self.home)), {})
            with self.assertRaises(owner_asks.Unavailable) as raised:
                reader.mailboxes(target, [str(self.home)])
        self.assertEqual(raised.exception.diagnostic["key"], ["mailbox/lane-mail", "exit", "1"])

    def test_mailbox_frames_keep_owner_evidence_without_outward_bodies(self):
        active = self.mail(self.home, "ask", "Question still open", "--to", "owner", "--options", "a,b", "--reserved")
        closed = self.mail(self.home, "ask", "Question already resolved", "--to", "owner", "--options", "a,b", "--reserved")
        self.mirror(self.home, closed, "closed-mirror")
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        self.command([BASH, mail, "resolve", "--item", "overseer", "--id", closed], self.home).check_returncode()
        self.mail(self.home, "notice", "Unrelated outward body", "--to", "owner")
        full = self.command([BASH, mail, "events", "--item", "overseer", "--box", "to-overseer"], self.home)
        full.check_returncode()
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH), clear=True):
            reader = owner_asks.Sources(Session(str(self.home)), {})
            record, = reader.mailboxes(owner_asks.watch.Destination("local", None, None), [str(self.home)])
        self.assertEqual([(ask["id"], ask["text"]) for ask in map(json.loads, record["pending"].splitlines())],
                         [(active, "Question still open")])
        outward = record["outward"]
        self.assertEqual(outward["header"], full.stdout.partition("\n")[0])
        self.assertEqual([ask["id"] for ask in outward["rows"]], [active, closed])
        self.assertTrue(all("text" not in ask for ask in outward["rows"]))

    def test_mailbox_reads_leave_their_stdin_unread(self):
        # A host read runs them with bash -s's script stream as stdin, where
        # a read would take the bytes after their own command.
        ask = self.mail(self.home, "ask", "Question", "--to", "owner", "--options", "a,b", "--reserved")
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        request = self.root / "request"
        request.write_text("answers\n\n\n\n\n")
        reads = [("pending", ["--to", "owner"]), ("events", ["--box", "to-overseer"]),
                 ("owner-evidence", ["--file", str(request)])]
        for verb, options in reads:
            with self.subTest(verb=verb):
                read, write = os.pipe()
                os.write(write, b"stream\n")
                os.close(write)
                with os.fdopen(read, "rb") as stream:
                    result = subprocess.run([BASH, str(mail), verb, "--item", "overseer", "--root", str(self.home), *options],
                                            stdin=stream, cwd=self.home, env=self.env, capture_output=True, text=True, timeout=60)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(ask, result.stdout)
                    self.assertEqual(stream.read(), b"stream\n")

    def saved_mailbox_frames(self, history, *, roots=None, deadline=None):
        clock = getattr(time, "CLOCK_UPTIME_RAW", time.CLOCK_MONOTONIC)
        if deadline is None:
            deadline = time.clock_gettime_ns(clock) + 7_000_000_000
        script = ("read_answers=true\npartial=true\ncollection_timing=true\n"
                  + owner_asks.Sources.event_cursors(history, None) + owner_asks.MAILBOX_READS)
        result = self.command([BASH, "-c", script, "owner-asks", LANE_MAIL, deadline, "absolute",
                               *(roots or [self.home])], self.home)
        self.assertEqual(result.returncode, 0, result.stderr)
        return {row["root"]: row for row in map(json.loads, result.stdout.splitlines()) if "root" in row}

    def test_saved_mailbox_read_resolves_relative_tmpdir_before_changing_checkout(self):
        origin = make_project(self.root / "origin")
        ask = self.mail(origin, "ask", "Question", "--to", "owner", "--options", "a,b", "--reserved")
        # GNU mktemp returns a relative name when the reader starts with TMPDIR=tmp.
        with patch.dict(self.env, {"TMPDIR": "tmp"}):
            frame = self.saved_mailbox_frames({}, roots=[origin])[str(origin)]
        self.assertNotIn("failure", frame)
        pending, = map(json.loads, frame["pending"].splitlines())
        self.assertEqual(pending["id"], ask)

    def test_newest_mailbox_reply_controls_across_whole_and_incremental_reads(self):
        now = int(time.time())
        # Each reply names its channel, send offset, and mailbox arrival offset.
        cases = [
            ("slack-slack-before-before", False, -30, ("slack", -50, -20), ("slack", -40, -10), "owner", "owner"),
            ("slack-slack-before-after", False, -30, ("slack", -50, -40), ("slack", -20, -10), "owner", "asker"),
            ("slack-slack-after-before", False, -30, ("slack", -20, -15), ("slack", -40, -10), "asker", "asker"),
            ("slack-slack-after-after", False, -30, ("slack", -15, -10), ("slack", -25, -5), "asker", "asker"),
            ("slack-console-before-before", False, -30, ("slack", -50, -45), ("console", -40, -40), "owner", "owner"),
            ("slack-console-before-after", False, -30, ("slack", -50, -40), ("console", -20, -20), "owner", "asker"),
            ("slack-console-after-after", False, -30, ("slack", -25, -20), ("console", -10, -10), "asker", "asker"),
            ("console-slack-before-before", False, -30, ("console", -50, -50), ("slack", -40, -10), "owner", "owner"),
            ("console-slack-before-after", False, -30, ("console", -50, -50), ("slack", -20, -10), "owner", "asker"),
            ("console-slack-after-before", False, -30, ("console", -20, -20), ("slack", -40, -10), "asker", "asker"),
            ("console-slack-after-after", False, -30, ("console", -10, -10), ("slack", -20, -5), "asker", "asker"),
            ("console-console-before-before", False, -30, ("console", -50, -50), ("console", -40, -40), "owner", "owner"),
            ("console-console-before-after", False, -30, ("console", -50, -50), ("console", -20, -20), "owner", "asker"),
            ("console-console-after-after", False, -30, ("console", -20, -20), ("console", -10, -10), "asker", "asker"),
            ("reserved-slack-later", True, -30, ("slack", -20, -15), ("slack", -40, -10), "asker", "asker"),
            ("reserved-console-later", True, -30, ("console", -10, -10), ("slack", -20, -5), "owner", "owner"),
            ("reserved-slack-after-console", True, -30, ("console", -20, -20), ("slack", -10, -5), "owner", "asker"),
            ("reserved-tied-replies", True, -30, ("console", -20, -20), ("slack", -20, -5), "owner", "owner"),
            ("reply-at-close", False, -30, ("console", -50, -50), ("slack", -30, -10), "owner", "owner"),
            ("unread-close-time", False, None, ("console", -20, -20), ("slack", -10, -5), "owner", "owner"),
        ]
        root = str(self.home)
        box = self.home / "tmp/lane-mail/overseer"
        box.mkdir(parents=True, exist_ok=True)
        outward, first, late = [], [], []
        for sequence, (key, reserved, closed, early, delayed, _, _) in enumerate(cases, start=1):
            clarification = {"cause": "closed-without-answer", "delivery_id": "linear:" + key, "restored": True}
            if closed is not None:
                clarification["at"] = owner_asks.iso(now + closed)
            outward.extend([
                {"id": key, "kind": "ask", "from": "overseer", "to": "owner", "text": key,
                 "at": owner_asks.iso(now - 90), "reserved": reserved},
                {"id": key + "-close", "kind": "owner-clarification", "re": key, "text": "",
                 "at": owner_asks.iso(now - 30), "clarification": clarification},
            ])
            for responses, timing, label in ((first, early, "first"), (late, delayed, "last")):
                channel, sent, arrived = timing
                reply_id = key + "-" + label
                delivery = (f"C0ABC{sequence:03d}:{now + sent}.000000" if channel == "slack"
                            else owner_asks.CONSOLE_DELIVERY + reply_id)
                responses.append({"id": reply_id, "kind": "answer", "sender": "owner", "from": "owner", "re": key,
                                  "text": reply_id, "at": owner_asks.iso(now + arrived), "delivery_id": delivery})

        (box / "to-overseer.jsonl").write_text("".join(json.dumps(row) + "\n" for row in outward))
        inward = box / "to-lane.jsonl"
        inward.write_text("".join(json.dumps(row) + "\n" for row in first))
        fixture = CanonicalFixture(root)
        session = Session(root, env=self.env)
        session.path = session.path.with_name("incremental-owner-asks.json")
        owner = owner_asks.OwnerAsks(session, fixture, lambda: now)
        target = owner_asks.watch.Destination("local", None, None)
        reader = owner_asks.Sources(session, {})

        def read(scope, history, *, resume=False, initial=False):
            frame = self.saved_mailbox_frames(history)[root]
            self.assertNotIn("failure", frame)
            with self.subTest(read=scope):
                self.assertEqual(bool(frame["eventRead"]["inwardAfter"]), resume)
            frame["outward"] = reader.events(frame["outward"])
            cursor = reader.resume_events(frame, history.get(root, {}))
            fixture.data = {"mailboxes": [reader.shaped(target, frame, True, read_threads=False)]}
            with session.locked():
                state = owner.read()
                active = owner.page(state, "active", None)["rows"]
                answered = owner.page(state, "answered", None)["rows"]
            with self.subTest(read=scope):
                self.assertEqual({row["what"]: row["waitsOn"] for row in active},
                                 {key: before if initial else after for key, _, _, _, _, before, after in cases})
            return {root: cursor}, {row["what"]: row["answer"] for row in answered}

        history, _ = read("initial", {}, initial=True)
        with inward.open("a") as stream:
            stream.writelines(json.dumps(row) + "\n" for row in late)
        now += owner_asks.COLLECTION_SECONDS
        _, incremental = read("incremental", history, resume=True)
        session.path = session.path.with_name("whole-owner-asks.json")
        cursor, whole = read("whole", {})
        expected = {row["re"]: {"text": row["text"], "at": row["at"], "channel": case[4][0]}
                    for row, case in zip(late, cases)}
        self.assertEqual(incremental, expected)
        self.assertEqual(whole, expected)
        # A previous release saved only the displayed reply and the completed cursor.
        cursor[root]["answers"] = {"header": cursor[root]["answers"]["header"]}
        with session.locked():
            state = owner.read()
            for record in state["answered"].values():
                record.pop("replyStamps", None)
            session.write(state)
        now += owner_asks.COLLECTION_SECONDS
        cursor, migrated = read("upgrade", cursor)
        self.assertEqual(migrated, expected)
        now += owner_asks.COLLECTION_SECONDS
        _, retained = read("resume after upgrade", cursor, resume=True)
        self.assertEqual(retained, expected)

    def test_saved_mailbox_read_refuses_a_pair_created_between_opens(self):
        box = self.home / "tmp/lane-mail/overseer"
        box.mkdir(parents=True, exist_ok=True)
        at = owner_asks.iso(time.time())
        question = {"id": "first-ask", "kind": "ask", "from": "overseer", "to": "owner", "at": at, "text": "Question"}
        answer = {"id": "first-answer", "kind": "answer", "sender": "owner", "from": "owner", "re": question["id"],
                  "at": at, "text": "Answer"}
        startup = self.root / "between-opens"
        # The first ask and reply can create the boxes after the reader has
        # opened /dev/null for the outward box. Inject the writes at the
        # paired reader's subsequent inward file probe.
        startup.write_text(r'''
if [ "${0##*/}:${1:-}" = lane-mail:owner-evidence ]; then
    function [ {
        if [[ ${1:-} == -f && ${2:-} == "$RACE_BOX/to-lane.jsonl" && ! -e "$RACE_BOX/to-overseer.jsonl" ]]; then
            printf '%s\n' "$RACED_ASK" >"$RACE_BOX/to-overseer.jsonl"
            printf '%s\n' "$RACED_ANSWER" >"$RACE_BOX/to-lane.jsonl"
        fi
        builtin [ "$@"
    }
fi
''')
        with patch.dict(self.env, {"BASH_ENV": str(startup), "RACE_BOX": str(box),
                                   "RACED_ASK": json.dumps(question), "RACED_ANSWER": json.dumps(answer)}):
            refused = self.saved_mailbox_frames({})[str(self.home)]
        self.assertNotIn("eventRead", refused)
        failure = refused["failure"]
        self.assertEqual((failure["status"], failure["stdout"]), (2, ""))
        self.assertEqual(failure["stderr"].splitlines()[0], f"lane-mail: file-unreadable={box / 'to-overseer.jsonl'}")

        retried = self.saved_mailbox_frames({})[str(self.home)]
        self.assertEqual(retried["eventRead"]["inwardHeader"], "count=1 first=first-answer")
        self.assertEqual([(row["ask"]["id"], row["answer"]["text"]) for row in retried["answered"]],
                         [("first-ask", "Answer")])

    def test_saved_mailbox_read_keeps_logical_positions_after_compaction(self):
        self.executable("date", '#!/bin/sh\n'
                        'if [ "$*" = "-u +%s" ] && [ -n "${MAIL_FIXTURE_EPOCH:-}" ]; then\n'
                        '  echo "$MAIL_FIXTURE_EPOCH"\n'
                        'else exec ' + shlex.quote(shutil.which("date")) + ' "$@"; fi\n')
        with patch.dict(self.env, {"MAIL_FIXTURE_EPOCH": "946684800"}):
            expired = self.mail(self.home, "notice", "Expired notice", "--to", "owner")
        self.mail(self.home, "ask", "Original ask", "--to", "owner", "--options", "a,b", "--reserved")
        root = str(self.home)
        cold = self.saved_mailbox_frames({})[root]
        self.assertEqual(cold["outward"].splitlines()[0], f"count=2 first={expired}")
        self.command([LANE_MAIL, "compact", "--item", "overseer"], self.home).check_returncode()
        current = self.mail(self.home, "ask", "New ask", "--to", "owner", "--options", "a,b", "--reserved")
        history = {root: {"outward": {"header": f"count=2 first={expired}"},
                          "answers": {"header": "count=0 first=", "replyTiming": True}}}
        resumed = self.saved_mailbox_frames(history)[root]
        header, row = resumed["outward"].splitlines()
        self.assertEqual((header, json.loads(row)["id"], resumed["eventRead"]["outwardAfter"]),
                         (f"count=3 first={expired}", current, "2"))
        history[root]["outward"]["header"] = "count=3 first=replaced"
        replaced = self.saved_mailbox_frames(history)[root]
        self.assertEqual(replaced["eventRead"]["outwardAfter"], "")
        self.assertEqual(len(replaced["outward"].splitlines()), 3)

    def test_saved_mailbox_read_checks_each_damage_floor_after_a_rewind(self):
        ask = self.mail(self.home, "ask", "Question", "--to", "owner", "--options", "a,b", "--reserved")
        healthy = make_project(self.root / "healthy")
        box = self.home / "tmp/lane-mail/overseer"
        root = str(self.home)
        # Older appenders could terminate a killed writer's fragment without marking it.
        fragment = '{"id":"lost","kind":"notice"\n'
        for name in ("to-overseer", "to-lane"):
            with (box / (name + ".jsonl")).open("a") as stream:
                stream.write(fragment)
        history = {root: {"outward": {"header": f"count=2 first={ask}"},
                          "answers": {"header": "count=1 first=", "replyTiming": True}}}
        lane_floor = box / "to-lane.cursor"
        lane_floor.write_text("invalid\n")
        resumed = self.saved_mailbox_frames(history)[root]
        self.assertEqual(resumed["eventRead"]["outwardAfter"], "2")

        self.mail(self.home, "send", "a", "--re", ask, "--sender", "owner")
        for inward, floor, refusal in (("count=0 first=", "0", "to-lane.jsonl"),
                                       ("count=1 first=", "1", "to-overseer.jsonl")):
            with self.subTest(refusal=refusal):
                lane_floor.write_text(f"{floor}\n")
                history[root]["answers"]["header"] = inward
                frames = self.saved_mailbox_frames(history, roots=[self.home, healthy])
                self.assertIn("eventRead", frames[str(healthy)])
                self.assertNotIn("eventRead", frames[root])
                self.assertEqual(frames[root]["failure"]["status"], 2)
                self.assertIn("envelope-invalid", frames[root]["failure"]["stderr"])
                self.assertIn(f"/{refusal}", frames[root]["failure"]["stderr"])

        (box / "to-overseer.seen").write_text("2\n")
        rewound = self.saved_mailbox_frames(history)[root]
        self.assertEqual(rewound["eventRead"]["outwardAfter"], "")
        self.assertEqual([(row["ask"]["id"], row["answer"]["text"]) for row in rewound["answered"]],
                         [(ask, "a")])
        self.assertEqual((box / "to-overseer.seen").read_text(), "2\n")
        self.assertEqual(lane_floor.read_text(), "1\n")

        with self.held_mailbox(self.home):
            frames = self.saved_mailbox_frames(history, roots=[self.home, healthy], deadline=1)
        self.assertIn("eventRead", frames[str(healthy)])
        self.assertEqual(frames[root]["failure"]["status"], 2)
        self.assertEqual(frames[root]["failure"]["stdout"].strip(), owner_asks.LOCK_EXPIRY)

    # A lane-mail whose pending read waits until MEET_N reads have arrived, so
    # reads taken one at a time fail at the first; the read of the root
    # named FAIL_ROOT refuses as lane-mail does.
    MEETING_MAIL = r'''set -euo pipefail
verb=$1 name=${5##*/}
[ "$verb" = pending ] || { printf 'count=0 first=\n'; exit 0; }
[ "$name" != "$FAIL_ROOT" ] || { printf 'lane-mail: mailbox-unreadable=%s\n' "$name" >&2; exit 7; }
: >"$MEET/$name"
for _ in $(seq 200); do
  [ "$(ls -- "$MEET" | wc -l)" -lt "$MEET_N" ] || { printf '{"id":"ask-%s"}\n' "$name"; exit 0; }
  sleep 0.05
done
printf 'lane-mail: barrier=%s\n' "$name" >&2
exit 9
'''

    def test_mailbox_reads_run_side_by_side_and_join_in_root_order(self):
        roots = [str(make_project(self.root / name, overseer=False)) for name in ("a", "b", "c")]
        fake = self.root / "meeting-mail"
        (fake / "lib").mkdir(parents=True)
        (fake / "lib/common-root.sh").symlink_to(LIB.parents[2] / "mailbox/scripts/lib/common-root.sh")
        (fake / "lane-mail").write_text(self.MEETING_MAIL)
        # Three reads may run at once whatever CPUs the test host has.
        self.executable("getconf", "#!/bin/sh\necho 3\n")
        cases = [("side-by-side", 3, "", None), ("one-fails", 1, "b", ["mailbox/lane-mail", "refusal", "mailbox-unreadable"])]
        for name, meet, failing, key in cases:
            with self.subTest(case=name):
                meeting = self.root / ("meet-" + name)
                meeting.mkdir()
                env = dict(self.env, MEET=str(meeting), MEET_N=str(meet), FAIL_ROOT=failing)
                result = self.command([BASH, "-c", owner_asks.MAILBOX_READS, "owner-asks", fake / "lane-mail",
                                       "0", "absolute", *roots],
                                      self.root, env)
                if key is not None:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(owner_asks.watch.child_failure("mailbox/lane-mail", result).record["key"], key)
                    continue
                self.assertEqual(result.returncode, 0, result.stderr)
                records = [json.loads(line) for line in result.stdout.split("\n") if line]
                self.assertEqual([record for record in records if "registered" in record],
                                 [{"registered": root, "mailbox": root} for root in roots])
                self.assertEqual([record for record in records if "registered" not in record],
                                 [{"root": root, "pending": '{"id":"ask-%s"}\n' % Path(root).name,
                                   "outward": "count=0 first=\n"} for root in roots])

    def test_carried_presence_preserves_root_settings_and_permission(self):
        remote = make_project(self.root / "remote ' presence;$")
        marker = self.root / "executed-presence-checkout"
        (remote / "json.py").write_text('from pathlib import Path\nPath(' + repr(str(marker)) +
                                        ').touch()\nraise SystemExit(91)\n')
        registry = self.root / "presence-registry"
        registry.write_text(listing(remote))
        self.env.update(REMOTE_ROOT=str(remote), REMOTE_REGISTRY=str(registry))
        self.ssh('#!' + BASH + '\nset -euo pipefail\ncd -- "$REMOTE_ROOT"\n' +
                        'export REGISTRY="$REMOTE_REGISTRY"\nexec ' + BASH + ' -s\n')
        # The production owner keeps the fd3 payload separate from this
        # permission dialogue. Only the local live-session answer is injected.
        code = '''import json,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
import watch
settings=dict(JARVIS_LOG_DIR=sys.argv[3],JARVIS_CONTROL_HOST='',JARVIS_MAIN_HOST='',
              JARVIS_REMOTE_HOSTS='fixture',JARVIS_WAKE_SETTLE_SECS='0')
owner=watch.Watch(Path(sys.argv[2]),sys.argv[4],settings)
answers=iter(json.loads(sys.argv[5]))
owner.live=lambda: next(answers)
print(json.dumps(owner._presence('ssh:fixture')))
'''
        cases = [("renew", [True, True, True], 600, "ok"),
                 ("revoke", [True, True, False], 600, "skipped"),
                 ("refusal", [True, True, True], 0, "failed")]
        for name, permission, age, expected in cases:
            with self.subTest(name=name):
                hold = remote / (name + " ' hold;$")
                (remote / "kendex.settings.toml").write_text(
                    '[env]\nSLACK_JARVIS_SESSION_FILE=' + json.dumps(hold.name) +
                    '\nSLACK_JARVIS_SESSION_MAX_AGE=' + json.dumps(str(age)) + '\n')
                result = subprocess.run([sys.executable, "-c", code, str(LIB), str(self.home),
                                         str(self.root / "presence-log"), BASH, json.dumps(permission)],
                                        env=self.env, cwd=self.home, capture_output=True, text=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stderr)
                rows = json.loads(result.stdout)
                self.assertEqual([(row[0], row[1]) for row in rows], [(str(remote), expected)])
                if expected == "failed":
                    self.assertEqual(rows[0][2]["key"], ["presence-settings", "refusal", "setting-invalid"])
                else:
                    self.assertIsNone(rows[0][2])
                self.assertEqual(hold.exists(), expected == "ok")
                self.assertFalse(marker.exists())

    def act_cli(self, action, row, request_id, **fields):
        payload = json.dumps(dict({"requestId": request_id, "expectedRevision": row["revision"]}, **fields))
        return self.run_cli(action, None, payload, "--id", row["id"])

    def direct_presentation(self, root, ask):
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        self.command([mail, "present", "--item", "overseer", "--id", ask, "--presenter", "slack:C123"], root).check_returncode()

    # ssh fixture COMMAND, run here. While SSH_DROP names a file, the next
    # answer send runs whole and then loses its answer, as a dropped
    # connection does. While SSH_BREAK names a file, an answer send runs with
    # a TMPDIR that does not exist, so its mktemp fails before it reads the
    # text. SSH_STREAM keeps every byte the main sent.
    DROPPING_SSH = r'''
import os, subprocess, sys
from pathlib import Path
if len(sys.argv) != 3 or sys.argv[1] != "fixture":
    sys.exit(96)
data = sys.stdin.buffer.read()
with open(os.environ["SSH_STREAM"], "ab") as stream:
    stream.write(data)
answer = b" send --re " in data.partition(b"\njarvis-files\n")[0]
env = dict(os.environ)
if answer and Path(os.environ.get("SSH_BREAK", "/nonexistent")).exists():
    env["TMPDIR"] = os.environ["SSH_BREAK"] + "/missing"
result = subprocess.run([os.environ["SSH_BASH"], "-c", sys.argv[2]], input=data, capture_output=True, env=env)
drop = Path(os.environ["SSH_DROP"])
if drop.exists() and answer:
    drop.unlink()
    sys.exit(255)
sys.stdout.buffer.write(result.stdout)
sys.stderr.buffer.write(result.stderr)
sys.exit(result.returncode)
'''

    def test_mailbox_answers_land_once_in_the_asks_own_mailbox(self):
        # The local home, and a control host whose overseers run as their own
        # account with credentials of their own. An answer reaches either as
        # mailbox data; no credential of either side reaches the other.
        account = self.root / "overseer-account"
        clone = make_project(account / "dev/app")
        sudo_log = control_account(self.executable, self.bin, account, [clone])
        self.register(account / "registry", clone)
        (clone / ".env.local").write_text('LINEAR_API_KEY="destination-linear-key"\nSLACK_BOT_TOKEN="destination-slack"\n')
        stream, drop = self.root / "ssh-stream", self.root / "ssh-drop"
        self.env.update(ACCOUNT=str(account), SSH_STREAM=str(stream), SSH_DROP=str(drop), SSH_BASH=BASH)
        self.ssh("#!" + sys.executable + "\n" + self.DROPPING_SSH)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_CONTROL_HOST="fixture"\nJARVIS_CONTROL_USER="overseer"\n')
        writes = self.tracker_api([]).with_suffix(".writes")
        self.env["LINEAR_API_KEY_OVERRIDE"] = "main-linear-key"
        roots = {"local": self.home, "ssh:fixture": clone}
        asks = {name: self.mail(root, "ask", "Asked at " + name, "--to", "owner", "--options", "a,b", "--reserved")
                for name, root in roots.items()}
        delegated = self.mail(clone, "ask", "Decision delegated to Jarvis", "--to", "owner", "--options", "a,b",
                              "--recommend", "a", "--effect", "none")
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertCountEqual([row["what"] for row in page["rows"]], ["Asked at local", "Asked at ssh:fixture"])
        self.direct_presentation(clone, asks["ssh:fixture"])
        for name, root in roots.items():
            with self.subTest(destination=name):
                result, page = self.run_cli()
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                row, = [row for row in page["rows"] if row["what"] == "Asked at " + name]
                for sender in ((), ("--sender", "jarvis")):
                    self.mail(root, "send", "Still needs the owner's answer " + str(sender), "--re", asks[name], *sender)
                    result, page = self.run_cli()
                    self.assertEqual(result.returncode, 0, result.stderr)
                    row, = [row for row in page["rows"] if row["what"] == "Asked at " + name]
                reply = "What would the second option cost?"
                if name != "local":
                    # The answer lands, its acknowledgement is lost, and the
                    # identical retry names the landed answer.
                    drop.touch()
                    result, lost = self.act_cli("reply", row, "reply-" + name, text=reply)
                    self.assertEqual((result.returncode, lost.get("kind")), (1, "unavailable"), result.stderr)
                result, receipt = self.act_cli("reply", row, "reply-" + name, text=reply)
                self.assertEqual((result.returncode, receipt.get("kind"), receipt.get("state")), (0, "accepted", "checking"), result.stderr)
                reply_row = row["id"]
                done = self.mail(root, "ask", "Done at " + name, "--to", "owner", "--options", "a,b", "--reserved")
                if name != "local":
                    self.direct_presentation(root, done)
                result, page = self.run_cli()
                row, = [row for row in page["rows"] if row["what"] == "Done at " + name]
                result, receipt = self.act_cli("done", row, "done-" + name, text="Merged")
                self.assertEqual((result.returncode, receipt.get("kind"), receipt.get("state")), (0, "accepted", "checking"),
                                 result.stderr)
                # The console carries the owner's own words, so each answer
                # records the owner as its sender.
                answers = [(envelope.get("sender"), envelope["re"], envelope["closes"], envelope["text"])
                           for envelope in self.box(root, "to-lane")
                           if envelope["kind"] == "answer" and envelope.get("sender") == "owner"]
                self.assertEqual(answers, [("owner", asks[name], False, reply),
                                           ("owner", done, False, owner_asks.DONE_CLAIM + "\n\nMerged")])
                mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
                pending_command = [mail, "pending", "--item", "overseer", "--to", "owner"]
                pending = self.command(pending_command, root)
                pending.check_returncode()
                expected = {asks[name], done}
                if name != "local":
                    expected.add(delegated)
                self.assertEqual({json.loads(line)["id"] for line in pending.stdout.splitlines()}, expected)
                result, page = self.run_cli()
                self.assertEqual((result.returncode, page.get("complete")), (0, True), result.stderr)
                states = {listed["id"]: listed["state"] for listed in page["rows"]}
                for action, row_id, ask_id, state in (("reply", reply_row, asks[name], "checking"),
                                                       ("done", row["id"], done, "checking")):
                    with self.subTest(action=action, phase="pending"):
                        self.assertEqual(states.get(row_id), state)
                    with self.subTest(action=action, phase="resolved"):
                        self.command([mail, "resolve", "--item", "overseer", "--id", ask_id], root).check_returncode()
                        expected.remove(ask_id)
                        pending = self.command(pending_command, root)
                        pending.check_returncode()
                        self.assertEqual({json.loads(line)["id"] for line in pending.stdout.splitlines()}, expected)
                        result, page = self.run_cli()
                        self.assertEqual((result.returncode, page.get("complete")), (0, True), result.stderr)
                        self.assertNotIn(row_id, {listed["id"] for listed in page["rows"]})
        self.assertEqual({line.split("\t", 1)[0] for line in sudo_log.read_text().splitlines()}, {"overseer"})
        self.assertFalse(writes.exists())
        self.assertNotIn(b"main-linear-key", stream.read_bytes())

    def test_an_action_reads_only_its_asks_own_mailbox(self):
        # Each registered root's mailbox read takes its own time, and the reads
        # of many roots together outlast an action's deadline. Here a source
        # the action must not read fails after the list, as reads past that
        # deadline do: the other roots' mailboxes, or a second destination.
        others = [make_project(self.root / "registered" / str(index)) for index in range(4)]
        origin = make_project(self.root / "registered/origin")
        self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                      "commit", "--allow-empty", "-m", "fixture"], origin).check_returncode()
        linked, moved = self.root / "linked", self.root / "registered/moved"
        self.command(["git", "worktree", "add", "-q", "-b", "linked", linked], origin).check_returncode()
        # The destination receives HOST and COMMAND. This host registers
        # no folder, and answers nothing while HOST_DOWN exists.
        host_down = self.root / "host-down"
        self.env.update(HOST_DOWN=str(host_down))
        self.ssh('#!' + BASH + '\n[ "$#" = 2 ] && [ "$1" = fixture ] && [ ! -e "$HOST_DOWN" ] || exit 255\n'
                        '[ "$2" = "kendex project list --json" ] || exit 96\nprintf "[]\\n"\n')
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')

        @contextmanager
        def failing(read):
            """One destination is omitted while the action proves its route."""
            if read == "roots":
                for folder in others:
                    (folder / ".git").rename(folder / "git-held")
                    (folder / ".git").write_text("gitdir: " + str(self.root / "gone") + "\n")
            else:
                host_down.touch()
            try:
                result, page = self.run_cli()
                self.assertEqual(result.returncode, 0, result.stderr)
                record = json.loads(next(line.split("=", 1)[1] for line in result.stderr.splitlines()
                                         if line.startswith("jarvis-session: owner-asks-failure=")))
                self.assertEqual(record["destination"], "local" if read == "roots" else "ssh:fixture")
                if read == "roots":
                    self.assertEqual(page["rows"], [])
                yield
            finally:
                if read == "roots":
                    for folder in others:
                        (folder / ".git").unlink()
                        (folder / "git-held").rename(folder / ".git")
                else:
                    host_down.unlink()

        def listed(question, view="active"):
            result, page = self.run_cli(view=view)
            self.assertEqual(result.returncode, 0, result.stderr)
            row, = [row for row in page["rows"] if row["what"] == question]
            return row

        asks = {name: self.mail(origin, "ask", name + " question", "--to", "owner", "--options", "a,b", "--reserved")
                for name in ("reply", "done", "closed", "linked", "unregistered", "moved")}
        # A row's own mailbox read alone answers, except where no registered
        # root resolves to it any more: there only a complete read decides.
        cases = [("reply", "reply", "Second option", "roots", ("accepted", "checking")),
                 ("done", "done", "Merged", "roots", ("accepted", "checking")),
                 ("closed", "reply", "Too late", "roots", ("refused", None)),
                 # Only a linked worktree of the origin is registered, so its
                 # mailbox is found through the registered roots' aliases.
                 ("linked", "reply", "Through the worktree", "host", ("accepted", "checking")),
                 ("unregistered", "reply", "Nowhere", None, ("refused", None)),
                 # The checkout moved to a new registered path after the list,
                 # with the row snoozed: it keeps its identity, so the answer
                 # lands on the row the moved checkout lists.
                 ("moved", "reply", "After the move", None, ("accepted", "checking"))]
        for name, action, text, read, outcome in cases:
            with self.subTest(ask=name):
                self.registry.write_text(listing(self.home, *others, entry(linked, main=origin) if name == "linked" else origin))
                view = "active"
                if name == "moved":
                    result, later = self.act_cli("later", listed(name + " question"), "moved-later",
                                                 until=owner_asks.iso(time.time() + 3600))
                    self.assertEqual((result.returncode, later.get("kind"), later.get("state")), (0, "accepted", "snoozed"))
                    view = "snoozed"
                row = listed(name + " question", view)
                if name == "closed":
                    self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", asks[name]], origin).check_returncode()
                if name == "unregistered":
                    self.register(self.registry, self.home, *others)
                if name == "moved":
                    origin.rename(moved)
                    self.register(self.registry, self.home, *others, moved)
                with failing(read) if read else nullcontext():
                    result, receipt = self.act_cli(action, row, name, text=text)
                self.assertEqual((result.returncode, receipt.get("kind"), receipt.get("state")), (0, *outcome), result.stderr)
                if name == "moved":
                    # The row keeps the name the list showed before the move.
                    after = listed(name + " question")
                    self.assertEqual((after.get("answer", {}).get("text"), after["askedBy"]["name"]),
                                     (text, "origin overseer"))
        answers = [(envelope["re"], envelope["text"]) for envelope in self.box(moved, "to-lane") if envelope["kind"] == "answer"]
        self.assertEqual(answers, [(asks["reply"], "Second option"), (asks["done"], owner_asks.DONE_CLAIM + "\n\nMerged"),
                                   (asks["linked"], "Through the worktree"), (asks["moved"], "After the move")])

    def test_failed_answer_runs_none_of_its_text(self):
        # A host whose answer send fails before it reads the owner's text,
        # text that holds shell commands. None of it runs on the host.
        remote = make_project(self.root / "remote")
        remote_registry = self.root / "remote-registry"
        self.register(remote_registry, remote)
        broken, marker = self.root / "broken", self.root / "text-ran"
        broken.mkdir()
        self.env.update(REMOTE_REGISTRY=str(remote_registry), SSH_STREAM=str(self.root / "ssh-stream"),
                        SSH_DROP=str(self.root / "ssh-drop"), SSH_BREAK=str(broken), SSH_BASH=BASH)
        self.ssh("#!" + sys.executable + "\n" + 'import os, sys\n'
                        'if sys.argv[2:] == ["kendex project list --json"]:\n'
                        '    sys.stdout.write(open(os.environ["REMOTE_REGISTRY"]).read())\n    sys.exit()\n' + self.DROPPING_SSH)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.tracker_api([])
        ask = self.mail(remote, "ask", "Remote question", "--to", "owner", "--options", "a,b", "--reserved")
        self.direct_presentation(remote, ask)
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        row, = page["rows"]
        text = "Ran `touch %s` already\ntouch %s\n$(touch %s)" % (marker, marker, marker)
        result, answer = self.act_cli("reply", row, "broken-host", text=text)
        self.assertEqual((result.returncode, answer.get("kind")), (1, "unavailable"), result.stderr)
        self.assertFalse(marker.exists())
        self.assertEqual([row for row in self.box(remote, "to-lane") if row["kind"] == "answer"], [])

    def test_presented_reply_recovers_at_both_delivery_boundaries(self):
        origin = make_project(self.root / "original")
        registry = self.root / "remote-registry"
        self.register(registry, origin)
        drop, broken = self.root / "drop", self.root / "broken"
        self.env.update(SSH_STREAM=str(self.root / "stream"), SSH_DROP=str(drop), SSH_BREAK=str(broken), SSH_BASH=BASH,
                        REMOTE_REGISTRY=str(registry))
        self.ssh("#!" + sys.executable + "\n" + 'import os, sys\n'
                        'if sys.argv[2:] == ["kendex project list --json"]:\n'
                        '    sys.stdout.write(open(os.environ["REMOTE_REGISTRY"]).read())\n    sys.exit()\n' + self.DROPPING_SSH)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        question = "Can the two changes ship?"
        ask = self.mail(origin, "ask", question, "--to", "owner", "--options", "first,both", "--reserved")
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        args = ("--destination", "ssh:fixture", "--root", origin, "--id", ask)
        original = self.box(origin, "to-overseer")
        result, receipt = self.run_cli("present", None, "Please choose the part to ship.", *args)
        self.assertEqual((result.returncode, receipt["kind"]), (1, "unavailable"), result.stderr)
        self.assertIn("manual owner-ask route", receipt["cause"])
        self.assertEqual(self.box(origin, "to-overseer"), original)
        self.assertEqual(self.box(self.home, "to-overseer"), [])

        # These rows record a presentation from before the hold. The current
        # receipt reader and answer delivery can recover it without posting.
        presenter = "jarvis-established"
        at = next(row["at"] for row in original if row["kind"] == "ask")
        claim = {"id": ask + "-owner-presentation", "kind": "owner-presentation", "re": ask,
                 "at": at, "text": "", "presenter": presenter, "reserved": True}
        with (origin / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as stream:
            stream.write(json.dumps(claim) + "\n")
        notice = {"id": presenter, "kind": "notice", "at": at, "text": "Please review.", "from": "overseer", "to": "owner",
                  "presentation": {"presenter": presenter, "route": {"destination": "ssh:fixture", "root": str(origin), "ask": ask},
                                   "question": {"text": question, "options": ["first", "both"], "reserved": True}}}
        home_box = self.home / "tmp/lane-mail/overseer"
        home_box.mkdir(parents=True, exist_ok=True)
        (home_box / "to-overseer.jsonl").write_text(json.dumps(notice) + "\n")
        result, receipt = self.run_cli("present", None, None, *args)
        self.assertEqual((result.returncode, receipt.get("kind"), receipt.get("delivery")),
                         (0, "already-presented", "unconfirmed"), result.stderr + result.stdout)
        self.assertEqual(self.box(origin, "to-overseer"), original + [claim])
        self.assertEqual(self.box(self.home, "to-overseer"), [notice])
        self.command([mail, "resolve", "--item", "overseer", "--id", ask], origin).check_returncode()

        parent = self.root / "parent"
        parent.write_text(json.dumps({"ts": "1.000001", "author": "bot", "excerpt": question, "envelope": presenter}))
        reply = self.mail(self.home, "send", "Only the first one.", "--directive", "--delivery-id", "C123:1.000002",
                          "--thread-ts", "1.000001", "--parent", str(parent))
        broken.mkdir()
        result, failure = self.run_cli("deliver")
        self.assertEqual((result.returncode, [(row["id"], row["step"]) for row in failure["undelivered"]]),
                         (1, [(reply, "lane-mail/send")]), result.stderr)
        self.assertEqual([row for row in self.box(origin, "to-lane") if row["kind"] == "answer"], [])
        broken.rmdir()
        drop.touch()
        result, failure = self.run_cli("deliver")
        self.assertEqual((result.returncode, [(row["id"], row["step"]) for row in failure["undelivered"]]),
                         (1, [(reply, "lane-mail/send")]), result.stderr)

        def registry_timeout(sources, target):
            # A remote project-list timeout spends the remaining pass budget.
            # The SSH fixture still serves the saved mailbox and its send receipt.
            sources.session.deadline = 0
            raise owner_asks.source_failure("project-list", target.key, subprocess.TimeoutExpired("kendex project list", 0))

        with patch.object(owner_asks.Sources, "registered", registry_timeout):
            code, recovered, diagnostics = self.observe_delivery()
        self.assertEqual((code, len(recovered["delivered"]), recovered["undelivered"]), (0, 1, []), diagnostics)
        result, again = self.run_cli("deliver")
        self.assertEqual((result.returncode, again["delivered"]), (0, []), result.stderr)
        answers = [row for row in self.box(origin, "to-lane") if row["kind"] == "answer"]
        self.assertEqual(len(answers), 1)
        answer = answers[0]
        self.assertEqual((answer["re"], answer["sender"], answer["delivery_id"], answer["text"], answer["owner_question"]["text"]),
                         (ask, "owner", "C123:1.000002", "Only the first one.", question))

    def owner_presentation(self, *, stable, name="origin", presenter="jarvis-" + "a" * 64, destination="local"):
        origin = make_project(self.root / name)
        self.register(self.registry, self.home, origin)
        ask = self.mail(origin, "ask", "Which option?", "--to", "owner", "--options", "a,b", "--reserved")
        original, = self.box(origin, "to-overseer")
        self.command([LANE_MAIL, "present", "--item", "overseer", "--id", ask, "--presenter", presenter],
                     origin).check_returncode()
        route = {"destination": destination, "root": str(origin), "ask": ask}
        if stable:
            route["origin"] = original["origin"]
        self.mail(self.home, "present", json.dumps({"route": route, "question": original}),
                  "--id", presenter, "--presenter", presenter)
        return origin, ask, presenter

    def closed_presentation(self, *, stable):
        origin, ask, presenter = self.owner_presentation(stable=stable)
        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", ask], origin).check_returncode()
        return origin, ask, presenter

    def queue_notice_reply(self, notice, sequence):
        parent = self.root / f"delivery-parent-{sequence}"
        parent.write_text(json.dumps({"ts": "1.000001", "author": "bot", "excerpt": "Which option?", "envelope": notice}))
        return self.queue_presented_reply(parent, f"C123:1.{sequence:06d}")

    def test_presented_reply_reaches_saved_mailbox_without_waiting_for_registry(self):
        remote, ask, notice = self.owner_presentation(stable=True, destination="ssh:fixture")
        project_lists = self.root / "project-list-calls"
        self.env.update(PROJECT_LIST_CALLS=str(project_lists), JARVIS_OWNER_ASK_BUDGET="6")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh('#!/bin/sh\n'
                 'if [ "$2" = "kendex project list --json" ]; then\n'
                 '  printf "%s\\n" "$1" >> "$PROJECT_LIST_CALLS"\n'
                 '  exec sleep 30\n'
                 'fi\nexec bash -c "$2"\n')
        reply = self.queue_notice_reply(notice, 2)

        result, deliveries = self.run_cli("deliver")

        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                         (0, [reply], []), result.stderr)
        self.assertFalse(project_lists.exists())
        answer, = [row for row in self.box(remote, "to-lane") if row["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"]), (ask, "C123:1.000002"))
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"], [reply])

    def test_control_host_replies_fit_the_deadline_with_slow_ssh_startup(self):
        origins, replies = [], []
        for index in range(4):
            origin, ask, notice = self.owner_presentation(stable=True, name=f"control-{index}",
                                                          presenter=f"jarvis-{index:064x}", destination="ssh:fixture")
            origins.append((origin, ask))
            replies.append(self.queue_notice_reply(notice, index + 2))
        account = self.root / "control-account"
        control_account(self.executable, self.bin, account, [root for root, _ in origins])
        self.env.update(ACCOUNT=str(account), JARVIS_OWNER_ASK_BUDGET="12", JARVIS_OWNER_ASK_TRACE="1")
        (self.home / "kendex.settings.toml").write_text(
            '[env]\nJARVIS_CONTROL_HOST="fixture"\nJARVIS_CONTROL_USER="overseer"\n')
        # Delay every mailbox-read connection before the first remote phase.
        # Registry calls and answer writes use their ordinary fixture route.
        self.ssh('#!/bin/sh\ncase "$2" in\n'
                 '  *"owner-asks: phase=login-shell"*) sleep 3 ;;\n'
                 'esac\nexec sh -c "$2"\n')

        with self.record_mailbox_reads() as reads:
            result, deliveries = self.run_cli("deliver")
            self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                             (0, replies, []), result.stderr)
            self.assertCountEqual(reads(), [str(root) for root, _ in origins])
        for index, (root, ask) in enumerate(origins, start=2):
            answer, = [row for row in self.box(root, "to-lane") if row["kind"] == "answer"]
            self.assertEqual((answer["re"], answer["delivery_id"]), (ask, f"C123:1.{index:06d}"))
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"], replies)
        trace, = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                  if line.startswith("jarvis-session: owner-asks-timing=")]
        self.assertLess(trace["duration_s"], trace["deadline_s"])
        phases = [row for row in trace["steps"] if row["destination"] == "ssh:fixture" and "subprocess_deadline_s" in row]
        self.assertEqual([row["step"] for row in phases], ["ssh-start", "login-shell", "package-start", "mailbox-read"])
        self.assertGreaterEqual(phases[0]["duration_s"], 3)

    def test_control_mailbox_reads_resume_for_delivery_and_console_and_reset_when_shortened(self):
        origin, ask, notice = self.owner_presentation(stable=True, destination="ssh:fixture")
        self.register(self.registry, self.home)
        later = self.mail(origin, "ask", "May the second change ship?", "--to", "owner", "--options", "a,b",
                          "--recommend", "a", "--effect", "none")
        box = origin / "tmp/lane-mail/overseer"
        paths = {name: box / (name + ".jsonl") for name in ("to-overseer", "to-lane")}
        # The real reader must cross a large history even though only the
        # original questions and their receipts matter to Jarvis.
        counts = {}
        for name, path in paths.items():
            prefix = path.read_text() if path.exists() else ""
            with path.open("a") as stream:
                for index in range(256):
                    stream.write(json.dumps({"id": f"history-{index}", "kind": "notice",
                                             "from": "overseer", "to": "owner", "at": "2026-01-01T00:00:00Z",
                                             "text": "h" * 4096}) + "\n")
            self.assertGreaterEqual(path.stat().st_size, 1024 * 1024)
            counts[name] = prefix.count("\n") + 256

        account = self.root / "control-account"
        control_account(self.executable, self.bin, account, [origin])
        (self.home / "kendex.settings.toml").write_text(
            '[env]\nJARVIS_CONTROL_HOST="fixture"\nJARVIS_CONTROL_USER="overseer"\n')
        self.ssh('#!/bin/sh\ncase "$2" in\n'
                 '  *"owner-asks: phase=login-shell"*) printf "%s\\n" "$1" >> "$CONTROL_READS" ;;\n'
                 'esac\nexec sh -c "$2"\n')
        startup, event_log, control_log = (self.root / name for name in ("startup", "event-calls", "control-calls"))
        startup.write_text('''(
if [ "${0##*/}" = lane-mail ] && [ "${1:-}" = owner-evidence ] && [ "$PWD" = "$CONTROL_ORIGIN" ]; then
    while [ "$#" -gt 1 ]; do
        if [ "$1" = --file ]; then
            awk 'NR == 1 { mode = $0 } NR == 2 { out = $0 }
                 NR == 4 { print mode, (out == "" ? "whole" : out), ($0 == "" ? "whole" : $0); exit }' \
                "$2" >> "$EVENT_READS"
            break
        fi
        shift
    done
fi
)
''')
        self.env.update(ACCOUNT=str(account), JARVIS_OWNER_ASK_BUDGET="12", BASH_ENV=str(startup),
                        EVENT_READS=str(event_log), CONTROL_READS=str(control_log), CONTROL_ORIGIN=str(origin),
                        XDG_CONFIG_HOME=str(self.root / "config"), XDG_DATA_HOME=str(self.root / "data"),
                        XDG_CACHE_HOME=str(self.root / "cache"))

        def read(action, expected):
            event_log.write_text("")
            control_log.write_text("")
            result, body = self.run_cli(action)
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
            self.assertEqual(control_log.read_text().splitlines(), ["fixture"])
            self.assertCountEqual(event_log.read_text().splitlines(), expected)
            return body

        def delivered(expected, reply, sequence):
            body = read("deliver", expected)
            self.assertEqual((body["delivered"], body["undelivered"]), ([reply], []))
            answer, = [row for row in self.box(origin, "to-lane") if row.get("delivery_id") == f"C123:1.{sequence:06d}"]
            self.assertEqual((answer["kind"], answer["re"], answer["text"]), ("answer", ask, "Choose a."))
            self.assertIn(reply, [row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"])

        outward, inward = counts["to-overseer"], counts["to-lane"]
        body = read("deliver", ["to-lane whole whole"])
        self.assertEqual((body["delivered"], body["undelivered"]), ([], []))
        reply = self.queue_notice_reply(notice, 2)
        delivered([f"to-lane {outward} {inward}"], reply, 2)

        # A later private presentation changes an older question without
        # adding a public event at the new line. Fresh pending sees the fold.
        self.command([LANE_MAIL, "present", "--item", "overseer", "--id", later, "--presenter", "slack:second"],
                     origin).check_returncode()
        # The first answers read has no cursor of its own. The answer it finds
        # names an ask that may have closed, so it reads the outward box whole.
        page = read("list", [f"answers {outward} whole"])
        self.assertEqual(page.get("unread", []), [])
        self.assertCountEqual([row["what"] for row in page["rows"]], ["Which option?", "May the second change ship?"])
        # The next list resumes both boxes. The Slack thread's answer, now
        # behind the cursor, stays answered.
        event_log.write_text("")
        result, answered = self.run_cli(view="answered")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(event_log.read_text().splitlines(), [f"answers {outward + 1} {inward + 1}"])
        self.assertEqual([(row["what"], row["answer"]["text"], row["answer"]["channel"]) for row in answered["rows"]],
                         [("Which option?", "Choose a.", "slack")])

        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", later], origin).check_returncode()
        reply = self.queue_notice_reply(notice, 3)
        delivered([f"to-lane {outward + 1} {inward}"], reply, 3)

        for name, path in paths.items():
            path.write_text("".join(json.dumps(row) + "\n" for row in self.box(origin, name)
                                    if not row["id"].startswith("history-") and later not in (row["id"], row.get("re"))))
        reply = self.queue_notice_reply(notice, 4)
        delivered([f"to-lane {outward + 1} {inward + 2}"], reply, 4)

        answer, = [row["id"] for row in self.box(origin, "to-lane") if row.get("delivery_id") == "C123:1.000004"]
        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", ask, "--answer-id", answer],
                     origin).check_returncode()
        reply = self.queue_notice_reply(notice, 5)
        delivered(["to-lane 2 2"], reply, 5)

    def test_control_answers_read_keeps_an_answer_that_lands_as_its_pair_read_begins(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home)
        account = self.root / "control-account"
        control_account(self.executable, self.bin, account, [origin])
        (self.home / "kendex.settings.toml").write_text(
            '[env]\nJARVIS_CONTROL_HOST="fixture"\nJARVIS_CONTROL_USER="overseer"\n')
        self.ssh('#!/bin/sh\nexec sh -c "$2"\n')
        box = origin / "tmp/lane-mail/overseer"
        box.mkdir(parents=True)
        at = owner_asks.iso(time.time())
        question = {"id": "raced-ask", "kind": "ask", "at": at, "from": "overseer", "to": "owner",
                    "ask_type": "decision", "reserved": True, "options": ["yes", "no"], "text": "Raced question?"}
        answer = {"id": "raced-answer", "kind": "answer", "at": at, "from": "owner", "re": "raced-ask",
                  "delivery_id": "C0ABC123:1793494770.000100", "by": "text", "sender": "owner", "text": "yes"}
        # The first refresh has no cursor. A question and its answer land as
        # its paired read begins; the answer must not pass with the cursor.
        race, startup = self.root / "race", self.root / "startup"
        race.touch()
        startup.write_text('''(
if [ "${0##*/}" = lane-mail ] && [ "${1:-}" = owner-evidence ] && [ "$PWD" = "$CONTROL_ORIGIN" ] && [ -f "$RACE" ]; then
    rm -f -- "$RACE"
    printf '%s\\n' "$RACED_ASK" >> "$RACED_BOX/to-overseer.jsonl"
    printf '%s\\n' "$RACED_ANSWER" >> "$RACED_BOX/to-lane.jsonl"
fi
)
''')
        self.env.update(ACCOUNT=str(account), BASH_ENV=str(startup), RACE=str(race), CONTROL_ORIGIN=str(origin),
                        RACED_BOX=str(box), RACED_ASK=json.dumps(question), RACED_ANSWER=json.dumps(answer),
                        XDG_CONFIG_HOME=str(self.root / "config"), XDG_DATA_HOME=str(self.root / "data"),
                        XDG_CACHE_HOME=str(self.root / "cache"))
        for read in ("raced", "next"):
            with self.subTest(read=read):
                result, page = self.run_cli(view="answered")
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertFalse(race.exists())
                self.assertEqual([(row["what"], row["answer"]["text"]) for row in page["rows"]],
                                 [("Raced question?", "yes")])

    def test_presented_delivery_continues_after_an_origin_read_times_out(self):
        remote, _, failed_notice = self.owner_presentation(stable=True, destination="ssh:fixture")
        healthy, ask, good_notice = self.owner_presentation(stable=True, name="other", presenter="jarvis-" + "b" * 64,
                                                            destination="ssh:healthy")
        registry = self.root / "healthy-registry"
        self.register(registry, healthy)
        remote_registry = self.root / "remote-registry"
        self.register(remote_registry, remote)
        self.env.update(HEALTHY_REGISTRY=str(registry), REMOTE_REGISTRY=str(remote_registry), STALL_ROOT=str(remote))
        git = shlex.quote(shutil.which("git", path=self.env["PATH"]))
        self.executable("git", '#!/bin/sh\n'
                        'if [ "${STALL_MAILBOX:-}" = 1 ] && [ "$PWD" = "$STALL_ROOT" ]; then exec sleep 5; fi\n'
                        f'exec {git} "$@"\n')
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture healthy"\n')
        self.ssh('#!/bin/sh\n'
                 'case "$1:$2" in\n'
                 '  "fixture:kendex project list --json") exec cat "$REMOTE_REGISTRY" ;;\n'
                 '  fixture:*) export STALL_MAILBOX="${STALL_ORIGIN:-}" ;;\n'
                 '  "healthy:kendex project list --json") exec cat "$HEALTHY_REGISTRY" ;;\n'
                 '  "healthy:bash -s") sleep 2.5 ;;\n'
                 'esac\nexec bash -c "$2"\n')
        replies = [self.queue_notice_reply(notice, index) for index, notice in enumerate((failed_notice, good_notice), start=2)]

        with patch.dict(self.env, {"JARVIS_OWNER_ASK_BUDGET": "6", "STALL_ORIGIN": "1"}):
            result, deliveries = self.run_cli("deliver")
        self.assertEqual((result.returncode, deliveries["delivered"],
                          [(row["id"], row["step"]) for row in deliveries["undelivered"]]),
                         (1, replies[1:], [(failed_notice, "read-mailboxes")]), result.stderr)
        record, = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                   if line.startswith("jarvis-session: owner-asks-failure=")]
        self.assertEqual((record["destination"], record["key"][:2], record["phase"], record["presentation"]),
                         ("ssh:fixture", ["mailbox/lane-mail", "timeout"], "mailbox-read", failed_notice))
        prefix = "jarvis-session: owner-asks-timeout="
        trace, = [line.removeprefix(prefix) for line in result.stderr.splitlines() if line.startswith(prefix)]
        for private in (str(self.home), str(remote), "Which option?", "Choose a.", failed_notice, replies[0],
                        "JARVIS_REMOTE_HOSTS"):
            self.assertNotIn(private, trace)
        timing = json.loads(trace)
        self.assertAlmostEqual(timing["deadline_s"] - timing["origin_deadline_s"], 2.0, places=5)
        steps = timing["steps"]
        starts = [row["start_s"] for row in steps]
        self.assertEqual(starts, sorted(starts))
        by_step = {(row["step"], row["destination"]): row for row in steps}
        for phase in ("session-init", "settings", "session-lock", "deliver-presented", "presented-outcomes"):
            self.assertIn((phase, "local"), by_step)
        wait = by_step["read-mailboxes", "ssh:fixture"]
        self.assertEqual(wait["deadline_s"], timing["origin_deadline_s"])
        self.assertAlmostEqual(wait["start_s"] + wait["duration_s"], wait["deadline_s"], delta=0.5)
        healthy_read = by_step["read-mailboxes", "ssh:healthy"]
        self.assertEqual(healthy_read["deadline_s"], timing["origin_deadline_s"])
        phases = [row for row in steps if row["destination"] == "ssh:healthy" and "subprocess_deadline_s" in row]
        self.assertEqual([row["step"] for row in phases], ["ssh-start", "package-start", "mailbox-read"])
        self.assertGreaterEqual(phases[0]["start_s"], healthy_read["start_s"])
        self.assertGreater(phases[-1]["duration_s"], 0)
        self.assertGreaterEqual(phases[-1]["subprocess_deadline_s"], healthy_read["deadline_s"])
        self.assertEqual(by_step["lane-mail/send", "ssh:healthy"]["deadline_s"], timing["deadline_s"])
        answer, = [entry for entry in self.box(healthy, "to-lane") if entry["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"]), (ask, "C123:1.000003"))
        self.assertFalse(any(entry["kind"] == "answer" for entry in self.box(remote, "to-lane")))

        result, deliveries = self.run_cli("deliver")
        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                         (0, replies[:1], []), result.stderr)
        self.assertNotIn(prefix, result.stderr)

    def test_presented_delivery_names_the_unreachable_mailbox_step(self):
        origin, _, notice = self.owner_presentation(stable=True)
        self.queue_notice_reply(notice, 2)
        # The home watch tries the missing root while it remains registered.
        origin.rename(self.root / "unregistered")

        result, deliveries = self.run_cli("deliver")

        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]),
                         (1, [], [{"id": notice, "cause": "The required mailbox/lane-mail evidence at local could not be read.",
                                   "step": "read-mailboxes"}]), result.stderr)

    def test_presented_reply_recovers_from_an_obsolete_saved_checkout(self):
        stale, stale_ask, stale_notice = self.owner_presentation(stable=True)
        self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit",
                      "--allow-empty", "-m", "fixture"], stale).check_returncode()
        intermediate, final = self.root / "intermediate", self.root / "final"
        stale.rename(intermediate)
        self.command(["git", "worktree", "add", "-q", "-b", "linked", stale], intermediate).check_returncode()
        intermediate.rename(final)
        self.assertNotEqual(self.command(["git", "rev-parse", "--git-common-dir"], stale).returncode, 0)

        self.register(self.registry, self.home, final)
        reply = self.queue_notice_reply(stale_notice, 2)
        result, deliveries = self.run_cli("deliver")

        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["undelivered"]), (0, [reply], []), result.stderr)
        self.assertNotIn("jarvis-session: owner-asks-timeout=", result.stderr)
        self.assertNotIn("jarvis-session: owner-asks-failure=", result.stderr)
        answer, = [row for row in self.box(final, "to-lane") if row["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"]), (stale_ask, "C123:1.000002"))
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"], [reply])

    def test_moved_reply_precedes_a_later_reply_to_the_same_mailbox(self):
        self.check_moved_reply_order(control=False)

    def test_moved_reply_proceeds_during_a_disjoint_control_read(self):
        self.check_moved_reply_order(control=True)

    def check_moved_reply_order(self, *, control):
        old, first, moved_notice = self.owner_presentation(stable=True, destination="ssh:healthy")
        _, _, slow_notice = self.owner_presentation(stable=not control, name="slow", presenter="jarvis-" + "b" * 64,
                                                    destination="ssh:slow")
        held_notices = [slow_notice]
        if control:
            broken, _, broken_notice = self.owner_presentation(stable=False, name="dangling",
                                                               presenter="jarvis-" + "d" * 64, destination="ssh:slow")
            (broken / ".git").rename(broken / "git-held")
            (broken / ".git").write_text(f"gitdir: {self.root / 'absent'}\n")
            held_notices.append(broken_notice)
        moved = self.root / "moved"
        old.rename(moved)
        second = self.mail(moved, "ask", "Another question", "--to", "owner", "--options", "a,b", "--reserved")
        direct_notice = "jarvis-" + "c" * 64
        self.command([LANE_MAIL, "present", "--item", "overseer", "--id", second, "--presenter", direct_notice], moved).check_returncode()
        direct = next(row for row in self.box(moved, "to-overseer") if row["id"] == second)
        route = {"destination": "ssh:healthy", "root": str(moved), "ask": second, "origin": direct["origin"]}
        self.mail(self.home, "present", json.dumps({"route": route, "question": direct}), "--id", direct_notice, "--presenter", direct_notice)
        self.register(self.registry, self.home)
        healthy_registry, slow_registry = self.root / "healthy-registry", self.root / "slow-registry"
        self.register(healthy_registry, moved)
        registered = make_project(self.root / "registered-on-slow")
        self.register(slow_registry, registered)
        self.env.update(HEALTHY_REGISTRY=str(healthy_registry), SLOW_REGISTRY=str(slow_registry))
        settings = 'JARVIS_CONTROL_HOST="slow"\n' if control else ''
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="slow healthy"\n' + settings)
        self.ssh('#!' + BASH + '''
case "$1:$2" in
    "slow:kendex project list --json") exec cat "$SLOW_REGISTRY" ;;
    "healthy:kendex project list --json") exec cat "$HEALTHY_REGISTRY" ;;
esac
exec "$BASH" -c "$2"
''')
        notices = [moved_notice, direct_notice, *held_notices]
        replies = [self.queue_notice_reply(notice, index) for index, notice in enumerate(notices, start=2)]
        slow_started, moved_acknowledged = threading.Event(), threading.Event()
        completed_after_ack = []
        registry, mailboxes, mailbox = owner_asks.watch.destination_projects, owner_asks.Sources.mailboxes, owner_asks.Sources.mailbox

        def gated_registry(target, timeout):
            if target.key == "ssh:healthy":
                self.assertTrue(slow_started.wait(timeout), "the unrelated direct read must start first")
            return registry(target, timeout)

        def gated_mailboxes(sources, target, roots, **kwargs):
            if target.key == "ssh:slow" and kwargs.get("allow_missing") is not None:
                # The registry names a different checkout. The strict lookup
                # reads it while this saved route waits for the home receipt.
                slow_started.set()
                completed_after_ack.append(moved_acknowledged.wait(sources.remaining()))
                raise owner_asks.Unavailable("The unrelated direct read was held.")
            return mailboxes(sources, target, roots, **kwargs)

        def observe_receipt(sources, target, root, verb, args=(), **options):
            result = mailbox(sources, target, root, verb, args, **options)
            if target.key == "local" and root == str(self.home) and verb == "present" and args == ["--id", replies[0], "--owner-delivered"]:
                moved_acknowledged.set()
            return result

        with patch.object(owner_asks.watch, "destination_projects", gated_registry), \
                patch.object(owner_asks.Sources, "mailboxes", gated_mailboxes), \
                patch.object(owner_asks.Sources, "mailbox", observe_receipt), self.record_mailbox_reads() as reads:
            code, deliveries, diagnostics = self.observe_delivery()
        self.assertEqual(completed_after_ack, [True], diagnostics)
        self.assertEqual((code, deliveries["delivered"], [row["id"] for row in deliveries["undelivered"]]),
                         (1, replies[:2], held_notices), diagnostics)
        self.assertCountEqual(reads(), [str(moved), str(registered)])
        self.assertEqual([(row["re"], row["delivery_id"]) for row in self.box(moved, "to-lane") if row["kind"] == "answer"],
                         [(first, "C123:1.000002"), (second, "C123:1.000003")])
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"], replies[:2])

    def test_control_fallback_reuses_an_inflight_aliased_read(self):
        self.check_control_alias_overlap(refuse=False)

    def test_control_fallback_reuses_an_inflight_aliased_read_refusal(self):
        self.check_control_alias_overlap(refuse=True)

    def check_control_alias_overlap(self, *, refuse):
        old, moved_ask, moved_notice = self.owner_presentation(stable=True)
        origin, legacy_ask, legacy_notice = self.owner_presentation(stable=False, name="control",
                                                                     presenter="jarvis-" + "b" * 64,
                                                                     destination="ssh:fixture")
        moved, alias = self.root / "moved", self.root / "control-linked"
        old.rename(moved)
        self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit",
                      "--allow-empty", "-m", "fixture"], origin).check_returncode()
        self.command(["git", "worktree", "add", "-q", "-b", "linked", alias], origin).check_returncode()
        self.register(self.registry, self.home, moved)
        control_registry = self.root / "control-registry"
        self.register(control_registry, alias, main=origin)
        self.env["CONTROL_REGISTRY"] = str(control_registry)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_CONTROL_HOST="fixture"\n')
        self.ssh('#!/bin/sh\n'
                 'if [ "$2" = "kendex project list --json" ]; then exec cat "$CONTROL_REGISTRY"; fi\n'
                 'exec sh -c "$2"\n')
        replies = [self.queue_notice_reply(notice, index) for index, notice in enumerate((moved_notice, legacy_notice), start=2)]
        fallback_read = threading.Event()
        mailboxes, call = owner_asks.Sources.mailboxes, owner_asks.Sources.call

        def hold_direct_result(sources, target, roots, **kwargs):
            records = mailboxes(sources, target, roots, **kwargs)
            if target.key == "ssh:fixture" and kwargs.get("allow_missing") is not None:
                self.assertTrue(fallback_read.wait(sources.remaining()), "the registered read must return while direct proof is pending")
            return records

        def observe_fallback_read(sources, target, root, package, script, args=(), **kwargs):
            result = call(sources, target, root, package, script, args, **kwargs)
            if target.key == "ssh:fixture" and str(alias) in args:
                fallback_read.set()
            return result

        with patch.object(owner_asks.Sources, "mailboxes", hold_direct_result), \
                patch.object(owner_asks.Sources, "call", observe_fallback_read), self.record_mailbox_reads() as reads:
            if refuse:
                self.env["REFUSED_ROOT"] = str(origin)
                with Path(self.env["BASH_ENV"]).open("a") as startup:
                    startup.write('''
if [ "$PWD" = "$REFUSED_ROOT" ] && [ "${0##*/}" = lane-mail ] && [ "${1:-}" = owner-evidence ]; then
    exit 42
fi
''')
            code, deliveries, diagnostics = self.observe_delivery()

        expected = (1, [], [moved_notice, legacy_notice]) if refuse else (0, replies, [])
        self.assertEqual((code, deliveries["delivered"], sorted(row["id"] for row in deliveries["undelivered"])),
                         expected, diagnostics)
        self.assertCountEqual(reads(), [str(moved), str(origin)])
        if refuse:
            self.assertEqual([row["key"] for row in diagnostics], [["mailbox/lane-mail", "exit", "42"]] * 2)
        for root, ask in ((moved, moved_ask), (origin, legacy_ask)):
            answers = [row["re"] for row in self.box(root, "to-lane") if row["kind"] == "answer"]
            self.assertEqual(answers, [] if refuse else [ask])

    def test_stalled_write_leaves_another_destination_to_send_and_acknowledge(self):
        local, ask, local_notice = self.owner_presentation(stable=True)
        remote, _, remote_notice = self.owner_presentation(stable=True, name="remote", presenter="jarvis-" + "b" * 64,
                                                           destination="ssh:fixture")
        self.register(self.registry, self.home, local)
        registry = self.root / "remote-registry"
        self.register(registry, remote)
        self.env.update(REMOTE_REGISTRY=str(registry), WRITE_STARTED=str(self.root / "write-started"),
                        LOCAL_ORIGIN=str(local), JARVIS_OWNER_ASK_BUDGET="5")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        git = shlex.quote(shutil.which("git", path=self.env["PATH"]))
        self.executable("git", '#!/bin/sh\n'
                        'if [ "$1:$2:$3:$4" = "-C:$LOCAL_ORIGIN:rev-parse:--is-inside-work-tree" ]; then\n'
                        '  until [ -f "$WRITE_STARTED" ]; do sleep 0.05; done\n'
                        'fi\n'
                        f'exec {git} "$@"\n')
        self.ssh('#!' + BASH + '''
case "$2" in
    "kendex project list --json") exec cat "$REMOTE_REGISTRY" ;;
    "bash -s") touch "$WRITE_STARTED"; exec sleep 30 ;;
esac
exec "$BASH" -c "$2"
''')
        good = self.queue_notice_reply(local_notice, 2)
        stuck = self.queue_notice_reply(remote_notice, 3)
        result, deliveries = self.run_cli("deliver")
        self.assertEqual((result.returncode, deliveries["delivered"], [row["id"] for row in deliveries["undelivered"]]),
                         (1, [good], [stuck]), result.stderr)
        answer, = [row for row in self.box(local, "to-lane") if row["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"]), (ask, "C123:1.000002"))
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"], [good])

    def test_verified_reply_is_acknowledged_before_the_slack_witness_read(self):
        local, _, local_notice = self.owner_presentation(stable=True)
        remote, _, remote_notice = self.owner_presentation(stable=True, name="remote", presenter="jarvis-" + "b" * 64,
                                                           destination="ssh:fixture")
        self.register(self.registry, self.home, local)
        registry = self.root / "remote-registry"
        self.register(registry, remote)
        self.env["REMOTE_REGISTRY"] = str(registry)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh('#!' + BASH + '\nif [ "$2" = "kendex project list --json" ]; then exec cat "$REMOTE_REGISTRY"; fi\nexec "$BASH" -c "$2"\n')
        self.command([LANE_MAIL, "present", "--item", "overseer", "--id", remote_notice, "--presenter", remote_notice,
                      "--thread-url", "https://workspace.slack.com/archives/C123/p1000001", "--thread-ts", "1.000001"], self.home).check_returncode()
        reply = self.queue_notice_reply(local_notice, 2)
        witnesses = []

        def slack_witness(sources, package, script, args):
            self.assertEqual((package, script), ("slack", "slack"))
            witnesses.append([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"])
            sources.session.deadline = 0
            timeout = subprocess.TimeoutExpired("slack listen", 0)
            raise owner_asks.source_failure("slack/slack", "local", timeout)

        with patch.object(owner_asks.Sources, "caller", slack_witness):
            code, deliveries, diagnostics = self.observe_delivery()
        self.assertEqual((code, deliveries["delivered"], witnesses), (0, [reply], [[reply]]), diagnostics)

    def test_presented_delivery_reads_only_the_sources_with_pending_work(self):
        origin, ask, presenter = self.owner_presentation(stable=True)
        other, other_ask, other_presenter = self.owner_presentation(stable=True, name="other", presenter="jarvis-" + "b" * 64)
        unrelated = make_project(self.root / "unrelated")
        self.register(self.registry, self.home, origin, other, unrelated)
        parent = self.root / "parent"
        parent.write_text(json.dumps({"ts": "1.000001", "author": "bot", "excerpt": "Which option?",
                                      "envelope": presenter}))
        original = next(row for row in self.box(other, "to-overseer") if row["id"] == other_ask)
        issue_id, issue_url = "projected-issue", "https://linear.app/fixture/issue/FIX-1"
        # lane-mail's owner_projection_receipt appends this after the presentation.
        projection = {"id": other_ask + "-projection", "kind": "owner-projection", "at": original["at"],
                      "re": other_ask, "text": "", "origin": original["origin"],
                      "projection": {"key": issue_id, "binding": {"key": issue_id, "issue_id": issue_id,
                                                                  "url": issue_url}, "cause": None}}
        with (other / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as stream:
            stream.write(json.dumps(projection) + "\n")

        destination = origin
        for scenario in ("open", "saved", "moved", "settled"):
            delivery = None
            if scenario == "open":
                expected = [str(origin), str(other)]
            elif scenario == "saved":
                delivery = "C123:1.000002"
                expected = [str(origin), str(other)]
            elif scenario == "moved":
                destination = self.root / "moved"
                origin.rename(destination)
                make_project(origin)
                self.register(self.registry, self.home, origin, other, unrelated, destination)
                delivery = "C123:1.000003"
                expected = [str(origin), str(other), str(unrelated), str(destination)]
            else:
                for repo, ask_id in ((destination, ask), (other, other_ask)):
                    self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", ask_id], repo).check_returncode()
                result, closed = self.run_cli("deliver")
                self.assertEqual((result.returncode, len(closed["followups"])), (0, 2), result.stderr)
                expected = []
            reply = self.queue_presented_reply(parent, delivery) if delivery else None
            with self.subTest(scenario=scenario), self.record_mailbox_reads() as reads:
                code, result, diagnostics = self.observe_delivery()
                self.assertEqual((code, result["delivered"], result["undelivered"]),
                                 (0, [reply] if reply else [], []), diagnostics)
                self.assertCountEqual(reads(), expected)
                if scenario == "open":
                    self.assertEqual(len(result["followups"]), 1)
                    followup_id, = result["followups"]
                    followup, = [row for row in self.box(self.home, "to-overseer") if row["id"] == followup_id]
                    self.assertEqual((followup["ref"], followup["owner_followup"], followup["text"]),
                                     (other_presenter, "issue", f"[Owner Task issue]({issue_url})"))
                if reply:
                    answer, = [row for row in self.box(destination, "to-lane") if row.get("delivery_id") == delivery]
                    self.assertEqual(answer["re"], ask)

    def test_presented_delivery_resolves_linked_roots_and_preserves_legacy_paths(self):
        stable, stable_ask, stable_notice = self.owner_presentation(stable=True)
        legacy, legacy_ask, legacy_notice = self.owner_presentation(stable=False, name="legacy", presenter="jarvis-" + "b" * 64)
        aliases, parents = [], []
        for root, notice in ((stable, stable_notice), (legacy, legacy_notice)):
            linked = self.root / (root.name + "-linked")
            self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit",
                          "--allow-empty", "-m", "fixture"], root).check_returncode()
            self.command(["git", "worktree", "add", "-q", "-b", "linked", linked], root).check_returncode()
            aliases.append(entry(linked, main=root))
            parent = self.root / (root.name + "-parent")
            parent.write_text(json.dumps({"ts": "1.000001", "author": "bot", "excerpt": "Which option?",
                                          "envelope": notice}))
            parents.append(parent)
        unrelated = make_project(self.root / "unrelated")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh("#!/bin/sh\nexit 255\n")
        stable_reply, legacy_reply = (stable, stable_ask, parents[0]), (legacy, legacy_ask, parents[1])
        cases = (("linked", aliases, (stable_reply, legacy_reply), 2),
                 ("deregistered", aliases[:1], (legacy_reply,), 4))
        for scenario, registry, replies, first_stamp in cases:
            with self.subTest(scenario=scenario), self.record_mailbox_reads() as reads:
                self.registry.write_text(listing(self.home, unrelated, *registry))
                ids = [self.queue_presented_reply(parent, f"C123:1.00000{number}")
                       for number, (_, _, parent) in enumerate(replies, first_stamp)]
                code, result, diagnostics = self.observe_delivery()
                self.assertEqual((code, result["delivered"], result["undelivered"]), (0, ids, []), diagnostics)
                self.assertCountEqual(reads(), [str(stable), str(legacy)])
                for root, ask, _ in replies:
                    self.assertEqual(self.box(root, "to-lane")[-1]["re"], ask)

    def test_presented_delivery_attempts_an_unavailable_fallback_once(self):
        first, _, first_notice = self.owner_presentation(stable=True)
        second, _, second_notice = self.owner_presentation(stable=True, name="second", presenter="jarvis-" + "b" * 64)
        self.register(self.registry, self.home, first, second)
        for root in (first, second):
            (root / "tmp/lane-mail/overseer/to-overseer.jsonl").write_text("")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh("#!/bin/sh\nexit 255\n")
        collect = owner_asks.Sources.collect
        attempts = []

        def count_fallback(sources, *args, **kwargs):
            attempts.append(True)
            return collect(sources, *args, **kwargs)

        with patch.object(owner_asks.Sources, "collect", count_fallback):
            code, result, diagnostics = self.observe_delivery()
        self.assertEqual((code, [row["id"] for row in result["undelivered"]]), (1, [first_notice, second_notice]), diagnostics)
        self.assertEqual(attempts, [True])

    def test_close_id_alone_cannot_verify_a_conflicting_saved_ask(self):
        origin, ask, notice = self.closed_presentation(stable=True)
        original, claim = self.box(origin, "to-overseer")
        # The saved path now holds a different binding for the retained ID.
        claim["presenter"] = "jarvis-" + "b" * 64
        (origin / "tmp/lane-mail/overseer/to-overseer.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in (original, claim)))
        self.queue_notice_reply(notice, 2)

        result, deliveries = self.run_cli("deliver")

        self.assertEqual((result.returncode, deliveries["delivered"], deliveries["followups"],
                          [row["id"] for row in deliveries["undelivered"]]), (1, [], [], [notice]), result.stderr)
        self.assertFalse(any(row["re"] == ask and row["kind"] == "answer" for row in self.box(origin, "to-lane")))

    def queue_presented_reply(self, parent, delivery, text="Choose a."):
        return self.mail(self.home, "send", text, "--directive", "--delivery-id", delivery,
                         "--thread-ts", "1.000001", "--parent", str(parent))

    @contextmanager
    def record_mailbox_reads(self):
        startup = self.root / "record-mailbox-reads"
        startup.write_text('''(
if [ "${0##*/}" = lane-mail ] && [ "${1:-}" = owner-evidence ]; then
    printf '%s\\n' "$PWD" >> "$MAILBOX_READ_LOG"
elif [ "${0##*/}" = lane-mail ] && [ "${1:-}" = events ]; then
    previous=
    for arg; do
        if [ "$previous:$arg" = --box:to-overseer ]; then
            printf '%s\\n' "$PWD" >> "$MAILBOX_READ_LOG"
            break
        fi
        previous=$arg
    done
fi
)
''')
        log = self.root / "mailbox-reads"
        log.write_text("")
        with patch.dict(self.env, {"BASH_ENV": str(startup), "MAILBOX_READ_LOG": str(log)}):
            yield lambda: [root for root in log.read_text().splitlines() if root != str(self.home)]

    def delivery_with_expired_budget(self, read, expire_after):
        original = getattr(owner_asks.Sources, read)

        def expire(sources, *args, **kwargs):
            proof = original(sources, *args, **kwargs)
            if expire_after(*args, **kwargs):
                sources.session.deadline = 0
            return proof

        with patch.object(owner_asks.Sources, read, expire):
            return self.observe_delivery()

    def observe_delivery(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        args = argparse.Namespace(action="deliver", home=str(self.home))
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH), clear=True), \
                redirect_stdout(stdout), redirect_stderr(stderr):
            code = owner_asks.main(args, Session, Refusal)
        diagnostics = [json.loads(line.split("=", 1)[1]) for line in stderr.getvalue().splitlines()
                       if line.startswith("jarvis-session: owner-asks-failure=")]
        return code, json.loads(stdout.getvalue()), diagnostics

    def test_closed_presentation_stays_settled_at_the_deadline(self):
        origin, ask, presenter = self.closed_presentation(stable=True)
        parent = self.root / "parent"
        parent.write_text(json.dumps({"ts": "1.000001", "author": "bot", "excerpt": "Which option?",
                                      "envelope": presenter}))

        def repeat(read="mailboxes"):
            return self.delivery_with_expired_budget(read, lambda *args, **kwargs: kwargs.get("include_closes"))

        key = "C123:1.000002"
        reply = self.queue_presented_reply(parent, key)
        # Both the first unsent resolution and the real queued reply remain
        # pending when the grouped origin read consumes the pass's budget.
        for attempt in range(2):
            with self.subTest(attempt=attempt):
                code, result, diagnostics = repeat()
                self.assertEqual((code, result["delivered"], result["followups"], result["undelivered"]),
                                 (0, [], [], []), diagnostics)
                self.assertEqual([(row.get("reply"), row.get("followup"), row["presentation"])
                                  for row in diagnostics], [(reply, None, presenter), (None, "resolution", presenter)])
                self.assertFalse(any(row["kind"] == "owner-delivered" for row in self.box(self.home, "to-lane")))
                self.assertFalse(any(row["kind"] == "answer" for row in self.box(origin, "to-lane")))

        result, first = self.run_cli("deliver")
        self.assertEqual((result.returncode, first["delivered"], first["undelivered"]), (0, [reply], []), result.stderr)
        followup_id, = first["followups"]
        binding, = [row for row in self.box(self.home, "to-overseer") if row["id"] == followup_id]
        self.assertEqual((binding["ref"], binding["owner_followup"]), (presenter, "resolution"))
        answer, = [row for row in self.box(origin, "to-lane") if row["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"], answer["ask_status"], answer["text"]),
                         (ask, key, "closed", "Choose a."))

        # A moved mailbox can retain just the close and be registered through
        # a linked checkout at the path the original presentation saved.
        self.command(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit",
                      "--allow-empty", "-m", "fixture"], origin).check_returncode()
        moved = self.root / "moved"
        origin.rename(moved)
        self.command(["git", "worktree", "add", "-q", "-b", "linked", origin], moved).check_returncode()
        alias = entry(origin, main=moved)
        self.registry.write_text(listing(self.home, alias))
        box = moved / "tmp/lane-mail/overseer"
        (box / "to-overseer.jsonl").write_text("")
        compacted_reply = self.queue_presented_reply(parent, "C123:1.000003", "One more detail.")
        code, repeated, diagnostics = repeat("collect")
        self.assertEqual((code, repeated["delivered"], repeated["followups"], repeated["undelivered"]),
                         (0, [], [], []), diagnostics)
        record, = diagnostics
        self.assertEqual((record["key"], record["presentation"], record["reply"]),
                         (["owner-asks-deliver", "closed", "original-ask-missing"], presenter, compacted_reply))
        other, other_ask, other_notice = self.owner_presentation(stable=True, name="other", presenter="jarvis-" + "b" * 64)
        self.registry.write_text(listing(self.home, alias, other))
        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", other_ask], other).check_returncode()
        code, same_pass, diagnostics = self.observe_delivery()
        self.assertEqual((code, same_pass["delivered"], same_pass["undelivered"]), (0, [], []), diagnostics)
        self.assertEqual(len(same_pass["followups"]), 1)
        followup_id, = same_pass["followups"]
        followup, = [row for row in self.box(self.home, "to-overseer") if row["id"] == followup_id]
        self.assertEqual((followup["ref"], followup["owner_followup"]), (other_notice, "resolution"))
        self.assertEqual([row["re"] for row in self.box(self.home, "to-lane") if row["kind"] == "owner-delivered"],
                         [reply])
        # Absence at the saved route proves no closure.
        (box / "to-lane.jsonl").write_text("")
        code, unread, diagnostics = repeat("collect")
        self.assertEqual((code, [row["id"] for row in unread["undelivered"]]), (1, [presenter]), diagnostics)

    def test_legacy_close_stays_settled_when_resolution_write_reaches_deadline(self):
        origin, _, presenter = self.closed_presentation(stable=False)
        code, result, diagnostics = self.delivery_with_expired_budget("mailboxes",
            lambda target, roots, **kwargs: str(origin) in roots and kwargs.get("include_closes"))
        self.assertEqual((code, result["followups"], result["undelivered"]), (0, [], []), diagnostics)
        self.assertEqual([(row.get("followup"), row["presentation"]) for row in diagnostics],
                         [("resolution", presenter)])

    def untrusted_runtime(self, checkout):
        scripts = checkout / ".agents/skills/orch/scripts"
        scripts.unlink()
        scripts.mkdir()
        stamp = checkout / "ran-untrusted-orch"
        runtime = scripts / "orch-runtime"
        proved = json.dumps({"ok": True, "result": {
            "retention": "proved", "inventory": "complete", "watches": [], "causes": []}})
        runtime.write_text(f"#!/bin/sh\ntouch '{stamp}'\nprintf '%s\\n' '{proved}'\n")
        runtime.chmod(0o755)
        return stamp

    def remote_origin(self, name):
        """An overseer checkout registered at the ssh:fixture destination."""
        origin = make_project(self.root / name)
        registry = self.root / "remote-registry"
        self.register(registry, origin)
        self.env["REMOTE_REGISTRY"] = str(registry)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh('#!' + BASH + '\nset -euo pipefail\n'
                        '[ "$1" = fixture ] || exit 96\n'
                        'if [ "$2" = "kendex project list --json" ]; then cat "$REMOTE_REGISTRY"; exit; fi\n'
                        'exec "$BASH" -c "$2"\n')
        return origin, registry

    @staticmethod
    def orch_runtime_key():
        """The build key agent-runtime's key.sh gives the caller's own orch runtime sources."""
        skills = LIB.parents[2]
        result = subprocess.run(["bash", "-c", 'refuse() { exit 1; }; . "$1"; agent_runtime_key "$2"', "key",
                                 str(skills / "agent-runtime/scripts/lib/key.sh"), str(skills / "orch/runtime")],
                                capture_output=True, text=True, timeout=60, check=True)
        return result.stdout.strip()

    def test_unproved_origin_retention_keeps_delegated_presentation_held(self):
        origin, registry = self.remote_origin("remote-overseer")
        stamp = self.untrusted_runtime(origin)
        # The fixture SSH process runs as the scratch account with an
        # agent-runtime cache of its own; the caller's holds the built
        # runtime throughout. The checkout's own wrapper lies.
        ask = self.mail(origin, "ask", "Should this safe step go ahead?", "--to", "owner",
                        "--options", "yes,no", "--recommend", "no", "--effect", "none", "--wait", "0")
        original = self.box(origin, "to-overseer")
        source_ref = json.dumps(["mailbox", original[-1]["origin"], ask], separators=(",", ":"))
        args = ("--destination", "ssh:fixture", "--root", origin, "--id", ask)
        key = self.orch_runtime_key()
        built = Path(self.env["AGENT_RUNTIME_CACHE"]) / "bin" / ("orch-runtime-" + key)
        runtime = Path(self.env["REMOTE_CACHE"]) / "bin" / ("orch-runtime-" + key)
        runtime.parent.mkdir(parents=True)
        cause = "watch-cleanup-unproved cause=presentation-retention-incompatible"
        proof = {"ok": True, "result": {
            "inventory": "complete", "retention": "unproved",
            "watches": [{"pid": 42, "retention": "unproved", "cause": cause}],
            "causes": [f"{cause} pid=42"]}}
        for name, output, failure, held in (
            ("missing runtime", None, ["owner-asks-retention", "refusal", "runtime-absent"],
             {"sourceRef": source_ref, "missingRuntime": "orch-runtime-" + key}),
            ("incompatible cleanup", json.dumps(proof), ["owner-asks-retention", "unproved"], {"sourceRef": source_ref}),
            ("invalid reply", "{", ["owner-asks-retention", "invalid-reply"], {"sourceRef": source_ref}),
        ):
            with self.subTest(name=name):
                if output is not None:
                    self.env["RETENTION_REPLY"] = output
                    runtime.write_text('#!/bin/sh\nprintf "%s\\n" "$RETENTION_REPLY"\n')
                    runtime.chmod(0o755)
                result, receipt = self.run_cli("present", None, None, *args, "--reserved")
                self.assertEqual((result.returncode, receipt["kind"]), (1, "unavailable"), result.stderr)
                self.assertEqual({field: receipt.get(field) for field in ("sourceRef", "missingRuntime")},
                                 dict({"missingRuntime": None}, **held))
                records = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                           if line.startswith("jarvis-session: owner-asks-failure=")]
                record, = records
                self.assertEqual((record["key"], record["destination"], record["root"]),
                                 (failure, "ssh:fixture", str(origin)))
                if name == "incompatible cleanup":
                    self.assertEqual(record["causes"], [f"{cause} pid=42"])
                pending = self.command([LANE_MAIL, "pending", "--item", "overseer", "--to", "owner"], origin)
                pending.check_returncode()
                standing = json.loads(pending.stdout)
                self.assertEqual((standing["id"], standing.get("reserved"), standing.get("presentation")),
                                 (ask, True, None))
                self.assertEqual(self.box(self.home, "to-overseer"), [])
                self.assertFalse(stamp.exists())
        # The account's cache holds the build of the caller's own sources.
        self.env["REMOTE_CACHE"] = str(self.root / "built-account-cache")
        (self.root / "built-account-cache/bin").mkdir(parents=True)
        (self.root / "built-account-cache/bin" / built.name).symlink_to(built)
        result, receipt = self.run_cli("present", None, None, *args, "--reserved")
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        notice, = self.box(self.home, "to-overseer")
        self.assertEqual(notice["presentation"]["route"], {"destination": "ssh:fixture", "root": str(origin),
                                                           "ask": ask, "origin": original[-1]["origin"]})
        self.assertFalse(stamp.exists())
        self.register(registry)
        result, receipt = self.run_cli("present", None, None, *args)
        self.assertEqual((result.returncode, receipt["kind"]), (1, "unavailable"), result.stderr)
        self.assertIn("not registered", receipt["cause"])
        self.assertFalse(stamp.exists())

    def cached_retention_reader(self, key, version, *, modified, reply=None, status=0):
        binary = Path(self.env["REMOTE_CACHE"]) / "bin" / ("orch-runtime-" + key)
        binary.parent.mkdir(parents=True, exist_ok=True)
        if reply is None:
            reply = json.dumps({"ok": True, "result": {
                "inventory": "complete", "retention": "proved", "watches": [], "causes": []}})
        binary.write_text(
            '#!/bin/sh\n'
            f'if [ "$*" = version ]; then printf "%s\\n" {shlex.quote(json.dumps(version))}; exit; fi\n'
            '[ "$#" = 5 ] && [ "$1 $2 $3 $4" = "--no-private-env watch retention --mail-root" ] || exit 98\n'
            f'printf "%s\\n" {shlex.quote(reply)}\nexit {status}\n')
        binary.chmod(0o755)
        os.utime(binary, (modified, modified))

    def remote_retention_ask(self):
        origin, _ = self.remote_origin("remote-retention")
        ask = self.mail(origin, "ask", "Should this safe step go ahead?", "--to", "owner",
                        "--options", "yes,no", "--recommend", "no", "--effect", "none", "--wait", "0")
        original, = self.box(origin, "to-overseer")
        command = [LIB.parents[2] / "orch/scripts/orch-runtime", "version"]
        runtime = self.command(command, self.home)
        runtime.check_returncode()
        return origin, ask, original["origin"], json.loads(runtime.stdout)

    def test_newest_compatible_origin_reader_presents_the_ask(self):
        origin, ask, origin_id, version = self.remote_retention_ask()
        incompatible = copy.deepcopy(version)
        incompatible["result"]["read_compatibility"] += "0"
        self.cached_retention_reader("a" * 64, version, modified=1, reply="{")
        self.cached_retention_reader("b" * 64, version, modified=2)
        self.cached_retention_reader("c" * 64, incompatible, modified=3, reply="{")

        result, receipt = self.run_cli("present", None, None, "--destination", "ssh:fixture",
                                       "--root", origin, "--id", ask, "--reserved")
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        notice, = self.box(self.home, "to-overseer")
        self.assertEqual(notice["presentation"]["route"],
                         {"destination": "ssh:fixture", "root": str(origin), "ask": ask, "origin": origin_id})

    def test_older_origin_reader_must_prove_retention(self):
        origin, ask, origin_id, version = self.remote_retention_ask()
        source_ref = json.dumps(["mailbox", origin_id, ask], separators=(",", ":"))
        # A failed retention check must hold the ask even when another build would prove it.
        self.cached_retention_reader("a" * 64, version, modified=1)
        unproved = json.dumps({"ok": True, "result": {
            "inventory": "complete", "retention": "unproved", "watches": [],
            "causes": ["watch-cleanup-unproved"]}})
        for name, reply, status, key in (
            ("unproved", unproved, 0, ["unproved"]),
            ("unreadable", "{", 0, ["invalid-reply"]),
            ("failed", None, 42, ["exit", "42"]),
        ):
            with self.subTest(name=name):
                self.cached_retention_reader("b" * 64, version, modified=2, reply=reply, status=status)
                result, receipt = self.run_cli("present", None, None, "--destination", "ssh:fixture",
                                               "--root", origin, "--id", ask, "--reserved")
                self.assertEqual((result.returncode, receipt["kind"], receipt["sourceRef"]),
                                 (1, "unavailable", source_ref), result.stderr)
                self.assertNotIn("missingRuntime", receipt)
                record, = failure_records(result.stderr)
                self.assertEqual((record["key"], record["destination"], record["root"]),
                                 (["owner-asks-retention", *key], "ssh:fixture", str(origin)))
                self.assertEqual(self.box(self.home, "to-overseer"), [])

    def test_closed_original_has_no_manual_presentation_route(self):
        origin, _ = self.remote_origin("closing-overseer")
        ask = self.mail(origin, "ask", "Should this safe step go ahead?", "--to", "owner",
                        "--options", "yes,no", "--recommend", "no", "--effect", "none", "--wait", "0")
        runtime = Path(self.env["REMOTE_CACHE"]) / "bin" / ("orch-runtime-" + self.orch_runtime_key())
        runtime.parent.mkdir(parents=True)
        # Close by the real deadline route after Jarvis has read pending.
        close = [str(LANE_MAIL), "resolve", "--item", "overseer", "--id", ask, "--default"]
        runtime.write_text(f"#!/bin/sh\nset -e\ncd {shlex.quote(str(origin))}\n{shlex.join(close)}\nexit 1\n")
        runtime.chmod(0o755)
        args = ("--destination", "ssh:fixture", "--root", origin, "--id", ask, "--reserved")
        for phase in ("closes during retention", "closed at the initial read"):
            with self.subTest(phase=phase):
                result, receipt = self.run_cli("present", None, None, *args)
                self.assertEqual((result.returncode, receipt["kind"]), (1, "unavailable"), result.stderr)
                self.assertNotIn("sourceRef", receipt)
                records = [json.loads(line.split("=", 1)[1]) for line in result.stderr.splitlines()
                           if line.startswith("jarvis-session: owner-asks-failure=")]
                self.assertEqual([record["key"] for record in records],
                                 [["mailbox/lane-mail", "refusal", "resolved-already"]])
                self.assertEqual(self.box(self.home, "to-overseer"), [])

    def owner_pictures(self, root):
        reports = root / "tmp/progress-reports"
        reports.mkdir(parents=True, exist_ok=True)
        image = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aR0cAAAAASUVORK5CYII=")
        pictures = []
        for name, caption in (("first.png", "Before"), ("second.png", "After")):
            path = reports / name
            path.write_bytes(image)
            pictures.append({"path": str(path), "caption": caption})
        manifest = root / "tmp/pictures.json"
        manifest.write_text(json.dumps(pictures))
        return manifest, pictures

    def test_a_held_asks_copy_is_its_one_owner_list_entry(self):
        origin, _ = self.remote_origin("held-overseer")
        ask = self.mail(origin, "ask", "Which archive should we use?", "--to", "owner", "--options", "a,b", "--reserved")
        result, held = self.run_cli("present", None, None, "--destination", "ssh:fixture", "--root", origin, "--id", ask)
        self.assertEqual((result.returncode, held["kind"]), (1, "unavailable"), result.stderr)
        result, page = self.run_cli()
        self.assertEqual([row["what"] for row in page["rows"]], ["Which archive should we use?"], result.stderr)
        manifest, pictures = self.owner_pictures(self.home)
        copy_id = self.mail(self.home, "ask", "Passed on: which archive should we use?", "--to", "owner",
                            "--options", "a,b", "--reserved", "--source-ref", held["sourceRef"], "--pictures", manifest)
        result, page = self.run_cli()
        self.assertEqual([row["what"] for row in page["rows"]], ["Passed on: which archive should we use?"], result.stderr)
        copy_ask, = [row for row in self.box(self.home, "to-overseer") if row["id"] == copy_id]
        self.assertEqual((copy_ask["source_ref"], copy_ask["pictures"]), (held["sourceRef"], pictures))
        pending = self.command([LANE_MAIL, "pending", "--item", "overseer", "--to", "owner"], origin)
        self.assertEqual((pending.returncode, json.loads(pending.stdout)["id"]), (0, ask), pending.stderr)

        question = "Another remote question"
        self.mail(origin, "ask", question, "--to", "owner", "--options", "a,b", "--reserved")
        git_cause = "fatal: detected dubious ownership in repository"
        self.registry.write_text(listing(entry(self.home, "git-unclassified", cause=git_cause)))
        for action, field in (("list", "what"), ("render", "question")):
            with self.subTest(action=action):
                self.elapse_window()
                result, partial = self.run_cli(action)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(partial["activeCount"], 2)
                self.assertCountEqual([row[field] for row in partial["rows"]], [question, "Passed on: which archive should we use?"])
                record, _ = failure_records(result.stderr)
                self.assertEqual((record["destination"], record["key"]),
                                 ("local", ["project-list", "registration-unreadable", "git-unclassified"]))
                self.assertIn(git_cause, record["detail"])

        with self.held_mailbox(self.home), patch.dict(self.env, {"JARVIS_OWNER_ASK_BUDGET": "4"}):
            result, partial = self.run_cli()
            self.assertEqual(result.returncode, 0, result.stderr)
            row, = partial["rows"]
            self.assertEqual(row["what"], question)
            self.assertFalse(row["actions"]["done"]["allowed"])
            result, receipt = self.act_cli("done", row, "home-unread")
            self.assertEqual((result.returncode, receipt.get("kind")), (0, "refused"), result.stderr)
        self.assertFalse(any(row["kind"] == "answer" for row in self.box(origin, "to-lane")))

    def slack_fixture(self):
        port = self.root / "slack-port"
        process = subprocess.Popen([sys.executable, str(REPO / "skills/slack/tests/lib/fake_slack.py"),
                                    "--port-file", str(port), "--token", "bot-fixture",
                                    "--app-token", "app-fixture", "--user", "owner@example.test=U001"],
                                   env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(process.wait, timeout=5)
        self.addCleanup(process.terminate)
        end = time.monotonic() + 5
        while not port.exists() and process.poll() is None and time.monotonic() < end:
            time.sleep(0.02)
        base = "http://127.0.0.1:" + port.read_text().strip()
        self.env.update(SLACK_API_URL=base, SLACK_BOT_TOKEN="bot-fixture", SLACK_OWNERS="owner@example.test",
                        XDG_CONFIG_HOME=str(self.root / "config"),
                        KENDEX_USER_HANDLE="owner", SLACK_POLL_SECONDS="1")
        slack = LIB.parents[2] / "slack/scripts/slack"
        def relay(*arguments, expected=0):
            result = self.command([slack, *arguments, "--root", self.home], self.home)
            self.assertEqual(result.returncode, expected, result.stderr + result.stdout)
            return result
        def control(path, body=None):
            data = None if body is None else json.dumps(body).encode()
            with urlopen(Request(base + "/_test/" + path, data, {"Content-Type": "application/json"}), timeout=5) as response:
                return json.load(response)
        relay("setup")
        relay("listen", "--once")
        channel = json.loads((self.home / "tmp/slack/binding.json").read_text())["channel"]
        return relay, control, channel

    def project_owner_ask(self, origin, ask_id, *, issue="fixture-projected-issue",
                          url="https://linear.app/fixture/issue/FIX-1", **binding):
        ask = next(row for row in self.box(origin, "to-overseer") if row["id"] == ask_id)
        projection = {"id": ask_id + "-projection", "kind": "owner-projection", "at": ask["at"],
                      "re": ask_id, "text": "", "origin": ask["origin"],
                      "projection": {"key": issue, "binding": {"key": issue, "issue_id": issue, "url": url, **binding}}}
        with (origin / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as stream:
            stream.write(json.dumps(projection) + "\n")
        return url

    def test_remote_pictures_do_not_read_the_home_hosts_same_paths(self):
        origin, _ = self.remote_origin("remote-picture-source")
        runtime = "orch-runtime-" + self.orch_runtime_key()
        remote_bin = Path(self.env["REMOTE_CACHE"]) / "bin"
        remote_bin.mkdir(parents=True)
        (remote_bin / runtime).symlink_to(Path(self.env["AGENT_RUNTIME_CACHE"]) / "bin" / runtime)
        manifest, pictures = self.owner_pictures(origin)
        relay, control, channel = self.slack_fixture()
        ask = self.mail(origin, "ask", "Which remote preview should ship?", "--to", "owner",
                        "--options", "yes,no", "--reserved", "--pictures", manifest)
        result, receipt = self.run_cli("present", None, None, "--destination", "ssh:fixture",
                                       "--root", origin, "--id", ask)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        notice, = self.box(self.home, "to-overseer")
        self.assertEqual(notice["presentation"]["question"]["pictures"], pictures)
        relay("listen", "--once")
        relay("listen", "--once")
        messages = control("state")["messages"][channel]
        post, = [message for message in messages if "Which remote preview" in message["text"]]
        unavailable, = [message for message in messages if message.get("thread_ts") == post["ts"]]
        for picture in pictures:
            self.assertIn(Path(picture["path"]).name, unavailable["text"])
        self.assertFalse(any(message.get("files") for message in messages))
        self.assertEqual(control("state")["uploads"], {})

    def test_stopped_session_retains_delegated_ask_and_thread(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        manifest, pictures = self.owner_pictures(origin)
        ask = self.mail(origin, "ask", "Read the monitor test.", "--to", "owner", "--ask-type", "task",
                        "--do", "Read the monitor test.", "--evidence", "The monitor's status.", "--pictures", manifest)
        runtime = LIB.parents[2] / "orch/scripts/orch-runtime"
        for checkout in (origin, self.home):
            result = self.command([runtime, "--no-private-env", "watch", "retention", "--mail-root", checkout], self.home)
            self.assertEqual(result.returncode, 0, result.stderr)
            proof = json.loads(result.stdout)["result"]
            self.assertEqual((proof["retention"], proof["inventory"], proof["watches"]), ("proved", "complete", []), proof)
        args = ("--destination", "local", "--root", origin, "--id", ask)
        stamp = self.untrusted_runtime(origin)
        relay, control, channel = self.slack_fixture()
        result, receipt = self.run_cli("present", None, None, *args)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        notice, = self.box(self.home, "to-overseer")
        self.assertEqual(notice["presentation"]["question"]["pictures"], pictures)
        Path(pictures[1]["path"]).unlink()
        relay("listen", "--once")
        messages = control("state")["messages"][channel]
        post, = [message for message in messages if "Read the monitor test." in message["text"]]
        group, = [message for message in messages if message.get("files")]
        self.assertEqual([file["title"] for file in group["files"]], ["first.png"])
        self.assertEqual(group["thread_ts"], post["ts"])
        self.assertIn("second.png", group["text"])
        self.assertIn("The monitor's status.", post["text"])
        claim, = [row for row in self.box(origin, "to-overseer") if row["kind"] == "owner-presentation"]
        self.assertFalse(claim["reserved"])
        home_mail = self.box(self.home, "to-overseer")
        result, again = self.run_cli("present", None, None, *args, "--reserved")
        self.assertEqual((result.returncode, again["kind"], again["delivery"]), (0, "already-presented", "confirmed"), result.stderr)
        records = [row for row in self.box(origin, "to-overseer") if row.get("re") == ask
                   and row["kind"] in ("owner-presentation", "reservation")]
        self.assertEqual([row["kind"] for row in records], ["owner-presentation", "reservation"])
        self.assertEqual(records[0], claim)
        self.assertEqual(self.box(self.home, "to-overseer"), home_mail)

        original, = [row for row in self.box(origin, "to-overseer") if row["kind"] == "ask"]
        record = {"id": "clarification", "kind": "owner-clarification", "re": ask, "at": original["at"], "text": "",
                  "clarification": {"delivery_id": "linear:bare-close", "cause": "closed-without-answer",
                                    "text": "What did you decide or do?", "restored": True}}
        with (origin / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as stream:
            stream.write(json.dumps(record) + "\n")
        result, clarified = self.run_cli("deliver")
        self.assertEqual((result.returncode, len(clarified["followups"])), (0, 1), result.stderr)
        self.assertEqual(clarified["bindings"], [ask])
        mail = LIB.parents[2] / "mailbox/scripts/lane-mail"
        pending = self.command([mail, "pending", "--item", "overseer", "--to", "owner"], origin)
        self.assertEqual(pending.returncode, 0, pending.stderr)
        binding = json.loads(pending.stdout)["presentation"]
        self.assertEqual((binding["thread"], binding["thread_ts"]), (again["thread"], post["ts"]))
        relay("listen", "--once")
        relay("listen", "--once")
        clarification, = [message for message in control("state")["messages"][channel]
                           if message["text"] == "What did you decide or do?"]
        self.assertEqual(clarification["thread_ts"], post["ts"])
        self.assertEqual([row for row in control("state")["messages"][channel] if row.get("files")], [group])
        result, page = self.run_cli()
        self.assertEqual((result.returncode, page["activeCount"]), (0, 1), result.stderr)

        moved = self.root / "moved-origin"
        origin.rename(moved)
        origin = moved
        self.register(self.registry, self.home)
        moved_registry = self.root / "moved-registry"
        self.register(moved_registry, origin)
        self.env["REMOTE_REGISTRY"] = str(moved_registry)
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_REMOTE_HOSTS="fixture"\n')
        self.ssh('#!' + BASH + '\nset -euo pipefail\n'
                        '[ "$1" = fixture ] || exit 96\n'
                        'if [ "$2" = "kendex project list --json" ]; then cat "$REMOTE_REGISTRY"; exit; fi\n'
                        'exec "$BASH" -c "$2"\n')
        result, moved_receipt = self.run_cli("present", None, None,
                                            "--destination", "ssh:fixture", "--root", origin, "--id", ask)
        self.assertEqual((result.returncode, moved_receipt["kind"], moved_receipt["thread"]),
                         (0, "already-presented", again["thread"]), result.stderr)
        self.assertFalse((moved / stamp.name).exists())

        owner = control("message", {"channel": channel, "user": "U001", "thread_ts": post["ts"], "text": "Monitor is on."})
        relay("listen", "--once")
        result, delivered = self.run_cli("deliver")
        self.assertEqual((result.returncode, len(delivered["delivered"])), (0, 1), result.stderr)
        answer, = [row for row in self.box(origin, "to-lane") if row["kind"] == "answer"]
        self.assertEqual((answer["re"], answer["delivery_id"], answer["text"]), (ask, channel + ":" + owner["ts"], "Monitor is on."))
        self.command([mail, "resolve", "--item", "overseer", "--id", ask, "--answer-id", answer["id"]], origin).check_returncode()
        result, closed = self.run_cli("deliver")
        self.assertEqual((result.returncode, len(closed["followups"]), closed["delivered"]), (0, 1, []), result.stderr)
        relay("listen", "--once")
        result, replayed = self.run_cli("deliver")
        self.assertEqual((result.returncode, replayed["followups"], replayed["delivered"]), (0, [], []), result.stderr)
        marks = [json.loads(line) for line in (self.home / "tmp/slack/journal.jsonl").read_text().splitlines()]
        self.assertEqual([row["source"] for row in marks if row["t"] == "resolved"], closed["followups"])
        followup, = [message for message in control("state")["messages"][channel] if message["text"] == "This ask is complete."]
        self.assertEqual(followup["thread_ts"], post["ts"])
        late = control("message", {"channel": channel, "user": "U001", "thread_ts": post["ts"], "text": "Second detail."})
        relay("listen", "--once")
        result, arrived = self.run_cli("deliver")
        self.assertEqual((result.returncode, len(arrived["delivered"]), arrived["followups"]), (0, 1, []), result.stderr)
        late_answer, = [row for row in self.box(origin, "to-lane") if row.get("delivery_id") == channel + ":" + late["ts"]]
        self.assertEqual((late_answer["re"], late_answer["ask_status"], late_answer["text"]), (ask, "closed", "Second detail."))

    def test_replacement_continues_the_original_slack_thread_when_one_exists(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        relay, control, channel = self.slack_fixture()

        def question(text, *args):
            return self.mail(origin, "ask", text, "--to", "owner", "--options", "yes,no", "--reserved", *args)

        def present(ask):
            result, receipt = self.run_cli("present", None, None, "--destination", "local", "--root", origin, "--id", ask)
            self.assertEqual(result.returncode, 0, result.stderr)
            return receipt

        def deliver():
            result, receipt = self.run_cli("deliver")
            self.assertEqual((result.returncode, receipt["undelivered"]), (0, []), result.stderr)
            return receipt

        def messages():
            return control("state")["messages"][channel]

        def post(text):
            posted, = [message for message in messages() if text in message["text"]]
            return posted

        def reply(root, text):
            return control("message", {"channel": channel, "user": "U001", "thread_ts": root, "text": text})["ts"]

        original = question("Use the original monitor?")
        present(original)
        relay("listen", "--once")
        root = post("Use the original monitor?")["ts"]
        answered = reply(root, "The original monitor is on.")
        relay("listen", "--once")
        self.assertEqual(len(deliver()["delivered"]), 1)
        queued = reply(root, "It also covers alerts.")
        relay("listen", "--once")

        intermediate = question("Use the spare monitor?", "--replaces", original)
        replacement = question("Use the backup monitor?", "--replaces", intermediate)
        receipt = present(replacement)
        self.assertEqual(receipt["delivery"], "unconfirmed")
        delayed = reply(root, "The alerts are quiet.")
        control("fault", {"method": "conversations.replies", "ts": root, "error": "not_in_channel"})
        control("fault", {"method": "chat.postMessage", "accepted": True, "error": "internal_error"})
        relay("listen", "--once")
        new_post = post("Use the backup monitor?")
        unconfirmed = deliver()
        relay("listen", "--once")
        confirmed = deliver()
        control("fault", {"method": "chat.postMessage", "accepted": True, "error": "internal_error"})
        relay("listen", "--once")
        followup_id, = confirmed["followups"]
        status_path = self.home / "tmp/slack/status.json"
        self.assertIn(followup_id, json.loads(status_path.read_text())["unknown"])
        repeated = deliver()
        relay("listen", "--once")

        with self.subTest("follow-up waits for confirmation and posts once"):
            self.assertEqual((len(unconfirmed["delivered"]), unconfirmed["followups"],
                              len(confirmed["followups"]), repeated["followups"]), (1, [], 1, []))
        with self.subTest("replacement placement"):
            self.assertEqual(new_post.get("thread_ts"), root)
        with self.subTest("replacement follow-up"):
            updates = [message for message in messages()
                       if message.get("bot_id") and message.get("thread_ts") == root and message["ts"] != new_post["ts"]]
            self.assertEqual(len(updates), 1)
            replacement_url = (f"https://workspace.slack.com/archives/{channel}/p{new_post['ts'].replace('.', '')}"
                               f"?thread_ts={root}&cid={channel}")
            self.assertIn("replaced", updates[0]["text"].lower())
            self.assertIn(replacement_url, updates[0]["text"])
            self.assertEqual(present(replacement)["thread"], replacement_url)
            status = json.loads(status_path.read_text())
            self.assertNotIn(followup_id, status["unknown"])
            self.assertEqual(status["open_asks"], [receipt["presentation"]["presenter"]])

        latest = reply(root, "Use the backup.")
        relay("listen", "--once")
        self.assertEqual(len(deliver()["delivered"]), 1)
        replies = [(row["delivery_id"], row["re"]) for row in self.box(origin, "to-lane") if row["kind"] == "answer"]
        self.assertEqual(replies, [(f"{channel}:{stamp}", ask) for stamp, ask in
                                   ((answered, original), (queued, original), (delayed, original), (latest, replacement))])

        terminal = question("Use the terminal monitor?", "--replaces", replacement)
        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", terminal], origin).check_returncode()
        self.assertEqual(len(deliver()["followups"]), 1)
        relay("listen", "--once")
        terminal_notices = [message for message in messages() if message["text"] == "This ask was replaced by a newer question."]
        self.assertEqual([message.get("thread_ts") for message in terminal_notices], [root])
        self.assertEqual(json.loads((self.home / "tmp/slack/status.json").read_text())["open_asks"], [])

        predecessor_outcomes = (
            ("unpresented", None, False, 0),
            ("unknown", "internal_error", False, 0),
            ("refused", "service_unavailable", False, 1),
            ("accepted", "internal_error", True, 0),
        )
        for name, error, accepted, expected in predecessor_outcomes:
            with self.subTest(predecessor=name), patch.dict(self.env, SLACK_INBOUND="queue"):
                original_text = f"Original {name} question?"
                replacement_text = f"Replacement for {name}?"
                unseen = question(original_text)
                if error:
                    present(unseen)
                    control("fault", {"method": "chat.postMessage", "error": error, "accepted": accepted})
                    relay("listen", "--once", expected=expected)
                fresh = question(replacement_text, "--replaces", unseen)
                present(fresh)
                relay("listen", "--once")
                originals = [message["ts"] for message in messages() if original_text in message["text"]]
                self.assertEqual(len(originals), int(accepted))
                self.assertEqual(post(replacement_text).get("thread_ts"), originals[0] if accepted else None)

    def test_closed_replacement_waits_for_post_outcome_before_settling_original(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        relay, control, channel = self.slack_fixture()
        status_path = self.home / "tmp/slack/status.json"

        def question(text, *args):
            return self.mail(origin, "ask", text, "--to", "owner", "--options", "yes,no", "--reserved", *args)

        def present(ask):
            result, receipt = self.run_cli("present", None, None, "--destination", "local", "--root", origin, "--id", ask)
            self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
            return receipt["presentation"]["presenter"]

        def deliver(*presenters):
            result, receipt = self.run_cli("deliver")
            self.assertEqual((result.returncode, receipt["undelivered"]), (0, []), result.stderr)
            return [row["id"] for row in self.box(self.home, "to-overseer")
                    if row["id"] in receipt["followups"] and row["ref"] in presenters]

        def poll_after_horizon():
            # Advance the production relay's clock and compact as it would
            # after rollover, including an unresolved accepted-post record.
            code = """import sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from relay import Relay
from settings import load
from store import compact
from verbs import api_for
settings = load()
now = time.time() + 86402
root = Path(sys.argv[2])
compact(root, settings.horizon(now))
sys.exit(Relay([root], settings, api_for(settings), clock=lambda: now).run(True))
"""
            skills = LIB.parents[2]
            lib = skills / "slack/scripts/lib"
            result = self.command([sys.executable, "-B", "-c", code, lib, self.home],
                                  self.home, env={**self.env, "SLACK_THREAD_DAYS": "1",
                                                  "SLACK_ORCH_DIR": str(skills / "orch"),
                                                  "SLACK_LINEAR_DIR": str(skills / "linear")})
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)

        def check_failed_read(path, refusal, presenter, *, malformed=None):
            saved = path.with_suffix(".saved")
            path.rename(saved)
            try:
                if malformed is not None:
                    empty = relay("listen", "--presentation-threads")
                    self.assertEqual(json.loads(empty.stdout), {})
                    path.write_text(malformed)
                failed = relay("listen", "--presentation-threads", expected=2)
                self.assertTrue(failed.stderr.startswith(f"slack: {refusal}="), failed.stderr)
                result, receipt = self.run_cli("deliver")
                self.assertEqual((result.returncode, receipt["followups"]), (1, []), result.stderr)
                self.assertEqual([row["id"] for row in receipt["undelivered"]], [presenter], receipt)
                self.assertIn(f"slack: {refusal}=", result.stderr)
            finally:
                saved.replace(path)

        for outcome in ("withdrawn", "answered", "projected-answer", "projected-withdrawal", "accepted", "reset"):
            with self.subTest(outcome=outcome):
                original_text = f"Use the original setting for {outcome}?"
                original = question(original_text)
                presenter = present(original)
                relay("listen", "--once")
                initial, = [message for message in control("state")["messages"][channel] if original_text in message["text"]]
                root = initial["ts"]

                replacement_text = f"Use the revised setting for {outcome}?"
                replacement = question(replacement_text, "--replaces", original)
                issue_url = self.project_owner_ask(origin, replacement) if outcome.startswith("projected-") else None
                successor = present(replacement)
                accepted = outcome in ("accepted", "reset")
                if accepted:
                    control("fault", {"method": "chat.postMessage", "accepted": True, "error": "internal_error"})
                    relay("listen", "--once")
                resolve = [LANE_MAIL, "resolve", "--item", "overseer", "--id", replacement]
                if outcome in ("answered", "projected-answer"):
                    answer = self.mail(origin, "send", "Use the revised setting.", "--re", replacement, "--sender", "owner")
                    resolve += ["--answer-id", answer]
                self.command(resolve, origin).check_returncode()
                resolution, = deliver(presenter, successor)
                self.assertEqual([row["ref"] for row in self.box(self.home, "to-overseer") if row["id"] == resolution],
                                 [successor])

                if outcome == "reset":
                    self.assertIn(successor, json.loads(status_path.read_text())["unknown"])
                    posted = [message for message in control("state")["messages"][channel]
                              if replacement_text in message["text"]]
                    self.assertEqual([message.get("thread_ts") for message in posted], [root])
                    status_path.with_name("journal.jsonl").rename(status_path.with_name("journal.before-reset"))
                    poll_after_horizon()
                    outcomes = json.loads(relay("listen", "--presentation-threads").stdout)
                    self.assertNotIn(successor, outcomes.get("skipped", []))
                    self.assertEqual(deliver(presenter, successor), [])
                    self.assertIn(presenter, json.loads(status_path.read_text())["open_asks"])
                    continue

                if accepted:
                    control("fault", {"method": "conversations.replies", "ts": root, "error": "not_in_channel"})
                if outcome in ("withdrawn", "accepted"):
                    poll_after_horizon()
                else:
                    relay("listen", "--once")
                status = json.loads(status_path.read_text())
                self.assertIn(presenter, status["open_asks"])
                self.assertNotIn(successor, status["open_asks"])
                self.assertEqual(successor in status["unknown"], accepted)
                if accepted:
                    self.assertEqual(deliver(presenter, successor), [])
                    relay("listen", "--once")
                if outcome == "withdrawn":
                    check_failed_read(status_path.with_name("binding.json"), "root-unbound", presenter)
                    check_failed_read(status_path.with_name("journal.jsonl"), "journal-invalid", presenter, malformed="[]\n")

                self.assertEqual(len(deliver(presenter, successor)), 1)
                relay("listen", "--once")
                self.assertEqual(deliver(presenter, successor), [])
                relay("listen", "--once")
                messages = control("state")["messages"][channel]
                thread = [message for message in messages if message.get("thread_ts") == root]
                posts = [message for message in messages if replacement_text in message["text"]]
                self.assertEqual([message.get("thread_ts") for message in posts], [root] if accepted else [])
                update, = [message for message in thread if "This ask was replaced" in message["text"]]
                if accepted:
                    stamp = posts[0]["ts"].replace(".", "")
                    self.assertIn(f"/archives/{channel}/p{stamp}?thread_ts={root}&cid={channel}", update["text"])
                elif issue_url:
                    self.assertIn(issue_url, update["text"])
                    self.assertEqual("The new question was withdrawn." in update["text"],
                                     outcome == "projected-withdrawal")
                elif outcome == "withdrawn":
                    self.assertIn("the new question was withdrawn", update["text"])
                else:
                    self.assertIn("closed before it was posted", update["text"])
                open_asks = json.loads(status_path.read_text())["open_asks"]
                self.assertNotIn(presenter, open_asks)
                self.assertNotIn(successor, open_asks)

    def test_replacement_of_unpresented_ask_presents_on_first_attempt(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        (origin / "kendex.settings.toml").write_text(
            '[env]\nLINEAR_OWNER_ASK_TEAM="BRAD"\nLINEAR_OWNER_ASK_PROJECT="Owner asks"\n'
            'ORCH_OWNER_EMAIL="owner@example.test"\n')
        original = self.mail(origin, "ask", "Choose the first setting?", "--to", "owner",
                             "--options", "yes,no", "--reserved")
        successor = self.mail(origin, "ask", "Choose the revised setting?", "--to", "owner",
                              "--options", "yes,no", "--reserved", "--replaces", original)

        result, receipt = self.run_cli("present", None, None, "--destination", "local", "--root", origin,
                                       "--id", successor)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), receipt)

    def test_projection_pending_replacement_waits_for_its_close_before_posting(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        relay, control, channel = self.slack_fixture()
        tracker = runpy.run_path(str(REPO / "skills/mailbox/tests/lib/owner-tracker.py"))["TRACKER"]
        tracker_state = self.root / "tracker"
        tracker_state.mkdir()
        adapter = self.executable("fixture-linear", "#!" + sys.executable + "\n" + tracker)
        self.env.update(OVERSEE_WATCH_TRACKER=str(adapter), FIXTURE=str(tracker_state),
                        LINEAR_OWNER_ASK_TEAM="BRAD", LINEAR_OWNER_ASK_PROJECT="Owner asks",
                        ORCH_OWNER_EMAIL="owner@example.test")

        def present(ask, *options):
            return self.run_cli("present", None, None, "--destination", "local", "--root", origin, "--id", ask, *options)

        def project():
            result = self.command([LANE_MAIL, "owner-answers", "--item", "overseer"], origin)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines()[-1], "owner-answers: read=read", result.stderr)

        def origin_asks():
            result = self.command([LANE_MAIL, "events", "--item", "overseer"], origin)
            result.check_returncode()
            return {row["id"]: row for row in map(json.loads, result.stdout.splitlines()) if row["kind"] == "ask"}

        original = self.mail(origin, "ask", "Choose the first setting?", "--to", "owner",
                             "--options", "yes,no", "--reserved")
        result, receipt = present(original)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        control("fault", {"method": "chat.postMessage", "accepted": True, "error": "internal_error"})
        relay("listen", "--once")
        initial, = control("state")["messages"][channel]
        status = json.loads((self.home / "tmp/slack/status.json").read_text())
        self.assertIn(receipt["presentation"]["presenter"], status["unknown"])
        project()
        original_issue = origin_asks()[original]["projection"]["binding"]["issue_id"]
        replacement_text = "Choose the revised setting?"
        manifest, pictures = self.owner_pictures(origin)
        successor = self.mail(origin, "ask", replacement_text, "--to", "owner",
                              "--options", "yes,no", "--recommend", "yes", "--effect", "none", "--replaces", original,
                              "--pictures", manifest)
        home_mail = self.box(self.home, "to-overseer")
        result, receipt = present(successor, "--reserved")
        self.assertEqual((result.returncode, receipt["kind"]), (1, "unavailable"), result.stderr)
        claimed = origin_asks()[successor].get("presentation")
        self.assertIsNotNone(claimed, "replacement must be claimed while its predecessor is open")
        reservation_and_claim = [row["kind"] for row in self.box(origin, "to-overseer") if row.get("re") == successor
                                 and row["kind"] in ("reservation", "owner-presentation")]
        self.assertEqual(reservation_and_claim, ["reservation", "owner-presentation"])
        self.assertFalse(any(row["kind"] == "resolution" for row in self.box(origin, "to-lane")))
        self.assertEqual(self.box(self.home, "to-overseer"), home_mail)
        relay("listen", "--once")
        self.assertEqual(control("state")["messages"][channel], [initial])

        close_text = self.root / "close-text"
        close_text.write_text("Use the revised setting.")
        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", original, "--text", close_text],
                     origin).check_returncode()
        result, waiting = self.run_cli("deliver")
        self.assertEqual((result.returncode, waiting["followups"]), (0, []), result.stderr)
        project()
        projected = origin_asks()
        successor_issue = projected[successor]["projection"]["binding"]["issue_id"]
        self.assertNotEqual(successor_issue, original_issue)
        publication = json.loads((tracker_state / ("projection-" + successor_issue)).read_text())
        self.assertTrue(publication["reserved"])
        self.assertNotIn("recommend", publication)
        self.assertEqual(publication["pictures"], pictures)
        predecessor = projected[original]["projection"]["binding"]
        self.assertEqual((predecessor["issue_id"], predecessor["completed"]), (original_issue, True))
        close, = [row for row in self.box(origin, "to-lane") if row["kind"] == "resolution"]
        self.assertEqual((close["re"], close["replaced_by"]), (original, successor))
        result, receipt = present(successor)
        self.assertEqual((result.returncode, receipt["kind"]), (0, "presented"), result.stderr)
        self.assertEqual(receipt["presentation"]["presenter"], claimed["presenter"])
        control("fault", {"method": "chat.getPermalink", "error": "service_unavailable"})
        relay("listen", "--once", expected=1)
        successor_post, = [message for message in control("state")["messages"][channel] if replacement_text in message["text"]]
        self.assertEqual(successor_post.get("thread_ts"), initial["ts"])
        group, = [message for message in control("state")["messages"][channel] if message.get("files")]
        self.assertEqual(group["thread_ts"], initial["ts"])
        self.assertEqual([file["title"] for file in group["files"]], ["first.png", "second.png"])

        retained_cases = (
            ("reserved first claim", ("--reserved",), (), True),
            ("explicit retry reservation", (), ("--reserved",), True),
            ("another presenter", (), ("--reserved",), False),
        )
        for case, claim_options, retry_options, owned in retained_cases:
            with self.subTest(case=case):
                retained = self.mail(origin, "ask", f"Choose a setting after upgrade ({case})?", "--to", "owner",
                                     "--options", "yes,no", "--recommend", "yes", "--effect", "none", "--replaces", successor)
                identity = origin_asks()[retained]["origin"]
                presenter = "jarvis-" + owner_asks.digest([identity, retained, str(self.home)]) if owned else "slack:fixture"
                self.command([LANE_MAIL, "present", "--item", "overseer", "--id", retained,
                              "--presenter", presenter, *claim_options], origin).check_returncode()
                retained_ask = origin_asks()[retained]
                first_receipt = retained_ask["presentation"]
                self.assertEqual((first_receipt["presenter"], first_receipt["reserved"]), (presenter, bool(claim_options)))
                self.assertFalse(retained_ask.get("reserved"))
                home_mail = self.box(self.home, "to-overseer")
                result, waiting = present(retained, *retry_options)
                expected = (1, "unavailable") if owned else (0, "already-presented")
                self.assertEqual((result.returncode, waiting["kind"]), expected, result.stderr)
                updated = origin_asks()[retained]
                self.assertEqual(bool(updated.get("reserved")), owned, "reservation must follow the claim's ownership")
                self.assertEqual(updated["presentation"], first_receipt)
                self.assertFalse(any(row["kind"] == "resolution" and row["re"] == successor
                                     for row in self.box(origin, "to-lane")))
                self.assertEqual(self.box(self.home, "to-overseer"), home_mail)
                self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", retained], origin).check_returncode()

        self.command([LANE_MAIL, "resolve", "--item", "overseer", "--id", successor], origin).check_returncode()
        result, closed = self.run_cli("deliver")
        self.assertEqual(result.returncode, 0, result.stderr)
        followups = [(row["ref"], row["owner_followup"]) for row in self.box(self.home, "to-overseer")
                     if row["id"] in closed["followups"]]
        self.assertEqual(followups, [(receipt["presentation"]["presenter"], "resolution")])

        relay("listen", "--once")
        result, linked = self.run_cli("deliver")
        self.assertEqual((result.returncode, len(linked["followups"])), (0, 1), result.stderr)
        relay("listen", "--once")
        updates = [message for message in control("state")["messages"][channel] if "This ask was replaced" in message["text"]]
        replacement_url = (f"https://workspace.slack.com/archives/{channel}/p{successor_post['ts'].replace('.', '')}"
                           f"?thread_ts={initial['ts']}&cid={channel}")
        self.assertEqual([message.get("thread_ts") for message in updates], [initial["ts"]])
        self.assertEqual(updates[0]["text"], f"This ask was replaced by [the new question]({replacement_url}).")
        self.assertFalse(any(message["text"] == "This ask is complete." for message in control("state")["messages"][channel]))

    def test_presented_close_followup_names_its_cause(self):
        origin = make_project(self.root / "origin")
        self.register(self.registry, self.home, origin)
        relay, _, _ = self.slack_fixture()
        rows = (
            ("default", "The deadline passed. The recommended answer was used."),
            ("withdrawal", "The asker withdrew this question. No answer is needed."),
            ("answer", "This ask is complete."),
            ("answered-default", "This ask is complete."),
        )
        for cause, expected in rows:
            with self.subTest(cause=cause):
                ask = self.mail(origin, "ask", f"Choose a setting for {cause}?", "--to", "owner",
                                "--options", "yes,no", "--recommend", "yes", "--effect", "none")
                result, presented = self.run_cli("present", None, None, "--destination", "local", "--root", origin, "--id", ask)
                self.assertEqual((result.returncode, presented["kind"]), (0, "presented"), result.stderr)
                presenter = presented["presentation"]["presenter"]
                relay("listen", "--once")
                resolution = [LANE_MAIL, "resolve", "--item", "overseer", "--id", ask]
                if cause == "default":
                    resolution += ["--default"]
                elif cause in ("answer", "answered-default"):
                    answer = self.mail(origin, "send", "no", "--re", ask, "--sender", "owner")
                    resolution += ["--answer-id", answer] if cause == "answer" else ["--default"]
                self.command(resolution, origin).check_returncode()
                result, receipt = self.run_cli("deliver")
                self.assertEqual(result.returncode, 0, result.stderr)
                followup, = (row for row in self.box(self.home, "to-overseer") if row["id"] in receipt["followups"])
                self.assertEqual((followup["ref"], followup["owner_followup"], followup["text"]),
                                 (presenter, "resolution", expected))

    def test_late_reply_reaches_a_closed_ask_and_an_unknown_ask_is_refused(self):
        # The close can land between the list and the owner's reply.
        ask = self.mail(self.home, "ask", "Question", "--to", "owner", "--options", "a,b", "--reserved")
        self.direct_presentation(self.home, ask)
        self.command([LIB.parents[2] / "mailbox/scripts/lane-mail", "resolve", "--item", "overseer", "--id", ask],
                     self.home).check_returncode()
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH), clear=True):
            session = Session(str(self.home))
            session.path = session.path.with_name("owner-asks.json")
            session.deadline = owner_asks.time.monotonic() + 60
            sources = owner_asks.Sources(session, {"JARVIS_MAIN_HOST": ""})
            route = {"source": "mailbox", "destination": "local", "root": str(self.home), "ask": ask,
                     "presenter": "slack:C123"}
            self.assertIs(sources.deliver(route, "Late evidence", "late-key", False), True)
            self.assertIs(sources.deliver(route, "Late evidence", "late-key", True), True)
            with self.subTest(ask_state="unknown"):
                try:
                    delivered = sources.deliver(dict(route, ask="unknown-ask"), "No route", "unknown-key", False)
                except owner_asks.Unavailable as error:
                    delivered = error
                self.assertIs(delivered, False)
        rows = self.box(self.home, "to-lane")
        self.assertEqual([row["kind"] for row in rows], ["resolution", "answer"])
        late = rows[1]
        self.assertEqual((late["re"], late["ask_status"], late["delivery_id"], late["text"],
                          late["owner_question"]["text"]), (ask, "closed", "owner-ask-late-key", "Late evidence", "Question"))

    def test_legacy_nested_reply_retries_at_its_saved_parent(self):
        (self.home / "kendex.settings.toml").write_text(
            '[env]\nORCH_OWNER_EMAIL="owner@example.test"\nORCH_OWNER_ASK_LABEL="owner-waiting"\n')
        mention = "https://linear.app/example/profiles/owner "
        outer = request_comment("outer", mention + "Outer question")
        inner = dict(request_comment("inner", mention + "Inner question"), parent_id=outer["id"])
        database = self.tracker_api([outer, inner])
        result, page = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(page["rows"], [])
        self.assertFalse(database.with_suffix(".log").exists())
        selected = {"id": "older-tracker-row", "revision": "older-tracker-revision"}
        path, = (self.root / "runtime").rglob("owner-asks.json")
        state = json.loads(path.read_text())
        request = {"requestId": "legacy", "expectedRevision": selected["revision"], "text": "Proceed"}
        comment = "7cdde53c-3df9-4d9a-9772-20c93fa3e98f"
        state["requests"]["legacy"] = {"key": comment, "body": request["text"], "receipt": None,
            "payload": {"id": selected["id"], "action": "reply", "request": request},
            "route": {"source": "linear", "issueUuid": "KEN-1-uuid", "thread": outer["id"]}}
        path.write_text(json.dumps(state))

        result, receipt = self.act_cli("reply", selected, "legacy", text=request["text"])
        self.assertEqual((result.returncode, receipt.get("kind")), (0, "accepted"))
        write, = [json.loads(line)["input"] for line in database.with_suffix(".writes").read_text().splitlines()]
        self.assertEqual((write["id"], write["parentId"]), (comment, outer["id"]))
        result, page = self.run_cli()
        self.assertEqual((result.returncode, page.get("activeCount")), (0, 0))

    SSH = '#!' + BASH + '\nset -euo pipefail\nexec ' + BASH + ' -c "$2"\n'

    def satellite_list(self, main, seconds):
        """`owner-asks list` in this process on a satellite of MAIN whose CALL_SECONDS is SECONDS:
        its exit, its answer and its failure records."""
        satellite = self.root / "satellite"
        if not satellite.exists():
            make_project(satellite, overseer=False)
        (satellite / "kendex.settings.toml").write_text('[env]\nJARVIS_MAIN_HOST="main:' + str(main) + '"\n')
        args = argparse.Namespace(action="list", view="active", cursor=None, home=str(satellite))
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, dict(self.env, JARVIS_BASH=BASH), clear=True), patch.object(owner_asks, "CALL_SECONDS", seconds):
            with redirect_stdout(stdout), redirect_stderr(stderr):
                code = owner_asks.main(args, Session, Refusal)
        records = [json.loads(line.split("=", 1)[1]) for line in stderr.getvalue().splitlines()
                   if line.startswith("jarvis-session: owner-asks-failure=")]
        return code, json.loads(stdout.getvalue()), records

    def test_satellite_returns_the_main_answer_given_inside_its_budget(self):
        # The main's registry read never answers, so the main spends the
        # whole budget it holds and answers with that read's own cause. Real
        # time decides only which deadline comes first: the main's is three
        # seconds short of the satellite's.
        self.executable("kendex", "#!/bin/sh\nexec sleep 10\n")
        self.ssh(self.SSH)
        with patch.object(owner_asks, "TRANSPORT_SECONDS", 3):
            code, answer, records = self.satellite_list(self.home, 5)
        self.assertEqual((code, answer["kind"]), (1, "unavailable"))
        self.assertEqual([record.get("key") for record in records],
                         [["project-list", "timeout", "None"], ["owner-asks-read", "timing"]])
        self.assertEqual(records[0].get("destination"), "local")
        self.assertIn("read_timing", records[1])

    def test_satellite_names_a_slow_main_apart_from_an_unreachable_one(self):
        # A main past every deadline of its own, and a host whose connect never completes.
        slow = self.root / "slow-main"
        script = slow / ".agents/skills/jarvis/scripts/jarvis-session"
        script.parent.mkdir(parents=True)
        script.write_text("exec sleep 10\n")
        rows = [("reached", self.SSH, "main-slow"),
                ("unreached", "#!/bin/sh\nexec sleep 10\n", "main-unreachable")]
        for name, ssh, cause in rows:
            with self.subTest(main=name):
                self.ssh(ssh)
                code, answer, records = self.satellite_list(slow, 3)
                self.assertEqual((code, answer["kind"]), (1, "unavailable"))
                self.assertEqual([record["key"] for record in records], [["main-home", "transport", cause]])

    def test_satellite_uses_the_same_main_receipt_without_local_state(self):
        satellite = make_project(self.root / "satellite", overseer=False)
        (satellite / "kendex.settings.toml").write_text('[env]\nJARVIS_MAIN_HOST="main:' + str(self.home) + '"\n')
        self.ssh(self.SSH)
        result, main = self.run_cli()
        result, remote = self.run_cli(home=satellite)
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual((remote["homeId"], remote["revision"]), (main["homeId"], main["revision"]))
        self.assertEqual(len(list((self.root / "runtime").rglob("owner-asks.json"))), 1)

    def test_satellite_forward_ssh_options_fit_the_socket_path(self):
        log = self.root / "forward-ssh-argv"
        self.executable("ssh", '#!/bin/sh\nprintf "%s\\n" "$@" > "$SSH_ARGV"\n'
                        'while [ "$1" = -o ]; do shift 2; done\n'
                        '[ "$1" = main ] || exit 96\nexec ' + shlex.quote(BASH) + ' -c "$2"\n')
        role = owner_asks.watch.Role("satellite", "main", "/srv/Jarvis home")
        script = 'printf "%s\\n" "$1" "$2"; cat'
        argument = "owner request"
        boundary_home = "/Users/" + "a" * 20
        percent_prefix = "/Users/" + "a" * 18
        rows = ((boundary_home, boundary_home), ("/Users/" + "a" * 19 + "é", None),
                (percent_prefix + "%v", percent_prefix + "%%v"),
                ('/Users/quote"', None), (r"/Users/back\slash", None), ("/Users/${ROOT}", None),
                ("relative", None))
        for account_home, config_home in rows:
            home = Path(account_home)
            control_dir = home / ".cache" / "jarvis-ssh"
            options = ["-o", "ControlMaster=auto", "-o", "ControlPersist=60",
                       "-o", f'ControlPath="{config_home}/.cache/jarvis-ssh/%C"',
                       "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"] if config_home else []
            with self.subTest(home=home), patch.dict(os.environ, dict(self.env, SSH_ARGV=str(log)), clear=True), \
                    patch.object(Path, "home", return_value=home), patch.object(Path, "mkdir", autospec=True) as mkdir, \
                    patch.object(Path, "chmod", autospec=True) as chmod:
                cause, result = owner_asks.forward.host_call(role, time.monotonic() + 10, script, [argument], "request data\n")
                self.assertEqual(cause, "ok")
                self.assertEqual((result.returncode, result.stdout), (0, role.home + "\n" + argument + "\nrequest data\n"))
                *connection, command = log.read_text().splitlines()
                self.assertEqual(connection, ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", *options, "main"])
                self.assertEqual(shlex.split(command), ["bash", "-c", script, "forward", role.home, argument])
                if config_home:
                    mkdir.assert_called_once_with(control_dir, mode=0o700, parents=True, exist_ok=True)
                    chmod.assert_called_once_with(control_dir, 0o700)
                else:
                    mkdir.assert_not_called()
                    chmod.assert_not_called()

    def test_satellite_lists_remote_owner_reserved_asks_and_refuses_unread_origin(self):
        satellite = make_project(self.root / "satellite", overseer=False)
        (satellite / "kendex.settings.toml").write_text('[env]\nJARVIS_MAIN_HOST="main:' + str(self.home) + '"\n')
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_CONTROL_HOST="vg-control"\nJARVIS_CONTROL_USER="overseer"\n')
        account = self.root / "overseer-account"
        origin = make_project(account / "dev" / "origin")
        control_account(self.executable, self.bin, account, [origin])
        hops = self.root / "ssh-hops"
        self.env.update(ACCOUNT=str(account), SSH_HOPS=str(hops))
        self.ssh('#!' + BASH + '''
set -euo pipefail
case "$1" in main | vg-control) ;; *) exit 96 ;; esac
printf '%s\n' "$1" >> "$SSH_HOPS"
exec "$BASH" -c "$2"
''')
        questions = {"Approve deployment?", "Approve the account change?"}
        for question in sorted(questions):
            self.mail(origin, "ask", question, "--to", "owner", "--options", "yes,no", "--reserved")
        self.mail(origin, "ask", "Delegate can decide.", "--to", "owner", "--options", "yes,no",
                  "--recommend", "no", "--effect", "none")
        self.assertEqual(self.box(satellite, "to-overseer"), [])
        self.assertEqual(self.box(self.home, "to-overseer"), [])
        self.assertFalse(any(row["kind"] == "owner-presentation" for row in self.box(origin, "to-overseer")))

        result, page = self.run_cli(home=satellite)
        self.assertEqual((result.returncode, page.get("complete"), page.get("activeCount"), page.get("snoozedCount")),
                         (0, True, 2, 0), result.stderr + result.stdout)
        self.assertEqual({row["what"] for row in page["rows"]}, questions)
        self.assertTrue(all(row["link"] is None and "unconfirmed" in row["statusText"] for row in page["rows"]))
        self.assertEqual(hops.read_text().splitlines(), ["main", "vg-control", "vg-control"])

        self.register(account / "registry", origin, state="unreadable")
        result, partial = self.run_cli(home=satellite)
        self.assertEqual((result.returncode, partial["rows"], partial["complete"]), (0, [], True), result.stderr)
        self.assertTrue(any("ssh:vg-control" in warning for warning in partial.get("unread", [])), partial)
        record, _ = failure_records(result.stderr)
        self.assertEqual((record["destination"], record["key"]), ("ssh:vg-control", ["project-list", "registration-unreadable", "unreadable"]))


def render_fixture(home, mode_file):
    """A fixed source revision for the Slack suite's actual command adapter."""
    mode_file = Path(mode_file)
    mode = mode_file.read_text().strip() if mode_file.exists() else ""
    if mode:
        os.environ["XDG_STATE_HOME"] += "-" + mode
    args = argparse.Namespace(action="render", home=home)
    if mode == "blocked":
        class BlockedDestination(owner_asks.Sources):
            def collect(self, requests=(), *, partial=False, answers=False):
                self.registered(owner_asks.watch.Destination("ssh:fixture", "fixture", None))
                raise AssertionError("the blocking registry returned")

        with patch.object(owner_asks, "Sources", BlockedDestination):
            return owner_asks.main(args, Session, Refusal)

    now = owner_asks.instant("2026-11-02T03:00:00Z")
    source = CanonicalFixture(home, 1 if mode in ("near-limit", "partial") else 64)
    if mode == "near-limit":
        ask = source.data["mailboxes"][0]["asks"][0]
        ask["text"] = "Near-limit " + "x" * 3695 + " end."
        ask.pop("projection")
    elif mode == "partial":
        source.data["failedDestinations"] = ["ssh:fixture"]
        source.data["readFailures"] = [{"destination": "ssh:fixture", "key": ["project-list", "timeout", "None"]}]
    else:
        for number, request in enumerate(source.data["mailboxes"][0]["asks"]):
            length = 4200 if number == 63 else 800
            request["text"] = f"Row {number:02} " + "x" * length + " end."
            if number == 0:
                request["text"] = "Row 00 Confirm the setup. The full question is on the issue."
                request["at"] = "2026-11-01T02:03:00Z"
            else:
                request.pop("projection")
        mailbox, = mailbox_projection(home)["mailboxes"]
        ask, = mailbox["asks"]
        thread = "https://workspace.slack.com/archives/C123/p1793498400000001"
        ask.update(kind="ask", reserved=True, options=["yes", "no"], presentation={
            "presenter": "slack:C123", "thread_ts": "1793498400.000001", "thread": thread,
        })
        mailbox["relay_threads"] = {ask["id"]: {
            "url": thread, "ts": "1793498400.000001", "presenter": "slack:C123",
        }}
        source.data["mailboxes"].insert(0, mailbox)

    class FixtureOwner(owner_asks.OwnerAsks):
        def __init__(self, session, sources):
            super().__init__(session, sources, lambda: now)

    if not mode:
        session = Session(home)
        session.path = session.path.with_name("owner-asks.json")
        owner = FixtureOwner(session, source)
        with session.locked():
            state = owner.read()
            row = owner.page(state, "active", None)["rows"][0]
            if row["kind"] == "jarvis-ask":
                owner.act(state, "later", row["id"], {"requestId": "snooze-fixture",
                          "expectedRevision": row["revision"], "until": owner_asks.iso(now + 3600)})

    with patch.object(owner_asks, "Sources", return_value=source), patch.object(owner_asks, "OwnerAsks", FixtureOwner):
        return owner_asks.main(args, Session, Refusal)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--render-fixture":
        sys.exit(render_fixture(*sys.argv[2:]))
    unittest.main()
