#!/usr/bin/env bash
# Surface: the central nightly and marked-push dispatch workflow and its sender.
# Inputs: .github/workflows/consumer-dispatch.yml, refresh/dispatch-consumers.py,
# refresh/kendex-refresh.yml, skills/harness-ci/tests/lib/gh-eval.py.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
TEST_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$TEST_DIR/../.."

python3 - "$ROOT" <<'PY'
import contextlib
import io
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import unittest.mock
import urllib.request
import zipfile

root = Path(sys.argv[1])
workflow = (root / ".github/workflows/consumer-dispatch.yml").read_text()
gh_eval = str(root / "skills/harness-ci/tests/lib/gh-eval.py")
caller = ".github/workflows/kendex-refresh.yml"
shipped = (root / "refresh/kendex-refresh.yml").read_bytes()
owner = "vanillagreencom"
repository = f"{owner}/kendex"
source = f"repos/{repository}"
sender = root / "refresh/dispatch-consumers.py"
repo_id = 42

# The hosted run proves elapsed timing. Check only two triggers, including
# one local-time occurrence outside the DST gap.
events = workflow.split("on:\n", 1)[1].split("\npermissions:", 1)[0]
assert [line for line in events.splitlines() if not line.strip().startswith("#")] == [
    "  push:", "    branches: [main]", "  schedule:",
    '    - cron: "23 22 * * *"', '      timezone: "America/Los_Angeles"',
]

def workflow_jobs(text):
    return dict(re.findall(r"(?m)^  (\w+):\n((?: {4}[^\n]*\n|\n)+)", text.split("jobs:\n", 1)[1]))

jobs = workflow_jobs(workflow)
assert set(jobs) == {"repair", "send"}
repair_job, send_job = jobs["repair"], jobs["send"]
assert "environment: kendex" in repair_job and "environment: kendex" in send_job
assert "run: python3 refresh/dispatch-consumers.py --repair" in repair_job
assert "KENDEX_DISPATCH_LINEAR_READ_KEY: ${{ secrets.KENDEX_DISPATCH_LINEAR_READ_KEY }}" in repair_job
repair_output = re.search(r"^      (\w+): \$\{\{ steps\.linear\.outputs\.(\w+) \}\}$", repair_job, re.M).groups()
assert not re.search(r"^concurrency:", workflow, re.M)
assert re.search(r"^    concurrency:\n(?:      #[^\n]+\n)*      group: \S+\n"
                 r"      queue: max\n      cancel-in-progress: false$", send_job, re.M)
steps = re.split(r"(?m)^      - ", send_job.split("    steps:\n", 1)[1])[1:]
checkout, mint, dispatch, upload = steps
assert "ref: ${{ github.sha }}" in checkout and "fetch-depth: 0" in checkout
assert "persist-credentials: false" in checkout
assert f"run: python3 {sender.relative_to(root)}" in dispatch
receipt_name = re.search(r"^      DISPATCH_RECEIPT_NAME: (\S+)$", send_job, re.M)[1]
dispatch_id = re.search(r"^        id: (\w+)$", dispatch, re.M)[1]
receipt_output = f"steps.{dispatch_id}.outputs.receipt"
assert "if: ${{ always() && " + receipt_output + " != '' }}" in upload
assert re.search(r"^        uses: actions/upload-artifact@[0-9a-f]{40}\b", upload, re.M)
assert "name: ${{ env.DISPATCH_RECEIPT_NAME }}" in upload
assert "path: ${{ " + receipt_output + " }}" in upload

def repair(label_reply, subject):
    def linear(request, *, timeout):
        assert request.full_url == "https://api.linear.app/graphql" and timeout > 0
        payload = json.loads(request.data)
        assert payload["variables"] == {"id": "KEN-5294"}
        assert "labels(" in payload["query"] and "name" in payload["query"]
        return io.BytesIO(json.dumps(label_reply).encode())

    with tempfile.TemporaryDirectory() as temp:
        event, output = Path(temp) / "event.json", Path(temp) / "output"
        event.write_text(json.dumps(dict(head_commit=dict(message=subject + "\n\nKEN-5284"))))
        conf = dict(GITHUB_EVENT_PATH=str(event), GITHUB_OUTPUT=str(output), KENDEX_DISPATCH_LINEAR_READ_KEY="fixture")
        printed = io.StringIO()
        with unittest.mock.patch.dict(os.environ, conf, clear=True), \
             unittest.mock.patch.object(sys, "argv", [str(sender), "--repair"]), \
             unittest.mock.patch.object(urllib.request, "urlopen", side_effect=linear) as request, \
             contextlib.redirect_stdout(printed):
            runpy.run_path(str(sender), run_name="__main__")
        assert request.call_count == (label_reply is not None)
        assert "private-error" not in printed.getvalue()
        return dict([output.read_text().strip().split("=", 1)]), printed.getvalue().strip()

def labels(*names, priority=1, more=False):
    return {"data": {"issue": {"priority": priority, "labels": {
        "nodes": [{"name": name} for name in names], "pageInfo": {"hasNextPage": more},
    }}}}

upstream, downstream = repair_output
marked = None
for reply, subject, expected, reason in (
    (labels("refresh-now", priority=3), "fix(KEN-5294): Follow KEN-5283", "true", "linear-refresh-now"),
    (labels(), "Release KEN-5294", "false", "linear-unmarked"),
    (labels("Refresh-Now"), "Refresh KEN-5294", "false", "linear-unmarked"),
    (labels("refresh-now", more=True), "Refresh KEN-5294", "false", "linear-response-unreadable"),
    ({"errors": [{"message": "private-error"}]}, "Refresh KEN-5294", "false", "linear-response-unreadable"),
    (None, "Refresh KEN-5294 and KEN-5283", "false", "subject-issue-ambiguous"),
):
    outputs, line = repair(reply, subject)
    assert outputs == {downstream: expected} and line.endswith(f"reason={reason}"), (expected, line)
    if expected == "true":
        marked = {upstream: outputs[downstream]}

def check_routes(text):
    parsed = workflow_jobs(text)
    requests = []
    for name in ("repair", "send"):
        job = parsed[name]
        needs = re.search(r"^    needs: (\w+)$", job, re.M)
        clause = re.search(r"^    if: \$\{\{ (.+) \}\}$", job, re.M)[1]
        requests.append(f"{name}\t{needs[1] if needs else ''}\t{clause}\n")
    for event, repo, ref, attempt, result, outputs, wanted in (
        ("schedule", repository, "main", 1, "skipped", {}, ["send"]),
        ("schedule", repository, "main", 2, "skipped", {}, []),  # receipt could have been lost after POST
        ("push", repository, "main", 1, "success", marked, ["repair", "send"]),
        ("push", repository, "main", 1, "success", {upstream: "false"}, ["repair"]),
        ("push", repository, "main", 1, "failure", marked, ["repair"]),
        ("push", repository, "main", 2, "success", marked, []),  # label could have changed since merge
        ("push", repository, "other", 1, "success", marked, []),
        ("push", "test/fork", "main", 1, "success", marked, []),
        ("pull_request", repository, "main", 1, "success", marked, []),
        ("workflow_dispatch", repository, "main", 1, "success", marked, []),
    ):
        context = dict(github=dict(repository=repo, ref=f"refs/heads/{ref}", event_name=event, run_attempt=attempt),
                       needs=dict(repair=dict(result=result, outputs=outputs)))
        evaluated = subprocess.run([sys.executable, gh_eval, "jobs", json.dumps(context)],
                                   input="".join(requests), capture_output=True, text=True, check=True, timeout=10)
        assert evaluated.stdout.splitlines() == wanted, "wrong job route"

check_routes(workflow)
for old, new in (
    ("!cancelled() && ", "success() && "),  # the skipped repair job must allow a night
    ("github.run_attempt == 1 && (", "true && ("),  # a lost receipt cannot admit a rerun
):
    assert workflow.count(old) == 1
    try:
        check_routes(workflow.replace(old, new))
    except AssertionError as error:
        assert error.args == ("wrong job route",)
    else:
        raise AssertionError("must-fail control accepted a changed dispatch job route")

def repo(name, identifier, private=True):
    return dict(id=identifier, full_name=f"{owner}/{name}", default_branch="trunk",
                archived=False, disabled=False, private=private)

private_repo, public_repo = "private-first", "public-last"
private, public = "43", f"{owner}/{public_repo}"
both = [private_repo, public_repo]
repos = [repo("kendex", repo_id, False), repo(private_repo, 43), repo("private-absent", 44),
         repo("private-disabled", 45), repo(public_repo, 46, False)]
consumer_sha = "f" * 40
real_run = subprocess.run

def git(*args):
    return real_run(["git", *args], cwd=fixture, capture_output=True, text=True, check=True, timeout=10).stdout.strip()

def revision(parent, changes):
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
    git("commit", "-qm", "fixture catalog revision")
    return git("rev-parse", "HEAD")

def output_row(label, outcome, reason):
    return f"consumer-dispatch: consumer={label} outcome={outcome} reason={reason}"

def run(trigger, *, main=None, event="schedule", previous=None, origin_event="push", receipt_faults=(),
        inventory="full", denied=False, post_failure=None, locks=None, trees=None, gates=None, fail_write=False,
        unread_tree=False, script=sender):
    git("checkout", "--detach", "-q", trigger)
    git("update-ref", "refs/remotes/origin/main", main or trigger)
    log = []
    gates = gates or {}
    artifact_reads = 0
    receipt_fault = None
    run_id = 101 if previous is None else 102
    conf = dict(
        GITHUB_REPOSITORY=repository, GITHUB_REPOSITORY_ID=str(repo_id), GITHUB_SHA=trigger,
        GITHUB_RUN_ID=str(run_id), GITHUB_RUN_ATTEMPT="1", GITHUB_EVENT_NAME=event,
        GH_TOKEN="source-fixture", FLEET_TOKEN="fleet-fixture", DISPATCH_RECEIPT_NAME=receipt_name,
    )

    def command(args, *, env=None, capture_output, timeout):
        nonlocal artifact_reads, receipt_fault
        if args[0] == "git":
            if unread_tree and args[1] == "ls-tree":
                return subprocess.CompletedProcess(args, 128, b"", b"private-git-error")
            return real_run(args, cwd=fixture, capture_output=capture_output, timeout=timeout)
        assert args[:4] == ["gh", "api", "--hostname", "github.com"]
        endpoint = args[-1]
        log.append(endpoint)
        assert "FLEET_TOKEN" not in env and capture_output and timeout > 0
        assert env["GH_TOKEN"] == ("source-fixture" if endpoint.startswith(source + "/") else "fleet-fixture")

        def answer(value=b"", code=0):
            data = value if isinstance(value, bytes) else json.dumps(value).encode()
            return subprocess.CompletedProcess(args, code, data, b"private-transport-error")

        def page(value):
            assert args[4:-1] == ["--paginate", "--jq", "@json"]
            return json.dumps(value).encode() + b"\n"

        if endpoint == source + f"/actions/artifacts?name={receipt_name}":
            receipt_fault = receipt_faults[artifact_reads] if artifact_reads < len(receipt_faults) else None
            artifact_reads += 1
            if receipt_fault == "listing":
                return answer(b"private-api-body", code=1)
            artifacts = []
            if previous is not None:
                artifacts.append(dict(id=7, expired=receipt_fault == "expired", created_at="2026-11-18T08:00:00Z",
                                      workflow_run=dict(id=previous["run"], head_branch="main",
                                                        head_sha=previous["trigger"], repository_id=repo_id,
                                                        head_repository_id=repo_id)))
            return answer(page({"total_count": len(artifacts) + (receipt_fault == "incomplete"), "artifacts": artifacts}))
        if previous is not None and endpoint == source + f"/actions/runs/{previous['run']}":
            return answer(dict(id=previous["run"], path=".github/workflows/consumer-dispatch.yml",
                               event="workflow_dispatch" if receipt_fault == "origin" else origin_event,
                               head_branch="main", head_sha=previous["trigger"], repository=dict(id=repo_id),
                               head_repository=dict(id=repo_id), status="in_progress"))
        if previous is not None and endpoint == source + f"/actions/runs/{previous['run']}/attempts/1":
            return answer(dict(id=previous["run"], run_attempt=2 if receipt_fault == "attempt" else 1,
                               run_started_at="2026-11-18T00:00:00Z"))
        if endpoint == source + "/actions/artifacts/7/zip":
            if receipt_fault == "archive":
                return answer(b"private-unreadable")
            archive = io.BytesIO()
            with zipfile.ZipFile(archive, "w") as saved:
                payload = dict(previous)
                if receipt_fault == "payload":
                    payload["run"] = -1
                if receipt_fault == "coverage":
                    payload["attempted"] = "b" * 40  # no corresponding Git object
                saved.writestr("receipt.json", json.dumps(payload))
            return answer(archive.getvalue())

        if endpoint == "installation/repositories":
            first_page = page({"total_count": len(repos), "repositories": repos[:3]})
            if inventory == "timeout":
                raise subprocess.TimeoutExpired(args, timeout, output=first_page)
            if inventory == "interrupted":
                return answer(first_page + b'{"total_count":', code=1)
            if inventory == "missing-page":
                return answer(first_page)
            if inventory == "no-source":
                return answer(page({"total_count": len(repos) - 1, "repositories": repos[1:]}))
            if inventory == "source-only":
                return answer(page({"total_count": 1, "repositories": repos[:1]}))
            return answer(first_page + page({"total_count": len(repos), "repositories": repos[3:]}))

        _, org, name, tail = endpoint.split("/", 3)
        assert org == owner and name != "kendex"
        if tail == "actions/workflows":
            workflows = [] if name == "private-absent" else [dict(
                id=8, path=caller, state="disabled_manually" if name == "private-disabled" else "active",
            )]
            return answer(page(dict(total_count=len(workflows), workflows=workflows)))
        if tail == f"contents/{caller}?ref=trunk":
            assert name not in {"private-absent", "private-disabled"}
            return answer(code=1) if name == private_repo and denied else answer(shipped)
        if tail == "git/ref/heads/trunk":
            return answer(dict(object=dict(sha=consumer_sha)))
        if tail.startswith("contents/"):
            assert args[4:-1] == ["--header", "Accept: application/vnd.github.raw+json"]
            path, ref = tail.removeprefix("contents/").split("?ref=")
            assert ref == consumer_sha
            lock = (locks or {}).get((name, path))
            return answer(lock) if lock is not None else answer(code=1)
        if tail == f"git/trees/{consumer_sha}?recursive=1":
            return answer((trees or {}).get(name, dict(truncated=False, tree=[])))
        if tail == "actions/workflows/kendex-refresh.yml/runs?status=waiting&per_page=1":
            case = gates.get(name, "clear")
            if case == "unreadable":
                return answer(code=1)
            waiting = [dict(id=12, status="waiting")] if case == "waiting" else []
            return answer(dict(total_count=len(waiting), workflow_runs=waiting))
        if tail == "dispatches":
            clear = str(gates.get(name, "clear") == "clear").lower()
            assert args[4:-1] == ["--method", "POST", "--raw-field", "event_type=kendex-refresh",
                                  "--field", f"client_payload[gate_clear]={clear}"]
            if name == private_repo and post_failure == "refused":
                return answer(code=1)
            if name == private_repo and post_failure == "timeout":
                raise subprocess.TimeoutExpired(args, timeout)
            return answer()
        raise AssertionError(endpoint)

    with tempfile.TemporaryDirectory() as temp:
        output = Path(temp) / "output"
        if fail_write:
            output.mkdir()
        printed = io.StringIO()
        env = dict(os.environ, **conf, RUNNER_TEMP=temp, GITHUB_OUTPUT=str(output))
        with unittest.mock.patch.dict(os.environ, env, clear=True), \
             unittest.mock.patch.object(subprocess, "run", side_effect=command), \
             unittest.mock.patch.object(sys, "argv", [str(script)]), contextlib.redirect_stdout(printed):
            try:
                runpy.run_path(str(script), run_name="__main__")
            except SystemExit as exit:
                result = exit.code
            else:
                raise AssertionError("sender exited without a verdict")
        record = Path(temp) / "receipt.json"
        receipt = None
        if output.is_file():
            assert output.read_text().splitlines() == [f"receipt={record}"]
            receipt = json.loads(record.read_text())
    assert "private-" not in printed.getvalue()
    posts = [endpoint.split("/")[2] for endpoint in log if endpoint.endswith("/dispatches")]
    return result, posts, receipt, log, printed.getvalue().splitlines(), artifact_reads

root_lock = ".kendex-lock.json"
nested_lock = "nested/.kendex-lock.json"

def lock(kind, name, provenance=repository, version=11):
    item = dict(kind=kind, name=name)
    if version == 12:
        return dict(version=version, installations={"ref": item},
                    entries={"item": dict(installation="ref", sourceRepo=provenance)})
    return dict(version=version, entries={"item": dict(item, sourceRepo=provenance)})

def check_sender():
    skill = "skills/review-gate/"
    runtime = "---\nname: runtime\nrole: engineer\n---\n"
    a = revision(None, {skill + "SKILL.md": "name: review-gate", skill + "references/old.md": "old",
                        "hooks/cloud-git-hooks.sh": "old", "agents/runtime.md": runtime + "old",
                        "agents/maintainer.md": "---\nname: maintainer\nrole: engineer\n---\n",
                        "agents/reviewer-runtime.md": "---\nname: reviewer-runtime\nrole: 'reviewer'\n---\n",
                        "pi-extensions/pi-hooks/package.json": '{"name":"@vanillagreen/pi-hooks"}',
                        "pi-extensions/pi-hooks/index.ts": "code"})
    b = revision(a, {skill + "references/old.md": "new"})
    c = revision(b, {"hooks/cloud-git-hooks.sh": "new"})
    d = revision(c, {skill + "tests/row.sh": "test", skill + "evals/demo.md": "eval",
                     skill + "DEVELOPMENT.md": "notes", skill + "build/CACHEDIR.TAG":
                     "Signature: 8a477f597d28d172789f06886806bc55", skill + "build/cached": "artifact",
                     skill + "scripts/__pycache__/module.pyc": "cache", ".agents/skills/review-gate/SKILL.md": "render",
                     ".kendex-lock.json": "record", "docs/notes.md": "docs",
                     "kendex.toml": '[marketplace]\nname = "metadata"\n'})
    large = {skill + f"references/file-{index:03}.md": "content" for index in range(301)}
    large["hooks/cloud-git-hooks.sh"] = "after"
    e = revision(d, large)
    f = revision(e, {skill + "references/old.md": None, "skills/replacement/SKILL.md": "name: replacement",
                     "skills/replacement/references/old.md": "new",
                     "pi-extensions/pi-hooks/package.json": '{"name":"@vanillagreen/pi-hooks-next"}',
                     "agents/runtime.md": runtime + "new", skill + "examples/tests/data": "shipped example"})

    def covered(sha):
        return dict(run=101, attempt=1, trigger=sha, attempted=sha)

    first = lock("skill", "review-gate", version=12)
    last = lock("hook", "cloud-git-hooks")
    matches = {(private_repo, root_lock): first, (public_repo, root_lock): last}
    no_match = lock("skill", "review-gate", provenance=f"{owner}/another")
    for head, old, locks, expected in [
        # Empty receipt still needs an install.
        (a, None, matches, both),
        (a, None, {(private_repo, root_lock): first}, [private_repo]),
        (c, a, matches, both),  # more than one merge since the previous send
        (b, a, matches, [private_repo]),
        (c, b, matches, [public_repo]),
        (d, c, matches, []),
        (e, d, matches, both),  # more than 300 paths, with both consumers affected
        (e, d, {**matches, (public_repo, root_lock): no_match}, [private_repo]),
        (f, e, {**matches, (public_repo, root_lock): lock("pi-extension", "@vanillagreen/pi-hooks")}, both),
        (f, e, {**matches, (public_repo, root_lock): lock("pi-extension", "@vanillagreen/pi-hooks-next")}, both),
        (f, e, {(private_repo, root_lock): lock("agent", "runtime"), (public_repo, root_lock): lock("agent", "maintainer")},
         [private_repo]),
    ]:
        result, posts, receipt, log, lines, _ = run(head, previous=covered(old) if old else None, locks=locks)
        assert (result, posts, receipt["attempted"]) == (0, expected, head), (head, posts, lines)
        assert all(any(line.startswith(f"consumer-dispatch: consumer={label} outcome=") for line in lines)
                   for label in (private, public))
        if head == d:
            assert not any("/git/ref/heads/" in url for url in log)
            assert output_row(private, "skipped", "no-rendered-package-changed") in lines

    # Separate deletion and nested-name tests so neither can hide a missed change in the other.
    deletion = revision(e, {skill + "references/old.md": None})
    example = revision(e, {skill + "examples/tests/data": "shipped"})
    for head in (deletion, example):
        assert run(head, previous=covered(e), locks=matches)[1] == [private_repo]

    # An agent only gets the manifest inputs that apply to its name or role.
    config = '[agent-frontmatter.claude]\nruntime = { pane = false }\n'
    config_base = revision(a, {"kendex.toml": config})
    runtime_lock = lock("agent", "runtime")
    maintainer_lock = lock("agent", "maintainer")
    reviewer_lock = lock("agent", "reviewer-runtime")
    for name, manifest, private_install, public_install, expected in (
        ("claude override", config.replace("false", "true"), runtime_lock, maintainer_lock, [private_repo]),
        ("reviewer skill fallback", config + '[agent-skills]\nruntime = ["review-gate"]\n',
         reviewer_lock, maintainer_lock, [private_repo]),
        ("role skills", config + '[role-skills]\nengineer = ["review-gate"]\n',
         runtime_lock, reviewer_lock, [private_repo]),
        ("role policy", config + '[role-policy.claude.reviewer]\ndeny-tools = ["AskUserQuestion"]\n',
         runtime_lock, reviewer_lock, [public_repo]),
        ("shared prefix", 'agent-prompt-prefix = "Managed"\n' + config, runtime_lock, maintainer_lock, both),
        ("metadata", config + '[marketplace]\nname = "New Name"\n[bundles.example]\nagents = ["runtime"]\n',
         runtime_lock, maintainer_lock, []),
    ):
        head = revision(config_base, {"kendex.toml": manifest})
        result, posts, _, _, lines, _ = run(head, previous=covered(config_base),
            locks={(private_repo, root_lock): private_install, (public_repo, root_lock): public_install})
        assert (result, posts) == (0, expected), (name, posts, lines)

    # A repair selects its own SHA even if main moved. The subsequent night takes the remainder.
    result, posts, repair_receipt, _, lines, _ = run(b, main=c, event="push", previous=covered(a), locks=matches)
    assert (result, posts, repair_receipt["attempted"]) == (0, [private_repo], b), lines
    result, posts, nightly_receipt, _, _, _ = run(c, previous=repair_receipt, locks=matches)
    assert (result, posts, nightly_receipt["attempted"]) == (0, [public_repo], c)
    result, posts, record, log, lines, _ = run(b, main=c, event="push", previous=nightly_receipt, origin_event="schedule")
    assert (result, posts, record) == (0, [], None) and "installation/repositories" not in log
    assert lines == ["consumer-dispatch: outcome=covered"]
    result, posts, record, _, lines, _ = run(b, main=c, previous=nightly_receipt, origin_event="schedule")
    assert (result, posts, record) == (0, [], None)
    assert output_row(public, "skipped", "already-covered") in lines
    result, posts, record, _, lines, _ = run(c, previous=nightly_receipt, origin_event="schedule")
    assert (result, posts, record["attempted"]) == (0, [], c)
    assert output_row(private, "skipped", "already-covered") in lines

    # A nested install can prove a match. An unread lock never admits a POST.
    manifest = dict(path="nested/kendex.toml", type="blob", mode="100644")
    nested = dict(path=nested_lock, type="blob", mode="100644")
    lock_cases = [
        ({(public_repo, root_lock): no_match, (public_repo, nested_lock): first}, [public_repo],
         [manifest, nested], "installed-package-changed"),
        ({(public_repo, nested_lock): first}, [public_repo], [manifest, nested], "installed-package-changed"),
        ({(public_repo, root_lock): no_match}, [], [manifest], "lock-scope-missing"),
        ({(public_repo, root_lock): no_match}, [], [manifest, nested], "lock-command-failed"),
        ({(public_repo, root_lock): {"version": 12, "entries": first["entries"]}}, [], [], "lock-malformed-response"),
        ({(public_repo, root_lock): lock("agent", "engineer")}, [], [], "lock-agent-identity-unrecognized"),
    ]
    for locks, expected, tree, reason in lock_cases:
        head, old = (f, e) if reason == "lock-agent-identity-unrecognized" else (b, a)
        result, posts, _, _, lines, _ = run(head, previous=covered(old), locks=locks,
                                            trees={public_repo: dict(truncated=False, tree=tree)})
        outcome = "sent" if expected else "skipped"
        assert (result, posts) == (0, expected)
        assert any(line.split(" gate-clear=")[0] == output_row(public, outcome, reason) for line in lines), lines
    for provenance, expected, reason in (
        (f"git@github.com:{repository.upper()}.git", [public_repo], "installed-package-changed"),
        (f"https://www.github.com/{repository.upper()}.git/", [public_repo], "installed-package-changed"),
        (f"ssh://git@github.com/{repository}.git", [public_repo], "installed-package-changed"),
        (f"http://github.com/{repository}", [public_repo], "installed-package-changed"),
        (f"git@github.com:{owner}/another.git", [], "no-installed-package-changed"),
        ("./local-catalog", [public_repo], "lock-source-unrecognized"),
    ):
        # Exact installed names use the same source identity at the root and under a project.
        locks = {(public_repo, root_lock): no_match, (public_repo, nested_lock): lock("skill", "review-gate", provenance)}
        result, posts, _, _, lines, _ = run(b, previous=covered(a), locks=locks,
            trees={public_repo: dict(truncated=False, tree=[manifest, nested])})
        assert (result, posts) == (0, expected), (provenance, lines)
        outcome = "sent" if expected else "skipped"
        assert any(line.split(" gate-clear=")[0] == output_row(public, outcome, reason) for line in lines), lines
    result, posts, _, _, lines, _ = run(b, previous=covered(a), locks={(public_repo, root_lock): no_match},
                                        trees={public_repo: dict(truncated=True, tree=[])})
    assert (result, posts) == (0, []) and output_row(public, "skipped", "lock-tree-incomplete") in lines

    # Receipt failures stop before discovery or POST. A transient one recovers on the same run.
    for fault, cause in (
        ("listing", "listing-command-failed"), ("incomplete", "listing-incomplete"),
        ("expired", "listing-expired"), ("origin", "origin-mismatch"), ("archive", "archive-malformed-response"),
        ("payload", "payload-identity-mismatch"), ("attempt", "attempt-mismatch"),
        ("coverage", "coverage-git-command-failed"),
    ):
        result, posts, record, log, lines, reads = run(b, previous=covered(a), locks=matches,
                                                      receipt_faults=(fault, fault))
        assert (result, posts, record, reads) == (1, [], None, 2), (fault, lines)
        assert "installation/repositories" not in log
        assert lines == [f"consumer-dispatch: receipt=unreadable read={i} cause={cause}" for i in (1, 2)], lines
    result, posts, _, log, lines, reads = run(b, previous=covered(a), locks=matches, receipt_faults=("listing",))
    assert (result, posts, reads) == (0, [private_repo], 2)
    assert lines[0].endswith("read=1 cause=listing-command-failed")
    assert log[1].endswith(f"/actions/artifacts?name={receipt_name}")

    # A legacy push could have recorded a later main SHA. Keep that coverage across adoption.
    result, posts, record, _, _, _ = run(b, main=c, event="push", previous=dict(covered(a), attempted=c))
    assert (result, posts, record) == (0, [], None)
    for options, cause in (
        (dict(main=a), "main=unreadable cause=trigger-missing"),
        (dict(unread_tree=True), "catalog=unreadable cause=git-command-failed"),
    ):
        result, posts, record, _, lines, _ = run(b, previous=covered(a), locks=matches, **options)
        assert (result, posts, record) == (1, [], None) and cause in lines[0]

    for options, expected, failure in (
        (dict(denied=True), [public_repo], "caller-command-failed:1"),
        (dict(inventory="timeout"), [private_repo], "inventory-timeout:1"),
        (dict(inventory="interrupted"), [private_repo], "inventory-command-failed:1"),
        (dict(inventory="missing-page"), [private_repo], "inventory-incomplete:1"),
        (dict(inventory="no-source"), both, "inventory-source-missing:1"),
        (dict(inventory="source-only"), [], "no-eligible-callers:1"),
        (dict(post_failure="refused"), both, "post-command-failed:1"),
        (dict(post_failure="timeout"), both, "post-timeout:1"),
        (dict(fail_write=True), both, "receipt-write:1"),
    ):
        result, posts, record, _, lines, _ = run(c, previous=covered(a), locks=matches, **options)
        assert (result, posts) == (1, expected)
        assert lines[-1].endswith(f"failures={failure}")
        assert (record is None) == (options.get("inventory") == "source-only" or options.get("fail_write", False))
    result, posts, _, _, lines, _ = run(c, previous=covered(a), locks=matches,
                                       gates={private_repo: "waiting", public_repo: "unreadable"})
    assert (result, posts) == (0, both)
    assert sum(line.endswith("gate-clear=false") for line in lines) == 2

    # Exercise the sender after removing each guard. The same fixtures must expose the change.
    body = sender.read_text()
    with tempfile.TemporaryDirectory() as temp:
        mutant = Path(temp) / sender.name
        for old, new, head, before, faults, expected_posts, expected_reads in (
            ('parts[0] in skill_root_exclusions', 'False', d, c, (), [private_repo], 1),
            ('reason not in send_reasons', 'False', b, a, (), both, 1),
            ('for read in (1, 2):', 'for read in (2,):', b, a, ("listing",), [], 1),
        ):
            assert body.count(old) == 1
            mutant.write_text(body.replace(old, new))
            _, posts, _, _, _, reads = run(head, previous=covered(before), locks=matches, script=mutant,
                                          receipt_faults=faults)
            assert (posts, reads) == (expected_posts, expected_reads), (old, posts, reads)

with tempfile.TemporaryDirectory() as temp:
    fixture = Path(temp).resolve()
    git("init", "-q")
    for name, value in (("user.email", "fixture@example.test"), ("user.name", "Fixture"), ("gc.auto", "0"),
                        ("maintenance.auto", "false"), ("core.hooksPath", "/dev/null"), ("commit.gpgsign", "false")):
        git("config", name, value)
    check_sender()

print("consumer-dispatch: route, receipt, coverage, and fleet checks passed")
PY
