#!/usr/bin/env bash
# Surface: the main-push workflow and installed-revision refresh sender.
# Inputs: .github/workflows/consumer-dispatch.yml, refresh/dispatch-consumers.py,
# refresh/kendex-refresh.yml, skills/harness-ci/tests/lib/gh-eval.py,
# .github/workflows/refresh-release.yml, kendex.settings.toml.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
TEST_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$TEST_DIR/../.."

python3 - "$ROOT" <<'PY'
import contextlib
import io
import json
import os
from datetime import UTC, datetime, timedelta
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest.mock
import urllib.parse
import urllib.request

root = Path(sys.argv[1])
workflow = (root / ".github/workflows/consumer-dispatch.yml").read_text()
gh_eval = root / "skills/harness-ci/tests/lib/gh-eval.py"
caller = ".github/workflows/kendex-refresh.yml"
shipped = (root / "refresh/kendex-refresh.yml").read_bytes()
sender = root / "refresh/dispatch-consumers.py"
owner = "vanillagreencom"
repository = f"{owner}/kendex"
source_repo = f"repos/{repository}"
repo_id = 42
passed = 0

def ok(name):
    global passed
    passed += 1
    print(f"  ok    {name}", flush=True)

assert workflow.split("on:\n", 1)[1].split("\n\n", 1)[0].splitlines() == ["  push:", "    branches: [main]"]
assert re.findall(r"(?m)^  (\w+):$", workflow.split("jobs:\n", 1)[1]) == ["send"]
assert "ref: ${{ github.sha }}" in workflow and "fetch-depth: 0" in workflow
assert "persist-credentials: false" in workflow
assert "permission-pull-requests: read" in workflow
assert "43 8 * * *" in shipped.decode()
assert f"run: python3 {sender.relative_to(root)}" in workflow
watched = tomllib.loads((root / "kendex.settings.toml").read_text())["env"]["ORCH_MAIN_WORKFLOWS"].split()
assert {f"{repository}:skill-tests.yml", f"{repository}:consumer-dispatch.yml"} <= set(watched)
clause = re.search(r"^    if: \$\{\{ (.+) \}\}$", workflow, re.M)[1]
for event, repo, branch, expected in (
    ("push", repository, "main", "send\n"),
    ("push", repository, "other", ""),
    ("push", "someone/fork", "main", ""),
    ("schedule", repository, "main", ""),
    ("pull_request", repository, "main", ""),
):
    context = dict(github=dict(repository=repo, ref=f"refs/heads/{branch}", event_name=event))
    result = subprocess.run([sys.executable, gh_eval, "jobs", json.dumps(context)], input=f"send\t\t{clause}\n",
                            capture_output=True, text=True, check=True, timeout=10)
    assert result.stdout == expected
ok("workflow route and settings")

private_repo, public_repo = "private-first", "public-last"
outside_repo = "private-outside-installation"
unread_repo = "private-unread"
private, public = "43", f"{owner}/{public_repo}"
both = [private_repo, public_repo]
root_lock, nested_lock = ".kendex-lock.json", "nested/.kendex-lock.json"
consumer_sha = "f" * 40

def repo(name, identifier, **fields):
    return dict(id=identifier, full_name=f"{owner}/{name}", default_branch="trunk", **fields)

repos = [
    repo("kendex", repo_id, archived=False, disabled=False, private=False),
    repo(private_repo, 43, archived=False, disabled=False, private=True),
    repo("absent", 44, archived=False, disabled=False, private=True),
    repo("disabled", 45, archived=False, disabled=True, private=True),
    repo(public_repo, 46, archived=False, disabled=False, private=False),
    repo("archived", 47, archived=True, disabled=False, private=True),
]
real_run = subprocess.run
publication = {}

def git(*args, env=None):
    return real_run(["git", *args], cwd=fixture, env=env, capture_output=True,
                    text=True, check=True, timeout=10).stdout.strip()

def revision(parent, changes, day_hour, subject):
    if parent is not None:
        git("checkout", "--detach", "-q", parent)
    for name, value in changes.items():
        path = fixture / name
        if value is None:
            path.unlink()
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(value)
    git("add", "-A")
    date = f"2026-11-{day_hour}:00:00Z"
    git("commit", "-qm", subject, env=dict(os.environ, GIT_AUTHOR_DATE=date, GIT_COMMITTER_DATE=date))
    sha = git("rev-parse", "HEAD")
    publication[sha] = dict(before=parent or "0" * 40, after=sha, ref="refs/heads/main", timestamp=date,
                            activity_type="merge_queue_merge" if parent else "push")
    return sha

def lock(*items, version=11, bundles=None):
    installations = {}
    entries = {}
    for index, (kind, name, revision, provenance, *settings) in enumerate(items):
        key = str(index)
        harness = settings[0] if settings else "claude"
        item = dict(kind=kind, name=name, harness=harness)
        row = dict(sourceRepo=provenance, sourceCommit=revision)
        if len(settings) > 1:
            row["selector"] = settings[1]
        if version == 12:
            installations[key] = item
            entries[key] = dict(row, installation=key)
        else:
            entries[key] = dict(row, **item)
    return dict(version=version, installations=installations, entries=entries, bundles=bundles or {})

def labeled(*names, more=False):
    return dict(nodes=[dict(name=name) for name in names], pageInfo=dict(hasNextPage=more))

def run(before, after, *, main=None, pushed_at="2026-11-10T09:30:00Z", locks=None, priorities=None,
        labels=labeled("bug"), errors=None, key="fictional", inventory="full", post_faults=None, activity=None,
        starts=None, history=None, unread_tree=False, denied=False, trees=None, script=sender,
        summary=None, local=False, actions=False):
    git("checkout", "--detach", "-q", after)
    git("update-ref", "refs/remotes/origin/main", main or after)
    activity = activity or {}
    post_faults = {name: list(faults) for name, faults in (post_faults or {}).items()}
    log, posts, lookups = [], [], []
    start_reads = {}
    jobs_reads = {}
    run_times = {}
    clock = 0.0

    def sleep(seconds):
        nonlocal clock
        clock += seconds

    def linear(request, *, timeout):
        assert request.full_url == "https://api.linear.app/graphql" and timeout > 0
        assert request.get_header("Authorization") == key
        payload = json.loads(request.data)
        issue = payload["variables"]["id"]
        lookups.append(issue)
        assert {"priority", "labels", "nodes", "name", "pageInfo", "hasNextPage"} <= set(re.findall(r"\w+", payload["query"]))
        priority = (priorities or {}).get(issue, 2)
        if priority == "failed":
            raise OSError("private-linear-error")
        issue = None if priority == "missing" else dict(priority=priority, labels=labels)
        reply = dict(data=dict(issue=issue), **(dict(errors=errors) if errors else {}))
        return io.BytesIO(json.dumps(reply).encode())

    def command(args, *, env=None, capture_output, timeout):
        nonlocal clock
        if args[0] == "git":
            if unread_tree and args[1] == "ls-tree":
                return subprocess.CompletedProcess(args, 128, b"", b"private-git-error")
            return real_run(args, cwd=fixture, capture_output=capture_output, timeout=timeout)
        assert args[:4] == ["gh", "api", "--hostname", "github.com"]
        endpoint = args[-1]
        log.append(endpoint)
        assert "FLEET_TOKEN" not in env and env["GH_TOKEN"] == ("caller-fixture" if local else "fleet-fixture")
        assert capture_output and timeout > 0

        def answer(value=b"", code=0):
            data = value if isinstance(value, bytes) else json.dumps(value).encode()
            return subprocess.CompletedProcess(args, code, data, b"private-transport-error")

        def page(value):
            assert args[4:-1] == ["--paginate", "--jq", "@json"]
            return json.dumps(value).encode() + b"\n"

        if endpoint == "installation/repositories":
            assert not local
            first_page = page({"total_count": len(repos), "repositories": repos[:3]})
            if inventory == "partial":
                return answer(first_page + b'{"total_count":', code=1)
            return answer(first_page + page({"total_count": len(repos), "repositories": repos[3:]}))
        if endpoint == f"orgs/{owner}/repos?type=all&per_page=100":
            assert local
            if inventory == "partial":
                raise subprocess.TimeoutExpired(args, timeout, output=page(repos) + b'{"private-page":')
            outside = repo(outside_repo, 48, archived=False, disabled=False, private=True)
            unread = repo(unread_repo, 49, archived=False, disabled=False, private=True)
            return answer(page(repos) + page([outside, unread]))
        if endpoint.startswith(source_repo + "/activity?"):
            query = urllib.parse.parse_qs(endpoint.partition("?")[2])
            assert query == dict(ref=["refs/heads/main"], direction=["desc"], time_period=["week"], per_page=["100"])
            if history == "unreadable":
                return answer(code=1)
            if history is not None:
                return answer(b"".join(page(rows) for rows in history))
            rows = []
            revision = before
            while revision in publication:
                row = publication[revision]
                rows.append(row)
                revision = row["before"]
            return answer(page(rows))
        _, org, name, tail = endpoint.split("/", 3)
        assert org == owner and name in {private_repo, public_repo, "absent", "disabled", "kendex", outside_repo, unread_repo}
        if name in {"disabled", "kendex", outside_repo} or local:
            assert tail.startswith(("git/", "contents/.kendex-lock.json?", "contents/nested/.kendex-lock.json?"))
        if tail == "actions/workflows":
            workflows = [] if name == "absent" else [dict(id=8, path=caller, state="active")]
            return answer(page(dict(total_count=len(workflows), workflows=workflows)))
        if tail == f"contents/{caller}?ref=trunk":
            return answer(code=1) if name == private_repo and denied else answer(shipped)
        if tail == "git/ref/heads/trunk":
            return answer(dict(object=dict(sha=consumer_sha)))
        if tail.startswith("contents/"):
            assert args[4:-1] == ["--header", "Accept: application/vnd.github.raw+json"]
            path, ref = tail.removeprefix("contents/").split("?ref=")
            assert ref == consumer_sha
            install = (locks or {}).get((name, path))
            return answer(install) if install is not None else answer(code=1)
        if tail == f"git/trees/{consumer_sha}?recursive=1":
            paths = (trees or {}).get(name, [root_lock])
            return answer(dict(truncated=False, tree=[dict(path=path, type="blob", mode="100644") for path in paths]))
        if tail.startswith("actions/runs/") and "/jobs?" in tail:
            run_id, attempt = re.fullmatch(r"actions/runs/(\d+)/attempts/(\d+)/jobs\?per_page=100", tail).groups()
            assert attempt == "1"
            jobs_reads[name] = jobs_reads.get(name, 0) + 1
            mode = (starts or {}).get(name)
            if mode == "jobs-failed" and jobs_reads[name] == 1:
                return answer(code=1)
            if run_id == "16":
                status = "in_progress" if activity[name] == "stuck-running" else "queued"
            else:
                assert run_id == "20"
                status = "in_progress"
            release = dict(id=21, name="release / release", status="completed", conclusion="success",
                           started_at=run_times.get(name))
            refresh = dict(id=22, name="refresh / refresh", status=status, conclusion=None,
                           started_at=run_times.get(name))
            if mode == "release-only":
                release.update(status="in_progress", conclusion=None)
                return answer(page(dict(total_count=1, jobs=[release])))
            if mode == "release-failed":
                release["conclusion"] = "failure"
                refresh.update(status="completed", conclusion="skipped")
            return answer(page(dict(total_count=3 if mode == "jobs-incomplete" else 2, jobs=[release, refresh])))
        if tail.startswith("actions/workflows/kendex-refresh.yml/runs?"):
            query = urllib.parse.parse_qs(tail.partition("?")[2])
            if "event" in query:
                assert query["event"] == ["repository_dispatch"] and query["branch"] == ["trunk"]
                assert timeout <= 15
                mode = (starts or {}).get(name, "started")
                row = dict(id=20, repository=dict(id=43 if name == private_repo else 46), head_branch="trunk",
                           event="repository_dispatch", run_attempt=1,
                           actor=dict(login="vanillagreen-fleet-lanes[bot]", type="Bot"), status="in_progress",
                           created_at=query["created"][0][2:], run_started_at=query["created"][0][2:])
                run_times[name] = row["created_at"]
                if name not in posts:
                    rows = [row] if mode == "prior-run" else []
                else:
                    start_reads[name] = start_reads.get(name, 0) + 1
                    if mode in ("read-failed", "unreadable") and (mode == "unreadable" or start_reads[name] == 1):
                        clock += timeout
                        raise subprocess.TimeoutExpired(args, timeout)
                    if mode == "queued":
                        row["status"] = "queued"
                    if mode == "scheduled":
                        row["event"] = "schedule"
                    if mode == "release-failed":
                        row.update(status="completed", conclusion="failure")
                    rows = [] if mode == "after-retry" and posts.count(name) == 1 else [row]
                return answer(dict(total_count=len(rows), workflow_runs=rows))
            status = query["status"][0]
            case = activity.get(name)
            if case == "unreadable" or (case == "gate-unreadable" and status == "waiting"):
                return answer(code=1)
            runs = []
            stuck = case is not None and case.startswith("stuck")
            if (status == "waiting" and (stuck or case == "waiting")) or case == status:
                updated = datetime.now(UTC) - timedelta(hours=1 if stuck else 0)
                runs.append(dict(id=12, status=status, updated_at=updated.isoformat()))
            if case == "stuck-queued" and status == "queued":
                runs.append(dict(id=16, status=status, run_attempt=1))
            if case in ("stuck-blocked", "stuck-running") and status == "in_progress":
                runs.append(dict(id=16, status=status, run_attempt=1))
            reply = dict(total_count=len(runs), workflow_runs=runs)
            return answer(page(reply)) if query["per_page"] == ["100"] else answer(reply)
        if tail.startswith("pulls?"):
            query = urllib.parse.parse_qs(tail.partition("?")[2])
            assert query == dict(state=["open"], head=[f"{owner}:kendex/refresh"], base=["trunk"],
                                 sort=["updated"], direction=["desc"], per_page=["1"])
            if activity.get(name) in ("recent-pr", "older-pr"):
                age = timedelta(days=2 if activity[name] == "older-pr" else 0)
                return answer([dict(updated_at=(datetime.now(UTC) - age).isoformat())])
            return answer([])
        if tail == "dispatches":
            mode = activity.get(name, "")
            clear = str(mode not in ("waiting", "gate-unreadable", "unreadable") and not mode.startswith("stuck")).lower()
            assert args[4:-1] == ["--method", "POST", "--raw-field", "event_type=kendex-refresh",
                                  "--field", f"client_payload[gate_clear]={clear}"]
            posts.append(name)
            failures = post_faults.get(name, [])
            fault = failures.pop(0) if failures else None
            if fault == "timeout":
                raise subprocess.TimeoutExpired(args, timeout)
            return answer(code=int(fault == "refused"))
        raise AssertionError(endpoint)

    printed = io.StringIO()
    with tempfile.TemporaryDirectory() as temp:
        payload = Path(temp) / "event.json"
        payload.write_text(json.dumps(dict(before=before, after=after, repository=dict(pushed_at=pushed_at))))
        env = dict(os.environ, GITHUB_REPOSITORY=repository, GITHUB_REPOSITORY_ID=str(repo_id), GITHUB_SHA=after,
                   GITHUB_EVENT_PATH=str(payload), FLEET_TOKEN="fleet-fixture", KENDEX_DISPATCH_LINEAR_READ_KEY=key,
                   GH_TOKEN="caller-fixture", GITHUB_ACTIONS="true" if actions else "false")
        env.pop("GITHUB_STEP_SUMMARY", None)
        if summary is not None:
            env["GITHUB_STEP_SUMMARY"] = str(summary)
        with unittest.mock.patch.dict(os.environ, env, clear=True), \
             unittest.mock.patch.object(sys, "argv", [str(script)] + (["--old-packages"] if local else [])), \
             unittest.mock.patch.object(subprocess, "run", side_effect=command), \
             unittest.mock.patch.object(urllib.request, "urlopen", side_effect=linear), \
             unittest.mock.patch.object(time, "monotonic", side_effect=lambda: clock), \
             unittest.mock.patch.object(time, "sleep", side_effect=sleep), \
             contextlib.redirect_stdout(printed):
            try:
                runpy.run_path(str(script), run_name="__main__")
            except SystemExit as exit:
                result = exit.code
            else:
                raise AssertionError("sender exited without a verdict")
    assert local or "private-" not in printed.getvalue()
    return result, posts, log, lookups, printed.getvalue().splitlines()

def check_sender():
    skill = "skills/review-gate/"
    hook = "hooks/cloud-git-hooks.sh"
    runtime = "---\nname: runtime\nrole: engineer\n---\n"
    a = revision(None, {skill + "SKILL.md": "name: review-gate", skill + "references/old.md": "old",
                        hook: "old", "agents/runtime.md": runtime + "old",
                        "agents/maintainer.md": "---\nname: maintainer\nrole: engineer\n---\n",
                        "agents/reviewer-runtime.md": "---\nname: reviewer-runtime\nrole: 'reviewer'\n---\n",
                        "pi-extensions/pi-hooks/package.json": '{"name":"@vanillagreen/pi-hooks"}',
                        "pi-extensions/pi-hooks/index.ts": "code"}, "09T01", "fixture catalog")
    b = revision(a, {skill + "references/old.md": "new"}, "10T06", "fix(KEN-1001): skill")
    c = revision(b, {hook: "new"}, "10T09", "fix(KEN-1002): hook")
    d = revision(c, {skill + "tests/row.sh": "test", skill + "evals/demo.md": "eval", skill + "DEVELOPMENT.md": "notes",
                     skill + "build/CACHEDIR.TAG": "Signature: 8a477f597d28d172789f06886806bc55",
                     skill + "build/cached": "artifact", skill + "scripts/__pycache__/module.pyc": "cache",
                     "output-styles/fixture.md": "catalog output style",
                     ".agents/skills/review-gate/SKILL.md": "render", ".kendex-lock.json": "record",
                     "docs/notes.md": "docs", "kendex.toml": '[marketplace]\nname = "metadata"\n'}, "10T09", "irrelevant")
    files = {skill + f"references/file-{index:03}.md": "content" for index in range(301)}
    files[hook] = "after"
    e = revision(d, files, "10T09", "fix(KEN-1003): large change")

    def sk(sha, from_repo=repository, selector=None):
        return "skill", "review-gate", sha, from_repo, "claude", selector

    def hk(sha, from_repo=repository, selector=None):
        return "hook", "cloud-git-hooks", sha, from_repo, "claude", selector

    def ag(name, sha, harness="claude", from_repo=repository):
        return "agent", name, sha, from_repo, harness

    def installs(private_install, public_install):
        return {(private_repo, root_lock): private_install, (public_repo, root_lock): public_install}

    installed_a = installs(lock(sk(a), version=12), lock(hk(a)))
    urgent_skill = dict(priorities={"KEN-1001": 1})
    urgent_hook = dict(priorities={"KEN-1002": 1})
    large_urgent = dict(priorities={"KEN-1003": 1})

    def check(before, after, expected, *, locks=installed_a, status=0, message=None, **options):
        result, posts, log, lookups, lines = run(before, after, locks=locks, **options)
        assert (result, posts) == (status, expected), (posts, lookups, lines)
        if message:
            assert any(message in line for line in lines), (message, lines)
        return log, lookups, lines

    # A commit prepared before 08:43 still waits if this push first places it on main.
    for priority, names, expected, arrival in (
        (1, ("ci-infra", "Bug"), [private_repo], "immediate reason=linear-urgent-bug"),
        (1, ("ci-infra",), [], "routine reason=linear-urgent-other"),
        (1, (), [], "routine reason=linear-urgent-other"),
        (2, ("ci-infra", "bug"), [], "routine reason=linear-routine-bug"),
        (2, ("ci-infra",), [], "routine reason=linear-routine-other"),
    ):
        _, _, lines = check(a, b, expected, priorities={"KEN-1001": priority}, labels=labeled(*names))
        assert f"consumer-dispatch: arrival={arrival}" in lines, (priority, names, lines)
    ok("only an urgent bug sends at once")
    check(a, b, [private_repo], message="reason=urgent-package-behind", **urgent_skill)
    check(a, b, [private_repo], activity={private_repo: "in_progress"}, **urgent_skill)
    check(a, b, [private_repo], activity={private_repo: "recent-pr"}, **urgent_skill)
    check(a, b, [private_repo], activity={private_repo: "gate-unreadable"}, message="gate-clear=false", **urgent_skill)
    check(a, b, [], locks=installs(lock(sk(b)), lock(hk(a))), **urgent_skill)
    check(a, b, [], locks=installs(lock(sk(c)), lock(hk(c))), main=c, **urgent_skill)
    # The urgent range does not borrow a later routine commit from main or this push.
    check(a, b, [private_repo], main=c, **urgent_skill)
    check(a, c, [private_repo], **urgent_skill)
    ok("urgent change sends at once and routine change waits")

    for name, subject, flags, reason, requests in (
        ("missing", "repair without issue", {}, "subject-issue-missing", []),
        ("ambiguous", "fix(KEN-1001): Repair from KEN-1002", {}, "subject-issue-ambiguous", []),
        ("key", "fix(KEN-1001): repair", dict(key=""), "secret-missing", []),
        ("read", "fix(KEN-1001): repair", dict(priorities={"KEN-1001": "failed"}), "linear-response-unreadable", ["KEN-1001"]),
        ("issue absent", "fix(KEN-1001): repair", dict(priorities={"KEN-1001": "missing"}), "linear-response-unreadable", ["KEN-1001"]),
        ("invalid priority", "fix(KEN-1001): repair", dict(priorities={"KEN-1001": True}), "linear-response-unreadable", ["KEN-1001"]),
    ):
        head = revision(a, {skill + "references/old.md": name}, "10T06", subject)
        _, lookups, _ = check(a, head, [private_repo], message="arrival=immediate reason=" + reason, **flags)
        assert lookups == requests, (name, lookups)
    # Each answer names a routine priority, so only the unread part can send.
    for name, flags in (
        ("labels missing", dict(labels=None)),
        ("label nodes not a list", dict(labels=dict(labeled(), nodes={}))),
        ("label without a name", dict(labels=labeled(None))),
        ("label list cut short", dict(labels=labeled("ci-infra", more=True))),
        ("label list end unknown", dict(labels=labeled("ci-infra", more=None))),
        ("errors beside data", dict(errors=[dict(message="private-linear-error")])),
    ):
        _, _, lines = check(a, b, [private_repo], **flags)
        assert "consumer-dispatch: arrival=immediate reason=linear-response-unreadable" in lines, (name, lines)
    ok("unread priority or labels send at once")
    check(a, b, [private_repo], status=1, pushed_at=None, message="night=unreadable", **urgent_skill)
    check(a, b, [private_repo], status=1, history="unreadable", message="night=unreadable", **urgent_skill)
    ok("unread night cutoff fails the run and still sends an urgent change")

    # The previous accepted push left the install unchanged. Its old skill is
    # due after a night even though the next merge changes only a hook.
    check(b, c, [private_repo], message="reason=missed-night")
    check(b, c, [private_repo], history=[[publication[c]], [publication[b]]], message="reason=missed-night")
    late_publication = dict(publication[b], timestamp="2026-11-10T09:00:00Z")
    check(b, c, [], history=[[publication[c], late_publication], [publication[a]]])
    check(b, c, [], status=1, history=[[publication[c], publication[a]]], message="activity-cutoff-unproved")
    check(b, c, [], pushed_at="2026-11-10T08:42:00Z")
    check(b, c, [], pushed_at="2026-11-10T08:43:00Z")
    check(b, c, [], locks=installs(lock(sk(b)), lock(hk(c))))
    ok("missed-night cutoff")
    check(b, c, [], locks=installs(lock(sk(a)), lock(hk(a))),
          activity={private_repo: "waiting"}, message="reason=refresh-active")
    check(b, c, [private_repo], activity={private_repo: "stuck"}, message="gate-clear=false")
    check(b, c, [private_repo], activity={private_repo: "stuck-queued"}, message="gate-clear=false")
    check(b, c, [private_repo], activity={private_repo: "stuck-blocked"}, message="gate-clear=false")
    check(b, c, [], activity={private_repo: "stuck-running"}, message="reason=refresh-active")
    check(b, c, [], activity={private_repo: "recent-pr"}, message="reason=refresh-pr-recent")
    check(b, c, [private_repo], activity={private_repo: "older-pr"}, message="reason=missed-night")
    check(b, c, [], status=1, activity={private_repo: "unreadable"}, message="reason=activity-command-failed")
    ok("active or recent refresh")
    check(b, c, [private_repo], locks=installs(lock(sk(b), hk(a), version=12), lock(hk(c))), **urgent_hook)
    check(b, c, [], locks=installs(lock(sk(a, f"{owner}/another"), hk(c), version=12), lock(hk(c))), **urgent_hook)
    check(b, c, [private_repo], locks=installs(lock(hk(None), version=12), lock(hk(c))),
          message="reason=lock-source-commit-unreadable")
    check(b, c, [private_repo], locks=installs(None, lock(hk(c))), message="reason=lock-command-failed")
    check(b, c, [], locks=installs(None, lock(hk(c))), activity={private_repo: "queued"},
          message="reason=refresh-active need=lock-command-failed")
    ok("per-package installed revisions and unreadable install records")

    source_pin = dict(sourceRev=a, rev=None)
    package_pin = dict(sourceRev="main", rev=a)
    moving_package_rev = dict(sourceRev=a, rev="main")
    for version in (11, 12):
        for selector in (source_pin, package_pin):
            check(a, b, [], locks=installs(lock(sk(a, selector=selector), version=version), lock(hk(a))),
                  **urgent_skill)
        check(a, b, [private_repo], locks=installs(lock(sk(a, selector=moving_package_rev), version=version),
                                                  lock(hk(a))), **urgent_skill)
    check(b, c, [], locks=installs(lock(sk(a, selector=source_pin)), lock(hk(a))))
    check(b, c, [private_repo], locks=installs(lock(sk(a, selector=source_pin), hk(a), version=12),
                                              lock(hk(a, selector=package_pin))), **urgent_hook)
    ok("pinned packages")

    log, lookups, _ = check(c, d, [], message="reason=no-rendered-package-changed")
    assert not log and not lookups
    check(d, e, both, locks=installs(lock(sk(c)), lock(hk(c))), **large_urgent)
    check(d, e, [private_repo], locks=installs(lock(sk(c)), lock(hk(e))), **large_urgent)

    renamed = revision(e, {skill + "references/old.md": None, "skills/replacement/SKILL.md": "new",
                           "skills/replacement/references/old.md": "new",
                           "pi-extensions/pi-hooks/package.json": '{"name":"@vanillagreen/pi-hooks-next"}'},
                       "10T10", "fix(KEN-1003): rename")
    check(e, renamed, both, locks=installs(lock(sk(e)), lock(("pi-extension", "@vanillagreen/pi-hooks", e, repository))),
          **large_urgent)
    nested_content = revision(e, {skill + "examples/tests/data": "shipped"}, "10T10", "fix(KEN-1003): nested content")
    check(e, nested_content, [private_repo], locks=installs(lock(sk(e)), lock(hk(e))), **large_urgent)
    revert = revision(b, {skill + "references/old.md": "old", hook: "new"}, "10T09", "fix(KEN-1002): revert")
    check(b, revert, [], locks=installed_a)
    ok("rendered and non-rendered changes, large range, rename and revert")

    # The same lock reader handles nested installs and known GitHub spellings.
    for provenance, expected, reason in (
        (f"git@github.com:{repository.upper()}.git", [public_repo], "urgent-package-behind"),
        (f"https://www.github.com/{repository.upper()}.git/", [public_repo], "urgent-package-behind"),
        (f"ssh://git@github.com/{repository}.git", [public_repo], "urgent-package-behind"),
        (f"http://github.com/{repository}", [public_repo], "urgent-package-behind"),
        (f"git@github.com:{owner}/another.git", [], "no-update-due"),
        ("./local-catalog", [public_repo], "lock-source-unrecognized"),
    ):
        locks = {(private_repo, root_lock): lock(hk(a)), (public_repo, nested_lock): lock(sk(a, provenance))}
        check(a, b, expected, locks=locks, trees={public_repo: ["nested/kendex.toml", nested_lock]},
              message=f"consumer={public} outcome={'sent' if expected else 'skipped'} reason={reason}", **urgent_skill)
    ok("catalog spellings and nested installs")

    # Nested templates and component manifests can be present without installs.
    recordless = ["templates/kendex.toml", "component/kendex.toml"]
    trees = {private_repo: [root_lock, *recordless], public_repo: ["kendex.toml", *recordless]}
    locks = installs(lock(sk(b)), None)
    status, posts, _, _, lines = run(a, b, locks=locks, trees=trees, **urgent_skill)
    audit_status, audit_posts, _, _, audit = run(a, b, locks=locks, trees=trees, local=True)
    private_audit = next(line for line in audit if line.startswith(f"{owner}/{private_repo}: "))
    assert (status, posts, private_audit) == (0, [public_repo], f"{owner}/{private_repo}: no old packages"), (posts, private_audit)
    assert f"consumer-dispatch: consumer={private} outcome=skipped reason=no-update-due" in lines
    assert any(f"consumer={public} outcome=sent reason=lock-scope-unreadable" in line for line in lines)
    assert not audit_status and not audit_posts
    assert f"{public}: unread install record ({root_lock!r})" in audit
    ok("recordless nested manifests neither dispatch nor make the local audit unread")

    config = '[agent-frontmatter.claude]\nruntime = { pane = false }\n'
    config_base = revision(a, {"kendex.toml": config}, "10T06", "fix(KEN-1003): config base")
    runtime_lock = lock(ag("runtime", config_base))
    maintainer = lock(ag("maintainer", config_base))
    reviewer = lock(ag("reviewer-runtime", config_base))
    for name, manifest, private_install, public_install, expected in (
        ("Claude override", config.replace("false", "true"), runtime_lock, maintainer, [private_repo]),
        ("reviewer skill fallback", config + '[agent-skills]\nruntime = ["review-gate"]\n',
         reviewer, maintainer, [private_repo]),
        ("role skills", config + '[role-skills]\nengineer = ["review-gate"]\n',
         runtime_lock, reviewer, [private_repo]),
        ("role policy", config + '[role-policy.claude.reviewer]\ndeny-tools = ["AskUserQuestion"]\n',
         runtime_lock, reviewer, [public_repo]),
        ("prompt prefix", 'agent-prompt-prefix = "Managed"\n' + config, runtime_lock,
         lock(ag("runtime", config_base, "codex")), both),
        ("metadata", config + '[marketplace]\nname = "New Name"\n[bundles.example]\nagents = ["runtime"]\n',
         runtime_lock, maintainer, []),
    ):
        head = revision(config_base, {"kendex.toml": manifest}, "10T09", f"fix(KEN-1003): {name}")
        check(config_base, head, expected, locks=installs(private_install, public_install), **large_urgent)

    claude_only = revision(config_base, {"kendex.toml": config.replace("false", "true")},
                           "10T06", "fix(KEN-1003): Claude only")
    next_change = revision(claude_only, {hook: "next"}, "10T09", "fix(KEN-1002): later hook")
    later_body = revision(claude_only, {"agents/runtime.md": runtime + "routine body"},
                          "10T09", "fix(KEN-1002): later agent body")
    for version in (11, 12):
        harness_locks = installs(lock(ag("engineer", config_base), version=version),
                                 lock(ag("runtime", config_base, "codex"), version=version))
        check(config_base, claude_only, [private_repo], locks=harness_locks, **large_urgent)
        check(claude_only, next_change, [private_repo], locks=harness_locks, message="reason=missed-night")
        check(config_base, later_body, [private_repo], locks=harness_locks, **large_urgent)
    foreign_alias = lock(ag("engineer", config_base, from_repo=f"{owner}/another"))
    check(config_base, claude_only, [], locks=installs(foreign_alias, maintainer), **large_urgent)
    role_base = revision(a, {"kendex.toml": '[role-policy.claude.reviewer]\ndeny-tools = ["Old"]\n'},
                         "10T06", "role baseline")
    role_head = revision(role_base, {"kendex.toml": '[role-policy.claude.reviewer]\ndeny-tools = ["New"]\n'},
                         "10T09", "fix(KEN-1003): Claude role")
    check(role_base, role_head, [public_repo], locks=installs(lock(ag("reviewer-runtime", role_base, "codex")),
                                                            lock(ag("reviewer-runtime", role_base))), **large_urgent)

    mapped = revision(a, {"kendex.toml": '[agent-skills]\nmaintainer = ["future-skill"]\n'}, "10T06", "mapping")
    skill_path = "skills/future-skill/SKILL.md"
    available = revision(mapped, {skill_path: "name: future-skill"}, "10T09", "fix(KEN-1003): mapped skill arrives")
    check(mapped, available, [private_repo], locks=installs(lock(ag("generalist", mapped)), lock(ag("runtime", mapped))),
          **large_urgent)
    removed = revision(available, {skill_path: None}, "10T09", "fix(KEN-1003): mapped skill leaves")
    check(available, removed, [private_repo], locks=installs(lock(ag("maintainer", available)), lock(ag("runtime", available))),
          **large_urgent)
    ok("agent configuration")

    bundle = '[bundles.example]\nskills = ["review-gate"]\n'
    bundle_base = revision(a, {"kendex.toml": bundle}, "10T06", "bundle baseline")
    addition = bundle + 'agents = ["runtime"]\n'
    bundle_head = revision(bundle_base, {"kendex.toml": addition}, "10T09", "fix(KEN-1003): bundle member")
    bundle_later = revision(bundle_head, {hook: "next night"}, "11T09", "fix(KEN-1002): later hook")
    bundle_record = dict(source="kendex", sourceRepo=repository, commit=bundle_base)
    for version in (11, 12):
        bundle_locks = installs(lock(version=version, bundles={"example": bundle_record}), lock(ag("runtime", bundle_base)))
        check(bundle_base, bundle_head, [private_repo], locks=bundle_locks, **large_urgent)
        check(bundle_head, bundle_later, [private_repo], locks=bundle_locks, pushed_at="2026-11-11T09:30:00Z",
              message="reason=missed-night")
    pinned_bundle = dict(bundle_record, selector=dict(sourceRev=bundle_base, rev=None))
    check(bundle_base, bundle_head, [], locks=installs(lock(bundles={"example": pinned_bundle}), lock()), **large_urgent)
    metadata = revision(bundle_head, {"kendex.toml": addition + 'description = "New description"\n'},
                        "10T09", "fix(KEN-1003): bundle description")
    log, _, _ = check(bundle_head, metadata, [], locks=installs(lock(bundles={"example": bundle_record}), lock()),
                      **large_urgent)
    assert not log
    ok("bundles")

    log, _, _ = check(a, b, [], unread_tree=True, status=1, message="catalog=unreadable", **urgent_skill)
    assert not log
    check(a, b, [], main=a, status=1, message="cause=push-range-unproved", **urgent_skill)
    check(d, e, [public_repo], denied=True, status=1, message="caller-command-failed:1", **large_urgent)
    check(d, e, [private_repo], inventory="partial", status=1, message="inventory-command-failed:1", **large_urgent)
    ok("unread catalog, range, caller and inventory")
    log, _, _ = check(d, e, [private_repo, private_repo, public_repo],
        post_faults={private_repo: ["timeout"]}, message="outcome=retrying", **large_urgent)
    assert sum(f"/{private_repo}/actions/workflows/kendex-refresh.yml/runs?status=waiting&per_page=1" in line
               for line in log) == 2
    check(d, e, [private_repo, private_repo, public_repo], status=1,
          post_faults={private_repo: ["refused", "timeout"]}, message="outcome=unconfirmed", **large_urgent)
    ok("delivery retry")

    # An accepted POST must lead to a new fleet-triggered start. A start
    # observed at the first check can have the same timestamp as the POST.
    check(a, b, [private_repo], message=f"consumer={private} start=confirmed", **urgent_skill)
    check(a, b, [private_repo], starts={private_repo: "read-failed"}, message="start-read-timeout", **urgent_skill)
    check(a, b, [private_repo], starts={private_repo: "jobs-failed"}, message="start-read-command-failed", **urgent_skill)
    check(a, b, [private_repo, private_repo], starts={private_repo: "after-retry"},
          message=f"consumer={private} start=confirmed", **urgent_skill)
    for mode in ("prior-run", "scheduled", "queued", "unreadable", "release-only", "release-failed", "jobs-incomplete"):
        check(a, b, [private_repo, private_repo], starts={private_repo: mode}, status=1,
              message=f"consumer={private} start=unconfirmed", **urgent_skill)
    _, _, lines = check(d, e, both + both, starts={private_repo: "queued", public_repo: "unreadable"},
                       status=1, message="urgent-start-unconfirmed:2", **large_urgent)
    assert all(any(f"consumer={label} start=unconfirmed" in line for line in lines) for label in (private, public))
    ok("urgent start confirmation")

    # Prove the same fixture detects a dispatcher that treats routine issues
    # or urgent work without the bug label as an urgent repair.
    with tempfile.TemporaryDirectory() as temp:
        mutant = Path(temp) / sender.name
        original = sender.read_text()
        old = "return urgent and bug, "
        assert original.count(old) == 1
        mutant.write_text(original.replace(old, "return True, "))
        check(a, b, [private_repo], script=mutant)
        mutant.write_text(original.replace(old, "return urgent, "))
        check(a, b, [private_repo], labels=labeled("ci-infra"), script=mutant, **urgent_skill)
        old = 'job["name"] != "refresh / refresh" or '
        assert original.count(old) == 1
        mutant.write_text(original.replace(old, ""))
        check(a, b, [private_repo], starts={private_repo: "release-only"}, script=mutant, **urgent_skill)
    ok("must-fail mutants")

    retired_skill = "skills/old-fixture/SKILL.md"
    retired_style = "output-styles/old-fixture.md"
    retirement_base = revision(a, {
        retired_skill: "name: old-fixture", "hooks/old-fixture.sh": "same name",
        retired_style: "old style", "output-styles/current-fixture.md": "current style",
        "agents/runtime.md": None, "agents/engineer.md": runtime.replace("name: runtime", "name: engineer"),
    }, "10T06", "published fixtures")
    unpublished = revision(retirement_base, {"skills/private-unpublished/SKILL.md": "name: private-unpublished"},
                           "10T07", "unpublished fixture")
    retired = revision(retirement_base, {
        retired_skill: None, hook: None, retired_style: None, "agents/engineer.md": None, "agents/runtime.md": runtime,
    }, "10T09", "fix(KEN-1001): retire fixtures")
    pin = dict(rev=retirement_base)
    old_skill = ("skill", "old-fixture", retirement_base, f"git@github.com:{repository.upper()}.git", "claude", pin)
    old_hook = hk(retirement_base, selector=pin)
    old_agent = ag("engineer", retirement_base)
    audit_locks = {
        (private_repo, root_lock): lock(old_skill, hk(retirement_base), sk(retirement_base),
                                       ("output-style", "old-fixture", retirement_base, repository),
                                       ("output-style", "current-fixture", retirement_base, repository),
                                       ("skill", "private-forged", retirement_base, repository),
                                       ("skill", "private-unpublished", unpublished, repository, "claude",
                                        dict(rev=unpublished)), version=12),
        (private_repo, nested_lock): lock(old_skill, old_agent, version=11),
        (public_repo, root_lock): lock(old_skill),
        ("absent", root_lock): lock(old_hook),
        ("disabled", root_lock): lock(("skill", "foreign-only", retirement_base, f"{owner}/another")),
        (outside_repo, root_lock): lock(old_hook),
    }
    audit_trees = {private_repo: [root_lock, nested_lock], public_repo: [root_lock, nested_lock], "kendex": []}
    summary = fixture / ".git" / "step-summary"
    audit_options = dict(locks=audit_locks, trees=audit_trees, summary=summary, **urgent_skill)
    log, _, lines = check(retirement_base, retired, both, **audit_options)
    assert any(f"consumer={public} outcome=sent reason=lock-command-failed" in line for line in lines)
    assert not any(nested_lock in line for line in lines)
    public_report = summary.read_text()
    assert "<code>agent/engineer</code> · Public repositories none · Private repositories 1" in public_report
    assert (f"<code>skill/old-fixture</code> · Public repositories <code>{public}"
            "</code> · Private repositories 1") in public_report
    assert "<code>hook/cloud-git-hooks</code> · Public repositories none · Private repositories 2" in public_report
    assert "<code>output-style/old-fixture</code> · Public repositories none · Private repositories 1" in public_report
    assert "no install record · 1" in public_report and "no official packages · 1" in public_report
    assert "unread or unverified install records · 2" in public_report and "App installation inventory complete" in public_report
    assert "Repositories outside it are excluded" in public_report
    assert not any(value in public_report for value in (
        "private-", "nested/", "sourceCommit", "foreign-only", "agent/runtime", "skill/review-gate",
        "output-style/current-fixture", outside_repo,
    )), public_report
    assert log.count(f"repos/{public}/contents/{root_lock}?ref={consumer_sha}") == 1
    private_base = f"repos/{owner}/{private_repo}"
    urgent_then_audit = [f"{private_base}/{tail}" for tail in (
        f"contents/{root_lock}?ref={consumer_sha}", "dispatches", "actions/runs/20/attempts/1/jobs?per_page=100",
        f"contents/{nested_lock}?ref={consumer_sha}",
    )]
    assert [endpoint for endpoint in log if endpoint in urgent_then_audit] == urgent_then_audit
    assert not any(f"/{outside_repo}/" in endpoint for endpoint in log)
    print(public_report.strip())
    ok("workflow summary groups proved names, hides private data, and shares dispatch reads")

    summary.unlink()
    check(retirement_base, retired, [private_repo], inventory="partial", status=1, **audit_options)
    assert "App installation inventory incomplete" in summary.read_text()
    summary.unlink()
    result, posts, log, lookups, lines = run(retirement_base, retired, local=True, **audit_options)
    by_repo = dict(line.split(": ", 1) for line in lines if line.startswith(owner + "/"))
    assert not result and not posts and not lookups and not summary.exists()
    assert set(by_repo) == {row["full_name"] for row in repos if not row["archived"]} | {
        f"{owner}/{outside_repo}", f"{owner}/{unread_repo}",
    }
    assert by_repo[f"{owner}/{private_repo}"].split(", ") == [
        "agent/engineer", "hook/cloud-git-hooks", "output-style/old-fixture", "skill/old-fixture", "skill/private-forged",
        "skill/private-unpublished",
    ]
    assert by_repo[public].split(", ") == ["skill/old-fixture", f"unread install record ({nested_lock!r})"]
    assert by_repo[f"{owner}/{outside_repo}"] == by_repo[f"{owner}/absent"] == "hook/cloud-git-hooks"
    assert by_repo[repository] == by_repo[f"{owner}/disabled"] == "no official packages"
    assert by_repo[f"{owner}/{unread_repo}"] == f"unread install record ({root_lock!r})"
    assert log[0] == f"orgs/{owner}/repos?type=all&per_page=100"
    ok("local audit names every visible active repository and reports old, missing, and unread installs")

    result, posts, _, lookups, lines = run(retirement_base, retired, local=True, inventory="partial", **audit_options)
    assert result == 1 and not posts and not lookups and not summary.exists()
    assert "old-packages: inventory-unreadable cause=timeout" in lines
    assert not any("private-page" in line for line in lines)
    assert any(line.startswith(f"{public}: ") for line in lines)
    ok("partial local inventory keeps read rows and reports a sanitized timeout")

    result, posts, log, lookups, lines = run(retirement_base, retired, local=True, actions=True, **audit_options)
    assert result == 2 and not any((posts, log, lookups, lines)) and not summary.exists()
    ok("Actions refuses the named audit before reading or producing output")

    agent_changed = revision(retired, {"agents/runtime.md": runtime + "new content"},
                             "10T09", "fix(KEN-1001): update the current agent")
    check(retired, agent_changed, [private_repo], locks=installs(lock(old_agent), lock(ag("runtime", agent_changed))),
          message=f"consumer={private} outcome=sent reason=urgent-package-behind", **urgent_skill)
    ok("an urgent update to the current agent reaches a consumer with the old name")

with tempfile.TemporaryDirectory() as temp:
    fixture = Path(temp).resolve()
    git("init", "-q")
    for name, value in (("user.email", "fixture@example.test"), ("user.name", "Fixture"), ("gc.auto", "0"),
                        ("maintenance.auto", "false"), ("core.hooksPath", "/dev/null"), ("commit.gpgsign", "false")):
        git("config", name, value)
    check_sender()

print(f"pass: {passed}   fail: 0")
PY
