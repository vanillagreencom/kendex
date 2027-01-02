# Send refresh requests for urgent repairs or missed consumer nights.
import html
import http.client
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import tomllib
import urllib.parse
import urllib.request
from collections import Counter
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from functools import cache
from itertools import tee
from typing import NamedTuple

caller = ".github/workflows/kendex-refresh.yml"
catalog_dirs = ("agents", "commands", "hooks", "output-styles", "pi-extensions", "skills")
catalog_manifest = "kendex.toml"
# crates/core/src/source_read.rs owns this skill walk in rendered_item:
# NOT_RENDERED applies at the skill root and TOOL_STATE at every depth.
skill_root_exclusions = {"tests", "evals", "DEVELOPMENT.md"}
skill_tree_exclusions = {".git", "node_modules", ".venv", "__pycache__", ".pytest_cache"}
# CACHE_TAG_SIGNATURE in the same walk identifies nested build output.
cache_tag = b"Signature: 8a477f597d28d172789f06886806bc55"
# crates/core/src/source/bundles.rs::MEMBER_LISTS owns the membership keys.
bundle_member_lists = ("agents", "skills", "commands", "hooks", "mcp-servers")
# crates/core/src/source/config/agent_names.rs::ALIASES applies to the
# official catalog's recorded names.
official_agent_aliases = {"engineer": "runtime", "generalist": "maintainer"}
Package = tuple[str, str, str | None]

class ApiError(Exception):
    def __init__(self, code, output=b""):
        super().__init__(code)
        self.code = code
        self.output = output

unreadable = (ApiError, KeyError, TypeError, ValueError, OSError)

def gh(endpoint, *options, timeout=45):
    # Private response bodies and credentials stay out of this public log.
    env = dict(os.environ)
    if not local_audit:
        env["GH_TOKEN"] = env["FLEET_TOKEN"]
    env.pop("FLEET_TOKEN", None)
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

def pages(endpoint, *, timeout=45):
    # gh's jq filter writes one JSON line per fully read page. A later
    # request can fail before a slurped JSON array would have been closed.
    failure = None
    try:
        output = gh(endpoint, "--paginate", "--jq", "@json", timeout=timeout)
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
    packages: set[Package]
    immediate: set[Package]

class Need(NamedTuple):
    immediate: bool
    reason: str

class InstallReadError(NamedTuple):
    reason: str
    path: str | None = None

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
    # GitHub's repository activity API supplies publication time, including
    # for merge-queue commits prepared before they reached main. Verify the
    # descending publication chain from the event's pre-push revision.
    endpoint = f"{source}/activity?ref=refs%2Fheads%2Fmain&direction=desc&time_period=week&per_page=100"
    expected = before
    previous_time = None
    last_change = None
    found_before = False
    for page in pages(endpoint, timeout=10):
        if not isinstance(page, list):
            raise ApiError("activity-page-unreadable")
        for activity in page:
            when = instant(activity["timestamp"])
            if activity["ref"] != "refs/heads/main" or (previous_time and when > previous_time):
                raise ApiError("activity-order-unreadable")
            previous_time = when
            change = activity["before"], activity["after"]
            if change == last_change:
                continue
            last_change = change
            if not found_before and activity["after"] != before:
                continue
            found_before = True
            if activity["activity_type"] not in ("push", "pr_merge", "merge_queue_merge") or activity["after"] != expected:
                raise ApiError("activity-chain-unreadable")
            # A publication in the cutoff second can follow the nightly start.
            if when < cutoff:
                if not includes(expected, before):
                    raise ApiError("activity-revision-unproved")
                return expected
            expected = activity["before"]
    raise ApiError("activity-cutoff-unproved")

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

def agent_manifest_inputs(manifest):
    # crates/core/src/source/config.rs reads these catalog render inputs.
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

@cache
def catalog_skill_names(revision):
    return {path.split("/")[1] for path in catalog_tree(revision)
            if path.startswith("skills/") and path.endswith("/SKILL.md") and path.count("/") == 2}

def changed_agent_inputs(previous, snapshot, old_config, new_config):
    old, new = catalog_tree(previous), catalog_tree(snapshot)
    old_skills, new_skills = catalog_skill_names(previous), catalog_skill_names(snapshot)
    if old_config == new_config and old_skills == new_skills:
        return
    for name in catalog_agent_names(previous) & catalog_agent_names(snapshot):
        path = f"agents/{name}.md"
        # The source-file comparison already selected agents whose own bytes changed.
        if old[path] != new[path]:
            continue
        role = agent_role(new[path])
        old_prefix, old_assigned, old_overrides, old_policies = agent_inputs(old_config, name, role, old_skills)
        new_prefix, new_assigned, new_overrides, new_policies = agent_inputs(new_config, name, role, new_skills)
        if (old_prefix, old_assigned) != (new_prefix, new_assigned):
            yield "agent", name, None
            continue
        # crates/core/src/engine/desired_agent.rs::effective_agent reads
        # overrides and role policy for the harness being rendered.
        for harness in old_overrides.keys() | new_overrides.keys() | old_policies.keys() | new_policies.keys():
            if (old_overrides.get(harness), old_policies.get(harness)) != (new_overrides.get(harness), new_policies.get(harness)):
                yield "agent", name, harness

@cache
def read_manifest(blob):
    return {} if blob is None else tomllib.loads(git("cat-file", "blob", blob).decode())

def bundle_memberships(manifest):
    memberships = {}
    for name, body in manifest.get("bundles", {}).items():
        members = set()
        for kind in bundle_member_lists:
            names = body.get(kind, [])
            if not isinstance(names, list) or not all(isinstance(member, str) for member in names):
                raise ApiError("bundle-membership-unreadable")
            members.update((kind, member) for member in names)
        memberships[name] = members
    return memberships

def changed_manifest_inputs(previous, snapshot):
    before = catalog_tree(previous).get(catalog_manifest)
    after = catalog_tree(snapshot).get(catalog_manifest)
    if before == after and catalog_skill_names(previous) == catalog_skill_names(snapshot):
        return
    old, new = read_manifest(before), read_manifest(after)
    yield from changed_agent_inputs(previous, snapshot, agent_manifest_inputs(old), agent_manifest_inputs(new))
    old_bundles, new_bundles = bundle_memberships(old), bundle_memberships(new)
    for name in old_bundles.keys() | new_bundles.keys():
        if old_bundles.get(name, set()) != new_bundles.get(name, set()):
            yield "bundle", name, None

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
        # Output styles are in the audit inventory only.
        if path.startswith("output-styles/"):
            continue
        before, after = old.get(path), new.get(path)
        if before != after:
            for entry in (before, after):
                if entry is not None:
                    changed.update((kind, name, None) for kind, name in entry[1])
    changed.update(changed_manifest_inputs(previous, snapshot))
    return {official_package(key) for key in changed}

def official_package(key):
    kind, name, harness = key
    return kind, official_agent_aliases.get(name, name) if kind == "agent" else name, harness

def package_matches(key, changes):
    kind, name, _ = key
    return key in changes or (kind, name, None) in changes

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

    immediate = package_matches(key, push.immediate)
    if identity is None:
        if package_matches(key, push.packages):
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
    if not package_matches(key, changed_packages(installed, push.after)):
        return None
    if immediate:
        return Need(True, "urgent-package-behind")
    if push.night:
        try:
            missed = behind(installed, push.night)
        except ApiError as error:
            return Need(False, error.code)
        if missed and package_matches(key, changed_packages(installed, push.night)):
            return Need(False, "missed-night")
    return None

def fixed_revision(selector):
    # crates/core/src/lock.rs::DeclaredSelector records both declarations.
    # crates/core/src/source.rs::resolve_at gives the package rev precedence.
    if not isinstance(selector, dict):
        return False
    rev = selector.get("rev")
    if rev is None:
        rev = selector.get("sourceRev")
    return isinstance(rev, str) and re.fullmatch(r"[0-9a-fA-F]{40}", rev) is not None

def lock_entries(base, path, ref):
    lock = json.loads(contents(base, path, ref))
    version = lock["version"]
    if version not in (11, 12):
        raise ApiError("version-unknown")
    entries = []
    for row in lock["entries"].values():
        item = lock["installations"][row["installation"]] if version == 12 else row
        source_repo, kind, name, harness = row["sourceRepo"], item["kind"], item["name"], item["harness"]
        if not all(isinstance(value, str) and value for value in (source_repo, kind, name, harness)):
            raise ApiError("malformed-response")
        # Both lock formats store sourceCommit on each entry, not the
        # version-12 shared installation identity.
        entries.append(((kind, name, harness), source_repo, row.get("sourceCommit"), fixed_revision(row.get("selector"))))
    # crates/core/src/lock.rs::BundleRev records the set's own commit,
    # including a newly added member absent from all package entries.
    for name, row in lock.get("bundles", {}).items():
        source_repo = row["sourceRepo"]
        if not all(isinstance(value, str) and value for value in (name, source_repo)):
            raise ApiError("malformed-response")
        entries.append((("bundle", name, None), source_repo, row.get("commit"), fixed_revision(row.get("selector"))))
    return entries

def scope_locks(base, ref):
    tree = get(f"{base}/git/trees/{ref}?recursive=1")
    if tree["truncated"] is not False or not isinstance(tree["tree"], list):
        raise ApiError("tree-incomplete")
    locks = {}
    root_manifest = False
    for entry in tree["tree"]:
        path = entry["path"]
        if path == catalog_manifest and entry["type"] == "blob":
            root_manifest = True
        elif path.rsplit("/", 1)[-1] == ".kendex-lock.json":
            locks[path] = entry["type"] == "blob" and entry["mode"] in ("100644", "100755")
    # A root project may refresh without publishing its lock. Nested manifests
    # may be templates or components and establish a scope only with a lock.
    if root_manifest:
        locks.setdefault(".kendex-lock.json", False)
    if not locks:
        raise ApiError("scope-missing")
    return locks

def read_installs(name, default_branch):
    base = "repos/" + name
    try:
        branch = urllib.parse.quote(default_branch, safe="")
        ref = get(f"{base}/git/ref/heads/{branch}")["object"]["sha"]
        if not re.fullmatch(r"[0-9a-f]{40}", ref):
            raise ApiError("head-unreadable")
        locks = scope_locks(base, ref)
    except unreadable + (AttributeError,) as error:
        yield InstallReadError(f"lock-{failure_code(error)}")
        return
    for path, readable in locks.items():
        if not readable:
            yield InstallReadError("lock-scope-unreadable", path)
            continue
        try:
            yield from lock_entries(base, path, ref)
        except unreadable + (AttributeError,) as error:
            yield InstallReadError(f"lock-{failure_code(error)}", path)

@cache
def consumer_installs(name, default_branch):
    # Dispatch can stop at an urgent match, while the audit later drains the rest.
    return tee(read_installs(name, default_branch))

def failure_code(error):
    return error.code if isinstance(error, ApiError) else "malformed-response"

def collect(endpoint, key=None, *, timeout=45):
    rows = {}
    totals = set()
    duplicate = False
    try:
        for page in pages(endpoint, timeout=timeout):
            total, items = (None, page) if key is None else (page["total_count"], page[key])
            if (key is not None and type(total) is not int) or not isinstance(items, list):
                return rows, "malformed-response"
            totals.add(total)
            for row in items:
                duplicate |= row["id"] in rows
                rows[row["id"]] = row
    except unreadable as error:
        return rows, failure_code(error)
    return rows, "incomplete" if duplicate or (key is not None and totals != {len(rows)}) else None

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
    return repos, targets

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

def waiting_runs(base):
    # .github/workflows/refresh-release.yml owns the 30-minute stuck
    # waiting limit. A new request lets that job clear a stale gate.
    waiting, failure = collect(f"{base}/actions/workflows/kendex-refresh.yml/runs?status=waiting&per_page=100", "workflow_runs")
    if failure:
        raise ApiError(failure)
    return waiting.values()

def run_jobs(base, run_id, attempt, *, timeout=45):
    # The attempt endpoint excludes jobs from any other run attempt.
    if type(run_id) is not int or run_id < 1 or type(attempt) is not int or attempt < 1:
        raise ApiError("run-identity-unreadable")
    jobs, failure = collect(f"{base}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100", "jobs", timeout=timeout)
    if failure:
        raise ApiError(failure)
    return jobs.values()

def refresh_in_progress(base):
    runs, failure = collect(f"{base}/actions/workflows/kendex-refresh.yml/runs?status=in_progress&per_page=100", "workflow_runs")
    if failure:
        raise ApiError(failure)
    # A successor can still appear in progress at workflow level after
    # release finished and its refresh job queued behind the stale gate.
    return any(job["status"] == "in_progress" for run in runs.values()
               for job in run_jobs(base, run["id"], run["run_attempt"]))

def recovery_hold(repo, base):
    try:
        waiting = waiting_runs(base)
        recent = datetime.now(UTC) - timedelta(minutes=30)
        if any(instant(run["updated_at"]) >= recent for run in waiting):
            return "refresh-active"
        if waiting and refresh_in_progress(base):
            return "refresh-active"
        if not waiting and any(has_refresh_run(base, status) for status in ("in_progress", "queued", "pending", "requested")):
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
    installs, _ = consumer_installs(repo["full_name"], repo["default_branch"])
    for install in installs:
        if isinstance(install, InstallReadError):
            if push.immediate:
                return Need(True, install.reason)
            recovery = recovery or Need(False, install.reason)
            continue
        key, provenance, revision, pinned = install
        if pinned:
            continue
        if github_catalog(provenance) == source.removeprefix("repos/").casefold():
            key = official_package(key)
        if package_matches(key, push.immediate):
            need = package_need(key, provenance, revision, push)
            if need is not None:
                return need
        else:
            later.append((key, provenance, revision))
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
    deadline = time.monotonic() + timeout
    base = "repos/" + pending.repo["full_name"]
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
        if instant(run["run_started_at"]) < created:
            continue
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ApiError("timeout")
        # The shipped caller's reusable job appears as refresh / refresh.
        # The release job may run or fail while refresh itself is skipped.
        jobs = run_jobs(base, run["id"], 1, timeout=remaining)
        for job in jobs:
            if job["name"] != "refresh / refresh" or job["status"] not in ("in_progress", "completed"):
                continue
            if job["status"] == "completed" and job["conclusion"] not in ("success", "failure", "timed_out"):
                continue
            if instant(job["started_at"]) >= created:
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
            timeout = min(15, (sweep_end - time.monotonic()) / (len(pending) - index))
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
def read_urgency(issue):
    key = os.environ.get("KENDEX_DISPATCH_LINEAR_READ_KEY")
    if not key:
        return True, "secret-missing"
    try:
        payload = dict(query="query($id: String!) { issue(id: $id) { priority "
                             "labels { nodes { name } pageInfo { hasNextPage } } } }", variables={"id": issue})
        request = urllib.request.Request("https://api.linear.app/graphql", json.dumps(payload).encode(),
                                         {"Authorization": key, "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=10) as reply:
            result = json.load(reply)
        answer = result["data"]["issue"]
        priority, labels = answer["priority"], answer["labels"]
        if (result.get("errors") or type(priority) is not int or not 0 <= priority <= 4
                or not isinstance(labels["nodes"], list) or labels["pageInfo"]["hasNextPage"] is not False):
            return True, "linear-response-unreadable"
        # Urgent also marks work that only comes first in the queue. The bug
        # label marks a repair, which alone is worth a consumer's extra run.
        urgent = priority == 1
        bug = "bug" in [label["name"].casefold() for label in labels["nodes"]]
        return urgent and bug, f"linear-{'urgent' if urgent else 'routine'}-{'bug' if bug else 'other'}"
    except (AttributeError, KeyError, TypeError, ValueError, OSError, http.client.HTTPException):
        return True, "linear-response-unreadable"

def classify(subject):
    issues = set(re.findall(r"\bKEN-[0-9]+\b", subject))
    if len(issues) != 1:
        return True, "subject-issue-ambiguous" if issues else "subject-issue-missing"
    return read_urgency(issues.pop())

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
        step = changed_packages(parent, commit)
        # Where one side is shared and the other names a harness, the
        # overlap is that harness. A routine edit cannot widen urgency.
        touched = {key for key in changed if package_matches(key, step)} | {
            key for key in step if package_matches(key, changed)
        }
        if touched:
            urgent, reason = classify(subject.decode(errors="replace"))
            print(f"consumer-dispatch: arrival={'immediate' if urgent else 'routine'} reason={reason}")
            if urgent:
                immediate.update(touched)
        parent = commit
    return immediate

@cache
def catalog_packages(ref):
    manifest = read_manifest(catalog_tree(ref).get(catalog_manifest))
    packages = {key for _, keys in catalog_files(ref).values() for key in keys}
    return packages | {("bundle", name) for name in bundle_memberships(manifest)}

@cache
def published_packages(revision, ref):
    # A private lock can claim official provenance for an arbitrary name.
    try:
        if includes(revision, ref):
            return catalog_packages(revision)
    except unreadable:
        pass
    return set()

def report_old_packages(repos, ref, incomplete, summary=None):
    current = catalog_packages(ref)
    groups, counts = {}, Counter()
    for repo in repos.values():
        if repo["archived"]:
            continue
        name = repo["full_name"]
        _, audit_records = consumer_installs(name, repo["default_branch"])
        records = list(audit_records)
        missing = records == [InstallReadError("lock-scope-missing")]
        unread = [row for row in records if isinstance(row, InstallReadError) and row.reason != "lock-scope-missing"]
        installed = [(row[0][:2], row[2]) for row in records if not isinstance(row, InstallReadError)
                     and github_catalog(row[1]) == source.removeprefix("repos/").casefold()]
        old = [(key, revision) for key, revision in installed if key not in current]
        if summary is None:
            names = sorted({"/".join(key) for key, _ in old})
            for error in unread:
                names.append("unread install record" + (f" ({error.path!r})" if error.path else ""))
            print(f"{name}: {', '.join(names) or ('no old packages' if installed else 'no official packages')}")
            continue
        proven = {key for key, rev in old if isinstance(rev, str) and key in published_packages(rev, ref)}
        for key in proven:
            groups.setdefault(key, []).append(repo)
        counts["unread"] += bool(unread) or any(key not in proven for key, _ in old)
        counts["missing"] += missing
        counts["empty"] += not unread and not installed and not missing
    status = "incomplete" if incomplete else "complete"
    if summary is None:
        print(f"Visible repository inventory {status}.")
        return int(incomplete)
    lines = ["\n## Old catalog packages\n", f"App installation inventory {status}. Repositories outside it are excluded.\n",
             f"- Repositories with no install record · {counts['missing']}",
             f"- Repositories with no official packages · {counts['empty']}",
             f"- Repositories with unread or unverified install records · {counts['unread']}", ""]
    for key, holders in sorted(groups.items()):
        public = sorted(html.escape(repo["full_name"]) for repo in holders
                        if repo.get("private") is False and repo.get("visibility", "public") == "public")
        owners = ", ".join(f"<code>{name}</code>" for name in public) or "none"
        lines.append(f"- <code>{html.escape('/'.join(key))}</code> · Public repositories {owners} · Private repositories {len(holders) - len(public)}")
    with pathlib.Path(summary).open("a", encoding="utf-8") as output:
        output.write("\n".join(lines) + ("\n" if groups else "No confirmed old packages in the records read.\n"))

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
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        report_old_packages(repos, trigger, any(code.startswith("inventory-") for code in failures), summary)
    if not targets:
        failures["no-eligible-callers"] += 1
    causes = ",".join(f"{code}:{count}" for code, count in sorted(failures.items()))
    print(f"consumer-dispatch: installation={len(repos)} eligible={len(targets)} "
          f"attempted={attempted} accepted={accepted} failures={causes or 'none'}")
    return int(bool(failures))

if __name__ == "__main__":
    local_audit = sys.argv[1:] == ["--old-packages"]
    if sys.argv[1:] and (not local_audit or os.environ.get("GITHUB_ACTIONS") == "true"):
        raise SystemExit(2)
    if local_audit:
        source = "repos/vanillagreencom/kendex"
        ref = git("rev-parse", "--verify", "refs/remotes/origin/main").decode().strip()
        print(f"Catalog from local origin/main at {ref}")
        repos, failure = collect("orgs/vanillagreencom/repos?type=all&per_page=100")
        if failure:
            print(f"old-packages: inventory-unreadable cause={failure}")
        raise SystemExit(report_old_packages(repos, ref, bool(failure)))
    source = "repos/" + os.environ["GITHUB_REPOSITORY"]
    trigger = os.environ["GITHUB_SHA"]
    repo_id = int(os.environ["GITHUB_REPOSITORY_ID"])
    raise SystemExit(send())
