#!/usr/bin/env bash
# git-https-auth: git runs with a per-process credential helper and HTTPS
# rewrites when the repository's remote is a GitHub SSH URL (scp, ssh:// or
# a host alias) and gh auth holds; an HTTPS or non-GitHub remote, a disabled
# fallback, a failing gh auth or an unreadable auth bound leave git alone,
# the bound named on stderr. Under a read token file an HTTPS github.com
# remote gets the helper with no gh auth probe, and every call reaching
# https://github.com/ an empty extraheader in place of an inherited one.
# Nothing is persisted into the repository.
# Inputs: skills/worktree/scripts/worktree and its shell dependencies for
# the managed publication-ref lookup in the native wire fixture.
# Inputs: skills/agent-runtime/runtime/src/confine.rs,
# skills/agent-runtime/runtime/src/launch.rs for the confined Fleet token
# row CI runs through --wire-callback with this suite.
#
# A row is `label|remote|env|helper|rewrites|header|err`:
#   remote    the repository's origin: `ssh` (git@github.com:), `alias`
#             (git@github-vg-claude:), `sshurl` (ssh://git@github-vg-claude:443/),
#             `https`, `local` (a path)
#   env       `mode:<never|always|bogus>` the fallback mode, `auth:fail`,
#             `token:<t>` an env token gh refuses, `bound:<v>` (the auth
#             bound the caller sets), `read` (ORCH_GH_READ_TOKEN_FILE set),
#             `header` (the global config carries an admin's github.com
#             extraheader, as fleet provisioning copied it), `-` for none
#   helper    credential.helper as the wrapped git sees it, every entry in
#             order: `reset` for the empty entry that drops an ambient
#             helper, `gh` for the gh helper; `-` when unset
#   rewrites  every url.https://github.com/.insteadOf the wrapped git sees,
#             joined by `,`; `-` for none
#   header    the extraheader git resolves for https://github.com/owner/repo.git
#             in the wrapped git, by git's own URL matching: `inherited` for
#             the admin's header, `reset` for the empty value that drops it,
#             `-` when none applies
#   err       stderr's distinct lines: an unreadable bound as `bound=<v>`
#             (the value the refusal names), gh's own line verbatim; `-`
# Every row also pins that the wrapper exited 0 (`rc=0`), that the wrapped
# git ran against the row's repository (`repo=<remote>`: a private config
# value seeded when the repository is built, which a wrapper returning
# without running git cannot produce), and that the repository's own config
# holds no temporary key after the run (`persisted=0` counts
# credential.helper, the rewrite and the extraheader).
set -euo pipefail

# A suite running from inside a git hook inherits GIT_DIR, GIT_COMMON_DIR,
# GIT_WORK_TREE and GIT_INDEX_FILE, which take precedence over `git -C` and
# would configure the real repository; the caller's bound would alter every
# row that sets none.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE KENDEX_GITHUB_AUTH_TIMEOUT KENDEX_GITHUB_GIT_HTTPS_FALLBACK ORCH_GH_READ_TOKEN_FILE ORCH_GH_PUSH_TOKEN_FILE
unset ORCH_LANE_GH_MODE

TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TEST_DIR/../../.." && pwd)"
GIT_HELPER="$REPO_ROOT/skills/github/scripts/git-https-auth"

# Both wire suites exercise this launcher. The selected CI job can supply a
# scoped unshare executable and two delegated IDs for the publisher/worker case.
# Local runs use the installed executable and util-linux's subordinate maps.
wire_namespace() {
  local role="$1" uid="${WORKER_NAMESPACE_SUBUID:-}" gid="${WORKER_NAMESPACE_SUBGID:-}"
  shift
  local -a options=(--user --map-root-user --mount --net)
  if [[ "$role" == worker ]]; then
    if [[ "$uid:$gid" == : ]]; then
      options+=(--map-auto)
    elif [[ "$uid" =~ ^[1-9][0-9]*$ && "$gid" =~ ^[1-9][0-9]*$ ]]; then
      options+=("--map-users=1:$uid:1" "--map-groups=1:$gid:1")
    else
      printf 'worker-namespace-mapping-invalid: expected a subordinate UID and GID\n' >&2
      return 1
    fi
  fi
  "${WORKER_NAMESPACE_UNSHARE:-unshare}" "${options[@]}" -- "$@"
}

wire_probe() {
  case "$1" in
    single) wire_namespace single true ;;
    worker)
      wire_namespace worker /bin/sh -ec '
        test "$(id -u):$(id -g)" = 0:0
        exec setpriv --reuid 1 --regid 1 --clear-groups -- "$@"
      ' worker /bin/sh -c 'test "$(id -u):$(id -g)" = 1:1' ;;
    *) return 2 ;;
  esac
}

# An isolated network and hosts file keep both native clients on their real
# HTTPS ports while making the synthetic GitHub peer the only reachable one.
wire_lanes() (
  local root="$TMP_ROOT/wire" client_bin="$REPO_ROOT/skills/github/scripts/lane-bin" role=single
  [[ "$#" -eq 0 ]] || role=worker
  export FIXTURE_NATIVE_PATH="$PATH"
  mkdir -p "$root/"{exec,config,home,server/owner}
  chmod 700 "$root/home"
  export HOME="$root/home" XDG_CONFIG_HOME="$root/home/config" XDG_DATA_HOME="$root/home/data"
  export XDG_STATE_HOME="$root/home/state" XDG_CACHE_HOME="$root/home/cache"
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  unset GIT_EXEC_PATH GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS GH_HOST GH_REPO GITHUB_REPOSITORY
  export ORCH_LANE_NATIVE_GIT="$REAL_GIT" ORCH_LANE_NATIVE_GH
  ORCH_LANE_NATIVE_GH="$(command -v gh)"
  export ORCH_LANE_NATIVE_GIT_EXEC_DIR
  ORCH_LANE_NATIVE_GIT_EXEC_DIR="$("$REAL_GIT" --exec-path)"
  export ORCH_LANE_GIT_EXEC_DIR="$root/exec" ORCH_LANE_GIT_DISPATCHER="$client_bin/git"
  export ORCH_LANE_GH_DISPATCHER="$client_bin/gh"
  export ORCH_LANE_TLS_CA_FILE="$root/trusted.pem" ORCH_LANE_GH_CONFIG_DIR="$root/config"
  export ORCH_LANE_GH_MODE=worker ORCH_LANE_GH_REPO=owner/service ORCH_LANE_GH_TOKEN_FILE="$root/token"
  export PATH="$client_bin:$PATH"
  local entry
  for entry in git git-remote-http git-remote-https; do
    ln -s "$ORCH_LANE_GIT_DISPATCHER" "$root/exec/$entry" || return
  done
  ln -s "$client_bin/gh" "$root/exec/gh" || return
  printf '127.0.0.1 localhost github.com api.github.com storage.invalid other.ghe.com ssh.github.com\n' >"$root/hosts"

  openssl req -x509 -newkey rsa:2048 -nodes -subj '/CN=lanes test CA' \
    -days 1 -out "$root/trusted.pem" -keyout "$root/ca.key" >/dev/null 2>&1 || return
  local cert names
  for cert in peer wrong-name untrusted; do
    names='DNS:github.com,DNS:api.github.com,DNS:storage.invalid,DNS:other.ghe.com'
    [[ "$cert" != wrong-name ]] || names='DNS:wrong.invalid'
    printf 'subjectAltName=%s\n' "$names" >"$root/san"
    openssl req -new -newkey rsa:2048 -nodes -subj '/CN=lanes test peer' \
      -out "$root/$cert.csr" -keyout "$root/$cert.key" >/dev/null 2>&1 || return
    if [[ "$cert" == untrusted ]]; then
      openssl x509 -req -in "$root/$cert.csr" -signkey "$root/$cert.key" \
        -extfile "$root/san" -days 1 -out "$root/$cert.pem" >/dev/null 2>&1 || return
    else
      openssl x509 -req -in "$root/$cert.csr" -CA "$root/trusted.pem" -CAkey "$root/ca.key" \
        -extfile "$root/san" -set_serial 1 -days 1 -out "$root/$cert.pem" >/dev/null 2>&1 || return
    fi
  done

  # shellcheck disable=SC2016
  wire_namespace "$role" "$BASH" -c '
    set -e
    mount --bind "$1/hosts" /etc/hosts
    if [[ $# -gt 2 ]]; then
      for ca in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/cert.pem; do
        [[ -f "$ca" ]] || continue
        mount --bind "$1/trusted.pem" "$ca"
        export FIXTURE_CA_FILE="$ca"
        break
      done
      [[ -n "${FIXTURE_CA_FILE:-}" ]]
    fi
    exec python3 - "$@"
  ' wire "$root" "$REPO_ROOT/skills/github/scripts" "$@" <<'PY'
import base64
import fcntl
import http.server
import io
import json
import os
from pathlib import Path
import re
import socket
import ssl
import struct
import subprocess
import sys
import threading
import zipfile

root, scripts = map(Path, sys.argv[1:3])
callback = sys.argv[3:]
with socket.socket() as setup:
    interface = struct.pack("16sh", b"lo", 0)
    flags = struct.unpack_from("16sh", fcntl.ioctl(setup, 0x8913, interface))[1]
    fcntl.ioctl(setup, 0x8914, struct.pack("16sh", b"lo", flags | 1))

native_git = os.environ["ORCH_LANE_NATIVE_GIT"]
git_backend = Path(os.environ["ORCH_LANE_NATIVE_GIT_EXEC_DIR"]) / "git-http-backend"
runtime = root / "runtime"
token = runtime / "fleet-worker/owner/service/token" if callback else Path(os.environ["ORCH_LANE_GH_TOKEN_FILE"])
if callback:
    runtime.mkdir(mode=0o700)
    token.parent.mkdir(mode=0o700, parents=True)
token.write_text("ghs_fixture_first")
token.chmod(0o600)
wanted = token.read_text()
requests = []
wire_log = root / "wire.jsonl"
new_pr_url = "https://github.com/owner/service/pull/17"
pr_body = "https://other.ghe.com/org/repo"
checkout = root / "checkout"
bare = root / "server/owner/service.git"
run_permissions = 201
run_url = "https://api.github.com/repos/owner/service/actions/runs/88"
archive = io.BytesIO()
with zipfile.ZipFile(archive, "w") as zipped:
    zipped.writestr("build/1_Compile.txt", "2026-01-01T00:00:00Z runner error: network timeout\n")
probe_status = 200
probe_headers = {}
probe_answer = {"total_count": 1, "repositories": [{"full_name": "owner/service"}]}
fleet_case = root / "fleet-case"
fetch_released = threading.Event()

def run(args, *, expected=0, env=None, data=None):
    result = subprocess.run(args, cwd=checkout if checkout.exists() else root,
                            env=env, input=data, text=True, capture_output=True, timeout=10)
    assert (result.returncode == 0) == (expected == 0), (args[:4], result.returncode, result.stderr)
    assert "ghs_fixture_" not in result.stderr, "client printed its token"
    return result.stdout.strip(), result.stderr

def git_config(*args):
    return run([native_git, *args])[0]

git_config("init", "-q", "-b", "main", str(checkout))
git_config("init", "-q", "--bare", str(bare))
git_config("--git-dir", str(bare), "config", "http.receivepack", "true")
git_config("config", "user.name", "Fixture")
git_config("config", "user.email", "fixture@example.invalid")
git_config("commit", "-qm", "base", "--allow-empty")
git_config("push", str(bare), "main")
git_config("switch", "-qc", "feature")
git_config("commit", "-qm", "feature", "--allow-empty")
first_head = git_config("rev-parse", "HEAD")
git_config("remote", "add", "origin", "git@github.com:owner/service.git")
git_config("remote", "add", "named", "git@github.com:owner/fetch-only.git")
git_config("remote", "set-url", "--push", "named", "lane-publish:owner/service.git")
git_config("remote", "add", "configured-ssh", "lane-ssh-publish:owner/service.git")
git_config("remote", "add", "fixture-local", str(bare))
git_config("config", "url.https://github.com/.insteadOf", "lane-publish:")
if not callback:
    git_config("config", "url.https://other.ghe.com/.pushInsteadOf", "git@github.com:")
git_config("config", "url.ssh://git@ssh.github.com:443/.pushInsteadOf", "lane-ssh-publish:")
git_config("remote", "add", "read-ssh", "lane-ssh-read:owner/service.git")
git_config("config", "url.ssh://git@ssh.github.com:443/.insteadOf", "lane-ssh-read:")
git_config("config", "remote.named.proxy", "http://127.0.0.1:9")
git_config("config", "http.https://github.com/owner/service.git/.extraheader", "Authorization: Basic ambient-header")
git_config("config", "http.https://github.com/owner/service.git/.sslverify", "false")
helper_log = root / "owner-helper"
git_config("config", "credential.https://github.com.helper", f"!touch '{helper_log}'; false")
hook = checkout / ".git/hooks/pre-push"
hook_log = root / "pre-push"
if not callback:
    hook.write_text("#!/bin/sh\nprintf '%s %s\\n' \"$1\" \"$2\" >> \"$FIXTURE_HOOK_LOG\"\n"
                    "[ -z \"${GH_TOKEN:-}\" ] && gh api installation/repositories --silent\n")
    hook.chmod(0o700)
(root / "home/.netrc").write_text("machine github.com login owner password ambient-netrc\n")
ambient = dict(os.environ, GH_TOKEN="ambient-user", GITHUB_TOKEN="ambient-secondary",
               GH_BOT_TOKEN="ambient-bot", GH_ENTERPRISE_TOKEN="ambient-enterprise",
               GIT_SSL_NO_VERIFY="true", GIT_SSL_CAINFO=str(root / "untrusted.pem"),
               SSL_CERT_FILE=str(root / "untrusted.pem"), HTTPS_PROXY="http://127.0.0.1:9",
               FIXTURE_HOOK_LOG=str(hook_log))

class Forge(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, code, value=None, headers=None):
        binary = isinstance(value, bytes)
        body = value if binary else json.dumps(value).encode() if value is not None else b""
        self.send_response(code)
        self.send_header("Content-Type", "application/zip" if binary else "application/json")
        self.send_header("Content-Length", str(len(body)))
        for name, data in (headers or {}).items():
            self.send_header(name, data)
        self.end_headers()
        self.wfile.write(body)

    def request_body(self):
        if self.headers.get("Transfer-Encoding") != "chunked":
            return self.rfile.read(int(self.headers.get("Content-Length", 0)))
        chunks = []
        while size := int(self.rfile.readline(), 16):
            chunks.append(self.rfile.read(size))
            assert self.rfile.read(2) == b"\r\n"
        assert self.rfile.readline() == b"\r\n"
        return b"".join(chunks)

    def dispatch(self):
        path, _, query = self.path.partition("?")
        host = self.headers["Host"]
        authorization = self.headers.get("Authorization")
        requests.append((host, self.command, self.path, authorization, self.server.server_port))
        expected_token = token.read_text() if callback else wanted
        if callback:
            generation = "none" if authorization is None else "unexpected"
            for named in ("first", "second"):
                fixture = f"ghs_fixture_{named}"
                basic = base64.b64encode(f"x-access-token:{fixture}".encode()).decode()
                if authorization in (f"Basic {basic}", f"token {fixture}"):
                    generation = named
            with wire_log.open("a") as log:
                print(json.dumps({"host": host, "method": self.command, "path": self.path,
                                  "generation": generation, "port": self.server.server_port}), file=log)
        data = self.request_body()
        if host == "storage.invalid" and path == "/signed-log":
            return self.answer(200, archive.getvalue())
        if host == "github.com" and path.startswith("/owner/service.git/"):
            expected = "Basic " + base64.b64encode(f"x-access-token:{expected_token}".encode()).decode()
            if authorization != expected or self.headers.get("Cookie"):
                return self.answer(401, {"message": "fixture credential refused"}, {"WWW-Authenticate": 'Basic realm="fixture"'})
            if callback and fleet_case.exists() and fleet_case.read_text() == "slow-fetch":
                fetch_released.wait(timeout=45)
                return
            env = dict(os.environ, GIT_PROJECT_ROOT=str(root / "server"), GIT_HTTP_EXPORT_ALL="1",
                       PATH_INFO=path, REQUEST_METHOD=self.command, REMOTE_USER="fixture",
                       CONTENT_TYPE=self.headers.get("Content-Type", ""), CONTENT_LENGTH=str(len(data)),
                       QUERY_STRING=query, HTTP_GIT_PROTOCOL=self.headers.get("Git-Protocol", ""))
            result = subprocess.run([git_backend], input=data, env=env, capture_output=True,
                                    check=True, timeout=5)
            header, body = result.stdout.split(b"\r\n\r\n", 1)
            status = 200
            headers = []
            for line in header.decode().splitlines():
                name, value = line.split(": ", 1)
                if name == "Status":
                    status = int(value.split()[0])
                else:
                    headers.append((name, value))
            self.send_response(status)
            self.send_header("Content-Length", str(len(body)))
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()
            return self.wfile.write(body)
        if host != "api.github.com" or authorization != f"token {expected_token}":
            return self.answer(401, {"message": "fixture credential refused"})
        if path == "/user":
            return self.answer(403, {"message": "Resource not accessible by integration"})
        if path == "/installation/repositories":
            if callback and fleet_case.exists() and fleet_case.read_text() == "extra-repository":
                return self.answer(200, {"total_count": 2, "repositories": [
                    {"full_name": "owner/service"}, {"full_name": "owner/other"},
                ]})
            return self.answer(probe_status, probe_answer, probe_headers)
        if path == "/graphql":
            request = json.loads(data)
            graph = request["query"]
            pr = {"id": "PR_fixture", "number": 17, "headRefName": "feature", "headRefOid": first_head,
                  "baseRefName": "main", "state": "OPEN"}
            if callback:
                pr["headRefOid"] = git_config("--git-dir", str(bare), "rev-parse", "feature")
            if re.search(r"\b__type\s*\(", graph):
                return self.answer(200, {"data": {key: {"fields": []} for key in
                                    ("PullRequest", "StatusCheckRollupContextConnection", "WorkflowRun")
                                    if re.search(rf"\b{key}\s*:\s*__type", graph)}})
            if "PullRequestStatusChecks" in graph:
                check = {"__typename": "StatusContext", "context": "build", "state": "FAILURE",
                         "description": "fixture runner failed", "createdAt": "2026-01-01T00:00:00Z", "isRequired": False,
                         "targetUrl": "https://github.com/owner/service/actions/runs/88"}
                commit = {"statusCheckRollup": {"contexts": {"nodes": [check], "pageInfo": {"hasNextPage": False}}}}
                return self.answer(200, {"data": {"node": {"statusCheckRollup": {"nodes": [{"commit": commit}]}}}})
            if "createPullRequest(" in request["query"]:
                assert request["variables"]["input"]["body"] == pr_body
                return self.answer(200, {"data": {"createPullRequest": {"pullRequest": {"url": new_pr_url, "id": "PR_fixture"}}}})
            if "pullRequest(number:" in request["query"]:
                return self.answer(200, {"data": {"repository": {"pullRequest": pr}}})
            if "pullRequests(" in request["query"]:
                pr = {"number": 17, "headRefOid": first_head, "headRefName": "feature/backend/fix"}
                return self.answer(200, {"data": {"repository": {"pullRequests": {"nodes": [pr]}}}})
            if "repository(" in request["query"]:
                return self.answer(200, {"data": {"repository": {"id": "R_fixture", "name": "service",
                                         "nameWithOwner": "owner/service", "owner": {"login": "owner"},
                                         "defaultBranchRef": {"name": "main"}, "viewerPermission": "WRITE",
                                         "isFork": False}, "viewer": {"login": "fixture"}}})
            return self.answer(200, {"data": {"echo": request["variables"]["value"]}})
        if path == "/repos/owner/service/actions/runs/88":
            return self.answer(200, {"id": 88, "status": "completed", "conclusion": "failure",
                                     "name": "ci", "workflow_id": 19, "jobs_url": run_url + "/jobs"})
        if path == "/repos/owner/service/actions/runs/88/jobs":
            job = {"id": 91, "name": "build", "status": "completed", "conclusion": "failure",
                   "steps": [{"number": 1, "name": "Compile", "status": "completed", "conclusion": "failure"}]}
            return self.answer(200, {"total_count": 1, "jobs": [job]})
        if path == "/repos/owner/service/actions/jobs/91/logs":
            return self.answer(200, b"runner error: network timeout\n")
        if path == "/repos/owner/service/actions/workflows/19":
            return self.answer(200, {"id": 19, "name": "ci", "path": ".github/workflows/ci.yml"})
        if path == "/repos/owner/service/actions/runs/88/rerun-failed-jobs":
            return self.answer(run_permissions, {"message": "fixture rerun decision"})
        if path == "/repos/owner/service/actions/runs/88/logs":
            return self.answer(302, headers={"Location": "https://storage.invalid/signed-log"})
        if path.startswith("/repos/owner/service/commits/"):
            field = {"check-runs": "check_runs", "check-suites": "check_suites", "status": "statuses"}.get(path.rsplit("/", 1)[-1])
            if field == "statuses":
                return self.answer(200, {"total_count": 1, field: [{"context": "build", "state": "failure", "target_url": None}]})
            if field:
                return self.answer(200, {"total_count": 0, field: []})
        for endpoint, field in (("/actions/runs", "workflow_runs"), ("/actions/workflows", "workflows")):
            if path == "/repos/owner/service" + endpoint:
                return self.answer(200, {"total_count": 0, field: []})
        self.answer(404, {"message": f"unexpected fixture path: {path}"})

    do_GET = do_POST = dispatch

server = http.server.ThreadingHTTPServer(("127.0.0.1", 443), Forge)
assert server.server_port == 443
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
contexts = {}
for name in ("peer", "wrong-name", "untrusted"):
    contexts[name] = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    contexts[name].load_cert_chain(root / f"{name}.pem", root / f"{name}.key")
handshakes = []
certificate = "peer"
def peer_name(tls, name, _):
    handshakes.append(name)
    tls.context = contexts[certificate]
context.set_servername_callback(peer_name)
server.socket = context.wrap_socket(server.socket, server_side=True)
worker = threading.Thread(target=server.serve_forever)
worker.start()
try:
    if callback:
        env = {name: value for name, value in os.environ.items() if not name.startswith("ORCH_LANE_")}
        env.pop("AGENT_RUNTIME_CONFINED", None)
        env.update(PATH=os.environ["FIXTURE_NATIVE_PATH"], FIXTURE_ROOT=str(root), FIXTURE_REPO="owner/service",
                   FIXTURE_CHECKOUT=str(checkout), FIXTURE_GIT_DIR=str(bare), FIXTURE_RUNTIME_DIR=str(runtime),
                   FIXTURE_TOKEN_FILE=str(token), FIXTURE_PR_URL=new_pr_url, FIXTURE_PR_BODY=pr_body,
                   FIXTURE_WIRE_LOG=str(wire_log), FIXTURE_FLEET_CASE=str(fleet_case))
        sys.exit(subprocess.run(callback, env=env, timeout=90, check=False).returncode)

    run([scripts / "git-https-auth", "push", "-u", "named", "feature"], env=ambient)
    assert git_config("--git-dir", str(bare), "rev-parse", "feature") == first_head
    assert git_config("config", "branch.feature.remote") == "named"
    observed = requests.pop()
    assert observed[:3] == ("github.com", "POST", "/owner/service.git/git-receive-pack"), observed[:3]
    assert observed[3:] == ("Basic " + base64.b64encode(b"x-access-token:ghs_fixture_first").decode(), 443)
    assert set(handshakes) == {"github.com", "api.github.com"}, handshakes

    stdout, _ = run([scripts / "commands/pr-create.sh", "--title", "Fixture", "--base", "main",
                     "--head", "feature", "--body", pr_body], env=ambient)
    assert stdout == new_pr_url, stdout
    stdout, _ = run(["gh", "pr", "view", new_pr_url, "--json", "number,headRefOid"], env=ambient)
    assert json.loads(stdout) == {"headRefOid": first_head, "number": 17}, stdout
    stdout, _ = run(["gh", "pr", "view", "feature/backend/fix", "--json", "number"], env=ambient)
    assert json.loads(stdout) == {"number": 17}, stdout
    run(["git", "fetch", "--multiple", "origin", "fixture-local"], env=ambient)
    for remote in ("origin", "fixture-local"):
        assert git_config("rev-parse", f"refs/remotes/{remote}/feature") == first_head
    assert git_config("remote", "get-url", "read-ssh") == "ssh://git@ssh.github.com:443/owner/service.git"
    readback, _ = run(["git", "ls-remote", "--heads", "read-ssh", "feature"], env=ambient)
    assert readback == f"{first_head}\trefs/heads/feature"
    run(["git", "fetch", "read-ssh", "feature"], env=ambient)
    assert git_config("rev-parse", "refs/remotes/read-ssh/feature") == first_head

    successor = root / "next"
    successor.write_text("ghs_fixture_second")
    successor.replace(token)
    wanted = token.read_text()
    git_config("commit", "-qm", "renewed", "--allow-empty")
    second_head = git_config("rev-parse", "HEAD")
    git_config("remote", "set-url", "origin", "ssh://git@ssh.github.com:443/owner/service.git")
    run(["git", "push", "origin", "feature"], env=ambient)
    assert git_config("--git-dir", str(bare), "rev-parse", "feature") == second_head

    effective_push = "ssh://git@ssh.github.com:443/owner/service.git"
    assert git_config("remote", "get-url", "--push", "configured-ssh") == effective_push
    assert git_config("remote", "get-url", "configured-ssh") == "lane-ssh-publish:owner/service.git"
    git_config("commit", "-qm", "configured SSH", "--allow-empty")
    configured_head = git_config("rev-parse", "HEAD")
    run(["git", "-C", str(checkout), "-c", "push.default=current", "push", "-u", "configured-ssh", "feature"], env=ambient)
    assert git_config("--git-dir", str(bare), "rev-parse", "feature") == configured_head
    assert git_config("config", "branch.feature.remote") == "configured-ssh"
    assert hook_log.read_text().splitlines()[-1] == f"configured-ssh {effective_push}"
    git_auth = "Basic " + base64.b64encode(b"x-access-token:ghs_fixture_second").decode()
    assert requests[-1] == ("github.com", "POST", "/owner/service.git/git-receive-pack", git_auth, 443)

    git_config("remote", "set-url", "origin", "lane-ssh-read:owner/service.git")
    git_config("remote", "set-url", "--push", "origin", "lane-ssh-read:owner/service.git")
    git_config("--git-dir", str(bare), "update-ref", "refs/heads/team/syn-987", "refs/heads/main")
    before = len(requests)
    worktree = scripts.parent.parent / "worktree/scripts/worktree"
    run([worktree, "release-branches", "SYN-987"], env=dict(ambient, WORKTREE_DEFAULT_BRANCH="main"))
    run([native_git, "--git-dir", str(bare), "show-ref", "--verify", "--quiet", "refs/heads/team/syn-987"], expected=1)
    assert ("github.com", "GET", "/owner/service.git/info/refs?service=git-upload-pack", git_auth, 443) in requests[before:]

    run(["git", "--lane-check-version"], env=ambient)
    old_git = root / "git-2.45"
    old_git.write_text("#!/bin/sh\nprintf 'git version 2.45.2\\n'\n")
    old_git.chmod(0o700)
    _, stderr = run(["git", "--lane-check-version"], expected=1,
                    env=dict(ambient, ORCH_LANE_NATIVE_GIT=str(old_git)))
    assert "refused=git-proactive-auth-unavailable version=2.45" in stderr

    probe, stderr = run(["gh", "--lane-probe"], env=ambient)
    assert not stderr and json.loads(probe) == {"status": "ok", "total_count": 1, "repositories": ["owner/service"]}
    for probe_status, probe_headers, kind in (
        (401, {}, "rejected_credential"), (403, {}, "permission_refusal"),
        (403, {"X-RateLimit-Remaining": "0"}, "rate_limited"),
        (429, {}, "rate_limited"), (503, {}, "server_failure"),
        (200, {}, "malformed_response"),
    ):
        probe_answer = {"message": "private fixture response body"}
        probe, stderr = run(["gh", "--lane-probe"], expected=1, env=ambient)
        assert not stderr and json.loads(probe) == {"status": kind}, (probe, stderr)
    probe_status, probe_headers = 200, {}
    probe_answer = {"total_count": 1, "repositories": [{"full_name": "owner/service"}]}

    input_json = json.dumps({"query": "query($value:String){echo}", "variables": {"value": pr_body}})
    stdout, _ = run(["gh", "api", "--hostname", "github.com", "graphql", "--input", "-"],
                    env=ambient, data=input_json)
    assert json.loads(stdout) == {"data": {"echo": pr_body}}, stdout

    ci_requests = len(requests)
    stdout, stderr = run([scripts / "github.sh", "ci-rerun", "17", "--repo", "owner/service"], env=ambient)
    assert stdout.startswith("rerun run=88 pattern="), (stdout, stderr)
    assert requests[-1] == ("api.github.com", "POST", "/repos/owner/service/actions/runs/88/rerun-failed-jobs",
                            "token ghs_fixture_second", 443)
    run_permissions = 403
    run(["gh", "run", "rerun", "88", "--repo", "owner/service", "--failed"], expected=1, env=ambient)
    assert requests[-1][3] == "token ghs_fixture_second"
    assert ("storage.invalid", "GET", "/signed-log", None, 443) in requests[ci_requests:]

    for cert in ("wrong-name", "untrusted"):
        certificate = cert
        before = len(requests)
        before_tls = len(handshakes)
        run(["git", "ls-remote", "origin"], expected=1, env=ambient)
        run(["gh", "api", "installation/repositories"], expected=1, env=ambient)
        probe, stderr = run(["gh", "--lane-probe"], expected=1, env=ambient)
        assert not stderr and json.loads(probe) == {"status": "transport_failure"}
        assert len(requests) == before and handshakes[before_tls:] == ["github.com", "api.github.com", "api.github.com"]

    certificate = "peer"
    stdout, _ = run([scripts / "gh-auth-ladder", "--project", str(checkout)], env=ambient)
    assert stdout == "GH_TOKEN=\nGITHUB_TOKEN="
    bot_token = scripts / "commands/bot-token.sh"
    stdout, _ = run([bot_token], env=ambient)
    assert json.loads(stdout) == {"configured": True, "valid": True, "source": "ORCH_LANE_GH_TOKEN_FILE"}
    before_tls = len(handshakes)
    _, refusal = run([scripts / "gh-auth-ladder", "--project", str(checkout)], expected=1,
                     env=dict(ambient, ORCH_LANE_GH_DISPATCHER=""))
    assert "refused=gh-dispatcher-unavailable" in refusal
    foreign_api = "https://other.ghe.com/installation/repositories"
    foreign_pr = "https://other.ghe.com/org/repo/pull/17"
    _, refusal = run(["git", "ls-remote", "https://github.com/owner/other.git"], expected=1, env=ambient)
    assert "refused=credential-repository" in refusal
    for flag in ("-t", "-at", "--show-token"):
        _, refusal = run(["gh", "auth", "status", flag], expected=1, env=ambient)
        assert "refused=auth-output" in refusal
    for arguments in (
        ["api", "--hostname", "other.ghe.com", "installation/repositories"],
        ["api", "-iX", "GET", foreign_api],
        ["pr", "--repo", "owner/service", "view", foreign_pr],
        ["-R", "owner/service", "pr", "view", foreign_pr],
        ["pr", "view", "-wR", "other.ghe.com/org/repo", "17"],
    ):
        _, refusal = run(["gh", *arguments], expected=1, env=ambient)
        assert "refused=credential-host" in refusal, refusal
    for destination in ("https://github.com:444/owner/service.git", "http://github.com/owner/service.git"):
        _, refusal = run(["git", "ls-remote", destination], expected=1, env=ambient)
        assert "refused=unsafe-remote" in refusal, refusal
    token.write_text("malformed")
    stdout, _ = run([bot_token], env=ambient)
    assert json.loads(stdout) == {"configured": False, "valid": False}
    probe, stderr = run(["gh", "--lane-probe"], expected=1, env=ambient)
    assert not stderr and json.loads(probe) == {"status": "malformed_token"}
    token.unlink()
    for missing in (ambient, {k: v for k, v in ambient.items() if k != "ORCH_LANE_GH_TOKEN_FILE"}):
        run(["git", "push", "origin", "feature"], expected=1, env=missing)
        run(["gh", "api", "installation/repositories"], expected=1, env=missing)
        probe, stderr = run(["gh", "--lane-probe"], expected=1, env=missing)
        assert not stderr and json.loads(probe) == {"status": "token_unreadable"}
    assert len(handshakes) == before_tls
    token.write_text("ghs_fixture_first")
    run(["git", "ls-remote", "origin"], expected=1, env=ambient)
    _, refusal = run(["gh", "api", "installation/repositories"], expected=1, env=ambient)
    assert "HTTP 401" in refusal
    assert not helper_log.exists(), "owner credential helper ran"
    assert all(port == 443 for *_, port in requests)
    print("native Git and gh used both App generations on TLS, with refusal and no owner fallback")
finally:
    fetch_released.set()
    server.shutdown()
    worker.join()
    server.server_close()
PY
)

# CI and Orch probe the same namespace launcher as the full wire test.
if [[ "${1:-}" == --wire-probe ]]; then
  [[ "$#" == 2 ]] || exit 2
  wire_probe "$2"
  exit
fi

# The Orch integration test runs its worker inside this namespace and uses
# the same forge. The caller owns the case directory and callback process.
if [[ "${1:-}" == --wire-callback ]]; then
  if [[ "$#" -lt 3 || "$2" != /* || ! -d "$2" || "$3" != /* || ! -x "$3" ]]; then
    echo 'usage: git-https-auth.test.sh --wire-callback CASE_DIRECTORY EXECUTABLE [ARGS...]' >&2
    exit 2
  fi
  TMP_ROOT="$2"
  REAL_GIT="$(command -v git)"
  shift 2
  wire_lanes "$@"
  exit
fi

mkdir -p "$REPO_ROOT/tmp"
TMP_ROOT="$(mktemp -d "$REPO_ROOT/tmp/git-https-auth.XXXXXX")" || { echo 'git-https-auth: scratch=mktemp-failed' >&2; exit 1; }
[[ -d "$TMP_ROOT" && ! -L "$TMP_ROOT" ]] || { echo 'git-https-auth: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'git-https-auth: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
PASS=0
FAIL=0

assert_eq() {
  local got="$1" want="$2" label="$3"
  if [[ "$got" == "$want" ]]; then
    PASS=$((PASS + 1))
    printf '  ok    %s\n' "$label"
  else
    FAIL=$((FAIL + 1))
    printf '  FAIL  %s\n        want: %s\n        got:  %s\n' "$label" "$want" "$got"
  fi
}

lane_gh_without_home() {
  local native_gh config="$TMP_ROOT/lane-gh-config" shim="$TMP_ROOT/inspect-gh"
  local arg expected actual status
  local -a worker_env=(env -i "PATH=$PATH" HOME=/dev/null XDG_CONFIG_HOME=/dev/null/config
    XDG_DATA_HOME=/dev/null/data XDG_STATE_HOME=/dev/null/state XDG_CACHE_HOME=/dev/null/cache
    GH_NO_UPDATE_NOTIFIER=1 GH_TELEMETRY=0)
  native_gh="$(type -P gh)" || { echo 'lane-gh: native gh unavailable' >&2; return 1; }
  mkdir "$config"
  cat >"$shim" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ -n "${GH_TOKEN+x}${GITHUB_TOKEN+x}" ]]; then
  echo 'lane-gh: token inherited by native gh' >&2
  exit 1
fi
if [[ "${GH_CONFIG_DIR:-}" != "$ORCH_LANE_GH_CONFIG_DIR" ]]; then
  echo 'lane-gh: native gh did not receive the lane config directory' >&2
  exit 1
fi
exec "$FIXTURE_NATIVE_GH" "$@"
EOF
  chmod +x "$shim"

  for arg in --version help; do
    expected="$("${worker_env[@]}" GH_CONFIG_DIR="$config" "$native_gh" "$arg")" || return
    [[ -n "$expected" ]] || { echo "lane-gh: native gh $arg produced no output" >&2; return 1; }
    status=0
    actual="$("${worker_env[@]}" ORCH_LANE_GH_MODE=worker ORCH_LANE_GH_CONFIG_DIR="$config" \
      ORCH_LANE_NATIVE_GH="$shim" FIXTURE_NATIVE_GH="$native_gh" \
      GH_TOKEN=fixture-gh-token GITHUB_TOKEN=fixture-github-token \
      "$REPO_ROOT/skills/github/scripts/lane-bin/gh" "$arg")" || status=$?
    assert_eq "$status" 0 "lane gh $arg runs with no usable HOME and no credentials"
    if [[ "$status" == 0 ]]; then
      assert_eq "$actual" "$expected" "lane gh $arg returns native output"
    fi
  done
}

lane_gh_without_home

mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-} ${2:-}" in
  "auth status")
    [[ "${STUB_GH_AUTH_OK:-1}" == 1 ]] || { echo "not logged in" >&2; exit 1; }
    echo "Logged in"; exit 0 ;;
  "auth git-credential")
    [[ -n "${STUB_SELECTOR_LOG:-}" ]] || exit 0
    # Fleet's confirmed selector contract: credential fill refuses an empty
    # or unreadable selected file, even when ambient credentials exist.
    if [[ ! -r "${ORCH_GH_READ_TOKEN_FILE:-}" || ! -s "${ORCH_GH_READ_TOKEN_FILE:-}" ]]; then
      printf 'refused\n' >>"$STUB_SELECTOR_LOG"
      exit 71
    fi
    printf 'credential:%s\n' "$ORCH_GH_READ_TOKEN_FILE" >>"$STUB_SELECTOR_LOG"
    printf 'username=fixture\npassword=synthetic-marker\n'
    exit 0 ;;
  "api user")
    if [[ "${STUB_SELECTOR_HOOK:-}" == 1 ]]; then
      printf 'hook:%s\n' "${ORCH_GH_READ_TOKEN_FILE:-}" >>"$STUB_SELECTOR_LOG"
    fi
    [[ -z "${STUB_TOKEN_LOG:-}" ]] || printf '%s\n' "${GH_TOKEN:-}" >>"$STUB_TOKEN_LOG"
    [[ "${STUB_GH_AUTH_OK:-1}" == 1 ]] || { echo "HTTP 401: Bad credentials" >&2; exit 1; }
    echo test-user; exit 0 ;;
esac
printf 'unexpected gh call: %s\n' "$*" >&2
exit 1
EOF
chmod +x "$TMP_ROOT/bin/gh"

printf 'read-token\n' >"$TMP_ROOT/read-token"
printf '[http "https://github.com/"]\n\textraheader = AUTHORIZATION: basic admin\n' >"$TMP_ROOT/inherited.gitconfig"

# --- the repositories ------------------------------------------------------------
repo_of() {
  local repo="$TMP_ROOT/repos/$1"
  [[ -d "$repo" ]] && { printf '%s' "$repo"; return; }
  mkdir -p "$repo"
  git -C "$repo" init -q -b main
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
  git -C "$repo" config kendex.probe "$1"
  # An alias, so the probe URL is no argument the wrapper reads.
  git -C "$repo" config alias.probe-header 'config --get-urlmatch http.extraheader https://github.com/owner/repo.git'
  case "$1" in
    ssh) git -C "$repo" remote add origin git@github.com:owner/repo.git ;;
    alias) git -C "$repo" remote add vg-claude git@github-vg-claude:owner/repo.git ;;
    sshurl) git -C "$repo" remote add vg-claude ssh://git@github-vg-claude:443/owner/repo.git ;;
    https) git -C "$repo" remote add origin https://github.com/owner/repo.git ;;
    local) git -C "$repo" remote add origin "$TMP_ROOT/repos/origin.git" ;;
    *) echo "UNKNOWN-REMOTE: $1" >&2; exit 2 ;;
  esac
  printf '%s' "$repo"
}

# --- the world ------------------------------------------------------------------
W_ENV=()
build() {
  local w
  W_ENV=()
  for w in "$@"; do
    case "$w" in
      mode:*) W_ENV+=("KENDEX_GITHUB_GIT_HTTPS_FALLBACK=${w#mode:}") ;;
      auth:fail) W_ENV+=(STUB_GH_AUTH_OK=0) ;;
      token:*) W_ENV+=("GH_TOKEN=${w#token:}") ;;
      bound:*) W_ENV+=("KENDEX_GITHUB_AUTH_TIMEOUT=${w#bound:}") ;;
      read) W_ENV+=("ORCH_GH_READ_TOKEN_FILE=$TMP_ROOT/read-token") ;;
      header) W_ENV+=("GIT_CONFIG_GLOBAL=$TMP_ROOT/inherited.gitconfig") ;;
      -) ;;
      *) echo "UNKNOWN-WORD: $w" >&2; exit 2 ;;
    esac
  done
}

# The wrapped git, asked to list its config: git answers with exit 0 with or
# without the keys, so a wrapper that stops before running git is its own
# status rather than an empty answer.
wrapped() { # repo git-args...
  local repo="$1"
  shift
  PATH="$TMP_ROOT/bin:$PATH" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
    env -u GH_TOKEN -u GITHUB_TOKEN -u GH_BOT_TOKEN ${W_ENV[@]+"${W_ENV[@]}"} \
    "$GIT_HELPER" -C "$repo" "$@" 2>>"$TMP_ROOT/stderr"
}

# The extraheader the wrapped git resolves for the probe URL; get-urlmatch
# exits 1 when no value applies, any other failure is its status.
header_of() { # repo
  local value rc
  value="$(wrapped "$1" probe-header)" && rc=0 || rc=$?
  case "$rc:$value" in
    0:) printf reset ;;
    "0:AUTHORIZATION: basic admin") printf inherited ;;
    1:) printf -- - ;;
    *) printf 'rc=%s:%s' "$rc" "$value" ;;
  esac
}

# Every value of one key in a `config --list` listing, in order.
values_of() { # key
  awk -v key="$1" -F= '$1 == key { print substr($0, length(key) + 2) }'
}

err_text() {
  local line out=""
  [[ -s "$TMP_ROOT/stderr" ]] || { printf -- '-'; return; }
  while IFS= read -r line; do
    case "$line" in
      *"' is not a number of seconds"*) line="${line#*\'}"; out="$out;bound=${line%%\'*}" ;;
      *) out="$out;$line" ;;
    esac
  done < <(sort -u "$TMP_ROOT/stderr")
  printf '%s' "${out#;}"
}

run() { # remote
  local repo listing rc probe helper rewrites header persisted
  repo="$(repo_of "$1")"
  : >"$TMP_ROOT/stderr"
  listing="$(wrapped "$repo" config --list)" && rc=0 || rc=$?
  header="$(header_of "$repo")"
  probe="$(values_of kendex.probe <<<"$listing")"
  helper="$(values_of credential.helper <<<"$listing" | sed -e 's/^$/reset/' -e 's/^!gh auth git-credential$/gh/' | paste -s -d ',' -)"
  rewrites="$(values_of url.https://github.com/.insteadof <<<"$listing" | paste -s -d ',' -)"
  # The repository's own config, read without the wrapper; a failed read is
  # its status, never an empty count.
  if persisted="$(GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null git -C "$repo" config --list)"; then
    persisted="$({ values_of credential.helper <<<"$persisted"; values_of url.https://github.com/.insteadof <<<"$persisted"; values_of http.https://github.com/.extraheader <<<"$persisted"; } | wc -l | tr -d ' ')"
  else
    persisted="unreadable:$?"
  fi
  printf 'rc=%s repo=%s helper=%s rewrites=%s header=%s persisted=%s err=%s' "$rc" "${probe:--}" "${helper:--}" "${rewrites:--}" "$header" "$persisted" "$(err_text)"
}

run_table() {
  local title="$1" rows="$2" label remote env helper rewrites header err got row field before=$((PASS + FAIL))
  echo "=== $title ==="
  while IFS= read -r row; do
    [[ "$row" != "" ]] || continue
    IFS='|' read -r label remote env helper rewrites header err <<<"$row"
    for field in "$label" "$remote" "$env" "$helper" "$rewrites" "$header" "$err"; do
      [[ "$field" != "" ]] || { printf 'a row with an empty field asserts nothing: %s\n' "$row" >&2; exit 1; }
    done
    # shellcheck disable=SC2086
    build $env
    got="$(run "$remote")"
    # A rendering aid for writing rows; the run is refused after the loop.
    if [[ "${GITHUB_TABLE_PROBE:-}" == 1 ]]; then
      printf '%s => %s\n' "$label" "$got"
      continue
    fi
    assert_eq "$got" "rc=0 repo=$remote helper=$helper rewrites=$rewrites header=$header persisted=0 err=$err" "$label"
  done <<<"$rows"
  [[ "$((PASS + FAIL))" -gt "$before" ]] || { echo "no row was asserted (a probe run renders rows instead)" >&2; exit 2; }
}

run_table "the wrapped git's config" "\
a GitHub SSH remote gets the gh helper after a reset and every github.com rewrite, nothing persisted|ssh|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|-
a GitHub SSH host alias adds its own rewrite|alias|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/,git@github-vg-claude:|-|-
an HTTPS remote stays on plain git, an inherited extraheader reaching it|https|header|-|-|inherited|-
a non-GitHub remote stays on plain git|local|-|-|-|-|-
the fallback can be disabled|ssh|mode:never|-|-|-|-
always forces the fallback on a remote that would not ask for it|https|mode:always|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|-
an unknown fallback mode warns and uses auto|ssh|mode:bogus|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|-|Warning: Unknown KENDEX_GITHUB_GIT_HTTPS_FALLBACK='bogus'; using auto.
an ssh:// alias remote with a port adds its three rewrites|sshurl|-|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/,ssh://git@github-vg-claude/,ssh://git@github-vg-claude:22/,ssh://git@github-vg-claude:443/|-|-
a failing gh auth leaves the SSH path unchanged, gh's refusal passed through|ssh|auth:fail|-|-|-|not logged in
an unreadable auth bound leaves the SSH path unchanged and names the bound|ssh|bound:2.55|-|-|-|bound=2.55
an env token gh refuses leaves the SSH path unchanged, silently|ssh|token:ghp_stubtoken auth:fail|-|-|-|-
an HTTPS remote under a read token file gets the gh helper and an empty extraheader over the inherited one|https|read header|reset,gh|-|reset|-
a read token file outranks a disabled SSH fallback on an HTTPS remote|https|read header mode:never|reset,gh|-|reset|-
a GitHub SSH remote rewritten under a read token file gets an empty extraheader over the inherited one|ssh|read header|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|reset|-
always adds the rewrites to a read-token HTTPS remote without probing gh auth|https|read header mode:always auth:fail|reset,gh|git@github.com:,ssh://git@github.com/,ssh://git@github.com:22/,ssh://git@github.com:443/|reset|-
a read token file leaves a non-GitHub remote on plain git|local|read header|-|-|inherited|-
"

echo "=== the fallback predicate on an explicit URL ==="
explicit="$(
  # shellcheck source=../scripts/lib/gh-auth.sh
  source "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh"
  if kendex_github_git_should_use_https_fallback ls-remote git@github.com:owner/repo.git; then printf yes; else printf no; fi
)"
assert_eq "$explicit" "yes" "an explicit GitHub SSH URL in the arguments enables the fallback"
explicit="$(
  # shellcheck source=../scripts/lib/gh-auth.sh
  source "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh"
  if ORCH_GH_READ_TOKEN_FILE="$TMP_ROOT/read-token" kendex_github_git_should_use_read_token -C "$TMP_ROOT" ls-remote https://github.com/owner/repo.git; then printf yes; else printf no; fi
)"
assert_eq "$explicit" "yes" "an explicit HTTPS github.com URL in the arguments takes the read token path"

echo "=== push and read credential selection ==="
REAL_GIT="$(command -v git)"
mkdir -p "$TMP_ROOT/selector-bin" "$TMP_ROOT/control"
# A local transport needs no credential. Ask Git's credential machinery with
# the command's actual config before forwarding to the real local transport,
# which runs the real pre-push hook. No network or Fleet installation is used.
# Contracts: https://git-scm.com/docs/git-credential and
# https://git-scm.com/docs/githooks#_pre_push.
cat >"$TMP_ROOT/selector-bin/git" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
args=("$@")
prefix=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    -C|-c) prefix+=("$1" "$2"); shift 2 ;;
    push|fetch)
      if [[ "$1" == push && "${GIT_TERMINAL_PROMPT:-}" != 0 ]]; then
        printf 'terminal-prompt-enabled\n' >>"$STUB_SELECTOR_LOG"
      fi
      "$REAL_GIT" "${prefix[@]}" credential fill >/dev/null <<'CREDENTIAL'
protocol=https
host=github.com

CREDENTIAL
      break ;;
    *) break ;;
  esac
done
exec "$REAL_GIT" "${args[@]}"
EOF
chmod +x "$TMP_ROOT/selector-bin/git"
cat >"$TMP_ROOT/selector-bin/askpass" <<'EOF'
#!/usr/bin/env bash
printf 'askpass-called\n' >>"$STUB_SELECTOR_LOG"
printf 'synthetic-answer\n'
EOF
chmod +x "$TMP_ROOT/selector-bin/askpass"
git init -q --bare "$TMP_ROOT/repos/origin.git"
git -C "$TMP_ROOT/repos/origin.git" config gc.auto 0
git -C "$TMP_ROOT/repos/origin.git" config maintenance.auto false
selector_repo="$(repo_of local)"
git -C "$selector_repo" -c user.name=Fixture -c user.email=fixture@example.invalid commit -q --allow-empty -m fixture
cat >"$selector_repo/.git/hooks/pre-push" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
STUB_SELECTOR_HOOK=1 gh api user >/dev/null
EOF
chmod +x "$selector_repo/.git/hooks/pre-push"
printf 'push-token\n' >"$TMP_ROOT/push token"

selection_result() { # auth-library push-file-state
  local library="$1" state="$2" rc=0
  local -a push_env=()
  case "$state" in
    valid) push_env=("ORCH_GH_PUSH_TOKEN_FILE=$TMP_ROOT/push token") ;;
    absent) ;;
    empty) push_env=(ORCH_GH_PUSH_TOKEN_FILE=) ;;
    invalid) push_env=("ORCH_GH_PUSH_TOKEN_FILE=$TMP_ROOT/missing") ;;
  esac
  : >"$TMP_ROOT/selector.log"
  env -u GH_TOKEN -u GITHUB_TOKEN -u GH_BOT_TOKEN -u ORCH_GH_PUSH_TOKEN_FILE -u GIT_TERMINAL_PROMPT \
    PATH="$TMP_ROOT/selector-bin:$TMP_ROOT/bin:$PATH" REAL_GIT="$REAL_GIT" \
    GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ASKPASS="$TMP_ROOT/selector-bin/askpass" \
    GH_TOKEN=ambient-marker ORCH_GH_READ_TOKEN_FILE="$TMP_ROOT/read-token" \
    KENDEX_GITHUB_GIT_HTTPS_FALLBACK=always STUB_SELECTOR_LOG="$TMP_ROOT/selector.log" \
    ${push_env[@]+"${push_env[@]}"} "$BASH" -c '
      set -euo pipefail
      source "$1"
      caller_askpass="$GIT_ASKPASS"
      push_rc=0; fetch_rc=0
      kendex_github_git -C "$2" push origin HEAD:refs/heads/selector >/dev/null 2>&1 || push_rc=$?
      kendex_github_git -C "$2" fetch origin >/dev/null 2>&1 || fetch_rc=$?
      [[ "${GIT_ASKPASS:-}" == "$caller_askpass" && -z "${GIT_TERMINAL_PROMPT+x}" ]]
      printf "push=%s fetch=%s parent=%s\n" "$push_rc" "$fetch_rc" "$ORCH_GH_READ_TOKEN_FILE"
    ' selector "$library" "$selector_repo" || rc=$?
  printf 'shell=%s\n' "$rc"
  cat "$TMP_ROOT/selector.log"
}

expected_selection="push=0 fetch=0 parent=$TMP_ROOT/read-token
shell=0
credential:$TMP_ROOT/push token
hook:$TMP_ROOT/read-token
credential:$TMP_ROOT/read-token"
assert_eq "$(selection_result "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh" valid)" "$expected_selection" "push selects push file; the real hook, same-shell fetch and parent keep read file"
for state in absent empty invalid; do
  assert_eq "$(selection_result "$REPO_ROOT/skills/github/scripts/lib/gh-auth.sh" "$state")" "push=128 fetch=0 parent=$TMP_ROOT/read-token
shell=0
refused
credential:$TMP_ROOT/read-token" "$state push file refuses without prompting despite valid read and ambient credentials"
done

# Keep the helper and its text; remove only the push selection in a disposable
# source copy. The same assertion must reject that original defect.
cp "$REPO_ROOT/skills/github/scripts/lib/"{gh-auth.sh,bounded.sh,group-leader.sh} "$TMP_ROOT/control/"
python3 - "$TMP_ROOT/control/gh-auth.sh" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
assert not path.is_symlink()
text = path.read_text()
binding = 'ORCH_GH_READ_TOKEN_FILE="$ORCH_GH_PUSH_TOKEN_FILE" '
assert text.count(binding) == 1
changed = text.replace(binding, '')
assert changed != text
path.write_text(changed)
PY
if control="$(assert_eq "$(selection_result "$TMP_ROOT/control/gh-auth.sh" valid)" "$expected_selection" 'push selector control'; [[ "$FAIL" -eq 0 ]])"; then
  assert_eq accepted rejected "must-fail control rejects lost push selection"
else
  assert_eq "${control%%$'\n'*}" '  FAIL  push selector control' "must-fail control rejects lost push selection"
fi

echo "=== a confined local lane's credential ladder ==="
# The launch token stays in GH_TOKEN while Fleet replaces the file
# ORCH_LANE_GH_TOKEN_FILE names. The token gh validated is the token printed.
printf 'ghs_renewed\n' >"$TMP_ROOT/lane-token"
lane_ladder() { # token-file
  local out
  : >"$TMP_ROOT/lane-token.log"
  out="$(env -u GITHUB_TOKEN -u GH_BOT_TOKEN -u KENDEX_GITHUB_VALIDATED_TOKEN PATH="$TMP_ROOT/bin:$PATH" \
    GH_TOKEN=ghs_launch ORCH_LANE_GH_TOKEN_FILE="$1" STUB_TOKEN_LOG="$TMP_ROOT/lane-token.log" \
    "$REPO_ROOT/skills/github/scripts/gh-auth-ladder" --project "$TMP_ROOT" 2>/dev/null)" || out="rc=$?"
  printf 'printed=%s validated=%s' "${out%%$'\n'*}" "$(sort -u "$TMP_ROOT/lane-token.log" | paste -s -d ',' -)"
}
while IFS='|' read -r label file want; do
  assert_eq "$(lane_ladder "$file")" "$want" "$label"
done <<ROWS
a replaced Fleet token file is the token the ladder validates and prints|$TMP_ROOT/lane-token|printed=GH_TOKEN=ghs_renewed validated=ghs_renewed
an unreadable Fleet token file leaves the launch token validated and printed|$TMP_ROOT/missing-lane-token|printed=GH_TOKEN=ghs_launch validated=ghs_launch
ROWS

echo "=== a confined local lane's plain gh ==="
# lane-gh/gh stands first on the lane's PATH. Each row runs it, then the native
# gh alone with the token the row names, and wants one answer from both: the
# token sent, the arguments, standard input, both outputs, the exit code and
# the names of the variables passed on.
LANE_GH="$REPO_ROOT/skills/github/scripts/lane-gh"
mkdir -p "$TMP_ROOT/lane-gh/"{native,link,copy/lane-gh,home}
cat >"$TMP_ROOT/lane-gh/native/gh" <<'EOF'
#!/usr/bin/env bash
sent="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
case "${1:-} ${2:-}" in
  "auth status") echo "not logged in" >&2; exit 1 ;;
  "api user")
    [[ "$sent" == ghs_own ]] || { echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1; }
    echo test-user; exit 0 ;;
  "pr create") printf 'sent=%s\n' "$sent"; exit 0 ;;
esac
printf 'sent=%s\n' "$sent"
printf 'argument=[%s]\n' "$@"
printf 'input=[%s]\n' "$(cat; printf .)"
printf 'name=%s\n' $(compgen -e | sort)
echo 'gh: refused (HTTP 422)' >&2
exit 22
EOF
chmod +x "$TMP_ROOT/lane-gh/native/gh"
ln -s "$LANE_GH/gh" "$TMP_ROOT/lane-gh/link/gh"
cp "$LANE_GH/gh" "$TMP_ROOT/lane-gh/copy/lane-gh/gh"
cp -R "$REPO_ROOT/skills/github/scripts/lib" "$TMP_ROOT/lane-gh/copy/lib"
# The alarm outlives each exec, so a reader that starts itself again ends.
lane_gh() { # FOLDERS ASSIGNMENT...
  local folders="$1" status=0
  shift
  printf 'a body\n\nits last line' | env -i HOME="$TMP_ROOT/lane-gh/home" \
    PATH="$folders$TMP_ROOT/lane-gh/native:$PATH" "$@" perl -e 'alarm 10; exec @ARGV' \
    gh api repos/owner/repo/pulls --input - -f 'title=two  spaces "and" quotes' '' 2>"$TMP_ROOT/lane-gh/err" || status=$?
  printf 'exit=%s stderr=%s' "$status" "$(<"$TMP_ROOT/lane-gh/err")"
}
lane_file="ORCH_LANE_GH_TOKEN_FILE=$TMP_ROOT/lane-token"
missing_file="ORCH_LANE_GH_TOKEN_FILE=$TMP_ROOT/missing-lane-token"
unreadable_file="ORCH_LANE_GH_TOKEN_FILE=$TMP_ROOT"
while IFS='|' read -r label folders token file mark sent; do
  assigned=("$file" ${token:+"GH_TOKEN=$token"} ${mark:+"KENDEX_GITHUB_SELECTED_TOKEN_SOURCE=$mark"})
  direct=("$file" ${sent:+"GH_TOKEN=$sent"} ${mark:+"KENDEX_GITHUB_SELECTED_TOKEN_SOURCE=$mark"})
  assert_eq "$(lane_gh "$folders" "${assigned[@]}")" "$(lane_gh "" "${direct[@]}")" "$label"
done <<ROWS
a replaced token file is the token plain gh sends|$LANE_GH:|ghs_launch|$lane_file||ghs_renewed
an unset GH_TOKEN stays unset|$LANE_GH:||$lane_file||
a token that is no installation token is sent as it is|$LANE_GH:|ghp_person|$lane_file||ghp_person
a missing token file leaves the launch token|$LANE_GH:|ghs_launch|$missing_file||ghs_launch
an unreadable token file leaves the launch token|$LANE_GH:|ghs_launch|$unreadable_file||ghs_launch
a token a kendex command selected is sent as it is|$LANE_GH:|ghs_own|$lane_file|GH_BOT_TOKEN|ghs_own
the reader reached through a link starts the native gh|$TMP_ROOT/lane-gh/link:|ghs_launch|$lane_file||ghs_renewed
its folder twice on PATH starts the native gh|$LANE_GH:$LANE_GH:|ghs_launch|$lane_file||ghs_renewed
a link and a second installed copy between its two places start the native gh|$LANE_GH:$TMP_ROOT/lane-gh/link:$TMP_ROOT/lane-gh/copy/lane-gh:$LANE_GH:|ghs_launch|$lane_file||ghs_renewed
ROWS
assert_eq "$(lane_gh "$LANE_GH:" GH_TOKEN=ghs_launch "$lane_file" | grep -v '^name=')" "sent=ghs_renewed
argument=[api]
argument=[repos/owner/repo/pulls]
argument=[--input]
argument=[-]
argument=[-f]
argument=[title=two  spaces \"and\" quotes]
argument=[]
input=[a body

its last line.]
exit=22 stderr=gh: refused (HTTP 422)" "a failing call keeps its arguments, input, outputs and exit code"
assert_eq "$(find "$LANE_GH" -mindepth 1 | sed 's#.*/##')" gh "the reader's folder adds no other program to PATH"

# The two kendex routes on which a lane can choose an installation token of
# its own, a project's GH_BOT_TOKEN, and hand it to a gh child.
lane_own() { # COMMAND...
  env -i HOME="$TMP_ROOT/lane-gh/home" PATH="$LANE_GH:$TMP_ROOT/lane-gh/native:$PATH" \
    GH_TOKEN=ghs_launch GH_BOT_TOKEN=ghs_own "$lane_file" "$@" </dev/null 2>/dev/null
}
assert_eq "$(lane_own "$REPO_ROOT/skills/github/scripts/github.sh" -C "$(repo_of https)" \
  pr-create --force --title Fixture --body Fixture --base main --head feature)" "sent=ghs_own" \
  "pr-create sends the bot token it selected"
selected=()
while IFS= read -r line; do
  selected+=("$line")
done < <(lane_own "$REPO_ROOT/skills/github/scripts/gh-auth-ladder" --project "$TMP_ROOT")
assert_eq "$(lane_own "${selected[@]}" gh api repos/owner/repo | head -n 1)" "sent=ghs_own" \
  "the bot token the ladder selects after a refused lane token is the one gh sends"

wire_probe_error=""
if [[ "$(uname -s)" != Linux ]] || ! wire_probe_error="$(wire_probe single 2>&1)"; then
  if [[ "${WORKER_NAMESPACE_EVIDENCE_SUITE:-}" == skills/github/tests/git-https-auth.test.sh ]]; then
    [[ -z "$wire_probe_error" ]] || printf '%s\n' "$wire_probe_error" >&2
    printf 'worker-namespace-evidence-unavailable: standalone GitHub wire proof requires Linux user, mount and network namespaces\n' >&2
    exit 1
  fi
  printf '  skip  native lane wire proof requires Linux user, mount and network namespaces\n'
else
  wire_status=0
  wire_result="$(wire_lanes)" || wire_status=$?
  assert_eq "$wire_status|$wire_result" '0|native Git and gh used both App generations on TLS, with refusal and no owner fallback' \
    'native Git and gh read the renewed App token across Git, PR and CI traffic'
fi

printf '\npass: %d   fail: %d\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
