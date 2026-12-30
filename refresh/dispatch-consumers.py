# Send refresh requests for urgent changes or missed consumer nights.
import http.client
import json
import os
import pathlib
import re
import subprocess
import time
import tomllib
import urllib.parse
import urllib.request
from collections import Counter
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from functools import cache
from typing import NamedTuple

caller = ".github/workflows/kendex-refresh.yml"
catalog_dirs = ("agents", "commands", "hooks", "pi-extensions", "skills")
catalog_manifest = "kendex.toml"
# crates/core/src/source_read.rs owns this skill walk in rendered_item:
# NOT_RENDERED applies at the skill root and TOOL_STATE at every depth.
skill_root_exclusions = {"tests", "evals", "DEVELOPMENT.md"}
skill_tree_exclusions = {".git", "node_modules", ".venv", "__pycache__", ".pytest_cache"}
# CACHE_TAG_SIGNATURE in the same walk identifies nested build output.
cache_tag = b"Signature: 8a477f597d28d172789f06886806bc55"

class ApiError(Exception):
    def __init__(self, code, output=b""):
        super().__init__(code)
        self.code = code
        self.output = output

unreadable = (ApiError, KeyError, TypeError, ValueError, OSError)

def gh(endpoint, *options, timeout=45):
    # Private response bodies and credentials stay out of this public log.
    env = dict(os.environ)
    env["GH_TOKEN"] = env.pop("FLEET_TOKEN")
    try:
        result = subprocess.run(
            ["gh", "api", "--hostname", "github.com", *options, endpoint],
            env=env, capture_output=True, timeout=timeout,
        )
    except subprocess.TimeoutExpired as error:
        raise ApiError("timeout", error.stdout or b"") from None
    except OSError:
        raise ApiError("launch-failed") from None
    if result.returncode:
        raise ApiError("command-failed", result.stdout)
    return result.stdout

def get(endpoint, *, timeout=45):
    return json.loads(gh(endpoint, timeout=timeout))

def contents(base, path, ref):
    return gh(f"{base}/contents/{urllib.parse.quote(path)}?ref={urllib.parse.quote(ref, safe='')}",
              "--header", "Accept: application/vnd.github.raw+json")

def pages(endpoint):
    # gh's jq filter writes one JSON line per fully read page. A later
    # request can fail before a slurped JSON array would have been closed.
    failure = None
    try:
        output = gh(endpoint, "--paginate", "--jq", "@json")
    except ApiError as error:
        output, failure = error.output, error
    for line in output.split(b"\n")[:-1]:
        try:
            yield json.loads(line)
        except ValueError:
            if failure is not None:
                raise failure from None
            raise ApiError("malformed-page") from None
    if failure is not None:
        raise failure
    if not output.endswith(b"\n"):
        raise ApiError("incomplete-page")

def git(*args, absent_ok=False):
    try:
        result = subprocess.run(["git", *args], capture_output=True, timeout=45)
    except subprocess.TimeoutExpired:
        raise ApiError("git-timeout") from None
    if absent_ok and result.returncode == 1:
        return None
    if result.returncode:
        raise ApiError("git-command-failed")
    return result.stdout

def includes(older, newer):
    if not all(re.fullmatch(r"[0-9a-f]{40}", sha) for sha in (older, newer)):
        raise ApiError("invalid-commit")
    return git("merge-base", "--is-ancestor", older, newer, absent_ok=True) is not None

class PushRange(NamedTuple):
    after: str
    night: str | None
    packages: set[tuple[str, str]]
    immediate: set[tuple[str, str]]

class Need(NamedTuple):
    immediate: bool
    reason: str

@dataclass
class PendingStart:
    repo: dict
    label: str
    reason: str
    before_send: set[int] | None
    sent_at: datetime
    attempts: int
    cause: str = "no-workflow-start"

def instant(value):
    if type(value) is int:
        return datetime.fromtimestamp(value, UTC)
    result = datetime.fromisoformat(value)
    if result.utcoffset() is None:
        raise ValueError("timestamp-without-zone")
    return result.astimezone(UTC)

def preceding_night(before, pushed_at):
    # refresh/kendex-refresh.yml owns the consumers' 08:43 UTC opportunity.
    cutoff = pushed_at.replace(hour=8, minute=43, second=0, microsecond=0)
    if cutoff >= pushed_at:
        cutoff -= timedelta(days=1)
    # Start at the pre-push SHA: no commit in this push was on main last
    # night. First-parent committer time approximates when older merges
    # reached main; merge queue preparation can predate publication.
    return git("rev-list", "--first-parent", "-1", f"--before={cutoff.isoformat()}", before).decode().strip() or None

@cache
def catalog_tree(ref):
    files = {}
    # Read complete local trees, independent of the Compare API's file limit.
    for row in git("ls-tree", "-r", "-z", ref, "--", *catalog_dirs, catalog_manifest).split(b"\0")[:-1]:
        meta, path = row.split(b"\t", 1)
        mode, _, blob = meta.split()
        if mode in (b"100644", b"100755"):
            files[os.fsdecode(path)] = blob.decode("ascii")
    return files

@cache
def catalog_files(ref):
    return dict(rendered_files(ref))

def rendered_files(ref):
    tree = catalog_tree(ref)

    @cache
    def tagged(directory):
        marker = tree.get(f"{directory}/CACHEDIR.TAG")
        return marker is not None and git("cat-file", "blob", marker).startswith(cache_tag)

    @cache
    def pi_name(marker):
        name = json.loads(git("cat-file", "blob", marker))["name"]
        if not isinstance(name, str) or not name:
            raise ApiError("pi-package-name")
        return name

    for path, blob in tree.items():
        if path == catalog_manifest:
            continue
        directory, package, *parts = path.split("/")
        if directory == "skills":
            if not parts or parts[0] in skill_root_exclusions or skill_tree_exclusions.intersection(parts):
                continue
            if f"skills/{package}/SKILL.md" not in tree:
                continue
            if any(tagged("/".join(("skills", package, *parts[:depth]))) for depth in range(1, len(parts))):
                continue
            yield path, (blob, ((directory.removesuffix("s"), package),))
        elif directory == "pi-extensions":
            marker = tree.get(f"pi-extensions/{package}/package.json")
            if parts and marker is not None:
                yield path, (blob, (("pi-extension", package), ("pi-extension", pi_name(marker))))
        elif not parts:
            extension = ".sh" if directory == "hooks" else ".md"
            if package.endswith(extension):
                yield path, (blob, ((directory.removesuffix("s"), package.removesuffix(extension)),))

@cache
def catalog_agent_names(snapshot):
    return {path.removeprefix("agents/").removesuffix(".md") for path in catalog_tree(snapshot)
            if path.startswith("agents/") and path.endswith(".md") and path.count("/") == 1}

def agent_role(blob):
    # The catalog's top-level role scalar is read by parse_source_agent in
    # crates/core/src/render/agent/source.rs. Ignore roles mentioned in the body.
    lines = iter(git("cat-file", "blob", blob).decode().splitlines())
    if next(lines, "").rstrip() != "---":
        raise ApiError("agent-frontmatter-unreadable")
    role = None
    for line in lines:
        if line.rstrip() in ("---", "..."):
            return role
        key, _, value = line.partition(":")
        if key.rstrip() == "role":
            role = value.strip()
            quoted = re.fullmatch(r"""(['"])([a-z]+)\1(?:\s+#.*)?""", role)
            if quoted:
                role = quoted[2]
            if role and not re.fullmatch(r"[a-z]+", role):
                raise ApiError("agent-role-unreadable")
    raise ApiError("agent-frontmatter-unreadable")

def agent_manifest_inputs(blob):
    if blob is None:
        return {}
    manifest = tomllib.loads(git("cat-file", "blob", blob).decode())
    # SourceConfig in crates/core/src/source/config.rs reads these agent
    # render inputs. Marketplace and bundle metadata do not enter the render.
    return {key: manifest[key] for key in ("agent-frontmatter", "agent-skills", "role-skills",
                                          "role-policy", "agent-prompt-prefix") if key in manifest}

def agent_inputs(config, name, role, available):
    # crates/core/src/mapping.rs::upstream_skills owns the reviewer- fallback
    # and the union of the agent and role skill rows offered by the catalog.
    mappings = config.get("agent-skills", {})
    assigned = mappings.get(name, mappings.get(name.removeprefix("reviewer-"), []))
    skills = available.intersection(assigned + config.get("role-skills", {}).get(role, []))
    overrides = {harness: agents[name] for harness, agents in config.get("agent-frontmatter", {}).items()
                 if agents.get(name)}
    # crates/core/src/render/agent/role_policy.rs reads one rule per harness and role.
    policies = {harness: rules[role] for harness, rules in config.get("role-policy", {}).items()
                if rules.get(role)}
    return config.get("agent-prompt-prefix", ""), skills, overrides, policies

def changed_agent_inputs(previous, snapshot):
    old, new = catalog_tree(previous), catalog_tree(snapshot)
    before, after = old.get(catalog_manifest), new.get(catalog_manifest)
    if before == after:
        return
    old_config, new_config = agent_manifest_inputs(before), agent_manifest_inputs(after)
    if old_config == new_config:
        return

    def available_skills(tree):
        return {path.split("/")[1] for path in tree
                if path.startswith("skills/") and path.endswith("/SKILL.md") and path.count("/") == 2}

    old_skills, new_skills = available_skills(old), available_skills(new)
    for name in catalog_agent_names(previous) & catalog_agent_names(snapshot):
        path = f"agents/{name}.md"
        # The source-file comparison already selected agents whose own bytes changed.
        if old[path] != new[path]:
            continue
        role = agent_role(new[path])
        if agent_inputs(old_config, name, role, old_skills) != agent_inputs(new_config, name, role, new_skills):
            yield "agent", name

@cache
def changed_packages(previous, snapshot):
    # Compare both sides so deletions, moves and Pi package renames preserve
    # the names consumers may still have in their locks.
    if previous == snapshot:
        return set()
    old = catalog_files(previous)
    new = catalog_files(snapshot)
    changed = set()
    for path in old.keys() | new.keys():
        before, after = old.get(path), new.get(path)
        if before != after:
            for entry in (before, after):
                if entry is not None:
                    changed.update(entry[1])
    changed.update(changed_agent_inputs(previous, snapshot))
    return changed

def github_catalog(reference):
    # crates/core/src/source_ref/identity.rs::owner_repo defines the GitHub
    # spellings and folds the host, case, trailing slash and .git suffix.
    reference = reference.strip()
    if not reference.isascii():
        return None
    reference = reference.lower().rstrip("/").removesuffix(".git")
    for scheme in ("https://", "http://", "ssh://git@"):
        if reference.startswith(scheme):
            host, _, reference = reference.removeprefix(scheme).partition("/")
            if host.removeprefix("www.") != "github.com":
                return None
            break
    else:
        reference = reference.removeprefix("git@github.com:")
    if re.fullmatch(r"[a-z0-9-]+/[a-z0-9_.-]+", reference):
        return reference
    return None

@cache
def behind(installed, target):
    try:
        if includes(target, installed):
            return False
        if includes(installed, target):
            return True
    except unreadable:
        raise ApiError("lock-source-commit-unreadable") from None
    raise ApiError("lock-source-commit-diverged")

def package_need(key, source_repo, installed, push):
    catalog = source.removeprefix("repos/").casefold()
    identity = github_catalog(source_repo)
    if identity is not None and identity != catalog:
        return None

    immediate = key in push.immediate
    if identity is None:
        if key in push.packages:
            return Need(immediate, "lock-source-unrecognized")
        return None

    if not isinstance(installed, str):
        return Need(immediate, "lock-source-commit-unreadable")
    try:
        outstanding = behind(installed, push.after)
    except ApiError as error:
        return Need(immediate, error.code)
    if not outstanding:
        return None
    # Read historical catalog trees outside the lock-error fallback. A
    # missing package diff cannot authorize a request for that repository.
    if key not in changed_packages(installed, push.after):
        return None
    if immediate:
        return Need(True, "urgent-package-behind")
    if push.night:
        try:
            missed = behind(installed, push.night)
        except ApiError as error:
            return Need(False, error.code)
        if missed and key in changed_packages(installed, push.night):
            return Need(False, "missed-night")
    return None

def lock_entries(base, path, ref):
    lock = json.loads(contents(base, path, ref))
    version = lock["version"]
    if version not in (11, 12):
        raise ApiError("version-unknown")
    entries = []
    for row in lock["entries"].values():
        item = lock["installations"][row["installation"]] if version == 12 else row
        source_repo, kind, name = row["sourceRepo"], item["kind"], item["name"]
        if not all(isinstance(value, str) and value for value in (source_repo, kind, name)):
            raise ApiError("malformed-response")
        # Both lock formats store sourceCommit on each entry, not the
        # version-12 shared installation identity.
        entries.append(((kind, name), source_repo, row.get("sourceCommit")))
    return entries

def scope_locks(base, ref):
    tree = get(f"{base}/git/trees/{ref}?recursive=1")
    if tree["truncated"] is not False or not isinstance(tree["tree"], list):
        raise ApiError("tree-incomplete")
    locks = {}
    projects = set()
    for entry in tree["tree"]:
        path = entry["path"]
        directory, _, name = path.rpartition("/")
        if name == catalog_manifest and entry["type"] == "blob":
            projects.add(f"{directory}/.kendex-lock.json" if directory else ".kendex-lock.json")
        elif name == ".kendex-lock.json":
            locks[path] = entry["type"] == "blob" and entry["mode"] in ("100644", "100755")
    for path in projects - locks.keys():
        locks[path] = False
    if not locks:
        raise ApiError("scope-missing")
    return locks

def consumer_installs(repo, urgent):
    base = "repos/" + repo["full_name"]
    branch = urllib.parse.quote(repo["default_branch"], safe="")
    try:
        ref = get(f"{base}/git/ref/heads/{branch}")["object"]["sha"]
        if not re.fullmatch(r"[0-9a-f]{40}", ref):
            raise ApiError("head-unreadable")
        locks = scope_locks(base, ref)
    except unreadable + (AttributeError,) as error:
        yield Need(urgent, f"lock-{failure_code(error)}")
        return
    for path, readable in locks.items():
        if not readable:
            yield Need(urgent, "lock-scope-unreadable")
            continue
        try:
            yield from lock_entries(base, path, ref)
        except unreadable + (AttributeError,) as error:
            yield Need(urgent, f"lock-{failure_code(error)}")

def failure_code(error):
    return error.code if isinstance(error, ApiError) else "malformed-response"

def collect(endpoint, key):
    rows = {}
    totals = set()
    duplicate = False
    try:
        for page in pages(endpoint):
            total, items = page["total_count"], page[key]
            if type(total) is not int or not isinstance(items, list):
                return rows, "malformed-response"
            totals.add(total)
            for row in items:
                duplicate |= row["id"] in rows
                rows[row["id"]] = row
    except unreadable as error:
        return rows, failure_code(error)
    return rows, "incomplete" if duplicate or totals != {len(rows)} else None

def receives(repo):
    base = "repos/" + repo["full_name"]
    # A complete workflow inventory distinguishes no caller from an
    # unreadable repository. A known caller still needs source proof.
    rows, failure = collect(f"{base}/actions/workflows", "workflows")
    matches = [row for row in rows.values() if row["path"] == caller]
    if len(matches) > 1:
        raise ApiError("duplicate-caller")
    if not matches or matches[0]["state"] != "active":
        return False, failure
    body = contents(base, caller, repo["default_branch"])
    # Adoption preserves this event declaration from the shipped
    # caller. An unfamiliar caller cannot prove it receives the request.
    blocks = re.split(rb"(?m)^(?=[^\s#])", body)
    events = next((block for block in blocks if re.match(rb"(?:on|\"on\"|'on'):[ \t]*\r?\n", block)), b"")
    if not re.search(rb"^  repository_dispatch:[ \t]*\r?\n    types: \[kendex-refresh\]\r?$", events, re.M):
        raise ApiError("receiver-unrecognized")
    return True, failure

def destinations(failures):
    repos, failure = collect("installation/repositories", "repositories")
    if failure:
        failures[f"inventory-{failure}"] += 1
    if repo_id not in repos:
        failures["inventory-source-missing"] += 1
    targets = []
    for repo in repos.values():
        try:
            if repo["id"] == repo_id or repo["archived"] or repo["disabled"]:
                continue
            eligible, failure = receives(repo)
            if failure:
                failures[f"workflows-{failure}"] += 1
            if eligible:
                targets.append(repo)
        except unreadable as error:
            failures[f"caller-{failure_code(error)}"] += 1
    return len(repos), targets

def has_refresh_run(base, status, *, timeout=45):
    # GitHub's workflow-runs status filter reads each nonterminal phase,
    # including a run held on the environment or on a concurrency group.
    reply = get(f"{base}/actions/workflows/kendex-refresh.yml/runs?status={status}&per_page=1", timeout=timeout)
    total, runs = reply["total_count"], reply["workflow_runs"]
    if type(total) is not int or total < 0 or not isinstance(runs, list) or len(runs) != min(total, 1):
        raise ApiError("run-response-unreadable")
    return total > 0

def gate_clear(base, *, timeout=45):
    # An unreadable waiting check leaves cancellation to the consumer's
    # release job. It never prevents an urgent dispatch.
    try:
        return not has_refresh_run(base, "waiting", timeout=timeout)
    except unreadable:
        return False

def fresh_waiting_run(base):
    # .github/workflows/refresh-release.yml owns the 30-minute stuck
    # waiting limit. A new request lets that job clear a stale gate.
    waiting, failure = collect(f"{base}/actions/workflows/kendex-refresh.yml/runs?status=waiting&per_page=100", "workflow_runs")
    if failure:
        raise ApiError(failure)
    recent = datetime.now(UTC) - timedelta(minutes=30)
    return any(instant(run["updated_at"]) >= recent for run in waiting.values())

def recovery_hold(repo, base):
    try:
        if any(has_refresh_run(base, status) for status in ("in_progress", "queued", "pending", "requested")) or fresh_waiting_run(base):
            return "refresh-active"
        # GitHub's pull list filters the repository's rolling refresh head
        # and default base and orders the latest update first.
        query = urllib.parse.urlencode(dict(state="open", head=repo["full_name"].split("/")[0] + ":kendex/refresh",
                                            base=repo["default_branch"], sort="updated", direction="desc", per_page=1))
        prs = get(f"{base}/pulls?{query}")
        if not isinstance(prs, list) or len(prs) > 1:
            raise ApiError("pull-response-unreadable")
        if prs and instant(prs[0]["updated_at"]) >= datetime.now(UTC) - timedelta(days=1):
            return "refresh-pr-recent"
    except unreadable + (OverflowError,) as error:
        return f"activity-{failure_code(error)}"
    return None

def target_need(repo, push):
    recovery = None
    later = []
    for install in consumer_installs(repo, bool(push.immediate)):
        if isinstance(install, Need):
            if install.immediate:
                return install
            recovery = recovery or install
        elif install[0] in push.immediate:
            need = package_need(*install, push)
            if need is not None:
                return need
        else:
            later.append(install)
    if recovery:
        return recovery
    for install in later:
        need = package_need(*install, push)
        if need is not None:
            return need
    return None

def post_dispatch(repo, label, reason, attempt, *, timeout=45):
    base = "repos/" + repo["full_name"]
    deadline = time.monotonic() + timeout
    # Read the waiting gate again on retry. The earlier POST could have
    # started a run even when the transport gave no confirmation.
    clear = gate_clear(base, timeout=min(5, timeout / 2))
    sent_at = datetime.now(UTC).replace(microsecond=0)
    try:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ApiError("timeout")
        gh(f"{base}/dispatches", "--method", "POST",
           "--raw-field", "event_type=kendex-refresh",
           "--field", f"client_payload[gate_clear]={str(clear).lower()}", timeout=remaining)
    except ApiError as error:
        outcome = "retrying" if attempt == 1 else "unconfirmed"
        print(f"consumer-dispatch: consumer={label} outcome={outcome} reason={reason} "
              f"attempt={attempt} cause=post-{error.code}")
        return sent_at, error.code
    print(f"consumer-dispatch: consumer={label} outcome=sent reason={reason} "
          f"attempt={attempt} gate-clear={str(clear).lower()}")
    return sent_at, None

def urgent_runs(repo, since, timeout):
    base = "repos/" + repo["full_name"]
    query = urllib.parse.urlencode(dict(event="repository_dispatch", branch=repo["default_branch"],
                                        created=">=" + since.strftime("%Y-%m-%dT%H:%M:%SZ"), per_page=100))
    result = get(f"{base}/actions/workflows/kendex-refresh.yml/runs?{query}", timeout=timeout)
    total, runs = result["total_count"], result["workflow_runs"]
    if type(total) is not int or not isinstance(runs, list) or total != len(runs):
        raise ApiError("run-inventory-incomplete")
    ids = {run["id"] for run in runs}
    if len(ids) != total or any(type(run_id) is not int or run_id < 1 for run_id in ids):
        raise ApiError("run-identity-unreadable")
    return runs

def dispatch(repo, label, need, failures, pending):
    before_send = None
    if need.immediate:
        # GitHub timestamps have whole-second resolution. Remember any
        # run already visible so a same-second new start can qualify.
        try:
            before_send = {run["id"] for run in urgent_runs(repo, datetime.now(UTC), 5)}
        except unreadable as error:
            print(f"consumer-dispatch: consumer={label} start=baseline-unreadable cause={failure_code(error)}")
    first_sent = None
    for attempt in (1, 2):
        sent_at, error = post_dispatch(repo, label, need.reason, attempt)
        first_sent = first_sent or sent_at
        if error is None:
            if need.immediate:
                pending.append(PendingStart(repo, label, need.reason, before_send, first_sent, attempt))
            return True
    if need.immediate:
        print(f"FAILED: consumer={label} dispatch=unconfirmed cause=post-{error}")
    failures[f"post-{error}"] += 1
    return False

def refresh_started(pending, timeout):
    # GitHub's workflow-run API supplies the repository, branch, event,
    # actor and start time. The bot identity is the caller template's
    # existing fleet sender. A schedule, a rerun or a pre-send run cannot
    # prove that the consumer received this request.
    for run in urgent_runs(pending.repo, pending.sent_at, timeout):
        if (run["repository"]["id"] != pending.repo["id"] or run["head_branch"] != pending.repo["default_branch"]
                or run["event"] != "repository_dispatch" or run["run_attempt"] != 1
                or run["actor"]["login"] != "vanillagreen-fleet-lanes[bot]" or run["actor"]["type"] != "Bot"):
            continue
        if run["status"] not in ("in_progress", "completed") or run.get("conclusion") in ("cancelled", "skipped"):
            continue
        created = instant(run["created_at"])
        if pending.before_send is None:
            if created <= pending.sent_at:
                continue
        elif created < pending.sent_at or run["id"] in pending.before_send:
            continue
        if instant(run["run_started_at"]) >= created:
            return True
    return False

def confirm_urgent(pending, failures):
    # Share one two-minute observation window across recipients. Reserve
    # the second half for observing retries and divide request time between
    # the recipients that still need a result.
    retry_at = time.monotonic() + 60
    deadline = retry_at + 60
    while pending and time.monotonic() < deadline:
        waiting = []
        sweep_end = min(deadline, time.monotonic() + 15)
        for index, delivery in enumerate(pending):
            timeout = (sweep_end - time.monotonic()) / (len(pending) - index)
            if timeout > 0:
                try:
                    if refresh_started(delivery, timeout):
                        print(f"consumer-dispatch: consumer={delivery.label} start=confirmed")
                        continue
                    delivery.cause = "no-workflow-start"
                except unreadable as error:
                    delivery.cause = f"start-read-{failure_code(error)}"
                    print(f"consumer-dispatch: consumer={delivery.label} start=unreadable cause={delivery.cause}")
            waiting.append(delivery)
        pending = waiting
        if time.monotonic() >= retry_at:
            retry = [delivery for delivery in pending if delivery.attempts == 1]
            for index, delivery in enumerate(retry):
                timeout = min(10, (deadline - 15 - time.monotonic()) / (len(retry) - index))
                if timeout <= 0:
                    break
                delivery.attempts = 2
                _, error = post_dispatch(delivery.repo, delivery.label, delivery.reason, 2, timeout=timeout)
                if error is not None:
                    failures[f"post-{error}"] += 1
        delay = min(5, deadline - time.monotonic())
        if pending and delay > 0:
            time.sleep(delay)
    for delivery in pending:
        # skills/orch/runtime/src/watch/github.rs::main_push_failures
        # carries these FAILED lines in the fleet warning.
        print(f"FAILED: consumer={delivery.label} start=unconfirmed cause={delivery.cause}")
        failures["urgent-start-unconfirmed"] += 1

def attempt(targets, failures, push):
    attempted = accepted = 0
    pending = []
    for repo in targets:
        # Private consumers are identified by repository ID in the public log.
        label = repo["full_name"] if repo.get("private") is False else str(repo["id"])
        try:
            need = target_need(repo, push)
        except unreadable + (AttributeError,) as error:
            reason = f"catalog-{failure_code(error)}"
            failures[reason] += 1
            print(f"consumer-dispatch: consumer={label} outcome=skipped reason={reason}")
            continue
        if need is None:
            print(f"consumer-dispatch: consumer={label} outcome=skipped reason=no-update-due")
            continue
        if not need.immediate:
            hold = "night-baseline-unavailable" if push.night is None else recovery_hold(repo, "repos/" + repo["full_name"])
            if hold is not None:
                if hold.startswith("activity-"):
                    failures[hold] += 1
                print(f"consumer-dispatch: consumer={label} outcome=skipped reason={hold} need={need.reason}")
                continue
        attempted += 1
        accepted += dispatch(repo, label, need, failures, pending)
    confirm_urgent(pending, failures)
    return attempted, accepted

@cache
def read_priority(issue):
    key = os.environ.get("KENDEX_DISPATCH_LINEAR_READ_KEY")
    if not key:
        return True, "secret-missing"
    try:
        payload = dict(query="query($id: String!) { issue(id: $id) { priority } }", variables={"id": issue})
        request = urllib.request.Request("https://api.linear.app/graphql", json.dumps(payload).encode(),
                                         {"Authorization": key, "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=10) as reply:
            result = json.load(reply)
        priority = result["data"]["issue"]["priority"]
        if result.get("errors") or type(priority) is not int or not 0 <= priority <= 4:
            return True, "linear-response-unreadable"
        return priority == 1, "linear-urgent" if priority == 1 else "linear-routine"
    except (AttributeError, KeyError, TypeError, ValueError, OSError, http.client.HTTPException):
        return True, "linear-response-unreadable"

def classify(subject):
    issues = set(re.findall(r"\bKEN-[0-9]+\b", subject))
    if len(issues) != 1:
        return True, "subject-issue-ambiguous" if issues else "subject-issue-missing"
    return read_priority(issues.pop())

def immediate_changes(before, after, changed):
    # A push can contain several first-parent merges. Classify each one's
    # changed packages, so a later routine merge cannot mask an urgent one
    # or inherit its priority. Git supplies the complete range and subjects.
    rows = git("log", "--first-parent", "--reverse", "--format=%H%x00%s", "-z", f"{before}..{after}").split(b"\0")[:-1]
    if not rows or len(rows) % 2 or git("rev-parse", rows[0].decode() + "^1").decode().strip() != before:
        raise ApiError("push-history-unreadable")
    immediate = set()
    parent = before
    for revision, subject in zip(rows[::2], rows[1::2]):
        commit = revision.decode()
        touched = changed & changed_packages(parent, commit)
        if touched:
            urgent, reason = classify(subject.decode(errors="replace"))
            print(f"consumer-dispatch: arrival={'immediate' if urgent else 'routine'} reason={reason}")
            if urgent:
                immediate.update(touched)
        parent = commit
    return immediate

def send():
    try:
        event = json.loads(pathlib.Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
        before = event["before"]
        if event["after"] != trigger or git("rev-parse", "HEAD").decode().strip() != trigger:
            raise ApiError("wrong-checkout")
        # checkout's all-history refspec fetches refs/heads/* into refs/remotes/origin/*.
        main = git("rev-parse", "--verify", "refs/remotes/origin/main").decode().strip()
        if not includes(trigger, main) or not includes(before, trigger):
            raise ApiError("push-range-unproved")
        changed = changed_packages(before, trigger)
        if not changed:
            print("consumer-dispatch: outcome=skipped reason=no-rendered-package-changed")
            return 0
        immediate = immediate_changes(before, trigger, changed)
    except unreadable + (AttributeError,) as error:
        print(f"::error::consumer-dispatch: catalog=unreadable cause={failure_code(error)}")
        return 1

    failures = Counter()
    try:
        night = preceding_night(before, instant(event["repository"]["pushed_at"]))
    except unreadable + (OverflowError,) as error:
        print(f"consumer-dispatch: night=unreadable cause={failure_code(error)}")
        failures["night-baseline-unreadable"] += 1
        night = None

    repos, targets = destinations(failures)
    push = PushRange(trigger, night, changed, immediate)
    attempted, accepted = attempt(targets, failures, push)
    if not targets:
        failures["no-eligible-callers"] += 1
    causes = ",".join(f"{code}:{count}" for code, count in sorted(failures.items()))
    print(f"consumer-dispatch: installation={repos} eligible={len(targets)} "
          f"attempted={attempted} accepted={accepted} failures={causes or 'none'}")
    return int(bool(failures))

if __name__ == "__main__":
    source = "repos/" + os.environ["GITHUB_REPOSITORY"]
    trigger = os.environ["GITHUB_SHA"]
    repo_id = int(os.environ["GITHUB_REPOSITORY_ID"])
    raise SystemExit(send())
