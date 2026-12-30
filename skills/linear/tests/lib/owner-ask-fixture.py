#!/usr/bin/env python3
"""GraphQL transport fixture for the real Linear owner-ask command."""

import fcntl
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
import time
import uuid

TEAM = os.environ["LINEAR_OWNER_ASK_TEAM"]
PROJECT = os.environ["LINEAR_OWNER_ASK_PROJECT"]
WORKSPACE = "33333333-3333-4333-a333-333333333333"
OWNER = "44444444-4444-4444-a444-444444444444"
OPEN = {"id": "55555555-5555-4555-a555-555555555555", "type": "unstarted", "name": "Todo"}
DONE = {"id": "66666666-6666-4666-a666-666666666666", "type": "completed", "name": "Done"}
OTHER = "77777777-7777-4777-a777-777777777777"
STALL_LOCK = Path(os.environ["OWNER_ASK_FIXTURE"] + ".stalled-upload")
SOURCES = {
    "OTHER-1": "88888888-8888-4888-a888-888888888888",
    "OTHER-2": "99999999-9999-4999-a999-999999999999",
}


def connect():
    return sqlite3.connect(os.environ["OWNER_ASK_FIXTURE"], timeout=20, isolation_level=None)


def connection(rows, more=False):
    return {"nodes": rows, "pageInfo": {"hasNextPage": more, "endCursor": "remaining" if more else None}}


def put(db, kind, uid, data):
    db.execute("insert into resource values (?, ?, ?)", (kind, uid, json.dumps(data)))


def get(db, kind, uid):
    found = db.execute("select data from resource where kind = ? and uid = ?", (kind, uid)).fetchone()
    return json.loads(found[0]) if found else None


def resources(db, kind):
    return [json.loads(row[0]) for row in db.execute("select data from resource where kind = ?", (kind,))]


def count(db, verb):
    return db.execute("select count(*) from trace where verb = ?", (verb,)).fetchone()[0]


def mark(db, verb):
    db.execute("insert into trace values (?)", (verb,))


def issue(uid, identifier, description, title, team, owner, state, project):
    return dict(id=uid, identifier=identifier, url="https://linear.app/fixture/issue/" + identifier,
                title=title, description=description, archivedAt=None, trashed=None,
                team=dict(id=team, organization=dict(id=WORKSPACE)), project=dict(id=project),
                assignee=dict(id=owner), state=state, labels=connection([]), children=connection([]))


def comment(uid, at, body, owner=OWNER, bot=None, item=None):
    return dict(id=uid, createdAt=at, body=body, user=dict(id=owner), botActor=bot, issue=dict(id=item))


def set_state(db, uid, state, entry, at):
    row = get(db, "issue", uid)
    old = row["state"]
    row["state"] = state
    db.execute("update resource set data = ? where kind = 'issue' and uid = ?", (json.dumps(row), uid))
    event = dict(id=entry, actorId=OWNER, botActor=None, createdAt=at, fromState=old,
                 toState=state, toStateId=state["id"])
    put(db, f"history:{uid}", entry, event)


def give_events(db, first, second):
    put(db, f"comments:{first}", "first", comment("first", "2026-11-29T12:01:00Z", "Continue."))
    put(db, f"comments:{first}", "second", comment("second", "2026-11-29T12:02:00Z", "Use the new result."))
    put(db, f"comments:{first}", "bot", comment("bot", "2026-11-29T12:01:00Z", "Ignore me.", bot={"id": "bot"}))
    put(db, f"comments:{first}", "other", comment("other", "2026-11-29T12:01:00Z", "Ignore me.", owner="other"))
    set_state(db, second, DONE, "owner-done", "2026-11-29T12:03:00Z")
    put(db, f"history:{second}", "noise", dict(id="noise", createdAt="2026-11-29T12:02:00Z",
        actorId="other", botActor=None, fromState=OPEN, toState=DONE, toStateId=DONE["id"]))


def full_issue(db, row, query, after=None):
    uid = row["id"]
    relations = resources(db, "relation")
    row["relations"] = connection([
        {"id": r["id"], "type": "blocks", "relatedIssue": get(db, "issue", r["relatedIssueId"])}
        for r in relations if r["issueId"] == uid
    ])
    row["inverseRelations"] = connection([
        {"id": r["id"], "type": "blocks", "issue": get(db, "issue", r["issueId"])}
        for r in relations if r["relatedIssueId"] == uid
    ])
    if "attachments" in query:
        row["attachments"] = connection(resources(db, f"attachment:{uid}"))
    for kind in ("comments", "history"):
        if kind not in query:
            continue
        records = resources(db, f"{kind}:{uid}")
        if kind == "comments":
            if "botActor { id }" not in query:
                records = [{key: value for key, value in record.items() if key != "botActor"} for record in records]
            if "comments(first:" not in query and not os.environ.get("OWNER_ASK_BULK_PAGES"):
                row[kind] = connection(records)
                continue
        half = records[:1] if after is None else records[1:]
        row[kind] = connection(half if len(records) > 1 else records, after is None and len(records) > 1)
    return row


def read_issue(db, uid, query, after):
    by_uuid = SOURCES.get(uid, uid)
    row = get(db, "issue", by_uuid)
    return full_issue(db, row, query, after) if row else None


def race(db, uid):
    if uid != os.environ.get("OWNER_ASK_CONCURRENT"):
        return
    mark(db, "race_arrival")
    end = time.monotonic() + 20
    while count(db, "race_arrival") < 2:
        if time.monotonic() > end:
            raise RuntimeError("both creates did not race")
        time.sleep(0.02)


def respond(db, task, query, variables):
    match task:
        case "OwnerAskDestination":
            assert variables == {"teamRef": TEAM, "team": TEAM, "project": PROJECT}
            assert "$teamRef: String!" in query and "$team: ID!" in query
            return {"team": {"id": TEAM, "organization": {"id": WORKSPACE},
                             "defaultIssueState": OPEN, "states": connection([OPEN, DONE])},
                    "projects": connection([{"id": PROJECT, "state": "started"}])}
        case "GetUserByEmail":
            return {"users": connection([{"id": OWNER}] if variables["email"] == "owner@example.test" else [])}
        case "OwnerAskWorkspace":
            return {"organization": {"id": WORKSPACE}}
        case "OwnerAskRead":
            uid = variables["id"]
            if "comment(id:" in query:
                return {"comment": get(db, "outcome", uid) or get(db, "legacy-root", uid)}
            row = read_issue(db, uid, query, None)
            if row is not None and os.environ.get("OWNER_ASK_FAIL_READBACK") == uid:
                sys.exit(52)
            return {"issue": row}
        case "ContinueConnection":
            if "comments(" in query or "history(" in query:
                mark(db, "event_continuation")
            return {"issue": read_issue(db, variables["id"], query, variables.get("after"))}
        case "IssueRefs" | "ListIssues":
            if "history(" in query:
                mark(db, "event_batch")
            ids = ((variables.get("filter") or {}).get("id") or {}).get("in")
            if ids is None:
                return {"issues": connection([full_issue(db, row, query) for row in resources(db, "issue")])}
            return {"issues": connection([row for uid in ids if (row := read_issue(db, uid, query, None))])}
        case "IssueRef":
            if variables["id"] == os.environ.get("OWNER_ASK_FAIL_LOOKUP"):
                sys.exit(52)
            row = read_issue(db, variables["id"], query, None)
            return {"issue": row} if row else {"error": "Entity not found: Issue"}
        case "GetIssue" | "GetIssueWithBundle":
            return {"issue": read_issue(db, variables["id"], query, None)}
        case "FileUpload":
            name = variables["filename"]
            assert variables["contentType"] == "image/png" and variables["size"] > 8
            db.execute("insert into trace values (?)", ("upload:" + name,))
            if name == os.environ.get("OWNER_ASK_REFUSE_UPLOAD"):
                return {"error": "Fixture upload refused"}
            swap = os.environ.get("OWNER_ASK_SWAP_FILE")
            if swap and Path(swap).name == name:
                Path(swap).unlink()
                Path(swap).write_bytes(b"replacement bytes")
            return {"fileUpload": {"success": True, "uploadFile": {
                "uploadUrl": "https://storage.example.test/" + name,
                "assetUrl": "https://uploads.linear.app/" + name, "headers": []}}}
        case "OwnerAskCreate":
            data = variables["input"]
            uid = data["id"]
            assert re.fullmatch(r"[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}", uid)
            assert (data["teamId"], data["projectId"], data["assigneeId"], data["stateId"]) == (TEAM, PROJECT, OWNER, OPEN["id"])
            assert data["description"].splitlines()[-1] == f"`kendex-owner-ask: {uid}`"
            race(db, uid)
            mark(db, "issue_create")
            try:
                put(db, "issue", uid, issue(uid, "BRAD-" + uid[:8], data["description"], data["title"], TEAM, OWNER, OPEN, PROJECT))
            except sqlite3.IntegrityError:
                return {"error": "Issue already exists"}
            if os.environ.get("OWNER_ASK_LOSE_CREATE") == uid:
                mark(db, "lost_create")
                sys.exit(52)
            return {"issueCreate": {"success": True}}
        case "OwnerAskBlock":
            data = variables["input"]
            assert data["type"] == "blocks" and get(db, "issue", data["relatedIssueId"]) is not None
            assert get(db, "issue", data["issueId"])["assignee"]["id"] == OWNER
            try:
                put(db, "relation", data["id"], data)
            except sqlite3.IntegrityError:
                return {"error": "relation already exists"}
            return {"issueRelationCreate": {"success": True}}
        case "AttachmentCreate":
            data = variables["input"]
            uid, url = data["issueId"], data["url"]
            assert data["title"] == "Owner conversation"
            assert get(db, "issue", uid)["assignee"]["id"] == OWNER
            kind = f"attachment:{uid}"
            row = {"id": str(uuid.uuid4()), "url": url, "title": data["title"]}
            try:
                put(db, kind, url, row)
                mark(db, "attachment_write")
            except sqlite3.IntegrityError:
                row = get(db, kind, url)
            if url == os.environ.get("OWNER_ASK_LOSE_ATTACHMENT"):
                sys.exit(52)
            return {"attachmentCreate": {"success": True, "attachment": row}}
        case "OwnerAskOutcome":
            data = variables["input"]
            source = data["issueId"]
            assert get(db, "issue", source)
            parent = data.get("parentId")
            marker, body = data["body"].split("\n\n", 1)
            if parent:
                assert get(db, "legacy-root", parent)["issue"]["id"] == source
                assert marker == "This question closed on its answer."
            else:
                assert re.fullmatch(r"<!-- kendex-owner-ask-outcome: [0-9a-f-]{36} -->", marker)
            assert body == "Owner Task outcome (reported by Owner):\n\nContinue."
            row = comment(data["id"], "2026-11-29T12:04:00Z", data["body"], item=source)
            row["parent"] = {"id": parent} if parent else None
            put(db, "outcome", data["id"], row)
            put(db, f"comments:{source}", data["id"], row)
            if source == SOURCES["OTHER-1"] and not parent:
                put(db, f"comments:{source}", "independent-owner",
                    comment("independent-owner", "2026-11-29T12:04:00Z", data["body"]))
            mark(db, "outcome_write")
            if os.environ.get("OWNER_ASK_LOSE_OUTCOME"):
                sys.exit(52)
            return {"commentCreate": {"success": True}}
        case "OwnerAskState":
            uid = variables["id"]
            target = variables["input"]["stateId"]
            assert target in (OPEN["id"], DONE["id"])
            mark(db, "state_write")
            set_state(db, uid, DONE if target == DONE["id"] else OPEN,
                      "adapter-state-" + target, "2026-11-29T12:04:00Z")
            if target == DONE["id"] and os.environ.get("OWNER_ASK_LOSE_DONE"):
                sys.exit(52)
            return {"issueUpdate": {"success": True}}
        case "ValidateBlocking" | "CreateRelation":
            # Counted rather than raised, so a row can prove none was sent.
            mark(db, "relation_request")
            return {"error": "relation writes are not modeled"}
        case _:
            raise AssertionError(query)


def request(db):
    mark(db, "request")
    config = sys.stdin.read().splitlines()
    upload = next((line for line in config if line.startswith("upload-file = ")), None)
    if upload:
        path = Path(json.loads(upload.split(" = ", 1)[1]))
        content = path.read_bytes()
        assert content.startswith(b"\x89PNG\r\n\x1a\n"), content[:16]
        mark(db, "image_put_start")
        if width := os.environ.get("OWNER_ASK_PUT_BARRIER"):
            deadline = time.monotonic() + 8
            while count(db, "image_put_start") < int(width):
                if time.monotonic() >= deadline:
                    raise RuntimeError("image PUTs did not reach the overlap barrier")
                time.sleep(0.02)
        if path.name == os.environ.get("OWNER_ASK_STALL_UPLOAD"):
            with STALL_LOCK.open("w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                mark(db, "image_put_stalled")
                time.sleep(20)
        time.sleep(float(os.environ.get("OWNER_ASK_PUT_DELAY", "0")))
        mark(db, "image_put")
        print("200", end="")
        return
    payload = json.loads(json.loads(next(line[7:] for line in config if line.startswith("data = "))))
    query = payload["query"]
    task = re.search(r"(?:query|mutation)\s+(\w+)", query).group(1)
    data = respond(db, task, query, payload["variables"])
    result = {"errors": [{"message": data["error"]}]} if "error" in data else {"data": data}
    print(json.dumps(result) + "___HTTP_CODE___200", end="")


def main(argv):
    # curl receives -s etc. Test commands use a named mode.
    db = connect()
    match argv:
        case ["init"]:
            db.executescript("create table resource (kind, uid, data, primary key(kind, uid)); create table trace (verb);")
            for name, uid in SOURCES.items():
                # A marker copied from a different issue does not classify a waiting issue.
                put(db, "issue", uid, issue(uid, name, "<!-- kendex-owner-ask: copy -->", name, OTHER, "worker", OPEN, None))
        case ["issue", uid]:
            print(json.dumps(get(db, "issue", uid)))
        case ["picture-trace"]:
            print(json.dumps([row[0] for row in db.execute(
                "select verb from trace where verb like 'upload:%' or verb in ('image_put', 'image_put_stalled', 'issue_create') order by rowid"
            )]))
        case ["picture-peak"]:
            active = peak = 0
            for verb, in db.execute("select verb from trace where verb in ('image_put_start', 'image_put') order by rowid"):
                active += 1 if verb == "image_put_start" else -1
                peak = max(peak, active)
            print(peak)
        case ["stalled-upload-stopped"]:
            with STALL_LOCK.open() as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        case ["readings"]:
            sources = [get(db, "issue", uid) for uid in SOURCES.values()]
            print(json.dumps(dict(requests=count(db, "request"), issues=len(resources(db, "issue")) - len(SOURCES),
                relations=len(resources(db, "relation")), issue_creates=count(db, "issue_create"), lost_creates=count(db, "lost_create"),
                source_unchanged=all(row["assignee"]["id"] == "worker" and row["state"] == OPEN for row in sources),
                event_batches=count(db, "event_batch"), event_continuations=count(db, "event_continuation"),
                outcome_writes=count(db, "outcome_write"), state_writes=count(db, "state_write"),
                attachment_writes=count(db, "attachment_write"), relation_requests=count(db, "relation_request"))))
        case ["retained-outcome", ask, source, uid]:
            body = f"<!-- kendex-owner-ask-outcome: {ask} -->\n\nOwner ask outcome (reported by Owner):\n\nContinue."
            row = comment(uid, "2026-11-29T12:04:00Z", body, item=source)
            row["parent"] = None
            put(db, "outcome", uid, row)
            put(db, f"comments:{source}", uid, row)
        case ["legacy-root", uid]:
            row = comment(uid, "2026-11-29T11:30:00Z", "Original failed publication.", item=SOURCES["OTHER-2"])
            put(db, "legacy-root", uid, row)
            put(db, f"comments:{SOURCES['OTHER-2']}", uid, row)
        case ["archive-issue", uid]:
            row = get(db, "issue", uid)
            row["archivedAt"] = "2026-11-29T12:04:00Z"
            db.execute("update resource set data = ? where kind = 'issue' and uid = ?", (json.dumps(row), uid))
        case ["replace-owner", uid]:
            row = get(db, "issue", uid)
            row["assignee"] = {"id": "changed-owner"}
            db.execute("update resource set data = ? where kind = 'issue' and uid = ?", (json.dumps(row), uid))
        case ["remove-issue", uid]:
            db.execute("delete from resource where kind = 'issue' and uid = ?", (uid,))
        case ["remove-blocker", uid]:
            db.execute("delete from resource where kind = 'relation' and uid = ?", (uid,))
        case ["owner-events", first, second]:
            give_events(db, first, second)
        case ["bulk-provenance"]:
            uid = SOURCES["OTHER-1"]
            automation = comment("source-automation", "2026-11-29T12:07:00Z", "Automation under the owner.", bot={"id": "bot"})
            unread = comment("source-unread-provenance", "2026-11-29T12:08:00Z", "The actor is unconfirmed.")
            del unread["botActor"]
            for row in (automation, unread):
                put(db, f"comments:{uid}", row["id"], row)
        case ["owner-bare-close", uid, at]:
            set_state(db, uid, DONE, "owner-done", at)
        case ["owner-completed-report", uid]:
            put(db, f"comments:{uid}", "report", comment("report", "2026-11-29T12:03:00Z", "Checked report 19."))
            set_state(db, uid, DONE, "owner-done", "2026-11-29T12:03:00Z")
        case ["late-comment", uid, outcome]:
            put(db, f"comments:{uid}", "late", comment("late", "2026-11-29T12:05:00Z", "A follow-up."))
            put(db, f"comments:{uid}", outcome, comment(outcome, "2026-11-29T12:04:00Z", "Adapter outcome."))
        case _:
            request(db)


if __name__ == "__main__":
    main(sys.argv[1:])
