"""Drive the production lane-mail command in isolated repositories."""

import ast
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tarfile
import unittest

ROOT, SCRATCH = map(Path, sys.argv[1:3])
sys.argv[1:] = []
SCRIPTS = ROOT / "skills/mailbox/scripts"
OLD = "2000-01-01T00:00:00Z"
FRESH = "2026-10-01T00:00:00Z"


class Compaction(unittest.TestCase):
    def setUp(self):
        self.home = SCRATCH / self.id().split(".")[-1]
        self.home.mkdir()
        self.env = {"PATH": os.environ["PATH"], "HOME": str(self.home), "LC_ALL": "C",
                    "ORCH_RECORD_RETENTION_DAYS": "5", "SLACK_THREAD_DAYS": "5",
                    "ORCH_ARCHIVE_ROOT": str(self.home / "fleet/archive")}
        # The archive is the orch runtime's, found in the cache its setup built.
        if "AGENT_RUNTIME_CACHE" in os.environ:
            self.env["AGENT_RUNTIME_CACHE"] = os.environ["AGENT_RUNTIME_CACHE"]
        self.bin = self.home / "bin"
        self.bin.mkdir()
        date = shutil.which("date", path=self.env["PATH"])
        (self.bin / "date").write_text(
            f'#!/bin/sh\nif [ "$*" = "-u +%s" ]; then echo "${{TEST_NOW:-1790870400}}"; else exec "{date}" "$@"; fi\n')
        (self.bin / "date").chmod(0o755)
        self.env["PATH"] = str(self.bin) + os.pathsep + self.env["PATH"]
        self.serial = 0

    def world(self):
        self.serial += 1
        repo = self.home / f"repo-{self.serial}"
        repo.mkdir()
        subprocess.run(["git", "init", "-q", str(repo)], env=self.env, check=True)
        for key in ("gc.auto", "maintenance.auto"):
            subprocess.run(["git", "-C", str(repo), "config", key, "0" if key == "gc.auto" else "false"],
                           env=self.env, check=True)
        box = repo / "tmp/lane-mail/overseer"
        box.mkdir(parents=True)
        (repo / "tmp/workflow-state-oversee.json").write_text(
            json.dumps({"controller": {"server": "7000", "pane": "%0"}}) + "\n")
        return repo, box

    def run_cli(self, repo, *args, scripts=SCRIPTS, check=True):
        target = [] if args[0] == "peer" else ["--item", "overseer", "--root", str(repo)]
        result = subprocess.run([str(scripts / "lane-mail"), *args, *target],
                                cwd=repo, env=self.env, text=True, capture_output=True)
        if check:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def rows(self, box, name, rows):
        (box / (name + ".jsonl")).write_text("".join(json.dumps(row) + "\n" for row in rows))

    def fixture(self):
        repo, box = self.world()
        self.rows(box, "to-overseer", [
            {"id": "closed", "kind": "ask", "at": OLD},
            {"id": "open", "kind": "ask", "at": OLD},
            {"id": "expired", "kind": "notice", "at": OLD},
            {"id": "fresh", "kind": "notice", "at": FRESH}])
        self.rows(box, "to-lane", [
            {"id": "closed-answer", "kind": "answer", "re": "closed", "at": OLD},
            {"id": "read-old", "kind": "directive", "at": OLD},
            {"id": "read-fresh", "kind": "directive", "at": FRESH},
            {"id": "unread-old", "kind": "directive", "at": OLD}])
        (box / "to-lane.cursor").write_text("3\n")
        (box / "to-lane.cursor.lock").touch()
        return repo, box

    def stable_values(self, scripts):
        repo, box = self.fixture()
        before = self.run_cli(repo, "events", scripts=scripts).stdout
        peek = self.run_cli(repo, "inbox", "--peek", scripts=scripts).stdout
        compacted = self.run_cli(repo, "compact", scripts=scripts)
        self.assertEqual(compacted.stdout, "compacted item=overseer to-lane=2 to-overseer=2\n")
        pointers = [line.partition("=")[2] for line in compacted.stderr.splitlines()
                    if line.startswith("lane-mail: archived=")]
        self.assertEqual(len(pointers), 1)
        self.assertTrue(Path(pointers[0]).is_file())
        after = self.run_cli(repo, "events", scripts=scripts).stdout
        before_rows = [json.loads(row) for row in before.splitlines()]
        kept = {"open", "fresh", "read-fresh", "unread-old"}
        self.assertEqual([json.loads(row) for row in after.splitlines()],
                         [row for row in before_rows if row["id"] in kept])
        self.assertEqual(self.run_cli(repo, "inbox", "--peek", scripts=scripts).stdout, peek)
        drained = self.run_cli(repo, "drain", "--after", "3", "--receipts", scripts=scripts).stdout
        self.assertEqual(drained.splitlines()[0], "count=4 first=closed")
        self.assertIn("receipts cursor=3 count=4 first=closed-answer", drained)
        self.assertIn("3 read-fresh ", drained)
        self.assertIn("4 unread-old ", drained)
        self.assertEqual([json.loads(row)["id"] for row in drained.splitlines() if row.startswith("{")], ["fresh"])
        self.assertEqual((box / "to-lane.cursor").read_text(), "3\n")
        self.assertEqual(json.loads((box / "to-lane.jsonl.numbering").read_text())["dropped"], 2)
        pending = [json.loads(row)["id"] for row in self.run_cli(repo, "pending", scripts=scripts).stdout.splitlines()]
        self.assertEqual(pending, ["open", "unread-old"])
        self.assertEqual(self.run_cli(repo, "compact", scripts=scripts).stdout,
                         "compacted item=overseer to-lane=0 to-overseer=0\n")
        text = repo / "message.txt"
        text.write_text("another directive\n")
        self.run_cli(repo, "send", "--directive", "--file", str(text), scripts=scripts)
        events = [json.loads(row) for row in self.run_cli(repo, "events", scripts=scripts).stdout.splitlines()]
        self.assertEqual((events[-1]["line"], events[-1]["count"]), (5, 5))
        self.filtered_events(repo, box, events, scripts)
        archives = list((self.home / "fleet/archive" / repo.name / "oversee").glob("*.tgz"))
        self.assertEqual(len(archives), 1)
        self.assertEqual(Path(pointers[0]), archives[0])
        with tarfile.open(archives[0]) as archive:
            archived = b"".join(archive.extractfile(member).read() for member in archive.getmembers() if member.isfile())
        self.assertIn(b'"expired"', archived)
        self.assertNotIn(b'"open"', archived)

    def filtered_events(self, repo, box, events, scripts):
        for after, expected_lines in ((None, [3, 4, 5]), ("3", [4, 5]), ("03", [4, 5]), ("5", [])):
            args = [] if after is None else ["--after", after]
            output = self.run_cli(repo, "events", "--box", "to-lane", *args, scripts=scripts).stdout.splitlines()
            self.assertEqual(output[0], "count=5 first=closed-answer")
            selected = [json.loads(row) for row in output[1:]]
            self.assertEqual([row["line"] for row in selected], expected_lines)
            self.assertEqual(selected, [row for row in events if row["box"] == "to-lane"
                                        and row["line"] in expected_lines])
            self.assertTrue(all(row["count"] == 5 and row["mail_class"] == "owner-note"
                                for row in selected))
            self.assertEqual((box / "to-lane.cursor").read_text(), "3\n")
        output = self.run_cli(repo, "events", "--box", "to-overseer", scripts=scripts).stdout.splitlines()
        self.assertEqual(output[0], "count=4 first=closed")
        self.assertEqual([json.loads(row) for row in output[1:]],
                         [row for row in events if row["box"] == "to-overseer"])

    def mutant(self, name, relative, old, new):
        scripts = self.home / name / "mailbox/scripts"
        shutil.copytree(SCRIPTS, scripts)
        orch = scripts.parent.parent / "orch/scripts"
        shutil.copytree(ROOT / "skills/orch/scripts", orch)
        # The copied runtime entry resolves its binary from these sources.
        (orch.parent / "runtime").symlink_to(ROOT / "skills/orch/runtime")
        (orch.parent.parent / "agent-runtime").symlink_to(ROOT / "skills/agent-runtime")
        path = scripts / relative
        content = path.read_text()
        self.assertEqual(content.count(old), 1, f"mutation target: {old}")
        changed = content.replace(old, new)
        self.assertNotEqual(content, changed)
        path.write_text(changed)
        return scripts

    def test_stable_cursor(self):
        self.stable_values(SCRIPTS)
        plan_call = 'lm_store plan "$BOX" "$WORK_DIR" "$COMPACT_CUTOFF" "$SEEN" '
        mutant = self.mutant("missing-parser", "lane-mail", plan_call + '"$MAILBOX_TIME_JQ$MAILBOX_CLASS_JQ',
                             plan_call + '"$MAILBOX_CLASS_JQ')
        with self.assertRaises(AssertionError):
            self.stable_values(mutant)
        mutant = self.mutant("physical", "lib/lane-mail-store.py", "numbers = record[\"lines\"] + list(range(",
                             "numbers = [] + list(range(")
        with self.assertRaises(AssertionError):
            self.stable_values(mutant)
        mutant = self.mutant("archive-pointer", "lane-mail", '|| lm_message archived "$archive" >&2',
                             '|| : archived "$archive"')
        with self.assertRaises(AssertionError):
            self.stable_values(mutant)
        mutant = self.mutant("archive-paths", "lane-mail",
                             ' "$WORK_DIR/to-lane.jsonl" "$WORK_DIR/to-overseer.jsonl" \\\n',
                             ' "$WORK_DIR/to-lane.jsonl" \\\n')
        with self.assertRaisesRegex(AssertionError, "expired"):
            self.stable_values(mutant)

    def unplaced(self, scripts):
        repo, box = self.fixture()
        compacted = self.run_cli(repo, "compact", scripts=scripts)
        self.assertEqual(compacted.stdout, "compacted item=overseer to-lane=2 to-overseer=2\n")
        self.assertNotIn("lane-mail: archived=", compacted.stderr)
        ids = [json.loads(row)["id"] for row in self.run_cli(repo, "events", scripts=scripts).stdout.splitlines()]
        self.assertEqual(sorted(ids), ["fresh", "open", "read-fresh", "unread-old"])

    def test_unplaced_archive(self):
        # With no archive root the expired rows leave with no copy.
        del self.env["ORCH_ARCHIVE_ROOT"]
        self.unplaced(SCRIPTS)
        mutant = self.mutant("unplaced-filter", "lane-mail", 'if . == null then "" else strings end', "strings")
        with self.assertRaises(AssertionError):
            self.unplaced(mutant)

    def tracker_confirmation(self, scripts):
        repo, box = self.world()
        self.rows(box, "to-overseer", [
            {"id": "expired", "kind": "notice", "at": OLD},
            {"id": "tracker-ask", "kind": "ask", "to": "owner", "issue": "KEN-7", "at": OLD},
            {"id": "tracker-success", "kind": "tracker-posted", "re": "tracker-ask", "issue": "KEN-7", "at": OLD},
            {"id": "fresh", "kind": "notice", "at": FRESH}])
        before = [json.loads(row) for row in self.run_cli(repo, "events", scripts=scripts).stdout.splitlines()]
        self.assertEqual([row["id"] for row in before], ["expired", "tracker-ask", "fresh"])
        self.assertTrue(before[1]["tracker_posted"])
        self.assertEqual((before[1]["line"], before[1]["count"]), (2, 4))
        self.run_cli(repo, "compact", scripts=scripts)
        retained = [json.loads(row) for row in (box / "to-overseer.jsonl").read_text().splitlines()]
        self.assertIn("tracker-success", [row["id"] for row in retained])
        after = [json.loads(row) for row in self.run_cli(repo, "events", scripts=scripts).stdout.splitlines()]
        self.assertEqual(after, before[1:])
        pending = [json.loads(row) for row in self.run_cli(repo, "pending", "--to", "owner", scripts=scripts).stdout.splitlines()]
        self.assertEqual([row["id"] for row in pending], ["tracker-ask"])
        self.assertTrue(pending[0]["tracker_posted"])
        drained = self.run_cli(repo, "drain", "--after", "1", scripts=scripts).stdout.splitlines()
        self.assertEqual(drained[0], "count=4 first=expired")
        self.assertTrue(json.loads(drained[1])["tracker_posted"])
        drained = self.run_cli(repo, "drain", "--after", "2", scripts=scripts).stdout.splitlines()
        self.assertEqual([json.loads(row)["id"] for row in drained[1:]], ["fresh"])

    def test_tracker_confirmation(self):
        self.tracker_confirmation(SCRIPTS)
        mutant = self.mutant("lost-tracker-relation", "lib/lane-mail-store.py",
                             '("id", "re", "ref")', '("id", "ref")')
        ast.parse((mutant / "lib/lane-mail-store.py").read_text())
        with self.assertRaises(AssertionError):
            self.tracker_confirmation(mutant)

    def test_closed_owner_bindings(self):
        repo, box = self.world()
        origin = "14934c56-6a77-4cb8-aa05-30f1ca499804"
        self.rows(box, "to-overseer", [
            {"id": ask, "kind": "ask", "to": "owner", "at": OLD, "origin": origin, "text": f"{ask} question"}
            for ask in ("legacy", "waiting", "settled", "unbound")
        ] + [
            {"id": "alias", "kind": "owner-legacy-alias", "re": "legacy", "comment": "question", "at": OLD},
            {"id": "receipt", "kind": "owner-projection", "re": "waiting", "at": OLD,
             "projection": {"key": "waiting-id", "binding": {"issue_id": "waiting-id"}}},
            {"id": "completed", "kind": "owner-projection", "re": "settled", "at": OLD,
             "projection": {"key": "settled-id", "binding": {"issue_id": "settled-id", "completed": True}}},
        ])
        self.rows(box, "to-lane", [
            {"id": f"{ask}-close", "kind": "resolution", "re": ask, "at": OLD}
            for ask in ("legacy", "waiting", "settled", "unbound")
        ])
        (box / "origin").write_text(origin + "\n")
        (box / "to-lane.cursor").write_text("4\n")
        self.run_cli(repo, "compact")
        rows = [json.loads(row) for row in self.run_cli(repo, "events").stdout.splitlines()]
        self.assertEqual({row["id"] for row in rows}, {
            "legacy", "legacy-close", "waiting", "waiting-close", "settled", "settled-close"})
        self.assertEqual(rows[0]["legacy_comment"], "question")
        self.assertEqual(rows[1]["projection"]["key"], "waiting-id")
        tracker = self.bin / "linear"
        tracker.write_text('''#!/bin/sh
case "$1:$2" in
  comments:react) printf '{}\\n' ;;
  owner-ask:events) jq '{bindings, events: [{id:"settled", issue:"settled-id", source_id:"late", actor:"owner",
    idempotency_key:"linear:late", kind:"comment", text:"A late answer."}]}' ;;
  owner-ask:close) jq '.binding + {completed:true, key}' ;;
  *) exit 1 ;;
esac
''')
        tracker.chmod(0o755)
        self.env.update(OVERSEE_WATCH_TRACKER=str(tracker), LINEAR_OWNER_ASK_TEAM="BRAD",
                        LINEAR_OWNER_ASK_PROJECT="Owner asks", ORCH_OWNER_EMAIL="owner@example.test")
        self.run_cli(repo, "owner-answers")
        self.run_cli(repo, "owner-answers")
        rows = [json.loads(row) for row in self.run_cli(repo, "events").stdout.splitlines()]
        late = [row for row in rows if row.get("delivery_id") == "linear:late"]
        self.assertEqual(len(late), 1)
        self.assertEqual((late[0]["re"], late[0]["ask_status"], late[0]["owner_question"]["text"]),
                         ("settled", "closed", "settled question"))

    def test_closed_legacy_recovery(self):
        repo, box = self.world()
        asks = [
            {"id": ask, "kind": "ask", "to": "owner", "at": OLD, "issue": issue, "text": f"{ask} question"}
            for ask, issue in (("failed", "ENG-1"), ("interrupted", "ENG-2"))
        ]
        asks[1]["tracker_pending"] = True
        failure = {"id": "failed-post", "kind": "tracker-failed", "re": "failed",
                   "at": OLD, "issue": "ENG-1", "cause": "post-unconfirmed"}
        closes = [{"id": f"{ask['id']}-close", "kind": "resolution", "re": ask["id"],
                   "at": OLD, "from": "overseer:fixture", "by": "explicit"} for ask in asks]
        self.rows(box, "to-overseer", [*asks, failure])
        self.rows(box, "to-lane", closes)
        (box / "to-lane.cursor").write_text("2\n")

        tracker = self.bin / "linear"
        tracker.write_text('''#!/bin/sh
case "$1:$2" in
  comments:bulk-list) cat "$LEGACY_COMMENTS" ;;
  comments:owner-questions) jq -cn --arg ask "$4" '"question-" + $ask' ;;
  comments:react) printf '{}\\n' ;;
  owner-ask:settle-legacy)
    request="$(cat)" || exit 1
    printf '%s\\n' "$request" >>"$LEGACY_SETTLEMENTS" || exit 1
    printf '%s\\n' "$request" | jq '{comment_id: .comment, outcome_id: ("outcome-" + .comment)}' ;;
  *) exit 1 ;;
esac
''')
        tracker.chmod(0o755)
        comments = self.home / "legacy-comments.json"
        settlements = self.home / "legacy-settlements.jsonl"
        self.env.update(OVERSEE_WATCH_TRACKER=str(tracker), ORCH_OWNER_EMAIL="owner@example.test",
                        LEGACY_COMMENTS=str(comments), LEGACY_SETTLEMENTS=str(settlements))
        comments.write_text(json.dumps({ask["issue"]: [] for ask in asks}))

        self.run_cli(repo, "compact")
        for name, envelopes in (("to-overseer", [*asks, failure]), ("to-lane", closes)):
            self.assertEqual([json.loads(line) for line in (box / f"{name}.jsonl").read_text().splitlines()],
                             envelopes)
        self.assertIn("read=read", self.run_cli(repo, "owner-answers").stdout)
        self.assertFalse(settlements.exists())

        comments.write_text(json.dumps({ask["issue"]: [
            {"id": f"question-{ask['id']}", "body": ask["text"], "user_email": "bot@example.test", "created_at": OLD},
            {"id": f"reply-{ask['id']}", "body": "A late reply.", "user_email": "owner@example.test",
             "created_at": FRESH, "parent_id": f"question-{ask['id']}", "bot_actor_id": None}
        ] for ask in asks}))
        self.assertIn("read=read", self.run_cli(repo, "owner-answers").stdout)
        self.assertIn("read=read", self.run_cli(repo, "owner-answers").stdout)
        requests = [json.loads(line) for line in settlements.read_text().splitlines()]
        self.assertEqual([(row["id"], row["issue"], row["comment"]) for row in requests], [
            (ask["id"], ask["issue"], f"question-{ask['id']}") for ask in asks])
        rows = [json.loads(line) for line in self.run_cli(repo, "events").stdout.splitlines()]
        for ask in asks:
            ask_id = ask["id"]
            saved = next(row for row in rows if row["id"] == ask_id)
            self.assertEqual(saved["legacy_settlement"], {"comment_id": f"question-{ask_id}",
                                                         "outcome_id": f"outcome-question-{ask_id}"})
            late = [row for row in rows if row.get("delivery_id") == f"linear:reply-{ask_id}"]
            self.assertEqual(len(late), 1)
            self.assertEqual((late[0]["re"], late[0]["ask_status"], late[0]["owner_question"]["text"]),
                             (ask_id, "closed", ask["text"]))

    def test_events_after_compaction(self):
        for name, replacement in (("physical-filter", "$physical > ($after | tonumber)"),
                                  ("missing-filter", "true")):
            repo, box = self.fixture()
            self.run_cli(repo, "compact")
            text = repo / "message.txt"
            text.write_text("another directive\n")
            self.run_cli(repo, "send", "--directive", "--file", str(text))
            events = [json.loads(row) for row in self.run_cli(repo, "events").stdout.splitlines()]
            mutant = self.mutant(name, "lane-mail", "$numbers[$physical - 1] > ($after | tonumber)", replacement)
            with self.assertRaises(AssertionError):
                self.filtered_events(repo, box, events, mutant)

    def test_empty_numbered_mailbox(self):
        repo, box = self.world()
        self.rows(box, "to-lane", [{"id": "original", "kind": "directive", "at": OLD}])
        (box / "to-lane.cursor").write_text("1\n")
        self.assertEqual(self.run_cli(repo, "compact").stdout,
                         "compacted item=overseer to-lane=1 to-overseer=0\n")
        self.assertEqual(self.run_cli(repo, "inbox", "--peek").stdout, "count=1 first=original\n")
        self.assertEqual(self.run_cli(repo, "pending").stdout, "")
        text = repo / "message.txt"
        text.write_text("new\n")
        self.run_cli(repo, "send", "--directive", "--file", str(text))
        event = json.loads(self.run_cli(repo, "events").stdout)
        self.assertEqual((event["line"], event["count"]), (2, 2))
        self.assertEqual(self.run_cli(repo, "inbox", "--peek").stdout.splitlines()[0], "count=2 first=original")

    def test_open_ask(self):
        cases = [
            ("unanswered", ["old-open"], "or unread or open_ask", "or unread or False"),
            ("answered", ["old-open"], 'row["class"] == "close"',
             'row["class"] in ("close", "resolution")'),
            ("resolved", [], 'row["class"] == "close"', 'row["class"] == "resolution"'),
            ("legacy", ["old-open"], None, None),
        ]
        for mode, expected, old, new in cases:
            variants = [SCRIPTS]
            if old is not None:
                variants.append(self.mutant(mode, "lib/lane-mail-store.py", old, new))
            for scripts in variants:
                with self.subTest(mode=mode, control=scripts != SCRIPTS):
                    repo, box = self.world()
                    self.rows(box, "to-overseer", [
                        {"id": "old-open", "kind": "ask", "to": "owner", "at": OLD}])
                    self.env["TEST_NOW"] = "946684800"
                    if mode == "answered":
                        text = repo / "message.txt"
                        text.write_text("continue\n")
                        self.run_cli(repo, "send", "--re", "old-open", "--file", str(text), scripts=scripts)
                    elif mode == "resolved":
                        self.run_cli(repo, "resolve", "--id", "old-open", scripts=scripts)
                    elif mode == "legacy":
                        # The pre-1.3 resolve producer wrote no closes field;
                        # the row reads as an owner answer.
                        self.rows(box, "to-lane", [{"id": "legacy-close", "kind": "answer",
                                                  "by": "text", "re": "old-open", "at": OLD}])
                    self.run_cli(repo, "inbox", scripts=scripts)
                    self.env["TEST_NOW"] = "1790870400"
                    self.run_cli(repo, "compact", scripts=scripts)
                    retained = [json.loads(row)["id"] for row in
                                (box / "to-overseer.jsonl").read_text().splitlines()]
                    if scripts == SCRIPTS:
                        self.assertEqual(retained, expected)
                        pending = [json.loads(row)["id"] for row in
                                   self.run_cli(repo, "pending", "--to", "owner").stdout.splitlines()]
                        self.assertEqual(pending, expected)
                        events = [json.loads(row) for row in self.run_cli(repo, "events").stdout.splitlines()]
                        self.assertEqual([row["id"] for row in events if row["kind"] == "ask"], expected)
                        self.assertEqual(len(events), 2 if mode in ("answered", "legacy") else len(expected))
                    else:
                        with self.assertRaises(AssertionError):
                            self.assertEqual(retained, expected)

    def test_partly_answered_exchange(self):
        started = "2026-09-23T16:00:00Z"  # Eight days before the fixture clock.
        later = "2026-09-24T16:00:00Z"
        note = {"id": "request", "kind": "directive", "from": "owner", "at": started}
        ask = {"id": "request", "kind": "ask", "to": "owner", "at": started}
        progress = {"id": "step", "kind": "notice", "to": "owner", "ref": "request",
                    "progress": True, "at": started}
        chain = [progress, {**progress, "id": "step-2", "ref": "step"},
                 {**progress, "id": "step-3", "ref": "step-2"}]
        reply = {"id": "final", "kind": "notice", "to": "owner", "ref": "request", "at": later}
        close = {"id": "close", "kind": "resolution", "re": "request", "by": "explicit", "at": later}
        for mode, lane, overseer, expected in (
                ("progress only", [note], [progress], ["request", "step"]),
                ("final reply", [note], [progress, reply], []),
                ("progress chain", [note], chain, ["request", "step", "step-2", "step-3"]),
                ("final reply to request", [note], [*chain, reply], []),
                ("final reply to a progress notice", [note], [*chain, {**reply, "ref": "step-3"}], []),
                ("explicit close", [close], [ask, *chain], [])):
            with self.subTest(mode=mode):
                repo, box = self.world()
                self.rows(box, "to-lane", lane)
                self.rows(box, "to-overseer", overseer)
                self.run_cli(repo, "inbox")
                self.run_cli(repo, "compact")
                events = self.run_cli(repo, "events").stdout.splitlines()
                self.assertEqual(sorted(json.loads(row)["id"] for row in events), expected)

    def test_refusal_beside_pre_1_3_close(self):
        # A Jarvis usage stop names its owner notice after compaction dropped
        # it, in a mailbox that still holds a pre-1.3 closing answer.
        repo, box = self.world()
        self.rows(box, "to-overseer", [
            {"id": "asked", "kind": "ask", "to": "owner", "at": FRESH},
            {"id": "usage-stop", "kind": "notice", "to": "owner", "from": "overseer", "at": OLD,
             "text": "Jarvis session s1 hit its five-hour limit."}])
        self.rows(box, "to-lane", [{"id": "pre-1.3-close", "kind": "answer", "by": "text",
                                    "re": "asked", "text": "a", "at": FRESH}])
        self.run_cli(repo, "inbox")
        self.run_cli(repo, "compact")
        ids = lambda name: [json.loads(row)["id"] for row in (box / name).read_text().splitlines()]
        self.assertEqual((ids("to-lane.jsonl"), ids("to-overseer.jsonl")), (["pre-1.3-close"], ["asked"]))
        text = repo / "message.txt"
        text.write_text("Recovered.\n")
        result = self.run_cli(repo, "notice", "--to", "owner", "--ref", "usage-stop", "--file", str(text),
                              check=False)
        self.assertEqual((result.returncode, result.stderr.splitlines()[:1]),
                         (2, ["lane-mail: ref-unknown=usage-stop"]), result.stderr)

    def nonowner_closed(self, scripts):
        for audience in ({"to": "peer"}, {}):
            repo, box = self.world()
            self.rows(box, "to-overseer", [
                {"id": name, "kind": "ask", "at": OLD, **audience}
                for name in ("closed", "open")])
            self.rows(box, "to-lane", [
                {"id": "close", "kind": "resolution", "by": "explicit", "re": "closed", "at": OLD}])
            self.run_cli(repo, "inbox", scripts=scripts)
            self.run_cli(repo, "compact", scripts=scripts)
            retained = [json.loads(row)["id"] for row in
                        (box / "to-overseer.jsonl").read_text().splitlines()]
            self.assertEqual(retained, ["open"])
            self.assertEqual((box / "to-lane.jsonl").read_text(), "")

    def test_nonowner_closed(self):
        self.nonowner_closed(SCRIPTS)
        mutant = self.mutant("nonowner-answer-only", "lib/lane-mail-store.py",
                             'else owner_closed | answers', 'else answers')
        with self.assertRaises(AssertionError):
            self.nonowner_closed(mutant)

    def peer_exchange(self, scripts):
        requester, requester_box = self.world()
        receiver, receiver_box = self.world()
        text = requester / "message.txt"
        self.env["TEST_NOW"] = "946684800"
        asks = []
        for words in ("closed", "open"):
            text.write_text(words + "\n")
            sent = self.run_cli(requester, "peer", "ask", "--repo", str(receiver), "--file", str(text))
            self.assertTrue(sent.stdout.startswith("id="), sent.stdout)
            asks.append(sent.stdout.strip()[3:])
        self.assertEqual([json.loads(row)["id"] for row in
                          self.run_cli(receiver, "inbox").stdout.splitlines()], asks)
        text.write_text("done\n")
        self.run_cli(receiver, "peer", "send", "--repo", str(requester), "--re", asks[0],
                     "--file", str(text), scripts=scripts)
        self.assertEqual(self.run_cli(requester, "wait", "--id", asks[0], "--timeout", "1",
                                     scripts=scripts).stdout, "done\n")
        self.assertEqual(self.run_cli(requester, "inbox", scripts=scripts).stdout, "")
        self.env["TEST_NOW"] = "1790870400"
        self.assertEqual(self.run_cli(receiver, "compact", scripts=scripts).stdout,
                         "compacted item=overseer to-lane=1 to-overseer=1\n")
        self.assertEqual(json.loads((receiver_box / "to-lane.jsonl").read_text())["id"], asks[1])
        self.assertEqual((receiver_box / "to-overseer.jsonl").read_text(), "")
        self.assertEqual(self.run_cli(requester, "compact").stdout,
                         "compacted item=overseer to-lane=1 to-overseer=1\n")
        self.assertEqual(json.loads((requester_box / "to-overseer.jsonl").read_text())["id"], asks[1])

    def test_peer_exchange(self):
        self.peer_exchange(SCRIPTS)
        mutant = self.mutant("unrecorded-reply", "lane-mail",
                             'lm_append_local "$TO_OVERSEER" "$line" lm_guard_reply_record || :',
                             ': "$line"')
        with self.assertRaisesRegex(AssertionError, "compacted item=overseer to-lane=0 to-overseer=0"):
            self.peer_exchange(mutant)
        frozen = self.mutant("wait-cursor-frozen", "lane-mail",
                             '        [ "$SEEN" -ge "$ANSWER_AT" ] || lm_cursor_write "$ANSWER_AT"',
                             '        :')
        with self.assertRaisesRegex(AssertionError, "done"):
            self.peer_exchange(frozen)

    def race(self, scripts):
        repo, box = self.world()
        path = box / "to-lane.jsonl"
        self.rows(box, "to-lane", [{"id": "expired", "kind": "directive", "at": OLD}])
        (box / "to-lane.cursor").write_text("1\n")
        ready, release, opened = [self.home / f"{name}-{self.serial}" for name in ("ready", "release", "opened")]
        for fifo in (ready, release, opened):
            os.mkfifo(fifo)
        fds = [os.open(fifo, os.O_RDWR) for fifo in (ready, release, opened)]
        env = dict(self.env, READY=str(ready), RELEASE=str(release), OPENED=str(opened))
        compact = subprocess.Popen([str(scripts / "lane-mail"), "compact", "--item", "overseer", "--root", str(repo)],
                                   cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        writer = None
        try:
            # FIFO readiness proves both processes reached the lock, rather
            # than assuming a scheduler speed through a sleep.
            self.assertTrue(select.select([fds[0]], [], [], 30)[0], "compactor reached rewrite")
            os.read(fds[0], 1)
            writer = subprocess.Popen(["bash", "-c", '''set -euo pipefail
. "$1/lib/file-lock.sh"
. "$1/lib/mailbox-append.sh"
original=$(declare -f orch_take_lock)
eval "${original/orch_take_lock/original_take_lock}"
orch_take_lock() { printf x > "$OPENED"; original_take_lock "$@"; }
printf '%s\\n' '{"id":"writer","kind":"directive"}' | mailbox_append_locked "$2" 30
''', "writer", str(SCRIPTS), str(path)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            self.assertTrue(select.select([fds[2]], [], [], 30)[0], "writer opened the locked inode")
            os.read(fds[2], 1)
            os.write(fds[1], b"x")
            out, err = compact.communicate(timeout=30)
            self.assertEqual(compact.returncode, 0, err)
            out, err = writer.communicate(timeout=30)
            self.assertEqual(writer.returncode, 0, err)
            self.assertEqual(json.loads(path.read_text())["id"], "writer")
        finally:
            for process in (compact, writer):
                if process and process.poll() is None:
                    process.kill()
                    process.communicate()
            for fd in fds:
                os.close(fd)

    def test_waiting_writer(self):
        paused = self.mutant("paused", "lib/lane-mail-store.py", "    os.lseek(fd, 0, os.SEEK_SET)\n    with os.fdopen(os.dup(fd), \"r+b\")",
                             '''    with open(os.environ["READY"], "w") as ready:
        ready.write("x")
    with open(os.environ["RELEASE"], "r") as release:
        release.read(1)
    os.lseek(fd, 0, os.SEEK_SET)
    with os.fdopen(os.dup(fd), "r+b")''')
        self.race(paused)
        path = paused / "lib/lane-mail-store.py"
        old = '    Path(str(path) + ".numbering").write_bytes'
        text = path.read_text()
        self.assertEqual(text.count(old), 1)
        path.write_text(text.replace(old, '''    replacement = Path(str(path) + ".replacement")
    replacement.write_bytes(kept)
    os.replace(replacement, path)
''' + old))
        with self.assertRaises((AssertionError, json.JSONDecodeError)):
            self.race(paused)

    def test_retention_floor(self):
        self.env["SLACK_THREAD_DAYS"] = "7"
        repo, box = self.world()
        self.rows(box, "to-overseer", [{"id": "relay-window", "kind": "notice", "at": "2026-09-25T16:00:00Z"}])
        self.assertEqual(self.run_cli(repo, "compact").stdout,
                         "compacted item=overseer to-lane=0 to-overseer=0\n")
        mutant = self.mutant("floor", "lane-mail",
                             '    [ "$COMPACT_DAYS" -ge "$THREAD_DAYS" ] || COMPACT_DAYS="$THREAD_DAYS"',
                             '    : "$COMPACT_DAYS" "$THREAD_DAYS"')
        self.assertEqual(self.run_cli(repo, "compact", scripts=mutant).stdout,
                         "compacted item=overseer to-lane=0 to-overseer=1\n")
        self.env["ORCH_RECORD_RETENTION_DAYS"] = "0"
        result = self.run_cli(repo, "compact", check=False)
        self.assertEqual(result.returncode, 2)
        self.assertIn("lane-mail: retention-invalid=0:7", result.stderr)
        mutant = self.mutant("invalid", "lane-mail",
                             '    [ "$COMPACT_DAYS" -gt 0 ] && [ "$THREAD_DAYS" -gt 0 ] || refuse retention-invalid "$COMPACT_DAYS:$THREAD_DAYS"',
                             '    : "$COMPACT_DAYS:$THREAD_DAYS"')
        self.assertEqual(self.run_cli(repo, "compact", scripts=mutant).returncode, 0)

    def test_archive_failure(self):
        repo, box = self.fixture()
        before = (box / "to-lane.jsonl").read_bytes()
        (self.bin / "tar").write_text('#!/bin/sh\nprintf partial > "$2"\nexit 1\n')
        (self.bin / "tar").chmod(0o755)
        result = self.run_cli(repo, "compact", check=False)
        self.assertEqual(result.returncode, 2)
        self.assertIn("lane-mail: archive-failed=", result.stderr)
        self.assertEqual((box / "to-lane.jsonl").read_bytes(), before)
        self.assertFalse((box / "to-lane.jsonl.numbering").exists())
        archive_dir = self.home / "fleet/archive" / repo.name / "oversee"
        self.assertEqual(list(archive_dir.iterdir()), [])
        mutant = self.mutant("no-archive", "lane-mail",
                             '      refuse archive-failed "$BOX" "$(cat -- "$WORK_DIR/archive.err")"',
                             '      : archive-failed "$BOX" "$(cat -- "$WORK_DIR/archive.err")"')
        self.assertEqual(self.run_cli(repo, "compact", scripts=mutant, check=False).returncode, 0)
        self.assertNotEqual((box / "to-lane.jsonl").read_bytes(), before)


unittest.main(verbosity=2)
