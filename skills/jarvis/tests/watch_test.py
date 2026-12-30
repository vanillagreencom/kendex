"""The shipped producer with real mailbox writes and explicit step barriers."""
import contextlib
import datetime
from concurrent.futures import Future, ThreadPoolExecutor
import errno
import fcntl
import hashlib
import importlib.util
import io
import json
import os
import re
import secrets
import select
import shlex
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from time import monotonic
import unittest
from unittest.mock import Mock, patch
import uuid
from fixtures.runtime_cache import AGENT_RUNTIME_CACHE
from mail_world import KENDEX, control_account, entry, listing, make_project, materialize_project

REPO = Path(__file__).resolve().parents[3]
SCRIPTS = REPO / "skills/jarvis/scripts"
BASH = os.environ["JARVIS_TEST_BASH"]
# The main's watch imports home.py from beside watch.py, the path entry its
# launcher puts first.
sys.path.append(str(SCRIPTS / "lib"))
import home


def load(path=SCRIPTS / "lib/watch.py"):
    spec = importlib.util.spec_from_file_location("jarvis_watch", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class SessionDiagnostics(unittest.TestCase):
    def test_answered_session_forwards_account_notices_to_the_journal(self):
        watch = load()
        selected = ["agent-runtime: account-retired account=old ends=2026-12-01 source=AGENT_RUNTIME_ACCOUNT_RETIRE",
                    "A diagnostic selected by the session."]
        answer = {"state": "running", "account": "/home/fleet/ready"}
        observer = Mock(bash=BASH, home=Path("/home/fleet"))
        for notices, expected in [(selected, selected), ([selected[0], 42], [])]:
            child = subprocess.CompletedProcess(
                [], 0, json.dumps(answer | {"account_notices": notices}),
                "agent-runtime: settings-migration reason=account-policy-legacy path=/home/other/policy\n",
            )
            journal = io.StringIO()
            with patch.object(watch, "run", return_value=child), contextlib.redirect_stderr(journal):
                self.assertEqual(watch.Watch.session(observer, "succeed", "succeed"), answer)
            self.assertEqual(journal.getvalue().splitlines(), expected)


class Producer(unittest.TestCase):
    def _callSetUp(self):
        self._setup_started = monotonic()
        try:
            super()._callSetUp()
        finally:
            self._setup_finished = monotonic()

    def doCleanups(self):
        started = monotonic()
        try:
            return super().doCleanups()
        finally:
            if hasattr(self, "_setup_finished"):
                print(f"case-timing suite=watch-loop case={self._testMethodName} "
                      f"setup={self._setup_finished - self._setup_started:.3f} "
                      f"test={started - self._setup_finished:.3f} cleanup={monotonic() - started:.3f}",
                      file=sys.stderr, flush=True)

    @classmethod
    def setUpClass(cls):
        seed = tempfile.TemporaryDirectory()
        cls.addClassCleanup(seed.cleanup)
        cls.project_seed = make_project(Path(seed.name) / "project")

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.packages = self.root / "producer"
        for name in ("jarvis", "mailbox", "slack"):
            shutil.copytree(REPO / "skills" / name / "scripts", self.packages / name / "scripts")
        for name in ("orch", "github", "agent-runtime"):
            self.packages.joinpath(name).symlink_to(REPO / "skills" / name, target_is_directory=True)
        self.scripts = self.packages / "jarvis/scripts"
        # The public status dependency starts healthy; cases supply recorded
        # CLI results without credentials or the relay's private files.
        self.slack_command = self.packages / "slack/scripts/slack"
        self.slack_command.write_text('#!/bin/sh\nprintf "slack: slack-relay=%s state=ok\\n" "$4"\n')
        self.mail_command = self.packages / "mailbox/scripts/lane-mail"
        self.home = self.project("home")
        self.peer = self.project("peer")
        self.registry = self.root / "registry"
        self.registry.write_text(listing(self.home, self.peer))
        self.env = {key: value for key, value in os.environ.items()
                    if key not in ("GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "XDG_STATE_HOME")
                    and key != "COMMUNICATION_TECHNICAL"
                    and not key.startswith(("JARVIS_", "ORCH_", "KENDEX_", "SLACK_"))}
        # gh samples a call's telemetry into a detached `gh send-telemetry`
        # that can still be writing under HOME, the scratch directory, at cleanup.
        self.env.update(PATH=str(self.bin)+os.pathsep+os.environ["PATH"], HOME=str(self.root),
                        REGISTRY=str(self.registry), PYTHONDONTWRITEBYTECODE="1", AGENT_RUNTIME_CACHE=AGENT_RUNTIME_CACHE,
                        GH_TELEMETRY="false")
        self.executable("kendex", KENDEX)
        self.module = load(self.scripts / "lib/watch.py")
        self.settings = dict(JARVIS_CONTROL_HOST="", JARVIS_MAIN_HOST="", JARVIS_LOG_DIR=str(self.root / "log"),
                             JARVIS_WAKE_SETTLE_SECS="15", JARVIS_VOICE_REMIND_SECS="0")

    def project(self, name):
        return materialize_project(self.project_seed, self.root / name)

    def executable(self, name, text):
        path = self.bin / name
        path.write_text(text)
        path.chmod(0o755)
        return path

    def command(self, args, root=None):
        return subprocess.run(list(map(str, args)), cwd=root or self.home, env=self.env,
                              capture_output=True, text=True, timeout=30)

    def mail(self, root, verb, text, *options):
        payload = self.root / "message"
        payload.write_text(text)
        result = self.command([REPO / "skills/mailbox/scripts/lane-mail", verb,
                               "--item", "overseer", "--file", payload, *options], root)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def read_pass(self, cursor=None):
        result = self.command([BASH, self.scripts / "vm-watch.sh", "--home", self.home,
                               "--cursor", json.dumps(cursor or {})])
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.split("\n")[:-1]
        return result.stdout, json.loads(lines[-1][8:])["roots"]

    def watch(self):
        return self.module.Watch(self.home, BASH, self.settings)

    def watch_line(self, stream, observed, prefix, unexpected=None):
        end = monotonic() + 12
        while select.select([stream], [], [], max(0, end - monotonic()))[0]:
            if monotonic() >= end:
                break
            line = stream.readline().decode().strip()
            self.assertTrue(line, observed)
            observed.append(line)
            self.assertNotEqual(line, unexpected, observed)
            if line.startswith(prefix):
                return line[len(prefix):]
        self.fail(f"timed out waiting for {prefix!r}: {observed}")

    def acquire_all(self, watch, now):
        return [row for target in watch.destinations for row in watch.acquire(now, target.key)]

    def intercept_mail(self, body):
        self.mail_command.write_text('#!/bin/sh\n' + body + '\nexec ' + shlex.quote(BASH) + ' ' +
            shlex.quote(str(REPO / "skills/mailbox/scripts/lane-mail")) + ' "$@"\n')

    def append(self, watch, content):
        watch.append(content + 'cursor: {"side":"local","roots":{}}\n')

    def inbox(self):
        path = self.home / "tmp/lane-mail/overseer/to-lane.jsonl"
        return [json.loads(row) for row in path.read_text().splitlines()] if path.exists() else []

    def peer_mail(self, sender, receiver, verb, words, *options):
        payload = self.root / "peer-message"
        payload.write_text(words)
        result = self.command([REPO / "skills/mailbox/scripts/lane-mail", "peer", verb,
                               "--repo", receiver, "--file", payload, *options], sender)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.split("id=", 1)[1].split()[0]

    def initial_pass(self, side="local", remote_home=None):
        args = [BASH, self.scripts / "vm-watch.sh", "--home", self.home, "--side", side]
        if remote_home is not None:
            args.extend(["--remote-home", remote_home])
        result = self.command(args)
        self.assertEqual(result.returncode, 0, result.stderr)
        path = self.root / (side.replace(":", "-") + ".pass")
        path.write_text(result.stdout)
        return path

    def late_ssh_reply(self, responder, target, words):
        payload = self.root / "late-message"
        payload.write_text(words)
        receipt = self.root / "late-answer"
        native = [BASH, REPO / "skills/mailbox/scripts/lane-mail", "peer"]
        ask = shlex.join(map(str, [*native, "ask", "--repo", responder, "--file", payload]))
        answer = shlex.join(map(str, [*native, "send", "--repo", target, "--file", payload]))
        hook = self.executable("late-reply", '#!/bin/sh\nset -e\n'
                               'asked=$(cd '+shlex.quote(str(self.home))+' && '+ask+')\n'
                               'cd '+shlex.quote(str(responder))+'\n'
                               +answer+' --re "${asked#id=}" > '+shlex.quote(str(receipt))+'\n')
        return hook, receipt

    def native_events(self, root, box):
        result = self.command([BASH, REPO / "skills/mailbox/scripts/lane-mail", "events",
                               "--item", "overseer", "--box", box, "--after", "0"], root)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        return self.module.mailbox_header(lines[0])[0], [json.loads(row) for row in lines[1:]]

    def test_watch_delivers_answers_for_jarvis_or_the_owner(self):
        other = self.project("other")
        remote = self.project("remote")
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        self.executable("ssh", '#!/bin/sh\n"${BEFORE_SSH:-true}" || exit\ncd '+shlex.quote(str(remote))
                        +' || exit\nexec '+shlex.quote(BASH)+' -s\n')

        foreign = self.peer_mail(self.peer, other, "ask", "Question from another overseer")
        own = self.peer_mail(self.home, other, "ask", "Question from Jarvis")
        owner = self.mail(self.peer, "ask", "Question for the owner", "--to", "owner",
                          "--recommend", "yes", "--effect", "none", "--options", "yes,no")

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()

            def acquire():
                received = {}
                for side, output, error, _ in self.acquire_all(watch, 0):
                    self.assertIsNone(error, (side, error))
                    watch.append(output)
                    received[side] = re.findall(r"^EVENT mail .* file=to-lane .*\n(\S+) answer re (\S+)$", output, re.M)
                    self.assertNotIn("cause", watch.cursors[side][str(self.peer)])
                return received

            acquire()
            skipped = self.peer_mail(other, self.peer, "send", "Unrelated answer", "--re", foreign)
            self.assertEqual(acquire(), {"local": [], "ssh:fixture": []})
            for side in ("local", "ssh:fixture"):
                self.assertEqual(watch.cursors[side][str(self.peer)]["to-lane"]["last_id"], skipped)

            # Route the reply through the watched peer's mailbox while its
            # referenced ask remains recorded under Jarvis's own checkout.
            reply = self.peer_mail(other, self.peer, "send", "Answer for Jarvis", "--re", own)
            owner_ask = owner.stdout.split("id=", 1)[1].split()[0]
            answer = self.mail(self.peer, "send", "Answer from the owner", "--re", owner_ask)
            expected = [(reply, own), (answer.stdout.split("id=", 1)[1].split()[0], owner_ask)]
            self.assertEqual(acquire(), {"local": expected, "ssh:fixture": expected})
            self.assertEqual(acquire(), {"local": [], "ssh:fixture": []})
            hook, receipt = self.late_ssh_reply(other, self.peer, "Reply completed after SSH launch")
            with patch.dict(os.environ, BEFORE_SSH=str(hook)):
                [(_, output, error, _)] = watch.acquire(0, "ssh:fixture")
            self.assertIsNone(error)
            self.assertIn(receipt.read_text().split("id=", 1)[1].split()[0] + " answer re ", output)

    def test_local_finalizes_peer_replies_after_every_root(self):
        target = self.project("target")
        responder = self.project("responder")
        self.registry.write_text(listing(self.peer, target))
        foreign_ask = self.peer_mail(self.peer, responder, "ask", "An earlier unrelated question")
        foreign = self.peer_mail(responder, self.peer, "send", "An earlier unrelated reply", "--re", foreign_ask)
        events = self.module.mailbox_events
        late = []

        def deliver_before_target(bash, root, box, after=0):
            if root == target and box == "to-lane" and not late:
                ask = self.peer_mail(self.home, responder, "ask", "Question asked while scanning")
                late.append(self.peer_mail(responder, target, "send", "Reply sent while scanning", "--re", ask))
            return events(bash, root, box, after)

        with patch.dict(os.environ, self.env, clear=True), patch.object(self.module, "mailbox_events", deliver_before_target):
            output = self.module.mail_pass(BASH, self.home, "local", {})
        self.assertNotIn(f"{foreign} answer re ", output)
        self.assertIn(f"{late[0]} answer re ", output)
        roots = json.loads(output.splitlines()[-1][8:])["roots"]
        self.assertEqual(roots[str(self.peer)]["to-lane"]["last_id"], foreign)
        self.assertEqual(roots[str(target)]["to-lane"]["last_id"], late[0])

    def test_owner_ask_changes_rewrite_the_change_record(self):
        remote = self.project("remote")
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        self.executable("ssh", '#!/bin/sh\ncd '+shlex.quote(str(remote))+' || exit\nexec '+shlex.quote(BASH)+' -s\n')
        self.env["XDG_STATE_HOME"] = str(self.root / "state")
        lane_mail = REPO / "skills/mailbox/scripts/lane-mail"
        asked = []

        def ask():
            result = self.mail(self.peer, "ask", "Question %d for the owner" % len(asked), "--to", "owner",
                               "--recommend", "yes", "--effect", "none", "--options", "yes,no")
            asked.append(result.stdout.split("id=", 1)[1].split()[0])

        def unrelated():
            self.mail(self.peer, "notice", "A note for the owner", "--to", "owner")
            self.peer_mail(self.peer, self.home, "send", "A peer reply",
                           "--re", self.peer_mail(self.home, self.peer, "ask", "A peer question"))

        def close():
            result = self.command([lane_mail, "resolve", "--item", "overseer", "--id", asked[0]], self.peer)
            self.assertEqual(result.returncode, 0, result.stderr)

        def reserve():
            # A reservation is a private record: the ask's row changes with no public envelope.
            public = self.native_events(self.peer, "to-overseer")[1]
            result = self.command([lane_mail, "reserve", "--item", "overseer", "--id", asked[0]], self.peer)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(len(self.native_events(self.peer, "to-overseer")[1]), len(public))

        def jarvis_ask():
            self.mail(self.home, "ask", "Question from Jarvis for the owner", "--to", "owner",
                      "--recommend", "yes", "--effect", "none", "--options", "yes,no")

        def unwritable(record):
            record.unlink()
            record.parent.rmdir()
            record.parent.write_text("")

        # (step, mail it sends, destinations whose passes are accepted, whether
        # the record moves). Both destinations read the same mailboxes.
        steps = [
            ("first-pass", None, ("local", "ssh:fixture"), False),
            ("unrelated-mail", unrelated, ("local", "ssh:fixture"), False),
            ("owner-ask", ask, ("local",), True),
            ("no-mail", None, ("local",), False),
            ("reservation", reserve, ("local",), True),
            ("owner-answer", lambda: self.mail(self.peer, "send", "Yes", "--re", asked[0]), ("local",), True),
            ("close", close, ("local",), True),
            ("ssh-destination", None, ("ssh:fixture",), True),
            ("home-unlisted", lambda: self.registry.write_text(listing(self.peer)), ("local",), False),
            ("unlisted-home-ask", jarvis_ask, ("local",), True),
            ("failed-write", ask, ("local",), False),
            ("owed-write", None, ("local",), True),
        ]
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()):
            record = home.home_state(str(self.home)) / self.module.OWNER_ASKS_CHANGED
            watch = self.watch()
            previous = None
            for step, send, sides, moves in steps:
                with self.subTest(step=step):
                    if send is not None:
                        send()
                    if step == "failed-write":
                        unwritable(record)
                    if step == "owed-write":
                        record.parent.unlink()
                    outputs = [row for side in sides for row in watch.acquire(0, side)]
                    self.assertEqual([error for _, _, error, _ in outputs], [None] * len(sides))
                    watch.accept(outputs)
                    current = record.read_text() if record.is_file() else None
                    self.assertEqual(current is not None and current != previous, moves, (previous, current))
                    if moves:
                        self.assertRegex(current, r"\Aat=[0-9]+ revision=[0-9a-f]{32}\n\Z")
                        previous = current
            self.assertEqual(previous.count("Question"), 0)

            # A satellite serves no owner asks, so its watch writes no record.
            self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home", JARVIS_LOG_DIR=str(self.root / "satellite"))
            satellite = self.watch()
            self.mail(self.home, "ask", "Question for the owner", "--to", "owner",
                      "--recommend", "yes", "--effect", "none", "--options", "yes,no")
            [(_, output, error, _)] = satellite.acquire(0)
            self.assertIsNone(error)
            self.assertTrue(json.loads(output.splitlines()[-1][8:])["owner_asks"])
            satellite.accept([("local", output, None, [])])
            self.assertEqual(record.read_text(), previous)

    def test_recorded_own_answers_pass_with_no_event(self):
        # The home records an answer's delivery id before Jarvis sends it. Only
        # that record makes an answer Jarvis's own: no sender, kind or key form does.
        records = self.home / "tmp/jarvis-own-sends"
        records.mkdir(parents=True)
        escape = self.home / "tmp/escape"
        escape.write_text("")

        def ask(text):
            result = self.mail(self.peer, "ask", text, "--to", "owner", "--recommend", "yes",
                               "--effect", "none", "--options", "yes,no")
            return result.stdout.split("id=", 1)[1].split()[0]

        def answer(ask_id, words, key, verb="resolve", sender="owner"):
            payload = self.root / "answer"
            payload.write_text(words)
            form = ["--id", ask_id, "--text", payload] if verb == "resolve" else ["--re", ask_id, "--file", payload]
            result = self.command([REPO / "skills/mailbox/scripts/lane-mail", verb, "--item", "overseer", *form,
                                   "--sender", sender, "--delivery-id", key], self.peer)
            self.assertEqual(result.returncode, 0, result.stderr)

        def own(ask_id, words, verb="resolve", sender="owner"):
            key = "jarvis-answer-%s-%s" % (ask_id, secrets.token_hex(6))
            records.joinpath(key).write_text("")
            answer(ask_id, words, key, verb, sender)
            return key

        answered_by_jarvis, ruled = ask("question Jarvis answers three times"), ask("question Jarvis rules on")
        delivered = {}
        for label in ("unrecorded", "relay", "console", "path"):
            delivered[label] = ask(label + " question")
        # Each reply takes its own key, so the owner's return to an earlier
        # answer still lands, as a late reply to the closed ask; the ruling is
        # Jarvis's own words.
        own_keys = [own(answered_by_jarvis, words) for words in ("yes", "no", "yes")]
        # A retry of one reply reuses its key and lands nothing new.
        answer(answered_by_jarvis, "yes", own_keys[2])
        own_keys.append(own(ruled, "no", "send", "jarvis"))
        _, lane = self.native_events(self.peer, "to-lane")
        self.assertEqual([(row["delivery_id"], row["text"]) for row in lane
                          if row["kind"] == "answer" and row["re"] == answered_by_jarvis],
                         list(zip(own_keys[:3], ("yes", "no", "yes"))))
        answer(delivered["unrecorded"], "yes", "jarvis-answer-" + delivered["unrecorded"])
        answer(delivered["relay"], "yes", "C1:relay", "send")
        answer(delivered["console"], "yes", "owner-ask-console", "send")
        answer(delivered["path"], "yes", "../escape")
        self.mail(self.peer, "notice", "a peer notice", "--to", "owner")
        self.mail(self.peer, "send", "an unacknowledged directive", "--directive")
        directive = self.owner_note("an owner directive")
        self.clock(1800)

        def answered(output):
            return re.findall(r"^\S+ answer re (\S+)$", output, re.M)

        # A pass whose cursor never commits leaves every record, so its replay
        # from the same cursor passes the same answers.
        for output, cursor in (self.read_pass(), self.read_pass()):
            self.assertEqual(answered(output), list(delivered.values()))
            self.assertEqual(output.count("a peer notice\n"), 1)
            self.assertEqual(len(re.findall(r"^EVENT overseer-unread repo=peer ", output, re.M)), 1)
            self.assertEqual(re.findall(r"^EVENT owner-unread id=(\S+) ", output, re.M), [directive])
            self.assertEqual(cursor[str(self.peer)]["own_sends"], own_keys)
            self.assertEqual(sorted(path.name for path in records.iterdir()), sorted(own_keys))

        # A failed read from the committed cursor keeps that cursor's own_sends
        # while it removes the spent records; the recovered pass, as a
        # restarted loop reads, delivers nothing twice.
        self.intercept_mail('if [ "$PWD" = '+shlex.quote(str(self.peer))+' ] && [ "$1" = drain ]; then\nexit 1\nfi')
        _, failed = self.read_pass(cursor)
        self.assertEqual(failed[str(self.peer)]["cause"]["key"][0], "mailbox-receipts")
        self.assertEqual(failed[str(self.peer)]["own_sends"], own_keys)
        shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
        output, recovered = self.read_pass(failed)
        self.assertEqual(answered(output), [])
        self.assertNotIn("own_sends", recovered[str(self.peer)])
        self.assertEqual(list(records.iterdir()), [])
        self.assertTrue(escape.exists())

    def test_ssh_destination_passes_answers_the_main_home_recorded(self):
        # The SSH pass reads the mailbox on its host; the records stay in the
        # main home, which judges the candidates the host returns.
        remote = self.project("remote")
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        self.executable("ssh", '#!/bin/sh\ncd '+shlex.quote(str(remote))+' || exit\nexec '+shlex.quote(BASH)+' -s\n')
        records = self.home / "tmp/jarvis-own-sends"
        records.mkdir(parents=True)
        asks = []
        for text in ("question Jarvis answers", "question another overseer settles"):
            result = self.mail(self.peer, "ask", text, "--to", "owner", "--recommend", "yes",
                               "--effect", "none", "--options", "yes,no")
            asks.append(result.stdout.split("id=", 1)[1].split()[0])
        key = "jarvis-answer-%s-%s" % (asks[0], secrets.token_hex(6))
        records.joinpath(key).write_text("")
        for ask_id, delivery in ((asks[0], key), (asks[1], "C1:relay")):
            self.mail(self.peer, "send", "yes", "--re", ask_id, "--sender", "owner", "--delivery-id", delivery)
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            checks = {}
            [(_, output, error, _)] = watch.acquire(0, "ssh:fixture", checks=checks)
            self.assertIsNone(error)
            watch.append(output)
            self.assertEqual(re.findall(r"^\S+ answer re (\S+)$", output, re.M), [asks[1]])
            self.assertEqual(watch.cursors["ssh:fixture"][str(self.peer)]["own_sends"], [key])
            self.assertTrue(records.joinpath(key).exists())
            [(_, output, error, _)] = watch.acquire(0, "ssh:fixture", checks=checks)
            self.assertIsNone(error)
            watch.append(output)
            self.assertEqual(re.findall(r"^\S+ answer re (\S+)$", output, re.M), [])
            self.assertNotIn("own_sends", watch.cursors["ssh:fixture"][str(self.peer)])
            self.assertEqual(list(records.iterdir()), [])

    def test_host_mail_poll_reuses_reads_until_mail_or_deadline_changes(self):
        remote = self.project("remote")
        self.registry.write_text(listing(self.peer, remote))
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        self.executable("ssh", "#!/bin/sh\ncd " + shlex.quote(str(remote)) + " || exit\nexec " + shlex.quote(BASH) + " -s\n")
        reads = self.root / "host-reads"
        self.intercept_mail('[ "$1" != drain ] || printf "%s\\n" "$PWD" >> ' + shlex.quote(str(reads)))
        self.clock(0)
        unread = self.mail(remote, "send", "Waiting directive", "--directive")
        oldest = re.search(r"\bid=(\S+)", unread.stdout)[1]
        side = "ssh:fixture"

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                ThreadPoolExecutor(max_workers=1) as passes:
            watch = self.watch()
            watch.next_wall = watch.next_relay = watch.next_report = watch.next_unanswered = 10 ** 9
            watch.next_presence = {target.key: 10 ** 9 for target in watch.destinations}
            local = Future()

            def acquire(seconds, *expected_reads):
                reads.write_text("")
                with patch.object(self.module.time, "monotonic", return_value=seconds):
                    watch._poll(passes, local, seconds)
                    watch.mail_pending[side].result(timeout=30)
                    watch._poll(passes, local, seconds)
                self.assertCountEqual(reads.read_text().splitlines(), list(map(str, expected_reads)))
                self.assertNotIn(side + "_failure", watch.state)

            acquire(0, self.peer, remote)
            held = watch.cursors[side][str(remote)]
            ask = self.mail(self.peer, "ask", "Fresh host question", "--to", "owner",
                            "--options", "yes,no", "--recommend", "yes", "--effect", "none")
            ask_id = re.search(r"\bid=(\S+)", ask.stdout)[1]
            answer = self.mail(self.peer, "send", "yes", "--re", ask_id, "--sender", "owner", "--delivery-id", "fixture-answer")
            answer_id = re.search(r"\bid=(\S+)", answer.stdout)[1]
            acquire(60, self.peer)
            self.assertEqual(watch.cursors[side][str(remote)], held)
            self.assertEqual(watch.cursors[side][str(self.peer)]["to-lane"]["last_id"], answer_id)
            log = watch.log.read_bytes()
            self.assertIn(f"{answer_id} answer re {ask_id}\n".encode(), log)
            self.assertNotIn(b"EVENT overseer-unread", log)
            _, _, records = self.module.decode_log(log, 0)
            self.assertTrue(records[-1][1]["owner_asks"])

            self.clock(901)
            acquire(120, remote)
            self.assertEqual(watch.cursors[side][str(remote)]["unread"], oldest)
            self.assertEqual(watch.log.read_bytes().count(b"EVENT overseer-unread"), 1)

            outbound = watch.cursors[side][str(self.peer)]["to-overseer"]
            mark = [outbound["count"], outbound["first"]]
            watch.state["owed"] = {side: {str(self.peer): mark}}
            acquire(180, self.peer)
            self.assertEqual(watch.cursors[side][str(self.peer)]["seen"], mark)
            self.assertNotIn(side, watch.state["owed"])

    @unittest.skipUnless(sys.platform == "linux" and os.sysconf("SC_PAGE_SIZE") == 4096,
                         "reproduces the Linux 128 KiB argument limit with real checkout paths")
    def test_bundled_host_pass_keeps_wide_mailbox_checks(self):
        # The retained checks for eleven valid roots cross Linux's 128 KiB
        # single-argument limit while the saved cursor still fits.
        prefix = self.root.joinpath(*(["🚀" * 60] * 7), "🚀" * 50)
        padding = 5850 - len(json.dumps(str(prefix / "box-00"))) - 1
        prefix /= "a" * padding
        roots = [self.project(prefix / f"box-{index:02d}") for index in range(11)]
        for root in roots:
            box = root / "tmp/lane-mail/overseer"
            box.mkdir(parents=True)
            (box / "to-lane.jsonl").touch()
            (box / "to-overseer.jsonl").touch()
            (box / "to-lane.cursor").write_text("0\n")
        self.registry.write_text(listing(*roots))
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        self.executable("ssh", "#!/bin/sh\ncd " + shlex.quote(str(self.home)) + " || exit\nexec "
                        + shlex.quote(BASH) + " -s\n")
        reads = self.root / "host-reads"
        self.intercept_mail('[ "$1" != drain ] || printf "%s\\n" "$PWD" >> ' + shlex.quote(str(reads)))
        side = "ssh:fixture"

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            checks = {}

            def acquire(memory, expected_reads):
                reads.write_text("")
                result = watch.acquire(0, side, checks=memory)
                [(_, output, error, _)] = result
                self.assertIsNone(error)
                self.assertCountEqual(reads.read_text().splitlines(), list(map(str, expected_reads)))
                watch.accept(result)
                self.assertGreater(len(json.dumps(memory)), 128 * 1024)
                return output

            acquire(checks, roots)
            saved = watch.cursors[side]
            self.assertLess(len(json.dumps(saved)), 128 * 1024)

            unchanged = acquire(checks, [])
            self.assertNotIn("EVENT ", unchanged)
            self.assertEqual(watch.cursors[side], saved)

            notice = self.mail(roots[0], "notice", "Fresh wide-map notice", "--to", "owner")
            changed = str(roots[0])
            output = acquire(checks, roots[:1])
            self.assertIn("Fresh wide-map notice\n", output)
            self.assertEqual(watch.cursors[side][changed]["to-overseer"]["last_id"],
                             re.search(r"\bid=(\S+)", notice.stdout)[1])
            self.assertEqual({root: record for root, record in watch.cursors[side].items() if root != changed},
                             {root: record for root, record in saved.items() if root != changed})

    def test_ssh_host_cannot_name_an_own_send_record(self):
        # A host's reply is data: an own_sends entry it returns names no file
        # the main home removes, however its path reads.
        remote = self.project("remote")
        self.settings["JARVIS_REMOTE_HOSTS"] = "fixture"
        forge = ("import json, sys\nstate, rows, owner_asks = json.load(sys.stdin)\n"
                 "for record in state.values():\n    record['own_sends'] = ['../sentinel']\n"
                 "print(json.dumps([state, rows, owner_asks]))\n")
        self.executable("ssh", '#!/bin/sh\ncd '+shlex.quote(str(remote))+' || exit\n'
                        + shlex.quote(BASH)+' -s | python3 -c '+shlex.quote(forge)+'\n')
        # The record folder exists, as it does once Jarvis has answered, so
        # a ../ entry resolves beside it.
        (self.home / "tmp/jarvis-own-sends").mkdir(parents=True)
        sentinel = self.home / "tmp/sentinel"
        sentinel.write_text("")
        self.mail(self.peer, "notice", "a peer notice", "--to", "owner")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            for _ in range(2):
                [(_, output, error, _)] = watch.acquire(0, "ssh:fixture")
                self.assertIsNone(error)
                watch.append(output)
                self.assertTrue(sentinel.exists())
                self.assertFalse(any("own_sends" in record for record in watch.cursors["ssh:fixture"].values()))

    def test_initial_pass_boundary_uses_logical_positions(self):
        self.clock(-100 * 86400)
        self.mail(self.peer, "notice", "expired before adoption", "--to", "owner")
        self.bin.joinpath("date").unlink()
        boundary = self.mail(self.peer, "notice", "retained adoption boundary", "--to", "owner")
        boundary_id = boundary.stdout.split("id=", 1)[1].split()[0]
        # The public pass marks notices seen before the real compactor runs.
        self.read_pass()
        compact = self.command([BASH, REPO / "skills/mailbox/scripts/lane-mail", "compact",
                                "--item", "overseer"], self.peer)
        self.assertEqual(compact.returncode, 0, compact.stderr)
        captured = self.initial_pass()
        self.assertIn("retained adoption boundary", captured.read_text())
        count, retained = self.native_events(self.peer, "to-overseer")
        physical = self.peer.joinpath("tmp/lane-mail/overseer/to-overseer.jsonl").read_bytes().splitlines()
        self.assertGreater(count, len(physical))
        self.assertEqual([row["id"] for row in retained], [boundary_id])
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.module.Watch(self.home, BASH, self.settings, [captured])
            later = self.mail(self.peer, "notice", "switch-time adoption notice", "--to", "owner")
            later_id = later.stdout.split("id=", 1)[1].split()[0]
            watch.tick(0, watch.acquire(0))
        body = self.inbox()[0]["text"]
        self.assertEqual([line for line in body.splitlines() if line in
                          ("retained adoption boundary", "switch-time adoption notice", "expired before adoption")],
                         ["switch-time adoption notice"], "adopted boundary replay")
        _, retained = self.native_events(self.peer, "to-overseer")
        self.assertEqual([row["id"] for row in retained], [boundary_id, later_id])

    def test_initial_pass_home_inbox_handoff(self):
        before = self.owner_note("owner before boundary")
        captured = self.initial_pass()
        self.assertNotIn("owner before boundary", captured.read_text())
        drained = self.command([BASH, REPO / "skills/mailbox/scripts/lane-mail", "inbox", "--item", "overseer"])
        self.assertEqual(drained.returncode, 0, drained.stderr)
        self.assertIn(before, drained.stdout)
        self.assertIn("owner before boundary", drained.stdout)
        later = self.owner_note("owner after boundary")
        with patch.dict(os.environ, self.env, clear=True):
            watch = self.module.Watch(self.home, BASH, self.settings, [captured])
            watch.accept(watch.acquire(0))
        self.assertEqual([row["id"] for row in watch.state["unanswered"]["pending"]], [later])
        _, retained = self.native_events(self.home, "to-lane")
        self.assertEqual([(row["id"], row["text"]) for row in retained],
                         [(before, "owner before boundary"), (later, "owner after boundary")])

    def test_initial_pass_destination_and_root_identity(self):
        equal = self.project("another/peer")
        remote_home = self.project("remote-home")
        roots = (self.peer, equal)
        self.registry.write_text(listing(*roots))
        self.settings.update(JARVIS_CONTROL_HOST="alpha", JARVIS_REMOTE_HOSTS="beta gamma",
                             JARVIS_WAKE_SETTLE_SECS="0")
        self.env.update(JARVIS_CONTROL_HOST="alpha", JARVIS_REMOTE_HOSTS="beta gamma")
        self.executable("ssh", '#!/bin/sh\n"${BEFORE_SSH:-true}" || exit\ncd '+shlex.quote(str(remote_home))
                        +' || exit\nexec '+shlex.quote(BASH)+' -s\n')
        for root in roots:
            self.mail(root, "notice", "before " + str(root), "--to", "owner")
        # The shim gives each destination the same full registry paths, as separate machine views.
        hook, receipt = self.late_ssh_reply(equal, self.peer, "Answer for the adoption handoff")
        with patch.dict(self.env, BEFORE_SSH=str(hook)):
            remote_pass = self.initial_pass("ssh:alpha", remote_home)
        answer = receipt.read_text().split("id=", 1)[1].split()[0]
        self.assertIn(f"{answer} answer re ", remote_pass.read_text())
        captured = [self.initial_pass(), remote_pass]
        for root in roots:
            self.mail(root, "notice", "between alias captures " + str(root), "--to", "owner")
        captured.append(self.initial_pass("ssh:beta", remote_home))
        expected_seeds = {json.loads(path.read_text().splitlines()[-1][8:])["side"]:
                          json.loads(path.read_text().splitlines()[-1][8:])["roots"] for path in captured}
        for root in roots:
            self.assertLess(expected_seeds["ssh:alpha"][str(root)]["to-overseer"]["count"],
                            expected_seeds["ssh:beta"][str(root)]["to-overseer"]["count"])
        self.assertEqual(expected_seeds["ssh:alpha"][str(self.peer)]["to-lane"]["last_id"], answer)
        snapshots = []
        original_atomic = self.module.atomic_json
        def observe_save(path, state):
            snapshots.append(json.loads(json.dumps(state)))
            original_atomic(path, state)
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            with patch.object(self.module, "atomic_json", side_effect=observe_save):
                watch = self.module.Watch(self.home, BASH, self.settings, captured)
            self.assertTrue(snapshots)
            for saved in snapshots:
                self.assertEqual(saved["cursors"], expected_seeds)
                self.assertEqual((saved["offset"], saved["spans"], saved["due"], saved["pending"]), (0, [], None, None))
                self.assertEqual(saved["legacy_control_host"], "alpha")
            generation = watch.state["generation"]
            for root in roots:
                self.mail(root, "notice", "after " + str(root), "--to", "owner")
            new_root = self.project("new/peer")
            self.mail(new_root, "notice", "new root retained history", "--to", "owner")
            self.registry.write_text(listing(*roots, new_root))
            self.settings["JARVIS_REMOTE_HOSTS"] = "gamma beta alpha"
            watch = self.watch()
            self.assertEqual(watch.state["generation"], generation)
            watch.tick(0, self.acquire_all(watch, 0))
        bodies = "\n".join(row["text"] for row in self.inbox())
        blocks = bodies.split("EVENT mail ")[1:]
        observed = []
        for block in blocks:
            header, _, text = block.split("\n", 2)
            destination, root = re.search(r" destination=(\S+) root=(\S+)$", header).groups()
            observed.append((destination, root, text.strip()))
        expected = [(side, str(root), "after " + str(root))
                    for side in ("local", "ssh:alpha", "ssh:beta", "ssh:gamma") for root in roots]
        expected.extend((side, str(root), "between alias captures " + str(root))
                        for side in ("local", "ssh:alpha", "ssh:gamma") for root in roots)
        expected.extend(("ssh:gamma", str(root), "before " + str(root)) for root in roots)
        expected.extend((side, str(new_root), "new root retained history")
                        for side in ("local", "ssh:alpha", "ssh:beta", "ssh:gamma"))
        expected.append(("ssh:gamma", str(self.peer), "Answer for the adoption handoff"))
        self.assertCountEqual(observed, expected)

    def test_control_user_passes(self):
        # With JARVIS_CONTROL_USER set, the control host's mail and presence
        # passes read and renew the account's clone, the one owner-note sends
        # to, never the SSH user's clone of the same repository.
        clones = {}
        for name, base in (("ssh-user", self.root / "remote-home"), ("account", self.root / "overseer-account")):
            clones[name] = self.project(base.relative_to(self.root) / "dev/app")
            clones[name].joinpath("kendex.settings.toml").write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "hold"\n')
            self.mail(clones[name], "notice", "reply in the " + name + " clone", "--to", "owner")
        remote_registry = self.root / "remote-registry"
        remote_registry.write_text(listing(clones["ssh-user"]))
        control_account(self.executable, self.bin, self.root / "overseer-account", [clones["account"]])
        options_log = self.root / "ssh-options"
        self.executable("ssh", '#!/bin/sh\n'
                        'while [ "$1" = -o ]; do printf "%s\\n" "$2" >> "$SSH_OPTIONS"; shift 2; done\n'
                        'printf "%s\\n" "$1" >> "$SSH_OPTIONS"\n'
                        'shift\ncd "$REMOTE_HOME" || exit 1\n'
                        'HOME="$REMOTE_HOME" REGISTRY="$REMOTE_REGISTRY" exec sh -c "$*"\n')
        self.env.update(REMOTE_HOME=str(self.root / "remote-home"), REMOTE_REGISTRY=str(remote_registry),
                        ACCOUNT=str(self.root / "overseer-account"), JARVIS_CONTROL_HOST="alpha", SSH_OPTIONS=str(options_log),
                        JARVIS_CONTROL_USER="overseer")
        self.settings.update(JARVIS_CONTROL_HOST="alpha", JARVIS_CONTROL_USER="overseer")
        control_dir = Path(self.env["HOME"]) / ".cache" / "jarvis-ssh"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                patch.object(self.module, "SSH_CONTROL_DIR_MAX_BYTES", len(os.fsencode(control_dir))), \
                patch.object(self.module.Watch, "live", lambda watch, now=None: True):
            watch = self.watch()
            [(side, output, error, _)] = watch.acquire(0, "ssh:alpha")
            presence = watch.presence("ssh:alpha")
        self.assertIsNone(error)
        control_path = str(control_dir).replace("%", "%%")
        options = ["ControlMaster=auto", "ControlPersist=60", f'ControlPath="{control_path}/%C"',
                   "ServerAliveInterval=15", "ServerAliveCountMax=3", "alpha"]
        self.assertEqual(options_log.read_text().splitlines(), options * 2)
        self.assertEqual(control_dir.stat().st_mode & 0o777, 0o700)
        self.assertEqual(re.findall(r"^EVENT mail repo=app file=to-overseer destination=ssh:alpha root=(\S+)$",
                                    output, re.M), [str(clones["account"])])
        self.assertIn("reply in the account clone", output)
        self.assertEqual(self.initial_pass("ssh:alpha", clones["account"]).read_text(), output)
        self.assertEqual([tuple(row) for row in presence], [(str(clones["account"]), "ok", None)])
        self.assertEqual([clone.joinpath("hold").exists() for clone in clones.values()], [False, True])

    def test_host_ssh_options_fit_the_socket_path(self):
        target = self.module.Destination("ssh:alpha", "alpha", None)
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
            with self.subTest(home=home), patch.object(Path, "home", return_value=home), \
                    patch.object(Path, "mkdir", autospec=True) as mkdir, patch.object(Path, "chmod", autospec=True) as chmod:
                for command in ("bash -s", "kendex project list --json"):
                    self.assertEqual(self.module.host_args(target, command), ["ssh", *options, "alpha", command])
                if config_home:
                    mkdir.assert_called_with(control_dir, mode=0o700, parents=True, exist_ok=True)
                    chmod.assert_called_with(control_dir, 0o700)
                else:
                    mkdir.assert_not_called()
                    chmod.assert_not_called()

    def test_initial_pass_refusals_leave_state_unchanged(self):
        self.mail(self.peer, "notice", "retained through refusal", "--to", "owner")
        candidate = self.command([BASH, self.scripts / "vm-watch.sh", "--side", "ssh:alpha", "--mail-candidates"])
        self.assertEqual(candidate.returncode, 0, candidate.stderr)
        captured = self.initial_pass()
        original = captured.read_bytes()
        footer = json.loads(original.splitlines()[-1][8:])
        def changed(**fields):
            record = dict(footer, **fields)
            return original[:original.rfind(b"cursor: ")] + b"cursor: " + json.dumps(record).encode() + b"\n"
        cases = [("malformed", b"cursor: {invalid}\n", "pass-unread"),
                 ("private-candidates", candidate.stdout.encode(), "pass-unread"),
                 ("later-invalid", b"cursor: {invalid}\n", "pass-unread"),
                 ("truncated", original[:-1], "pass-unread"),
                 ("two-passes", original * 2, "pass-unread"),
                 ("no-roots", changed(roots=[]), "pass-unread"),
                 ("duplicate", original, "destination-repeated"),
                 ("failed-root", changed(roots={str(self.peer): {"cause": {"key": ["read", "exit", "1"]}}}), "root-failed")]
        cases.extend((side, changed(side=side), "destination-unknown")
                     for side in ("ssh:undeclared", "host", "relay", "report", "forward", "consumer"))
        cases.append(("satellite-side", changed(side="ssh:alpha"), "destination-unknown"))
        cases.extend((name, original, "state-exists")
                     for name in ("empty-state", "empty-log", "footer-log", "established", "pending",
                                  "legacy-dormant", "legacy-frozen"))
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            for index, (name, data, code) in enumerate(cases):
                with self.subTest(case=name):
                    directory = self.root / ("refusal-%s" % index)
                    directory.mkdir()
                    self.settings["JARVIS_LOG_DIR"] = str(directory)
                    self.settings.update(JARVIS_MAIN_HOST="main:/srv/home" if name == "satellite-side" else "",
                                         JARVIS_CONTROL_HOST="alpha" if name == "satellite-side" else "")
                    candidate = self.root / "candidate.pass"
                    candidate.write_bytes(data)
                    paths = [captured, candidate] if name in ("duplicate", "later-invalid") else [candidate]
                    if name == "empty-state":
                        directory.joinpath("batch.json").write_bytes(b"")
                    elif name == "empty-log":
                        directory.joinpath("events.log").write_bytes(b"")
                    elif name == "footer-log":
                        directory.joinpath("events.log").write_text(
                            self.module.pass_output(footer["side"], footer["roots"], []))
                        self.assertFalse(directory.joinpath("batch.json").exists())
                    elif name in ("established", "pending"):
                        watch = self.watch()
                        watch.accept(watch.acquire(0))
                        if name == "pending":
                            self.intercept_mail('if [ "$1" = send ]; then exit 1; fi')
                            watch.batch(0)
                            self.assertIsNotNone(watch.state["pending"])
                            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
                    elif name in ("legacy-dormant", "legacy-frozen"):
                        watch = self.watch()
                        watch.append(self.module.pass_output("host", {"/srv/old": {"to-overseer": {"count": 7}}}, []))
                        if name == "legacy-frozen":
                            watch.state["legacy_control_host"] = "alpha"
                            watch.save()
                            self.settings["JARVIS_CONTROL_HOST"] = "beta"
                    files = {path.name: path.read_bytes() for path in directory.iterdir()}
                    envelopes = {str(root): self.native_events(root, "to-overseer")[1]
                                 for root in (self.home, self.peer)}
                    inbox = self.inbox()
                    with patch.object(self.module, "atomic_json", side_effect=AssertionError("unexpected save")), \
                            patch.object(self.module, "run", side_effect=AssertionError("unexpected operation")):
                        with self.assertRaises(self.module.Failure) as refusal:
                            self.module.Watch(self.home, BASH, self.settings, paths)
                    self.assertEqual(refusal.exception.record["key"], ["initial-pass", "refusal", code])
                    self.assertEqual({path.name: path.read_bytes() for path in directory.iterdir()}, files)
                    self.assertEqual(self.inbox(), inbox)
                    self.assertEqual({str(root): self.native_events(root, "to-overseer")[1]
                                      for root in (self.home, self.peer)}, envelopes)
                    if name in ("established", "pending", "footer-log"):
                        resumed = self.watch()
                        self.assertEqual(resumed.cursors["local"], footer["roots"])
                        if name == "footer-log":
                            self.assertEqual(resumed.state["spans"], [])
                        if "batch.json" in files:
                            saved = json.loads(files["batch.json"])
                            self.assertEqual(resumed.state["generation"], saved["generation"])
                            self.assertEqual(resumed.state["pending"], saved["pending"])
                    elif name in ("legacy-dormant", "legacy-frozen"):
                        saved = json.loads(files["batch.json"])
                        resumed = self.watch()
                        side = "host" if name == "legacy-dormant" else "ssh:alpha"
                        self.assertEqual(resumed.cursors[side]["/srv/old"]["to-overseer"]["count"], 7)
                        self.assertEqual(resumed.state["generation"], saved["generation"])
                        self.assertNotIn("ssh:beta", resumed.cursors)

    def test_initial_pass_pending_retry_and_restart(self):
        captured = self.initial_pass()
        self.settings.update(JARVIS_WAKE_SETTLE_SECS="0", JARVIS_CONTROL_HOST="alpha")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.module.Watch(self.home, BASH, self.settings, [captured])
            generation = watch.state["generation"]
            self.mail(self.peer, "notice", "first after adoption", "--to", "owner")
            watch.accept(watch.acquire(0))
            self.intercept_mail('if [ "$1" = send ]; then exit 1; fi')
            watch.batch(0)
            pending = json.loads(watch.path.read_text())["pending"]
            self.assertIn("first after adoption", pending["body"])
            self.mail(self.peer, "notice", "second after adoption", "--to", "owner")
            watch.accept(watch.acquire(1))
            before = (watch.path.read_bytes(), watch.log.read_bytes())
            with self.assertRaises(self.module.Failure) as refusal:
                self.module.Watch(self.home, BASH, self.settings, [captured])
            self.assertEqual(refusal.exception.record["key"], ["initial-pass", "refusal", "state-exists"])
            self.assertEqual((watch.path.read_bytes(), watch.log.read_bytes()), before)
            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            self.settings["JARVIS_CONTROL_HOST"] = "beta"
            watch = self.watch()
            self.assertEqual(watch.state["generation"], generation)
            self.assertEqual(watch.state["legacy_control_host"], "alpha")
            self.assertEqual(watch.state["pending"], pending)
            original_save = watch.save
            def stop_after_receipt():
                if watch.state["pending"] is None:
                    raise InterruptedError("acknowledgement barrier before commit")
                original_save()
            watch.save = stop_after_receipt
            with self.assertRaises(InterruptedError):
                watch.batch(1)
            landed = self.inbox()[0]
            self.assertEqual(landed["delivery_id"], pending["key"])
            self.assertEqual(landed["text"], pending["body"].rstrip("\n"))
            with self.assertRaises(self.module.Failure):
                self.module.Watch(self.home, BASH, self.settings, [captured])
            resumed = self.watch()
            self.assertEqual(resumed.state["pending"], pending)
            resumed.batch(2)
            self.assertEqual(self.inbox(), [landed])
            resumed.batch(3)
            self.assertEqual(len(self.inbox()), 2)
            self.assertIn("second after adoption", self.inbox()[1]["text"])
            self.assertNotIn("first after adoption", self.inbox()[1]["text"])

    def test_initial_pass_initialization_exits(self):
        self.mail(self.peer, "notice", "handled before initialization", "--to", "owner")
        captured = self.initial_pass()
        log = Path(self.settings["JARVIS_LOG_DIR"])
        self.home.joinpath("kendex.settings.toml").write_text('[env]\nJARVIS_LOG_DIR = '+json.dumps(str(log))+'\n')
        # Run the real CLI dispatcher in a child with a parent-process deadline.
        # Any continuing work fails at the existing executor/acquisition boundary.
        probe = '''import importlib.util,sys
from pathlib import Path
from unittest.mock import patch
sys.path.insert(0,str(Path(sys.argv[1]).parent))
spec=importlib.util.spec_from_file_location("watch",sys.argv[1])
module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
sys.argv=[sys.argv[1],"loop","--bash",sys.argv[2],"--home",sys.argv[3],"--initial-pass",sys.argv[4]]
with patch.object(module,"ThreadPoolExecutor",side_effect=AssertionError("executor started")), patch.object(module.Watch,"acquire",side_effect=AssertionError("mail acquired")), patch.object(module.Watch,"_poll",side_effect=AssertionError("scheduler started")):
 module.main()
'''
        inbox = self.inbox()
        result = self.command([sys.executable, "-B", "-c", probe, self.scripts / "lib/watch.py", BASH, self.home, captured])
        self.assertEqual(result.returncode, 0, result.stderr)
        state = json.loads(log.joinpath("batch.json").read_text())
        self.assertEqual(state["cursors"], {"local": json.loads(captured.read_text().splitlines()[-1][8:])["roots"]})
        self.assertEqual((state["offset"], state["spans"], state["due"], state["pending"]), (0, [], None, None))
        self.assertTrue(state["generation"])
        self.assertFalse(log.joinpath("events.log").exists())
        self.assertEqual(self.inbox(), inbox)

    def test_initial_pass_instrument_control(self):
        case = Producer(methodName="test_initial_pass_boundary_uses_logical_positions")
        case.setUp()
        try:
            path = case.scripts / "lib/watch.py"
            source = path.read_text()
            old = "seeds[side] = roots"
            self.assertEqual(source.count(old), 1)
            mutant = source.replace(old, "seeds[side] = {}")
            self.assertNotEqual(source, mutant)
            path.write_text(mutant)
            case.module = load(path)
            with self.assertRaisesRegex(AssertionError, "adopted boundary replay"):
                case.test_initial_pass_boundary_uses_logical_positions()
        finally:
            case.doCleanups()

    def test_failed_listing_names_its_cause(self):
        # kendex refuses the whole document for a folder with no UTF-8 form;
        # only an absent kendex takes the install remedy.
        refusal = '#!/bin/sh\necho "Error: project-list-unread=/non-utf8" >&2\nexit 1\n'
        rows = (("refused", refusal, ["project-list", "exit", "1"], False),
                ("absent", None, ["project-list", "FileNotFoundError", "2"], True))
        for name, shim, key, remedy in rows:
            with self.subTest(row=name):
                env = dict(self.env)
                if shim is None:
                    self.bin.joinpath("kendex").unlink()
                    env["PATH"] = os.pathsep.join(part for part in env["PATH"].split(os.pathsep)
                                                  if not Path(part, "kendex").exists())
                else:
                    self.executable("kendex", shim)
                result = subprocess.run([BASH, self.scripts / "vm-watch.sh", "--home", self.home, "--cursor", "{}"],
                                        cwd=self.home, env=env, capture_output=True, text=True, timeout=30)
                self.assertNotEqual(result.returncode, 0)
                record = json.loads(result.stderr.split("jarvis: failure=", 1)[1].split("\n", 1)[0])
                self.assertEqual(record["key"], key)
                self.assertEqual(record["detail"].startswith("kendex-missing fix=install-kendex-on-host-PATH"), remedy)

    def test_mail_pass_markers_restore_and_unreachable(self):
        self.mail(self.home, "notice", "owner message", "--to", "owner")
        ask = self.mail(self.peer, "ask", "question", "--to", "owner", "--recommend", "yes", "--effect", "none", "--options", "yes,no")
        ask_id = ask.stdout.split("id=", 1)[1].split()[0]
        self.mail(self.peer, "send", "peer answer", "--re", ask_id)
        self.mail(self.home, "send", "already delivered at home", "--directive")
        noted = self.project("noted")
        self.mail(noted, "notice", "must stay hidden", "--to", "owner")
        # A folder named with a note's text is the folder itself.
        named = self.project("named (worktree of ignored)")
        self.mail(named, "notice", "named folder notice", "--to", "owner")
        missing = self.root / "missing"
        # A folder Git cannot classify fails alone, with kendex's cause.
        unclassified = self.project("unclassified")
        self.mail(unclassified, "notice", "unclassified stays unread", "--to", "owner")
        self.registry.write_text(listing(self.home, self.peer, entry(noted, worktree=True), named, missing,
                                         entry(unclassified, state="git-unclassified", cause="fatal:gitdir-moved"),
                                         entry(self.root / "gone", state="folder-not-found")))
        output, cursor = self.read_pass()
        # The home's own owner notice is its session's text: no event, but its count moves.
        self.assertNotIn("EVENT mail repo=home file=to-overseer ", output)
        self.assertNotIn("owner message", output)
        self.assertEqual(cursor[str(self.home)]["to-overseer"]["count"], 1)
        self.assertIn("EVENT mail repo=peer file=to-overseer destination=local root="+str(self.peer)+"\n", output)
        self.assertIn("peer answer\n", output)
        self.assertIn("ask to=owner ref= options=yes,no recommend=yes deadline=", output)
        self.assertNotIn("already delivered at home", output)
        self.assertNotIn("must stay hidden", output)
        self.assertIn("named folder notice\n", output)
        self.assertIn("EVENT root-unreachable repo=missing", output)
        failed = [line for line in output.splitlines() if line.startswith("EVENT root-unreachable repo=unclassified ")]
        self.assertEqual(len(failed), 1, output)
        self.assertIn(" cause=git-unclassified", failed[0])
        self.assertIn("fatal:gitdir-moved", failed[0])
        self.assertIn(" root=" + str(unclassified), failed[0])
        self.assertNotIn("unclassified stays unread", output)
        # An entry kendex could not read is skipped, as its noted row was.
        self.assertNotIn("repo=gone", output)
        again, cursor = self.read_pass(cursor)
        self.assertNotIn("EVENT ", again)
        # A restored box may have a smaller logical count. The successful
        # header becomes the retained position, so a later append is visible.
        box = self.peer / "tmp/lane-mail/overseer/to-overseer.jsonl"
        box.write_text("")
        _, cursor = self.read_pass(cursor)
        self.assertEqual(cursor[str(self.peer)]["to-overseer"]["count"], 0)
        self.mail(self.peer, "notice", "after restore", "--to", "owner")
        output, cursor = self.read_pass(cursor)
        self.assertIn("after restore", output)
        # The public marker includes rows the event filter does not emit: a
        # killed producer's fragment, which the next send closes with the
        # mark readers skip it by.
        before = cursor[str(self.peer)]["to-overseer"]["count"]
        with (self.peer / "tmp/lane-mail/overseer/to-overseer.jsonl").open("a") as out:
            out.write('{"id":"interrupted","kind":"notice"')
        self.mail(self.peer, "notice", "after the interrupted producer", "--to", "owner")
        output, cursor = self.read_pass(cursor)
        self.assertIn("after the interrupted producer", output)
        self.assertEqual(cursor[str(self.peer)]["to-overseer"]["count"], before + 2)

    def test_mail_pass_resumes_from_legacy_count(self):
        for text in ("first saved notice", "second saved notice"):
            self.mail(self.peer, "notice", text, "--to", "owner")
        box = self.peer / "tmp/lane-mail/overseer/to-overseer.jsonl"
        saved = {str(self.peer): {"to-overseer": {"count": 2, "size": box.stat().st_size}}}
        new = self.mail(self.peer, "notice", "new notice", "--to", "owner")
        new_id = new.stdout.split("id=", 1)[1].split()[0]

        output, cursor = self.read_pass(saved)
        lines = output.splitlines()
        delivered = [lines[index + 1].split()[0] for index, line in enumerate(lines)
                     if line.startswith("EVENT mail ")]
        self.assertEqual(delivered, [new_id])
        position = cursor[str(self.peer)]["to-overseer"]
        self.assertEqual((position["last_id"], position["last_line"]), (new_id, 3))

    def test_mail_pass_upgrades_legacy_cursor_with_private_tail(self):
        ask = self.mail(self.peer, "ask", "saved question", "--to", "owner", "--options", "yes,no",
                        "--recommend", "yes", "--effect", "none")
        ask_id = ask.stdout.split("id=", 1)[1].split()[0]
        box = self.peer / "tmp/lane-mail/overseer/to-overseer.jsonl"
        original = box.read_bytes()
        reserve = self.command([self.mail_command, "reserve", "--item", "overseer", "--id", ask_id], self.peer)
        self.assertEqual(reserve.returncode, 0, reserve.stderr)
        count, envelopes = self.native_events(self.peer, "to-overseer")
        self.assertEqual((count, [row["line"] for row in envelopes]), (2, [1]))
        saved = {str(self.peer): {"to-overseer": {"count": count, "size": box.stat().st_size}}}

        output, cursor = self.read_pass(saved)
        position = cursor[str(self.peer)]["to-overseer"]
        with self.subTest(step="migration"):
            self.assertNotIn("EVENT mail ", output)
            self.assertEqual((position.get("last_id"), position.get("last_line")), (ask_id, 1))

        box.write_bytes(original)
        self.mail(self.peer, "notice", "notice after restore", "--to", "owner")
        output, _ = self.read_pass(cursor)
        with self.subTest(step="replacement"):
            self.assertIn("\nnotice after restore\n", output)
            self.assertNotIn("\nsaved question\n", output)

    def test_mail_pass_reads_replacement_before_next_pass(self):
        rows = (("one-row replacement", False, False),
                ("older copy with original first id", True, False),
                ("same-size replacement", False, True))
        for name, restore_first, same_size in rows:
            with self.subTest(row=name):
                root = self.project(name)
                self.registry.write_text(listing(self.home, root))
                box = root / "tmp/lane-mail/overseer/to-overseer.jsonl"
                self.mail(root, "notice", "original notice " + "x" * 80, "--to", "owner")
                original = box.read_bytes()
                if restore_first:
                    for text in ("second notice", "third notice"):
                        self.mail(root, "notice", text, "--to", "owner")
                _, cursor = self.read_pass()
                saved_size = box.stat().st_size

                box.write_bytes(original if restore_first else b"")
                self.mail(root, "notice", "notice after replacement", "--to", "owner")
                if same_size:
                    contents = box.read_bytes()
                    # A notice id has variable width. Pad the JSON line with
                    # whitespace so the saved byte size matches exactly.
                    self.assertLess(len(contents), saved_size)
                    box.write_bytes(contents[:-1] + b" " * (saved_size - len(contents)) + b"\n")
                self.assertEqual(box.stat().st_size == saved_size, same_size)

                output, _ = self.read_pass(cursor)
                self.assertIn("\nnotice after replacement\n", output)

    def test_mail_pass_does_not_replay_when_logical_tail_is_hidden(self):
        for tail in ("reservation", "compacted"):
            with self.subTest(tail=tail):
                root = self.project(tail)
                self.registry.write_text(listing(self.home, root))
                question = "question before hidden tail"
                ask = self.mail(root, "ask", question, "--to", "owner", "--options", "yes,no",
                                "--recommend", "yes", "--effect", "none")
                ask_id = ask.stdout.strip().split("=", 1)[1]
                cursor = None
                if tail == "reservation":
                    result = self.command([self.mail_command, "reserve", "--item", "overseer", "--id", ask_id], root)
                else:
                    self.clock(-100 * 86400)
                    self.mail(root, "notice", "expired notice", "--to", "owner")
                    self.bin.joinpath("date").unlink()
                    _, cursor = self.read_pass()
                    result = self.command([self.mail_command, "compact", "--item", "overseer"], root)
                self.assertEqual(result.returncode, 0, result.stderr)
                count, envelopes = self.native_events(root, "to-overseer")
                self.assertEqual([row["id"] for row in envelopes], [ask_id])
                self.assertGreater(count, envelopes[0]["line"])

                output, cursor = self.read_pass(cursor)
                self.assertIn("\n" + question + "\n", output)
                self.assertEqual(cursor[str(root)]["to-overseer"]["count"], count)
                again, _ = self.read_pass(cursor)
                self.assertNotIn("\n" + question + "\n", again)

    def test_compaction_and_failed_read(self):
        for value in ("old a", "old b"):
            self.mail(self.peer, "notice", value, "--to", "owner")
        _, cursor = self.read_pass()
        # The mailbox compactor owns numbering and retention. Date injection
        # ages the notices without editing its private numbering files.
        real_date = shutil.which("date")
        self.executable("date", '#!/bin/sh\ncase "$*" in *+%s*) echo 9999999999;; *) exec '+real_date+' "$@";; esac\n')
        result = self.command([self.peer / ".agents/skills/mailbox/scripts/lane-mail", "compact", "--item", "overseer"], self.peer)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.bin.joinpath("date").unlink()
        self.mail(self.peer, "notice", "new after compact", "--to", "owner")
        output, cursor = self.read_pass(cursor)
        self.assertIn("new after compact", output)
        self.assertNotIn("old a", output)
        self.assertGreater(cursor[str(self.peer)]["to-overseer"]["count"], 2)
        # Fail the existing command after a new row. Its root cursor and the
        # unread message must survive, while another root still proceeds.
        self.mail(self.peer, "notice", "retry me", "--to", "owner")
        self.intercept_mail('if [ "$PWD" = '+shlex.quote(str(self.peer))+' ]; then\n'
                            'echo "Traceback /jarvis-pass-$$/watch.py" >&2\nexit 1\nfi')
        self.mail(self.home, "notice", "other root runs", "--to", "owner")
        output, failed = self.read_pass(cursor)
        self.assertEqual(failed[str(self.peer)]["to-lane"], cursor[str(self.peer)]["to-lane"])
        self.assertEqual(failed[str(self.peer)]["to-overseer"], cursor[str(self.peer)]["to-overseer"])
        self.assertEqual(failed[str(self.home)]["to-overseer"]["count"], cursor[str(self.home)]["to-overseer"]["count"] + 1)
        repeated, same = self.read_pass(failed)
        self.assertNotIn("EVENT root-unreachable", repeated)
        self.assertEqual(same, failed)
        for refusal in ("root-unresolved", "events-unreadable"):
            self.intercept_mail('if [ "$PWD" = '+shlex.quote(str(self.peer))+' ]; then\n'
                                'echo "lane-mail: '+refusal+'=target" >&2\nexit 1\nfi')
            changed, same = self.read_pass(same)
            self.assertIn("EVENT root-unreachable", changed)
            repeated, stable = self.read_pass(same)
            self.assertNotIn("EVENT root-unreachable", repeated)
            self.assertEqual(stable, same)
        shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
        output, _ = self.read_pass(failed)
        self.assertIn("retry me", output)

    def test_aged_directives_use_public_receipts(self):
        self.mail(self.peer, "send", "unread directive", "--directive")
        self.executable("date", '#!/bin/sh\necho 9999999999\n')
        output, cursor = self.read_pass()
        self.assertIn("EVENT overseer-unread repo=peer unread=1", output)
        output, _ = self.read_pass(cursor)
        self.assertNotIn("EVENT overseer-unread", output)

    def test_local_mail_poll_reads_only_the_changed_mailbox(self):
        calls = self.root / "mail.calls"
        self.intercept_mail('printf "%s %s\\n" "$PWD" "$*" >> ' + shlex.quote(str(calls)))
        self.registry.write_text(listing(self.peer))
        self.mail(self.peer, "notice", "before the first poll", "--to", "owner")
        self.mail(self.home, "notice", "outbound from an unlisted home", "--to", "owner")
        self.owner_note("first input for the home inbox")
        ack = [REPO / "skills/mailbox/scripts/lane-mail", "inbox", "--item", "overseer", "--ack"]
        receipt = self.command([*ack, "1"])
        self.assertEqual(receipt.returncode, 0, receipt.stderr)
        cursor_file = self.home / "tmp/lane-mail/overseer/to-lane.cursor"
        os.utime(cursor_file, ns=(1_000_000_000, 1_000_000_000))
        baseline = cursor_file.stat()
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "86400"

        class Inline:
            def submit(self, call, *args, **kwargs):
                done = Future()
                done.set_result(call(*args, **kwargs))
                return done

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            # Other duties and batching have independent deadlines.
            watch.next_wall = watch.next_relay = watch.next_report = watch.next_unanswered = 10 ** 9
            watch.next_presence["local"] = 10 ** 9
            pending = None

            def poll(seconds):
                nonlocal pending
                before = calls.read_text().splitlines() if calls.exists() else []
                with patch.object(self.module.time, "monotonic", return_value=seconds):
                    pending = watch._poll(Inline(), pending, seconds)
                return calls.read_text().splitlines()[len(before):]

            def assert_acquired(seconds, *roots):
                reads = [(root, command) for line in poll(seconds) for root, _, command in [line.partition(" ")]
                         if command.startswith(("events ", "drain "))]
                drains = [root for root, command in reads if command.startswith("drain ")
                          and command.endswith(" --receipts")]
                with self.subTest(poll=seconds):
                    self.assertCountEqual(drains, map(str, roots))
                    self.assertEqual({root for root, _ in reads}, set(map(str, roots)))

            assert_acquired(0, self.peer, self.home)
            for seconds in (1, 2):
                self.assertEqual(poll(seconds), [])

            self.mail(self.peer, "notice", "after the first poll", "--to", "owner")
            assert_acquired(3, self.peer)
            self.assertEqual(poll(4), [])
            self.assertIn("\nafter the first poll\n", watch.log.read_text())

            self.owner_note("new input for the home inbox")
            assert_acquired(6, self.home)
            receipt = self.command([*ack, "2"])
            self.assertEqual(receipt.returncode, 0, receipt.stderr)
            self.assertEqual(cursor_file.stat().st_size, baseline.st_size)
            self.assertNotEqual(cursor_file.stat().st_mtime_ns, baseline.st_mtime_ns)
            assert_acquired(7, self.home)
            for seconds in (8, 9, 16, 17):
                self.assertEqual(poll(seconds), [])

            # The fallback discovers a newly registered project even when every
            # known mailbox is still untouched.
            newcomer = self.project("newcomer")
            self.registry.write_text(listing(self.peer, newcomer))
            assert_acquired(27, newcomer)

            self.clock(0)
            self.mail(self.peer, "send", "unread directive", "--directive")
            assert_acquired(28, self.peer)
            self.assertEqual(poll(29), [])
            self.assertNotIn("EVENT overseer-unread", watch.log.read_text())
            self.clock(901)
            assert_acquired(38, self.peer)
            self.assertEqual(poll(39), [])
            self.assertIn("EVENT overseer-unread repo=peer unread=1", watch.log.read_text())
            self.assertEqual(poll(48), [])

            # The registered home's owner page has a separate, earlier deadline.
            self.registry.write_text(listing(self.home, self.peer, newcomer))
            self.clock(1000)
            owner = self.owner_note("Unread owner request")
            assert_acquired(49, self.home)
            self.assertEqual(poll(50), [])
            page = "EVENT owner-unread id=" + owner + " "
            self.assertNotIn(page, watch.log.read_text())
            self.clock(1601)
            assert_acquired(59, self.home)
            self.assertEqual(poll(60), [])
            self.assertEqual(watch.log.read_text().count(page), 1)
            self.assertEqual(poll(69), [])

    def test_idle_satellite_starts_no_runtime_wrappers(self):
        main = "main.example:/srv/home"
        self.settings["JARVIS_MAIN_HOST"] = main
        calls = self.root / "runtime.calls"
        for package in ("agent-runtime", "orch"):
            copied = self.packages / package
            copied.unlink()
            shutil.copytree(REPO / "skills" / package / "scripts", copied / "scripts", symlinks=True)
            runtime = copied / "scripts" / (package if package == "agent-runtime" else "orch-runtime")
            runtime.unlink()
            runtime.write_text('#!/bin/sh\necho "$*" >> ' + shlex.quote(str(calls)) + '\nexit 72\n')
            runtime.chmod(0o755)
        probes = self.root / "forward-probes"
        self.executable("ssh", '#!/bin/sh\nprintf "%s\\n" "$*" >> ' + shlex.quote(str(probes)) +
                        '\nprintf "count=0 first=\\n"\n')

        class Inline:
            def submit(self, work, *args, **kwargs):
                result = Future()
                result.set_result(work(*args, **kwargs))
                return result

        home = self.project("satellite")
        self.home = home
        (home / "tmp/workflow-state-oversee.json").unlink()
        with patch.dict(os.environ, self.env | {"JARVIS_MAIN_HOST": main}, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            pending = None
            for second in (0, 1, 10, 11, 30, 31, 60, 61, 62):
                if second == 30:
                    initialized = self.command([REPO / "skills/orch/scripts/orch-runtime", "state", "init", "--fleet"])
                    self.assertEqual(initialized.returncode, 0, initialized.stderr)
                with patch.object(self.module.time, "monotonic", return_value=second):
                    pending = watch._poll(Inline(), pending, second)
            self.assertEqual(sum(" main.example " in line for line in probes.read_text().splitlines()), 2)
            self.assertEqual(watch.cursors["relay"], {"state": "ok"})
            self.assertFalse(calls.exists(), calls.read_text() if calls.exists() else "")

    def test_watch_loop_reads_python_clock_and_sleeps_until_idle_deadline(self):
        args = ["watch.py", "loop", "--home", str(self.home), "--bash", BASH]
        env = self.env | {"JARVIS_LOG_DIR": self.settings["JARVIS_LOG_DIR"]}
        clock = Mock(spec=time)
        clock.time.return_value = 1800000000.75
        clock.monotonic.return_value = 9.75
        clock.sleep.side_effect = StopIteration

        def idle_poll(watch, passes, pending, now):
            watch.next_local_mail = 10

        cwd = Path.cwd()
        try:
            with patch.dict(os.environ, env, clear=True), patch.object(sys, "argv", args), \
                    patch.object(self.module, "time", clock), \
                    patch.object(self.module.Watch, "_poll", autospec=True, side_effect=idle_poll) as poll:
                with self.assertRaises(StopIteration):
                    self.module.main()
        finally:
            os.chdir(cwd)
        self.assertEqual(poll.call_args.args[-1], 1800000000)
        clock.sleep.assert_called_once_with(0.25)

    def test_running_watch_loads_refreshed_code_and_keeps_state(self):
        source = self.scripts / "lib/watch.py"
        launcher = self.scripts / "watch-loop"
        original = source.read_text()
        original_launcher = launcher.read_text()
        poll = re.search(r"(?m)^( +)pending = watch\._poll\(passes, pending, int\(time.time\(\)\)\)", original)
        exec_call = re.search(r"(?m)^( +)os\.execve\(args\.bash, command, env\)$", original)
        self.assertIsNotNone(poll)
        self.executable("ssh", '#!/bin/sh\nif [ -n "$SSH_HOLD" ]; then\n'
                        '  printf "%s\\n" "$PPID" >> "$SSH_HOLD.entered"\n'
                        '  while [ ! -f "$SSH_HOLD.release" ]; do sleep 0.05; done\n'
                        'fi\nexit 255\n')
        notify = self.root / "ready"
        self.executable("systemd-notify", '#!/bin/sh\nprintf "%s\\n" "$*" >> "$READY_FILE"\n')

        def observe_pass(version):
            prefix = poll[1]
            probe = prefix + 'active_key = locals().get("key", "unknown")\n'
            probe += prefix + f'print(f"pass-{version} {{os.getpid()}} {{active_key}}", file=sys.stderr, flush=True)\n'
            if version == "before":
                probe += prefix + 'sys.stdin.readline()\n'
            instrumented = original[:poll.start()] + probe + original[poll.start():]
            if version == "before" and exec_call is not None:
                prefix = exec_call[1]
                instrumented = instrumented.replace(exec_call[0],
                    prefix + 'print("replacement-ready", file=sys.stderr, flush=True)\n'
                    + prefix + 'sys.stdin.readline()\n' + exec_call[0])
            return instrumented

        for service in (False, True):
            with self.subTest(service=service):
                launcher.write_text(original_launcher)
                notify.unlink(missing_ok=True)
                self.settings.update(JARVIS_LOG_DIR=str(self.root / f"log-{service}"),
                                     JARVIS_MAIN_HOST="main.example:/isolated-home", JARVIS_WAKE_SETTLE_SECS="86400")
                watch = self.watch()
                self.append(watch, "EVENT fixture\nwaiting on a batch before refresh\n")
                watch.batch(int(time.time()))
                saved_log, saved_state = watch.log.read_bytes(), json.loads(watch.path.read_text())
                source.write_text(observe_pass("before"))
                updated = observe_pass("after").replace('if __name__ == "__main__":\n',
                    'if __name__ == "__main__":\n'
                    '    print(f"replacement-start {os.getpid()}", file=sys.stderr, flush=True)\n'
                    '    sys.stdin.readline()\n'
                    '    real_clock = time.time\n'
                    '    time.time = lambda: real_clock() + 86400 * Path(os.environ["DUE_FILE"]).exists()\n')
                due = self.root / "advance-clock"
                ssh_hold = self.root / "ssh-hold"
                env = dict(self.env, **self.settings, READY_FILE=str(notify), DUE_FILE=str(due),
                           SSH_HOLD=str(ssh_hold) if service else "")
                env.update({f"XDG_{kind}_HOME": str(self.root / kind.lower())
                            for kind in ("CONFIG", "DATA", "STATE", "CACHE")})
                command = [BASH, self.scripts / "watch-loop", "--home", "."]
                if service:
                    command.append("--satellite")
                    env["NOTIFY_SOCKET"] = str(self.root / "notify.sock")
                with subprocess.Popen(command, cwd=self.home, env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      bufsize=0, start_new_session=True) as child:
                    observed = []

                    def wait_for(prefix, *, stream=child.stderr, unexpected=None):
                        return self.watch_line(stream, observed, prefix, unexpected)

                    try:
                        old_pass = wait_for("pass-before ")
                        pid, old_key = old_pass.split()
                        replacement = source.with_suffix(".refreshed")
                        replacement.write_text(updated)
                        replacement.replace(source)
                        # write_tree creates a file at its installed path before writing it.
                        launcher.write_text("")
                        child.stdin.write(b"\n")
                        self.assertEqual(wait_for("pass-before "), old_pass)
                        # A complete pre-handoff launcher accepts only ordinary starts.
                        launcher.write_text('#!/usr/bin/env bash\n'
                                            'python3 -B "${BASH_SOURCE[0]%/*}/lib/watch.py" loop --bash "$BASH" "$@"\n')
                        child.stdin.write(b"\n")
                        self.assertEqual(wait_for("pass-before "), old_pass)
                        if service:
                            entered = ssh_hold.with_suffix(".entered")
                            end = monotonic() + 10
                            while not entered.exists() and monotonic() < end:
                                time.sleep(0.05)
                            self.assertTrue(entered.exists(), "the old Forwarder did not enter SSH")
                        launcher.write_text(original_launcher)
                        child.stdin.write(b"\n")
                        wait_for("replacement-ready", unexpected=f"pass-before {old_pass}")
                        # A second publish can replace both paths after the exec is prepared.
                        launcher.write_text("")
                        source.write_text("")
                        child.stdin.write(b"\n")
                        self.assertEqual(wait_for("replacement-start "), pid)
                        launcher.write_text(original_launcher)
                        source.write_text(updated)
                        # At this barrier the replaced interpreter has yet to open its state.
                        with (watch.directory / "watch.lock").open("a") as contender, \
                                self.assertRaises(BlockingIOError):
                            fcntl.flock(contender, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        child.stdin.write(b"\n")
                        new_pass = wait_for("pass-after ")
                        new_pid, new_key = new_pass.split()
                        self.assertEqual(new_pid, pid)
                        self.assertEqual(wait_for("pass-after "), new_pass)
                        events = [line for line in observed if line.startswith("EVENT watch-replaced ")]
                        self.assertEqual(len(events), 1, observed)
                        fields = re.fullmatch(r"EVENT watch-replaced from=([0-9a-f]+) to=([0-9a-f]+)", events[0])
                        self.assertIsNotNone(fields, events)
                        self.assertNotEqual(new_key, old_key)
                        self.assertEqual(fields.groups(), (old_key, new_key))
                        self.assertTrue(watch.log.read_bytes().startswith(saved_log))
                        recovered = json.loads(watch.path.read_text())
                        for field in ("generation", "due"):
                            self.assertEqual(recovered[field], saved_state[field])
                        self.assertTrue(all(span in recovered["spans"] for span in saved_state["spans"]))
                        if service:
                            self.assertEqual(notify.read_text().splitlines(), ["--ready"])
                            due.touch()
                            wait_for("watch-loop: batch=", stream=child.stdout)
                            self.assertTrue(any("waiting on a batch before refresh" in entry["text"]
                                                for entry in self.inbox()))
                            self.assertEqual(len(entered.read_text().splitlines()), 1)
                            ssh_hold.with_suffix(".release").touch()
                            wait_for("watch-loop: forward=unreachable ")
                    finally:
                        try:
                            os.killpg(child.pid, signal.SIGTERM)
                        except ProcessLookupError:
                            pass
                        child.communicate(timeout=10)

    def test_watch_settings_follow_complete_helper_revision(self):
        source = self.scripts / "lib/watch.py"
        helper = self.scripts / "lib/jarvis-env.sh"
        original = helper.read_text()
        default = '${JARVIS_WAKE_SETTLE_SECS:-15}'
        self.assertEqual(original.count(default), 1)
        updated = original.replace(default, '${JARVIS_WAKE_SETTLE_SECS:-31}')
        program = source.read_text()
        read_config = '    return json.loads(checked([bash, LIB / "jarvis-env.sh", "config", root], env=env))'
        self.assertEqual(program.count(read_config), 1)
        program = program.replace(read_config, '''    def gate(stage):
        if __name__ == "__main__":
            marker = Path(os.environ["SETTINGS_GATE"] + "." + stage)
            if marker.exists():
                marker.unlink()
                print("settings-" + stage, file=sys.stderr, flush=True)
                sys.stdin.readline()
    gate("before")
    settings = json.loads(checked([bash, LIB / "jarvis-env.sh", "config", root], env=env))
    gate("after")
    return settings''')
        poll = re.search(r"(?m)^( +)pending = watch\._poll\(passes, pending, int\(time.time\(\)\)\)", program)
        self.assertIsNotNone(poll)
        probe = poll[1] + '''print("settings-pass", settings["JARVIS_WAKE_SETTLE_SECS"], os.getpid(),
                              file=sys.stderr, flush=True)
''' + poll[1] + 'sys.stdin.readline()\n'
        source.write_text(program[:poll.start()] + probe + program[poll.start():])
        self.executable("ssh", "#!/bin/sh\nexit 255\n")
        self.executable("systemd-notify", "#!/bin/sh\nexit 0\n")

        def publish(text):
            staged = helper.with_suffix(".installing")
            staged.write_text(text)
            staged.replace(helper)

        for service, startup in ((False, True), (True, True), (False, False), (True, False)):
            with self.subTest(service=service, startup=startup):
                publish(original)
                case = self.root / f"settings-{service}-{startup}"
                case.mkdir()
                gate = case / "gate"
                if startup:
                    gate.with_suffix(".after").touch()
                env = dict(self.env, JARVIS_LOG_DIR=str(case / "log"), SETTINGS_GATE=str(gate))
                env.update({f"XDG_{kind}_HOME": str(case / kind.lower()) for kind in ("CONFIG", "DATA", "STATE", "CACHE")})
                command = [BASH, self.scripts / "watch-loop", "--home", "."]
                if service:
                    command.append("--satellite")
                    env.update(JARVIS_MAIN_HOST="main.example:/isolated-home", NOTIFY_SOCKET=str(case / "notify.sock"))
                with subprocess.Popen(command, cwd=self.home, env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                      bufsize=0, start_new_session=True) as child:
                    observed = []

                    def read(prefix):
                        return self.watch_line(child.stderr, observed, prefix)

                    try:
                        if startup:
                            read("settings-after")
                            publish(updated)
                            child.stdin.write(b"\n")
                            settle, _ = read("settings-pass ").split()
                            self.assertEqual(settle, "31")
                        else:
                            settle, pid = read("settings-pass ").split()
                            self.assertEqual(settle, "15")
                            gate.with_suffix(".before").touch()
                            publish(updated)
                            child.stdin.write(b"\n")
                            read("settings-before")
                            publish("")
                            child.stdin.write(b"\n")
                            self.assertEqual(read("settings-pass "), f"15 {pid}")
                            publish("#!/bin/sh\nprintf 'invalid-json\\n'\n")
                            child.stdin.write(b"\n")
                            self.assertEqual(read("settings-pass "), f"15 {pid}")
                            publish(updated)
                            child.stdin.write(b"\n")
                            read("EVENT watch-replaced ")
                            self.assertEqual(read("settings-pass "), f"31 {pid}")
                    finally:
                        try:
                            os.killpg(child.pid, signal.SIGTERM)
                        except ProcessLookupError:
                            pass
                        child.communicate(timeout=10)

    def test_replacement_waits_for_controller_fallback_receipt(self):
        at = 1800000000
        ended = {"state": "stopped", "reason": "ended", "harness": "claude", "account": "/accounts/a",
                 "controller": {"session_id": "s1", "pane": "%3", "server_start": at}}
        refused = dict(ended, state="blocked", reason="sign-in-required")
        successor = dict(ended, state="running", reason="new-requested", account="/accounts/b",
                         controller={**ended["controller"], "session_id": "s2"})
        watch = self.watch()
        watch.accept_exited(ended, at)
        self.append(watch, "EVENT fixture\na batch due while the fallback is held\n")
        watch.batch(at)
        resume, succeed = Future(), Future()
        resume.set_result(refused)
        watch.exited_pending = ("restart", resume)
        clock = Mock(spec=time)
        clocks = iter((at + 30, at + 400, at + 401, at + 402, at + 403))
        clock.time.return_value = at + 1
        clock.monotonic.return_value = at
        completion = at + 400
        attempts = []

        class ExecObserved(Exception):
            pass

        def request(_, work, *args, **kwargs):
            if work == watch.restart:
                self.assertEqual(args[0]["route"], "succeed")
                return succeed
            return Future()

        def advance(_):
            clock.monotonic.return_value += 1
            clock.time.return_value = next(clocks, None)
            self.assertIsNotNone(clock.time.return_value, "the watch did not retry the transient exec failure")
            if clock.time.return_value == completion:
                self.assertEqual(attempts, [])
                self.assertTrue(any("a batch due while the fallback is held" in entry["text"] for entry in self.inbox()))
                succeed.set_result(successor)

        def execve(_, command, env):
            self.assertTrue(succeed.done(), "the watch replaced itself before the controller receipt")
            self.assertEqual(watch.state["exited"]["ran_at"], completion)
            attempts.append(clock.monotonic.return_value)
            if len(attempts) == 1:
                raise OSError(errno.EMFILE, "replacement descriptor limit")
            raise ExecObserved

        def install_candidate(*args):
            source = self.scripts / "lib/watch.py"
            source.write_text("# installed update\n" + source.read_text())
            return watch

        clock.sleep.side_effect = advance
        args = ["watch.py", "loop", "--home", str(self.home), "--bash", BASH]
        cwd = Path.cwd()
        try:
            with patch.dict(os.environ, dict(self.env, **self.settings), clear=True), patch.object(sys, "argv", args), \
                    patch.object(self.module, "time", clock), patch.object(self.module, "Watch", side_effect=install_candidate), \
                    patch.object(watch, "_poll", wraps=watch._poll) as poll, \
                    patch.object(self.module.WatchPasses, "submit", autospec=True, side_effect=request), \
                    patch.object(os, "execve", side_effect=execve), self.assertRaises(ExecObserved):
                self.module.main()
        finally:
            os.chdir(cwd)
        self.assertEqual(len(attempts), 2)
        self.assertTrue(any(not call.kwargs.get("closing") for call in poll.call_args_list))
        with patch.dict(os.environ, self.env, clear=True):
            successor_exit = dict(successor, state="stopped", reason="ended")
            self.assertIsNone(watch.accept_exited(successor_exit, completion + 1))

    def test_answered_overseer_notes_leave_the_unread_count(self):
        oldest = self.mail(self.peer, "send", "first note", "--directive")
        latest = self.mail(self.peer, "send", "second note", "--directive")
        oldest_id, latest_id = (row.stdout.split("id=", 1)[1].split()[0] for row in (oldest, latest))
        self.mail(self.peer, "notice", "answer the later note", "--to", "owner", "--ref", latest_id)
        self.clock(1800)
        output, records = self.read_pass()
        with self.subTest("one unanswered note"):
            self.assertIn(f"EVENT overseer-unread repo=peer unread=1 oldest={oldest_id} ", output)
            self.assertEqual(records[str(self.peer)]["unread"], oldest_id)

        self.mail(self.peer, "notice", "answer the earlier note", "--to", "owner", "--ref", oldest_id)
        output, records = self.read_pass()
        with self.subTest("zero unanswered notes"):
            self.assertNotIn("EVENT overseer-unread", output)
            self.assertNotIn("unread", records[str(self.peer)])
            self.assertFalse((self.peer / "tmp/lane-mail/overseer/to-lane.cursor").exists())

    def clock(self, offset):
        """Epoch reads see now plus offset; every other date call is real."""
        self.executable("date", '#!/bin/sh\ncase "$*" in *+%%s*) echo %d;; *) exec %s "$@";; esac\n'
                        % (int(time.time()) + offset, shutil.which("date", path=os.environ["PATH"])))

    def owner_note(self, text, *form):
        """A relay-keyed owner send: a directive unless form gives `--re ASK`."""
        payload = self.root / "owner-message"
        payload.write_text(text)
        result = self.command([REPO / "skills/mailbox/scripts/lane-mail", "send", "--item", "overseer",
                               *(form or ("--directive",)), "--delivery-id", "C1:" + str(len(self.inbox())),
                               "--file", payload], self.home)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.split("id=", 1)[1].split()[0]

    def test_owner_unanswered_reminder(self, scenario=None):
        # A check runs from an owner row's delivery until a check finds it covered.
        reminder, failed = "EVENT owner-unanswered ", "EVENT owner-unanswered-failed "
        windows = self.root / "windows"
        helper = self.scripts / "owner-unanswered"
        helper.rename(self.scripts / "owner-unanswered-real")
        helper.write_text('printf "%s\\n" "$*" >> ' + shlex.quote(str(windows)) +
                          '\nexec "$BASH" "${BASH_SOURCE[0]%/*}/owner-unanswered-real" "$@"\n')
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                ThreadPoolExecutor(max_workers=1) as passes:
            # The mail pass never finishes, so a poll runs only the check it schedules.
            pending = Future()

            def step(watch, now, header, submits, added, waiting):
                """One _poll at now: whether it checks, the header lines it adds, and the saved waiting ids.

                A check's result is accepted by the poll after the one that submits it.
                """
                def reminders():
                    bodies = [row["text"] for row in self.inbox()]
                    if watch.log.exists():
                        bodies.append(watch.log.read_text())
                    return [line for body in bodies for line in body.splitlines() if line.startswith(header)]
                before = reminders()
                prior = watch.unanswered_pending
                watch._poll(passes, pending, now)
                submitted = watch.unanswered_pending is not None and watch.unanswered_pending is not prior
                if submitted:
                    watch.unanswered_pending.result(timeout=60)
                after = reminders()
                self.assertEqual((submitted, len(after) - len(before)), (submits, added), now)
                self.assertEqual(after[:len(before)], before, now)
                saved = json.loads(watch.path.read_text()).get("unanswered", {}).get("pending", [])
                self.assertEqual([row["id"] for row in saved], waiting, now)

            def started():
                watch = self.watch()
                watch.next_presence["local"] = 10 ** 9
                return watch

            def check_unlisted(watch):
                self.registry.write_text(listing(self.peer))
                fourth = self.owner_note("fourth ask")
                self.mail(self.home, "notice", "home mail while unlisted", "--to", "owner")
                before = watch.log.read_text() if watch.log.exists() else ""
                outbox = watch.cursors.get("local", {}).get(str(self.home), {}).get("to-overseer")
                watch.accept(self.acquire_all(watch, 0))
                text = watch.log.read_text() if watch.log.exists() else ""
                self.assertNotIn("EVENT mail ", text[len(before):])
                # Its to-overseer box goes unread: the new notice moves no count.
                self.assertEqual(watch.cursors.get("local", {}).get(str(self.home), {}).get("to-overseer"), outbox)
                step(watch, 1, reminder, True, 0, [fourth])

            watch = started()
            if scenario == "unlisted":
                check_unlisted(watch)
                return
            # Idle: a pass delivers no owner row, so no interval checks.
            watch.accept(self.acquire_all(watch, 0))
            for now in (0, 300, 600):
                step(watch, now, reminder, False, 0, [])
            self.assertFalse(windows.exists())
            if scenario == "idle":
                return
            # Distinct stamps, first the older, so a window bound by any row but the oldest drops first.
            self.clock(-120)
            first = self.owner_note("first ask")
            self.bin.joinpath("date").unlink()
            second = self.owner_note("second ask")
            both, late = [first, second], "EVENT owner-unanswered id=" + second + " "
            # Each row: now, the header counted, whether the poll checks, lines it adds, saved waiting ids.
            # Delivery starts the check at once; young rows stay waiting unreminded.
            watch.accept(self.acquire_all(watch, 0))
            step(watch, 601, reminder, True, 0, both)
            # A row delivered after the check read the inbox waits for the next check.
            third = self.owner_note("third ask")
            watch.accept(self.acquire_all(watch, 0))
            step(watch, 602, reminder, False, 0, both + [third])
            if scenario == "in-flight delivery":
                return
            at = {row["id"]: row["at"] for row in self.inbox()}
            self.assertLess(at[first], at[second])
            # Partial coverage: the covered rows leave, the other keeps the check alive.
            for covered in (first, third):
                self.mail(self.home, "notice", covered + " done", "--to", "owner", "--ref", covered)
            for row in ((901, reminder, True, 0, both + [third]), (902, reminder, False, 0, [second])):
                step(watch, *row)
            # Each window starts at the oldest waiting row, never a default window.
            self.assertEqual(re.findall(r"--since (\S+) ", windows.read_text()), [at[first], at[first]])
            if scenario == "window":
                return
            # Ten minutes after delivery the row is reminded once, with its text and home origin.
            self.clock(11 * 60)
            for row in ((1201, late, True, 0, [second]), (1202, late, False, 1, [second]),
                        (1501, reminder, True, 0, [second]), (1502, reminder, False, 0, [second])):
                step(watch, *row)
            self.assertEqual(re.findall(r"--since (\S+) ", windows.read_text())[-1], at[second])
            bodies = [row["text"] for row in self.inbox()] + [watch.log.read_text()]
            reminders = [block for body in bodies for block in body.split("EVENT ")
                         if block.startswith("owner-unanswered id=")]
            self.assertEqual([block.split("\n")[1] for block in reminders], ["second ask"])
            self.assertIn(" destination=local root=" + str(self.home), reminders[0].split("\n")[0])
            # A day after delivery the watch's own window still lists the row,
            # past the helper's default day, and the default handoff is read.
            self.clock(25 * 3600)
            for row in ((1801, reminder, True, 0, [second]), (1802, reminder, False, 0, [second])):
                step(watch, *row)
            self.assertNotIn("--handoff", windows.read_text())
            # A failed read is reported once and covers nothing.
            self.intercept_mail('[ "$1" != events ] || exit 1')
            for row in ((2101, failed, True, 0, [second]), (2102, failed, False, 1, [second]),
                        (2401, failed, True, 0, [second]), (2402, failed, False, 0, [second])):
                step(watch, *row)
            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            # Restart with a waiting row checks at once and keeps the reminder deduplicated.
            watch = started()
            for row in ((0, reminder, True, 0, [second]), (1, reminder, False, 0, [second])):
                step(watch, *row)
            # Full coverage ends the check.
            self.mail(self.home, "notice", "second done", "--to", "owner", "--ref", second)
            for row in ((300, reminder, True, 0, [second]), (301, reminder, False, 0, []),
                        (600, reminder, False, 0, [])):
                step(watch, *row)
            # Restart with nothing waiting stays idle. The loop's own batch
            # directive in the inbox is not an owner delivery.
            self.assertTrue(any(row.get("delivery_id", "").startswith("jarvis-") for row in self.inbox()))
            watch = started()
            watch.accept(self.acquire_all(watch, 0))
            step(watch, 0, reminder, False, 0, [])
            # A home the project list omits still waits on its owner rows; its
            # to-overseer mail stays out of the pass.
            check_unlisted(watch)

    def record_archive(self, archived, operation, decision, *, index=True):
        command = self.scripts / "progress-log"
        result = self.command([command, "--handoff", archived, "--operation", operation, "--result", "checked",
                               "--decision", decision, "--state-change", "none"])
        self.assertEqual(result.returncode, 0, result.stderr)
        if index:
            result = self.command([command, "--archived", archived])
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_an_open_voice_request_is_reminded_each_period(self):
        # A voice request a progress notice leaves open is reminded each
        # period until its final reply; a plain owner note beside it once.
        windows = self.root / "windows"
        helper = self.scripts / "owner-unanswered"
        helper.rename(self.scripts / "owner-unanswered-real")
        helper.write_text('printf "%s\\n" "$*" >> ' + shlex.quote(str(windows)) +
                          '\nexec "$BASH" "${BASH_SOURCE[0]%/*}/owner-unanswered-real" "$@"\n')
        self.settings["JARVIS_VOICE_REMIND_SECS"] = "120"
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "86400"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                ThreadPoolExecutor(max_workers=1) as passes:
            pending = Future()

            def started():
                watch = self.watch()
                watch.next_presence["local"] = 10 ** 9
                return watch

            def check(age, submits, reminded):
                """One poll at age and, where it starts a check, the poll that accepts it."""
                self.clock(age)
                now = base + age
                before = watch.log.read_text() if watch.log.exists() else ""
                with patch.object(self.module, "epoch", return_value=now):
                    watch._poll(passes, pending, now)
                    submitted = watch.unanswered_pending is not None
                    if submitted:
                        watch.unanswered_pending.result(timeout=60)
                        watch._poll(passes, pending, now)
                added = watch.log.read_text()[len(before):] if watch.log.exists() else ""
                self.assertEqual((submitted, re.findall(r"^EVENT owner-unanswered id=(\S+) ", added, re.M)),
                                 (submits, reminded), age)

            def saved():
                memory = json.loads(watch.path.read_text())["unanswered"]
                return [row["id"] for row in memory["pending"]], sorted(memory.get("reminded", {}))

            archive = self.home / "state/archive"
            archived = archive / "2026/earlier.md"
            archived.parent.mkdir(parents=True)
            archived.write_text("## Progress log\n\n")

            watch = started()
            self.clock(0)
            voice = self.owner_note("voice-request: caller=owner operation=op-1\nBook the flight.")
            plain = self.owner_note("plain ask")
            self.record_archive(archived, "Earlier work", "finished")
            self.mail(self.home, "notice", "looking it up", "--to", "owner", "--ref", voice, "--progress")
            watch.accept(self.acquire_all(watch, 0))
            base = int(self.module.instant(self.inbox()[0]["at"]).timestamp())
            # Both asks stay open while two voice reminders reuse the first read.
            for row in ((0, True, []), (119, False, []), (120, False, [voice]),
                        (239, False, []), (240, False, [voice])):
                check(*row)
            self.assertEqual(len(windows.read_text().splitlines()), 1)
            # After a restart, a refused coverage read leaves the requests
            # waiting. The next voice check retries before the full interval.
            watch = started()
            self.intercept_mail('[ "$1" != events ] || exit 23')
            try:
                check(240, True, [])
                self.assertEqual(saved(), ([voice, plain], [voice]))
            finally:
                shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            check(360, True, [voice])
            check(600, False, [voice, plain])
            check(720, True, [voice])
            self.assertEqual(saved(), ([voice, plain], [voice]))
            # A writer can cover the request in an archived handoff without
            # touching either mailbox, the active handoff, or the archive index.
            archived_before = archive.stat().st_mtime_ns
            index_before = (archive / "INDEX.md").stat().st_mtime_ns
            self.bin.joinpath("date").unlink()
            self.record_archive(archived, "Handled " + voice, "no reply", index=False)
            self.assertEqual(archive.stat().st_mtime_ns, archived_before)
            self.assertEqual((archive / "INDEX.md").stat().st_mtime_ns, index_before)
            self.assertFalse((self.home / "state/handoff.md").exists())
            check(840, True, [])
            self.assertEqual(saved(), ([plain], []))
            self.mail(self.home, "notice", "answered", "--to", "owner", "--ref", plain)
            for row in ((960, True, []), (1080, False, [])):
                check(*row)
            # With the setting 0 a voice request is reminded once at 600 s,
            # and the check runs every 300 s.
            self.settings["JARVIS_VOICE_REMIND_SECS"] = "0"
            self.bin.joinpath("date").unlink()
            watch = started()
            second = self.owner_note("voice-request: caller=owner operation=op-2\nRenew the lease.")
            self.mail(self.home, "notice", "renewing", "--to", "owner", "--ref", second, "--progress")
            watch.accept(self.acquire_all(watch, 0))
            base = int(self.module.instant(next(row["at"] for row in self.inbox() if row["id"] == second)).timestamp())
            checks = len(windows.read_text().splitlines())
            check(0, True, [])
            for offset, reminded in ((300, []), (600, [second]), (900, [])):
                for row in ((offset - 1, False, []), (offset, True, reminded)):
                    check(*row)
            self.assertEqual(len(windows.read_text().splitlines()) - checks, 4)

    def test_restored_nested_archive_retires_an_open_voice_request(self):
        self.settings.update(JARVIS_VOICE_REMIND_SECS="120", JARVIS_WAKE_SETTLE_SECS="86400")
        voice = self.owner_note("voice-request: caller=owner operation=op-1\nBook the flight.")
        base = int(self.module.instant(self.inbox()[0]["at"]).timestamp())
        archive = self.home / "state/archive"
        index = archive / "INDEX.md"
        archived = archive / "2026/previous.md"
        archived.parent.mkdir(parents=True)
        archived.write_text("## Progress log\n\n")
        self.record_archive(archived, "Handled " + voice, "no reply")
        for args in (("add", "--", archived, index),
                     ("-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
                      "-c", "user.name=Watch Test", "-c", "user.email=watch@example.test",
                      "commit", "-m", "Archive fixture")):
            result = self.command(["git", *args])
            self.assertEqual(result.returncode, 0, result.stderr)
        archived.unlink()

        class Inline:
            def submit(self, work, *args):
                result = Future()
                if work.__name__ == "unanswered":
                    result.set_result(work(*args))
                return result

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.accept(self.acquire_all(watch, base))
            pending = Future()
            executor = Inline()

            def poll(age):
                now = base + age
                with patch.object(self.module, "epoch", return_value=now):
                    watch._poll(executor, pending, now)
                    watch._poll(executor, pending, now)

            notice = "EVENT owner-unanswered id=" + voice + " "
            poll(0)
            self.assertEqual([row["id"] for row in watch.state["unanswered"]["pending"]], [voice])
            with patch.object(self.module.os, "scandir", wraps=os.scandir) as scans:
                poll(120)
            scans.assert_not_called()
            self.assertEqual(watch.log.read_text().count(notice), 1)

            before = (archive.stat().st_mtime_ns, index.read_bytes())
            result = self.command(["git", "restore", "--source", "HEAD", "--worktree", "--", archived])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((archive.stat().st_mtime_ns, index.read_bytes()), before)
            poll(240)
            self.assertEqual(watch.state["unanswered"]["pending"], [])
            self.assertEqual(watch.log.read_text().count(notice), 1)

    def test_owner_unread_is_the_inbox_receipt(self):
        # The page keys on owner-unread; a read row only reminds the session.
        read = self.owner_note("read and unanswered")
        inbox = self.command([REPO / "skills/mailbox/scripts/lane-mail", "inbox", "--item", "overseer"], self.home)
        self.assertEqual(inbox.returncode, 0, inbox.stderr)
        ask = self.mail(self.home, "ask", "a question", "--to", "owner", "--options", "yes,no", "--recommend", "yes", "--effect", "none")
        answer = self.owner_note("yes", "--re", ask.stdout.split("id=", 1)[1].split()[0])
        unread = self.owner_note("still unread")
        # No watch-loop runs for this home: the private watcher's process rule
        # would page here, and the receipt does not.
        alive = subprocess.run(["pgrep", "-f", "watch-loop --home " + str(self.home)], capture_output=True)
        self.assertEqual(alive.returncode, 1)
        output, cursor = self.read_pass()
        self.assertNotIn("EVENT owner-unread", output, "young row")
        self.clock(11 * 60)
        output, cursor = self.read_pass(cursor)
        self.assertEqual(re.findall(r"^EVENT owner-unread id=(\S+) ", output, re.M), [answer, unread],
                         "only the unread rows page")
        again, cursor = self.read_pass(cursor)
        self.assertNotIn("EVENT owner-unread", again, "second pass")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.accept(self.acquire_all(watch, 0))
            watch.accept_unanswered(*watch.unanswered(watch.state["unanswered"]["pending"]))
            log = watch.log.read_text()
        self.assertIn("EVENT owner-unanswered id=" + read + " ", log)
        self.assertIn("EVENT owner-unanswered id=" + unread + " ", log)

    def test_producer_helpers_keep_target_data(self):
        self.mail(self.home, "notice", "home target data", "--to", "owner")
        ask = self.mail(self.peer, "ask", "peer target data", "--to", "owner", "--options", "yes,no", "--recommend", "yes", "--effect", "none")
        ask_id = ask.stdout.split("id=", 1)[1].split()[0]
        self.mail(self.peer, "send", "peer answer data", "--re", ask_id)
        self.mail(self.peer, "send", "unread target directive", "--directive")
        self.executable("date", '#!/bin/sh\necho 9999999999\n')
        self.home.joinpath("kendex.settings.toml").write_text('[env]\nJARVIS_WAKE_SETTLE_SECS = "0"\n')
        for root in (self.home, self.peer):
            shutil.rmtree(root / ".agents")
        for installed in ("absent", "refusing"):
            with self.subTest(installed=installed), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                if installed == "refusing":
                    for root in (self.home, self.peer):
                        for skill, files in (("mailbox", ("lane-mail", "lib/kendex-env.sh", "lib/common-root.sh")),
                                            ("orch", ("workflow-state", "lib/lane-context.sh", "lib/overseer-launch.sh"))):
                            for file in files:
                                path = root / ".agents/skills" / skill / "scripts" / file
                                path.parent.mkdir(parents=True, exist_ok=True)
                                path.write_text('exit 93\n')
                                path.chmod(0o755)
                self.assertEqual(self.module.config(BASH, self.home)["JARVIS_WAKE_SETTLE_SECS"], "0")
                output, cursor = self.read_pass()
                self.assertEqual(cursor[str(self.home)]["to-overseer"]["count"], 1)
                self.assertIn("peer target data", output)
                self.assertIn("peer answer data", output)
                self.assertIn("EVENT overseer-unread repo=peer unread=1", output)
                for root in (self.home, self.peer):
                    self.assertNotIn("cause", cursor[str(root)])
                self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
                watch = self.watch()
                self.append(watch, "EVENT mail\nproducer delivery " + installed + "\n")
                watch.batch(0)
                self.assertEqual(self.inbox()[-1]["text"], "EVENT mail\nproducer delivery " + installed)

    def test_receipt_failure_rolls_back_both_cursors(self):
        self.mail(self.peer, "notice", "initial", "--to", "owner")
        _, prior = self.read_pass()
        self.mail(self.peer, "notice", "next owner event", "--to", "owner")
        self.mail(self.peer, "send", "next lane event", "--directive")
        self.intercept_mail('if [ "$PWD" = '+shlex.quote(str(self.peer))+' ] && [ "$1" = drain ]; then\nexit 1\nfi')
        output, failed = self.read_pass(prior)
        for box in ("to-lane", "to-overseer"):
            self.assertEqual(failed[str(self.peer)][box], prior[str(self.peer)][box])
        self.assertNotIn("next owner event", output)
        self.assertEqual(failed[str(self.peer)]["cause"]["key"][0], "mailbox-receipts")
        shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
        output, recovered = self.read_pass(failed)
        self.assertIn("next owner event", output)
        for box in ("to-lane", "to-overseer"):
            self.assertGreater(recovered[str(self.peer)][box]["count"], prior[str(self.peer)][box]["count"])

    def test_saved_receipt_reads_detect_restored_damage(self):
        # The peer reads both boxes. The unlisted home reads just to-lane and receipts.
        self.registry.write_text(listing(self.peer))
        originals = {}
        for root in (self.peer, self.home):
            self.mail(root, "notice", "first", "--to", "owner")
            outbox = root / "tmp/lane-mail/overseer/to-overseer.jsonl"
            with outbox.open("a") as stream:
                stream.write("{broken\n")
            self.mail(root, "notice", "anchor after the damage", "--to", "owner")
            originals[outbox] = outbox.read_bytes()
            repaired = self.command([BASH, self.mail_command, "compact", "--item", "overseer", "--set-aside"], root)
            self.assertEqual(repaired.returncode, 0, repaired.stderr)

        _, prior = self.read_pass()
        for root in (self.peer, self.home):
            self.assertNotIn("cause", prior[str(root)])

        log = self.root / "receipt-reads"
        self.intercept_mail('if [ "$1" = drain ]; then\nprintf "%s %s\\n" "$PWD" "$*" >> '
                            + shlex.quote(str(log)) + '\nfi')
        _, prior = self.read_pass(prior)
        self.assertCountEqual(log.read_text().splitlines(), [
            f"{root} drain --item overseer --after 3 --check-unseen --receipts"
            for root in (self.peer, self.home)
        ])
        for outbox, original in originals.items():
            outbox.write_bytes(original)
            outbox.with_suffix(".jsonl.numbering").unlink()

        _, failed = self.read_pass(prior)
        for root in (self.peer, self.home):
            with self.subTest(root=root.name):
                record = failed[str(root)]
                self.assertEqual(record["cause"]["key"][0], "mailbox-receipts")
                outbox = root / "tmp/lane-mail/overseer/to-overseer.jsonl"
                self.assertEqual(record["cause"]["detail"].splitlines()[0],
                                 f"lane-mail: envelope-invalid path={outbox} line=2")
                self.assertEqual({key: value for key, value in record.items() if key != "cause"}, prior[str(root)])

    def test_owner_notice_marks_follow_the_sessions_drain(self):
        """to-overseer.seen takes only a count a delivered pass read, once the home's drain passes its batch."""
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        hosted = self.root / "host-registry"
        self.executable("ssh", "#!/bin/sh\nREGISTRY=" + shlex.quote(str(hosted)) + " exec " + shlex.quote(BASH) + " -s\n")
        lane_mail = REPO / "skills/mailbox/scripts/lane-mail"
        probe = ('import sys; from pathlib import Path; '
                 'sys.path.insert(0,sys.argv[1]); from relay import RootRelay; from mailbox import LaneMail; '
                 'reader=RootRelay.__new__(RootRelay); reader._mail=LaneMail(Path(sys.argv[2])); '
                 'events=reader.mail.event_view(); print(reader.jarvis_session_read(events))')

        def seen(mailbox):
            marker = mailbox / "tmp/lane-mail/overseer/to-overseer.seen"
            return int(marker.read_text()) if marker.exists() else None

        def cycle(watch, now):
            for target in watch.destinations:
                watch.accept(watch.acquire(now, target.key))

        def batch(watch, now, filler=None):
            # The filler root's spans fill the batch, so the next span waits for a later one.
            if filler is None:
                return watch.batch(now)
            cap = sum(span[1] - span[0] for span in watch.state["spans"] if span[2:] == [["local", str(filler)]])
            with patch.object(self.module, "CAP", cap):
                watch.batch(now)

        def drain():
            result = self.command([lane_mail, "inbox", "--item", "overseer"], self.home)
            self.assertEqual(result.returncode, 0, result.stderr)

        # Each row names its variations of the one flow: a notice captured,
        # batched, drained by the session, then two passes.
        #   late: a notice lands after the captured pass.
        #   refused: the root's first read fails at its drain --receipts read.
        #   host: the root is on a control host.
        #   alone: the project list omits the home.
        #   held: a root listed before it fills the first batch and the root's notice waits.
        #   handoff: the root is a folder inside an unlisted checkout, whose
        #     listing then takes its mailbox's read over before the batch.
        #   restored: the box is emptied with the drained count owed, and a
        #     notice lands once a pass has read it empty.
        #   unmarked: the mark the drain owes is refused while a notice lands.
        #   replaced: with the drained count owed, the box is replaced by one
        #     line more than that count under another first envelope.
        #   swapped: with the drained count owed, the box is replaced by one of
        #     the same byte length and lines under another first envelope.
        #   own: the root is the home, whose only new lines are its own owner
        #     notice; another root's notice carries the pass in a batch.
        rows = (("captured", set()),
                ("late append", {"late"}),
                ("retry", {"refused"}),
                ("host", {"host"}),
                ("alone", {"alone"}),
                ("retained", {"held"}),
                ("handoff", {"held", "handoff"}),
                ("restored", {"restored"}),
                ("unmarked", {"unmarked"}),
                ("replaced", {"replaced"}),
                ("replaced same length", {"swapped"}),
                ("own sends", {"own"}))
        for name, traits in rows:
            with self.subTest(row=name), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                shutil.rmtree(self.root / "log", ignore_errors=True)
                filler = self.project("filler-" + name.replace(" ", "-")) if traits & {"held", "own"} else None
                mailbox = self.home if "own" in traits else self.project("drain-" + name.replace(" ", "-"))
                root = mailbox / "packaging/jarvis-home" if "handoff" in traits else mailbox
                root.mkdir(parents=True, exist_ok=True)
                hosted.write_text(listing(root))
                self.registry.write_text(listing(self.home) if "host" in traits else listing(root) if "alone" in traits
                                         else listing(self.home, filler) if "own" in traits
                                         else listing(self.home, filler, root) if filler else listing(self.home, root))
                self.settings["JARVIS_CONTROL_HOST"] = "alpha" if "host" in traits else ""
                side = "ssh:alpha" if "host" in traits else "local"
                marked = seen(mailbox)
                own = "own notice of row " + name
                if "own" in traits:
                    self.mail(self.home, "notice", own, "--to", "owner")
                texts = ["notice of row " + name]
                self.mail(filler if "own" in traits else mailbox, "notice", texts[0], "--to", "owner")
                if "held" in traits:
                    self.mail(filler, "notice", "filler notice of row " + name, "--to", "owner")
                watch = self.watch()
                if "refused" in traits:
                    self.intercept_mail('if [ "$PWD" = ' + shlex.quote(str(root)) + ' ] && [ "$1" = drain ]; then\nexit 1\nfi')
                    cycle(watch, 0)
                    self.assertIn("cause", watch.cursors[side][str(root)])
                    self.assertIsNone(seen(mailbox), "a failed root read saves no count")
                    shutil.copyfile(lane_mail, self.mail_command)
                cycle(watch, 0)
                if "handoff" in traits:
                    self.registry.write_text(listing(self.home, filler, root, mailbox))
                    cycle(watch, 0)
                    root = mailbox
                batch(watch, 0, filler if "held" in traits else None)
                captured = watch.cursors[side][str(root)]["to-overseer"]["count"]
                if "late" in traits:
                    self.mail(mailbox, "notice", "appended after the capture", "--to", "owner")
                cycle(watch, 1)
                self.assertEqual(seen(mailbox), marked, "no mark before the session drains the batch")
                drain()
                cycle(watch, 2)
                if "restored" in traits:
                    (mailbox / "tmp/lane-mail/overseer/to-overseer.jsonl").write_text("")
                if "unmarked" in traits:
                    self.intercept_mail('case "$*" in *--count*) exit 1;; esac')
                box = mailbox / "tmp/lane-mail/overseer/to-overseer.jsonl"
                if "replaced" in traits:
                    texts.append("last notice of the replacement of row " + name)
                    box.write_text("".join(json.dumps({"id": "r%d" % line, "kind": "notice", "to": "owner",
                                                       "at": "2026-11-26T00:00:00Z", "text": "replacement %d" % line}) + "\n"
                                           for line in range(1, captured + 1)) +
                                   json.dumps({"id": "r0", "kind": "notice", "to": "owner",
                                               "at": "2026-11-26T00:00:00Z", "text": texts[-1]}) + "\n")
                if "swapped" in traits:
                    old = box.read_text()
                    first = json.loads(old.splitlines()[0])["id"]
                    swapped = old.replace(first, first[:-1] + ("1" if first[-1] == "0" else "0"), 1)
                    self.assertEqual(len(swapped.encode()), len(old.encode()))
                    box.write_text(swapped)
                cycle(watch, 3)
                if "held" in traits:
                    self.assertIsNone(seen(mailbox), "no mark while the root's notice waits for a batch")
                if "restored" in traits:
                    self.assertNotIn("cause", watch.cursors[side][str(root)])
                    texts.append("notice after the restore of row " + name)
                    self.mail(mailbox, "notice", texts[-1], "--to", "owner")
                    cycle(watch, 3)
                    self.assertNotIn("cause", watch.cursors[side][str(root)])
                    captured = watch.cursors[side][str(root)]["to-overseer"]["count"]
                if traits & {"replaced", "swapped"}:
                    self.assertIsNone(seen(mailbox), "no mark on a file the drained count did not count")
                    self.assertNotIn("cause", watch.cursors[side][str(root)])
                    captured = watch.cursors[side][str(root)]["to-overseer"]["count"]
                if "unmarked" in traits:
                    self.assertEqual(watch.cursors[side][str(root)]["cause"]["key"][0], "mailbox-mark")
                    self.assertIsNone(seen(mailbox))
                    texts.append("notice beside the refused mark of row " + name)
                    self.mail(mailbox, "notice", texts[-1], "--to", "owner")
                    cycle(watch, 3)
                    captured = watch.cursors[side][str(root)]["to-overseer"]["count"]
                    shutil.copyfile(lane_mail, self.mail_command)
                if traits & {"held", "restored", "unmarked", "replaced"}:
                    batch(watch, 4)
                    drain()
                    cycle(watch, 5)
                    cycle(watch, 6)
                # The same-length replacement has not been batched, so the
                # session has only taken in the old mailbox's notice.
                expected = None if "swapped" in traits else captured
                self.assertEqual(seen(mailbox), expected)
                self.assertEqual(self.native_events(mailbox, "to-overseer")[0], captured + ("late" in traits))
                bodies = [row["text"] for row in self.inbox() if row.get("delivery_id", "").startswith("jarvis-")]
                for text in texts:
                    self.assertEqual(sum(text in body.splitlines() for body in bodies), 1, "one batch carries " + text)
                self.assertFalse(any(own in body.splitlines() for body in bodies), "no batch carries the home's own send")
                # The unchanged relay owner reads the mark.
                received = self.command([sys.executable, "-B", "-c", probe, REPO / "skills/slack/scripts/lib", mailbox])
                self.assertEqual(received.returncode, 0, received.stderr)
                self.assertEqual(received.stdout.strip(), str(expected))

    def test_root_paths_are_distinct_cursor_keys(self):
        # Real registry + mailbox table: equal names and equal cross-host paths.
        other = self.project("another/home")
        self.registry.write_text(listing(other, self.home))
        for index in range(17):
            self.mail(other, "notice", "peer-%s " % index + "é" * 20, "--to", "owner")
        # The home's own spans are owner-unread pages: owner rows its session left unread.
        owned = [self.owner_note("owner-%s" % index) for index in range(12)]
        ask = self.mail(self.home, "ask", "host question", "--to", "owner", "--options", "yes,no", "--recommend", "yes", "--effect", "none")
        ask_id = ask.stdout.split("id=", 1)[1].split()[0]
        self.mail(self.home, "send", "answer from equal host path", "--re", ask_id)
        self.clock(11 * 60)
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            output, cursor = self.read_pass()
            self.assertIn(str(other), cursor)
            self.assertIn(str(self.home), cursor)
            self.assertNotIn("answer from equal host path", output)
            host = self.module.mail_pass(BASH, self.home, "host", {})
            self.assertIn("answer from equal host path", host)
            # Each batch fits two owner spans and any other one span, so the
            # owner spans outlast two batches.
            sizes = {}
            for data in (output.encode(), host.encode()):
                for span in self.module.complete_blocks(data, 0)[0]:
                    header = data[span[0]:span[1]].split(b"\n", 1)[0].decode()
                    owner = header.endswith(" destination=local root=" + str(self.home))
                    sizes.setdefault(owner, []).append(span[1] - span[0])
            self.assertEqual(len(sizes[True]), len(owned))
            cap = max(sum(sorted(sizes[True])[-2:]), *sizes[False])
            self.assertGreater(sum(sizes[True]), 2 * cap)
            watch = self.watch()
            watch.append(host)
            watch.append(output)
            # First selection exceeds the cap in each origin. Owner spans
            # must survive deferral and a restart without losing provenance.
            for at in (0, 1):
                with patch.object(self.module, "CAP", cap):
                    watch.batch(at)
                body = self.inbox()[-1]["text"]
                self.assertIn("EVENT owner-unread ", body)
                self.assertNotIn("peer-", body)
                self.assertNotIn("answer from equal host path", body)
                self.assertLessEqual(len(body.encode()), cap)
                retained = json.loads(watch.path.read_text())["spans"]
                self.assertTrue(any(span[2] == ["local", str(self.home)] for span in retained))
                watch = self.watch()
            with patch.object(self.module, "CAP", cap):
                watch.batch(2)
            body = self.inbox()[-1]["text"]
            self.assertTrue(body.index("EVENT owner-unread ") < body.index("peer-") if "peer-" in body else True)
            # A host origin equal to the home path remains a separate origin.
            self.assertTrue(any(span[2] == ["host", str(self.home)] for span in watch.state["spans"]))
            while watch.state["spans"]:
                watch = self.watch()
                with patch.object(self.module, "CAP", cap):
                    watch.batch(4)
            bodies = [row["text"] for row in self.inbox() if row["kind"] == "directive"]
            self.assertEqual(sum(body.count("answer from equal host path") for body in bodies), 1)

    def test_nested_project_reads_its_outer_mailbox_once(self, scenario=None):
        # A folder listed inside another project's git tree resolves to that
        # project's mailbox. Each row then moves the read to the folder.
        env_script = self.scripts / "lib/jarvis-env.sh"
        text, case = env_script.read_text(), "  common-root)\n"
        self.assertEqual(text.count(case), 1)
        env_script.write_text(text.replace(case, case + '    [[ "$2" != "${UNRESOLVED:-}" ]] || exit 1\n'))

        def watch_pass(home, roots, cursor, unresolved="", broken=""):
            self.registry.write_text(listing(*roots))
            delivered = []
            with patch.dict(os.environ, dict(self.env, UNRESOLVED=str(unresolved), BROKEN=str(broken)), clear=True):
                output = self.module.mail_pass(BASH, home, "local", cursor, delivered)
            return output, json.loads(output.splitlines()[-1][8:])["roots"], delivered

        def header(root):
            return "EVENT mail repo=%s file=to-overseer destination=local root=%s\n" % (root.name, root)

        for name, home_path, mailbox, change in (
                # The outer project is unregistered.
                ("outer-unlisted", "outer-unlisted/home", None, "unlist"),
                # The home drops off the project list and reads its to-lane alone.
                ("home-unlisted", "home-unlisted/home", "home", "unlist"),
                # The home's mailbox checkout does not resolve for two passes.
                ("home-unresolved", None, "home", "unresolved")):
            if scenario is not None and name != scenario:
                continue
            with self.subTest(row=name):
                home = self.project(home_path) if home_path is not None else self.home
                mailbox = home if mailbox == "home" else self.project(name + "/outer")
                nested = mailbox / "packaging/jarvis-home"
                nested.mkdir(parents=True)
                roots = [home, nested] + ([] if mailbox == home else [mailbox])
                ask = self.mail(mailbox, "ask", name + " first-ask", "--to", "owner", "--recommend", "yes", "--effect", "none", "--options", "yes,no")
                self.mail(mailbox, "send", name + " first-answer", "--re", ask.stdout.split("id=", 1)[1].split()[0])
                output, cursor, _ = watch_pass(home, roots, {})
                # The home's own ask is no event, though the home reads it; another mailbox's is one.
                if mailbox == home:
                    self.assertEqual(cursor[str(home)].get("to-overseer", {}).get("count"), 1)
                self.assertEqual(output.count(name + " first-ask"), 0 if mailbox == home else 1)
                self.assertEqual(output.count(header(mailbox)), 0 if mailbox == home else 1)

                later = [root for root in roots if root != mailbox] if change == "unlist" else roots
                unresolved = home if change == "unresolved" else ""
                output, cursor, _ = watch_pass(home, later, cursor, unresolved)
                self.assertNotIn(name + " first-", output)
                self.mail(mailbox, "notice", name + " second-notice", "--to", "owner")
                directive = self.owner_note(name + " second-directive") if mailbox == self.home else None
                output, cursor, _ = watch_pass(home, later, cursor, unresolved)
                self.assertNotIn(name + " first-", output)
                self.assertEqual(output.count(name + " second-notice"), 1)
                self.assertIn(header(nested), output)
                # A repeat pass under the new reader delivers no row again.
                output, cursor, delivered = watch_pass(home, later, cursor, unresolved)
                self.assertNotIn(name + " ", output)
                self.assertEqual(delivered, [])

                if unresolved:
                    # The recovered home takes the read back. Its to-lane
                    # cursor is its own, so the row the folder skipped is
                    # delivered to it and no mail event repeats.
                    output, cursor, delivered = watch_pass(home, roots, cursor)
                    self.assertNotIn(name + " first-", output)
                    self.assertNotIn(name + " second-", output)
                    self.assertEqual([row["id"] for row in delivered], [directive])

        # A root whose mailbox another root reads takes the reader's outcome:
        # one alert per failure, and a pass with no failure leaves no cause.
        self.intercept_mail('[ "$(pwd -P)" != "${BROKEN:-}" ] || exit 3')
        for name, passes in (
                # The folder's own lookup fails, recovers and fails again.
                ("nested-lookup", (("all", "nested", "", ["jarvis-home"]), ("all", "", "", []),
                                   ("all", "nested", "", ["jarvis-home"]))),
                # The folder fails a read, then the outer project takes the read back.
                ("former-reader", (("nested", "", "nested", ["jarvis-home"]), ("all", "", "", []))),
                # The folder holds the outer project's failure and reports it no
                # second time when it takes the read over.
                ("reader-read", (("all", "", "outer", ["outer"]), ("nested", "", "nested", []),
                                 ("all", "", "", [])))):
            if scenario is not None and name != scenario:
                continue
            with self.subTest(row=name):
                outer = self.project(name + "/outer")
                nested = outer / "packaging/jarvis-home"
                nested.mkdir(parents=True)
                root = dict(outer=outer, nested=nested)
                listed = dict(all=[self.home, outer, nested], nested=[self.home, nested])
                _, cursor, _ = watch_pass(self.home, listed[passes[0][0]], {})
                for roots, unresolved, broken, alerts in passes:
                    output, cursor, _ = watch_pass(self.home, listed[roots], cursor,
                                                   root.get(unresolved, ""), root.get(broken, ""))
                    self.assertEqual(re.findall(r"^EVENT root-unreachable repo=(\S+)", output, re.M), alerts)
                    if not unresolved and not broken:
                        self.assertEqual([key for key, record in cursor.items() if "cause" in record], [])

    def test_quoted_boundaries_and_text_limit(self):
        ordinary = 'print("hello") C:\\work\\file /a\\w+/ café'
        # One serializer table spans message data, tokens and complete units.
        cases = ((ordinary, ordinary),
                 ("EVENT timeout\ncursor: {}", " EVENT timeout\n cursor: {}"),
                 ("terminal\rEVENT timeout\rcursor: {}", r"terminal\rEVENT timeout\rcursor: {}"),
                 ("x" * 3999 + "\r", "x" * 3999),
                 ("x" * 3998 + "\r", "x" * 3998 + r"\r"),
                 ("x" * 3999 + "\nEVENT timeout", "x" * 3999 + "\n"),
                 ("x" * 3997 + "\nEVENT timeout", "x" * 3997 + "\n E"))
        recommendation = "yes\nEVENT timeout\ncursor: {}"
        for text, expected in cases:
            self.mail(self.peer, "ask", text, "--to", "owner", "--options", recommendation+",no\nEVENT timeout",
                      "--recommend", recommendation, "--effect", "none")
        output, _ = self.read_pass()
        self.assertEqual(len([line for line in output.split("\n") if line.startswith("cursor:")]), 1)
        data = output.encode()
        spans, _ = self.module.complete_blocks(data, 0)
        bodies = [data[span[0]:span[1]].decode().split("\n", 2)[2][:-1] for span in spans]
        self.assertEqual(bodies, [expected for _, expected in cases])
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.append(output)
            watch.batch(0)
            self.assertIn(ordinary, self.inbox()[0]["text"])
            self.assertIn(r"recommend=yes\nEVENT", self.inbox()[0]["text"])
            cause = self.module.Failure("transport", "exit", 1,
                'transport\routput\nEVENT timeout\ncursor: {"side":"forged","roots":{}}').record
            watch.failed_pass("host", cause)
            restored = self.watch()
            self.assertNotIn("forged", restored.cursors)
            self.assertIn("local", restored.cursors)
            # Consumer data has no origin and raw CR is never a boundary.
            with watch.log.open("ab") as out:
                out.write(b'EVENT custom\nterminal\rcursor: {}\nEVENT next\nsecond\ncursor: {"side":"consumer","roots":{}}\n')
            restored.batch(1)
            self.assertIn("terminal\rcursor:", self.inbox()[-1]["text"])
            self.assertIn("second", self.inbox()[-1]["text"])

    def test_fixed_settle_and_five_event_feed(self):
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            for index, at in enumerate((0, 2, 4, 6, 8)):
                self.append(watch, "EVENT mail repo=peer file=to-lane\nevent-%s\n" % index)
                watch.batch(at)
                self.assertEqual(self.inbox(), [])
            self.assertEqual(watch.state["due"], 15)
            watch = self.watch()
            watch.batch(15)
            delivered = self.inbox()
            self.assertEqual(len(delivered), 1)
            self.assertEqual(delivered[0]["kind"], "directive")
            self.assertEqual([line for line in delivered[0]["text"].splitlines() if line.startswith("event-")],
                             ["event-%s" % index for index in range(5)])
            self.append(watch, "EVENT mail repo=peer file=to-lane\nlater\n")
            watch.batch(16)
            watch.batch(31)
            self.assertEqual(len(self.inbox()), 2)

    def test_batch_envelope_records_each_forwarded_rows_kind_and_choices(self):
        # The overseer's turn-end hook reads these kinds from the envelope
        # to print its advisory beside a forwarded owner question.
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        self.mail(self.peer, "ask", "Ship it?", "--to", "owner", "--options", "yes,no",
                  "--recommend", "yes", "--effect", "none")
        self.mail(self.peer, "notice", "Shipped.", "--to", "owner")
        output, _ = self.read_pass()
        # The first send fails, so a restarted loop sends the batch it saved.
        flag = self.root / "send-failed"
        self.intercept_mail('[ -e %s ] || { : >%s; exit 1; }' % (shlex.quote(str(flag)), shlex.quote(str(flag))))
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.append(output)
            self.append(watch, "EVENT relay-down\nno mail row\n")
            watch.batch(0)
            self.assertTrue(flag.exists())
            self.assertEqual(self.inbox(), [])
            self.watch().batch(1)
        delivered = self.inbox()
        self.assertEqual([row["kind"] for row in delivered], ["directive"])
        self.assertEqual(delivered[0]["forwarded"],
                         [{"kind": "ask", "options": True}, {"kind": "notice", "options": False}])
        self.assertNotIn('"forwarded"', delivered[0]["text"])

    def test_priority_cap_boundaries_and_timeout(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            peer = "EVENT mail repo=peer file=to-lane\n" + "p" * 32000 + "\n"
            owner = "EVENT mail repo=home file=to-overseer\n" + "o" * 32000 + "\n"
            later = "EVENT mail repo=peer file=to-lane\nsmall later block\n"
            watch.append(self.module.pass_output("local", {}, [(self.peer, peer),
                (self.peer, "EVENT timeout repo=peer\nignored\n"), (self.home, owner), (self.peer, later)]))
            with watch.log.open("a") as out:
                out.write("EVENT mail repo=peer file=to-lane\nopen fragment")
            watch.batch(0)
            owner = owner.replace("\n", " destination=local root="+str(self.home)+"\n", 1)
            peer = peer.replace("\n", " destination=local root="+str(self.peer)+"\n", 1)
            later = later.replace("\n", " destination=local root="+str(self.peer)+"\n", 1)
            self.assertEqual(self.inbox()[0]["text"], owner.rstrip("\n"))
            self.assertLessEqual(len(self.inbox()[0]["text"].encode()), self.module.CAP)
            watch.batch(1)
            self.assertEqual(self.inbox()[1]["text"], (peer + later).rstrip("\n"))
            self.assertEqual(watch.state["spans"], [])
            with watch.log.open("a") as out:
                out.write('\ncursor: {"side":"local","roots":{}}\n')
            watch.batch(2)
            self.assertIn("open fragment", self.inbox()[2]["text"])

            # The existing presence producers supply the finite target table.
            equal = self.project("another/home")
            unclassified = self.project("unclassified")
            self.registry.write_text(listing(self.home, equal, self.peer,
                                             entry(unclassified, state="git-unclassified", cause="fatal:gitdir-moved")))
            for root in (self.home, equal, self.peer):
                root.joinpath("kendex.settings.toml").write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "missing/hold"\n')
            # Jarvis cannot read a folder Git cannot classify, so it renews
            # no hold there and reports the folder apart from hold failures.
            unclassified.joinpath("kendex.settings.toml").write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "hold"\n')
            results = self.module.presence_roots(lambda: True)
            local = {root: (root, status, cause) for root, status, cause in results}
            self.assertEqual({root: status for root, (_, status, _) in local.items()},
                             {str(self.home): "failed", str(equal): "failed", str(self.peer): "failed",
                              str(unclassified): "unclassified"})
            self.assertFalse(unclassified.joinpath("hold").exists())
            # The relay holds no notice of that folder, and `slack post --mention` keeps its mention.
            held = subprocess.run([sys.executable, "-I", "-B", "-c", "import os,sys,time\nfrom pathlib import Path\n"
                                   "sys.path.insert(0,sys.argv[1])\nos.environ['SLACK_ORCH_DIR']=sys.argv[2]\n"
                                   "from settings import load_presence\nfrom relay import jarvis_session_held\n"
                                   "root=Path(sys.argv[3])\nprint(jarvis_session_held(root,load_presence(root),time.time()))",
                                   self.module.LIB.parents[2] / "slack/scripts/lib", self.module.LIB.parents[2] / "orch",
                                   unclassified], capture_output=True, text=True, check=True).stdout
            self.assertEqual(held, "False\n")
            # A side outage clears once the side answers, whatever one root reports.
            self.settings["JARVIS_LOG_DIR"] = str(self.root / "outage")
            outage = self.watch()
            outage.accept_presence("local", [(None, "failed", self.module.failure("presence-local", OSError("down")).record)])
            self.assertIn("local", outage.state["presence_failures"]["local"])
            outage.accept_presence("local", results)
            self.assertNotIn("local", outage.state["presence_failures"]["local"])
            # A machine that answers with no eligible root also clears its outage.
            outage.accept_presence("local", [(None, "failed", self.module.failure("presence-local", OSError("down")).record)])
            outage.accept_presence("local", [])
            self.assertNotIn("local", outage.state["presence_failures"]["local"])
            self.assertNotIn(str(unclassified), outage.state["presence_failures"]["local"])
            self.executable("ssh", '#!/bin/sh\nexec '+BASH+' -s\n')
            self.settings["JARVIS_CONTROL_HOST"] = "host.example"
            probe = self.watch()
            with patch.object(probe, "live", return_value=True):
                host = {root: (root, status, cause) for root, status, cause in probe.presence("host")}
                self.executable("kendex", '#!/bin/sh\nexit 2\n')
                local_phase = probe.presence("local")[0]
                self.executable("ssh", '#!/bin/sh\nexit 2\n')
                host_phase = probe.presence("host")[0]
            self.assertEqual(local_phase[:2], (None, "failed"))
            self.assertEqual(host_phase[:2], (None, "failed"))
            rows = (("local", local[str(self.home)], ["local", str(self.home)]),
                    ("local", local[str(equal)], ["local", str(equal)]),
                    ("host", host[str(self.home)], ["host", str(self.home)]),
                    ("host", host[str(self.peer)], ["host", str(self.peer)]),
                    ("local", local_phase, None), ("host", host_phase, None))
            for index, (side, result, expected_origin) in enumerate(rows):
                with self.subTest(side=side, target=result[0]):
                    self.settings["JARVIS_LOG_DIR"] = str(self.root / ("origin-%s" % index))
                    watch = self.watch()
                    # Leave one byte free. This forces the later warning to
                    # remain behind a complete home block before restart.
                    header = "EVENT custom destination=local root="+str(self.home)+"\n"
                    filler = header + "o" * (self.module.CAP - len(header.encode()) - 2) + "\n"
                    peer = "EVENT custom\npeer traffic\n"
                    watch.append(self.module.pass_output("local", {}, [(self.home, filler.replace(" destination=local root="+str(self.home), "", 1)), (None, peer)]))
                    watch.accept_presence(side, [result])
                    warning = watch.state["spans"][-1]
                    warning_body = watch.log.read_bytes()[warning[0]:warning[1]]
                    origin = warning[2] if len(warning) == 3 else None
                    self.assertEqual(origin, (["ssh:host.example", result[0]] if side == "host" and result[0] else expected_origin), "presence origin")
                    scope = result[0] if result[0] is not None else side
                    standing = json.loads(json.dumps(watch.state["presence_failures"][watch.destination_key(side)]))
                    size = watch.log.stat().st_size
                    changed_detail = dict(result[2], detail="another extraction path")
                    watch.accept_presence(side, [(result[0], "failed", changed_detail)])
                    watch.accept_presence(side, [(result[0], "skipped", None)])
                    watch.accept([("local", self.module.pass_output("local", {}, []), None, [])])
                    self.assertEqual(watch.log.stat().st_size, size)
                    self.assertEqual(watch.state["presence_failures"][watch.destination_key(side)], standing)
                    watch.batch(0)
                    self.assertEqual(self.inbox()[-1]["text"], filler.rstrip("\n"))
                    for resumed in (watch, self.watch()):
                        data = resumed.log.read_bytes()
                        self.assertIn((warning_body, origin),
                                      [(data[span[0]:span[1]], span[2] if len(span) == 3 else None)
                                       for span in resumed.state["spans"]])
                    watch = self.watch()
                    watch.batch(1)
                    body = self.inbox()[-1]["text"]
                    if expected_origin == ["local", str(self.home)]:
                        self.assertTrue(body.startswith("EVENT presence-renew-failed"))
                    else:
                        self.assertTrue(body.startswith(peer))
                    self.assertIn("EVENT presence-renew-failed", body)
                    if result[0] is not None:
                        watch.accept_presence(side, [(str(self.root / "other-success"), "ok", None)])
                        self.assertIn(scope, watch.state["presence_failures"][watch.destination_key(side)])
                    watch.accept_presence(side, [(result[0], "ok", None)])
                    self.assertNotIn(scope, watch.state["presence_failures"][watch.destination_key(side)])

    def test_reclaim_delivered_identity(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            generation = watch.state["generation"]
            expected = []
            keys = []
            for index in range(5):
                # Identical physical layouts must not reuse a retired delivery key.
                body = "EVENT custom\ncycle-%s\n" % index
                expected.append(body.rstrip("\n"))
                self.append(watch, body)
                watch.batch(index)
                self.assertEqual(watch.log.read_bytes(), b"")
                self.assertEqual([row["text"] for row in self.inbox()], expected)
                keys.append(self.inbox()[-1]["delivery_id"])
                self.assertEqual(len(set(keys)), len(keys))
                watch = self.watch()
                self.assertEqual(watch.state["generation"], generation)
            # Cursor-only retired history is reclaimed without needing a send.
            watch.append(self.module.pass_output("ssh:alpha", {"/srv/app": {"to-lane": {"count": 19}}}, []))
            watch.batch(6)
            self.assertEqual(watch.log.read_bytes(), b"")
            self.assertEqual(self.watch().cursors["ssh:alpha"]["/srv/app"]["to-lane"]["count"], 19)
            self.assertEqual([row["text"] for row in self.inbox()], expected)

    def test_reclaim_deferred_bytes(self):
        self.settings.update(JARVIS_WAKE_SETTLE_SECS="0", JARVIS_CONTROL_HOST="alpha",
                             JARVIS_REMOTE_HOSTS="beta gamma")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            generation = watch.state["generation"]
            filler_header = "EVENT custom\nretired prefix\n"
            filler = filler_header + "x" * (self.module.CAP - len(filler_header) - 1) + "\n"
            local = "EVENT custom\nlocal deferred\n" + "l" * 32000 + "\n"
            remote = "EVENT custom\nremote deferred\n" + "r" * 32000 + "\n"
            expected_local = local.replace("\n", " destination=local root=" + str(self.peer) + "\n", 1).encode()
            expected_remote = remote.replace("\n", " destination=ssh:alpha root=/srv/same/peer\n", 1).encode()
            self.append(watch, filler)
            watch.append(self.module.pass_output("local", {str(self.peer): {"to-overseer": {"count": 7}}},
                                                [(self.peer, local)]))
            # Recover a producer footer appended before its state checkpoint.
            before = watch.path.read_bytes()
            watch.append(self.module.pass_output("ssh:alpha", {"/srv/same/peer": {"to-overseer": {"count": 11}}},
                                                [("/srv/same/peer", remote)]))
            watch.path.write_bytes(before)
            watch = self.watch()
            unreclaimed = watch.log.read_bytes()
            watch.batch(0)
            self.assertEqual(self.inbox()[-1]["text"], filler.rstrip("\n"))
            # Two deferred 32 KB blocks outweigh the delivered 60 KiB filler.
            self.assertEqual(watch.log.read_bytes(), unreclaimed, "unreclaimed log")
            expected = [(expected_local, ["local", str(self.peer)]),
                        (expected_remote, ["ssh:alpha", "/srv/same/peer"])]
            def retained(watch):
                data = watch.log.read_bytes()
                def digest(block):
                    return hashlib.sha256(block).hexdigest()
                self.assertEqual([digest(data[span[0]:span[1]]) for span in watch.state["spans"]],
                                 [digest(body) for body, _ in expected], "retained event bytes")
                self.assertEqual([span[2:] for span in watch.state["spans"]],
                                 [[origin] if origin else [] for _, origin in expected])
                return data
            retained(watch)
            # Keep the backlog nonempty across receipts and restarts. The first
            # receipt retires filler and local, more than the two 32 KB blocks
            # it retains; the second retires only remote and keeps two blocks.
            for index, reclaims in enumerate((True, False)):
                self.settings.update(JARVIS_CONTROL_HOST="beta", JARVIS_REMOTE_HOSTS="gamma" if index == 0 else "gamma alpha")
                watch = self.watch()
                self.assertEqual(watch.state["generation"], generation)
                self.assertEqual(watch.state["legacy_control_host"], "alpha")
                self.assertEqual(watch.cursors["local"][str(self.peer)]["to-overseer"]["count"], 7)
                self.assertEqual(watch.cursors["ssh:alpha"]["/srv/same/peer"]["to-overseer"]["count"], 11)
                later = ("EVENT custom\nlater-%s\n" % index + "n" * 32000 + "\n").encode()
                watch.append(self.module.pass_output("consumer", {}, [(None, later.decode())]))
                expected.append((later, None))
                watch.batch(index + 1)
                body, _ = expected.pop(0)
                self.assertEqual(self.inbox()[-1]["text"], body.decode().rstrip("\n"))
                self.assertEqual(retained(self.watch()).startswith(expected[0][0]), reclaims,
                                 "reclaimed at receipt %d" % index)
            for index, (body, _) in enumerate(expected):
                watch = self.watch()
                watch.batch(index + 4)
                self.assertEqual(self.inbox()[-1]["text"], body.decode().rstrip("\n"))
            self.assertEqual(watch.log.read_bytes(), b"")

    def test_reclaim_unfinished_input(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        expected = []
        for name, unfinished, closure in (
                ("open", b"EVENT custom\nunfinished open\n", b'cursor: {"side":"consumer","roots":{}}\n'),
                ("fragment", b"EVENT custom\nunfinished fragment", b'\ncursor: {"side":"consumer","roots":{}}\n')):
            with self.subTest(tail=name), patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                self.settings["JARVIS_LOG_DIR"] = str(self.root / name)
                watch = self.watch()
                self.append(watch, "EVENT custom\nretired before " + name + "\n")
                with watch.log.open("ab") as out:
                    out.write(unfinished)
                before = watch.log.read_bytes()
                watch.batch(0)
                self.assertEqual(watch.log.read_bytes(), before)
                watch = self.watch()
                watch.batch(1)
                self.assertEqual(watch.log.read_bytes(), before)
                with watch.log.open("ab") as out:
                    out.write(closure)
                self.watch().batch(2)
                expected.extend(["EVENT custom\nretired before " + name, unfinished.decode().rstrip("\n")])
                self.assertEqual([row["text"] for row in self.inbox()], expected)
                self.assertEqual(watch.log.read_bytes(), b"")

    def test_reclaim_crash_recovery(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        stages = (("prepared", "prepared"), ("marker", "prepared"), ("ready", "ready"),
                  ("partial", "ready"), ("suffix-sync", "ready"), ("truncate", "ready"), ("commit", None))
        for stage, recovery_phase in stages:
            with self.subTest(stage=stage), patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                self.settings["JARVIS_LOG_DIR"] = str(self.root / stage)
                watch = self.watch()
                filler_header = "EVENT custom\nretired-" + stage + "\n"
                filler = filler_header + "x" * (self.module.CAP - len(filler_header) - 1) + "\n"
                # The retained suffix fits within the retired filler, so this receipt reclaims.
                retained = ["EVENT custom\nretained-%s-%s\n" % (stage, index) + "r" * 16000 + "\n"
                            for index in range(2)]
                footer = 'cursor: {"side":"local","roots":{"/srv/local":{"to-overseer":{"count":7}}}}\n'
                watch.append(filler + "".join(retained) + footer)
                original_end = watch.log.stat().st_size
                inode = watch.log.stat().st_ino
                generation = watch.state["generation"]
                first = len(self.inbox())
                original_open, original_atomic, original_fsync = Path.open, self.module.atomic_json, os.fsync
                rewritten = False
                def saved(path, state):
                    original_atomic(path, state)
                    phase = state.get("reclaim", {}).get("phase")
                    if (stage == phase or stage == "commit" and state.get("log_base", 0)):
                        raise InterruptedError(stage)
                class InterruptedLog:
                    def __init__(self, stream):
                        self.stream = stream
                    def __enter__(self):
                        return self
                    def __exit__(self, *args):
                        return self.stream.__exit__(*args)
                    def __getattr__(self, name):
                        return getattr(self.stream, name)
                    def write(self, data):
                        nonlocal rewritten
                        if data == ("".join(retained) + footer).encode() and self.stream.tell() == 0:
                            rewritten = True
                            if stage == "partial":
                                self.stream.write(data[:-1])
                                self.stream.flush()
                                raise InterruptedError(stage)
                        result = self.stream.write(data)
                        if stage == "marker" and data == b"\x00":
                            self.stream.flush()
                            raise InterruptedError(stage)
                        return result
                    def truncate(self, size):
                        result = self.stream.truncate(size)
                        if stage == "truncate":
                            raise InterruptedError(stage)
                        return result
                def opened(path, *args, **kwargs):
                    stream = original_open(path, *args, **kwargs)
                    return InterruptedLog(stream) if path == watch.log and args and args[0] == "r+b" else stream
                def synced(fd):
                    original_fsync(fd)
                    if stage == "suffix-sync" and rewritten and os.fstat(fd).st_ino == inode:
                        raise InterruptedError(stage)
                with patch.object(Path, "open", opened), patch.object(self.module, "atomic_json", side_effect=saved), \
                        patch.object(self.module.os, "fsync", side_effect=synced):
                    with self.assertRaises(InterruptedError):
                        watch.batch(0)
                interrupted_state = json.loads(watch.path.read_text())
                self.assertIsNone(interrupted_state["pending"])
                self.assertEqual(interrupted_state.get("reclaim", {}).get("phase"), recovery_phase)
                # Appenders run after the interrupted owner releases its inode
                # lock. Post-truncate appends deliberately cross the old EOF.
                consumers = ["EVENT custom\nafter-%s-%s\n" % (stage, index) + "z" * 32000 + "\n"
                             for index in range(3 if stage in ("truncate", "commit") else 1)]
                with watch.log.open("ab") as out:
                    self.module.fcntl.flock(out, self.module.fcntl.LOCK_EX)
                    out.write(("".join(consumers) + 'cursor: {"side":"consumer","roots":{}}\n').encode())
                if stage in ("truncate", "commit"):
                    self.assertGreater(watch.log.stat().st_size, original_end)
                if stage == "partial":
                    # Undo itself may be interrupted. A second recovery must
                    # restore it again, without consuming the appended tail.
                    def restore_interrupted(path, *args, **kwargs):
                        stream = original_open(path, *args, **kwargs)
                        if path != watch.log or not args or args[0] != "r+b":
                            return stream
                        class Restore(InterruptedLog):
                            def write(self, data):
                                self.stream.write(data[:1])
                                self.stream.flush()
                                raise InterruptedError("undo")
                        return Restore(stream)
                    with patch.object(Path, "open", restore_interrupted), self.assertRaises(InterruptedError):
                        self.watch()
                recovery_events = []
                fail_sync = recovery_phase is not None
                def recovery_synced(fd):
                    if os.fstat(fd).st_ino == inode:
                        if fail_sync:
                            recovery_events.append("log-fsync-failed")
                            raise OSError(errno.EIO, "recovery log sync")
                        original_fsync(fd)
                        recovery_events.append("log-fsync")
                    else:
                        original_fsync(fd)
                def recovery_saved(path, state):
                    recovery_events.append("state-save")
                    if recovery_phase is not None:
                        self.assertEqual(recovery_events[0], "log-fsync", "log durability before recovery state")
                    original_atomic(path, state)
                with patch.object(self.module.os, "fsync", side_effect=recovery_synced), \
                        patch.object(self.module, "atomic_json", side_effect=recovery_saved):
                    if fail_sync:
                        durable_state = watch.path.read_bytes()
                        with self.assertRaises(OSError) as caught:
                            self.watch()
                        self.assertEqual(caught.exception.errno, errno.EIO)
                        self.assertEqual(recovery_events, ["log-fsync-failed"])
                        self.assertEqual(watch.path.read_bytes(), durable_state, "failed sync retains transaction")
                        recovery_events.clear()
                        fail_sync = False
                    recovered = self.watch()
                self.assertEqual(recovery_events[:2] if recovery_phase else recovery_events,
                                 ["log-fsync", "state-save"] if recovery_phase else ["state-save"])
                base = recovered.state.get("log_base", 0)
                recovered = self.watch()
                self.assertEqual(recovered.state.get("log_base", 0), base)
                self.assertNotIn("reclaim", recovered.state)
                self.assertEqual(recovered.state["generation"], generation)
                self.assertEqual(recovered.log.stat().st_ino, inode)
                data = recovered.log.read_bytes()
                self.assertEqual([data[span[0]:span[1]].decode() for span in recovered.state["spans"]],
                                 [*retained, *consumers])
                self.assertEqual(recovered.cursors,
                                 {"local": {"/srv/local": {"to-overseer": {"count": 7}}}, "consumer": {}})
                for at in range(len(consumers) + len(retained)):
                    recovered.batch(at + 1)
                self.assertEqual(recovered.log.read_bytes(), b"")
                self.assertEqual("\n".join(row["text"] for row in self.inbox()[first:]) + "\n",
                                 filler + "".join(retained) + "".join(consumers))

    def test_reclaim_preopened_appender(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            self.append(watch, "EVENT custom\nretired before appender\n")
            inode = watch.log.stat().st_ino
            body = "EVENT custom\npreopened consumer\n"
            code = '''import fcntl,sys
with open(sys.argv[1], "ab") as out:
 print("opened", flush=True)
 sys.stdin.readline()
 print("locking", flush=True)
 fcntl.flock(out, fcntl.LOCK_EX)
 out.write(sys.argv[2].encode()); out.flush()
 print("appended", flush=True)
'''
            child = subprocess.Popen([sys.executable, "-B", "-c", code, str(watch.log),
                                      body + 'cursor: {"side":"consumer","roots":{}}\n'],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     text=True, bufsize=1)
            def acknowledged(value):
                self.assertTrue(select.select([child.stdout], [], [], 30)[0], value)
                self.assertEqual(child.stdout.readline().strip(), value)
            try:
                acknowledged("opened")
                atomic = self.module.atomic_json
                def saved(path, state):
                    atomic(path, state)
                    if state.get("reclaim", {}).get("phase") == "prepared":
                        child.stdin.write("lock\n")
                        child.stdin.flush()
                        acknowledged("locking")
                with patch.object(self.module, "atomic_json", side_effect=saved):
                    watch.batch(0)
                acknowledged("appended")
                self.assertEqual(child.wait(timeout=30), 0)
            finally:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=30)
                child.stdin.close()
                child.stdout.close()
                child.stderr.close()
            self.assertEqual(watch.log.stat().st_ino, inode)
            self.watch().batch(1)
            self.watch().batch(2)
            self.assertEqual([row["text"] for row in self.inbox()],
                             ["EVENT custom\nretired before appender", body.rstrip("\n")])

    def test_reclaim_instrument_control(self):
        controls = (
            ("test_reclaim_deferred_bytes", "source.write(suffix)",
             'source.write(b"\\x00" * len(suffix))', "retained event bytes"),
            ("test_reclaim_crash_recovery", '        os.fsync(source.fileno())\n        # The undo image',
             '        # The undo image', "log durability before recovery state"))
        for method, old, replacement, assertion in controls:
            with self.subTest(method=method):
                case = Producer(methodName=method)
                case.setUp()
                try:
                    path = case.scripts / "lib/watch.py"
                    source = path.read_text()
                    self.assertEqual(source.count(old), 1)
                    mutant = source.replace(old, replacement)
                    self.assertNotEqual(source, mutant)
                    path.write_text(mutant)
                    case.module = load(path)
                    with self.assertRaisesRegex(AssertionError, assertion):
                        getattr(case, method)()
                finally:
                    case.doCleanups()

    def test_saved_selection_after_append_restart(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            self.append(watch, "EVENT mail repo=peer file=to-lane\noriginal\n")
            original_save = watch.save
            def stop_after_receipt():
                if watch.state["pending"] is None:
                    raise InterruptedError("acknowledgement barrier before commit")
                original_save()
            watch.save = stop_after_receipt
            with self.assertRaises(InterruptedError):
                watch.batch(0)
            original_id = self.inbox()[0]["id"]
            pending = json.loads(watch.path.read_text())["pending"]
            self.assertIn("original", pending["body"])
            self.mail(self.peer, "notice", "new during restart", "--to", "owner")
            new_pass = self.module.mail_pass(BASH, self.home, "local", {})
            with watch.log.open("a") as out:
                out.write(new_pass)
            staged = self.watch()
            warning = self.module.Failure("presence-hold", "OSError", 2, "warning during pending send").record
            staged.accept_presence("local", [(str(self.home), "failed", warning)])
            self.assertEqual(json.loads(staged.path.read_text())["pending"], pending)
            resumed = self.watch()
            original_run = self.module.run
            def append_during_send(args, *positional, **keywords):
                result = original_run(args, *positional, **keywords)
                if list(map(str, args[:3])) == [BASH, str(self.mail_command), "send"]:
                    with resumed.log.open("ab") as out:
                        self.module.fcntl.flock(out, self.module.fcntl.LOCK_EX)
                        out.write(b'EVENT custom\nconsumer during send\ncursor: {"side":"consumer","roots":{}}\n')
                return result
            with patch.object(self.module, "run", side_effect=append_during_send):
                resumed.batch(1)
            self.assertEqual(len(self.inbox()), 1)
            self.assertEqual(self.inbox()[0]["id"], original_id)
            resumed.batch(2)
            self.assertEqual(len(self.inbox()), 2)
            self.assertIn("new during restart", self.inbox()[1]["text"])
            self.assertNotIn("original", self.inbox()[1]["text"])
            self.assertIn("EVENT presence-renew-failed", self.inbox()[1]["text"])
            self.assertEqual(self.inbox()[1]["text"].count("consumer during send"), 1)
            self.assertEqual(resumed.log.read_bytes(), b"")

    def test_failed_send_retains_selection(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            self.append(watch, "EVENT mail repo=peer file=to-lane\nretained\n")
            self.intercept_mail('exit 1')
            watch.batch(0)
            saved = json.loads(watch.path.read_text())["pending"]
            self.assertIn("retained", saved["body"])
            before = watch.log.read_bytes()
            self.append(watch, "EVENT mail\nproducer after failure\n")
            consumer = b'EVENT custom\nconsumer after failure\ncursor: {"side":"consumer","roots":{}}\n'
            with watch.log.open("ab") as out:
                self.module.fcntl.flock(out, self.module.fcntl.LOCK_EX)
                out.write(consumer)
            watch = self.watch()
            self.assertEqual(watch.state["pending"], saved)
            self.assertTrue(watch.log.read_bytes().startswith(before))
            self.assertNotIn("log_base", watch.state)
            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            original_save = watch.save
            def stop_after_receipt():
                if watch.state["pending"] is None:
                    raise InterruptedError("receipt before commit")
                original_save()
            watch.save = stop_after_receipt
            with self.assertRaises(InterruptedError):
                watch.batch(1)
            landed = self.inbox()
            watch = self.watch()
            self.assertEqual(watch.state["pending"], saved)
            watch.batch(2)
            self.assertEqual(self.inbox(), landed)
            self.assertEqual(landed[0]["delivery_id"], saved["key"])
            self.assertEqual(landed[0]["text"], saved["body"].rstrip("\n"))
            watch = self.watch()
            watch.batch(3)
            self.assertEqual([row["text"] for row in self.inbox()],
                             [saved["body"].rstrip("\n"),
                              "EVENT mail\nproducer after failure\nEVENT custom\nconsumer after failure"])
            self.assertEqual(watch.log.read_bytes(), b"")

    def test_failed_send_retry_by_cause(self):
        # A satellite home driven one second per pass, as the loop does. Only
        # an unread mailbox waits; every other failure retries next pass.
        runtime = REPO / "skills/orch/scripts/orch-runtime"
        controller = lambda record: self.assertEqual(
            self.command([runtime, "state", "set", "--fleet", "/controller", record]).returncode, 0)
        # Each row: the failure, the passes driven, the attempt period, the
        # journal line's start, and what lets the next attempt deliver.
        rows = (("overseer-absent", 200, 60, "lane-mail: overseer-absent=",
                 lambda: controller(json.dumps({"pane": "%1", "server": str(os.getpid())}))),
                ("exit", 3, 1, "child exit=1", lambda: None))
        for name, passes, period, cause, recover in rows:
            with self.subTest(row=name):
                self.home = self.project("satellite-" + name)
                self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home", JARVIS_WAKE_SETTLE_SECS="0",
                                     JARVIS_LOG_DIR=str(self.root / ("log-" + name)))
                attempts = self.root / ("attempts-" + name)
                refuse = "exit 1" if name == "exit" else ":"
                self.intercept_mail('[ "$1" = send ] && { echo send >> ' + shlex.quote(str(attempts)) + '; ' +
                                    refuse + '; }')
                if name == "overseer-absent":
                    controller("null")
                sent = lambda: len(attempts.read_text().splitlines()) if attempts.exists() else 0
                errors = io.StringIO()
                with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                        contextlib.redirect_stderr(errors):
                    watch = self.watch()
                    self.append(watch, "EVENT mail repo=peer file=to-lane\nwaiting for a session\n")
                    times = []
                    for now in range(passes):
                        before = sent()
                        watch.batch(now)
                        times.extend([now] * (sent() - before))
                    saved = watch.state["pending"]
                    self.assertEqual(self.inbox(), [])
                    recover()
                    self.intercept_mail(':')
                    for now in range(passes, passes + period + 1):
                        watch.batch(now)
                        if self.inbox():
                            break
                self.assertEqual(times, list(range(0, passes, period)))
                # The journal's keyed line, read by Jarvis on the satellite.
                lines = [line for line in errors.getvalue().splitlines() if line.startswith("watch-loop: send=")]
                self.assertEqual(len(lines), 1, lines)
                self.assertTrue(lines[0].startswith("watch-loop: send=pending " + cause), lines)
                self.assertEqual([(row["delivery_id"], row["text"]) for row in self.inbox()],
                                 [(saved["key"], saved["body"].rstrip("\n"))])
                self.assertIsNone(watch.state["pending"])

    def test_report_deadline_restart_and_receipt(self, scenario=None):
        base = int(time.time())
        utc = lambda moment: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(moment))
        self.home.joinpath("kendex.settings.toml").write_text(
            '[env]\nORCH_REPORT_EVERY_MINUTES="60"\nORCH_REPORT_QUIET_HOURS=""\n'
            'ORCH_REPORT_EVERY_ISSUES="1"\nORCH_CONNECTED_REPOS="owner/repo"\n')
        github_calls = self.root / "github.calls"
        self.executable("gh", '#!/bin/sh\nprintf "%s\\n" "$*" >> ' +
                        shlex.quote(str(github_calls)) + '\nexit 71\n')
        with patch.dict(os.environ, self.env | {"JARVIS_BASH": BASH}, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            session = load(self.scripts / "lib/session.py").Session(self.home)
            session.path.parent.mkdir(parents=True)
            watch = self.watch()
            watch.next_presence["local"] = 1000000
            pending = Future()
            # A queued acknowledgement proves the report read completed;
            # planted session starts, half an hour and an hour and a half
            # old, rather than sleeps, cross the deadline.
            with ThreadPoolExecutor(max_workers=1) as passes:
                for now, start in ((0, base - 1800), (30, base - 5400)):
                    session.write(dict(v=2, home=str(self.home), harness="claude", account=str(self.root),
                                       state="running", reason="existing", report_started_at=start))
                    watch._poll(passes, pending, now)
                    passes.submit(lambda: None).result(timeout=30)
                    watch._poll(passes, pending, now)
                    watch.batch(now + 15)
                    if now == 0:
                        self.assertEqual(self.inbox(), [])
            due = "EVENT report-due reason=minutes since=" + utc(base - 5400) + "\n"
            self.assertEqual([row["text"] for row in self.inbox()], [due.rstrip("\n")])
            if scenario == "deadline":
                return
            plain = self.command([BASH, self.scripts / "jarvis-session", "report-due", "--home", self.home])
            self.assertEqual((plain.returncode, "EVENT " + plain.stdout), (0, due), plain.stderr)
            with patch.dict(os.environ, ORCH_REPORT="off"):
                self.assertIsNone(watch.report())
            for minutes in ("0", ""):
                with self.subTest(minutes=minutes), patch.dict(os.environ, ORCH_REPORT_EVERY_MINUTES=minutes):
                    self.assertIsNone(watch.report())
            successor = self.module.Watch(self.home, BASH, self.settings | {"ORCH_REPORT_EVERY_MINUTES": "60"})
            for offset, minutes in ((0, "60"), (3600, "0"), (3600, "60"), (3600, "60")):
                self.clock(offset)
                successor.settings["ORCH_REPORT_EVERY_MINUTES"] = minutes
                successor.accept_report(successor.report())
            self.bin.joinpath("date").unlink()
            successor.batch(60)
            successor.batch(75)
            self.assertEqual([row["text"] for row in self.inbox()], [due.rstrip("\n")] * 2)
            path = self.command(["sh", "-c", '"$0" state progress-report-path | jq -er .result.path', REPO / "skills/orch/scripts/orch-runtime"])
            self.assertEqual(path.returncode, 0, path.stderr)
            report = Path(path.stdout.strip())
            report.write_text("checkpoint readings\n")
            os.utime(report, (base - 1800, base - 1800))
            summary = self.root / "summary"
            summary.write_text("checkpoint\n")
            self.intercept_mail("exit 1")
            sent = self.command([BASH, self.mail_command, "notice", "--item", "overseer", "--to", "owner",
                                 "--attach", report, "--file", summary])
            self.assertNotEqual(sent.returncode, 0)
            self.assertEqual(successor.report(), due)
            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            self.mail(self.home, "notice", "checkpoint", "--to", "owner", "--attach", str(report))
            self.assertIsNone(self.watch().report())
            os.utime(report, (base - 3700, base - 3700))
            self.assertEqual(self.watch().report(),
                             "EVENT report-due reason=minutes since=" + utc(base - 3700) + "\n")
            self.assertFalse(github_calls.exists(), "stateless report polling reached GitHub")

    def test_slow_acquisition_does_not_extend_settle(self):
        ready, release = self.root / "ready", self.root / "release"
        os.mkfifo(ready)
        os.mkfifo(release)
        self.env.update(ACQUIRE_READY=str(ready), ACQUIRE_RELEASE=str(release))
        self.executable("kendex", '#!/bin/sh\nprintf ready > "$ACQUIRE_READY"\nread -r ack < "$ACQUIRE_RELEASE"\n' + KENDEX.split("\n", 1)[1])
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.next_presence["local"] = 1000000
            self.append(watch, "EVENT mail repo=peer file=to-lane\nready before slow read\n")
            read_fd = os.open(ready, os.O_RDONLY | os.O_NONBLOCK)
            try:
                with ThreadPoolExecutor(max_workers=1) as passes:
                    pending = passes.submit(watch.acquire, 0)
                    try:
                        self.assertTrue(select.select([read_fd], [], [], 30)[0], "acquisition did not acknowledge start")
                        self.assertEqual(os.read(read_fd, 5), b"ready")
                        pending = watch._poll(passes, pending, 0)
                        self.assertEqual(self.inbox(), [])
                        pending = watch._poll(passes, pending, 15)
                        self.assertFalse(pending.done())
                        self.assertIn("ready before slow read", self.inbox()[0]["text"])
                    finally:
                        with release.open("w") as out:
                            out.write("ack\n")
                    pending.result(timeout=30)
            finally:
                os.close(read_fd)

    def test_relay_transitions_and_restart(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        # States and reconnect fields are the public main.py HELP/status
        # contract. Only Slack decides whether a reconnect is sustained.
        rows = (
            ("ok connection=reconnecting", []),
            ("failing connection=reconnecting", ["relay-down"]),
            ("failing connection=reconnecting", []),
            ("stale connection=disconnected", []),
            ("never fix=start", []),
            (None, ["relay-unavailable"]),
            (None, []),
            ("ok connection=connected", ["relay-up"]),
            ("ok connection=reconnecting", []),
            ("failing cause=binding-missing", ["relay-down"]),
            ("unrecognized", ["relay-unavailable"]),
            ("ok connection=connected", ["relay-up"]),
        )
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            expected = []
            for at, (reading, emitted) in enumerate(rows):
                with self.subTest(reading=reading, at=at):
                    public = "slack: slack-relay=" + str(self.home) + " state=" + (reading or "") + "\n"
                    self.slack_command.write_text('#!/bin/sh\n' +
                        ("echo unavailable >&2\nexit 2\n" if reading is None else
                         "printf %s " + shlex.quote(public) + "\n"))
                    before = watch.path.read_bytes()
                    watch.accept_relay(watch.relay_status())
                    if at == 1:
                        # Crash after durable event/footer append, before the
                        # batch checkpoint: the successor must recover it once.
                        watch.path.write_bytes(before)
                    watch = self.watch()
                    watch.batch(at)
                    expected.extend(emitted)
                    bodies = [row["text"] for row in self.inbox()]
                    headers = [line.split()[1] for body in bodies for line in body.splitlines()]
                    self.assertEqual(headers, expected)
                    self.assertTrue(all(" home=" + str(self.home) + " " in body for body in bodies))
            self.assertEqual(watch.cursors["relay"], {"state": "ok"})
            # The real supported CLI reports an unbound home explicitly.
            shutil.copyfile(REPO / "skills/slack/scripts/slack", self.slack_command)
            reading = watch.relay_status()
            self.assertNotIsInstance(reading, self.module.Failure)
            self.assertEqual(reading[0], "failing")
            self.assertIn("cause=binding-missing", reading[1])

    def test_quiet_reads_keep_the_messages_and_start_on_a_change_or_a_time(self):
        # Slack's status command, orch's report-due line and another
        # computer's mail pass answer from planted state, so each row says what
        # changed, what the watch tells and whether it asks for a report. The
        # inputs of the report question are the real runtime's own.
        base = 1800000000
        side = "ssh:fixture"
        calls, clock, due = (self.root / name for name in ("reads", "clock", "due"))
        broken, older, link = (self.root / name for name in ("broken", "older", "link"))
        status, report = self.home / "tmp/slack/status.json", self.home / "tmp/progress-reports/01-15-09-07.md"
        q = lambda path: shlex.quote(str(path))
        status.parent.mkdir(parents=True)
        self.slack_command.write_text('#!/bin/sh\necho relay >> ' + q(calls) +
                                      '\nprintf "slack: slack-relay=%s state=%s\\n" "$4" "$(cat ' + q(status) + ')"\n')
        self.executable("ssh", '#!/bin/sh\ncat > /dev/null\necho host >> ' + q(calls) + '\n[ -e ' + q(link) + ' ] || exit 255\n'
                        'echo "[{}, [], false, {}]"\n')
        orch = REPO / "skills/orch"
        self.packages.joinpath("orch").unlink()
        self.packages.joinpath("orch/scripts").mkdir(parents=True)
        for part in ("runtime", "scripts/lib"):
            self.packages.joinpath("orch", part).symlink_to(orch / part, target_is_directory=True)
        question = self.packages / "orch/scripts/orch-runtime"
        real = q(orch / "scripts/orch-runtime")
        asked = ('#!/bin/sh\n[ "$1 $2" = "report due" ] || exec ' + real + ' "$@"\n[ ! -e ' + q(broken) + ' ] || exit 1\n'
                 'reply="$(' + real + ' "$@")" || exit\nfields=line,inputs,next\n[ ! -e ' + q(older) + ' ] || fields=line\n'
                 'printf "%s\\n" "$reply" | jq -c --argjson now "$(cat ' + q(clock) + ')" --argjson due "$(cat ' + q(due) + ')" '
                 '".result += (if \\$now >= \\$due then {line: (\\"report-due reason=minutes since=\\" + (\\$due | tostring)), next: null}'
                 ' else {line: null, next: \\$due} end) | .result |= {$fields}"\n')
        self.executable("date", '#!/bin/sh\n[ "$*" = +%s ] || exec ' + q(shutil.which("date")) + ' "$@"\ncat ' + q(clock) + '\n')
        self.registry.write_text(listing(self.home))
        settings = self.home / "kendex.settings.toml"
        settings.write_text('[env]\nORCH_REPORT_EVERY_MINUTES="60"\n')
        self.settings.update(ORCH_REPORT_EVERY_MINUTES="60", JARVIS_WAKE_SETTLE_SECS="86400", JARVIS_REMOTE_HOSTS="fixture")

        class Inline:
            def submit(self, work, *args, **kwargs):
                if work.__name__ == "report":
                    with calls.open("a") as out:
                        out.write("report\n")
                done = Future()
                done.set_result(work(*args, **kwargs))
                return done

        def do(*steps):
            return lambda: [step() for step in steps]

        def restart():
            self.watching = self.watch()
            self.watching.next_wall = float("inf")
            self.watching.next_presence = {"local": float("inf"), side: float("inf")}

        def answering():
            question.write_text(asked)
            question.chmod(0o755)

        def save():
            report.parent.mkdir()
            report.write_text("checkpoint\n")
            os.utime(report, (base + 4040, base + 4040))

        def send():
            self.mail(self.home, "notice", "checkpoint", "--to", "owner", "--attach", report)
            due.write_text(str(base + 4040 + 3600))

        def no_number():
            settings.write_text(settings.read_text().replace('"60"', '"1h"'))
            self.watching.settings["ORCH_REPORT_EVERY_MINUTES"] = "1h"

        relay = lambda state: lambda: status.write_text(state)
        due_at = lambda second: lambda: due.write_text(str(base + second))
        same = lambda: settings.write_text(settings.read_text())
        private = lambda: settings.write_text(settings.read_text() + 'KENDEX_ENV_FILE="owner.env"\n')
        nothing, lost, fails = do(), "root-unreachable repo=" + side, "root-unreachable repo=home"
        rows = (
            ("start with a relay down", 0, do(relay("failing"), link.touch), ["relay-down"], True),
            ("inputs first known", 30, nothing, [], True),
            ("quiet", 60, nothing, [], False),
            ("repeated change", 90, do(relay("failing"), same), [], True),
            ("relay back", 120, relay("ok"), ["relay-up"], False),
            ("lost connection", 180, do(relay("stale"), link.unlink), ["relay-down", lost], False),
            ("still lost", 210, nothing, [], False),
            ("connection back", 240, do(relay("ok"), link.touch), ["relay-up"], False),
            ("missed change", 300, due_at(290), ["report-due"], True),
            ("restart", 360, do(restart, due_at(400)), [], True),
            ("inputs known after it", 390, nothing, [], True),
            ("due time, no change", 420, nothing, ["report-due"], True),
            ("standing due", 450, nothing, [], False),
            ("settings name another private file", 480, private, [], True),
            ("its state first known", 510, nothing, [], True),
            ("quiet again", 540, nothing, [], False),
            ("private settings change", 570, lambda: (self.home / "owner.env").write_text("ORCH_REPORT=on\n"), [], True),
            ("full read", 600, nothing, [], True),
            ("program file missing", 630, question.unlink, [fails], True),
            ("still missing", 660, nothing, [], True),
            ("program file back", 690, answering, [], True),
            ("quiet after it", 720, nothing, [], False),
            ("program breaks, nothing changed or due", 4000, broken.touch, [fails], True),
            ("standing due a period on", 4030, broken.unlink, ["report-due"], True),
            ("report saved", 4060, save, [], True),
            ("its file first known", 4090, nothing, [], True),
            ("saved, not sent", 4120, nothing, [], False),
            ("receipt alone, in the same window", 4150, send, [], True),
            ("quiet after the receipt", 4180, nothing, [], False),
            ("full read before the next", 7620, nothing, [], True),
            ("program broken when a report falls due", 7650, broken.touch, [fails], True),
            ("older runtime names no inputs", 7680, do(broken.unlink, older.touch), ["report-due"], True),
            ("asked on each pass", 7710, nothing, [], True),
            ("newer runtime", 7740, older.unlink, [], True),
            ("its inputs first known", 7770, nothing, [], True),
            ("full read after it", 7800, nothing, [], True),
            ("quiet with a newer runtime", 7830, nothing, [], False),
            ("minutes that are no number", 7860, no_number, [fails], True),
            ("still no number", 7890, nothing, [], True),
        )
        due_at(400)()
        answering()
        with patch.dict(os.environ, self.env | {"JARVIS_BASH": BASH}, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            session = load(self.scripts / "lib/session.py").Session(self.home)
            session.path.parent.mkdir(parents=True)
            session.write(dict(v=2, home=str(self.home), harness="claude", account=str(self.root), state="running",
                               reason="existing", report_started_at=base + 400 - 3600))
            restart()
            told, started = [], []
            for name, second, change, _, _ in rows:
                change()
                clock.write_text(str(base + second))
                calls.write_text("")
                log = self.watching.log
                before = log.stat().st_size if log.exists() else 0
                pending = Future()
                pending.set_result([])
                with patch.object(self.module.time, "monotonic", return_value=second):
                    for _ in range(2):
                        pending = self.watching._poll(Inline(), pending, base + second)
                told.append((name, re.findall(r"^EVENT (root-unreachable repo=\S+|\S+)", log.read_bytes()[before:].decode(), re.M)))
                started.append((name, sorted(calls.read_text().split())))
        self.maxDiff = None
        self.assertEqual(told, [(name, events) for name, _, _, events, _ in rows])
        self.assertEqual(started, [(name, ["host", "relay"] + ["report"] * asks) for name, _, _, _, asks in rows])

    def test_due_report_is_told_while_a_runtime_build_is_held(self):
        # A package refresh moved the runtime's key and its build has not
        # ended. An installed older build answers the question, and no command
        # of the pass waits for the new one.
        cache, asked, release = (self.root / name for name in ("cache", "asked", "release"))
        (cache / "bin").mkdir(parents=True)
        for built in Path(AGENT_RUNTIME_CACHE, "bin").iterdir():
            (cache / "bin" / built.name).symlink_to(built)
        for name in ("orch", "agent-runtime"):
            self.packages.joinpath(name).unlink()
            for part in ("scripts", "runtime"):
                shutil.copytree(REPO / "skills" / name / part, self.packages / name / part, ignore=shutil.ignore_patterns("target"))
        with self.packages.joinpath("orch/runtime/src/main.rs").open("a") as source:
            source.write("// A later release.\n")
        self.packages.joinpath("agent-runtime/scripts/setup").write_text('#!/bin/sh\ntouch ' + shlex.quote(str(asked)) + '\n')
        self.packages.joinpath("orch/scripts/setup").write_text(
            '#!/bin/sh\nwhile [ ! -e ' + shlex.quote(str(release)) + ' ]; do sleep 0.1; done\nexit 1\n')
        for name in ("cargo", "gh"):
            self.executable(name, "#!/bin/sh\nexit 1\n")
        self.home.joinpath("kendex.settings.toml").write_text(
            '[env]\nORCH_REPORT_EVERY_MINUTES="60"\nORCH_REPORT_QUIET_HOURS=""\n')
        start = int(time.time()) - 5400
        with patch.dict(os.environ, self.env | {"JARVIS_BASH": BASH, "AGENT_RUNTIME_CACHE": str(cache)}, clear=True), \
                ThreadPoolExecutor(max_workers=1) as passes:
            session = load(self.scripts / "lib/session.py").Session(self.home)
            session.path.parent.mkdir(parents=True)
            session.write(dict(v=2, home=str(self.home), harness="claude", account=str(self.root), state="running",
                               reason="existing", report_started_at=start))
            told = passes.submit(self.watch().report)
            try:
                self.assertEqual(told.result(timeout=30), "EVENT report-due reason=minutes since="
                                 + time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(start)) + "\n")
            finally:
                release.touch()
        self.assertTrue(asked.exists(), "the runtime's key was already built")
        self.assertFalse((self.home / "tmp/progress-reports").exists(), "the question created the report folder")

    def test_relay_wait_keeps_mail_acquisition_and_pending_delivery(self):
        import threading
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        self.mail(self.peer, "notice", "healthy acquisition during relay wait", "--to", "owner")
        self.slack_command.write_text('#!/bin/sh\nprintf "slack: slack-relay=%s state=stale\\n" "$4"\n')
        ready, release = threading.Event(), threading.Event()
        original = self.module.run
        calls = []
        def transport(args, *positional, **keywords):
            if len(args) > 1 and Path(args[1]) == self.slack_command:
                calls.append(list(map(str, args)))
                ready.set()
                if not release.wait(30):
                    raise AssertionError("relay status barrier not released")
            return original(args, *positional, **keywords)
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                patch.object(self.module, "run", side_effect=transport), ThreadPoolExecutor(max_workers=4) as passes:
            watch = self.watch()
            watch.next_report = watch.next_presence["local"] = 10 ** 9
            self.append(watch, "EVENT mail repo=peer file=to-lane\npending before relay wait\n")
            self.intercept_mail("exit 1")
            watch.batch(0)
            saved = dict(watch.state["pending"])
            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
            pending = passes.submit(watch.acquire, 0)
            try:
                pending = watch._poll(passes, pending, 1)
                self.assertTrue(ready.wait(30))
                pending.result(timeout=30)
                pending = watch._poll(passes, pending, 2)
                watch.batch(2)
                delivered = self.inbox()
                self.assertEqual(delivered[0]["delivery_id"], saved["key"])
                self.assertEqual(delivered[0]["text"], saved["body"].rstrip("\n"))
                self.assertIn("healthy acquisition during relay wait", "\n".join(row["text"] for row in delivered))
                self.assertFalse(watch.relay_pending.done())
                self.assertEqual(calls, [[BASH, str(self.slack_command), "listen", "--status", "--root", str(self.home)]])
            finally:
                release.set()
            watch.relay_pending.result(timeout=30)
            watch._poll(passes, pending, 3)
            self.assertIn("EVENT relay-down ", self.inbox()[-1]["text"])

    def test_settings_precedence_and_transport(self):
        # Root discovery must stop inside this fixture even when TMPDIR is
        # inside the checkout running the suite.
        for words in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
            result = self.command(["git", "-C", self.root, *words])
            self.assertEqual(result.returncode, 0, result.stderr)
        shared = self.home / "kendex.settings.toml"
        private = self.home / ".env.local"
        values = {"JARVIS_CONTROL_HOST": "host", "JARVIS_LOG_DIR": str(self.root / "logs"), "JARVIS_WAKE_SETTLE_SECS": "7", "JARVIS_REPO_ALIASES": "{}",
                  "COMMUNICATION_TECHNICAL": "on", "JARVIS_STYLE": "fun"}
        # The presentation choices take only listed values, so their private
        # layer holds a listed value different from the shared one.
        overrides = {**dict.fromkeys(values, "private"), "COMMUNICATION_TECHNICAL": "off", "JARVIS_STYLE": "friendly"}
        shared.write_text("[env]\n" + "".join('%s = "%s"\n' % pair for pair in values.items()))
        with patch.dict(os.environ, self.env, clear=True):
            self.assertEqual({key: self.module.config(BASH, self.home)[key] for key in values}, values)
            private.write_text("".join('%s=%s\n' % pair for pair in overrides.items()))
            self.assertEqual({key: self.module.config(BASH, self.home)[key] for key in values}, overrides)
            with patch.dict(os.environ, values):
                self.assertEqual({key: self.module.config(BASH, self.home)[key] for key in values}, values)
        private.unlink()
        shared.unlink()
        example = (REPO / "skills/jarvis/kendex.settings.toml.example").read_text()
        declared = set(re.findall(r'^(JARVIS_[A-Z_]+)\s*=', example, re.M))
        # The shell readers expand their variables. The watch and config
        # use quoted keys.
        consumed = set(re.findall(r'["\'](JARVIS_[A-Z_]+)["\']', (SCRIPTS / "lib/watch.py").read_text()))
        for reader in ("lib/session-backend.sh", "progress-log"):
            consumed |= set(re.findall(r'\$\{(JARVIS_[A-Z_]+)', (SCRIPTS / reader).read_text()))
        consumed |= set(re.findall(r'"(JARVIS_[A-Z_]+)"', (SCRIPTS / "lib/jarvis-env.sh").read_text()))
        self.assertEqual(declared, consumed)
        shipped = dict(re.findall(r'^(JARVIS_[A-Z_]+) = "([^"]*)"', example, re.M))
        with patch.dict(os.environ, self.env, clear=True):
            defaults = self.module.config(BASH, self.home)
            self.assertEqual(defaults["JARVIS_CONTROL_HOST"], "")
            self.assertEqual(defaults["JARVIS_WAKE_SETTLE_SECS"], "15")
            self.assertEqual(defaults["JARVIS_VOICE_REMIND_SECS"], "0")
            self.assertEqual(defaults["COMMUNICATION_TECHNICAL"], "off")
            self.assertEqual((defaults["JARVIS_STYLE"], shipped["JARVIS_STYLE"]), ("concise", "concise"))
            with patch.dict(os.environ, COMMUNICATION_TECHNICAL="yes", JARVIS_STYLE="loud"):
                unlisted = self.module.config(BASH, self.home)
            self.assertEqual((unlisted["COMMUNICATION_TECHNICAL"], unlisted["JARVIS_STYLE"]), ("off", "concise"))
            self.assertEqual(defaults["JARVIS_LOG_DIR"], str(self.root / ".local/state/jarvis"))
            with patch.dict(os.environ, XDG_STATE_HOME=str(self.root / "xdg")):
                self.assertEqual(self.module.config(BASH, self.home)["JARVIS_LOG_DIR"], str(self.root / "xdg/jarvis"))
            self.assertEqual(self.module.home_root(self.root), self.root)
            inside = self.home / "nested"
            inside.mkdir()
            self.assertEqual(self.module.home_root(inside), self.home)
        self.executable("ssh", '#!/bin/sh\nwhile [ "$1" = -o ]; do shift 2; done\n'
                        'printf "%s\\n" "$1" >> "$SSH_LOG"\ncd "$REMOTE_ROOT" || exit\nexec '+BASH+' -s\n')
        self.env.update(SSH_LOG=str(self.root / "ssh.log"), REMOTE_ROOT=str(self.peer))
        self.mail(self.peer, "notice", "remote owner", "--to", "owner")
        shutil.rmtree(self.peer / ".agents")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.tick(0, self.acquire_all(watch, 0))
            self.assertFalse((self.root / "ssh.log").exists())
            self.settings["JARVIS_CONTROL_HOST"] = "host.example"
            watch = self.watch()
            watch.tick(1, self.acquire_all(watch, 1))
            self.assertEqual((self.root / "ssh.log").read_text().splitlines(), ["host.example"])
            self.assertIn("remote owner", watch.log.read_text())
            self.assertIn("ssh:host.example", watch.cursors)
            self.assertNotIn("cause", watch.cursors["ssh:host.example"][str(self.peer)])
            self.assertGreater(watch.cursors["ssh:host.example"][str(self.peer)]["to-overseer"]["count"], 0)
            self.executable("ssh", '#!/bin/sh\necho "Traceback /jarvis-pass-$$/watch.py" >&2\nexit 1\n')
            watch.accept(self.acquire_all(watch, 2))
            size = watch.log.stat().st_size
            first = watch.state["ssh:host.example_failure"]
            watch.accept(self.acquire_all(watch, 3))
            self.assertEqual(watch.state["ssh:host.example_failure"], first)
            self.assertEqual(watch.log.stat().st_size, size)

    def test_presentation_controls(self):
        rows = (("technical", "COMMUNICATION_TECHNICAL=off", "COMMUNICATION_TECHNICAL=on"),
                ("style", "JARVIS_STYLE=concise", "JARVIS_STYLE=fun"),
                ("aliases", 'export JARVIS_REPO_ALIASES="${JARVIS_REPO_ALIASES:-}"', 'export JARVIS_REPO_ALIASES=""'))
        for name, old, new in rows:
            with self.subTest(control=name):
                case = Producer(methodName="test_settings_precedence_and_transport")
                case.setUp()
                try:
                    source = case.scripts / "lib/jarvis-env.sh"
                    before = source.read_bytes()
                    self.assertFalse(source.is_symlink())
                    self.assertEqual(before.count(old.encode()), 1)
                    source.write_bytes(before.replace(old.encode(), new.encode()))
                    try:
                        with self.assertRaises(AssertionError):
                            case.test_settings_precedence_and_transport()
                    finally:
                        source.write_bytes(before)
                    self.assertEqual(source.read_bytes(), before)
                finally:
                    case.doCleanups()

    def test_hold_paths_and_failed_renewal_reset(self, scenario=None):
        # The loop runs in its home and each settings reader in the root it
        # reads, so a module planted in either checkout must never start.
        marker = self.root / "executed-presence-checkout"
        for root in (self.home, self.peer):
            root.joinpath("json.py").write_text("from pathlib import Path\nPath(" + repr(str(marker)) +
                                                ").touch()\nraise SystemExit(91)\n")
        with patch.dict(os.environ, self.env, clear=True), contextlib.chdir(self.home):
            settings = self.home / "kendex.settings.toml"
            settings.write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "planted-hold"\n')
            self.assertEqual(self.module.presence_roots(lambda: True),
                             [(str(root), "ok", None) for root in (self.home, self.peer)])
            self.assertTrue((self.home / "planted-hold").is_file())
            self.assertFalse(marker.exists())
            if scenario == "isolated interpreter":
                return
            cases = ((str(self.root / "absolute"), self.root / "absolute"),
                     ("~/user-hold", self.root / "user-hold"), ("relative", self.home / "relative"))
            for value, expected in cases:
                with self.subTest(value=value):
                    settings.write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "'+value+'"\n')
                    self.module.hold(self.home, lambda: True)
                    self.assertTrue(expected.is_file())
            for declarations, expected in (
                ('SLACK_MASTER_FILE = "old"', self.home / "old"),
                ('SLACK_MASTER_FILE = "old"\nSLACK_JARVIS_SESSION_FILE = "new"', self.home / "new"),
                ('SLACK_MASTER_FILE = "unused"\nSLACK_JARVIS_SESSION_FILE = ""', None)):
                settings.write_text('[env]\n'+declarations+'\n')
                self.module.hold(self.home, lambda: True)
                if expected is not None:
                    self.assertTrue(expected.is_file())
            self.assertFalse((self.home / "unused").exists())
            self.assertFalse((self.peer / ".agents/skills/slack").exists())
            self.assertEqual(self.module.hold(self.peer, lambda: True), "ok")
            peer_settings = self.peer / "kendex.settings.toml"
            peer_settings.write_text('[env]\nSLACK_MASTER_FILE = "peer-hold"\n')
            self.assertEqual(self.module.hold(self.peer, lambda: True), "ok")
            self.assertTrue((self.peer / "peer-hold").exists())
            self.assertFalse((self.peer / "new").exists())
            # The original caller override applies to every target independently.
            with patch.dict(os.environ, SLACK_JARVIS_SESSION_FILE="caller-hold"):
                for root in (self.home, self.peer):
                    self.assertEqual(self.module.hold(root, lambda: True), "ok")
                    self.assertTrue((root / "caller-hold").exists())
            # No initial permission means no discovery or settings attempt.
            with patch.object(self.module, "checked", side_effect=AssertionError("external work without permission")):
                self.assertEqual(self.module.presence_roots(lambda: False), [(None, "skipped", None)])
            # End after the unchanged reader acknowledges its blocking load.
            ready, release = self.root / "settings-ready", self.root / "settings-release"
            os.mkfifo(ready)
            os.mkfifo(release)
            private = self.home / ".env.local"
            # The private file is data, so bash's own startup file blocks the load.
            blocker = self.root / "settings-blocker.sh"
            blocker.write_text('printf ready > '+shlex.quote(str(ready))+'\nread -r ack < '+shlex.quote(str(release))+'\n')
            for invalid in (False, True):
                private.write_text('export SLACK_JARVIS_SESSION_FILE=late-hold\n'+
                    ('export SLACK_JARVIS_SESSION_MAX_AGE=bad\n' if invalid else ''))
                permission = [True]
                read_fd = os.open(ready, os.O_RDONLY | os.O_NONBLOCK)
                release_fd = os.open(release, os.O_RDWR | os.O_NONBLOCK)
                try:
                    with ThreadPoolExecutor(max_workers=1) as work, patch.dict(os.environ, BASH_ENV=str(blocker)):
                        pending = work.submit(self.module.presence_roots, lambda: permission[0])
                        try:
                            self.assertTrue(select.select([read_fd], [], [], 30)[0])
                            self.assertEqual(os.read(read_fd, 5), b"ready")
                            permission[0] = False
                        finally:
                            os.write(release_fd, b"ack\n")
                        results = pending.result(timeout=30)
                        self.assertEqual(results, [(str(root), "skipped", None) for root in (self.home, self.peer)])
                finally:
                    os.close(read_fd)
                    os.close(release_fd)
                self.assertFalse((self.home / "late-hold").exists())
            private.unlink()
            settings.write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "missing/hold"\n')
            watch = self.watch()
            for expected_count in (1, 0):
                before = watch.log.read_text().count("EVENT presence-renew-failed") if watch.log.exists() else 0
                watch.accept_presence("local", self.module.presence_roots(lambda: True))
                self.assertEqual(watch.log.read_text().count("EVENT presence-renew-failed")-before, expected_count)
            self.home.joinpath("missing").mkdir()
            watch.accept_presence("local", self.module.presence_roots(lambda: True))
            self.assertNotIn(str(self.home), watch.state["presence_failures"]["local"])
            self.home.joinpath("missing/hold").unlink()
            self.home.joinpath("missing").rmdir()
            watch.accept_presence("local", self.module.presence_roots(lambda: True))
            self.assertEqual(watch.log.read_text().count("EVENT presence-renew-failed"), 2)

    def test_probe_failure_denies_presence_and_keeps_delivery(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        self.home.joinpath("kendex.settings.toml").write_text('[env]\nSLACK_JARVIS_SESSION_FILE = "hold"\n')
        original = self.module.run
        for error in (subprocess.TimeoutExpired("native-probe", 60), OSError("native-probe-unavailable")):
            def external(args, *positional, **keywords):
                if "live" in list(map(str, args)):
                    raise error
                return original(args, *positional, **keywords)
            with self.subTest(error=type(error).__name__), patch.dict(os.environ, self.env, clear=True), \
                    patch.object(self.module, "run", side_effect=external), contextlib.redirect_stdout(io.StringIO()):
                watch = self.watch()
                self.assertFalse(watch.live(0))
                results = watch.presence("local")
                self.assertEqual(results, [(None, "skipped", None)])
                watch.accept_presence("local", results)
                self.assertFalse(self.home.joinpath("hold").exists())
                self.append(watch, "EVENT mail repo=peer file=to-lane\ndelivery after "+type(error).__name__+"\n")
                watch.tick(0, self.acquire_all(watch, 0))
                self.assertIn("delivery after "+type(error).__name__, self.inbox()[-1]["text"])

    def test_a_refused_status_read_denies_presence_without_a_report(self):
        # The wall check reports the runtime's refusal of the status read;
        # presence renews nothing for it and reports nothing, as before.
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            self.controller("s1", "/accounts/a", {"event": "Stop"}, setup=False)
            self.assertEqual(self.watch().presence("local"), [(None, "skipped", None)])

    @unittest.skipUnless(os.uname()[::4] == ("Linux", "x86_64"), "the wrapper's fetch calls gh on Linux x86_64 alone")
    def test_a_refused_status_read_leaves_no_writer_at_cleanup(self):
        # This gh starts gh's telemetry writer on every call the wrapper's
        # fetch makes: detached, it writes into HOME for as long as HOME stands.
        writer = ("import os, sys, time\nend = time.monotonic() + 10\n"
                  "while time.monotonic() < end and os.path.isdir(sys.argv[1]):\n"
                  "    open(os.path.join(sys.argv[1], 'sent-%d' % time.monotonic_ns()), 'w').close()\n"
                  "    time.sleep(0.001)\n")
        called = self.root / "gh-called"
        self.executable("gh", '#!/bin/sh\n: > ' + shlex.quote(str(called)) + '\ncase "${GH_TELEMETRY:-}" in false | 0) ;; *)\n'
                        '  setsid ' + shlex.quote(sys.executable) + ' -I -c ' + shlex.quote(writer)
                        + ' "$HOME" </dev/null >/dev/null 2>&1 & ;;\nesac\nexit 4\n')
        self.test_a_refused_status_read_denies_presence_without_a_report()
        self.assertTrue(called.exists())
        self.scratch.cleanup()
        self.assertFalse(self.root.exists())

    def test_dependency_failure_denies_presence_with_cause(self):
        self.packages.joinpath("agent-runtime").unlink()
        expected = ["presence-live", "refusal", "dependency"]
        original_run = self.module.run
        mailbox_env = self.packages / "mailbox/scripts/lib/kendex-env.sh"
        mailbox_env_bytes = mailbox_env.read_bytes()
        self.executable("ssh", '#!/bin/sh\nexec '+shlex.quote(BASH)+' -s\n')
        self.settings["JARVIS_CONTROL_HOST"] = "fixture"
        # Probe replies are clock inputs. The failure itself comes from the
        # shipped helper against the incomplete private producer installation.
        stages = (("mailbox-initial", 1), ("initial", 1), ("discovery", 2), ("target-entry", 3),
                  ("before-touch", 4), ("settings-recovery", 4),
                  ("touch-recovery", 5), ("operation-recovery", 2))
        for side in ("local", "host"):
            for stage, fail_at in stages:
                with self.subTest(side=side, stage=stage), patch.dict(os.environ, self.env, clear=True), \
                        patch.object(self.module, "epoch", return_value=0), contextlib.redirect_stdout(io.StringIO()):
                    mailbox_env.write_bytes(mailbox_env_bytes)
                    if stage == "mailbox-initial":
                        mailbox_env.unlink()
                    for root in (self.home, self.peer):
                        hold = root / "hold"
                        if hold.exists():
                            hold.unlink()
                        settings = ('SLACK_JARVIS_SESSION_FILE = "missing/hold"' if stage == "touch-recovery"
                                    else 'SLACK_JARVIS_SESSION_FILE = "hold"')
                        if stage == "settings-recovery":
                            settings += '\nSLACK_JARVIS_SESSION_MAX_AGE = "bad"'
                        root.joinpath("kendex.settings.toml").write_text('[env]\n'+settings+'\n')
                    self.executable("kendex", '#!/bin/sh\n'+('exit 2\n' if side == "local" and stage == "operation-recovery"
                                                            else KENDEX.split("\n", 1)[1]))
                    self.executable("ssh", '#!/bin/sh\n'+('exit 2\n' if side == "host" and stage == "operation-recovery"
                                                         else 'exec '+shlex.quote(BASH)+' -s\n'))
                    calls = 0
                    def probe(args, *positional, **keywords):
                        nonlocal calls
                        if list(map(str, args[:3])) == [BASH, str(self.scripts / "lib/jarvis-env.sh"), "live"]:
                            calls += 1
                            if calls < fail_at:
                                return subprocess.CompletedProcess(args, 0, "1970-01-01T00:00:00Z\n", "")
                            if calls > fail_at:
                                return subprocess.CompletedProcess(args, 1, "", "")
                        return original_run(args, *positional, **keywords)
                    self.settings["JARVIS_LOG_DIR"] = str(self.root / (side+"-"+stage))
                    watch = self.watch()
                    with patch.object(self.module, "run", side_effect=probe):
                        results = watch.presence(side)
                    failed = [cause for _, status, cause in results if status == "failed"]
                    self.assertTrue(failed, results)
                    self.assertEqual([cause["key"] for cause in failed], [expected])
                    self.assertGreaterEqual(calls, fail_at)
                    self.assertFalse(any(root.joinpath("hold").exists() for root in (self.home, self.peer)))
                    watch.accept_presence(side, results)
                    self.assertIn("EVENT presence-renew-failed", watch.log.read_text())
                    recorded = watch.state["presence_failures"][watch.destination_key(side)]
                    self.assertEqual([cause["key"] for cause in recorded.values()], [expected])

    def test_log_checkpoint_skips_unchanged_and_processed_bytes(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.accept(self.acquire_all(watch, 0))
            size = watch.log.stat().st_size
            watch.accept(self.acquire_all(watch, 1))
            self.assertEqual(watch.log.stat().st_size, size)
            with watch.log.open("ab") as out:
                out.write(b'cursor: {"side":"consumer","roots":{}}\n' * 512)
            watch.batch(0)
            self.assertEqual(watch.log.read_bytes(), b"")
            watch = self.watch()
            self.append(watch, "EVENT mail repo=peer file=to-lane\nnew tail\n")
            watch.batch(1)
            # Unfinished input pins a real prefix, so idle and restart reads
            # must still start at the checkpoint rather than rescan footers.
            with watch.log.open("ab") as out:
                out.write(b'cursor: {"side":"consumer","roots":{}}\n' * 512 + b'EVENT custom\nwaiting\n')
            watch = self.watch()
            checkpoint = watch.state["offset"]
            self.assertGreater(checkpoint, 0)
            original = Path.open
            starts = []
            class Observed:
                def __init__(self, stream):
                    self.stream = stream
                def __enter__(self):
                    return self
                def __exit__(self, *args):
                    return self.stream.__exit__(*args)
                def __getattr__(self, name):
                    return getattr(self.stream, name)
                def __iter__(self):
                    while True:
                        line = self.readline()
                        if not line:
                            return
                        yield line
                def read(self, *args):
                    starts.append(self.stream.tell())
                    return self.stream.read(*args)
                def readline(self, *args):
                    starts.append(self.stream.tell())
                    return self.stream.readline(*args)
            def opened(path, *args, **kwargs):
                stream = original(path, *args, **kwargs)
                return Observed(stream) if path == watch.log and args and args[0] == "rb" else stream
            with patch.object(Path, "open", opened), patch.object(Path, "read_bytes", side_effect=AssertionError("whole-log read")):
                for at in (2, 3, 4):
                    watch.batch(at)
                watch = self.watch()
            self.assertTrue(starts)
            self.assertGreaterEqual(min(starts), checkpoint)
            # Simulate append before the checkpoint write. Recovery reads
            # only the tail and still restores the authoritative cursor.
            with watch.log.open("a") as out:
                out.write('cursor: {"side":"host","roots":{"resumed":{"to-lane":{"count":7}}}}\n')
            restored = self.watch()
            self.assertEqual(restored.cursors["host"]["resumed"]["to-lane"]["count"], 7)
            self.mail(self.peer, "notice", "producer tail before state commit", "--to", "owner")
            output = self.module.mail_pass(BASH, self.home, "local", restored.cursors["local"])
            with restored.log.open("a") as out:
                out.write(output)
            recovered = self.watch()
            self.assertTrue(any(span[2:] == [["local", str(self.peer)]] for span in recovered.state["spans"]))
            recovered.batch(5)
            self.assertIn("producer tail before state commit", self.inbox()[-1]["text"])

    def test_satellite_is_no_fleet_contact(self):
        self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home", JARVIS_CONTROL_HOST="host.example")
        ssh_log = self.root / "ssh.log"
        self.executable("ssh", '#!/bin/sh\nprintf "%s\\n" "$*" >> ' + shlex.quote(str(ssh_log)) + '\nexit 255\n')
        self.mail(self.peer, "ask", "peer question", "--to", "owner", "--recommend", "yes", "--effect", "none", "--options", "yes,no")
        self.mail(self.home, "notice", "home note", "--to", "owner")

        class Submitted:
            def __init__(self):
                self.names = []

            def submit(self, work, *args):
                self.names.append(work.__name__)
                return Future()

        block = "EVENT forward-failed request=vgs-audit:r key=forward-r cause=send-failed\n"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.tick(0, self.acquire_all(watch, 0))
            passes = Submitted()
            watch._poll(passes, Future(), 1)
            watch.accept_forward(block)
            self.watch().accept_forward(block)
        log = watch.log.read_text()
        # It reads its own home, whose own owner notice is no event.
        self.assertEqual(watch.cursors["local"][str(self.home)]["to-overseer"]["count"], 1)
        self.assertNotIn("home note", log)
        self.assertNotIn("peer question", log)
        self.assertFalse((self.peer / "tmp/lane-mail/overseer/to-overseer.seen").exists())
        self.assertFalse(ssh_log.exists())
        self.assertEqual(passes.names, ["relay_status", "wall", "forward"])
        self.assertEqual([line for line in log.splitlines() if line.startswith("EVENT forward-failed")],
                         [block.split("\n")[0]])

    def path_without(self, name):
        """One directory linking every program on the test's PATH but NAME,
        the first of each name: the search path of a computer without it."""
        directory = self.root / ("path-without-" + name)
        if not directory.is_dir():
            directory.mkdir()
            for entry in self.env["PATH"].split(os.pathsep):
                try:
                    programs = sorted(Path(entry).iterdir())
                except OSError:
                    continue
                for program in programs:
                    link = directory / program.name
                    if program.name == name or os.path.lexists(link) or program.is_dir() \
                            or not os.access(program, os.X_OK):
                        continue
                    link.symlink_to(program)
        return directory

    def controller(self, session, account, row, pane="%3", verdict=None, runtime=True, setup=True, harness="claude",
                   identity=None):
        """The home's live, bound controller SESSION on ACCOUNT in PANE, its
        context stamp a day old: agent-runtime's status read is planted, and
        the real wall verdict judges ROW, an object or a raw line, as the
        session's last row. VERDICT is the stderr line of a runtime that
        answers the status read while orch refuses the verdict read with the
        wrapper's exit 69; RUNTIME false leaves no runtime installed; SETUP
        false runs the real wrapper with no binary built on a PATH without
        cargo, whose gh GitHub refuses, where it fetches and builds nothing
        and refuses every command, setup-required, the status read first.
        HARNESS is the recorded harness. IDENTITY is the process it reports."""
        directory = self.packages / "agent-runtime"
        if directory.is_symlink():
            directory.unlink()
        script = directory / "scripts/agent-runtime"
        script.parent.mkdir(parents=True, exist_ok=True)
        script.unlink(missing_ok=True)
        status = self.root / "status.json"
        wrapper = shlex.quote(str(REPO / "skills/agent-runtime/scripts/agent-runtime"))
        if runtime and not setup:
            # With no cargo the wrapper first fetches the published build
            # through gh, and a signed-in host's gh answers it. A gh GitHub
            # refuses as signed out (exit 4, `gh help exit-codes`) leaves it
            # nothing to run on any host; a gh the case planted stands in.
            signed_out = self.root / "signed-out"
            signed_out.mkdir(exist_ok=True)
            if not self.bin.joinpath("gh").exists():
                signed_out.joinpath("gh").write_text("#!/bin/sh\nexit 4\n")
                signed_out.joinpath("gh").chmod(0o755)
            script.write_text('#!/bin/sh\nPATH=' + shlex.quote(str(signed_out) + os.pathsep + str(self.path_without("cargo")))
                              + ' AGENT_RUNTIME_CACHE=' + shlex.quote(str(self.root / "unbuilt"))
                              + ' exec ' + wrapper + ' "$@"\n')
            script.chmod(0o755)
        elif runtime:
            script.write_text('#!/bin/sh\nif [ "$1 $2" = "controller status" ]; then cat ' + shlex.quote(str(status))
                              + '; exit 0; fi\nexec ' + wrapper + ' "$@"\n')
            script.chmod(0o755)
        if verdict:
            refused = self.executable("wall-read-refused", "#!/bin/sh\necho " + shlex.quote(verdict) + " >&2\nexit 69\n")
            self.module.orch_runtime = lambda: refused
        else:
            self.module.orch_runtime = lambda: self.packages / "orch/scripts/orch-runtime"
        status.write_text(json.dumps({"protocol": "agent-runtime-v1", "ok": True, "result": {
            "live": True, "open_intents": [], "server_start": 1790000000,
            "recorded": {"server": 4242, "pane": pane, "session_id": session,
                         "account": account, "harness": harness, "cwd": str(self.home),
                         "server_socket": "/sock", **(identity or {})}}}))
        box = self.home / "tmp/lane-mail/overseer"
        box.mkdir(parents=True, exist_ok=True)
        box.joinpath("context.json").write_text(json.dumps(
            {"harness": "claude", "session_id": session, "at": "1970-01-02T00:00:00Z", "pane_key": "4242 " + pane}))
        line = json.dumps({"harness": "claude", "session_id": session, "at": 1, **row}) if isinstance(row, dict) else row
        box.joinpath("session-4242-" + pane[1:] + ".jsonl").write_text(line + "\n")
        return status

    def live_identity(self, pid):
        if sys.platform == "linux":
            # agent-runtime process.rs records the proc(5) starttime.
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            start = "ticks:" + fields[19]
        else:
            result = self.command(["env", "LC_ALL=C", "TZ=UTC", "ps", "-o", "lstart=", "-p", pid])
            self.assertEqual(result.returncode, 0, result.stderr)
            start = "lstart:" + " ".join(result.stdout.split())
        return {"harness_pid": str(pid), "harness_start": start}

    def session_command(self, answer, code):
        """jarvis-session as the loop runs it: each succeed's arguments logged,
        ANSWER printed, or with no ANSWER a refusal on stderr alone."""
        log = self.root / ("succeed-" + uuid.uuid4().hex)
        said = ('printf "%s\\n" ' + shlex.quote(json.dumps(answer)) if answer is not None
                else 'echo "jarvis-session: launch-failed" >&2')
        self.scripts.joinpath("jarvis-session").write_text(
            '#!/bin/sh\n[ "$1" = succeed ] || exit 97\nprintf "%s\\n" "$*" >> ' + shlex.quote(str(log)) + '\n'
            + said + '\nexit ' + str(code) + '\n')
        return log

    def owner_notice_rows(self):
        path = self.home / "tmp/lane-mail/overseer/to-overseer.jsonl"
        rows = [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
        return [row for row in rows if row.get("kind") == "notice" and row.get("to") == "owner"]

    def owner_notices(self):
        return [row["text"] for row in self.owner_notice_rows()]

    def age_owner_notices(self, seconds):
        """Every owner notice in the home's mailbox stamped SECONDS earlier."""
        path = self.home / "tmp/lane-mail/overseer/to-overseer.jsonl"
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        for row in rows:
            at = self.module.instant(row["at"]) - datetime.timedelta(seconds=seconds)
            row["at"] = at.strftime("%Y-%m-%dT%H:%M:%SZ")
        path.write_text("".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows))

    def wall_passes(self, watch, now, succeeding=True):
        """One wall pass through the loop: the read, the succession it starts, its answer."""
        class Inline:
            def submit(self, work, *args):
                future = Future()
                if work.__name__ == "wall" or work.__name__ in ("succeed", "recover_provider", "session") and succeeding:
                    future.set_result(work(*args))
                return future
        for offset in range(3):
            watch._poll(Inline(), Future(), now + offset)

    def idle_controller(self, *, drop=False):
        stub = REPO / "skills/orch/tests/rust/fixtures/stub-turns/copilot"
        # Darwin's ps comm reports argv[0], which a shebang sets to /bin/bash.
        # Run the fixture under a Copilot-named executable so the live pane
        # check doesn't see an interactive shell instead of the harness.
        copilot = self.home / "copilot"
        shutil.copy("/bin/bash", copilot)
        runtime = REPO / "skills/orch/scripts/orch-runtime"
        socket = self.root / (self.home.name + ".sock")
        account = self.root / (self.home.name + "-account")
        session = str(uuid.uuid4())
        tmux = ["tmux", "-S", socket]
        self.env.update({f"XDG_{kind.upper()}_HOME": str(self.root / kind)
                         for kind in ("config", "data", "state", "cache")})
        self.env.update(ORCH_AGENT_RUNTIME=str(REPO / "skills/agent-runtime/scripts/agent-runtime"),
                        AGENT_RUNTIME_HARNESS_BINARIES="copilot=" + str(copilot),
                        COPILOT_HOME=str(account), STUB_TURNS_DROP="1" if drop else "")
        opened = self.command([*tmux, "-f", "/dev/null", "new-session", "-dP",
                               "-F", "#{pid} #{start_time} #{pane_id} #{pane_pid}",
                               "-c", self.home, "-x", "160", "./copilot", stub, "--session-id", session])
        self.assertEqual(opened.returncode, 0, opened.stderr)
        self.addCleanup(self.command, [*tmux, "kill-server"], self.home)
        server, started, pane, pid = opened.stdout.split()
        end = monotonic() + 5
        while "────────────────────" not in self.command([*tmux, "capture-pane", "-p", "-t", pane]).stdout:
            self.assertLess(monotonic(), end, "Copilot fixture did not draw its idle composer")
            time.sleep(0.02)
        controller = dict(runtime="tmux", generation=1, server=server, server_start=int(started),
                          server_socket=str(socket), pane=pane, harness="copilot",
                          home=str(account), account=str(account), cwd=str(self.home),
                          session_id=session, **self.live_identity(int(pid)))
        result = self.command([runtime, "state", "set", "--fleet", "/controller", json.dumps(controller)])
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = account / "session-state" / session / "events.jsonl"
        return f"{server} {pane}", session, rows

    @staticmethod
    def user_turns(rows):
        return [row["data"]["content"] for line in rows.read_text().splitlines()
                if (row := json.loads(line))["type"] == "user.message"]

    def old_owner_note(self):
        self.clock(-900)
        self.owner_note("Please check the waiting mail.")
        self.bin.joinpath("date").unlink()

    def test_standalone_idle_unread_wakes_once_and_skips_empty_mail(self):
        pane, session, rows = self.idle_controller()
        wake = [REPO / "skills/orch/scripts/orch-runtime", "watch", "wake",
                "--controller-record", self.home / "tmp/workflow-state-oversee.json",
                "--pane", pane, "--session-id", session, "--mail-program", self.mail_command,
                "--mail-root", self.home]

        def events():
            result = self.command(wake)
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)["result"]["events"]

        self.assertEqual(events(), [])
        self.assertEqual(self.user_turns(rows), [])
        self.old_owner_note()
        self.assertEqual(events(), ["EVENT idle-unread overseer", "EVENT wake-delivered overseer"])
        self.assertEqual(events(), [])
        turn, = self.user_turns(rows)
        self.assertIn("lane-mail inbox --item overseer", turn)
        self.assertEqual(self.owner_notice_rows(), [])

    def test_watcher_idle_unread_checks_cached_pane_and_reports_no_turn(self):
        for drop in (False, True):
            with self.subTest(turn_follows=not drop):
                self.home = self.project(f"home-wake-{drop}")
                self.settings["JARVIS_LOG_DIR"] = str(self.root / f"log-wake-{drop}")
                _, _, rows = self.idle_controller(drop=drop)
                watch = self.watch()
                with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()) as log:
                    self.wall_passes(watch, 0)
                    self.old_owner_note()
                    self.wall_passes(watch, 30)
                    first = log.getvalue().splitlines()
                    self.assertIn("watch-loop: EVENT idle-unread overseer", first)
                    outcome = "wake-unconfirmed" if drop else "wake-delivered"
                    self.assertTrue(any(line.startswith(f"watch-loop: EVENT {outcome} overseer") for line in first),
                                    first)
                    self.assertEqual(len(self.user_turns(rows)), int(not drop))
                    self.assertEqual(self.owner_notice_rows(), [])
                    if drop:
                        self.intercept_mail(
                            'if [ "$1" = notice ]; then echo "lane-mail: write-failed=overseer" >&2; exit 1; fi')
                        try:
                            self.wall_passes(watch, 60)
                            self.assertEqual(self.owner_notice_rows(), [])
                            self.assertNotIn("wall_failure", watch.state)
                            self.assertIn("wake-pass-failed", watch.state["wake_failure"]["detail"])
                            self.assertIn("write-failed", watch.state["wake_failure"]["detail"])
                        finally:
                            shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
                    else:
                        self.wall_passes(watch, 60)
                    self.wall_passes(watch, 90)
                    self.assertNotIn("wake_failure", watch.state)
                self.assertEqual(log.getvalue().count("EVENT idle-unread overseer"), 1)
                self.assertEqual(len(self.user_turns(rows)), int(not drop))
                self.assertEqual(len(self.owner_notice_rows()), int(drop))

    def test_watcher_wake_timeout_during_runtime_setup_is_busy(self):
        self.idle_controller()
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "120"
        watch = self.watch()
        run = self.module.run

        def timeout_wake(args, cwd=None, data=None, operation=None, timeout=60, **kwargs):
            if operation == "controller-wake":
                error = subprocess.TimeoutExpired(args, 0.01, stderr=stderr)
                raise self.module.failure(operation, error) from error
            return run(args, cwd, data, operation, timeout, **kwargs)

        building = b"orch-runtime: setup-building key=x run=setup\n"
        with patch.dict(os.environ, self.env, clear=True), patch.object(self.module, "run", timeout_wake):
            stderr = b"bash: warning: setlocale: LC_ALL: cannot change locale (xx_XX.UTF-8)\n" + building
            self.wall_passes(watch, 0)
            self.assertNotIn("wake_failure", watch.state)
            if watch.log.exists():
                self.assertNotIn("EVENT root-unreachable", watch.log.read_text())

            stderr = None
            self.wall_passes(watch, 30)
            self.assertEqual(watch.state["wake_failure"]["key"][:2], ["controller-wake", "timeout"])
            self.assertEqual(watch.log.read_text().count("EVENT root-unreachable "), 1)

            prior = {"key": ["controller-wake", "exit", "69"], "detail": "runtime setup required"}
            watch.state["wake_failure"] = prior.copy()
            stderr = building.decode()
            self.wall_passes(watch, 60)
            self.assertEqual(watch.state["wake_failure"], prior)
            self.assertEqual(watch.log.read_text().count("EVENT root-unreachable "), 1)

    def test_first_turn_auth_wall_without_heartbeat(self):
        # Record a started controller and the StopFailure row the native hook
        # writes for authentication_failed (turnend/rows.rs::Written::session).
        # An unsuccessful first turn has no context stamp.
        with subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as harness:
            try:
                started = self.command(["env", "LC_ALL=C", "TZ=UTC", "ps", "-o", "lstart=", "-p", harness.pid])
                self.assertEqual(started.returncode, 0, started.stderr)
                record = dict(server="4242", pane="%3", harness="claude", session_id="s1", account="/accounts/a",
                              harness_pid=harness.pid, harness_start="lstart:" + started.stdout.strip())
                result = self.command([REPO / "skills/orch/scripts/orch-runtime", "state", "set", "--fleet",
                                       "/controller", json.dumps(record)])
                self.assertEqual(result.returncode, 0, result.stderr)
                box = self.home / "tmp/lane-mail/overseer"
                box.mkdir(parents=True, exist_ok=True)
                box.joinpath("session-4242-3.jsonl").write_text(json.dumps(dict(
                    event="StopFailure", error="authentication_failed", harness="claude",
                    session_id="s1", account="/accounts/a", at=1)) + "\n")
                self.assertFalse(box.joinpath("context.json").exists())
                with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                    log = self.session_command({"state": "running", "account": "/accounts/b"}, 0)
                    watch = self.watch()
                    self.wall_passes(watch, 0)
                    self.wall_passes(watch, 30)
                self.assertEqual(log.read_text().splitlines() if log.exists() else [],
                                 [f"succeed --home {self.home} --account-walled"])
                self.assertEqual(len(self.owner_notice_rows()), 1)
            finally:
                harness.terminate()

    def test_live_wall_read_waits_for_new_rows_or_process_exit(self):
        with subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as harness:
            try:
                native = self.live_identity(harness.pid)
                padded = dict(native, harness_start="lstart:Fri Dec 4 00:00:00 2026")
                with patch.dict(os.environ, self.env, clear=True), \
                        patch.object(self.module, "run", wraps=self.module.run) as calls:
                    def read(watch):
                        calls.reset_mock()
                        result = watch.wall()
                        runtime_calls = [call.args[0] for call in calls.call_args_list
                                         if call.args[0][1:3] == [self.scripts / "lib/jarvis-env.sh", "wall"]]
                        return result, len(runtime_calls)

                    # ps pads a one-digit day. Runtime status carries the
                    # canonical, squeezed value from process.rs::recorded_start.
                    padded_ps = self.executable("ps", "#!/bin/sh\nprintf 'S Fri Dec  4 00:00:00 2026\\n'\n")
                    self.controller("s1", "/accounts/a", {"event": "Stop"}, identity=padded)
                    watch = self.watch()
                    first, started = read(watch)
                    self.assertEqual(started, 1)
                    self.assertEqual(read(watch), (first, 0))
                    padded_ps.unlink()

                    status = self.controller("s1", "/accounts/a", {"event": "Stop"}, identity=native)
                    watch = self.watch()
                    self.assertEqual(read(watch), (first, 1))
                    self.assertEqual(read(watch), (first, 0))

                    self.controller("s1", "/accounts/a", {"event": "StopFailure", "error": "invalid_request",
                                                         "message": "Prompt is too long"}, identity=native)
                    wedged, started = read(watch)
                    self.assertEqual(wedged[4]["verdict"], "wedged")
                    self.assertEqual(started, 1)
                    self.assertEqual(read(watch), (wedged, 0))
                    harness.terminate()
                    harness.wait(timeout=10)
                    reply = json.loads(status.read_text())
                    reply["result"]["live"] = False
                    status.write_text(json.dumps(reply))
                    self.assertEqual(read(watch), (None, 1))
            finally:
                if harness.poll() is None:
                    harness.terminate()

    def test_controller_state_is_read_on_a_change_and_in_each_window(self):
        with subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as harness:
            try:
                self.controller("s1", "/accounts/a", {"event": "Stop"}, identity=self.live_identity(harness.pid))
                rows = self.home / "tmp/lane-mail/overseer/session-4242-3.jsonl"
                with patch.dict(os.environ, self.env, clear=True), \
                        patch.object(self.module, "run", wraps=self.module.run) as calls:
                    watch = self.watch()
                    for second, changed, reads in ((0, False, 1), (30, False, 0), (60, True, 1), (90, False, 0),
                                                   (300, False, 1), (330, False, 0)):
                        if changed:
                            rows.write_text(rows.read_text() * 2)
                        calls.reset_mock()
                        self.wall_passes(watch, second)
                        verbs = [call.args[0][2] for call in calls.call_args_list
                                 if call.args[0][1] == self.scripts / "lib/jarvis-env.sh"]
                        with self.subTest(second=second):
                            self.assertEqual(verbs.count("wall"), reads)
            finally:
                harness.terminate()

    def test_copilot_first_turn_invalidates_workspace_only_wall_read(self):
        account = self.root / "copilot"
        workspace = account / "session-state/s1/workspace.yaml"
        workspace.parent.mkdir(parents=True)
        workspace.write_text(f"id: s1\ncwd: {self.home}\n")
        with subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as harness:
            try:
                self.controller("s1", str(account), {"event": "Stop"}, harness="copilot",
                                identity=self.live_identity(harness.pid))
                with patch.dict(os.environ, self.env, clear=True):
                    watch = self.watch()
                    self.assertEqual(watch.wall()[4]["reading"], "gone")
                    events = workspace.with_name("events.jsonl")
                    events.write_text("\n".join(self.recorded_stop("copilot-quota.jsonl")) + "\n")
                    self.assertEqual(watch.wall()[3], "usage")
            finally:
                harness.terminate()

    def test_settled_stop_waits_for_a_session_record_change(self):
        status = self.controller("s1", "/accounts/a", {"event": "Stop"})
        reply = json.loads(status.read_text())
        reply["result"]["live"] = False
        recorded = reply["result"]["recorded"]
        # The confirmed StopController transition sets off for its generation.
        recorded.update(generation=7, off={"at": "2026-12-02T00:00:00Z", "generation": 7})
        status.write_text(json.dumps(reply))
        saved = self.command([REPO / "skills/orch/scripts/orch-runtime", "state", "set", "--fleet",
                              "/controller", json.dumps(recorded)])
        self.assertEqual(saved.returncode, 0, saved.stderr)

        def stop(*options):
            result = self.command([self.scripts / "jarvis-session", "stop", "--home", self.home, *options])
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)["state"]

        self.assertEqual(stop(), "stopped")
        with patch.dict(os.environ, self.env, clear=True), \
                patch.object(self.module, "run", wraps=self.module.run) as calls:
            watch = self.watch()

            def passes(now):
                calls.reset_mock()
                self.exited_passes(watch, now)
                verbs = [call.args[0][2] for call in calls.call_args_list if call.args[0][1:3] in (
                         [self.scripts / "lib/jarvis-env.sh", "wall"], [self.scripts / "jarvis-session", "status"])]
                return verbs

            self.assertEqual(passes(0), ["wall", "status"])
            self.assertEqual(passes(30), [])
            self.assertEqual(stop("--origin", "app-off"), "off")
            self.assertEqual(passes(60), ["wall", "status"])
            self.assertEqual(passes(90), [])

    def test_a_walled_controller_tells_the_owner_once_and_starts_one_succession(self, scenario=None):
        # The failure it stops: a controller whose every turn fails reads only
        # as a quiet one, so no one is told and no successor starts; or a wall
        # that pages and hands over on every pass. The notice is the owner's
        # own reading of the outage, delivered through the relay: it names the
        # cause, the account and the succession's outcome.
        refusal = "No account is left to take over: /accounts/a (successor-not-signed-in)."
        running = {"state": "running", "account": "/accounts/b"}, 0
        refused = {"state": "failed", "reason": "handover-failed", "detail": refusal + " Jarvis keeps running."}, 1
        auth = dict(session="s1", account="/accounts/a", row={"event": "StopFailure", "error": "authentication_failed"})
        quiet = dict(auth, row={"event": "Stop"})
        signed_out = ["s1", "signed out", "/accounts/a"]
        other = dict(auth, session="s2", account="/accounts/b", pane="%4")
        # Each row: the session command's answer and exit, its world, then
        # one check per step. The world names how many notices lane-mail
        # refuses first, the step whose loop ends before its succession
        # answers, the step whose loop ends after its notice lands but before
        # it records it, optionally with that notice made hours old, and a
        # word every root-unreachable event names; a new loop runs the steps
        # after an ending. A step plants the controller (None keeps the last)
        # and counts what that check adds: succeed runs, owner notices by the
        # words each names, and root-unreachable events.
        for name, (answer, code), world, steps in (
                ("auth", running, {}, [(auth, 1, [signed_out + ["/accounts/b"]], 0), (None, 0, [], 0)]),
                ("refused", refused, {}, [(auth, 1, [signed_out + [refusal]], 0), (None, 0, [], 0)]),
                ("no answer", (None, 1), {}, [(auth, 1, [signed_out + ["No replacement", "launch-failed"]], 0),
                                                 (None, 0, [], 0)]),
                ("unwalled", running, {}, [(quiet, 0, [], 0), (None, 0, [], 0)]),
                # A refused succession leaves the walled session in control;
                # once it recovers in place, its next wall is another one.
                ("recovered", refused, {}, [(auth, 1, [signed_out + [refusal]], 0), (None, 0, [], 0),
                                               (quiet, 0, [], 0), (auth, 1, [signed_out + [refusal]], 0)]),
                # Two episodes of one cause on one account are two notices,
                # and another controller's wall after them is a third.
                ("walled twice", refused, {}, [(auth, 1, [signed_out + [refusal]], 0), (quiet, 0, [], 0),
                                                  (auth, 1, [signed_out + [refusal]], 0),
                                                  (other, 1, [["s2", "signed out", "/accounts/b"]], 0)]),
                # A notice that landed before its loop recorded it is sent:
                # the mailbox refuses the resend as a repeat, within the
                # minute and within the day.
                ("notice landed", running, dict(landed=0),
                 [(auth, 1, [signed_out + ["/accounts/b"]], 0), (None, 0, [], 0), (other, 1, [["s2"]], 0)]),
                ("notice landed hours ago", running, dict(landed=0, aged=True),
                 [(auth, 1, [signed_out + ["/accounts/b"]], 0), (None, 0, [], 0), (other, 1, [["s2"]], 0)]),
                # A session resumed in another pane is another controller.
                ("resumed", refused, {}, [(auth, 1, [signed_out], 0), (dict(auth, pane="%4"), 1, [signed_out], 0)]),
                # The successor's own wall is its own episode.
                ("successor walled", ({"state": "running", "account": "/accounts/c"}, 0), {},
                 [(auth, 1, [signed_out + ["/accounts/c"]], 0),
                  (dict(other, pane="%3"), 1, [["signed out", "/accounts/b", "/accounts/c"]], 0)]),
                ("unreadable row", running, {}, [(dict(auth, row='{"event": "StopFail'), 0, [], 1), (None, 0, [], 0)]),
                # The wrapper with no binary for its sources refuses the
                # status read, as after a refresh before its setup runs.
                ("status read refused", running, dict(cause="setup-required"),
                 [(dict(auth, setup=False), 0, [], 1), (None, 0, [], 0)]),
                # A runtime that answers the status read and then refuses the
                # verdict read, as the wrapper does once its setup goes stale
                # between the two.
                ("verdict read refused", running, {},
                 [(dict(auth, verdict="orch-runtime: setup-required key=abc run=/x/setup"), 0, [], 1),
                  (None, 0, [], 0)]),
                ("runtime missing", running, {}, [(dict(auth, runtime=False), 0, [], 1), (None, 0, [], 0)]),
                # A notice owed past the succession, with the successor quiet
                # in control, stays owed until it is sent.
                ("notice unsent", running, dict(refusals=2),
                 [(auth, 1, [], 1), (dict(quiet, session="s2", account="/accounts/b"), 0, [], 0),
                  (None, 0, [signed_out + ["/accounts/b"]], 0)]),
                # The predecessor's end takes its loop before the succession
                # answers: the next loop tells the owner once a controller is
                # bound, the successor's account when it is another session.
                ("ended successor", running, dict(ends=0),
                 [(auth, 0, [], 0), (dict(quiet, session="s2", account="/accounts/b"), 0,
                                     [signed_out + ["/accounts/b"]], 0)]),
                # The walled session resumed in another pane replaced nothing.
                ("ended resumed", running, dict(ends=0),
                 [(auth, 0, [], 0), (dict(quiet, pane="%4"), 0, [signed_out + ["not read"]], 0)])):
            if scenario is not None and name != scenario:
                continue
            with self.subTest(row=name):
                # Each row's own home: the mailbox refuses an owner notice
                # whose text it delivered within the last 24 hours.
                self.home = self.project("home-" + name.replace(" ", "-"))
                with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                    # The log keeps every event: no batch settles and takes it.
                    self.settings.update(JARVIS_LOG_DIR=str(self.root / ("log-" + name)), JARVIS_WAKE_SETTLE_SECS="86400")
                    log = self.session_command(answer, code)
                    if world.get("refusals"):
                        refusals = shlex.quote(str(log) + ".refused")
                        self.intercept_mail(': >> ' + refusals + '\nif [ "$1" = notice ] && [ "$(wc -l < ' + refusals
                                            + ')" -lt ' + str(world["refusals"]) + ' ]; then\necho >> ' + refusals
                                            + '\necho "lane-mail: send-failed=owner" >&2\nexit 1\nfi')
                    watch = self.watch()
                    runs, told, alerts = 0, [], 0
                    try:
                        for index, (plant, ran, named, alerted) in enumerate(steps):
                            if plant is not None:
                                self.controller(**plant)
                            ended = world.get("ends") == index
                            self.wall_passes(watch, 30 * index, succeeding=not ended)
                            if world.get("landed") == index:
                                watch.state["wall"]["noticed"] = False
                                watch.save()
                                if world.get("aged"):
                                    self.age_owner_notices(5 * 3600)
                            if ended or world.get("landed") == index:
                                watch = self.watch()
                            runs, alerts = runs + ran, alerts + alerted
                            told += named
                            succeeded = log.read_text().splitlines() if log.exists() else []
                            self.assertEqual(succeeded, [" ".join(["succeed", "--home", str(self.home), "--account-walled"])] * runs)
                            notices = self.owner_notices()
                            self.assertEqual(len(notices), len(told), notices)
                            for notice, words in zip(notices, told):
                                for word in words:
                                    self.assertIn(word, notice)
                            events = watch.log.read_text() if watch.log.exists() else ""
                            alerted = re.findall(r"^EVENT root-unreachable.*", events, re.M)
                            self.assertEqual(len(alerted), alerts, events)
                            for line in alerted:
                                self.assertIn(world.get("cause", ""), line)
                    finally:
                        shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)

    def test_usage_wall_notices_at_stop_and_recovers_at_reset_or_when_an_account_opens(self):
        # The failure row and the owner's mailbox are real. Over successive
        # watch passes the session command returns the account decision.
        at, reset = 1795496400, 1795496520  # 2026-11-24, 05:00 and 05:02 UTC.
        waiting = {"state": "running", "wall_recovery": "waiting"}
        resumed = {"state": "running", "wall_recovery": "confirmed"}
        for name, window, ready, answer in (
            ("five-hour", "five-hour", reset, resumed),
            ("spent-after-reset", "five-hour", reset + 30, resumed),
            ("weekly", "weekly", at + 60, {"state": "running", "account": "/accounts/b"}),
        ):
            with self.subTest(case=name), patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-" + name)
                banner = "5-hour" if window == "five-hour" else "weekly"
                self.controller("s1", "/accounts/a", {"event": "StopFailure", "error": "rate_limit", "at": at,
                                "message": "You've hit your " + banner + " limit · resets Nov 24, 5:02am (UTC)"})
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-" + name))
                watch = self.watch()
                self.wall_passes(watch, at, succeeding=False)
                notices = self.owner_notice_rows()
                self.assertEqual(len(notices), 1, notices)
                self.assertIn(window + " limit", notices[0]["text"])
                self.assertIn("2026-11-24 05:02:00 UTC", notices[0]["text"])
                self.assertNotIn("ref", notices[0])
                watch.wall_pending[1].set_result(waiting)
                steps = [(at + 30, waiting)]
                if ready > reset:
                    steps.append((reset, waiting))
                for now, result in steps + [(ready, answer), (ready + 30, answer)]:
                    log = self.session_command(result, 0)
                    self.wall_passes(watch, now)
                    commands = log.read_text().splitlines() if log.exists() else []
                    if now > ready:
                        self.assertEqual(commands, [])
                    else:
                        args = ["succeed", "--home", str(self.home), "--account-walled", "--usage-wall", "s1", "4242 %3"]
                        if now >= reset:
                            args.append("--reset-passed")
                        self.assertEqual(commands, [" ".join(args)])
                    sent = self.owner_notice_rows()
                    self.assertEqual(len(sent), 1 if now < ready else 2, sent)
                    if now >= ready:
                        self.assertEqual(sent[1]["ref"], notices[0]["id"])
                        self.assertIn("resumed" if window == "five-hour" else "/accounts/b", sent[1]["text"])
                    if now == reset and result is waiting:
                        watch = self.watch()

    def test_usage_wall_reuses_the_notice_from_before_upgrade(self):
        at = 1795496400
        legacy = {"session": "s1", "pane": "4242 %3", "account": "/accounts/a", "kind": "usage", "at": at,
                  "outcome": "No replacement started.", "noticed": True}
        text = ("Jarvis session s1 has no room left on /accounts/a (read at 2026-11-24 05:00:00 UTC): "
                "every turn it tries fails. No replacement started.")
        waiting = {"state": "running", "wall_recovery": "waiting"}
        for parent in ("retained", "compacted-before-upgrade", "compacted-after-upgrade"):
            with self.subTest(parent=parent), patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-" + parent)
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-" + parent))
                self.mail(self.home, "notice", text, "--to", "owner")
                original, = self.owner_notice_rows()
                # A pre-1.3 resolve wrote this closing answer with no closes field.
                lane = self.home / "tmp/lane-mail/overseer/to-lane.jsonl"
                with lane.open("a") as rows:
                    rows.write(json.dumps({"id": "pre-1.3-close", "kind": "answer", "by": "text", "re": "old-ask",
                                           "text": "a", "from": "owner",
                                           "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}) + "\n")
                self.controller("s1", "/accounts/a", {"event": "StopFailure", "error": "rate_limit", "at": at - 1})
                watch = self.watch()
                watch.state["wall"] = dict(legacy)
                watch.save()
                if parent == "compacted-after-upgrade":
                    self.session_command(waiting, 0)
                    self.wall_passes(self.watch(), at + 30)
                    self.assertEqual([row["id"] for row in self.owner_notice_rows()], [original["id"]])
                if parent != "retained":
                    self.age_owner_notices(60 * 86400)
                    result = self.command([self.mail_command, "compact", "--item", "overseer"], self.home)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(self.owner_notice_rows(), [])
                self.assertIn('"pre-1.3-close"', lane.read_text())
                self.session_command({"state": "running", "account": "/accounts/b"}, 0)
                self.wall_passes(self.watch(), at + 60)
                if parent == "retained":
                    root, outcome = self.owner_notice_rows()
                    self.assertEqual(root["id"], original["id"])
                    self.assertEqual(outcome["ref"], original["id"])
                    continue
                notices = self.owner_notice_rows()
                self.assertEqual(len(notices), 1, notices)
                outcome, = notices
                self.assertIn("/accounts/b", outcome["text"])
                self.assertNotIn("ref", outcome)
                self.controller("s2", "/accounts/b", {"event": "StopFailure", "error": "rate_limit", "at": at + 70})
                log = self.session_command(waiting, 0)
                watch = self.watch()
                self.wall_passes(watch, at + 90)
                self.wall_passes(watch, at + 120)
                self.assertTrue(log.read_text().splitlines()[0].endswith("--usage-wall s2 4242 %3"))
                self.assertEqual([row["id"] for row in self.owner_notice_rows()][:1], [outcome["id"]])
                self.assertEqual(len(self.owner_notice_rows()), 2)

    def test_unconfirmed_usage_resume_reconciles_across_watch_restart_and_keeps_handover_eligible(self):
        at, reset = 1795496400, 1795496520
        receipt = {"cause": "paste-unanswered", "turns_before": 0}
        for delivery in ("unconfirmed", "unanswered"):
            with self.subTest(delivery=delivery), patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-" + delivery)
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-" + delivery))
                self.controller("s1", "/accounts/a", {"event": "StopFailure", "error": "rate_limit", "at": at,
                                "message": "You've hit your 5-hour limit · resets Nov 24, 5:02am (UTC)"})
                watch = self.watch()
                first = {"state": "running", "wall_recovery": "unconfirmed", "wall_resume": receipt}
                self.session_command(first, 0) if delivery == "unconfirmed" else self.session_command(None, 1)
                self.wall_passes(watch, reset)
                root, = self.owner_notice_rows()
                watch = self.watch()
                for when, result in ((reset + 30, {"state": "running", "wall_recovery": "waiting"}),
                                     (reset + 60, {"state": "running", "account": "/accounts/b"})):
                    log = self.session_command(result, 0)
                    self.wall_passes(watch, when)
                    suffix = "--reset-passed --resume-cursor 0" if delivery == "unconfirmed" else "4242 %3"
                    self.assertTrue(log.read_text().strip().endswith(suffix), log.read_text())
                _, outcome = self.owner_notice_rows()
                self.assertEqual(outcome["ref"], root["id"])
                self.assertIn("/accounts/b", outcome["text"])

    def exited_session(self):
        """jarvis-session as the loop runs it for an exited controller: each
        call's arguments logged, and each verb's planted answer printed with
        its planted exit; a verb with no answer prints nothing and exits 1."""
        world = self.root / ("session-" + uuid.uuid4().hex)
        world.mkdir()
        here = shlex.quote(str(world))
        self.scripts.joinpath("jarvis-session").write_text(
            '#!/bin/sh\nprintf "%s\\n" "$*" >> ' + here + '/calls\n'
            '[ -f ' + here + '/"$1".json ] || exit 1\ncat ' + here + '/"$1".json\nexit "$(cat ' + here + '/"$1".code)"\n')

        def plant(verb, answer, code=0):
            for name in (verb + ".json", verb + ".code"):
                world.joinpath(name).unlink(missing_ok=True)
            if answer is not None:
                world.joinpath(verb + ".json").write_text(json.dumps(answer) + "\n")
                world.joinpath(verb + ".code").write_text(str(code))

        def calls(status=False):
            path = world / "calls"
            return [line for line in path.read_text().splitlines() if line.startswith("status ") == status] \
                if path.exists() else []
        return plant, calls

    def exited_passes(self, watch, now, late=False):
        """One wall pass through the loop: the wall read, the status read an
        unbound one starts, the restart and the succeed after a refused resume.
        LATE holds the first status read open across the next wall read."""
        held = []
        class Inline:
            def submit(self, work, *args):
                future = Future()
                if late and work.__name__ == "exited" and not held:
                    held.append((future, work))
                elif work.__name__ in ("wall", "exited", "restart"):
                    future.set_result(work(*args))
                return future
        for offset in range(4):
            watch._poll(Inline(), Future(), now + offset)
        if held:
            watch._poll(Inline(), Future(), now + 30)
            watch._poll(Inline(), Future(), now + 31)
            held[0][0].set_result(held[0][1]())
            watch._poll(Inline(), Future(), now + 32)

    def session_record(self, harness, account, lines, session="s1"):
        """ACCOUNT's own record of the Codex or Copilot SESSION: LINES,
        rows of agent-runtime's recorded real stops."""
        if harness == "codex":
            path = account / ("sessions/2026/11/26/rollout-2026-11-26T01-17-55-" + session + ".jsonl")
        else:
            path = account / "session-state" / session / "events.jsonl"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.with_name("workspace.yaml").write_text("id: " + session + "\n")
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join(line + "\n" for line in lines))

    @staticmethod
    def recorded_stop(name, edit=None):
        """The rows of agent-runtime's recorded real stop NAME, EDIT applied to each."""
        text = (REPO / "skills/agent-runtime/tests/rust/fixtures/stops" / name).read_text()
        return [edit(line) if edit else line for line in text.splitlines()]

    def test_a_provider_stop_asks_agent_runtime_on_each_check_and_keeps_its_episode(self):
        # The failure it stops: a session whose turn the provider failed
        # stays stopped, on any harness, with nobody typing, a Codex or
        # Copilot stop drawn on the pane and absent from the record among
        # them; a watch that drops the episode the decision named, so the
        # decision never ages it past its patience and never moves the
        # session to another provider; or one that keeps it past a returned
        # turn, a new controller or a wall, so a later stop is moved on its
        # first failure. A failed recovery reports once per refusal key,
        # through a busy pane, and is asked again. A provider stop tells nobody.
        episode = lambda since, last: ({"state": "running", "provider_recovery": "resumed",
                                        "episode": {"since": since, "last": last}}, 0)
        failed = {"state": "failed", "reason": "handover-failed", "detail": "The session could not resume."}, 1
        # A resume whose walk could not judge another provider.
        unmoved = ({**episode(100, 130)[0], "provider_walk": "walk-unread"}, 0)
        busy = {"state": "running", "provider_recovery": "busy"}, 0
        waiting = {"state": "running", "wall_recovery": "waiting"}, 0
        fixtures = REPO / "skills/agent-runtime/tests/rust/fixtures"
        # Screens agent-runtime's judge reads: a turn at work, an idle one
        # that returned, and an idle one the provider stopped, the Codex one
        # as a real pane drew it.
        working = "› Continue your work\n\n• Working (3s • esc to interrupt)\n\n› Ask Codex to do anything\n"
        drawn = {"codex": '■ {"detail":"Bad Request"}\n1 background terminal running · /ps to view · /stop to close\n'
                          "› Ask Codex to do anything\nContext 61% left · ~/dev/.worktrees/kendex/ken-5026 · "
                          "GPT-6.1-Sol high · ken-…\n← for agents · ? for shortcuts ⚠ 2 warnings · f2 to view\n",
                 "copilot": "❯ Brief\n✗ Execution failed: CAPIError: Connection error.\n❯ \n" + "─" * 40 + "\n"}
        screens = {harness: {"returned": (fixtures / (harness + "-idle.txt")).read_text(), "drawn": drawn[harness],
                             "full": drawn[harness]} for harness in drawn}
        panes = self.root / "panes"
        panes.mkdir()
        self.executable("tmux", '#!/bin/sh\n[ "$1 $2 $3" = "-S /sock capture-pane" ] || exit 9\n'
                                'for pane; do :; done\nexec cat ' + shlex.quote(str(panes)) + '/"$pane"\n')
        # The synthetic panes in this recovery table have no unread-wake
        # target. Keep wake failures from counting as provider refusals.
        orch = self.executable("provider-orch", '#!/bin/sh\nif [ "$1 $2" = "watch wake" ]; then\n'
                               '  printf \'%s\\n\' \'{"ok":true,"result":{"events":[]}}\'\n'
                               '  exit 0\nfi\nexec ' +
                               shlex.quote(str(self.packages / "orch/scripts/orch-runtime")) + ' "$@"\n')
        for harness, ends in (("claude", True), ("codex", False), ("copilot", False)):
            with self.subTest(harness=harness), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-provider-" + harness)
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-provider-" + harness))
                account = self.root / ("accounts-" + harness)
                account.mkdir()
                stop, filled = self.provider_stop_records(harness)
                wall = {"codex": "codex-credits.jsonl", "copilot": "copilot-quota.jsonl"}

                def plant(session, pane, turn):
                    if harness == "claude":
                        # A hook row names a provider stop, a returned turn or a
                        # wall; the pane is never read.
                        row = {"usage": {"event": "StopFailure", "error": "rate_limit"},
                               "full": {"event": "StopFailure", "error": "invalid_request", "message": "Prompt is too long"},
                               "returned": {"event": "Stop"}}.get(turn, {"event": "StopFailure", "error": "server_error"})
                        self.controller(session, str(account), row, pane=pane)
                        return
                    self.controller(session, str(account), {"event": "Stop"}, pane=pane, harness=harness)
                    # A failed turn's record, a wall's, or a new turn opened
                    # after the failed one, which the pane tells apart.
                    lines = {"failed": stop, "full": filled, "usage": self.recorded_stop(wall[harness])}.get(
                        turn, stop + [stop[0]])
                    self.session_record(harness, account, lines, session)
                    panes.joinpath(pane).write_text(screens[harness].get(turn, working))
                watch = self.watch()
                # The loop's log is sent and cut between checks: each pass it
                # writes is kept as written.
                written, append = [], watch.append
                watch.append = lambda output: (written.append(output), append(output))[1]
                ask = lambda session="s1", pane="%3", *since: [
                    "succeed", "--home", str(self.home), "--provider-stop", session, "4242 " + pane, *(
                        ["--since", since[0], "--last", since[1]] if since else [])]
                # Each check: the controller, its turn, the session command's
                # answer, the arguments the check passes it, and the
                # root-unreachable events written by then.
                full_seen = False
                for index, (session, pane, turn, (answer, code), asked, alerts) in enumerate((
                        ("s1", "%3", "failed", episode(100, 100), ask(), 0),
                        ("s1", "%3", "failed", failed, ask("s1", "%3", "100", "100"), 1),
                        ("s1", "%3", "failed", episode(100, 130), ask("s1", "%3", "100", "100"), 1),
                        ("s1", "%3", "failed", unmoved, ask("s1", "%3", "100", "130"), 2),
                        # A busy pane decides nothing: the same walk refusal is not told again.
                        ("s1", "%3", "failed", busy, ask("s1", "%3", "100", "130"), 2),
                        ("s1", "%3", "failed", unmoved, ask("s1", "%3", "100", "130"), 2),
                        ("s1", "%3", "returned" if ends else "running", (None, 0), None, 2),
                        ("s1", "%3", "failed", episode(160, 160), ask() if ends else ask("s1", "%3", "100", "130"), 2),
                        ("s1", "%3", "failed", failed, ask("s1", "%3", "160", "160"), 3),
                        # A returned turn ends the episode and its report: the next one's failure is told.
                        ("s1", "%3", "returned", (None, 0), None, 3),
                        ("s1", "%3", "failed", failed, ask(), 4),
                        ("s1", "%3", "drawn", episode(200, 200), ask(), 4),
                        # The full-context verdict ends the provider episode.
                        ("s1", "%3", "full", (None, 0), None, 4),
                        ("s1", "%3", "failed", episode(220, 220), ask(), 4),
                        ("s2", "%4", "failed", episode(230, 230), ask("s2", "%4"), 4),
                        ("s2", "%4", "usage", waiting, ["succeed", "--home", str(self.home), "--account-walled",
                                                        "--usage-wall", "s2", "4242 %4"], 4))):
                    plant(session, pane, turn)
                    self.module.orch_runtime = lambda: orch
                    log = self.session_command(answer, code)
                    self.wall_passes(watch, 1000 + 30 * index)
                    self.assertEqual(log.read_text().splitlines() if log.exists() else [],
                                     [" ".join(asked)] if asked else [], "check " + str(index))
                    events = [line for output in written for line in output.splitlines()
                              if line.startswith("EVENT root-unreachable")]
                    self.assertEqual(len(events), alerts, "check " + str(index))
                    full_seen = full_seen or turn == "full"
                    if not full_seen:
                        self.assertEqual(self.owner_notice_rows(), [], "check " + str(index))
                self.assertNotIn("provider", watch.state)

    def test_copilot_policy_failure_requests_one_bound_succession_without_resuming(self):
        # The ordinary overload fixture supplies a native query error. The
        # real pane judge distinguishes the terminal policy failure from it.
        self.env.update({f"XDG_{kind.upper()}_HOME": str(self.root / kind)
                         for kind in ("config", "data", "state", "cache")})
        screen = self.root / "screen"
        banner = ("❯ Brief\n✗ Execution failed: Error: GenericFailure, "
                  "Managed MCP policy could not be applied.\n❯ \n" + "─" * 40 + "\n")
        self.executable("tmux", "#!/bin/sh\ncase \"$3\" in\n"
                        "capture-pane) exec cat " + shlex.quote(str(screen)) + ";;\n"
                        "-u) printf 'jarvis\\t@1\\t%%3\\n';;\n*) exit 9;;\nesac\n")
        account = self.root / "copilot"
        account.mkdir()
        stop, _ = self.provider_stop_records("copilot")
        for generation, recorded in enumerate((stop, stop + [stop[0]]), start=1):
            with self.subTest(native_stop=generation == 1), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                identity = {"generation": generation, "server_start": 1790000000,
                            **self.live_identity(os.getpid())}
                status = self.controller("s1", str(account), {"event": "Stop"}, harness="copilot", identity=identity)
                controller = json.loads(status.read_text())["result"]["recorded"]
                binding = {key: controller[key] for key in ("session_id", "pane", "server", "generation",
                                                           "server_start", "harness_pid", "harness_start", "account")}
                self.session_record("copilot", account, recorded, "s1")
                private = (Path(self.env["XDG_STATE_HOME"]) / "kendex/jarvis"
                           / hashlib.sha256(os.fsencode(self.home)).hexdigest())
                private.mkdir(parents=True, exist_ok=True)
                (private / "jarvis-session.json").write_text(json.dumps({"v": 2, "home": str(self.home)}))
                handoff = self.home / "state/handoff.md"
                handoff.parent.mkdir(exist_ok=True)
                handoff.write_text("# Handoff\n")
                runtime = self.packages / "agent-runtime/scripts/agent-runtime"
                calls = self.root / ("policy-runtime-" + str(generation))
                transfer = self.root / ("policy-transfer-" + str(generation))
                expected = {key: binding[key] for key in ("pane", "server", "generation", "server_start")}
                successor = {"ok": True, "result": {"expected": expected,
                             "successor": {"account": str(account), "harness": "copilot"}}}
                stub = """case "$1 $2" in
  "deliver --no-paste")
    printf '%s\\n' 'inspect' >> CALLS
    state=$("$0" judge --screen SCREEN --harness copilot | jq -er .result.state) || exit 9
    if [ "$state" != managed-policy-failed ]; then
      printf '%s\\n' '{"ok":true,"result":{}}'
      exit 0
    fi
    printf '%s\\n' '{"ok":false,"refusal":{"key":"deliver-refused","fields":[["state","managed-policy-failed"]]}}'
    exit 1 ;;
  "controller handoff")
    printf '%s\\n' 'handoff' >> CALLS
    printf '%s\\n' '{"ok":true,"result":{}}'
    exit 0 ;;
  "controller successor")
    printf '%s\\n' 'successor' >> CALLS
    while [ "$#" -gt 1 ] && [ "$1" != "--mark" ]; do shift; done
    [ "$2" = "dead" ] || exit 9
    printf '%s\\n' SUCCESSOR
    exit 0 ;;
  "controller transfer")
    printf '%s\\n' 'transfer' >> CALLS
    while [ "$1" != --request ] && [ "$#" -gt 1 ]; do shift; done
    cp "$2" TRANSFER || exit 9
    printf '%s\\n' '{"ok":false,"refusal":{"key":"fixture-closed-unsuccessful"}}'
    exit 1 ;;
  "deliver "*)
    printf '%s\\n' "$1 $2" >> CALLS
    exit 9 ;;
esac
"""
                for word, value in (("CALLS", calls), ("SCREEN", screen), ("SUCCESSOR", json.dumps(successor)),
                                    ("TRANSFER", transfer)):
                    stub = stub.replace(word, shlex.quote(str(value)))
                wrapper = runtime.read_text().splitlines(keepends=True)
                runtime.write_text(wrapper[0] + stub + "".join(wrapper[1:]))
                watch = self.watch()
                screen.write_text(banner)
                with patch.object(watch, "session", wraps=watch.session) as session:
                    session.__name__ = "session"
                    self.wall_passes(watch, 1000)
                    failure = {key: value for key, value in watch.state.items() if key.endswith("_failure")}
                    self.assertEqual(calls.read_text().splitlines() if calls.exists() else [],
                                     ["inspect", "handoff", "successor", "transfer"], (session.call_args_list, failure))
                    self.assertEqual(json.loads(session.call_args.args[-1]), binding)
                    self.wall_passes(self.watch(), 1030)
                request = json.loads(transfer.read_text())
                self.assertEqual((request["cause"], request["expected"]), ("dead", expected))
                self.assertNotIn("exclude_account", request)
                # A delayed request cannot act on a new generation in the
                # same session and pane, or on a pane that can take input again.
                replacement = json.loads(status.read_text())
                replacement["result"]["recorded"]["generation"] += 1
                status.write_text(json.dumps(replacement))
                stale = watch.session("policy-recovery", "succeed", "--policy-failed", json.dumps(binding))
                self.assertEqual(stale["reason"], "record-unreadable")
                screen.write_text((REPO / "skills/agent-runtime/tests/rust/fixtures/copilot-idle.txt").read_text())
                cleared = watch.session("policy-recovery", "succeed", "--policy-failed",
                                        json.dumps(dict(binding, generation=generation + 1)))
                self.assertEqual(cleared["reason"], "handover-failed")
                self.assertEqual(calls.read_text().splitlines(), ["inspect", "handoff", "successor", "transfer", "inspect"])

    def test_provider_failure_reports_belong_to_the_session_and_pane(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "86400"
        # A handover refusal can arrive before agent-runtime returns an episode.
        self.session_command({"state": "failed", "reason": "handover-failed", "detail": "pane-unread"}, 1)
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            for index, (session, pane, count) in enumerate((
                    ("s1", "%3", 1), ("s1", "%3", 1), ("s2", "%3", 2), ("s2", "%4", 3))):
                self.controller(session, "/accounts/a", {"event": "StopFailure", "error": "server_error"}, pane=pane)
                watch = self.watch()
                self.wall_passes(watch, 1000 + 30 * index)
                events = re.findall(r"^EVENT root-unreachable .*", watch.log.read_text(), re.M)
                self.assertEqual(len(events), count, (session, pane, events))

    def test_provider_failure_reports_each_refusal_key_once_until_recovery(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "86400"
        self.controller("s1", "/accounts/a", {"event": "StopFailure", "error": "server_error"})
        resumed = {"state": "running", "provider_recovery": "resumed", "episode": {"since": 100, "last": 130}}
        walk = dict(resumed, provider_walk="walk-unread")
        refused = {"state": "failed", "reason": "handover-failed", "detail": "pane-unread"}
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            for index, (answer, count) in enumerate((
                    (walk, 1), (refused, 2), (walk, 2), (resumed, 2), (walk, 3),
                    (dict(resumed, provider_recovery="moved"), 3))):
                self.session_command(answer, int(answer["state"] == "failed"))
                watch = self.watch()
                self.wall_passes(watch, 1000 + 30 * index)
                events = re.findall(r"^EVENT root-unreachable .*", watch.log.read_text(), re.M)
                self.assertEqual(len(events), count, events)
            # A move finishes the report before the next controller status read.
            self.assertNotIn("provider-recovery_failure", self.watch().state)

    def provider_stop_records(self, harness):
        """The recorded overload and full-context stops for Codex and Copilot."""
        full = {"codex": ('"codex_error_info":"server_overloaded"', '"codex_error_info":"context_window_exceeded"'),
                "copilot": ('"errorType":"query"', '"errorType":"context_limit"')}
        if harness not in full:
            return [], []
        stop = self.recorded_stop(harness + "-overload.jsonl")
        filled = [line.replace(*full[harness]) for line in stop]
        self.assertNotEqual(filled, stop)
        return stop, filled

    def test_a_wedged_controller_tells_the_owner_once_with_the_cause(self):
        # The recorded verdict decides the stop before any pane capture.
        for harness in ("claude", "codex", "copilot"):
            with self.subTest(harness=harness), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-wedged-" + harness)
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-wedged-" + harness))
                account = self.root / ("accounts-wedged-" + harness)
                row = {"event": "StopFailure", "error": "invalid_request", "message": "Prompt is too long"}
                self.controller("s1", str(account), row, harness=harness)
                _, filled = self.provider_stop_records(harness)
                if filled:
                    self.session_record(harness, account, filled)
                log = self.session_command(None, 1)
                self.wall_passes(self.watch(), 1000)
                if harness == "claude":
                    self.controller("s1", str(account), {"event": "Stop"})
                    self.wall_passes(self.watch(), 1030)
                    self.controller("s1", str(account), row)
                self.wall_passes(self.watch(), 1060)
                self.assertFalse(log.exists())
                notices = self.owner_notices()
                self.assertEqual(len(notices), 1, notices)
                for word in ("s1", "4242 %3", str(account), "context window is full"):
                    self.assertIn(word, notices[0])

    def test_an_unsent_wedge_notice_and_wall_recovery_survive_each_other(self):
        row = {"event": "StopFailure", "error": "invalid_request", "message": "Prompt is too long"}
        wedged = dict(session="wedged", account="/accounts/a", row=row)
        auth = dict(session="wall", pane="%4", account="/accounts/b",
                    row={"event": "StopFailure", "error": "authentication_failed"})
        for first, second in ((wedged, auth), (auth, wedged)):
            with self.subTest(first=first["session"]), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("home-wedge-notice-" + first["session"])
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-wedge-notice-" + first["session"]))
                self.intercept_mail('if [ "$1" = notice ]; then echo "lane-mail: write-failed=overseer" >&2; exit 1; fi')
                try:
                    log = self.session_command({"state": "running", "account": "/accounts/c"}, 0)
                    for at, controller in ((1000, first), (1030, second)):
                        self.controller(**controller)
                        self.wall_passes(self.watch(), at)
                    self.assertEqual(log.read_text().splitlines() if log.exists() else [],
                                     [f"succeed --home {self.home} --account-walled"])
                    self.assertEqual(self.owner_notices(), [])
                finally:
                    shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)
                self.controller("replacement", "/accounts/c", {"event": "Stop"}, pane="%5")
                self.wall_passes(self.watch(), 1060)
                self.wall_passes(self.watch(), 1090)
                notices = self.owner_notices()
                self.assertEqual(len(notices), 2, notices)
                self.assertTrue(any("context window is full" in text for text in notices), notices)
                self.assertTrue(any("signed out" in text for text in notices), notices)

    def test_a_codex_or_copilot_wall_starts_its_succession_and_tells_the_owner_once(self):
        # The failure it stops: a Codex or Copilot Jarvis session at its
        # account's limit or signed out is never read walled, so no
        # successor starts on another account and the owner is never told.
        refusal = "No account is left to take over."
        waiting = {"state": "running", "wall_recovery": "waiting"}, 0
        refused = {"state": "failed", "reason": "handover-failed", "detail": refusal + " Jarvis keeps running."}, 1
        signed_out = lambda line: line.replace('"statusCode":402', '"statusCode":401')
        usage = ["--account-walled", "--usage-wall", "s1", "4242 %3"]
        # Each row: the harness, its recorded stop, the session command's
        # answer, the arguments each of two checks passes it, and the words
        # the owner's one notice names beside the account.
        for harness, stop, (answer, code), asked, words in (
                ("codex", self.recorded_stop("codex-credits.jsonl"), waiting, [usage, usage],
                 ["usage limit", "reset time unknown"]),
                ("copilot", self.recorded_stop("copilot-quota.jsonl"), waiting, [usage, usage],
                 ["usage limit", "reset time unknown"]),
                ("copilot", self.recorded_stop("copilot-quota.jsonl", signed_out), refused, [["--account-walled"]],
                 ["signed out", refusal])):
            with self.subTest(harness=harness, words=words), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                name = harness + "-" + words[0].replace(" ", "-")
                self.home = self.project("home-wall-" + name)
                self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-wall-" + name))
                account = self.root / ("accounts-" + name)
                account.mkdir()
                self.controller("s1", str(account), {"event": "Stop"}, harness=harness)
                self.session_record(harness, account, stop)
                log = self.session_command(answer, code)
                watch = self.watch()
                self.wall_passes(watch, 1000)
                self.wall_passes(watch, 1030)
                self.assertEqual(log.read_text().splitlines() if log.exists() else [],
                                 [" ".join(["succeed", "--home", str(self.home), *args]) for args in asked])
                notices = self.owner_notices()
                self.assertEqual(len(notices), 1, notices)
                for word in [str(account), *words]:
                    self.assertIn(word, notices[0])

    def test_an_exited_controller_is_started_again_and_reported_once(self):
        # The failure it stops: a controller whose CLI exited writes no rows,
        # so the wall check never reads it, and the loop starts nothing and
        # tells nobody; or a loop that restarts and tells the owner on every
        # pass, or again after a restart that failed, or again each time a
        # restarted controller exits; or a recorded Start failure reported as
        # a refused read; or a success notice still owed, or an exit of
        # another controller than the restarted one, that keeps an exit down.
        ended = {"state": "stopped", "reason": "ended", "harness": "claude", "account": "/accounts/a",
                 "controller": {"session_id": "s1", "pane": "%3", "server_start": 1790000000}}
        running = dict(ended, state="running", reason="resumed")
        starting = dict(ended, state="starting", reason="launching")
        signed_out = dict(ended, state="blocked", reason="sign-in-required")
        moved = dict(running, account="/accounts/b", reason="new-requested")
        spent = dict(ended, state="failed", reason="handover-failed", detail="No account is left to take over.")
        resume = "start --home {home} --harness claude --account /accounts/a --mode resume --origin manual --keep-brief"
        unread = {"state": "blocked", "reason": "record-unreadable", "harness": None, "account": None, "unread": True,
                  "controller": None}
        first_start_failed = dict(signed_out, harness=None, account=None, unread=False, controller=None,
                                  detail="Sign in to the chosen account and retry Start.")
        succeed = "succeed --home {home} --exited"
        # The failures a Start stores (Session.start_failed) on a recorded controller.
        launch_failed = dict(ended, state="failed", reason="launch-failed",
                             detail="agent-runtime did not answer. Check the Jarvis session log.")
        stored_sign_in = dict(signed_out, detail="Sign in to the chosen account and retry Start.")
        # A controller the owner started after the restart, on another harness.
        other = dict(ended, harness="codex", controller={"session_id": "s2", "pane": "%5", "server_start": 1790000000})
        other_resume = resume.replace("claude", "codex")
        # Each row: Start's and succeed's answers with their exits (None: no
        # answer), its world, then one step per watch pass: the status it
        # reads, the session calls it adds, the words of each owner notice it
        # adds, and the root-unreachable events it adds. The world names how
        # many notices lane-mail refuses first, the steps whose wall read
        # binds a live controller, the steps whose wall read the runtime
        # refuses, and a step's time where it is not 30 seconds a step.
        for name, start, succession, world, steps in (
                # An exit past the 300 seconds after the restart ran is another one.
                ("resumed", (running, 0), (None, 1), dict(at={2: 330}),
                 [(ended, [resume], [["/accounts/a", "claude", "started again", "resumed"]], 0), (running, [], [], 0),
                  (ended, [resume], [["/accounts/a", "resumed"]], 0)]),
                # An exit inside those 300 seconds fails the restart: one
                # notice, and no restart, then or later.
                ("exits again", (running, 0), (None, 1), {},
                 [(ended, [resume], [["/accounts/a", "resumed"]], 0), (running, [], [], 0),
                  (ended, [], [["/accounts/a", "exited again", "not started again"]], 0), (ended, [], [], 0)]),
                # A stored Start failure read inside those 300 seconds fails
                # the restart as an exit does, and the window's end starts nothing.
                ("fails again", (running, 0), (None, 1), dict(at={3: 400}),
                 [(ended, [resume], [["/accounts/a", "resumed"]], 0), (running, [], [], 0),
                  (launch_failed, [], [["/accounts/a", "exited again", "not started again"]], 0),
                  (launch_failed, [], [], 0)]),
                # Once the restarted controller runs, the wall read binds it.
                ("in flight", (starting, 0), (None, 1), dict(bound={1, 2, 3}),
                 [(ended, [resume], [], 0), (starting, [], [], 0), (running, [], [["/accounts/a", "resumed"]], 0),
                  (running, [], [], 0)]),
                # A status read refused in the episode reports once and decides nothing.
                ("status read refused", (starting, 0), (None, 1), {},
                 [(ended, [resume], [], 0), (unread, [], [], 1), (unread, [], [], 0),
                  (running, [], [["/accounts/a", "resumed"]], 0)]),
                ("resume refused", (signed_out, 1), (moved, 0), {},
                 [(ended, [resume, succeed], [["started again", "/accounts/b"]], 0), (moved, [], [], 0)]),
                ("refused after its start", (starting, 0), (spent, 1), {},
                 [(ended, [resume], [], 0),
                  (signed_out, [succeed], [["did not start", "resume sign-in-required", "succeed handover-failed",
                                            "No account is left"]], 0),
                  (spent, [], [], 0), (ended, [], [], 0)]),
                ("no answer", (None, 1), (None, 1), {},
                 [(ended, [resume, succeed], [["did not start", "resume", "succeed"]], 0), (ended, [], [], 0)]),
                ("notice unsent", (running, 0), (None, 1), dict(refusals=1),
                 [(ended, [resume], [], 1), (running, [], [["/accounts/a", "resumed"]], 0), (running, [], [], 0)]),
                # An exit while the success notice is owed is told in its
                # place, and the window's end starts nothing.
                ("exits while its notice is owed", (running, 0), (None, 1), dict(refusals=1, at={2: 400}),
                 [(ended, [resume], [], 1), (ended, [], [["/accounts/a", "exited again", "not started again"]], 0),
                  (ended, [], [], 0)]),
                # A Stop, with no running reading before it, ends the exit:
                # the controller started after it is not the restarted one.
                ("stopped and started again", (running, 0), (None, 1), {},
                 [(ended, [resume], [["/accounts/a", "resumed"]], 0), (dict(ended, reason="stopped"), [], [], 0),
                  (dict(other, state="running", reason="resumed"), [], [], 0),
                  (other, [other_resume], [["codex", "resumed"]], 0)]),
                # Another controller's exit inside the window is its own.
                ("another controller", (running, 0), (None, 1), {},
                 [(ended, [resume], [["/accounts/a", "resumed"]], 0), (running, [], [], 0),
                  (other, [other_resume], [["codex", "resumed"]], 0)]),
                ("stopped on purpose", (running, 0), (moved, 0), {},
                 [(dict(ended, reason="stopped"), [], [], 0), (dict(ended, state="off", reason="app-off"), [], [], 0)]),
                ("never started", (running, 0), (moved, 0), {},
                 [(dict(ended, reason="never-started", harness=None, account=None), [], [], 0)]),
                # A record holding a stored Start failure is down as an exit
                # is: one route, one notice naming the failure, and a second
                # pass over the record the route left starts and sends nothing.
                ("launch failed", (launch_failed, 1), (spent, 1), {},
                 [(launch_failed, [resume, succeed], [["failed to start, launch-failed", "did not answer",
                                                       "resume launch-failed", "succeed handover-failed"]], 0),
                  (launch_failed, [], [], 0)]),
                ("sign-in required", (stored_sign_in, 1), (moved, 0), {},
                 [(stored_sign_in, [resume, succeed], [["failed to start, sign-in-required", "Sign in to the chosen",
                                                        "started again", "/accounts/b"]], 0),
                  (moved, [], [], 0)]),
                # A first Start that failed before any controller launched is
                # a status read that worked.
                ("first start failed", (running, 0), (moved, 0), {},
                 [(first_start_failed, [], [], 0), (first_start_failed, [], [], 0)]),
                # One refusal of both status reads in a check reports once.
                # Last: the refusing runtime stays installed for later rows.
                ("status refused on both reads", (starting, 0), (None, 1), dict(refused={1, 2}),
                 [(ended, [resume], [], 0), (unread, [], [], 1), (unread, [], [], 0)])):
            with self.subTest(row=name):
                # Each row's own home: the mailbox refuses an owner notice
                # whose text it delivered within the last 24 hours.
                self.home = self.project("exited-" + name.replace(" ", "-"))
                with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
                    # The log keeps every event: no batch settles and takes it.
                    self.settings.update(JARVIS_LOG_DIR=str(self.root / ("log-exited-" + name)),
                                         JARVIS_WAKE_SETTLE_SECS="86400")
                    plant, calls = self.exited_session()
                    plant("start", *start)
                    plant("succeed", *succession)
                    if world.get("refusals"):
                        refused = shlex.quote(str(self.root / ("refused-" + name.replace(" ", "-"))))
                        self.intercept_mail(': >> ' + refused + '\nif [ "$1" = notice ] && [ "$(wc -l < ' + refused
                                            + ')" -lt ' + str(world["refusals"]) + ' ]; then\necho >> ' + refused
                                            + '\necho "lane-mail: send-failed=owner" >&2\nexit 1\nfi')
                    watch = self.watch()
                    made, told, alerts = [], [], 0
                    try:
                        for index, (status, added, named, alerted) in enumerate(steps):
                            plant("status", status)
                            if index in world.get("bound", ()):
                                self.controller("s1", "/accounts/a", {"event": "Stop"})
                            elif index in world.get("refused", ()):
                                # The runtime refuses every status read, as the
                                # wrapper does before its setup has run.
                                self.controller("s1", "/accounts/a", {"event": "Stop"}, runtime=False)
                                refusing = self.packages / "agent-runtime/scripts/agent-runtime"
                                refusing.write_text("#!/bin/sh\necho 'agent-runtime: setup-required key=fixture run=setup' >&2\n"
                                                    "exit 69\n")
                                refusing.chmod(0o755)
                            elif self.root.joinpath("status.json").exists():
                                # The planted runtime reads the controller gone.
                                gone = json.loads(self.root.joinpath("status.json").read_text())
                                gone["result"]["live"] = False
                                self.root.joinpath("status.json").write_text(json.dumps(gone))
                            self.exited_passes(watch, world.get("at", {}).get(index, 30 * index))
                            made += [call.format(home=self.home) for call in added]
                            self.assertEqual(set(calls(status=True)), {"status --home {} --mark-unread".format(self.home)})
                            self.assertEqual("exited_failure" in watch.state,
                                             bool(status.get("unread")) and index not in world.get("refused", ()),
                                             watch.state)
                            told += named
                            alerts += alerted
                            self.assertEqual(calls(), made)
                            notices = self.owner_notices()
                            self.assertEqual(len(notices), len(told), notices)
                            for notice, words in zip(notices, told):
                                for word in words:
                                    self.assertIn(word, notice)
                            events = watch.log.read_text() if watch.log.exists() else ""
                            self.assertEqual(len(re.findall(r"^EVENT root-unreachable.*", events, re.M)), alerts, events)
                    finally:
                        shutil.copyfile(REPO / "skills/mailbox/scripts/lane-mail", self.mail_command)

    def test_controller_notices_wait_for_the_end_of_the_owners_quiet_hours(self):
        # The failure it stops: a stop read in the owner's quiet hours tells
        # him at once; or its held notice holds the next stop's recovery; or
        # the notice after the hours names the morning, not the stop; or an
        # unread answer sends at night, or holds every notice with no report.
        at = 1795496400  # 2026-11-24 05:00 UTC.
        morning = at + 2 * 3600  # 07:00 UTC, where hours 0-7 end.
        walls = {"usage": {"event": "StopFailure", "error": "rate_limit"},
                 "sign-in": {"event": "StopFailure", "error": "authentication_failed"}}
        ended = {"state": "stopped", "reason": "ended", "harness": "claude", "account": "/accounts/a",
                 "controller": {"session_id": "s1", "pane": "%3", "server_start": 1790000000}}
        running = dict(ended, state="running", reason="resumed")
        # Every row runs the same passes: the stop, its successor running, a
        # second stop of that successor, the first pass after the hours and
        # one more. Each pass names the recoveries started by then, and the
        # owner's notices sent by then where the hours hold them or not. The
        # times each notice names as read close the passes.
        twice = ([(at, 1, 0, 1), (at + 30, 1, 0, 1), (at + 330, 2, 0, 2), (morning, 2, 2, 2), (morning + 30, 2, 2, 2)],
                 (at, at + 330))
        # A restarted controller that exits again inside 300 seconds failed
        # its restart: nothing starts again, and the owner reads one notice
        # of what happened, never the success the hours held before it.
        again = ([(at, 1, 0, 1), (at + 30, 1, 0, 1), (at + 200, 1, 0, 2), (morning, 1, 1, 2), (morning + 30, 1, 1, 2)],
                 (at,))
        # A restart just before the hours end that exits again in the first
        # pass after them: the held success never reaches the owner.
        boundary = ([(morning - 60, 1, 0, 1), (morning - 30, 1, 0, 1), (morning, 1, 1, 1), (morning + 30, 1, 1, 1)],
                    (morning - 60,))
        auth_refused = ([(at, 1, 0, 1), (morning, 1, 1, 1), (morning + 30, 1, 1, 1)], (at,))
        # Each row: the stop, the quiet hours in UTC, and how orch reads them
        # at the stop's pass. Hours outside the form leave the answer unread:
        # the notice stays held and the owner-quiet read reports once.
        for stop, hours, answer in (("usage", "0-7", "quiet"), ("usage", "8-12", "waking"), ("usage", "", "waking"),
                                    ("usage", "07-23", "unread"),
                                    ("sign-in", "0-7", "quiet"), ("sign-in", "8-12", "waking"), ("sign-in", "", "waking"),
                                    ("sign-in then exit", "0-7", "quiet"),
                                    ("exit", "0-7", "quiet"), ("exit", "8-12", "waking"), ("exit", "", "waking"),
                                    ("exit again", "0-7", "quiet"), ("exit at the end", "0-7", "quiet"),
                                    ("exit at the end read late", "0-7", "quiet")):
            passes, reads = {"exit again": again, "sign-in then exit": auth_refused}.get(
                stop, boundary if stop.startswith("exit at") else twice)
            with self.subTest(stop=stop, hours=hours), patch.dict(os.environ, self.env, clear=True), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.home = self.project("quiet-" + stop.replace(" ", "-") + "-" + (hours or "none"))
                self.home.joinpath("kendex.settings.toml").write_text(
                    '[env]\nORCH_REPORT_QUIET_HOURS="' + hours + '"\nORCH_OWNER_TIME_ZONE="UTC"\n')
                # The log keeps every event: no batch settles and takes it.
                self.settings.update(JARVIS_LOG_DIR=str(self.root / ("log-" + self.home.name)),
                                     JARVIS_WAKE_SETTLE_SECS="86400")
                if stop.startswith("exit"):
                    plant, calls = self.exited_session()
                    plant("start", running)
                    # A bound controller that is not live leaves the exit to the status read.
                    self.controller("s1", "/accounts/a", {"event": "Stop"})
                    gone = json.loads(self.root.joinpath("status.json").read_text())
                    gone["result"]["live"] = False
                    self.root.joinpath("status.json").write_text(json.dumps(gone))
                    plants = [lambda: plant("status", ended), lambda: plant("status", running)] * 2
                    recoveries = lambda: len([call for call in calls() if call.startswith("start ")])
                    run = lambda watch, now, late=stop.endswith("late"): self.exited_passes(watch, now, late and now == morning)
                    outcome = "started again" if stop == "exit" else "exited again"
                elif stop == "sign-in then exit":
                    plant, calls = self.exited_session()
                    outcome = "No account is left to take over."
                    plant("succeed", {"state": "failed", "reason": "handover-failed",
                                      "detail": outcome + " Jarvis keeps running."}, 1)
                    plants = [lambda: self.controller("s1", "/accounts/a", walls["sign-in"])]
                    recoveries = lambda: len(calls())
                    run = self.wall_passes
                else:
                    log = self.session_command({"state": "running", "account": "/accounts/b"}, 0)
                    # The walled controller, its successor, the successor walled, and its own successor.
                    controllers = (("s1", "/accounts/a", True), ("s2", "/accounts/b", False),
                                   ("s2", "/accounts/b", True), ("s3", "/accounts/c", False))
                    plants = [lambda now=now, session=session, account=account, walled=walled, row=walls[stop]:
                              self.controller(session, account, dict(row, at=now) if walled else {"event": "Stop"})
                              for (now, *_), (session, account, walled) in zip(passes, controllers)]
                    recoveries = lambda: len(log.read_text().splitlines()) if log.exists() else 0
                    run, outcome = self.wall_passes, "/accounts/b"
                watch = self.watch()
                for index, (now, recovered, quiet_told, told) in enumerate(passes):
                    if index < len(plants):
                        plants[index]()
                    if stop == "sign-in then exit" and now == morning:
                        status_path = self.root / "status.json"
                        status = json.loads(status_path.read_text())
                        status["result"]["live"] = False
                        status_path.write_text(json.dumps(status))
                        plant("status", dict(ended, controller=dict(ended["controller"],
                                                                   auth=watch.state["wall"]["controller"])))
                        run = self.exited_passes
                    run(watch, now)
                    self.assertEqual(recoveries(), recovered, now)
                    # A usage wall's outcome follows in its notice's thread.
                    rows = self.owner_notice_rows()
                    threads = [" ".join([root["text"]] + [row["text"] for row in rows if row.get("ref") == root["id"]])
                               for root in rows if "ref" not in root]
                    self.assertEqual(len(threads), {"quiet": quiet_told, "waking": told, "unread": 0}[answer],
                                     (now, threads))
                    events = watch.log.read_text() if watch.log.exists() else ""
                    unreachable = re.findall(r"^EVENT root-unreachable .*", events, re.M)
                    self.assertEqual(len(unreachable), answer == "unread", events)
                    for line in unreachable:
                        # The refusal orch-runtime keys for hours outside their
                        # form, a space in an event token read as \u0020.
                        self.assertIn(r" cause=orch-runtime:\u0020settings-invalid\u0020key=ORCH_REPORT_QUIET_HOURS",
                                      line)
                for thread, read in zip(threads, reads):
                    self.assertTrue(any(self.module.wall_time(read + offset) in thread for offset in range(3)), thread)
                    self.assertIn(outcome, thread)
                    if stop == "sign-in then exit":
                        self.assertTrue(calls(status=True))
                        self.assertIn("signed out", thread)
                        self.assertNotIn("Jarvis keeps running", thread)

    def test_forward_cadence_and_answer_event_restart(self):
        self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home")
        now = 1800000000

        def stamp(age):
            return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now - age))

        class Submitted:
            def submit(self, work, *args):
                return Future()

        cases = (
            ("stale read", [{"state": "read", "delivered_at": stamp(3600)}], 60),
            ("empty", [], 60),
            ("queued", [{"state": "queued", "queued_at": stamp(1)}], 60),
            ("recent delivered", [{"state": "delivered", "delivered_at": stamp(1)}], 5),
            ("recent read", [{"state": "read", "delivered_at": stamp(59)}], 5),
            ("delivery one minute ago", [{"state": "delivered", "delivered_at": stamp(60)}], 5),
            ("delivery three minutes ago", [{"state": "delivered", "delivered_at": stamp(180)}], 9),
            ("read ten minutes after delivery", [{"state": "read", "delivered_at": stamp(600)}], 30),
            ("recent retry", [{"state": "read", "delivered_at": stamp(3600)},
                              {"state": "delivered", "queued_at": stamp(3600), "delivered_at": stamp(1)}], 5),
            ("absent delivery time", [{"state": "read"}], 60),
            ("null delivery time", [{"state": "read", "delivered_at": None}], 60),
            ("malformed delivery time", [{"state": "read", "delivered_at": "invalid"}], 60),
            ("future delivery time", [{"state": "delivered", "delivered_at": stamp(-1)}], 60),
        )
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            for case, requests, interval in cases:
                with self.subTest(case=case):
                    watch = self.watch()
                    status = json.dumps({"requests": requests, "reachable": True, "checked_at": stamp(0)})
                    with patch.object(self.module, "checked", side_effect=["", status]), \
                            patch.object(self.module.time, "time", return_value=now):
                        result = watch.forward()
                    self.assertEqual(result, ("", interval, (True, None, stamp(0))))
                    watch.next_relay = 1000
                    # A delayed completion gets a fresh scheduling deadline.
                    watch.next_forward = 60
                    watch.forward_pending = Future()
                    watch.forward_pending.set_result(result)
                    watch._poll(Submitted(), Future(), 100)
                    self.assertEqual(watch.next_forward, 100 + interval)
                    self.assertIsNone(watch.forward_pending)
            block = "EVENT forward-answer request=vgs-audit:r key=forward-k answer=answer-id\n"
            watch.accept_forward(block)
            self.watch().accept_forward(block)
            self.assertEqual(watch.log.read_text().count(block), 1)


    def test_external_delivery_during_idle_worker_completion(self):
        self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home")
        class Submitted:
            def submit(self, work, *args):
                return Future()
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            watch.next_relay = 1000
            watch.next_forward = 60
            work = watch.forward_pending = Future()
            self.module.forward_ready(self.settings, "forward-k", 2)
            self.module.forward_ready(self.settings, "forward-later", 3)
            watch._poll(Submitted(), Future(), 3)
            work.set_result(("", 60, (None, None, None)))
            watch._poll(Submitted(), Future(), 4)
            self.assertEqual(watch.next_forward, 7)


    def test_forward_delivery_with_saved_pending_batch(self):
        self.settings.update(JARVIS_MAIN_HOST="main.example:/srv/home", JARVIS_WAKE_SETTLE_SECS="0")
        (self.home / "tmp/workflow-state-oversee.json").unlink()
        start, delivery, answer_ready = 1800000000, 2, 18
        delivered_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(start + delivery))
        answer = "EVENT forward-answer request=vgs-audit:r key=forward-k answer=answer-id\n"

        def checked(argv, *args, operation=None, **kwargs):
            # Forwarder emits the answer block and the local status read reports its closed row.
            if operation == "forward-drain":
                return answer if second >= answer_ready else ""
            self.assertEqual(operation, "forward-status")
            state = "delivered" if second < answer_ready else "closed"
            rows = [] if second < delivery else [{"state": state, "delivered_at": delivered_at}]
            return json.dumps({"requests": rows, "reachable": True})

        class Submitted:
            def submit(self, work, *args, **kwargs):
                result = Future()
                if work == watch.forward:
                    dispatches.append(second)
                    result.set_result(work())
                return result

        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()), patch.object(self.module, "checked", checked):
            for scenario, startup in (("external delivery", 0), ("restart after delivery", delivery)):
                with self.subTest(scenario=scenario):
                    self.settings["JARVIS_LOG_DIR"] = str(self.root / ("log-" + str(startup)))
                    watch = self.watch()
                    self.append(watch, "EVENT mail repo=peer file=to-lane\nwaiting for a session\n")
                    watch.batch(start - 1)
                    saved = json.loads(watch.path.read_text())["pending"]
                    self.assertIsNotNone(saved)
                    if startup == delivery:
                        self.module.forward_ready(self.settings, "forward-k", start + delivery)
                    watch = self.watch()
                    dispatches, accepted = [], []
                    passes, pending = Submitted(), Future()
                    for second in range(startup, startup + 62):
                        if startup < delivery and second == delivery:
                            self.module.forward_ready(self.settings, "forward-k", start + delivery)
                        # Completed workers are accepted on the following poll.
                        if watch.forward_pending is not None and dispatches[-1] >= delivery:
                            accepted.append(second)
                        with patch.object(self.module.time, "time", return_value=start + second):
                            pending = watch._poll(passes, pending, start + second)
                        if second == startup + 59:
                            self.assertEqual(watch.next_send, start + startup + 60)
                    after_delivery = [second for second in dispatches if second >= delivery]
                    self.assertTrue(after_delivery, dispatches)
                    self.assertLessEqual(after_delivery[0] - delivery, 6, dispatches)
                    self.assertGreaterEqual(len(after_delivery), 3, dispatches)
                    self.assertEqual(after_delivery[1:], [second + 5 for second in accepted[:-1]])
                    self.assertEqual(watch.log.read_text().count(answer), 1)
                    self.assertEqual(json.loads(watch.path.read_text())["pending"], saved)
                    self.assertEqual(watch.next_send, start + startup + 120)


    def test_delayed_completion_control(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "watch.py"
            source = (SCRIPTS / "lib/watch.py").read_text()
            old = "self.next_forward = now + interval"
            self.assertEqual(source.count(old), 1)
            path.write_text(source.replace(old, "self.next_forward = min(self.next_forward, now + interval)"))
            case = Producer(methodName="test_forward_cadence_and_answer_event_restart")
            case.setUp()
            case.module = load(path)
            try:
                with self.assertRaises(AssertionError):
                    case.test_forward_cadence_and_answer_event_restart()
            finally:
                case.doCleanups()


    def test_remote_identity_restart(self):
        # Both independent machine views expose the same path and initial
        # bytes. The transport shim shares fixture storage, never identity.
        self.settings.update(JARVIS_CONTROL_HOST="alpha", JARVIS_REMOTE_HOSTS="beta alpha beta",
                             JARVIS_WAKE_SETTLE_SECS="0")
        self.executable("ssh", '#!/bin/sh\nexec '+shlex.quote(BASH)+' -s\n')
        self.registry.write_text(listing(self.peer))
        self.mail(self.peer, "notice", "same-path notice", "--to", "owner")
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            for target in watch.destinations:
                watch.accept(watch.acquire(0, target.key))
            watch.batch(0)
            expected = ["local", "ssh:alpha", "ssh:beta"]
            def sources():
                bodies = [row["text"] for row in self.inbox() if row.get("delivery_id", "").startswith("jarvis-")]
                headers = [line for body in bodies for line in body.splitlines() if line.startswith("EVENT mail ")]
                return [re.search(r" destination=(\S+) root=(\S+)$", line).groups() for line in headers]
            self.assertCountEqual(sources(), [(key, str(self.peer)) for key in expected])
            self.settings["JARVIS_REMOTE_HOSTS"] = "beta alpha"
            watch = self.watch()
            for target in reversed(watch.destinations):
                watch.accept(watch.acquire(1, target.key))
            watch.batch(1)
            self.assertCountEqual(sources(), [(key, str(self.peer)) for key in expected])
            self.mail(self.peer, "notice", "next independent notice", "--to", "owner")
            for target in watch.destinations:
                watch.accept(watch.acquire(2, target.key))
            self.watch().batch(2)
            self.assertCountEqual(sources(), [(key, str(self.peer)) for key in expected] * 2)

    def test_legacy_host_migration(self):
        self.settings["JARVIS_WAKE_SETTLE_SECS"] = "0"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            root = Path("/srv/app")
            header = "EVENT mail repo=app file=to-overseer\n"
            selected = header + "s" * 32000 + "\n"
            retained = header + "r" * 32000 + "\nretained old bytes\n"
            watch.append(self.module.pass_output("host", {str(root): {"to-overseer": {"count": 4}}},
                                                 [(root, selected), (root, retained)]))
            original_save = watch.save
            def stop_after_receipt():
                if watch.state["pending"] is None:
                    raise InterruptedError("acknowledgement barrier before commit")
                original_save()
            watch.save = stop_after_receipt
            with self.assertRaises(InterruptedError):
                watch.batch(0)
            saved = json.loads(watch.path.read_text())
            pending = saved["pending"]
            self.assertIsNotNone(pending)
            body = selected.replace("\n", " destination=host root=/srv/app\n", 1)
            self.assertEqual(pending["body"].encode(), body.encode())
            self.assertTrue(pending["key"].startswith("jarvis-"))
            self.assertEqual([span[2] for span in pending["retained"]], [["host", str(root)]])
            pending_bytes = json.dumps(pending, sort_keys=True).encode()
            delivered = self.inbox()
            self.assertEqual(len(delivered), 1)
            self.assertEqual(delivered[0]["text"], body.rstrip("\n"))
            self.assertEqual(delivered[0]["delivery_id"], pending["key"])
            generation = saved["generation"]
            self.assertNotIn("legacy_control_host", saved)
            saved["host_failure"] = {"key": ["host-pass", "exit", "255"], "detail": "old failure"}
            saved["presence_failures"] = {"host": {"/srv/app": {"key": ["hold", "exit", "1"]}}}
            watch.path.write_text(json.dumps(saved))
            with watch.log.open("a") as out:
                out.write('cursor: {"side":"host","roots":{"/srv/app":{"to-overseer":{"count":5}}}}\n')
            self.settings["JARVIS_CONTROL_HOST"] = "alpha"
            resumed = self.watch()
            self.assertEqual(resumed.cursors["ssh:alpha"]["/srv/app"]["to-overseer"]["count"], 5)
            self.assertEqual(resumed.state["generation"], generation)
            self.assertEqual(json.dumps(json.loads(resumed.path.read_text())["pending"], sort_keys=True).encode(),
                             pending_bytes)
            self.assertEqual(resumed.state["ssh:alpha_failure"], saved["host_failure"])
            self.assertEqual(resumed.state["presence_failures"]["ssh:alpha"], saved["presence_failures"]["host"])
            self.settings["JARVIS_CONTROL_HOST"] = "beta"
            changed = self.watch()
            self.assertNotIn("ssh:beta", changed.cursors)
            self.assertEqual(changed.state["legacy_control_host"], "alpha")
            self.assertEqual(json.dumps(json.loads(changed.path.read_text())["pending"], sort_keys=True).encode(),
                             pending_bytes)
            changed.batch(1)
            self.assertEqual(self.inbox(), delivered)
            self.assertIsNone(changed.state["pending"])
            self.assertEqual([span[2] for span in changed.state["spans"]], [["ssh:alpha", str(root)]])
            self.watch().batch(2)
            self.watch().batch(3)
            final = self.inbox()
            self.assertEqual(len(final), 2)
            self.assertEqual(final[0], delivered[0])
            self.assertEqual(final[1]["text"],
                             retained.replace("\n", " destination=host root=/srv/app\n", 1).rstrip("\n"))
            self.assertNotEqual(final[1]["delivery_id"], pending["key"])

    def test_healthy_destination_during_blocked_host(self):
        import threading
        self.settings.update(JARVIS_CONTROL_HOST="slow", JARVIS_REMOTE_HOSTS="healthy", JARVIS_WAKE_SETTLE_SECS="0")
        self.executable("ssh", '#!/bin/sh\nexec '+shlex.quote(BASH)+' -s\n')
        self.registry.write_text(listing(self.peer))
        self.mail(self.peer, "notice", "healthy before timeout", "--to", "owner")
        ready, release = threading.Event(), threading.Event()
        original = self.module.run
        def transport(args, *positional, **keywords):
            if str(args[0]) == "ssh" and args[-2] == "slow":
                ready.set()
                if not release.wait(30):
                    raise AssertionError("transport barrier not released")
                return subprocess.CompletedProcess(args, 255, "", "transport failed")
            return original(args, *positional, **keywords)
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                patch.object(self.module, "run", side_effect=transport), ThreadPoolExecutor(max_workers=8) as passes:
            watch = self.watch()
            watch.next_presence = {target.key: 10 ** 9 for target in watch.destinations}
            watch.next_report = 10 ** 9
            local = Future()
            local.set_result(watch.acquire(0))
            try:
                pending = watch._poll(passes, local, 0)
                self.assertTrue(ready.wait(30))
                watch.mail_pending["ssh:healthy"].result(timeout=30)
                pending = watch._poll(passes, pending, 1)
                bodies = "\n".join(row["text"] for row in self.inbox())
                self.assertIn("destination=ssh:healthy root="+str(self.peer), bodies)
                self.assertIn("healthy before timeout", bodies)
                self.assertFalse(watch.mail_pending["ssh:slow"].done())
            finally:
                release.set()
            watch.mail_pending["ssh:slow"].result(timeout=30)
            watch._poll(passes, pending, 2)
            self.assertIn("ssh:slow_failure", watch.state)

    def test_host_mail_waits_after_a_pass_finishes(self):
        self.settings["JARVIS_CONTROL_HOST"] = "alpha"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            passes = Mock()
            passes.submit.side_effect = lambda *args, **kwargs: Future()
            local = Future()
            side = "ssh:alpha"
            with patch.object(self.module.time, "monotonic", return_value=0) as clock:
                watch._poll(passes, local, 0)
                first = watch.mail_pending[side]
                clock.return_value = 12
                watch._poll(passes, local, 12)
                self.assertIs(watch.mail_pending[side], first)
                first.set_result([])
                watch._poll(passes, local, 13)
                self.assertNotIn(side, watch.mail_pending)
                clock.return_value = 41
                watch._poll(passes, local, 42)
                self.assertNotIn(side, watch.mail_pending)
                clock.return_value = 42
                watch._poll(passes, local, 43)
                self.assertIn(side, watch.mail_pending)

    def test_kept_ssh_stderr_does_not_block_watch_child(self):
        # OpenSSH's background master can hold its debug stderr after the
        # client has exited. Keep that fd past the client's deadline.
        self.executable("ssh", '#!/bin/sh\nsleep 5 </dev/null >/dev/null &\n'
                        'printf "mail receipt\\n"\nprintf "ssh diagnostic\\n" >&2\n')
        self.settings["JARVIS_CONTROL_HOST"] = "alpha"
        with patch.dict(os.environ, self.env, clear=True), contextlib.redirect_stdout(io.StringIO()):
            watch = self.watch()
            argv = self.module.host_args(watch.destination("ssh:alpha"), "bash -s")
            with self.module.WatchPasses(watch, ()) as passes:
                job = passes.submit(self.module.run, argv, data="", timeout=2)
                result = job.result(timeout=4)
                self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "mail receipt\n", "ssh diagnostic\n"))
                self.assertEqual(passes.children, {})

    def test_instrument_control(self):
        # Each planted defect, in a disposable producer copy, turns its row red.
        gate = "if not closing and self.unanswered_pending is None and waiting and now >= self.next_unanswered:"
        report = 'if result and (report_key(result) != (held := self.cursors.get("report", {})).get("event") or 0 < int(self.settings.get("ORCH_REPORT_EVERY_MINUTES") or 0) * 60 <= epoch() - held.get("posted", 0)):'
        keep = 'if row["id"] not in checked_ids or row["id"] in listed]'
        window = '"--since", min(row["at"] for row in waiting)'
        unlisted = 'alone = side == "local" and home not in roots'
        satellite = "listed = [(home, None)] if satellite else project_roots()"
        shared = "reader[common][1] if isinstance(common, Path) else root) for"
        nested = "test_nested_project_reads_its_outer_mailbox_once"
        walled = "test_a_walled_controller_tells_the_owner_once_and_starts_one_succession"
        controller = '(session, pane) == (memory["session"], memory["pane"])'
        # Table-driven checks replay just the scenario that detects the defect.
        # Each mutation changes watch.py unless the row names another file.
        for name, scenario, old, new, *where in (
                # Each root sharing a mailbox reads it separately.
                (nested, "outer-unlisted", shared, "root) for"),
                # The first listed root reads a shared mailbox, not its own checkout.
                (nested, "outer-unlisted", "rank = (root != common, index)", "rank = (False, index)"),
                # A new reader of a mailbox starts from its own cursor.
                (nested, "outer-unlisted", "if last is not None:", "if False:"),
                # A recovered home takes the to-lane cursor of the root that stood in.
                (nested, "home-unresolved", 'side == "local" and root == home)', "False)"),
                # The last reader keeps no claim on the mailbox.
                (nested, "outer-unlisted", 'if field != "mailbox"}', 'if True}'),
                # A root another root reads for keeps its own outcome.
                (nested, "nested-lookup", "state[str(root)] = record", "pass"),
                # It clears its failure but does not take the reader's.
                (nested, "reader-read", 'if "cause" in read else {}', "if False else {}"),
                ("test_relay_transitions_and_restart", None, 'if current != "ok" and (previous is None or previous == "ok"):',
                 'if current != "ok":'),
                ("test_legacy_host_migration", None, 'spans=[self.canonical_span(span) for span in pending["retained"]]',
                 'spans=pending["retained"]'),
                ("test_remote_identity_restart", None, 'self.cursors[self.destination_key(record["side"])] = record["roots"]',
                 'self.cursors["shared-remote" if record["side"].startswith("ssh:") else record["side"]] = record["roots"]'),
                # The watch never pages a report the cursor has not seen.
                ("test_report_deadline_restart_and_receipt", "deadline", report, "if False and " + report[len("if "):]),
                # An idle interval with no waiting owner row checks nothing.
                ("test_owner_unanswered_reminder", "idle", gate, gate.replace(" waiting ", " (waiting or True) ")),
                # A row delivered during a check waits for the next one.
                ("test_owner_unanswered_reminder", "in-flight delivery", keep, 'if row["id"] in listed]'),
                # The window starts at the oldest waiting row.
                ("test_owner_unanswered_reminder", "window", window, window.replace("min(", "max(")),
                # A home the project list omits still delivers owner rows.
                ("test_owner_unanswered_reminder", "unlisted", unlisted, "alone = False"),
                # That home's read takes its to-lane alone.
                ("test_owner_unanswered_reminder", "unlisted", 'boxes = ("to-lane",) if', 'boxes = ("to-lane", "to-overseer") if'),
                # The loop reads its controller's wall.
                (walled, "auth",
                 'self.wall_pending = ("read", passes.submit(self.wall))', "self.wall_pending = None"),
                # A wall already reported starts nothing again in its episode.
                (walled, "auth", controller, "False"),
                # A session resumed in another pane is another controller.
                (walled, "resumed", controller, 'session == memory["session"]'),
                # Another controller's wall is its own episode.
                (walled, "walled twice", 'or not memory["noticed"]):', "or True):"),
                # An unwalled reading ends the episode, once its notice is sent.
                (walled, "recovered", 'if memory is not None and memory["noticed"] and reading is not None and kind is None:',
                 "if False:"),
                (walled, "notice unsent", 'if memory is not None and memory["noticed"] and reading is not None and kind is None:',
                 "if memory is not None and reading is not None and kind is None:"),
                # A refused verdict read, an unreadable row and a missing runtime each report.
                (walled, "verdict read refused", 'raise child_failure("controller-wall", verdict)', "return None"),
                (walled, "unreadable row", 'raise Failure("controller-wall", "rows", "unreadable", rows["cause"])', "return None"),
                (walled, "status read refused",
                 'return error if error.record["key"][1:] == ["refusal", "dependency"] else None', "return None"),
                # An unsent notice stays owed.
                (walled, "notice unsent", '            return\n        if usage and not outcome_notice:',
                 '        if usage and not outcome_notice:'),
                # A succession with no answer tells its refusal.
                (walled, "no answer", '"No replacement started: " + answer.record["detail"][:200] + "."', '"No replacement started."'),
                # A successor in control settles the notice its predecessor's loop owed.
                (walled, "ended successor", 'if memory["outcome"] is None and reading is not None:', "if False:"),
                # A successor is another session; the walled one in another pane is not.
                (walled, "ended resumed", 'reading[0] != memory["session"]', 'reading[:2] != (memory["session"], memory["pane"])'),
                # Each episode's notice text is its own.
                (walled, "recovered", '+ " (read at " + at + "): every turn', '+ ": every turn'),
                # The mailbox's refusal of a resent text, in the minute or the day, is its receipt.
                (walled, "notice landed", "(?:duplicate|owner-notice-repeated=overseer)", "(?:owner-notice-repeated=overseer)"),
                (walled, "notice landed hours ago", "(?:duplicate|owner-notice-repeated=overseer)", "(?:duplicate)"),
                # A status read the runtime refuses reports, and presence stays silent on it.
                (walled, "status read refused", "|| code=$?", "|| return 1", "jarvis/scripts/lib/jarvis-env.sh"),
                ("test_a_refused_status_read_denies_presence_without_a_report", None,
                 '\n                    and not error.record["detail"].startswith(RUNTIME_REFUSED + " ")):', "):"),
                # A satellite reads no other root.
                ("test_satellite_is_no_fleet_contact", None, satellite, "listed = project_roots()"),
                # The control host's presence pass runs as JARVIS_CONTROL_USER.
                ("test_control_user_passes", None, 'watch_child(host_args(destination, "bash -s"),',
                 'watch_child(["ssh", destination.host, "bash -s"],'),
                # The local hold's interpreter imports from the home it runs in.
                ("test_hold_paths_and_failed_renewal_reset", "isolated interpreter", '[sys.executable, "-I", "-B", "-c"',
                 '[sys.executable, "-B", "-c"'),
                # Each root's settings reader imports from the root it reads.
                ("test_hold_paths_and_failed_renewal_reset", "isolated interpreter", 'exec "$reader" -I -c', 'exec "$reader" -c',
                 "slack/scripts/lib/settings.py")):
            with self.subTest(test=name, row=scenario, planted=new):
                case = Producer(methodName=name)
                case.setUp()
                try:
                    path = case.packages / (where[0] if where else "jarvis/scripts/lib/watch.py")
                    source = path.read_text()
                    self.assertEqual(source.count(old), 1)
                    mutant = source.replace(old, new)
                    self.assertNotEqual(source, mutant)
                    path.write_text(mutant)
                    case.module = load(case.scripts / "lib/watch.py")
                    check = getattr(case, name)
                    with self.assertRaises(AssertionError):
                        if scenario is None:
                            check()
                        else:
                            check(scenario=scenario)
                finally:
                    case.doCleanups()

if __name__ == "__main__":
    unittest.main()
