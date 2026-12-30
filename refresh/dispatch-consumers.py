# Send consumer refresh requests for the uncovered catalog range on main.
import http.client
import io
import json
import os
import pathlib
import re
import subprocess
import tomllib
import urllib.parse
import urllib.request
import zipfile
import zlib
from collections import Counter
from functools import cache

caller = ".github/workflows/kendex-refresh.yml"
workflow = ".github/workflows/consumer-dispatch.yml"
catalog_dirs = ("agents", "commands", "hooks", "pi-extensions", "skills")
catalog_manifest = "kendex.toml"
# crates/core/src/source_read.rs owns this skill walk in rendered_item:
# NOT_RENDERED applies at the skill root and TOOL_STATE at every depth.
skill_root_exclusions = {"tests", "evals", "DEVELOPMENT.md"}
skill_tree_exclusions = {".git", "node_modules", ".venv", "__pycache__", ".pytest_cache"}
# CACHE_TAG_SIGNATURE in the same walk identifies nested build output.
cache_tag = b"Signature: 8a477f597d28d172789f06886806bc55"
send_reasons = {"installed-package-changed", "lock-source-unrecognized"}

class ApiError(Exception):
    def __init__(self, code, output=b""):
        super().__init__(code)
        self.code = code
        self.output = output

unreadable = (ApiError, KeyError, TypeError, ValueError, OSError, zipfile.BadZipFile)

def gh(endpoint, *options, fleet=False):
    # Private response bodies and credentials stay out of this public log.
    env = dict(os.environ)
    token = env.pop("FLEET_TOKEN")
    if fleet:
        env["GH_TOKEN"] = token
    try:
        result = subprocess.run(
            ["gh", "api", "--hostname", "github.com", *options, endpoint],
            env=env, capture_output=True, timeout=45,
        )
    except subprocess.TimeoutExpired as error:
        raise ApiError("timeout", error.stdout or b"") from None
    except OSError:
        raise ApiError("launch-failed") from None
    if result.returncode:
        raise ApiError("command-failed", result.stdout)
    return result.stdout

def get(endpoint, *, fleet=False):
    return json.loads(gh(endpoint, fleet=fleet))

def contents(base, path, ref, *, fleet=False):
    return gh(f"{base}/contents/{urllib.parse.quote(path)}?ref={urllib.parse.quote(ref, safe='')}",
              "--header", "Accept: application/vnd.github.raw+json", fleet=fleet)

def pages(endpoint, *, fleet=False):
    # gh's jq filter writes one JSON line per fully read page. A later
    # request can fail before a slurped JSON array would have been closed.
    failure = None
    try:
        output = gh(endpoint, "--paginate", "--jq", "@json", fleet=fleet)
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

def last_attempt():
    stage = "listing"
    try:
        rows, failure = collect(f"{source}/actions/artifacts?name={receipt_name}", "artifacts", fleet=False)
        if failure:
            raise ApiError(failure)
        candidates = [
            artifact for artifact in rows.values()
            if artifact["workflow_run"]["repository_id"] == repo_id
            and artifact["workflow_run"]["head_repository_id"] == repo_id
            and artifact["workflow_run"]["head_branch"] == "main"
        ]
        if not candidates:
            return None
        latest = max(candidates, key=lambda artifact: (artifact["created_at"], artifact["id"]))
        if latest["expired"] is not False:
            raise ApiError("expired")

        stage = "origin"
        origin = latest["workflow_run"]
        run_id = int(origin["id"])
        run = get(f"{source}/actions/runs/{run_id}")
        if (run["id"] != run_id or run["path"] != workflow or run["event"] not in ("push", "schedule")
                or run["head_branch"] != "main" or run["head_sha"] != origin["head_sha"]
                or run["repository"]["id"] != repo_id or run["head_repository"]["id"] != repo_id):
            raise ApiError("mismatch")

        stage = "archive"
        artifact_id = int(latest["id"])
        archive = gh(f"{source}/actions/artifacts/{artifact_id}/zip")
        with zipfile.ZipFile(io.BytesIO(archive)) as saved:
            entry = saved.getinfo("receipt.json")
            if entry.file_size > 1024:
                raise ApiError("oversized")
            stage = "payload"
            receipt = json.loads(saved.read(entry))
        attempt = receipt["attempt"]
        if receipt["run"] != run_id or type(attempt) is not int or attempt < 1 or receipt["trigger"] != run["head_sha"]:
            raise ApiError("identity-mismatch")

        stage = "attempt"
        # The artifact can be visible before GitHub marks the producer complete.
        producer = get(f"{source}/actions/runs/{run_id}/attempts/{attempt}")
        if (producer["id"] != run_id or producer["run_attempt"] != attempt
                or not producer["run_started_at"] <= latest["created_at"]):
            raise ApiError("mismatch")

        stage = "coverage"
        attempted = receipt["attempted"]
        # Legacy push receipts could cover a later main snapshot. A nightly
        # receipt always covers the scheduled SHA itself.
        if not isinstance(attempted, str) or (run["event"] == "schedule" and attempted != receipt["trigger"]):
            raise ApiError("invalid-revision")
        if not includes(receipt["trigger"], attempted):
            raise ApiError("invalid-ancestry")
        return attempted
    except unreadable + (EOFError, RuntimeError, NotImplementedError, zlib.error) as error:
        raise ApiError(f"{stage}-{failure_code(error)}") from None

def coverage():
    for read in (1, 2):
        stage = ""
        try:
            previous = last_attempt()
            if previous is None:
                return None, False
            stage = "coverage-"
            if includes(trigger, previous):
                return previous, True
            if not includes(previous, trigger):
                raise ApiError("diverged")
            return previous, False
        except ApiError as error:
            # Codes are local constants. API response bodies can name private repositories.
            print(f"consumer-dispatch: receipt=unreadable read={read} cause={stage}{error.code}")
            if read == 2:
                raise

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

def catalog_files(ref):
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

def changed_packages(previous, snapshot):
    # With no coverage, the current rendered catalog is the first range.
    # Compare both sides so deletions, moves and Pi package renames preserve
    # the names consumers may still have in their locks.
    old = dict(catalog_files(previous)) if previous is not None else {}
    new = dict(catalog_files(snapshot))
    changed = set()
    for path in old.keys() | new.keys():
        before, after = old.get(path), new.get(path)
        if before != after:
            for entry in (before, after):
                if entry is not None:
                    changed.update(entry[1])
    if previous is not None:
        changed.update(changed_agent_inputs(previous, snapshot))
    return changed

def github_catalog(reference):
    # crates/core/src/source_ref/identity.rs::owner_repo defines the GitHub
    # spellings and folds the host, case, trailing slash and .git suffix.
    reference = reference.strip().lower().rstrip("/").removesuffix(".git")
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

def lock_match(base, path, ref, changed, snapshot):
    lock = json.loads(contents(base, path, ref, fleet=True))
    version = lock["version"]
    if version not in (11, 12):
        return "lock-version-unknown"
    agent_change = any(kind == "agent" for kind, _ in changed)
    catalog = source.removeprefix("repos/").casefold()
    fallback = None
    unmatched_agents = set()
    for row in lock["entries"].values():
        item = lock["installations"][row["installation"]] if version == 12 else row
        provenance, kind, name = row["sourceRepo"], item["kind"], item["name"]
        if not all(isinstance(value, str) and value for value in (provenance, kind, name)):
            return "lock-malformed-response"
        exact = (kind, name) in changed
        if not exact and not (agent_change and kind == "agent"):
            continue
        identity = github_catalog(provenance)
        if identity is not None and identity != catalog:
            continue
        if exact:
            if identity == catalog:
                return "installed-package-changed"
            # An exact installed package with an unproven source keeps the
            # conservative dispatch. Unread locks and unknown names still skip.
            fallback = "lock-source-unrecognized"
        else:
            unmatched_agents.add(name)
    if fallback is None and unmatched_agents:
        # A lock rewrite can retain an old name under a new schema. A
        # nonmatching name needs a current catalog path to prove distinction.
        names = catalog_agent_names(snapshot)
        if not unmatched_agents <= names:
            return "lock-agent-identity-unrecognized"
    return fallback

def lock_reason(base, path, ref, changed, snapshot):
    try:
        return lock_match(base, path, ref, changed, snapshot)
    except unreadable + (AttributeError,) as error:
        return f"lock-{failure_code(error)}"

def refresh_reason(repo, changed, snapshot):
    base = "repos/" + repo["full_name"]
    branch = urllib.parse.quote(repo["default_branch"], safe="")
    lock_path = ".kendex-lock.json"
    try:
        ref = get(f"{base}/git/ref/heads/{branch}", fleet=True)["object"]["sha"]
        if not re.fullmatch(r"[0-9a-f]{40}", ref):
            return "lock-head-unreadable"
        reason = lock_reason(base, lock_path, ref, changed, snapshot)
        if reason in send_reasons:
            return reason
        # A root non-match alone cannot rule out nested project scopes. Use
        # one immutable branch snapshot for all lock and Git tree reads.
        tree = get(f"{base}/git/trees/{ref}?recursive=1", fleet=True)
        if tree["truncated"] is not False or not isinstance(tree["tree"], list):
            return "lock-tree-incomplete"
        expected_locks = set()
        found_locks = set()
        for entry in tree["tree"]:
            path = entry["path"]
            directory, _, name = path.rpartition("/")
            if not directory:
                continue
            if name == "kendex.toml" and entry["type"] == "blob":
                expected_locks.add(f"{directory}/{lock_path}")
            elif name == lock_path:
                if entry["type"] != "blob" or entry["mode"] not in ("100644", "100755"):
                    reason = reason or "lock-tree-incomplete"
                    continue
                nested = lock_reason(base, path, ref, changed, snapshot)
                if nested in send_reasons:
                    return nested
                reason = reason or nested
                found_locks.add(path)
        # A refresh can install into a project without publishing a lock-only
        # update. A pinned manifest still needs usable sibling lock evidence.
        return reason or ("no-installed-package-changed" if expected_locks <= found_locks else "lock-scope-missing")
    except unreadable + (AttributeError,) as error:
        return f"lock-{failure_code(error)}"

def failure_code(error):
    return error.code if isinstance(error, ApiError) else "malformed-response"

def collect(endpoint, key, *, fleet=True):
    rows = {}
    totals = set()
    duplicate = False
    try:
        for page in pages(endpoint, fleet=fleet):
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
    body = contents(base, caller, repo["default_branch"], fleet=True)
    # Adoption preserves this event declaration from the shipped
    # caller. An unfamiliar caller needs investigation before a
    # receipt can claim the fleet was covered.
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

def gate_clear(target):
    # A dispatch can bypass the consumer's release job only when no run is
    # waiting now. An unreadable inspection leaves recovery to the caller.
    try:
        reply = get(f"repos/{target}/actions/workflows/kendex-refresh.yml/runs?status=waiting&per_page=1",
                    fleet=True)
        total = reply["total_count"]
        return type(total) is int and total == 0 and reply["workflow_runs"] == []
    except unreadable:
        return False

def attempt(targets, failures, changed, covered):
    attempted = accepted = 0
    for repo in targets:
        # The source run is public. Repository IDs identify private targets
        # without disclosing their names.
        label = repo["full_name"] if repo.get("private") is False else str(repo["id"])
        if covered:
            reason = "already-covered"
        elif not changed:
            reason = "no-rendered-package-changed"
        else:
            reason = refresh_reason(repo, changed, trigger)
        if reason not in send_reasons:
            print(f"consumer-dispatch: consumer={label} outcome=skipped reason={reason}")
            continue
        attempted += 1
        clear = gate_clear(repo["full_name"])
        try:
            gh(
                f"repos/{repo['full_name']}/dispatches", "--method", "POST",
                "--raw-field", "event_type=kendex-refresh",
                "--field", f"client_payload[gate_clear]={str(clear).lower()}", fleet=True,
            )
        except ApiError as error:
            failures[f"post-{error.code}"] += 1
            outcome = "failed"
        else:
            accepted += 1
            outcome = "sent"
        print(f"consumer-dispatch: consumer={label} outcome={outcome} reason={reason} gate-clear={str(clear).lower()}")
    return attempted, accepted

def write_receipt(failures):
    # Record the attempt even when a POST failed. The caller's backstop
    # can retry that repository without another dispatch to the whole fleet.
    record = pathlib.Path(os.environ["RUNNER_TEMP"]) / "receipt.json"
    try:
        record.write_text(json.dumps(dict(
            attempted=trigger, trigger=trigger,
            run=int(os.environ["GITHUB_RUN_ID"]), attempt=int(os.environ["GITHUB_RUN_ATTEMPT"]),
        )))
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            output.write(f"receipt={record}\n")
    except (OSError, ValueError):
        failures["receipt-write"] += 1

def read_repair():
    key = os.environ.get("KENDEX_DISPATCH_LINEAR_READ_KEY")
    if not key:
        return False, "secret-missing"
    try:
        event = json.loads(pathlib.Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        subject = event["head_commit"]["message"].partition("\n")[0]
        # A scoped conventional commit can cite other issues in its title.
        scope = re.match(r"^[a-z]+\((KEN-[0-9]+)\)!?:", subject)
        ids = {scope[1]} if scope else set(re.findall(r"\bKEN-[0-9]+\b", subject))
        if len(ids) != 1:
            return False, "subject-issue-missing" if not ids else "subject-issue-ambiguous"
        payload = dict(query="query($id: String!) { issue(id: $id) { "
                             "labels(first: 100) { nodes { name } pageInfo { hasNextPage } } } }",
                       variables={"id": ids.pop()})
        request = urllib.request.Request("https://api.linear.app/graphql", json.dumps(payload).encode(),
                                         {"Authorization": key, "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=10) as reply:
            result = json.load(reply)
        labels = result["data"]["issue"]["labels"]
        names = labels["nodes"]
        if (result.get("errors") or labels["pageInfo"]["hasNextPage"] is not False
                or not isinstance(names, list) or not all(isinstance(node["name"], str) for node in names)):
            return False, "linear-response-unreadable"
        marked = any(node["name"] == "refresh-now" for node in names)
        return marked, "linear-refresh-now" if marked else "linear-unmarked"
    except (AttributeError, KeyError, TypeError, ValueError, OSError, http.client.HTTPException):
        return False, "linear-response-unreadable"

def repair_route():
    marked, reason = read_repair()
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        output.write(f"marked={str(marked).lower()}\n")
    print(f"consumer-dispatch: arrival={'immediate' if marked else 'nightly'} reason={reason}")

def send():
    try:
        if git("rev-parse", "HEAD").decode().strip() != trigger:
            raise ApiError("wrong-checkout")
        # checkout's all-history refspec fetches refs/heads/* into refs/remotes/origin/*.
        main = git("rev-parse", "--verify", "refs/remotes/origin/main").decode().strip()
        if not includes(trigger, main):
            raise ApiError("trigger-missing")
    except unreadable as error:
        print(f"::error::consumer-dispatch: main=unreadable cause={failure_code(error)}")
        return 1

    try:
        previous, covered = coverage()
    except ApiError:
        return 1
    if covered and os.environ["GITHUB_EVENT_NAME"] == "push":
        print("consumer-dispatch: outcome=covered")
        return 0
    try:
        changed = set() if covered else changed_packages(previous, trigger)
    except unreadable + (AttributeError,) as error:
        print(f"::error::consumer-dispatch: catalog=unreadable cause={failure_code(error)}")
        return 1

    failures = Counter()
    repos, targets = destinations(failures)
    attempted, accepted = attempt(targets, failures, changed, covered)
    if not targets:
        failures["no-eligible-callers"] += 1
    elif not covered or previous == trigger:
        # Renew a same-SHA nightly baseline so quiet weeks keep their coverage.
        write_receipt(failures)
    causes = ",".join(f"{code}:{count}" for code, count in sorted(failures.items()))
    print(f"consumer-dispatch: installation={repos} eligible={len(targets)} "
          f"attempted={attempted} accepted={accepted} failures={causes or 'none'}")
    return int(bool(failures))


if __name__ == "__main__":
    import sys
    if sys.argv[1:] == ["--repair"]:
        repair_route()
    else:
        source = "repos/" + os.environ["GITHUB_REPOSITORY"]
        trigger = os.environ["GITHUB_SHA"]
        repo_id = int(os.environ["GITHUB_REPOSITORY_ID"])
        receipt_name = os.environ["DISPATCH_RECEIPT_NAME"]
        raise SystemExit(send())
