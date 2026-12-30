#!/usr/bin/env python3
import atexit
import base64
import json
import pathlib
import subprocess
import sys
import time

root = pathlib.Path(__file__).parent
verb, *args = sys.argv[1:]
world = json.loads((root / "provider.json").read_text())
with (root / "provider.calls").open("a") as log:
    log.write(verb + "\n")
scripted = False


def ended():
    # Every end of the program but the watch's kill at its limit.
    record = root / "provider.ended.new"
    record.write_text(json.dumps({"at": time.time(), "scripted": scripted}))
    record.replace(root / "provider.ended")


if verb == "capabilities":
    if args and (args != ["--watch-changes-v1"] or not world["advertise"]):
        sys.exit(2)
    print(world["capabilities"] + ("\twatch-changes=verb" if args else ""))
elif verb == "watch-changes":
    atexit.register(ended)
    report = world["report"]
    if report == "dropped":
        scripted = True
        sys.exit(1)
    since = args[1] if args else None
    if "since" in report:
        since = report["since"]
    position = report["position"]
    current = since and since.split(":")[0] == position.split(":")[0]
    print(json.dumps({
        "since": since,
        "position": position,
        "mail": {
            "complete": bool(current and report["complete"]),
            "as_of": report["as_of"],
            "items": report["items"],
        },
        "wake": {"complete": False, "items": []},
    }), flush=True)
    scripted = True
elif verb == "read-many":
    rows = json.load(sys.stdin)
    results = []
    with (root / "provider.files").open("a") as log:
        for row in rows:
            log.write(row["item"] + "\n")
            path = pathlib.Path(row["path"])
            if path.is_file():
                body = base64.b64encode(path.read_bytes()).decode()
                results.append(dict(row, status=0, data=body, error=""))
            else:
                results.append(dict(row, status=2, data="", error=""))
    print(json.dumps(results))
elif verb == "status":
    print("running")
elif verb == "capture":
    if world["working"]:
        print("❯ do the thing\n✻ Working… (esc to interrupt)\n")
    else:
        print("❯ do the thing\n● Done.\n\n❯\u00a0\n  ? for shortcuts")
elif verb == "cat":
    path = pathlib.Path(args[2])
    if path.is_file():
        sys.stdout.write(path.read_text())
    else:
        sys.exit(2)
elif verb == "append":
    path = pathlib.Path(args[2])
    with path.open("a") as stream:
        stream.write(sys.stdin.read())
elif verb == "send":
    item = args[1]
    line = pathlib.Path(args[3]).read_text().strip()
    with (root / "provider.sent").open("a") as log:
        log.write(json.dumps([item, line]) + "\n")
    rows = root / "tmp" / "lane-mail" / item / "session-rows.jsonl"
    # Readback of the hosted prompt, like an agent-runtime producer.
    # The fixture computes the digest only to emit the provider's wire data.
    with rows.open("a") as stream:
        stream.write(json.dumps({
            "event": "UserPromptSubmit",
            "digest": int(subprocess.check_output(["cksum"], input=line.encode()).split()[0]),
        }) + "\n")
elif verb == "list":
    pass
else:
    sys.exit(64)
