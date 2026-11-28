"""Observe owner ask and close writes against a refusing, stateful tracker.

A comment create the tracker accepts runs the real linear package against a
fake Linear endpoint, so the stored comment is the body that package sends.
"""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


REPO = Path(__file__).resolve().parents[4]
DELETE_REFUSED = {"success": False, "identifier": None, "url": None, "data": {"success": False}}


def tracker_reply(id, parent, body):
    return {"id": id, "parent_id": parent, "body": body, "user_email": "owner@example.test",
            "created_at": "2026-11-22T23:59:00Z"}


def mailbox_rows(result):
    return [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]


TRACKER = r'''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import subprocess
import sys

root = Path(os.environ["TRACKER_CASE"])
args = sys.argv[1:]
state = root / "item.json"
item = json.loads(state.read_text())
with (root / "calls.jsonl").open("a") as out:
    out.write(json.dumps(args) + "\n")
row = os.environ["TRACKER_ROW"]
comments_path = root / "comments.json"
comments = json.loads(comments_path.read_text())
question_id = root / "question-id"
threads_path = root / "threads.json"
threads = json.loads(threads_path.read_text())
if args[:2] == ["users", "list"]:
    print(json.dumps([{"id": "owner", "name": "Owner Person", "email": "owner@example.test",
                       "display_name": "owner.person"}]))
elif args[:2] == ["teams", "keys"]:
    print(json.dumps({"urlKey": "workspace", "keys": ["KEN"]}))
elif args[:2] == ["graphql", "--query"] and args[2].startswith("query OwnerTracker("):
    if row == "rollback-read" and (root / "comment-attempted").exists():
        print("tracker: refused=rollback-read", file=sys.stderr)
        sys.exit(1)
    print(json.dumps({"issue": {
        "description": item["description"],
        "assignee": {"id": "owner" if item["assignee"] == "Owner Person" else "someone-else",
                     "name": item["assignee"]} if item["assignee"] else None,
        "labels": {"pageInfo": {"hasNextPage": False},
                   "nodes": [{"name": label} for label in item["labels"]]}}}))
elif args[:3] in (["comments", "owner-questions", "--id"], ["comments", "owner-questions", "--prefix"]):
    # The real package reserves the ID; the case keeps it to build the
    # description the ask writes.
    sent = subprocess.run([os.environ["TRACKER_BASH"], os.environ["TRACKER_LINEAR"], *args],
                          capture_output=True, text=True, env={"PATH": os.environ["PATH"], "HOME": str(root)})
    if sent.returncode == 0 and args[2] == "--id":
        (root / "reserved-id").write_text(json.loads(sent.stdout))
    sys.stdout.write(sent.stdout)
    sys.stderr.write(sent.stderr)
    sys.exit(sent.returncode)
elif args[:2] == ["comments", "owner-questions"]:
    if (root / "questions-unread").exists():
        print("tracker: refused=questions-read", file=sys.stderr)
        sys.exit(1)
    ruled = {row["parent_id"] for row in threads if row.get("ruling")}
    print(json.dumps([{"id": row["id"], "reserved": True, "legacy_asks": []}
                      for row in threads if row.get("ruling") is False and row["id"] not in ruled]))
elif args[:2] == ["comments", "create"] or args[:2] == ["comments", "bulk-list"]:
    pending = root / "during-create.json"
    if "--owner-question" in args and pending.exists():
        repair = json.loads(pending.read_text())
        pending.unlink()
        subprocess.run(repair["args"], cwd=repair["cwd"], env=repair["env"], check=True,
                       capture_output=True, text=True, timeout=15)
        (root / "in-flight-proof.json").write_text(json.dumps(
            {"before": item, "after": json.loads(state.read_text()), "threads": threads}))
    if row in ("comment-failed", "comment-refused", "comment-preexisting", "comment-label-edit", "comment-edited", "rollback-read", "rollback-failed") and not (root / "closing").exists():
        (root / "comment-attempted").touch()
        if row == "comment-failed":
            (root / "at-comment-refusal.json").write_text(json.dumps(item))
        if row == "comment-edited":
            item["description"] = json.loads((root / "later-description.json").read_text())
            state.write_text(json.dumps(item))
        if row == "comment-label-edit":
            item["labels"].remove("removed-later")
            item["labels"].append("added-later")
            state.write_text(json.dumps(item))
        if row == "comment-refused":
            print(json.dumps({"success": False, "data": {"success": False, "comment": None}}))
            sys.exit(0)
        print("tracker: refused=comment", file=sys.stderr)
        sys.exit(1)
    sent = subprocess.run([os.environ["TRACKER_BASH"], os.environ["TRACKER_LINEAR"], *args],
                          capture_output=True, text=True,
                          env={"PATH": os.environ["TRACKER_CURL_DIR"] + os.pathsep + os.environ["PATH"],
                               "HOME": str(root), "TRACKER_CASE": str(root),
                               "LINEAR_API_KEY_OVERRIDE": "stub", "KENDEX_USER_EMAIL": "",
                               "LINEAR_REQUIRE_REACH": ""})
    sys.stdout.write(sent.stdout)
    sys.stderr.write(sent.stderr)
    sys.exit(sent.returncode)
elif args[:2] == ["graphql", "--query"] and args[2].startswith("query OwnerTrackerComment("):
    if row == "mention-unread":
        print("tracker: refused=mention-read", file=sys.stderr)
        sys.exit(1)
    # Only the saved comment exists: any other id reads as Linear's null.
    if json.loads(args[args.index("--variables") + 1]) != {"id": question_id.read_text()}:
        print(json.dumps({"comment": None}))
        sys.exit(0)
    # Linear's bodyData for the saved comment: the owner's mention is a
    # suggestion_userMentions node carrying the owner's user id.
    node = {"type": "suggestion_userMentions", "attrs": {"id": "owner", "label": "owner.person"}}
    if row in ("mention-missing", "delete-refused"):
        node = {"type": "text", "text": comments[-1].splitlines()[0]}
    elif row == "mention-other":
        node = {"type": "suggestion_userMentions", "attrs": {"id": "someone-else", "label": "someone.else"}}
    doc = {"type": "doc", "content": [{"type": "paragraph", "content": [node]}]}
    print(json.dumps({"comment": {"bodyData": json.dumps(doc)}}))
elif args[:2] == ["comments", "delete"] and args[2] == question_id.read_text():
    if row == "delete-refused":
        print(os.environ["TRACKER_DELETE_REFUSED"])
        sys.exit(0)
    comments_path.write_text(json.dumps(comments[:-1]))
    threads_path.write_text(json.dumps([thread for thread in threads if thread["id"] != args[2]]))
    print(json.dumps({"success": True}))
elif args[:2] == ["issues", "update"]:
    if "--assignee" in args and (root / "repair-blocked").exists():
        print("tracker: refused=assign", file=sys.stderr)
        sys.exit(1)
    if "--description" in args and (root / "synced").exists():
        print("linear: refused=synced-description issue=KEN-7 github=acme/app#7 override=--synced-description", file=sys.stderr)
        sys.exit(1)
    if row == "label-failed" and "--labels" in args and not (root / "closing").exists():
        print("tracker: refused=write", file=sys.stderr)
        sys.exit(1)
    if row == "rollback-failed" and (root / "comment-attempted").exists() and not (root / "closing").exists():
        print("tracker: refused=rollback-update", file=sys.stderr)
        sys.exit(1)
    hook = root / "before-clear.json"
    if hook.exists() and json.loads(hook.read_text())["flag"] in args:
        child = json.loads(hook.read_text())
        hook.unlink()
        published = subprocess.run(child["args"], cwd=child["cwd"], env=child["env"],
                                   capture_output=True, text=True, check=True, timeout=15)
        (root / "new-ask-id").write_text(published.stdout.split("=", 1)[1].strip())
        item = json.loads(state.read_text())
    for flag, field in (("--description", "description"), ("--assignee", "assignee")):
        if flag in args:
            item[field] = args[args.index(flag) + 1]
    if "--assignee" in args:
        item["assignee"] = "Owner Person"
    if "--clear-assignee" in args:
        item["assignee"] = ""
    if "--labels" in args:
        item["labels"] = args[args.index("--labels") + 1].split(",")
    if "--clear-labels" in args:
        item["labels"] = []
    state.write_text(json.dumps(item))
    print("{}")
elif args[:2] == ["issues", "bulk-get"]:
    print(json.dumps([{"id": ref, "uuid": "uuid-" + ref} for ref in args[2:] if not ref.startswith("--")]))
elif args[:2] == ["issues", "list"]:
    print(json.dumps([dict(id="KEN-7", uuid="uuid-KEN-7", **item)]
                     if item["assignee"] == "Owner Person" and "owner-gated" in item["labels"] else []))
elif args[:2] == ["comments", "react"]:
    print(json.dumps({"success": True, "data": {"reaction": {"emoji": "eyes"}}}))
elif args[:2] == ["graphql", "--query"] and args[2].startswith(("query OwnerItem(", "query OwnerAskItem(")):
    print(json.dumps({"issue": {"identifier": "KEN-7", "description": item["description"],
                               "assignee": {"name": item["assignee"]} if item["assignee"] else None}}))
else:
    sys.exit(1)
'''

# Linear's GraphQL endpoint as the real package reaches it through curl: a
# comment create stores the body it was sent.
CURL = r'''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

data = next(line[len("data = "):] for line in sys.stdin.read().splitlines() if line.startswith("data = "))
payload = json.loads(json.loads(data))
root = Path(os.environ["TRACKER_CASE"])
threads_path = root / "threads.json"
threads = json.loads(threads_path.read_text())
if payload["query"].startswith("query IssueRefs("):
    nodes = [{"id": row["id"], "body": row["body"], "createdAt": row["created_at"],
              "user": {"name": "Participant", "email": row["user_email"]},
              "parent": {"id": row["parent_id"]} if row["parent_id"] else None} for row in threads]
    page = {"hasNextPage": False, "endCursor": None}
    issue = {"id": "uuid-KEN-7", "identifier": "KEN-7", "comments": {"nodes": nodes, "pageInfo": page}}
    print(json.dumps({"data": {"issues": {"nodes": [issue], "pageInfo": page}}}) + "___HTTP_CODE___200", end="")
    sys.exit(0)
if payload["query"].startswith("query GetIssue("):
    print(json.dumps({"data": {"issue": {"id": "uuid-KEN-7"}}}) + "___HTTP_CODE___200", end="")
    sys.exit(0)
if not payload["query"].lstrip().startswith("mutation CreateComment"):
    print(json.dumps({"errors": [{"message": "unexpected fixture query"}]}) + "___HTTP_CODE___200", end="")
    sys.exit(0)
comments_path = root / "comments.json"
question = payload["variables"]["input"]
body = question["body"]
parent = question.get("parentId")
if parent is None:
    (root / "question-id").write_text(question["id"])
    comments_path.write_text(json.dumps(json.loads(comments_path.read_text()) + [body]))
threads.append({"id": question["id"], "parent_id": parent, "body": body,
                "ruling": parent is not None, "user_email": "app@example.test",
                "created_at": f"2026-11-22T00:{len(threads):02}:00Z"})
threads_path.write_text(json.dumps(threads))
comment = {"id": question["id"], "body": body, "createdAt": "2026-11-22T00:00:00Z",
           "updatedAt": "2026-11-22T00:00:00Z", "user": {"name": "App", "email": "app@example.test"},
           "issue": {"identifier": "KEN-7", "updatedAt": "2026-11-22T00:00:00Z"}}
print(json.dumps({"data": {"commentCreate": {"success": True, "comment": comment}}}) + "___HTTP_CODE___200", end="")
'''


def run(source, scratch, bash, only=None):
    facts = {"unposted": True, "notice": True, "posted": True, "close_untracked": True,
             "retained_error": True, "comments": True, "rollback_owned": True,
             "rollback_unowned": True, "rollback_notice": True, "comment_refused": True,
             "rollback_labels": True, "comment_form": True, "mention": True,
             "comment_delete": True, "rollback_pair": True, "cross_project": True,
             "repair_refusal": True, "rollback_roots": True}
    if only in (None, "rollback-roots"):
        facts["rollback_roots"] = rollback_roots(scratch, bash, source)
    if only == "rollback-roots":
        return facts
    # One copy of the real linear scripts, with no orch beside it, so its
    # attribution line reads unknown rather than this checkout's session.
    linear = Path(tempfile.mkdtemp(dir=scratch)) / "linear"
    shutil.copytree(REPO / "skills/linear/scripts", linear / "scripts")
    curl_dir = linear / "bin"
    curl_dir.mkdir()
    (curl_dir / "curl").write_text(CURL)
    (curl_dir / "curl").chmod(0o755)
    for row, posted in (("label-failed", False), ("comment-failed", False),
                        ("comment-edited", False), ("rollback-read", False),
                        ("rollback-failed", False), ("posted", True), ("publish-first", True),
                        ("late-label", True), ("late-assignee", True), ("late-synced", True), ("repair-refused", True),
                        ("comment-refused", False), ("comment-preexisting", False),
                        ("comment-label-edit", False), ("mention-missing", False),
                        ("mention-other", False), ("mention-unread", False),
                        ("delete-refused", False)):
        if only is not None and row != only:
            continue
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            scripts = root / ".agents/skills/mailbox/scripts"
            shutil.copytree(source / "scripts", scripts)
            tracker = root / ".agents/skills/linear/scripts/linear.sh"
            tracker.parent.mkdir(parents=True)
            tracker.write_text(TRACKER)
            tracker.chmod(0o755)
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
                subprocess.run(["git", "-C", str(root), "config", key, value], check=True)
            # A previous ask can own the opening formatted action.
            body = "The issue keeps its purpose.\r\n\r\nOriginal body.\n\n"
            original = "**Outcome, what you do:** Preserve the original purpose\n\n" + body if not posted else body
            later = "A later edit keeps its own purpose.\r\n\r\nKeep these bytes.\n\n"
            (root / "later-description.json").write_text(json.dumps(later))
            # A preexisting owner label stands with no ask open on the item.
            labels = ["owner-gated", "skills"] if row == "comment-preexisting" else ["skills"]
            if row == "comment-label-edit":
                labels.append("removed-later")
            item = {"description": original, "labels": labels, "assignee": ""}
            state = root / "item.json"
            state.write_text(json.dumps(item))
            comments_path = root / "comments.json"
            previous_comments = ["An existing comment stays."]
            comments_path.write_text(json.dumps(previous_comments))
            (root / "threads.json").write_text("[]")
            message = root / "question"
            message.write_text("Approve the change?\n")
            env = {"PATH": os.environ["PATH"], "HOME": str(root), "TMPDIR": str(root),
                   "TRACKER_CASE": str(root), "TRACKER_ROW": row, "TRACKER_BASH": bash,
                   "TRACKER_LINEAR": str(linear / "scripts/linear.sh"), "TRACKER_CURL_DIR": str(curl_dir),
                   "TRACKER_DELETE_REFUSED": json.dumps(DELETE_REFUSED),
                   "ORCH_OWNER_EMAIL": "owner@example.test", "ORCH_OWNER_ASK_LABEL": "owner-gated"}
            env.update({key: str(root / key) for key in
                        ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME")})
            mail = [bash, str(scripts / "lane-mail")]

            def invoke(*args):
                result = subprocess.run([*mail, *args], cwd=root, env=env, capture_output=True,
                                        text=True, timeout=15)
                assert result.returncode == 0, (row, args, result.stderr)
                return result

            ask = invoke("ask", "--item", "overseer", "--to", "owner", "--issue", "KEN-7",
                         "--do", "Approve change", "--wait", "5", "--options", "approve,hold",
                         "--recommend", "approve", "--effect", "none", "--file", str(message))
            ask_id = ask.stdout.strip().split("=", 1)[1]
            reserved = (root / "reserved-id").read_text()
            written = ("**Owner, what you do:** Approve change `Owner question: " + reserved + "`\n\n"
                       + body)
            pending = json.loads(invoke("pending", "--item", "overseer", "--to", "owner").stdout)
            after_ask = json.loads(state.read_text())
            after_comments = json.loads(comments_path.read_text())
            if posted:
                facts["comments"] &= after_comments[:1] == previous_comments and len(after_comments) == 2
                lines = after_comments[-1].splitlines()
                # Linear turns the profile URL into a mention of the owner.
                facts["comment_form"] &= (len(after_comments) == 2
                    and lines[0] == "https://linear.app/workspace/profiles/owner.person"
                    and "Approve the change?" in lines and pending["deadline"] in after_comments[-1]
                    and any(line.startswith("Reply to this comment") for line in lines)
                    and lines[-1] == "Requested by the " + root.name + " overseer"
                    and ask_id not in after_comments[-1] and "ask=" not in after_comments[-1])
            elif row == "delete-refused":
                facts["comments"] &= after_comments[:1] == previous_comments and len(after_comments) == 2
            else:
                facts["comments"] &= after_comments == previous_comments
            if row in ("comment-failed", "comment-refused", "comment-preexisting", "comment-label-edit",
                       "mention-missing", "mention-other", "mention-unread", "delete-refused"):
                facts["rollback_owned"] &= original != written and after_ask["description"] == original
                expected_labels = ["added-later", "skills"] if row == "comment-label-edit" else ["skills"]
                facts["rollback_labels"] &= after_ask["labels"] == expected_labels
                if row == "comment-refused":
                    response_file = Path(ask.stderr.partition("error-file=")[2].strip())
                    facts["comment_refused"] &= (pending["tracker_posted"] is False
                        and "cause=comment" in ask.stderr and response_file.is_file()
                        and json.loads(response_file.read_text()) == {"success": False,
                            "data": {"success": False, "comment": None}})
                if row.startswith("mention-"):
                    # A saved comment that does not show the owner's mention
                    # is refused by its key, recorded failed and settled in place.
                    cause = "mention-read" if row == "mention-unread" else "mention"
                    keyed = "lane-mail: tracker-unwritten issue=KEN-7 cause=" + cause
                    diagnostics = ask.stderr.splitlines()
                    if row != "mention-unread":
                        refused = keyed in diagnostics
                    else:
                        retained = [Path(line.split("error-file=", 1)[1]) for line in diagnostics
                                    if line.startswith(keyed + " error-file=")]
                        refused = (len(retained) == 1
                                   and retained[0].read_bytes() == b"tracker: refused=mention-read\n")
                    box = (root / "tmp/lane-mail/overseer/to-overseer.jsonl").read_text().splitlines()
                    facts["mention"] &= (refused and pending["tracker_posted"] is False
                        and pending.get("tracker_cause") == cause
                        and not any(json.loads(line).get("kind") == "tracker-posted" for line in box))
                if row == "delete-refused":
                    prefix = "lane-mail: tracker-unwritten issue=KEN-7 cause=comment-delete error-file="
                    retained = [Path(line[len(prefix):]) for line in ask.stderr.splitlines() if line.startswith(prefix)]
                    facts["comment_delete"] &= (len(retained) == 1
                        and json.loads(retained[0].read_text()) == DELETE_REFUSED
                        and pending["tracker_posted"] is False)
            elif row == "comment-edited":
                facts["rollback_unowned"] &= (after_ask["description"] == later
                    and after_ask["labels"] == ["skills"]
                    and "cause=rollback-unowned" in ask.stderr)
            elif row in ("rollback-read", "rollback-failed"):
                diagnostics = ask.stderr.splitlines()
                retained = {}
                for line in diagnostics:
                    if "error-file=" in line:
                        category = line.split("cause=", 1)[1].split(" ", 1)[0]
                        retained[category] = Path(line.split("error-file=", 1)[1]).read_bytes()
                cause = "rollback-read" if row == "rollback-read" else "rollback-update"
                # The owner gate's refused rollback is the one notice that the
                # item still carries the owner label and assignee.
                gate = "rollback-labels-read" if row == "rollback-read" else "rollback-assign"
                facts["rollback_notice"] &= (after_ask["description"] == written
                    and retained.get("comment") == b"tracker: refused=comment\n"
                    and retained.get(cause) == ("tracker: refused=" + cause + "\n").encode()
                    and retained.get(gate) == ("tracker: refused=" + cause + "\n").encode())
            # A failed post whose rollback the tracker takes leaves the item
            # with neither the owner label nor the owner assignee, a question
            # comment it could not delete included.
            if row in ("comment-failed", "comment-refused", "comment-preexisting", "comment-label-edit",
                       "comment-edited", "mention-missing", "mention-other", "mention-unread", "delete-refused"):
                facts["rollback_pair"] &= ("owner-gated" not in after_ask["labels"]
                                           and after_ask["assignee"] == "")
            if not posted:
                facts["unposted"] &= pending["tracker_posted"] is False
                if row in ("label-failed", "comment-failed"):
                    facts["unposted"] &= after_ask == item
                facts["notice"] &= "tracker-unwritten issue=KEN-7 cause=" in ask.stderr
            else:
                # The action line names the question the ask posted under.
                facts["posted"] &= (pending["tracker_posted"] is True and after_ask["description"] == written
                    and pending["tracker_comment"] == reserved
                    and after_ask["labels"] == ["owner-gated", "skills"] and after_ask["assignee"] == "Owner Person")
            if row == "label-failed":
                error_path = ask.stderr.partition("error-file=")[2].strip()
                error_file = Path(error_path) if error_path else None
                facts["retained_error"] &= (error_file is not None and error_file.is_file()
                    and error_file.read_bytes() == b"tracker: refused=write\n")
            before_close = json.loads(state.read_text())
            calls = (root / "calls.jsonl").read_bytes()
            (root / "closing").touch()
            invoke("resolve", "--item", "overseer", "--id", ask_id, "--text", str(message))
            after_close = json.loads(state.read_text())
            if row == "label-failed":
                facts["retained_error"] &= (error_file is not None and error_file.is_file()
                    and error_file.read_bytes() == b"tracker: refused=write\n")
            # The asking overseer's watch owns a closed ask's tracker marks:
            # the close writes no description, label or question comment,
            # posted or not. Its only tracker calls are the comments read of
            # the ask's item and an eyes mark per owner comment it marks.
            closing = [json.loads(line) for line in (root / "calls.jsonl").read_bytes()[len(calls):].splitlines()]
            facts["close_untracked"] &= (after_close == before_close
                and all(args[:3] == ["comments", "bulk-list", "KEN-7"] or args[:2] == ["comments", "react"]
                        for args in closing))
            if row == "publish-first" or row.startswith("late-") or row == "repair-refused":
                facts["repair_refusal" if row == "repair-refused" else "cross_project"] &= cross_project(
                    root, mail, env, tracker, message, row, ask_id, reserved, body)
    return facts


def independent_checkout(root, env, name="other-project"):
    other = root / name
    subprocess.run(["git", "init", "-q", str(other)], check=True)
    for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
        subprocess.run(["git", "-C", str(other), "config", key, value], check=True)
    other_env = {**env, "HOME": str(other), "TMPDIR": str(other), "TRACKER_ROW": "posted"}
    other_env.update({key: str(other / key) for key in
                      ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME")})
    return other, other_env


def cross_project(root, mail, env, tracker, message, order, old_ask, old_question, body):
    """Publish on the same tracker from a second Git root during the old close."""
    state = root / "item.json"
    threads_path = root / "threads.json"
    before = json.loads(threads_path.read_text())
    older_reply = tracker_reply("older-reply", old_question, "Prior clarification")
    threads_path.write_text(json.dumps([*before, older_reply]))
    subprocess.run([str(tracker), "comments", "create", "KEN-7", "--parent", old_question,
                    "--owner-ruling", "--no-attribution", "--body", "This question closed with no answer."],
                   env=env, check=True, capture_output=True, text=True, timeout=15)
    other, other_env = independent_checkout(root, env)
    synced = order == "late-synced"
    if synced:
        (root / "synced").touch()
    new_ask = [*mail, "ask", "--item", "overseer", "--to", "owner", "--issue", "KEN-7",
               "--do", "Review the newer change", "--wait", "5", "--options", "approve,hold",
               "--recommend", "approve", "--effect", "none", "--file", str(message)]
    if order == "publish-first":
        posted = subprocess.run(new_ask, cwd=other, env=other_env, check=True, capture_output=True,
                                text=True, timeout=15)
        new_ask_id = posted.stdout.strip().split("=", 1)[1]
    else:
        (root / "before-clear.json").write_text(json.dumps(
            {"flag": "--clear-assignee" if order in ("late-assignee", "repair-refused") else "--labels",
             "args": new_ask, "cwd": str(other), "env": other_env}))
    gate = subprocess.run([*mail, "owner-gate", "--item", "overseer", "--id", old_ask],
                          cwd=root, env=env, check=True, capture_output=True, text=True, timeout=20)
    if order != "publish-first":
        new_ask_id = (root / "new-ask-id").read_text()
    question = (root / "question-id").read_text()
    new_reply = tracker_reply("newer-reply", question, "Answer only the new question")
    threads = json.loads(threads_path.read_text())
    threads_path.write_text(json.dumps([*threads, new_reply]))
    item = json.loads(state.read_text())
    if order in ("late-assignee", "repair-refused"):
        assert item["assignee"] == "" and "owner-gated" in item["labels"], (order, item)
    elif order.startswith("late-"):
        assert "owner-gated" not in item["labels"] and item["assignee"] == "Owner Person", (order, item)
    before_repair = len((root / "calls.jsonl").read_bytes())
    if order == "repair-refused":
        (root / "repair-blocked").touch()
    result = subprocess.run([*mail, "owner-answers", "--item", "overseer"], cwd=other, env=other_env,
                            check=True, capture_output=True, text=True, timeout=20)
    seen = [(r["comment"], r["ask"]) for r in mailbox_rows(result) if r["kind"] == "delivered"]
    updates = [json.loads(line) for line in
               (root / "calls.jsonl").read_bytes()[before_repair:].splitlines()]
    marker = f"**Owner, what you do:** Review the newer change `Owner question: {question}`\n\n"
    if order == "repair-refused":
        return (result.stdout.splitlines()[-1] == "owner-answers: read=read"
                and "cause=repair-assign" in result.stderr
                and seen == [(new_reply["id"], new_ask_id)]
                and json.loads(state.read_text()) == item)
    return (
        gate.stdout == "owner-gate: held=true\n"
        and result.stdout.splitlines()[-1] == "owner-answers: read=read"
        and json.loads(state.read_text()) == {"description": item["description"] if synced else marker + body,
                                             "labels": ["owner-gated", "skills"], "assignee": "Owner Person"}
        and (not synced or all("--description" not in call for call in updates))
        and json.loads(threads_path.read_text()) == [*threads, new_reply]
        and threads[:2] == [before[0], older_reply]
        and seen == [(new_reply["id"], new_ask_id)])


def action_window(root, bash, source=REPO / "skills/mailbox"):
    """Supply the stateful tracker and its two real mailboxes to the Rust watch."""
    scripts = root / ".agents/skills/mailbox/scripts"
    shutil.copytree(source / "scripts", scripts)
    tracker = root / ".agents/skills/linear/scripts/linear.sh"
    tracker.parent.mkdir(parents=True)
    tracker.write_text(TRACKER)
    tracker.chmod(0o755)
    linear = root / "linear"
    shutil.copytree(REPO / "skills/linear/scripts", linear / "scripts")
    curl_dir = linear / "bin"
    curl_dir.mkdir()
    (curl_dir / "curl").write_text(CURL)
    (curl_dir / "curl").chmod(0o755)
    newer = root / "other-project"
    for checkout in (root, newer):
        subprocess.run(["git", "init", "-q", str(checkout)], check=True)
        for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
            subprocess.run(["git", "-C", str(checkout), "config", key, value], check=True)

    def environment(checkout):
        env = {"PATH": os.environ["PATH"], "HOME": str(checkout), "TMPDIR": str(checkout),
               "TRACKER_CASE": str(root), "TRACKER_ROW": "posted", "TRACKER_BASH": bash,
               "TRACKER_LINEAR": str(linear / "scripts/linear.sh"), "TRACKER_CURL_DIR": str(curl_dir),
               "ORCH_OWNER_EMAIL": "owner@example.test", "ORCH_OWNER_ASK_LABEL": "owner-gated"}
        env.update({key: str(checkout / key) for key in
                    ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME")})
        return env

    body = "Preserve the original body.\n\n"
    (root / "item.json").write_text(json.dumps({"description": body, "labels": ["skills"], "assignee": ""}))
    (root / "comments.json").write_text("[]")
    (root / "threads.json").write_text("[]")
    message = root / "question"
    message.write_text("Approve the change?\n")
    mail = scripts / "lane-mail"

    def ask(action):
        return [bash, str(mail), "ask", "--item", "overseer", "--to", "owner", "--issue", "KEN-7",
                "--do", action, "--wait", "5", "--options", "approve,hold", "--recommend", "approve",
                "--effect", "none", "--file", str(message)]

    env = environment(root)
    old = subprocess.run(ask("Review the older change"), cwd=root, env=env, check=True,
                         capture_output=True, text=True, timeout=15)
    old_ask = old.stdout.strip().split("=", 1)[1]
    old_question = (root / "question-id").read_text()
    threads = root / "threads.json"
    clarification = tracker_reply("older-reply", old_question, "Prior clarification")
    clarification["user_email"] = "participant@example.test"
    threads.write_text(json.dumps([*json.loads(threads.read_text()), clarification]))
    (root / "before-clear.json").write_text(json.dumps(
        {"flag": "--description", "args": ask("Review the newer change"),
         "cwd": str(newer), "env": environment(newer)}))
    return {"mail": str(mail), "tracker": str(tracker), "newer": str(newer), "message": str(message),
            "env": env, "old_ask": old_ask, "old_question": old_question, "body": body}


def rollback_roots(scratch, bash, source):
    for arrived in ("before-baseline", "after-baseline", "settled-marker", "in-flight"):
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            fixture = action_window(root, bash, source)
            hook = root / "before-clear.json"
            newer = json.loads(hook.read_text())
            state = root / "item.json"
            if arrived == "in-flight":
                hook.unlink()
                (root / "during-create.json").write_text(json.dumps({
                    "args": [bash, fixture["mail"], "owner-answers", "--item", "overseer"],
                    "cwd": str(root), "env": fixture["env"]}))
                subprocess.run(newer["args"], cwd=newer["cwd"], env=newer["env"], check=True,
                               capture_output=True, text=True, timeout=20)
                proof = json.loads((root / "in-flight-proof.json").read_text())
                published = (root / "question-id").read_text()
                assert f"`Owner question: {published}`" in proof["before"]["description"]
                assert all(row["id"] != published for row in proof["threads"])
                assert proof["after"] == proof["before"] == json.loads(state.read_text())
                continue
            if arrived == "before-baseline":
                hook.unlink()
                subprocess.run(newer["args"], cwd=newer["cwd"], env=newer["env"], check=True,
                               capture_output=True, text=True, timeout=15)
            original = json.loads(state.read_text())
            third, env = independent_checkout(root, fixture["env"], "failed-project")
            args = newer["args"].copy()
            args[args.index("--do") + 1] = "Approve the failed attempt"
            if arrived == "settled-marker":
                settled = subprocess.run(args, cwd=third, env=env, check=True,
                                         capture_output=True, text=True, timeout=25)
                ask = settled.stdout.strip().split("=", 1)[1]
                stale = (root / "question-id").read_text()
                close_fixture_question(fixture, third, env, ask, stale)
            else:
                failed = subprocess.run(args, cwd=third, env={**env, "TRACKER_ROW": "comment-failed"},
                                        check=True, capture_output=True, text=True, timeout=25)
                assert "cause=comment" in failed.stderr
                refused = json.loads((root / "at-comment-refusal.json").read_text())
                assert "Approve the failed attempt `Owner question: " in refused["description"]
                stale = refused["description"].split("`Owner question: ", 1)[1].split("`", 1)[0]
            current = json.loads(state.read_text())
            threads = json.loads((root / "threads.json").read_text())
            if arrived == "before-baseline":
                assert current == original, (arrived, original, current)
            else:
                if arrived == "after-baseline":
                    assert current["description"] == fixture["body"], current
                    assert all(row["id"] != stale and row["parent_id"] != stale for row in threads)
                else:
                    assert f"`Owner question: {stale}`" in current["description"]
                    assert any(row.get("ruling") and row["parent_id"] == stale for row in threads)
                assert current["labels"] == original["labels"] and current["assignee"] == original["assignee"]
                verify_line_repair(fixture, root, newer, threads, stale, current)
    return True


def close_fixture_question(fixture, cwd, env, ask, question):
    subprocess.run([env["TRACKER_BASH"], fixture["mail"], "resolve", "--item", "overseer", "--id", ask],
                   cwd=cwd, env=env, check=True, capture_output=True, text=True, timeout=20)
    subprocess.run([fixture["tracker"], "comments", "create", "KEN-7", "--parent", question,
                    "--owner-ruling", "--no-attribution", "--body", "This question closed with no answer."],
                   cwd=cwd, env=env, check=True, capture_output=True, text=True, timeout=15)


def verify_line_repair(fixture, root, newer, threads, stale, before):
    state = root / "item.json"
    threads_path = root / "threads.json"
    old_question = fixture["old_question"]
    new_question, = [row["id"] for row in threads if row.get("ruling") is False
                     and row["id"] not in (old_question, stale)]
    new_ask = (root / "new-ask-id").read_text()
    reply = tracker_reply("newer-answer", new_question, "Approve only the newer change")
    newer_root = Path(newer["cwd"])

    def mailbox(cwd, env, *args):
        return subprocess.run([env["TRACKER_BASH"], fixture["mail"], *args], cwd=cwd,
                              env=env, check=True, capture_output=True, text=True, timeout=20)

    mailbox(root, fixture["env"], "owner-answers", "--item", "overseer")
    assert json.loads(state.read_text()) == before
    unread = root / "questions-unread"
    unread.touch()
    held = mailbox(newer_root, newer["env"], "owner-answers", "--item", "overseer")
    assert any(row.get("cause") == "questions-read" for row in mailbox_rows(held))
    assert json.loads(state.read_text()) == before
    unread.unlink()
    tied = [dict(row, created_at="2026-11-22T01:00:00Z")
            if row["id"] in (old_question, new_question) else row for row in threads]
    threads_path.write_text(json.dumps(tied))
    held = mailbox(newer_root, newer["env"], "owner-answers", "--item", "overseer")
    assert any(row.get("cause") == "question-binding" for row in mailbox_rows(held))
    assert json.loads(state.read_text()) == before
    threads_path.write_text(json.dumps([*threads, reply]))
    read = mailbox(newer_root, newer["env"], "owner-answers", "--item", "overseer")
    delivered = [(row["ask"], row["comment"]) for row in mailbox_rows(read) if row["kind"] == "delivered"]
    assert delivered == [(new_ask, reply["id"])]
    repaired = {**before, "description":
        f"**Owner, what you do:** Review the newer change `Owner question: {new_question}`\n\n{fixture['body']}"}
    assert json.loads(state.read_text()) == repaired

    for cwd, env, ask, question, held in (
        (root, fixture["env"], fixture["old_ask"], old_question, "true"),
        (newer_root, newer["env"], new_ask, new_question, "false"),
    ):
        close_fixture_question(fixture, cwd, env, ask, question)
        gate = mailbox(cwd, env, "owner-gate", "--item", "overseer", "--id", ask)
        assert gate.stdout == f"owner-gate: held={held}\n"
        if held == "true":
            assert json.loads(state.read_text()) == repaired
    assert json.loads(state.read_text()) == {**repaired, "labels": ["skills"], "assignee": ""}
    assert json.loads(threads_path.read_text())[:len(threads) + 1] == [*threads, reply]


if __name__ == "__main__":
    if sys.argv[1] == "action-window":
        print(json.dumps(action_window(Path(sys.argv[2]), sys.argv[3])))
    else:
        print(json.dumps(run(Path(sys.argv[1]), sys.argv[2], sys.argv[3], *sys.argv[4:])))
