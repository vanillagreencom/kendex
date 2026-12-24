"""Exercise the shipped mailbox against a fixture for the optional Linear adapter."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import uuid

TRACKER = r'''
import json
import os
from pathlib import Path
import sys
import uuid

root = Path(os.environ["FIXTURE"])
command, verb, *refs = sys.argv[1:]
with (root / "calls").open("a") as stream:
    print(" ".join(sys.argv[1:]), file=stream)
if command == "comments":
    if verb == "owner-questions":
        print(json.dumps("unconfirmed-question"))
    elif verb == "react":
        print("{}")
    elif verb == "bulk-list":
        missing = [ref for ref in refs[:-1] if ref == "MISSING-9"]
        if missing:
            print(json.dumps({"missing": missing}), file=sys.stderr)
            sys.exit(1)
        comments = json.loads((root / "legacy-comments").read_text())
        print(json.dumps({ref: comments.get(ref, []) for ref in refs[:-1]}))
    else:
        sys.exit(2)
    sys.exit(0)

assert command == "owner-ask", command
request = json.load(sys.stdin)
if verb == "reserve":
    print(json.dumps({"key": str(uuid.uuid5(uuid.NAMESPACE_URL, request["origin"] + request["id"]))}))
elif verb == "events":
    if (root / "events-unread").exists():
        print("linear-owner-ask: cause=paging-failed", file=sys.stderr)
        sys.exit(1)
    blocked = (root / "binding-failed").read_text() if (root / "binding-failed").exists() else None
    needs_repair = (root / "needs-project").read_text() if (root / "needs-project").exists() else None
    bindings = [row | {"needs_project": row["id"] == needs_repair}
                for row in request["bindings"] if row["id"] != blocked]
    failures = [{"key": row["key"], "id": row["id"], "cause": "binding-conflict"}
                for row in request["bindings"] if row["id"] == blocked]
    rows = json.loads((root / "events").read_text()) if (root / "events").exists() else []
    by_id = {item["id"]: item for item in bindings}
    print(json.dumps({"bindings": bindings, "failures": failures, "events": [
        row | {"key": by_id[row["id"]]["key"], "issue": by_id[row["id"]]["binding"]["issue_id"]}
        for row in rows if row["id"] in by_id and (not by_id[row["id"]]["resolved"] or row["kind"] == "comment")
    ]}))
elif verb in ("project", "recover"):
    path = root / ("projection-" + request["key"])
    if verb == "recover":
        unread = root / "recovery-unread"
        if unread.exists() and unread.read_text() == request["key"]:
            print("linear-owner-ask: cause=issue-read-unavailable", file=sys.stderr)
            sys.exit(1)
        if not path.exists():
            print("null")
            sys.exit(0)
    if verb == "project":
        path.write_text(json.dumps(request))
    if (root / "project-lost").exists():
        print("linear-owner-ask: cause=create-unconfirmed", file=sys.stderr)
        sys.exit(1)
    print(json.dumps({"key": request["key"], "issue_id": request["key"],
                      "url": "https://linear.app/test/issue/" + request["key"],
                      "relations": request["blocked_refs"],
                      "conversation": {"url": request["url"]} if request.get("url") else None}))
elif verb == "restore":
    print('{"restored":true}')
elif verb == "close":
    (root / ("closed-" + request["key"])).write_text(json.dumps(request))
    if (root / "close-lost").exists():
        print("linear-owner-ask: cause=close-unconfirmed", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(request["binding"] | {"completed": True, "outcome_id": "outcome-" + request["id"]}))
elif verb == "settle-legacy":
    (root / ("settled-" + request["comment"])).write_text(json.dumps(request))
    if (root / "settlement-lost").exists():
        print("linear-owner-ask: cause=legacy-settlement-unconfirmed", file=sys.stderr)
        sys.exit(1)
    print(json.dumps({"comment_id": request["comment"], "outcome_id": "outcome-" + request["comment"]}))
else:
    sys.exit(2)
'''


class Fixture:
    def __init__(self, scratch, repo, bash):
        self.root = scratch / "origin"
        self.root.mkdir()
        self.git("init", "-q")
        self.git("config", "gc.auto", "0")
        self.git("config", "maintenance.auto", "false")
        self.git("-c", "core.hooksPath=/dev/null", "-c", "user.name=Fixture",
                 "-c", "user.email=fixture@example.test",
                 "commit", "--allow-empty", "-qm", "base")
        self.env = {"PATH": os.environ["PATH"], "HOME": str(scratch), "TMPDIR": str(scratch),
                    "XDG_CONFIG_HOME": str(scratch / "config"), "FIXTURE": str(scratch)}
        self.scratch = scratch
        self.mail = [bash, str(Path(os.environ.get("MAILBOX_UNDER_TEST", repo / "skills/mailbox")) /
                              "scripts/lane-mail")]
        self.tracker = scratch / "linear.sh"
        self.tracker.write_text(f"#!{sys.executable}\n" + TRACKER)
        self.tracker.chmod(0o755)
        self.env["OVERSEE_WATCH_TRACKER"] = str(self.tracker)
        self.question = scratch / "question"
        self.question.write_text("Which release can ship?\n")
        self.answer = scratch / "answer"
        self.answer.write_text("Only the first.\n")

    @property
    def box(self):
        return self.root / "tmp/lane-mail/overseer"

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.root), *args], check=True)

    def call(self, verb, *args, expect=0, cwd=None):
        result = subprocess.run([*self.mail, verb, "--item", "overseer", *args],
                                cwd=cwd or self.root, env=self.env,
                                capture_output=True, text=True, timeout=40)
        assert result.returncode == expect, (verb, result)
        return result

    def ask(self, *args, cwd=None, reserved=True):
        decision = ("--reserved",) if reserved else ("--recommend", "first", "--effect", "none")
        return self.call("ask", "--to", "owner", "--options", "first,both", *decision,
                         "--file", str(self.question), *args, cwd=cwd).stdout.strip().removeprefix("id=")

    def present(self, ask, *args):
        self.call("present", "--id", ask, "--presenter", "slack:fixture", *args)

    def event(self, ask, kind, source_id, **fields):
        path = self.scratch / "events"
        rows = json.loads(path.read_text()) if path.exists() else []
        rows.append({"id": ask, "kind": kind, "source_id": source_id, "idempotency_key": f"linear:{source_id}",
                     "actor": "owner-uuid", "text": "What was decided?", "at": "2026-01-01T00:00:00Z"} | fields)
        path.write_text(json.dumps(rows))

    def read(self, verb="events", *args):
        return [json.loads(line) for line in self.call(verb, *args).stdout.splitlines()]

    def row(self, ask):
        return next(row for row in self.read() if row["id"] == ask)

    def append(self, path, row):
        self.box.mkdir(parents=True, exist_ok=True)
        with (self.box / path).open("a") as stream:
            stream.write(json.dumps(row) + "\n")

    def configure(self):
        self.env.update(LINEAR_OWNER_ASK_TEAM="BRAD", LINEAR_OWNER_ASK_PROJECT="Owner asks",
                        ORCH_OWNER_EMAIL="owner@example.test")

    def pass_(self, expected="read"):
        result = self.call("owner-answers")
        assert result.stdout.splitlines()[-1] == f"owner-answers: read={expected}", result
        return result

    def tracker_calls(self):
        path = self.scratch / "calls"
        return path.read_text().splitlines() if path.exists() else []


PROJECTION_CASES = (
    ("unpresented", (), None),
    ("presented", ((),), None),
    ("reserved", (("--reserved",),), None),
    ("thread", ((), ("--thread-url", "https://example.test/thread")), "https://example.test/thread"),
    ("bound", (), None),
)


def projection_presentation(fixture, case, presentation_steps, thread):
    fixture.configure()
    ask = fixture.ask("--issue", "ENG-1", reserved=False)
    assert fixture.row(ask).get("presentation") is None, case

    if case == "bound":
        # Main could bind an ask before any presenter reached it.
        key = str(uuid.uuid4())
        binding = {"key": key, "issue_id": key, "url": "https://linear.app/test/issue/BRAD-1"}
        fixture.append("to-overseer.jsonl", {
            "id": "bound-receipt", "kind": "owner-projection", "re": ask,
            "at": "2026-01-01T00:00:00Z", "projection": {"key": key, "binding": binding},
        })
        fixture.event(ask, "comment", "bound-reply")
        (fixture.scratch / "needs-project").write_text(ask)
        fixture.pass_()
        assert fixture.row(ask)["projection"]["binding"]["issue_id"] == key, case
        assert fixture.tracker_calls().count("owner-ask project") == 1, case
        assert "owner-ask reserve" not in fixture.tracker_calls(), case
        assert any(row.get("delivery_id") == "linear:bound-reply" and row.get("re") == ask
                   for row in fixture.read()), case
        return

    fixture.pass_()
    assert not fixture.tracker_calls(), (case, fixture.tracker_calls())
    assert fixture.row(ask).get("projection") is None, case
    if presentation_steps:
        for args in presentation_steps:
            fixture.present(ask, *args)
        presentation = fixture.row(ask)["presentation"]
        assert (presentation["reserved"], presentation.get("thread")) == (case == "reserved", thread), case
        fixture.pass_()
        binding = fixture.row(ask)["projection"]["binding"]
        assert binding["conversation"] == ({"url": thread} if thread else None), case
        fixture.pass_()
        assert fixture.row(ask)["projection"]["binding"] == binding, case
        assert fixture.tracker_calls().count("owner-ask project") == 1, case
        assert fixture.tracker_calls().count("owner-ask reserve") == 1, case


def private_projection(fixture, form):
    fixture.configure()
    private_text = "Private request wording"
    private_source = "Private source reference"
    draft_text = "Private draft wording"
    recipient = "recipient@example.test"
    fixture.question.write_text(private_text + "\n")
    args = ("--file", str(fixture.question), "--source-ref", private_source, "--to", "owner")
    if form == "draft":
        draft = fixture.scratch / "draft.json"
        draft.write_text(json.dumps({"text": draft_text, "recipient": recipient, "medium": "email"}))
        args += ("--draft", str(draft), "--wait", "0")
    else:
        args += ("--purpose", "memory", "--options", "memory-choice-a,memory-choice-b")
        args += ("--recommend", "memory-choice-a", "--effect", "none") if form == "memory-recommended" else ("--reserved",)
    ask = fixture.call("ask", *args).stdout.strip().removeprefix("id=")
    fixture.present(ask)
    fixture.pass_()
    row = fixture.row(ask)
    assert row["text"] == private_text and row["source_ref"] == private_source, row
    key = row["projection"]["binding"]["key"]
    request = json.loads((fixture.scratch / ("projection-" + key)).read_text())
    label = "Owner Task: Review the request in the originating conversation"
    assert request["text"] == label, request
    assert not any(field in request for field in ("reference", "draft", "options", "do", "evidence")), request
    assert request["default_stands_at_deadline"] is (form != "memory-decision"), request
    assert request["deadline"] == row["deadline"], request
    assert "default_stands_at_deadline" not in row, row
    assert "send_approval" not in row, row
    assert "recommend" not in request, request
    if form == "draft":
        assert request["send_approval"] is True, request
        assert row["recommend"] == "deny", row
        assert row["draft"]["text"] == draft_text and row["draft"]["recipient"] == recipient, row
        assert ask in {pending["id"] for pending in fixture.read("pending", "--to", "owner", "--due", "--unanswered")}
        fixture.call("resolve", "--id", ask, "--default", "--unanswered")
        exchange = fixture.read()
        assert [(event["by"], event["text"]) for event in exchange
                if event["kind"] == "answer" and event["re"] == ask] == [("default", "deny")], exchange
        assert all(pending["id"] != ask for pending in fixture.read("pending", "--to", "owner"))
    else:
        assert "send_approval" not in request, request
    for private in (private_text, private_source, draft_text, recipient, "memory-choice-a", "memory-choice-b"):
        assert private not in json.dumps(request), request


def projection_recovery(fixture):
    fixture.configure()
    keys = {}
    for state in ("existing", "missing"):
        ask = fixture.ask("--issue", "ENG-1", "--source-ref", state)
        key = str(uuid.uuid4())
        keys[state] = ask, key
        fixture.append("to-overseer.jsonl", {
            "id": ask + "-saved-key", "kind": "owner-projection", "re": ask,
            "at": "2026-01-01T00:00:00Z", "projection": {"key": key, "binding": None},
        })
    existing, existing_key = keys["existing"]
    missing, missing_key = keys["missing"]
    (fixture.scratch / ("projection-" + existing_key)).touch()
    fixture.call("resolve", "--id", existing)
    fixture.event(existing, "comment", "recovered-reply")
    unread = fixture.scratch / "recovery-unread"
    unread.write_text(missing_key)
    fixture.pass_("unread")
    recovered = fixture.row(existing)["projection"]["binding"]
    assert recovered is not None and recovered["issue_id"] == existing_key and recovered["completed"], recovered
    closure = json.loads((fixture.scratch / ("closed-" + existing_key)).read_text())
    assert (closure["id"], closure["key"], closure["binding"]["issue_id"]) == (existing, existing_key, existing_key)
    assert fixture.row(missing)["projection"]["cause"] == "issue-read-unavailable"
    unread.unlink()
    result = fixture.pass_()
    missing_projection = fixture.row(missing)["projection"]
    assert missing_projection == {"key": missing_key, "binding": None, "cause": None}, missing_projection
    assert not (fixture.scratch / ("projection-" + missing_key)).exists()
    effects = [json.loads(line) for line in result.stdout.splitlines()[:-1]]
    assert not any(effect.get("ask") == missing for effect in effects), effects
    late_reply, = [row for row in fixture.read() if row.get("delivery_id") == "linear:recovered-reply"]
    assert late_reply["late"] and late_reply["re"] == existing, late_reply
    calls = fixture.tracker_calls()
    assert calls.count("owner-ask recover") == 3 and "owner-ask reserve" not in calls and "owner-ask project" not in calls, calls
    assert calls.count("owner-ask close") == 1, calls
    print("existing projection recovered and closed, confirmed absence cleared the unread cause")


REPLACEMENT_CASES = (
    ("unpresented", "in-force"),
    ("keyed", "incomplete"),
    ("presented", "incomplete"),
    ("bound", "incomplete"),
    ("bound", "incomplete", "Replaced by a newer owner question.", True),
    ("bound", "incomplete", "Replaced by a newer owner question.", False),
    ("bound", "incomplete", "Replaced by a newer Owner Task.", False),
)


def replacement(fixture, state, expected, retained_reason=None, linked=True):
    fixture.configure()
    predecessor = fixture.ask()
    if state == "keyed":
        fixture.append("to-overseer.jsonl", {
            "id": "saved-key", "kind": "owner-projection", "re": predecessor,
            "at": "2026-01-01T00:00:00Z", "projection": {"key": str(uuid.uuid4()), "binding": None},
        })
    if state in ("presented", "bound"):
        fixture.present(predecessor)
    if state == "bound":
        lost = fixture.scratch / "project-lost"
        lost.touch()
        fixture.pass_("unread")
        key = fixture.row(predecessor)["projection"]["key"]
        assert fixture.row(predecessor)["projection"]["binding"] is None
        lost.unlink()
        fixture.pass_()
        assert fixture.row(predecessor)["projection"]["binding"]["issue_id"] == key
        assert len(list(fixture.scratch.glob("projection-" + key))) == 1

    result = fixture.call("ask", "--to", "owner", "--options", "first,both", "--reserved",
                          "--file", str(fixture.question), "--replaces", predecessor)
    following = result.stdout.strip().removeprefix("id=")
    assert f"lane-mail: replacement id={following} outcome={expected}" in result.stderr.splitlines(), result
    pending = {row["id"] for row in fixture.read("pending", "--to", "owner")}
    assert following in pending and (predecessor in pending) == (expected == "incomplete"), pending
    if expected == "in-force":
        close, = [row for row in fixture.read() if row["kind"] == "resolution" and row.get("re") == predecessor]
        assert close["replaced_by"] == following and close["reason"] == "Replaced by a newer Owner Task.", close
    if state == "bound":
        # A retained resolution can have been saved before the tracker close.
        if retained_reason:
            fixture.call("resolve", "--id", predecessor, "--delivery-id", "replacement:" + following,
                         "--reason", retained_reason, "--replaced-by", following)
        if linked:
            fixture.present(following)
        fixture.pass_()
        prior = fixture.row(predecessor)["projection"]["binding"]
        assert prior["completed"] is True
        close, = [row for row in fixture.read() if row["kind"] == "resolution" and row.get("re") == predecessor]
        expected_reason = retained_reason or "Replaced by a newer Owner Task."
        assert close["reason"] == expected_reason and close["replaced_by"] == following, close
        outcome = json.loads((fixture.scratch / ("closed-" + prior["key"])).read_text())
        if linked:
            replacement = fixture.row(following)["projection"]["binding"]
            assert replacement.get("completed") is not True
            label = "a newer owner question" if retained_reason == "Replaced by a newer owner question." else "a newer Owner Task"
            expected_outcome = f"Replaced by [{label}]({replacement['url']})."
        else:
            assert fixture.row(following).get("projection") is None
            expected_outcome = expected_reason
        assert outcome["outcome"] == expected_outcome and prior["url"] not in outcome["outcome"], outcome
        if not linked or retained_reason:
            return
        fixture.call("resolve", "--id", following)
        fixture.pass_()
        assert fixture.row(following)["projection"]["binding"]["completed"] is True
        repair = fixture.scratch / "needs-project"
        repair.write_text(following)
        calls = (fixture.scratch / "calls").read_text().splitlines().count("owner-ask project")
        fixture.pass_()
        repair.unlink()
        assert (fixture.scratch / "calls").read_text().splitlines().count("owner-ask project") == calls + 1
        assert fixture.row(following)["projection"]["binding"]["completed"] is True
        assert fixture.row(following)["projection"]["binding"]["outcome_id"] == "outcome-" + following


def record(fixture):
    linked = fixture.scratch / "linked"
    fixture.git("worktree", "add", "-q", "--detach", str(linked))
    first = fixture.ask("--issue", "ENG-1")
    task = fixture.call("ask", "--to", "owner", "--ask-type", "task", "--do", "Test the call",
                        "--evidence", "Report whether the other person could hear you", "--wait", "0",
                        "--issue", "ENG-1", "--blocks", "OPS-2", "--blocks", "PAT-3",
                        "--source-ref", "Call 7", "--file", str(fixture.question),
                        "--root", str(linked), cwd=linked).stdout.strip()[3:]
    fixture.append("to-overseer.jsonl", {"id": "legacy", "kind": "ask", "to": "owner",
                   "at": "2025-01-01T00:00:00Z", "text": "Older question."})
    assert fixture.row("legacy")["ask_type"] == "decision"
    task_row = fixture.row(task)
    assert task_row["ask_type"] == "task" and "options" not in task_row
    assert task_row["blocked_refs"] == ["OPS-2", "PAT-3"] and task_row["source_ref"] == "Call 7"
    fixture.present(task, "--reserved")
    assert fixture.row(first)["origin"] == task_row["origin"]
    assert not fixture.read("pending", "--to", "owner", "--due")
    fixture.call("resolve", "--id", task, "--default", expect=2)
    fixture.pass_("disabled")
    assert not (fixture.scratch / "calls").exists()

    fixture.git("worktree", "remove", str(linked))
    new_root = fixture.scratch / "moved"
    fixture.root.rename(new_root)
    fixture.root = new_root
    successor = fixture.ask("--replaces", first)
    assert fixture.row(successor)["origin"] == task_row["origin"]
    assert {row["id"] for row in fixture.read("pending", "--to", "owner")} == {task, successor, "legacy"}
    assert fixture.row(successor)["replaces"] == [{"id": first}]
    assert next(row for row in fixture.read() if row.get("re") == first and row["kind"] == "resolution")["replaced_by"] == successor

    clone = fixture.scratch / "separate"
    subprocess.run(["git", "clone", "-q", str(new_root), str(clone)], check=True)
    other = fixture.ask(cwd=clone)
    assert next(row for row in json.loads("[" + (clone / "tmp/lane-mail/overseer/to-overseer.jsonl")
                                         .read_text().strip() + "]") if row["id"] == other)["origin"] != task_row["origin"]

    def close(key):
        return fixture.call("resolve", "--id", task, "--text", str(fixture.answer),
                            "--delivery-id", key, "--sender", "owner").stdout
    with ThreadPoolExecutor(max_workers=2) as pool:
        receipts = list(pool.map(close, ("slack:one", "voice:two")))
    assert receipts[0] == receipts[1] == close("slack:one") == close("voice:two")
    exchange = [row for row in fixture.read() if row.get("re") == task]
    assert [row["kind"] for row in exchange] == ["answer", "resolution", "answer"], exchange
    assert exchange[1]["answer_id"] == exchange[0]["id"]
    assert exchange[2]["late"] and exchange[2]["ask_status"] == "closed"
    assert exchange[2]["owner_question"]["evidence"] == task_row["evidence"]
    fixture.call("send", "--re", task, "--sender", "owner", "--delivery-id", "slack:delegated",
                 "--presenter", "slack:fixture", "--file", str(fixture.answer))
    delegated = next(row for row in fixture.read() if row.get("delivery_id") == "slack:delegated")
    assert delegated["late"] and delegated["owner_question"]["reserved"]
    assert delegated["owner_question"]["ask_type"] == "task"
    assert delegated["owner_question"]["do"] == task_row["do"]
    assert delegated["owner_question"]["evidence"] == task_row["evidence"]

    interrupted = fixture.ask("--issue", "ENG-6")
    fixture.append("to-lane.jsonl", {"id": "first-answer", "kind": "answer", "re": interrupted,
                   "at": "2026-01-01T00:00:00Z", "from": "owner", "by": "text",
                   "answer_source": "resolve", "delivery_id": "talk:interrupted", "text": "Yes."})
    fixture.call("resolve", "--id", interrupted, "--text", str(fixture.answer),
                 "--delivery-id", "talk:interrupted")
    assert [row["kind"] for row in fixture.read() if row.get("re") == interrupted] == ["answer", "resolution"]

    fixture.configure()
    deadline = fixture.call("ask", "--to", "owner", "--file", str(fixture.question), "--issue", "ENG-3",
                            "--options", "first,both", "--recommend", "both", "--effect", "none", "--wait", "0"
                            ).stdout.strip()[3:]
    assert fixture.row(deadline)["owner_tracker_bound"]
    fixture.present(deadline)
    fixture.pass_()
    assert deadline in {row["id"] for row in fixture.read("pending", "--to", "owner", "--due", "--unanswered")}
    fixture.answer.write_text("What is included in the first release?\n")
    fixture.call("send", "--re", deadline, "--delivery-id", "slack:before-default", "--file", str(fixture.answer))
    result = fixture.call("resolve", "--id", deadline, "--default", "--unanswered", expect=2)
    assert result.stderr.startswith(f"lane-mail: answer-present={deadline} id=")
    assert deadline in {row["id"] for row in fixture.read("pending", "--to", "owner")}
    assert deadline not in {row["id"] for row in fixture.read("pending", "--to", "owner", "--due", "--unanswered")}
    fixture.answer.write_text("first\n")
    fixture.call("send", "--re", deadline, "--delivery-id", "slack:owner-choice", "--file", str(fixture.answer))
    fixture.call("resolve", "--id", deadline, "--default")
    fixture.pass_()
    terminal = fixture.row(deadline)["projection"]["binding"]
    outcome = json.loads((fixture.scratch / ("closed-" + terminal["key"])).read_text())
    assert outcome["outcome"] == "Accepted choice: first.", outcome
    torn_default = fixture.call("ask", "--to", "owner", "--file", str(fixture.question), "--issue", "ENG-4",
                                "--options", "first,both", "--recommend", "both", "--effect", "none", "--wait", "0"
                                ).stdout.strip()[3:]
    fixture.append("to-lane.jsonl", {"id": "fallback-answer", "kind": "answer", "re": torn_default,
                   "at": "2026-01-01T00:00:00Z", "from": "overseer", "by": "default",
                   "answer_source": "resolve", "text": "both"})
    assert torn_default in {row["id"] for row in fixture.read("pending", "--to", "owner", "--due", "--unanswered")}
    fixture.call("resolve", "--id", torn_default, "--default", "--unanswered")
    exchange = [row for row in fixture.read() if row.get("re") == torn_default]
    assert [row["kind"] for row in exchange] == ["answer", "resolution"]
    assert exchange[1]["answer_id"] == "fallback-answer"
    print("owner record, checkout identity, concurrent close and lost publication passed")


def answers(fixture):
    fixture.env["ORCH_OWNER_EMAIL"] = "owner@example.test"
    fixture.append("to-overseer.jsonl", {"id": "legacy", "kind": "ask", "to": "owner", "issue": "ENG-1",
                   "at": "2026-01-01T00:00:00Z", "text": "Old question.", "tracker_pending": True})
    fixture.append("to-overseer.jsonl", {"id": "legacy-tracker", "kind": "tracker-failed", "re": "legacy",
                   "at": "2026-01-01T00:00:00Z", "issue": "ENG-1", "cause": "mention", "text": ""})
    fixture.append("to-overseer.jsonl", {"id": "missing", "kind": "ask", "to": "owner", "issue": "MISSING-9",
                   "at": "2026-01-01T00:00:00Z", "tracker_posted": True, "tracker_comment": "gone", "text": "Missing."})
    comments = [
        {"id": "unconfirmed-question", "user_email": "bot@example.test", "body": "The original question."},
        {"id": "hand-read", "user_email": "owner@example.test", "body": "Already read.",
         "parent_id": "unconfirmed-question", "bot_actor_id": None},
        {"id": "other", "user_email": "stranger@example.test", "body": "Ignore.",
         "parent_id": "unconfirmed-question", "bot_actor_id": None},
        {"id": "adapter", "user_email": "owner@example.test", "body": "Owner ask outcome.",
         "owner_ask_outcome": True, "bot_actor_id": None},
        {"id": "similar", "user_email": "owner@example.test", "body": "Owner ask outcome.", "bot_actor_id": None},
        {"id": "bot-comment", "user_email": "owner@example.test", "body": "Automated reply.",
         "parent_id": "unconfirmed-question", "bot_actor_id": "fixture-bot"},
        {"id": "unread-actor", "user_email": "owner@example.test", "body": "Unconfirmed reply.",
         "parent_id": "unconfirmed-question"},
    ]
    for position, comment in enumerate(comments):
        comment["created_at"] = f"2026-01-0{position + 1}T00:00:00Z"
    comments_file = fixture.scratch / "legacy-comments"
    comments_file.write_text(json.dumps({"ENG-1": comments}))
    fixture.call("send", "--re", "legacy", "--sender", "owner", "--delivery-id", "linear:hand-read",
                 "--file", str(fixture.answer))
    resolved_answer = next(row for row in fixture.read() if row.get("delivery_id") == "linear:hand-read")
    fixture.call("resolve", "--id", "legacy", "--answer-id", resolved_answer["id"])
    settlement_lost = fixture.scratch / "settlement-lost"
    settlement_lost.touch()
    fixture.pass_("unread")
    assert fixture.row("legacy").get("legacy_settlement") is None
    settlement_lost.unlink()
    result = fixture.pass_()
    assert "closed with no answer" not in result.stdout + result.stderr
    assert "hand-read" not in result.stdout
    assert fixture.row("legacy")["legacy_comment"] == "unconfirmed-question"
    assert fixture.row("legacy")["legacy_settlement"] == {
        "comment_id": "unconfirmed-question", "outcome_id": "outcome-unconfirmed-question"}
    settled = (fixture.scratch / "settled-unconfirmed-question").read_text()
    assert "closed with no answer" not in settled
    deliveries = {row.get("delivery_id") for row in fixture.read()}
    assert "linear:similar" in deliveries
    assert deliveries.isdisjoint({"linear:adapter", "linear:other", "linear:bot-comment", "linear:unread-actor"})
    passes = (fixture.scratch / "calls").read_text().splitlines()
    assert [line for line in passes if line.startswith("comments bulk-list")] == [
        "comments bulk-list ENG-1 MISSING-9 --format=safe", "comments bulk-list ENG-1 --format=safe"] * 2
    assert passes.count("owner-ask settle-legacy") == 2
    comments.append({"id": "late", "user_email": "owner@example.test", "body": "Later words.",
                     "parent_id": "unconfirmed-question", "created_at": "2026-01-08T00:00:00Z", "bot_actor_id": None})
    comments_file.write_text(json.dumps({"ENG-1": comments}))
    fixture.pass_()
    fixture.pass_()
    late = [row for row in fixture.read() if row.get("delivery_id") == "linear:late"]
    assert len(late) == 1 and late[0]["re"] == "legacy" and late[0]["late"]
    assert late[0]["owner_question"]["text"] == "Old question."

    fixture.configure()
    bare = fixture.ask("--issue", "ENG-1", "--blocks", "OPS-2")
    filtered = fixture.ask("--issue", "ENG-1", "--blocks", "OPS-3")
    fixture.present(bare)
    fixture.present(filtered)
    fixture.pass_()
    fixture.event(bare, "bare_close", "bare", current=True, candidate_ids=[])
    fixture.event(filtered, "comment", "candidate", text="Only the first can ship.\n" * 6000)
    fixture.event(filtered, "bare_close", "with-answer", current=True, candidate_ids=["linear:candidate"])
    fixture.pass_()
    fixture.pass_()
    rows = fixture.read()
    assert len([row for row in rows if row.get("owner_followup") == "clarification"]) == 1
    assert fixture.row(bare)["clarification"]["cause"] == "closed-without-answer"
    assert fixture.row(filtered)["clarification"]["cause"] == "awaiting-answer-review"
    candidate = next(row for row in rows if row.get("delivery_id") == "linear:candidate")
    assert candidate["text"] == "Only the first can ship.\n" * 6000
    assert {bare, filtered} <= {row["id"] for row in fixture.read("pending", "--to", "owner")}
    fixture.call("resolve", "--id", filtered, "--answer-id", candidate["id"], "--reason", "Approved first release.")
    lost = fixture.scratch / "close-lost"
    lost.touch()
    fixture.pass_("unread")
    assert fixture.row(filtered)["projection"]["binding"].get("completed") is not True
    lost.unlink()
    fixture.pass_()
    fixture.pass_()
    assert fixture.row(filtered)["projection"]["binding"]["completed"] is True
    assert fixture.row(bare)["projection"]["binding"].get("completed") is not True
    writes = (fixture.scratch / "calls").read_text().splitlines()
    assert writes.count("owner-ask restore") == 2
    assert writes.count("owner-ask close") == 2
    peer = fixture.ask("--issue", "ENG-2")
    fixture.present(peer)
    fixture.pass_()
    fixture.call("resolve", "--id", peer)
    fixture.event(filtered, "comment", "peer-late", text="A separate owner reply.")
    conflict = fixture.scratch / "binding-failed"
    conflict.write_text(bare)
    fixture.pass_("unread")
    assert fixture.row(bare)["projection"]["import_cause"] == "binding-conflict"
    assert fixture.row(peer)["projection"]["binding"]["completed"] is True
    assert any(row.get("delivery_id") == "linear:peer-late" for row in fixture.read())
    conflict.unlink()
    fixture.pass_()
    assert "import_cause" not in fixture.row(bare)["projection"]
    fixture.call("resolve", "--id", bare)
    (fixture.scratch / "events-unread").touch()
    fixture.pass_("unread")
    assert fixture.row(bare)["projection"]["binding"]["completed"] is True
    print("legacy alias, hand-read retry, bare close, late reply and lost close passed")


if __name__ == "__main__":
    mode, root, bash = sys.argv[1:]
    root = Path(root)
    if mode == "record":
        for case in PROJECTION_CASES:
            with tempfile.TemporaryDirectory(dir=root / "tmp") as scratch:
                projection_presentation(Fixture(Path(scratch), root, bash), *case)
                print(f"owner projection presentation: {case[0]} passed")
        for form in ("draft", "memory-decision", "memory-recommended"):
            with tempfile.TemporaryDirectory(dir=root / "tmp") as scratch:
                private_projection(Fixture(Path(scratch), root, bash), form)
                print(f"private owner projection: {form} passed")
        for case in REPLACEMENT_CASES:
            with tempfile.TemporaryDirectory(dir=root / "tmp") as scratch:
                replacement(Fixture(Path(scratch), root, bash), *case)
                print(f"owner replacement: {case} passed")
        with tempfile.TemporaryDirectory(dir=root / "tmp") as scratch:
            projection_recovery(Fixture(Path(scratch), root, bash))
    with tempfile.TemporaryDirectory(dir=root / "tmp") as scratch:
        {"record": record, "answers": answers}[mode](Fixture(Path(scratch), root, bash))
