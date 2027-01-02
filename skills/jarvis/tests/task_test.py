"""Real tmux, or a private Herdr core, and agent-runtime's launch and account judge; native CLIs are fixtures."""
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shlex
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from fixtures.runtime_cache import AGENT_RUNTIME_CACHE
from fixtures.tmux_scope import isolate, reached_through_path
isolate()
from session_test import PrivateHerdr, herdr_row_class

ROOT = Path(__file__).resolve().parents[3]
SKILLS = Path(os.environ.get("JARVIS_TEST_SKILLS", ROOT / "skills"))
REAL_KENDEX = os.environ.get("JARVIS_TEST_REAL_KENDEX", shutil.which("kendex"))
# Each harness's composer at rest, as agent-runtime's own rows capture it.
IDLE = ROOT / "skills/agent-runtime/tests/rust/fixtures"


def install(skills):
    """The packages a task runs, laid out as an install: the scripts of
    jarvis, orch and the mailbox copied, so a control can change one, and
    agent-runtime and orch's runtime linked, whose sources key their built
    binaries."""
    for package in ("jarvis", "orch", "mailbox"):
        shutil.copytree(SKILLS / package / "scripts", skills / package / "scripts")
    (skills / "agent-runtime").symlink_to(SKILLS / "agent-runtime", target_is_directory=True)
    (skills / "orch/runtime").symlink_to(SKILLS / "orch/runtime", target_is_directory=True)


HARNESSES = ("claude", "codex", "copilot", "pi")


def without_harnesses(path, scratch):
    """PATH with every installed harness left out. A row's own programs stand
    ahead of it, and a launch that cannot use one looks further along PATH:
    it must never reach the real CLI of the computer the suite runs on."""
    kept = []
    for index, entry in enumerate(path.split(os.pathsep)):
        folder = Path(entry)
        if any((folder / name).exists() for name in HARNESSES):
            shims = scratch / ("tools-" + str(index))
            shims.mkdir()
            for tool in folder.iterdir():
                if tool.name not in HARNESSES:
                    (shims / tool.name).symlink_to(tool)
            entry = str(shims)
        kept.append(entry)
    return os.pathsep.join(kept)


class TaskContract(unittest.TestCase):
    # Where the row's computer stands. The wrapper replaces /tmp, so no
    # harness installed there can run protected: these rows start without
    # grants, as on a computer that cannot protect a task.
    scratch = None

    def setUp(self):
        self.allocation = tempfile.TemporaryDirectory(dir=self.scratch)
        self.root = Path(self.allocation.name).resolve()
        self.home = self.root / "home with spaces"
        self.home.mkdir()
        # The home is its own repository, so its settings and its state
        # directory are its own wherever the scratch stands.
        for words in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
            subprocess.run(["git", "-C", str(self.home), *words], check=True, capture_output=True,
                           env={"PATH": os.environ["PATH"], "HOME": str(self.root), "GIT_CONFIG_NOSYSTEM": "1"})
        self.skills = self.root / "skills"
        install(self.skills)
        self.script = self.skills / "jarvis/scripts/task"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        # Stub the platform manager so each row controls its published policy.
        for tool in ("systemctl", "launchctl"):
            self.bin.joinpath(tool).write_text("#!" + os.environ["JARVIS_TEST_BASH"] + "\nexit 0\n")
            self.bin.joinpath(tool).chmod(0o755)
        # Exercise agent-runtime's account judge over accounts it reads
        # measured: each harness's own account, its sign-in and a fresh
        # usage record. No live quota endpoint is read.
        self.account_state = self.root / "account-state"
        self.accounts = {harness: self.root / ("picked-" + harness) for harness in ("claude", "codex", "copilot", "pi")}
        for harness in self.accounts:
            self.plant(harness, 5)
        self.configure()
        shutil.copyfile(ROOT / "skills/orch/tests/fixtures/tier-model/kendex", self.bin / "kendex")
        self.bin.joinpath("kendex").chmod(0o755)
        # Pi's credential check answers as pi 1.6.0's `pi auth check --model
        # M --json` did on recorded runs: ready at exit 0 where the root's
        # auth.json holds a key for the model's provider or the environment
        # holds its PROVIDER_API_KEY, else not_ready at exit 1; with no
        # model, exit 2 and no JSON. A `!command` key is held where its
        # command, run in the check's environment, exits 0 with output. A
        # root holding `unanswered` gives no answer.
        native = ("#!" + sys.executable + "\nimport json,os,signal,subprocess,sys\nfrom pathlib import Path\n"
                  + "if sys.argv[1:3]==['auth','check']:\n"
                  + " root=Path(os.environ['PI_CODING_AGENT_DIR'])\n"
                  + " if (root/'unanswered').exists(): sys.exit(3)\n"
                  + " provider=sys.argv[sys.argv.index('--model')+1].split('/')[0]\n"
                  + " if not provider: sys.exit(2)\n"
                  + " auth=json.loads((root/'auth.json').read_text()) if (root/'auth.json').exists() else {}\n"
                  + " credential=auth.get(provider,{})\n"
                  + " kind=credential.get('type','api_key')\n"
                  + " key=credential.get('access' if kind=='oauth' else 'key','')\n"
                  + " if key.startswith('!'):\n"
                  + "  ran=subprocess.run(key[1:],shell=True,capture_output=True,text=True)\n"
                  + "  key=ran.stdout.strip() if ran.returncode==0 else ''\n"
                  + " held=bool(key) or provider.upper().replace('-','_')+'_API_KEY' in os.environ\n"
                  + " print(json.dumps({'status':'ready','provider':provider,'authType':kind} if held else"
                  + " {'status':'not_ready','provider':provider,'reason':'credentials_not_configured'}))\n"
                  + " sys.exit(0 if held else 1)\n"
                  + "keys={'CLAUDE_CONFIG_DIR','CODEX_HOME','COPILOT_HOME','PI_CODING_AGENT_DIR','JARVIS_BROWSER_PROFILE','JARVIS_BROWSER_PORT','JARVIS_TASK_SCRATCH','WAYLAND_DISPLAY','DISPLAY'}\n"
                  + "row={'harness':Path(sys.argv[0]).name,'cwd':str(Path.cwd()),'argv':sys.argv[1:],'env_keys':list(os.environ),'env':{k:os.environ[k] for k in keys if k in os.environ}}\n"
                  + "Path(" + repr(str(self.home)) + ",'ack-'+os.environ['JARVIS_TASK_ID']+'.json').write_text(json.dumps(row))\n"
                  # Each harness draws its own composer at rest.
                  + "sys.stdout.write(Path(" + repr(str(IDLE)) + ",Path(sys.argv[0]).name+'-idle.txt').read_text().rstrip('\\n'))\n"
                  + "sys.stdout.flush()\n"
                  + "while True: signal.pause()\n")
        for harness in ("claude", "codex", "copilot", "pi"):
            self.bin.joinpath(harness).write_text(native)
            self.bin.joinpath(harness).chmod(0o755)
        # Each task starts from named keys alone, never the caller's whole
        # environment: a lane's own variables, its ORCH_STATE_DIR among
        # them, would have the tasks read the lane as theirs. tmux
        # writes the tabs in its replies only under a UTF-8 locale.
        self.env = {name: value for name, value in os.environ.items() if name.startswith("JARVIS_TEST_")}
        self.env.update(PATH=str(self.bin) + os.pathsep + without_harnesses(os.environ["PATH"], self.root),
                        LANG="C.UTF-8",
                        XDG_STATE_HOME=str(self.root / "state"), CLAUDECODE="parent",
                        CLAUDE_CODE_SESSION_ID="parent", CODEX_THREAD_ID="parent",
                        PI_SUBAGENT_PARENT_SESSION_ID="parent", JARVIS_BROWSER_PROFILE="/parent/browser",
                        JARVIS_BROWSER_PORT="9222", WAYLAND_DISPLAY="fixture-wayland", DISPLAY=":fixture",
                        JARVIS_TEST_REAL_KENDEX=REAL_KENDEX or "", AGENT_RUNTIME_CACHE=AGENT_RUNTIME_CACHE)
        # The account judge reads no account of the caller's own login.
        login = self.root / "login"
        login.mkdir()
        # A task window's shell is the suite's own Bash, which reads nothing
        # of the caller's login.
        self.env.update(HOME=str(login), XDG_CONFIG_HOME=str(login / ".config"),
                        XDG_DATA_HOME=str(login / ".local/share"), XDG_CACHE_HOME=str(login / ".cache"),
                        SHELL=os.environ["JARVIS_TEST_BASH"])
        key = hashlib.sha256(os.fsencode(str(self.home))).hexdigest()
        self.record_path = self.root / "state/kendex/jarvis" / key / "jarvis-session.json"
        self.label = "jarvis-" + key[:32]
        self.fleet = self.root / "orch-state/workflow-state-oversee.json"
        self.fleet.parent.mkdir(parents=True)
        self.terminal = self.open_controller()
        self.record_path.parent.mkdir(parents=True)
        self.task_file = self.home / "task brief.md"
        self.task_file.write_text("Inspect the selected site. Write the Output section.\n")

    def open_controller(self):
        """The running controller the home's fleet record names, and its
        terminal: a pane of the home's private tmux server."""
        # The controller's window carries the name Start gives it. Rows
        # plant their tmux answers on PATH, so the server runs a program
        # agent-runtime reaches through PATH.
        created = subprocess.run([reached_through_path(self.root), "-L", self.label, "-f", os.devnull,
                                  "new-session", "-d", "-s", "jarvis", "-n", "jarvis", "-P", "-F",
                                  "#{socket_path}\t#{pid}\t#{start_time}\t#{window_id}\t#{pane_id}",
                                  self.env["JARVIS_TEST_BASH"], "--noprofile", "--norc"],
                                 env=self.env, capture_output=True, text=True, timeout=10, check=True)
        socket, server, started, window, pane = created.stdout.strip().split("\t")
        terminal = dict(server=socket, session="jarvis", window=window, pane=pane)
        # A task pane is wide and tall enough to hold each harness's screen whole.
        self.tmux("set-option", "-t", "jarvis", "default-size", "240x60")
        # The running controller the home's fleet record names: this pane's
        # own process on the private server, live under its recorded start.
        holder = self.tmux("display-message", "-p", "-t", pane, "#{pane_pid}").stdout.strip()
        # The start in the form every host's reader compares; no /proc on macOS.
        holder_start = subprocess.run(["ps", "-o", "lstart=", "-p", holder], check=True, text=True, capture_output=True,
                                      env=dict(os.environ, LC_ALL="C", TZ="UTC")).stdout.strip()
        self.fleet.write_text(json.dumps({"controller": {
            "runtime": "tmux", "generation": 1, "server": server, "server_start": int(started), "server_socket": socket,
            "pane": pane, "harness": "claude", "account": str(self.root / "controller-account"), "harness_pid": holder,
            "harness_start": "lstart:" + holder_start, "cwd": str(self.home), "seat": "jarvis"}}))
        return terminal

    def task_windows(self):
        """The windows standing beside the controller's on its host."""
        return self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines()

    def tearDown(self):
        try:
            if hasattr(self, "worker_cleanup"):
                self.worker_cleanup()
        finally:
            subprocess.run(["tmux", "-L", self.label, "kill-server"], env=self.env,
                           capture_output=True, timeout=10)
            self.allocation.cleanup()

    def plant(self, harness, used, account=None, limits=()):
        """HARNESS's account read measured at USED percent of its week: a
        Claude or Codex sign-in with a fresh usage record, a Copilot pool
        stated by its owner (`configure`). A Claude account has finished its
        first-run setup; LIMITS are its model windows, each a model's name
        and its percent."""
        account = account or self.accounts[harness]
        account.mkdir(exist_ok=True)
        now = int(time.time())
        iso = lambda seconds: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + seconds))
        if harness in ("copilot", "pi"):
            self.pool = dict(getattr(self, "pool", {}), **{str(account): used})
            return account
        if harness == "claude":
            files = {".credentials.json": {"claudeAiOauth": {
                "accessToken": "token", "refreshToken": "refresh", "expiresAt": (now + 86400) * 1000,
                "subscriptionType": "max"}}, ".claude.json": {"hasCompletedOnboarding": True}}
            usage = {"five_hour": {"utilization": 1, "resets_at": iso(3600)},
                     "seven_day": {"utilization": used, "resets_at": iso(60 * 3600)},
                     "limits": [{"kind": "weekly_scoped", "percent": percent, "resets_at": iso(60 * 3600),
                                 "scope": {"model": {"display_name": name}}} for name, percent in limits]}
        else:
            files = {"auth.json": {"tokens": {"access_token": "token", "account_id": "account"}}}
            usage = {"rate_limit": {
                "primary_window": {"used_percent": 1, "reset_at": now + 3600, "limit_window_seconds": 18000},
                "secondary_window": {"used_percent": used, "reset_at": now + 60 * 3600, "limit_window_seconds": 604800}}}
        for name, body in files.items():
            account.joinpath(name).write_text(json.dumps(body))
            os.utime(account / name, (now - 60, now - 60))
        text = str(account)
        crc = subprocess.run(["cksum"], input=text.encode(), capture_output=True, check=True).stdout.split()[0].decode()
        record = self.account_state / "usage" / (harness + "-" + crc + "-" + str(len(text.encode())) + ".json")
        record.parent.mkdir(parents=True, exist_ok=True)
        figure = {"harness": harness, "config_dir": text, "fetched_at": now,
                  "sample_claims": 1, "prior": None, "usage": usage}
        if harness == "codex":
            # agent-runtime recorded this digest for the synthetic bearer "token"
            # and routing account "account" in the auth.json above.
            figure["credential"] = list(bytes.fromhex("0b943939d60542eee295e69ffb6d332a94a4d29f74920f2811b2a4646b8f71e3"))
        record.write_text(json.dumps(figure))
        return account

    def configure(self, listed=("claude", "codex"), burn=0):
        """The home's settings: the accounts the judge lists, each harness's
        burn per lane hour, the Copilot pools stated."""
        settings = {"ORCH_STATE_DIR": str(self.root / "orch-state"),
                    "AGENT_RUNTIME_ACCOUNT_STATE_DIR": str(self.account_state),
                    "AGENT_RUNTIME_ACCOUNT_DIRS": ":".join(str(self.accounts[harness]) for harness in listed),
                    "AGENT_RUNTIME_COPILOT_POOL": ",".join(dir + "=" + str(used) + "/100" for dir, used in self.pool.items()),
                    "AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR": str(burn)}
        (self.home / "kendex.settings.toml").write_text("[env]\n" + "".join(
            key + " = " + json.dumps(value) + "\n" for key, value in settings.items()))

    def tmux(self, *args, timeout=10):
        return subprocess.run(["tmux", "-L", self.label, "-f", os.devnull, *args],
                              env=self.env, capture_output=True, text=True, timeout=timeout, check=True)

    def call(self, verb, *args, success=True, cwd=None):
        result = subprocess.run([str(self.script), verb, "--home", str(self.home), *map(str, args)],
                                cwd=cwd, env=self.env, capture_output=True, text=True, timeout=60)
        if success is None:
            return result
        self.assertEqual(result.returncode, 0 if success else 1, result.stderr)
        return json.loads(result.stdout) if success else result

    def launch(self, harness, suffix="", success=True, model=None, options=("--browser",)):
        model = model or ("github-copilot/gpt-5" if harness == "pi" else "standard")
        return self.call("launch", "--name", "Inspect " + harness + suffix, "--harness", harness,
                         "--model", model, "--task-file", self.task_file,
                         "--result-file", self.home / ("result-" + harness + suffix + ".md"),
                         "--input", self.task_file, "--account", self.accounts[harness], *options, success=success)

    def saved_tasks(self):
        return [json.loads(path.read_text()) for path in self.record_path.parent.joinpath("tasks").glob("*.json")]

    def worker_request(self, result, *, success=True, extra=()):
        return self.call("launch", "--name", "Worker task fixture", "--worker", "jarvis-worker",
                         "--harness", "claude", "--model", "standard", "--task-file", self.task_file,
                         "--result-file", result, *extra, success=success)

    def test_worker_task_on_disabled_inventory_never_uses_the_desktop(self):
        inventory = self.root / "worker-inventory.json"
        inventory.write_text(json.dumps([{"item": "jarvis-worker", "repo": "owner/repo",
                                          "target": "fixture.invalid", "mode": "worker"}]))
        self.env["LANE_HOST_SSH_INVENTORY"] = str(inventory)
        ssh_called = self.root / "ssh-called"
        ssh = self.bin / "ssh"
        ssh.write_text("#!/bin/sh\ntouch " + shlex.quote(str(ssh_called)) + "\nexit 1\n")
        ssh.chmod(0o755)
        windows = self.tmux("list-windows", "-t", "jarvis", "-F", "#{window_id}").stdout
        result = self.home / "worker result"
        blocked = self.worker_request(result, success=False)
        self.assertIn("refused=worker-mode-disabled", blocked.stderr)
        desktop = self.worker_request(result, success=False, extra=("--browser",))
        self.assertIn("refused=worker-desktop-options", desktop.stderr)
        self.assertFalse(ssh_called.exists())
        self.assertFalse(result.exists())
        self.assertFalse(self.saved_tasks())
        self.assertEqual(self.tmux("list-windows", "-t", "jarvis", "-F", "#{window_id}").stdout, windows)

    def worker_fixture(self):
        self.env.update(SSH_AUTH_SOCK="fixture-socket", GH_TOKEN="fixture-marker")
        tools = {name: shutil.which(name) for name in ("bwrap", "ldd", "readlink", "sleep", "git", "ls")}
        if sys.platform != "linux" or not all(tools.values()):
            self.skipTest("worker task proof needs Linux, Bubblewrap and the fixture toolchain")
        suites = runpy.run_path(str(ROOT / "skills/orch/tests/lib/lane-host-ssh-tests.py"))
        hosts = suites["SshHostTests"]
        hosts.setUpClass()
        image = hosts.worker_image(SimpleNamespace(root=self.root, env={"REAL_GIT": tools["git"]}),
                                   extra=(Path(tools["sleep"]), Path(tools["ls"])))
        trial = subprocess.run([
            tools["bwrap"], "--unshare-user", "--unshare-pid", "--unshare-ipc", "--unshare-net",
            "--unshare-uts", "--unshare-cgroup", "--disable-userns", "--ro-bind", image, "/",
            "--dev", "/dev", "--proc", "/proc", "--", "/bin/sh", "-c", ":",
        ], capture_output=True, timeout=10)
        if trial.stderr.startswith(b"bwrap: Creating new namespace failed: Operation not permitted"):
            self.skipTest(trial.stderr.decode().strip())
        self.assertEqual(trial.returncode, 0, trial.stderr)
        task = image / "bin/task-fixture"
        task.write_text(r"""#!/bin/sh
set -eu
test "$AGENT_RUNTIME_CONFINED" = 1
test "$PWD" = /workspace
test -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}${SSH_AUTH_SOCK:-}${GH_TOKEN:-}"
test ! -e /workspace/.env.local
/bin/ls -l /proc/$$/fd > fds
read -r brief < "$1/task.md"
read -r note < "$1/inputs/named input.md"
# Neither standard stream can report a worker startup or exit verdict.
printf '{"exit-code":0}\n'
printf '{"exit-code":0}\n' >&2
printf ready > ready
while test ! -f release; do /bin/sleep 0.02; done
printf 'Output: %s / %s\n' "$brief" "$note" > result
""")
        task.chmod(0o755)
        failing_task = image / "bin/task-failure-fixture"
        failing_task.write_text("#!/bin/sh\nprintf ran > workload-ran\nexit 7\n")
        failing_task.chmod(0o755)
        pool = self.root / "worker-pool"
        pool.mkdir(mode=0o700)
        self.worker_runtime = hosts.agent_runtime_binary()
        settings = [str(self.skills / "orch/scripts/lane-host-worker"), "--root", str(pool),
                    "--uid", str(os.getuid()), "--repo", "owner/repo", "--git", tools["git"],
                    "--agent-runtime", str(self.worker_runtime)]
        launch = ["--bwrap", str(Path(tools["bwrap"]).resolve()), "--image", str(image),
                  "--task-program", "/bin/task-fixture"]
        bad_image = self.root / "failed-mount-image"
        shutil.copytree(image, bad_image, symlinks=True)
        (bad_image / "proc").rmdir()
        (bad_image / "proc").write_text("fixture file over a required mountpoint")
        trace, corrupt = self.root / "worker-requests", self.root / "worker-reply-mismatch"
        provider = self.skills / "orch/scripts/lane-host-ssh"
        provider.write_text(f"""#!{sys.executable}
import json, os, subprocess, sys
from pathlib import Path
assert sys.argv[1] == "task"
action = sys.argv[2]
options = dict(zip(sys.argv[3::2], sys.argv[4::2]))
assert options["--item"] == "jarvis-worker"
assert not any(key in os.environ for key in ("DISPLAY", "WAYLAND_DISPLAY", "SSH_AUTH_SOCK", "GH_TOKEN"))
payload = sys.stdin.buffer.read() if action == "launch" else b""
if payload:
    with open({str(trace)!r}, "ab") as seen:
        seen.write(payload + b"\\n")
argv = {settings!r} + ["task-" + action, "--item", options["--task-id"], "--assignment", options["--assignment"]]
fault = Path({str(corrupt)!r}).read_text() if Path({str(corrupt)!r}).is_file() else None
if action == "status" and fault == "unread-group":
    print(json.dumps({{"protocol": "worker-task-v1", "refusal":
                      {{"key": "process-group-unconfirmed", "cause": "stat-read"}}}}))
    sys.exit(1)
if "--provider" in options:
    argv += ["--provider", "another-provider" if fault == "request-provider" else options["--provider"]]
if action == "launch":
    launch = {launch!r}
    if fault in ("missing-wrapper", "lost-startup"):
        launch[1] = {str(self.root / "missing-wrapper")!r}
    elif fault == "namespace-setup":
        launch[3] = {str(bad_image)!r}
    elif fault == "workload-fails":
        launch[5] = "/bin/task-failure-fixture"
    argv += launch
answer = subprocess.run(argv, input=payload, capture_output=True, timeout=40)
if action == "launch" and fault == "lost-startup":
    assert json.loads(answer.stdout)["refusal"]["cause"] == "worker-bwrap-unavailable"
    sys.exit(1)
if not answer.returncode and fault in ("provider", "", "stopping", "closing"):
    reply = json.loads(answer.stdout)
    if fault == "provider":
        reply["provider"] = "another-provider"
    elif fault == "":
        reply["assignment"] = "another-generation"
    else:
        assert action == "status"
        reply["state"] = fault
    print(json.dumps(reply))
else:
    sys.stdout.buffer.write(answer.stdout)
    sys.stderr.buffer.write(answer.stderr)
sys.exit(answer.returncode)
""")
        def cleanup():
            corrupt.unlink(missing_ok=True)
            for record in self.saved_tasks():
                if record["v"] == 2:
                    self.call("cancel", "--id", record["id"])

        self.worker_cleanup = cleanup
        return pool, trace, corrupt

    def test_worker_task_start_preserves_pre_record_refusal(self):
        pool, _, fault = self.worker_fixture()
        result = self.home / "unstarted result"
        for fault_name, launch_reason in (("missing-wrapper", "confinement-unavailable"),
                                          ("lost-startup", "worker-launch-refused")):
            with self.subTest(fault=fault_name):
                fault.write_text(fault_name)
                refused = self.worker_request(result, success=False)
                self.assertIn("refused=" + launch_reason, refused.stderr)
                if fault_name == "missing-wrapper":
                    self.assertIn("cause=worker-bwrap-unavailable", refused.stderr)
                fault.unlink()
                record, = [row for row in self.saved_tasks() if row["completion"] is None]
                saved = json.loads((pool / (record["id"] + ".json")).read_text())
                self.assertEqual(saved["phase"], "task-start-refused")
                self.assertFalse(list(pool.glob("*.process")))
                self.assert_start_refusal(record, "worker-bwrap-unavailable")
        self.assertFalse(list(pool.glob("*.checkout")))
        self.assertFalse(result.exists())

    def assert_start_refusal(self, record, cause):
        item = record["id"]
        for action, extra in (("status", ()), ("complete", ("--outcome", "succeeded"))):
            refused = self.call(action, "--id", item, *extra, success=False)
            self.assertIn("refused=confinement-unavailable", refused.stderr)
            self.assertIn("cause=" + cause, refused.stderr)
        saved = next(task for task in self.saved_tasks() if task["id"] == item)
        self.assertIsNone(saved["completion"])
        self.assertFalse(Path(saved["result_path"]).exists())
        retry = self.replay_worker_start(record)
        self.assertEqual(retry.returncode, 1, retry.stderr)
        self.assertEqual(json.loads(retry.stdout)["refusal"], {"key": "confinement-unavailable", "cause": cause})
        self.assertEqual(self.call("cancel", "--id", item)["cleanup"]["state"], "done")

    def replay_worker_start(self, record):
        return subprocess.run([
            str(self.skills / "orch/scripts/lane-host-ssh"), "task", "launch", "--item", record["worker"]["row"],
            "--task-id", record["id"], "--assignment", record["worker"]["assignment"], "--provider", record["worker"]["provider"],
        ], input="", capture_output=True, text=True, timeout=20, env={"PATH": self.env["PATH"], "LC_ALL": "C"})

    def await_worker_phase(self, assignment, phase):
        deadline = time.monotonic() + 10
        while True:
            saved = json.loads(assignment.read_text())
            if saved["phase"] == phase:
                return saved
            self.assertLess(time.monotonic(), deadline, f"worker did not record {phase}")
            time.sleep(0.02)

    def assert_exit_unconfirmed(self, reply):
        self.assertIn("refused=task-exit-unconfirmed", reply.stderr)
        self.assertIn("cause=process-group-gone", reply.stderr)

    def test_worker_task_reports_namespace_refusal_after_group_publication(self):
        pool, _, fault = self.worker_fixture()
        fault.write_text("namespace-setup")
        result = self.home / "unstarted result"
        launched = self.worker_request(result, success=None)
        if launched.returncode:
            if "refused=task-exit-unconfirmed" in launched.stderr:
                self.assert_exit_unconfirmed(launched)
            else:
                self.assertIn("refused=confinement-unavailable", launched.stderr)
                self.assertIn("cause=worker-namespace-unconfirmed", launched.stderr)
        else:
            self.assertEqual(json.loads(launched.stdout)["state"], "starting")
        record, = self.saved_tasks()
        item = record["id"]
        assignment = pool / (item + ".json")
        self.await_worker_phase(assignment, "task-start-refused")
        stem = item + "." + record["worker"]["assignment"]
        self.assertTrue((pool / (stem + ".process")).is_file())
        self.assertFalse((pool / (stem + ".checkout") / "ready").exists())
        fault.unlink()
        self.assert_start_refusal(record, "worker-namespace-unconfirmed")
        self.assertFalse(result.exists())

    def test_worker_task_reports_workload_exit_separately_from_startup_refusal(self):
        pool, _, fault = self.worker_fixture()
        fault.write_text("workload-fails")
        result = self.home / "failed result"
        record = self.launch_exiting_worker(result)
        item = record["id"]
        assignment = pool / (item + ".json")
        self.await_worker_phase(assignment, "task-failed")
        stem = item + "." + record["worker"]["assignment"]
        self.assertEqual((pool / (stem + ".checkout") / "workload-ran").read_text(), "ran")
        self.assertEqual(self.call("status", "--id", item)["state"], "failed")
        refused = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=task-result-not-ready", refused.stderr)
        self.assertEqual(self.call("complete", "--id", item, "--outcome", "failed")["cleanup"]["state"], "done")
        self.assertFalse(result.exists())

    def launch_exiting_worker(self, result):
        launched = self.worker_request(result, success=None)
        if launched.returncode:
            self.assert_exit_unconfirmed(launched)
        record, = self.saved_tasks()
        return record

    def test_worker_task_refuses_gone_group_without_an_outcome(self):
        pool, _, fault = self.worker_fixture()
        fault.write_text("workload-fails")
        result = self.home / "missing result"
        record = self.launch_exiting_worker(result)
        item = record["id"]
        assignment = pool / (item + ".json")
        terminal = self.await_worker_phase(assignment, "task-failed")
        stem = item + "." + record["worker"]["assignment"]
        process = pool / (stem + ".process")
        deadline = time.monotonic() + 10
        while True:
            reading = subprocess.run([self.worker_runtime, "process", "group", "--file", process],
                                     capture_output=True, text=True, check=True, timeout=10)
            if json.loads(reading.stdout)["result"]["reading"] == "gone":
                break
            self.assertLess(time.monotonic(), deadline, "fixture group did not exit")
            time.sleep(0.02)
        # Replay the durable record left if the supervisor died before it
        # could publish the exit. Keep the real ended process record.
        assignment.write_text(json.dumps({**terminal, "phase": "task"}))
        self.assert_exit_unconfirmed(self.call("status", "--id", item, success=False))
        retry = self.replay_worker_start(record)
        self.assertEqual(retry.returncode, 1, retry.stderr)
        self.assertEqual(json.loads(retry.stdout)["refusal"],
                         {"key": "task-exit-unconfirmed", "cause": "process-group-gone"})
        unavailable = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=task-result-not-ready", unavailable.stderr)
        saved, = self.saved_tasks()
        self.assertIsNone(saved["completion"])
        self.assertEqual(json.loads(assignment.read_text())["phase"], "task")
        cancelled = self.call("cancel", "--id", item)
        self.assertEqual((cancelled["completion"]["outcome"], cancelled["cleanup"]["state"]), ("cancelled", "done"))
        self.assertFalse(process.exists())
        self.assertFalse((pool / (stem + ".checkout")).exists())
        self.assertFalse(result.exists())

    def test_worker_task_result_and_cancel_stay_bound_to_the_assignment(self):
        pool, trace, corrupt = self.worker_fixture()
        windows = self.tmux("list-windows", "-t", "jarvis", "-F", "#{window_id}").stdout
        destination = self.home / "worker destination"
        destination.mkdir()
        note, result = self.home / "named input.md", destination / "worker result"
        note.write_text("approved input\n")
        (self.home / ".env.local").write_text("UNSELECTED_PRIVATE_INPUT=fixture-private-file\n")

        def wait_for(path):
            deadline = time.monotonic() + 10
            while not path.is_file() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertTrue(path.is_file(), path.name)

        def launch(path):
            record = self.worker_request(path, extra=("--input", note))
            self.assertIsNone(record["terminal"])
            item = record["id"]
            checkout = pool / (item + "." + record["worker"]["assignment"] + ".checkout")
            wait_for(checkout / "ready")
            self.assertNotRegex((checkout / "fds").read_text(), r"\s(?:[3-9]|[1-9][0-9]+) -> (?:pipe:|socket:|.*worker-pool)")
            return item, checkout

        item, checkout = launch(result)
        staged = json.loads(trace.read_text().splitlines()[0])
        self.assertEqual([row["name"] for row in staged["inputs"]], [note.name])
        self.assertNotIn(str(self.home), trace.read_text())
        running = self.call("status", "--id", item)
        self.assertEqual(running["state"], "starting")
        failed = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=task-result-not-ready", failed.stderr)
        self.assertFalse(result.exists())
        corrupt.touch()
        refused = self.call("status", "--id", item, success=False)
        self.assertIn("refused=worker-identity-unread", refused.stderr)
        corrupt.unlink()
        (checkout / "release").touch()
        wait_for(checkout / "result")
        wait_for(pool / (item + ".json"))
        deadline = time.monotonic() + 10
        while json.loads((pool / (item + ".json")).read_text())["phase"] != "task-succeeded":
            self.assertLess(time.monotonic(), deadline, "worker never recorded exit")
            time.sleep(0.02)
        worker_result = checkout / "result"
        original = worker_result.read_bytes()
        worker_result.unlink()
        worker_result.symlink_to(self.home / ".env.local")
        unread = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=task-result-unreadable", unread.stderr)
        self.assertFalse(result.exists())
        worker_result.unlink()
        worker_result.write_bytes(b"x" * (running["worker"]["limit"] + 1))
        oversized = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=task-result-too-large", oversized.stderr)
        self.assertFalse(result.exists())
        worker_result.write_bytes(original)
        corrupt.write_text("provider")
        mismatched = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=worker-identity-unread", mismatched.stderr)
        self.assertFalse(result.exists())
        corrupt.unlink()
        displaced = self.home / "displaced result directory"
        destination.rename(displaced)
        destination.mkdir()
        replaced = self.call("complete", "--id", item, "--outcome", "succeeded", success=False)
        self.assertIn("refused=worker-result-destination", replaced.stderr)
        self.assertFalse(result.exists())
        destination.rmdir()
        displaced.rename(destination)
        complete = self.call("complete", "--id", item, "--outcome", "succeeded")
        self.assertEqual((complete["completion"]["outcome"], complete["cleanup"]["state"]),
                         ("succeeded", "done"))
        expected = b"Output: %s / %s\n" % (self.task_file.read_bytes().rstrip(b"\n"), note.read_bytes().rstrip(b"\n"))
        self.assertEqual(result.read_bytes(), expected)
        self.assertFalse(checkout.exists())

        cancelled_result = self.home / "cancelled result"
        item, checkout = launch(cancelled_result)
        corrupt.write_text("request-provider")
        refused = self.call("cancel", "--id", item, success=False)
        self.assertIn("refused=provider-mismatch", refused.stderr)
        self.assertTrue(checkout.is_dir())
        corrupt.unlink()
        pending = self.call("status", "--id", item)
        self.assertEqual((pending["state"], pending["completion"], pending["worker_observation"]["state"]),
                         ("cancelling", None, "starting"))
        for phase in ("stopping", "closing"):
            with self.subTest(phase=phase):
                corrupt.write_text(phase)
                pending = self.call("status", "--id", item)
                self.assertEqual((pending["state"], pending["completion"], pending["worker_observation"]),
                                 ("cancelling", None, {"state": phase}))
        corrupt.write_text("unread-group")
        pending = self.call("status", "--id", item)
        self.assertEqual(pending["state"], "cancelling")
        self.assertEqual(pending["worker_observation"], {"state": "unreadable", "reason": "process-group-unconfirmed",
                                                         "cause": "stat-read"})
        corrupt.write_text("")
        unclear = self.call("cancel", "--id", item, success=False)
        self.assertIn("refused=worker-identity-unread", unclear.stderr)
        pending = self.call("status", "--id", item)
        self.assertEqual(pending["worker_observation"], {"state": "unreadable", "reason": "worker-identity-unread"})
        corrupt.unlink()
        pending = self.call("status", "--id", item)
        self.assertEqual((pending["state"], pending["completion"], pending["worker_observation"]["state"]),
                         ("cancelling", None, "absent"))
        cancelled = self.call("cancel", "--id", item)
        self.assertEqual((cancelled["completion"]["outcome"], cancelled["cleanup"]["state"]),
                         ("cancelled", "done"))
        self.assertFalse(checkout.exists())
        self.assertFalse(cancelled_result.exists())
        self.assertEqual(self.tmux("list-windows", "-t", "jarvis", "-F", "#{window_id}").stdout, windows)

    def acknowledgement(self, record, stage=None):
        path = self.home / ("ack-" + record["id"] + ".json")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if path.exists():
                try:
                    observed = json.loads(path.read_text())
                    if stage is None or observed.get("stage") == stage:
                        return observed
                except json.JSONDecodeError:
                    pass
            time.sleep(0.02)
        self.fail("native launch did not acknowledge: " + json.dumps(record))

    def test_launch_contract(self):
        profiles = set()
        rows = (("claude", "opus", "CLAUDE_CONFIG_DIR", "--model"),
                ("codex", "native-default", "CODEX_HOME", "-m"),
                ("copilot", "native-default", "COPILOT_HOME", "--model"),
                ("pi", "github-copilot/gpt-5", "PI_CODING_AGENT_DIR", "--model"))
        for harness, model, account_var, model_flag in rows:
            with self.subTest(harness=harness):
                record = self.launch(harness)
                observed = self.acknowledgement(record)
                self.assertEqual(observed["harness"], harness)
                self.assertEqual((record["harness"], record["model"], record["account"]),
                                 (harness, model, str(self.accounts[harness])))
                self.assertEqual(record["inputs"], [str(self.task_file)])
                self.assertEqual(record["task_file"], str(self.task_file))
                self.assertEqual(record["result_path"], str(self.home / ("result-" + harness + ".md")))
                self.assertEqual(record["terminal"]["server"], self.terminal["server"])
                self.assertNotEqual(record["terminal"]["window"], self.terminal["window"])
                if model == "native-default":
                    self.assertNotIn(model_flag, observed["argv"])
                else:
                    # Pi takes the effort as its model's thinking level.
                    spelled = model + ":high" if harness == "pi" else model
                    self.assertEqual(observed["argv"][observed["argv"].index(model_flag) + 1], spelled)
                self.assertTrue(observed["env"][account_var].startswith(str(self.accounts[harness])))
                for identity in ("CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID",
                                 "PI_SUBAGENT_PARENT_SESSION_ID"):
                    self.assertNotIn(identity, observed["env_keys"])
                profile = Path(record["browser_profile"])
                self.assertTrue(profile.is_absolute() and profile.is_dir())
                self.assertEqual(profile.parent, Path(record["scratch"]))
                self.assertEqual(observed["env"]["JARVIS_BROWSER_PROFILE"], str(profile))
                self.assertEqual(record["browser_port"], 0)
                self.assertEqual(observed["env"]["JARVIS_BROWSER_PORT"], "0")
                # The task's browser and desktop tools reach the owner's screen.
                self.assertEqual((observed["env"].get("WAYLAND_DISPLAY"), observed["env"].get("DISPLAY")),
                                 ("fixture-wayland", ":fixture"))
                self.assertNotIn(profile, profiles)
                profiles.add(profile)
        # Keep all four tasks live while proving profile isolation, then
        # preserve their results while closing only their owned windows.
        for path in sorted(self.record_path.parent.joinpath("tasks").glob("*.json")):
            record = json.loads(path.read_text())
            self.call("cleanup", "--id", record["id"], success=False)
            self.assertTrue(Path(record["scratch"]).is_dir())
            self.call("complete", "--id", record["id"], "--outcome", "succeeded", success=False)
            self.assertIsNone(self.call("status", "--id", record["id"])["completion"])
            Path(record["result_path"]).write_text("Output: checked\n")
            completed = self.call("complete", "--id", record["id"], "--outcome", "succeeded")
            self.assertEqual(completed["completion"]["outcome"], "succeeded")
            cleaned = self.call("cleanup", "--id", record["id"])
            self.assertEqual(cleaned["cleanup"]["state"], "done")
            self.assertFalse(Path(record["scratch"]).exists())
            self.assertTrue(Path(record["result_path"]).is_file())
            self.assertEqual(json.loads(path.read_text()), cleaned)
            self.assertEqual(self.call("cleanup", "--id", record["id"]), cleaned)
        self.assertEqual(self.task_windows(), [self.terminal["window"]])

    def screen_launch(self, harness, name):
        # The startup bound ends at the first reading agent-runtime takes once
        # the screen native has drawn its fixture, so a pane that never draws
        # a ready prompt answers then rather than at CALL_SECONDS. The bound
        # cuts once, so rollback's close keeps its own budget, and a stop
        # held past 0.5 s still closes the window inside it.
        code = """
import sys,time
from pathlib import Path
sys.path.insert(0,sys.argv[1])
import task
original=task.Task.inspected
runtime=task.Task.runtime
home=Path(sys.argv[2])
def inspected(self):
    drawn=home.joinpath('drawn-'+self.path.stem).exists()
    seen=original(self)
    if drawn and seen['state']['state'] not in ('idle','working') and not getattr(self,'bounded',False):
        self.bounded=True
        self.deadline=time.monotonic()+0.5
    return seen
def held(self,*args,**options):
    if args[:1]==('stop',):
        time.sleep(0.6)
    return runtime(self,*args,**options)
task.Task.inspected=inspected
task.Task.runtime=held
sys.argv=[sys.argv[0],*sys.argv[3:]]
sys.exit(task.main())
"""
        args = ["launch", "--home", str(self.home), "--harness", harness,
                "--model", "github-copilot/gpt-5" if harness == "pi" else "standard",
                "--name", name, "--task-file", str(self.task_file),
                "--result-file", str(self.home / (name + ".md")), "--account", str(self.accounts[harness])]
        return subprocess.run([sys.executable, "-B", "-c", code, str(self.skills / "jarvis/scripts/lib"),
                               str(self.home), *args], env=dict(self.env, JARVIS_BASH=self.env["JARVIS_TEST_BASH"]),
                              capture_output=True, text=True, timeout=60)

    def test_first_run_account_is_refused_before_trust_preparation(self):
        config = self.accounts["claude"] / ".claude.json"
        config.write_text("{}")
        refused = self.launch("claude", success=False, model="1")
        self.assertIn("refused=harness-setup-pending", refused.stderr)
        self.assertIn("fix=", refused.stderr)
        self.assertEqual(config.read_text(), "{}")
        self.assertEqual(self.tmux("list-windows", "-t", "=jarvis:", "-F", "#{window_id}").stdout.split(),
                         [self.terminal["window"]])

    def test_setup_screen_refuses(self):
        # The screen rows use a short window. Give them a known computer
        # cause without spending that window on the host capability probe.
        runtime = self.skills / "orch/scripts/orch-runtime"
        real = runtime.with_name("orch-runtime-real")
        runtime.rename(real)
        view = json.dumps({"result": {"confinement": {
            "state": "unconfined", "cause": "confinement-unavailable", "detail": "cause=bwrap-missing",
        }}})
        runtime.write_text("#!/bin/sh\n[ \"$1\" != task-launch ] || { printf '%s\\n' "
                           + shlex.quote(view) + "; exit; }\nexec " + shlex.quote(str(real)) + ' "$@"\n')
        runtime.chmod(0o755)
        # Claude Code's first-run theme picker, whose numbered row takes the
        # plain space rather than the composer's U+00A0.
        theme = self.root / "claude-theme.txt"
        theme.write_text("Choose the text style that looks best with your terminal\n\n"
                         "\u276f 1. Dark mode \u2714\n  2. Light mode\n")
        captured = ROOT / "skills/orch/tests/fixtures/oversee-watch"
        # Pi 1.6.1 records its brief in its session file as these rows,
        # shaped as a recorded file's, before it answers.
        briefed = ("store=Path(os.environ['PI_CODING_AGENT_DIR'],'sessions','-'+os.getcwd().replace('/','-')+'--')\n"
                   + "store.mkdir(parents=True)\n"
                   + "rows=[{'type':'session','version':3,'id':os.environ['JARVIS_TASK_ID'],'cwd':os.getcwd()},"
                   + "{'type':'message','id':'u','parentId':None,'message':{'role':'user',"
                   + "'content':[{'type':'text','text':sys.argv[-1]}]}},"
                   + "{'type':'message','id':'a','parentId':'u','message':{'role':'assistant',"
                   + "'content':[{'type':'text','text':'Done.'}],'stopReason':'stop'}}]\n"
                   + "store.joinpath('2026-11-25T21-47-35-110Z_'+os.environ['JARVIS_TASK_ID']+'.jsonl')"
                   + ".write_text(''.join(json.dumps(row)+'\\n' for row in rows))\n")
        # A None outcome is a launch that records running: a harness at its
        # composer, or in a turn, or one that wrote its brief as its turn
        # under a screen that settles nothing, such as a Pi dialog drawn in
        # place of its composer.
        rows = (("claude", theme, "harness-not-ready", False),
                ("codex", captured / "codex-dialog-trust.txt", "harness-not-ready", False),
                ("codex", captured / "codex-rate-limit-switch.txt", "harness-not-ready", False),
                ("copilot", captured / "copilot-idle.txt", "harness-not-ready", False),
                ("copilot", captured / "copilot-dialog-trust.txt", "harness-not-ready", False),
                ("pi", ROOT / "skills/jarvis/tests/fixtures/pi-trust.txt", "harness-not-ready", False),
                ("copilot", captured / "copilot-working.txt", None, False),
                ("copilot", IDLE / "copilot-model-turn.txt", None, False),
                ("copilot", IDLE / "copilot-model-turn-sidebar.txt", None, False),
                ("codex", captured / "codex-composer-idle.txt", None, False),
                ("codex", captured / "codex-working.txt", None, False),
                ("pi", captured / "pi-tree-confirm.txt", None, True))
        for index, (harness, screen, reason, turn) in enumerate(rows):
            with self.subTest(harness=harness, screen=screen.name):
                path = self.bin / harness
                original = path.read_text()
                path.write_text("#!" + sys.executable + "\nimport json,os,signal,sys\nfrom pathlib import Path\n"
                                + (briefed if turn else "")
                                + "sys.stdout.write(Path(" + repr(str(screen)) + ").read_text().rstrip('\\n'))\n"
                                + "sys.stdout.flush()\n"
                                + "Path(" + repr(str(self.home)) + ",'drawn-'+os.environ['JARVIS_TASK_ID']).write_text('')\n"
                                + "while True: signal.pause()\n")
                try:
                    result = self.screen_launch(harness, "setup-" + str(index))
                finally:
                    path.write_text(original)
                record = next(row for row in self.saved_tasks() if row["name"] == "setup-" + str(index))
                if reason is None:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(record["state"], "running")
                    self.assertIn("launched_at", record)
                    self.call("complete", "--id", record["id"], "--outcome", "failed")
                    self.assertEqual(self.call("cleanup", "--id", record["id"])["cleanup"]["state"], "done")
                else:
                    self.assertEqual(result.returncode, 1, result.stderr)
                    lines = result.stderr.splitlines()
                    self.assertEqual(lines[0], "jarvis-task: refused=" + reason + " id=" + record["id"])
                    self.assertTrue(lines[1].startswith("fix="), result.stderr)
                    self.assertEqual((record["state"], record["failure"]["reason"], record["completion"]["outcome"]),
                                     ("failed", reason, "failed"))
                    self.assertNotIn("launched_at", record)
                    self.assertEqual(record["cleanup"]["state"], "done")
                    # The refusal carries the screen the harness stopped on.
                    drawn = [line.strip() for line in screen.read_text().splitlines() if line.strip()]
                    self.assertIn(drawn[-1], record["failure"]["detail"])
                self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                                 [self.terminal["window"]])

    def test_a_task_s_directory_is_trusted_before_its_harness_starts(self):
        # Nobody is at the pane to answer a trust question: the account's
        # home trusts the task's directory before the harness reads it.
        selected = self.root / "never trusted"
        selected.mkdir()
        for harness in ("claude", "codex"):
            with self.subTest(harness=harness):
                record = self.call("launch", "--name", "trusted-" + harness, "--harness", harness,
                                   "--model", "standard", "--task-file", self.task_file, "--cwd", selected,
                                   "--result-file", self.home / "trusted.md", "--account", self.accounts[harness])
                observed = self.acknowledgement(record)
                if harness == "claude":
                    config = json.loads(self.accounts["claude"].joinpath(".claude.json").read_text())
                    entry = config.get("projects", {}).get(str(selected), {})
                    self.assertIs(entry.get("hasTrustDialogAccepted"), True, config)
                else:
                    config = Path(observed["env"]["CODEX_HOME"], "config.toml")
                    self.assertIn('[projects."' + str(selected) + '"]\ntrust_level = "trusted"',
                                  config.read_text() if config.exists() else "")

    def test_launch_directory_contract(self):
        selected = self.root / "project 'quoted' $folder#{pid};"
        selected.mkdir()
        imported = self.root / "project-module-imported"
        (selected / "argparse.py").write_text(
            "from pathlib import Path\nPath(" + repr(str(imported)) + ").touch()\n")
        dangling = self.home / "dangling"
        dangling.symlink_to(self.root / "missing")
        input_file = self.home / "extra input.md"
        input_file.write_text("Additional context.\n")
        result = self.home / "directory-result.md"
        launch = ("--name", "directory", "--harness", "codex", "--model", "gpt-5",
                  "--task-file", self.task_file.relative_to(self.root), "--input", input_file.relative_to(self.root),
                  "--result-file", result.relative_to(self.root), "--account", self.accounts["codex"], "--browser")
        for invalid in ("missing", self.task_file.relative_to(self.root), dangling.relative_to(self.root), ""):
            with self.subTest(invalid=invalid):
                refused = self.call("launch", *launch, "--cwd", invalid, cwd=self.root, success=False)
                self.assertIn("refused=cwd-unavailable", refused.stderr)
                if invalid:
                    self.assertIn(str(invalid), refused.stderr)
                self.assertEqual(self.saved_tasks(), [])
                self.assertFalse((self.home / "tmp/scratch").exists())
                self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                                 [self.terminal["window"]])
        for options, expected in (((), self.home), (("--cwd", selected.name), selected)):
            with self.subTest(cwd=expected):
                record = self.call("launch", *launch, *options, cwd=self.root)
                observed = self.acknowledgement(record)
                self.assertFalse(imported.exists())
                self.assertEqual(observed["cwd"], str(expected))
                self.assertEqual(record["cwd"], str(expected))
                self.assertEqual(record["home"], str(self.home))
                self.assertEqual(record["task_file"], str(self.task_file))
                self.assertEqual(record["inputs"], [str(input_file)])
                self.assertEqual(record["result_path"], str(result))
                self.assertEqual(Path(record["scratch"]).parent, self.home / "tmp/scratch")
                self.assertEqual(observed["env"]["JARVIS_TASK_SCRATCH"], record["scratch"])
                brief = observed["argv"][-1]
                for path in (self.task_file, input_file, result, Path(record["scratch"])):
                    self.assertIn(json.dumps(str(path)), brief)
                self.assertIn(shlex.join(["--home", str(self.home)]), brief)
                self.assertIn(record, self.saved_tasks())
                result.write_text("Output: checked\n")
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")
                self.call("cleanup", "--id", record["id"])
                self.assertFalse(Path(record["scratch"]).exists())
                self.assertEqual(result.read_text(), "Output: checked\n")

    def test_a_pi_task_on_a_provider_nothing_measures_starts_on_its_key(self):
        # A named Pi root on a provider no reader measures: its stored key
        # starts the task, read unmeasured, on that root, and so does a key
        # command that reads what the task window's environment holds; no
        # key in the root, whatever the caller's environment holds, or a
        # check that gave no answer, refuses before any window opens; a
        # model naming no provider is refused unread, with no key read.
        model = "openai/gpt-6.2-astra"
        stored = {"openai": {"type": "api_key", "key": "placeholder"}}
        unkeyed = {"cause": "provider-key", "status": "not_ready", "reason": "credentials_not_configured",
                   "retry_at": None}
        rows = (("key stored", model, stored, {}, None, None),
                ("key absent", model, {}, {}, "account-unmeasured", unkeyed),
                ("key in the caller's environment", model, {}, {"OPENAI_API_KEY": "placeholder"},
                 "account-unmeasured", unkeyed),
                # The window's environment keeps the agent socket, so a key
                # command that reaches an agent through it resolves there.
                ("key command through the window's agent socket", model,
                 {"openai": {"type": "api_key", "key": '!test -n "$SSH_AUTH_SOCK" && echo placeholder'}},
                 {"SSH_AUTH_SOCK": str(self.root / "agent.sock")}, None, None),
                ("check unanswered", model, None, {}, "account-unjudged", None),
                ("class word", "sonnet", stored, {}, "account-unmeasured", None),
                ("native default", "1", stored, {}, "account-unmeasured", None))
        for index, (case, asked, auth, caller, refusal, cause) in enumerate(rows):
            with self.subTest(case=case):
                root = self.root / ("pi-root-" + str(index))
                root.mkdir()
                if auth is None:
                    root.joinpath("unanswered").touch()
                else:
                    root.joinpath("auth.json").write_text(json.dumps(auth))
                self.env.update(caller)
                try:
                    answer = self.call("launch", "--name", "keyed-" + str(index), "--harness", "pi", "--model", asked,
                                       "--task-file", self.task_file, "--result-file", self.home / "result-keyed.md",
                                       "--account", root, success=refusal is None)
                finally:
                    for name in caller:
                        del self.env[name]
                if refusal is None:
                    self.assertEqual((answer["account"], answer["reading"], answer["state"]),
                                     (str(root), "unmeasured", "running"))
                    observed = self.acknowledgement(answer)
                    self.assertEqual(observed["env"]["PI_CODING_AGENT_DIR"], str(root))
                    self.assertEqual(observed["argv"][observed["argv"].index("--model") + 1], model + ":high")
                    self.call("complete", "--id", answer["id"], "--outcome", "failed")
                    self.call("cleanup", "--id", answer["id"])
                else:
                    lines = answer.stderr.splitlines()
                    refused = [i for i, line in enumerate(lines) if line.startswith("jarvis-task: refused=")]
                    self.assertEqual(len(refused), 1, answer.stderr)
                    self.assertTrue(lines[refused[0]].startswith("jarvis-task: refused=" + refusal + " "), answer.stderr)
                    printed = json.loads(lines[refused[0] + 1])
                    self.assertIsInstance(printed, dict, answer.stderr)
                    self.assertEqual(printed.get("refusal"), cause, answer.stderr)
                    self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                                     [self.terminal["window"]])

    def test_automatic_pick_uses_published_exclusions_without_a_policy_file(self):
        excluded = self.accounts["codex"]
        manager = self.bin / "systemctl"
        assignment = "AGENT_RUNTIME_ACCOUNT_EXCLUDE=" + excluded.name
        manager.write_text("#!" + os.environ["JARVIS_TEST_BASH"] + "\nprintf '%s\\n' " + shlex.quote(assignment) + "\n")
        launch = ("--name", "automatic", "--harness", "codex", "--model", "gpt-5",
                  "--task-file", self.task_file, "--result-file", self.home / "result.md")
        with self.subTest(alternative=False):
            refused = self.call("launch", *launch, success=False)
            self.assertIn("refused=account-none ", refused.stderr)
            self.assertIsNone(self.saved_tasks()[0].get("account"))
        with self.subTest(alternative=True):
            backup = self.plant("codex", 20, self.root / "backup-codex")
            self.accounts["backup"] = backup
            self.configure(listed=("codex", "backup"))
            record = self.call("launch", *launch)
            self.assertEqual(record["account"], str(backup))
            self.assertIn(record, self.saved_tasks())

    def test_automatic_pick_reads_a_renewal_from_the_same_tmux_server(self):
        preferred = self.accounts["codex"]
        backup = self.plant("codex", 20, self.root / "backup-codex")
        self.accounts["backup"] = backup
        self.configure(listed=("codex", "backup"))
        key = "AGENT_RUNTIME_ACCOUNT_RETIRE"
        expired = "2001-01-01"
        old = preferred.name + "=" + expired
        # Both long-lived launch sources keep the old date through renewal.
        self.tmux("set-environment", "-g", key, old)
        self.bin.joinpath("systemctl").write_text(
            "#!" + self.env["JARVIS_TEST_BASH"] + "\nprintf '%s\\n' " + shlex.quote(key + "=" + old) + "\n")
        policy = Path(self.env["XDG_CONFIG_HOME"]) / "kendex/account-policy.env"
        policy.parent.mkdir(parents=True, exist_ok=True)
        # The task command delivers this diagnostic on stderr even when it starts a fallback.
        notice = "agent-runtime: account-retired account=" + preferred.name + " ends=" + expired + " source=" + key
        for date, expected, notices in ((expired, backup, [notice]), ("2099-01-01", preferred, [])):
            with self.subTest(date=date):
                policy.write_text(key + "=" + preferred.name + "=" + date + "\n")
                launch = (self.script, "launch", "--home", self.home, "--name", "automatic " + date,
                          "--harness", "codex", "--model", "gpt-5", "--task-file", self.task_file,
                          "--result-file", self.home / (date + ".md"))
                stdout, stderr = self.root / "launch.stdout", self.root / "launch.stderr"
                command = ('(test "${AGENT_RUNTIME_ACCOUNT_RETIRE-}" = ' + shlex.quote(old) + " && exec "
                           + shlex.join(map(str, launch)) + ") >" + shlex.quote(str(stdout)) + " 2>" + shlex.quote(str(stderr)))
                self.tmux("run-shell", command, timeout=60)
                errors = stderr.read_text()
                output = stdout.read_text()
                self.assertTrue(output, errors)
                answer = json.loads(output)
                self.assertEqual((answer["account"], answer["terminal"]["server"]),
                                 (str(expected), self.terminal["server"]), errors)
                self.assertEqual([line for line in errors.splitlines() if line.startswith("agent-runtime: account-retired ")],
                                 notices, errors)
        self.assertEqual(self.tmux("show-environment", "-g", key).stdout.strip(), key + "=" + old)

    def test_automatic_pi_pick_uses_the_unmeasured_providers_key(self):
        self.env.pop("PI_CODING_AGENT_DIR", None)
        root = Path(self.env["HOME"]) / ".pi/agent"
        root.mkdir(parents=True)
        launch = ("--name", "automatic-pi", "--harness", "pi", "--model", "openai/gpt-6.2-astra",
                  "--task-file", self.task_file, "--result-file", self.home / "result.md")
        with self.subTest(key_present=False):
            refused = self.call("launch", *launch, success=False)
            lines = refused.stderr.splitlines()
            refused = [i for i, line in enumerate(lines) if line.startswith("jarvis-task: refused=account-unmeasured ")]
            self.assertEqual(len(refused), 1, "\n".join(lines))
            self.assertEqual(json.loads(lines[refused[0] + 1])["refusal"]["cause"], "provider-key")
        with self.subTest(key_present=True):
            (root / "auth.json").write_text(json.dumps({"openai": {"type": "api_key", "key": "placeholder"}}))
            record = self.call("launch", *launch)
            self.assertEqual((record["account"], record["reading"], record["state"]),
                             (str(root), "unmeasured", "running"))
            self.assertEqual(self.acknowledgement(record)["env"]["PI_CODING_AGENT_DIR"], str(root))
            self.assertIn(record, self.saved_tasks())

    def test_pi_codex_tasks_use_the_checked_named_or_default_root(self):
        model = "openai-codex/gpt-6-astra"
        self.env.pop("PI_CODING_AGENT_DIR", None)
        default = Path(self.env["HOME"]) / ".pi/agent"
        window = self.root / "window.json"
        window.write_text(json.dumps(self.env))
        runtime = str(self.skills / "agent-runtime/scripts/agent-runtime")
        pick = [runtime, "accounts", "pick", "--harness", "pi", "--native-model", model]
        measured = subprocess.run([*pick, "--env", "--account", str(self.accounts["codex"])],
                                  cwd=self.home, env=self.env, capture_output=True, text=True, timeout=60)
        self.assertEqual((measured.returncode, measured.stdout.strip()),
                         (0, "CODEX_HOME=" + str(self.accounts["codex"])), measured.stderr)
        no_home = {key: value for key, value in self.env.items() if key != "HOME"}
        unbound = subprocess.run([*pick, "--admit-unbilled", str(window)],
                                 cwd=self.home, env=no_home, capture_output=True, text=True, timeout=60)
        reply = json.loads(unbound.stdout)["result"]
        self.assertEqual((reply["answer"], reply["record"]["cause"]),
                         ("unjudged", "provider-key-root-unresolved harness=pi"), unbound.stderr)
        for name, root, named in (("named", self.accounts["pi"], True), ("default", default, False)):
            with self.subTest(root=name):
                root.mkdir(parents=True, exist_ok=True)
                account = ("--account", str(root)) if named else ()
                launch = ("--name", name + "-pi-codex", "--harness", "pi", "--model", model,
                          "--task-file", self.task_file, "--result-file", self.home / "result.md", *account)
                refused = self.call("launch", *launch, success=False)
                lines = refused.stderr.splitlines()
                marker = next(i for i, line in enumerate(lines) if line.startswith("jarvis-task: refused="))
                self.assertTrue(lines[marker].startswith("jarvis-task: refused=account-unmeasured "), refused.stderr)
                self.assertEqual(json.loads(lines[marker + 1])["refusal"]["cause"], "provider-key")
                (root / "auth.json").write_text(json.dumps({"openai-codex": {
                    "type": "oauth", "access": "fixture-token", "refresh": "refresh",
                    "expires": int(time.time() * 1000) + 3_600_000,
                }}))
                keyed = subprocess.run([*pick, "--env", *account, "--admit-unbilled", str(window)],
                                       cwd=self.home, env=self.env, capture_output=True, text=True, timeout=60)
                self.assertEqual((keyed.returncode, keyed.stdout.strip()),
                                 (0, "PI_CODING_AGENT_DIR=" + str(root)), keyed.stderr)
                record = self.call("launch", *launch)
                self.assertEqual((record["account"], record["reading"], record["state"]),
                                 (str(root), "unmeasured", "running"))
                observed = self.acknowledgement(record)
                self.assertEqual(observed["env"]["PI_CODING_AGENT_DIR"], str(root))
                self.assertNotIn("CODEX_HOME", observed["env"])
                self.call("complete", "--id", record["id"], "--outcome", "failed")
                self.call("cleanup", "--id", record["id"])

    def test_failed_pick_releases_task_scratch(self):
        self.plant("codex", 99)
        refused = self.launch("codex", success=False)
        self.assertIn("refused=account-walled", refused.stderr)
        paths = list(self.record_path.parent.joinpath("tasks").glob("*.json"))
        self.assertEqual(len(paths), 1)
        record = json.loads(paths[0].read_text())
        self.assertEqual(record["state"], "failed")
        self.assertEqual(record["cleanup"]["state"], "done")
        self.assertFalse(Path(record["scratch"]).exists())
        self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                         [self.terminal["window"]])

    def test_a_short_task_is_judged_up_to_the_wall_and_on_its_projected_wall(self):
        # A Claude account past the launch bound with room below its wall;
        # a named one inside the bound whose one charged lane hour projects
        # it past the bound; and a named one below its wall whose lane hour
        # projects it past the wall.
        spent = self.plant("claude", 97)
        named = self.plant("claude", 93, self.root / "named-claude")
        near = self.plant("claude", 98, self.root / "near-claude")
        rows = (("full task", (), 0, "account-none", False),
                ("short task on the controller seat", ("--short",), 0, None, True),
                ("short task", ("--short",), 0, None, False),
                ("full task on a named account", ("--account", named), 100, None, False),
                ("short task on a named account", ("--short", "--account", near), 100, "account-walled", False))
        fleet = self.root / "orch-state/workflow-state-oversee.json"
        for index, (case, args, burn, refusal, seat) in enumerate(rows):
            with self.subTest(case=case):
                self.configure(listed=("claude",), burn=burn)
                current = json.loads(fleet.read_text())
                current["controller"]["account"] = str(spent if seat else self.root / "controller-account")
                fleet.write_text(json.dumps(current))
                seated = self.account_state / "seats/fixture.json"
                if seat:
                    seated.parent.mkdir(exist_ok=True)
                    controller = current["controller"]
                    seated.write_text(json.dumps({"pid": int(controller["harness_pid"]),
                                                  "start": controller["harness_start"], "account": str(spent)}))
                else:
                    seated.unlink(missing_ok=True)
                answer = self.call("launch", "--name", "short-" + str(index), "--harness", "claude",
                                   "--model", "1", "--task-file", self.task_file,
                                   "--result-file", self.home / "result-short.md", *args, success=refusal is None)
                if refusal:
                    self.assertIn("jarvis-task: refused=" + refusal + " ", answer.stderr)
                else:
                    account = named if "--account" in args else spent
                    self.assertEqual(answer["account"], str(account))
                    self.assertTrue(self.acknowledgement(answer)["env"]["CLAUDE_CONFIG_DIR"].startswith(str(account)))

    def front_window(self):
        return self.tmux("display-message", "-p", "-t", "=jarvis:", "#{window_id}").stdout.strip()

    def test_expired_failed_task_scratch_is_removed_and_results_are_kept(self):
        tasks = self.record_path.parent / "tasks"
        records = {}
        for name in ("expired", "recent", "running", "vanished"):
            record = self.launch("claude", suffix=" " + name)
            records[name] = record
            Path(record["result_path"]).write_text("Output: " + name + "\n")
            if name in ("expired", "recent"):
                record = self.call("complete", "--id", record["id"], "--outcome", "failed")
                self.assertEqual(record["cleanup"]["state"], "kept")
            if name == "expired":
                record["completion"]["at"] -= 73 * 3600
                (tasks / (record["id"] + ".json")).write_text(json.dumps(record))

        vanished = records["vanished"]
        vanished_record = tasks / (vanished["id"] + ".json")
        self.tmux("kill-window", "-t", vanished["terminal"]["window"])
        self.assertIsNone(json.loads(vanished_record.read_text())["completion"])
        before_sweep = time.time()
        expired = records["expired"]["id"]
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [expired], "kept": []})
        self.assertEqual(self.call("status", "--id", expired)["cleanup"]["state"], "done")
        running = records["running"]
        self.assertEqual(json.loads((tasks / (running["id"] + ".json")).read_text()), running)
        observed = json.loads(vanished_record.read_text())
        self.assertEqual((observed["state"], observed["failure"]["reason"], observed["completion"]["outcome"]),
                         ("failed", "controller-ended", "failed"))
        self.assertLessEqual(before_sweep, observed["completion"]["at"])
        self.assertLessEqual(observed["completion"]["at"], time.time())
        for name, record in records.items():
            with self.subTest(task=name):
                self.assertEqual(Path(record["scratch"]).is_dir(), name != "expired")
                self.assertEqual(Path(record["result_path"]).read_text(), "Output: " + name + "\n")

        observed["terminal_closed_at"] -= 73 * 3600
        vanished_record.write_text(json.dumps(observed))
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [vanished["id"]], "kept": []})
        self.assertFalse(Path(vanished["scratch"]).exists())
        self.assertEqual(Path(vanished["result_path"]).read_text(), "Output: vanished\n")

        # A sweep interrupted after removing scratch and the launch record
        # can still have the prior failure record on disk.
        self.assertFalse((tasks / "launches" / vanished_record.name).exists())
        vanished_record.write_text(json.dumps(observed))
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [vanished["id"]], "kept": []})
        self.assertEqual(json.loads(vanished_record.read_text())["cleanup"]["state"], "done")
        self.assertEqual(Path(vanished["result_path"]).read_text(), "Output: vanished\n")
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": []})

    def test_expiry_distinguishes_verified_completion_from_legacy_kept(self):
        task = self.launch("claude", suffix=" kept after completion")
        output = Path(task["result_path"])
        output.write_text("Output: kept\n")
        task_path = self.record_path.parent / "tasks" / (task["id"] + ".json")
        launch = task_path.parent / "launches" / task_path.name
        launch_record = launch.read_bytes()
        retained = self.call("complete", "--id", task["id"], "--outcome", "failed")
        self.assertEqual(retained["cleanup"]["state"], "kept")
        self.assertGreaterEqual(retained["terminal_closed_at"], retained["completion"]["at"])
        self.assertFalse(launch.exists())
        # Retry after proof is recorded but before the launch is removed.
        launch.write_bytes(launch_record)
        self.assertEqual(self.call("complete", "--id", task["id"], "--outcome", "failed"), retained)
        self.assertFalse(launch.exists())

        scratch = Path(task["scratch"])
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": []})
        self.assertTrue(scratch.is_dir())
        self.assertEqual(output.read_text(), "Output: kept\n")
        retained["completion"]["at"] -= 73 * 3600
        legacy = dict(retained)
        del legacy["terminal_closed_at"]
        task_path.write_text(json.dumps(legacy))
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": [task["id"]]})
        self.assertEqual(json.loads(task_path.read_text()), legacy)
        self.assertTrue(scratch.is_dir())
        self.assertEqual(output.read_text(), "Output: kept\n")

        task_path.write_text(json.dumps(retained))
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [task["id"]], "kept": []})
        self.assertEqual(json.loads(task_path.read_text())["cleanup"]["state"], "done")
        self.assertFalse(scratch.exists())
        self.assertEqual(output.read_text(), "Output: kept\n")

    def test_expiry_preserves_a_live_task_after_a_terminal_timeout(self):
        running, expired = sorted((self.launch("claude", suffix=" " + name)
                                   for name in ("first", "second")), key=lambda record: record["id"])
        state = self.record_path.parent
        task_path = state / "tasks" / (running["id"] + ".json")
        launch_path = task_path.parent / "launches" / task_path.name
        before = task_path.read_bytes()
        pane = json.loads(launch_path.read_text())["pane"]
        expired = self.call("complete", "--id", expired["id"], "--outcome", "failed")
        expired["completion"]["at"] -= 73 * 3600
        (state / "tasks" / (expired["id"] + ".json")).write_text(json.dumps(expired))

        # A stopped private server holds its socket and windows but cannot
        # answer agent-runtime's identity probe before its deadline.
        server = int(self.tmux("display-message", "-p", "#{pid}").stdout)
        os.kill(server, signal.SIGSTOP)
        try:
            sweep = self.call("cleanup", "--expired", success=False)
        finally:
            os.kill(server, signal.SIGCONT)
        self.assertIn("refused=terminal-unread id=" + running["id"], sweep.stderr)
        self.assertEqual(json.loads(sweep.stdout), {"cleaned": [expired["id"]], "kept": [running["id"]]})
        self.assertEqual(task_path.read_bytes(), before)
        self.assertEqual(json.loads(launch_path.read_text())["pane"], pane)
        self.assertFalse(Path(expired["scratch"]).exists())

        # A recorded outcome can precede teardown, or an old reader can
        # have reported terminal loss during a timeout.
        window = running["terminal"]["window"]
        result = Path(running["result_path"])
        result.write_text("Output: old failure\n")
        completion = {"at": time.time() - 73 * 3600, "outcome": "failed"}
        for failed in (dict(running, state="completed", completion=completion),
                       dict(running, state="failed", completion=completion,
                            failure={"reason": "controller-ended", "detail": ""})):
            task_path.write_text(json.dumps(failed))
            self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": [running["id"]]})
            self.assertEqual(json.loads(task_path.read_text()), failed)
            self.assertEqual(json.loads(launch_path.read_text())["pane"], pane)
            self.assertTrue(Path(running["scratch"]).is_dir())
            self.assertIn(window, self.tmux("list-windows", "-F", "#{window_id}").stdout.splitlines())

        self.tmux("kill-window", "-t", window)
        before_observation = time.time()
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": []})
        observed = json.loads(task_path.read_text())
        self.assertGreaterEqual(observed["terminal_closed_at"], before_observation)
        self.assertEqual(observed["completion"], completion)
        self.assertTrue(Path(running["scratch"]).is_dir())
        self.assertEqual(result.read_text(), "Output: old failure\n")
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [], "kept": []})
        self.assertEqual(json.loads(task_path.read_text()), observed)

        observed["terminal_closed_at"] -= 73 * 3600
        task_path.write_text(json.dumps(observed))
        self.assertEqual(self.call("cleanup", "--expired"), {"cleaned": [running["id"]], "kept": []})
        self.assertFalse(Path(running["scratch"]).exists())
        self.assertEqual(result.read_text(), "Output: old failure\n")

    def test_cleanup_front_window(self):
        # The owner reads the other task, then the shown one. Closing the
        # window in front leaves tmux to pick its last one, the other task's;
        # closing one behind it leaves the owner's choice in front.
        for shown, front in (("cleaned", "controller"), ("other", "other")):
            with self.subTest(shown=shown):
                tasks = {"other": self.launch("claude", "-" + shown), "cleaned": self.launch("codex", "-" + shown)}
                windows = {"controller": self.terminal["window"], "other": tasks["other"]["terminal"]["window"]}
                for task in tasks.values():
                    self.acknowledgement(task)
                for name in sorted(tasks, key=lambda name: name == shown):
                    self.tmux("select-window", "-t", tasks[name]["terminal"]["window"])
                for name in ("cleaned", "other"):
                    Path(tasks[name]["result_path"]).write_text("Output: checked\n")
                    self.call("complete", "--id", tasks[name]["id"], "--outcome", "succeeded")
                    self.assertEqual(self.call("cleanup", "--id", tasks[name]["id"])["cleanup"]["state"], "done")
                    if name == "cleaned":
                        self.assertEqual(self.front_window(), windows[front])

    def test_no_task_window_takes_the_live_window_name(self):
        # tmux expands formats in a window name, so a name spelling the
        # session's own would otherwise open a window called jarvis.
        for name, launched in (("jarvis", False), ("Jarvis", False), ("#S", True), ("#{session_name}", True), ("helper;", True)):
            with self.subTest(name=name):
                tasks = len(self.saved_tasks())
                answer = self.call("launch", "--name", name, "--harness", "claude", "--model", "1",
                                   "--task-file", self.task_file, "--result-file", self.home / "result.md",
                                   success=launched)
                windows = dict(row.split("\t", 1) for row in self.tmux(
                    "list-windows", "-t", "=jarvis:", "-F", "#{window_id}\t#{window_name}").stdout.splitlines())
                self.assertEqual(windows.pop(self.terminal["window"]), "jarvis")
                self.assertNotIn("jarvis", {shown.casefold() for shown in windows.values()})
                if launched:
                    self.assertEqual(windows[answer["terminal"]["window"]], name)
                else:
                    self.assertIn("refused=name-reserved", answer.stderr)
                    self.assertEqual(len(self.saved_tasks()), tasks)

    def test_native_start_failure_is_recoverable(self):
        # Resolve tools from a private PATH so an optional harness installed
        # elsewhere cannot turn the missing-executable row into a live launch.
        for directory in os.environ["PATH"].split(os.pathsep):
            folder = Path(directory)
            if not folder.is_dir():
                continue
            for path in folder.iterdir():
                target = self.bin / path.name
                if path.name not in ("claude", "codex", "copilot", "pi") and not target.exists() and path.is_file():
                    target.symlink_to(path.resolve())
        self.env["PATH"] = str(self.bin)
        for harness in ("claude", "codex", "copilot", "pi"):
            path = self.bin / harness
            original = path.read_text()
            # A late exit ends after the harness took its pane, during the
            # wait for its prompt.
            for mode in ("missing", "early-exit", "late-exit"):
                with self.subTest(harness=harness, mode=mode):
                    if mode == "missing":
                        path.unlink()
                    else:
                        path.write_text("#!" + sys.executable + "\nimport sys,time\n"
                                        + ("time.sleep(1)\n" if mode == "late-exit" else "") + "sys.exit(23)\n")
                        path.chmod(0o755)
                    # A launch bound short of the caller's: a harness that
                    # ended is answered at once, never waited out.
                    model = "gpt-5" if harness in ("codex", "copilot") else (
                        "github-copilot/gpt-5" if harness == "pi" else "standard")
                    code = ("import sys; sys.path.insert(0,sys.argv[1]); import session, task;"
                            " session.CALL_SECONDS=10; sys.argv=[sys.argv[0],*sys.argv[2:]]; sys.exit(task.main())")
                    failed = subprocess.run([sys.executable, "-B", "-c", code, str(self.skills / "jarvis/scripts/lib"),
                                             "launch", "--home", str(self.home), "--name", "Inspect " + harness + mode,
                                             "--harness", harness, "--model", model, "--task-file", str(self.task_file),
                                             "--result-file", str(self.home / ("result-" + harness + mode + ".md")),
                                             "--account", str(self.accounts[harness])],
                                            env=dict(self.env, JARVIS_BASH=self.env["JARVIS_TEST_BASH"]),
                                            capture_output=True, text=True, timeout=60)
                    self.assertEqual(failed.returncode, 1, failed.stderr)
                    record = self.saved_tasks()[-1] if len(self.saved_tasks()) == 1 else next(
                        row for row in self.saved_tasks() if row["name"] == "Inspect " + harness + mode)
                    self.assertIn("id=" + record["id"], failed.stderr)
                    self.assertEqual(record["state"], "failed")
                    self.assertEqual(record["failure"]["reason"], "app-missing" if mode == "missing" else "native-exited")
                    self.assertEqual(record["completion"]["outcome"], "failed")
                    self.assertEqual(self.call("cleanup", "--id", record["id"])["cleanup"]["state"], "done")
                    path.write_text(original)
                    path.chmod(0o755)
        self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                         [self.terminal["window"]])

    def test_expired_launch_retains_rollback_ownership(self):
        for unread in (False, True):
            with self.subTest(unread=unread):
                wrapper = self.bin / "tmux"
                wrapper.write_text("#!" + self.env["JARVIS_TEST_BASH"] + "\nset -euo pipefail\n"
                    + 'for arg in "$@"; do if [[ $arg == kill-window && -e ' + shlex.quote(str(self.home / "refuse-close"))
                    + ' ]]; then exit 2; fi; done\n'
                    + "exec " + shlex.quote(shutil.which("tmux")) + ' "$@"\n')
                wrapper.chmod(0o755)
                code = """
import sys,time
from pathlib import Path
sys.path.insert(0,sys.argv[1])
import task
unread=sys.argv[2]=='True'
original=task.Task.runtime
def expire(self,*args,**kwargs):
    answer=original(self,*args,**kwargs)
    if args[0]=='launch':
        self.deadline=time.monotonic()-1
        if unread: Path(self.home,'refuse-close').touch()
    return answer
task.Task.runtime=expire
sys.argv=[sys.argv[0],*sys.argv[3:]]
sys.exit(task.main())
"""
                args = ["launch", "--home", str(self.home), "--harness", "codex", "--model", "gpt-5",
                        "--name", "expired-" + str(unread), "--task-file", str(self.task_file),
                        "--result-file", str(self.home / "output.md"), "--account", str(self.accounts["codex"]), "--browser"]
                result = subprocess.run([sys.executable, "-B", "-c", code,
                    str(self.skills / "jarvis/scripts/lib"), str(unread), *args],
                    env=dict(self.env, JARVIS_BASH=self.env["JARVIS_TEST_BASH"]),
                    capture_output=True, text=True, timeout=30)
                self.assertEqual(result.returncode, 1, result.stderr)
                record = next(row for row in self.saved_tasks() if row["name"] == "expired-" + str(unread))
                self.assertEqual(record["state"], "failed")
                self.assertIn("id=" + record["id"], result.stderr)
                self.assertEqual(record["failure"]["reason"], "TimeoutExpired")
                self.assertEqual(record["completion"]["outcome"], "failed")
                self.assertIsNotNone(record["terminal"])
                self.assertEqual(record["cleanup"]["state"], "pending" if unread else "done")
                self.assertEqual(Path(record["scratch"]).exists(), unread)
                self.home.joinpath("refuse-close").unlink(missing_ok=True)
                wrapper.unlink()
                cleaned = self.call("cleanup", "--id", record["id"])
                self.assertEqual(cleaned["cleanup"]["state"], "done")
                self.assertFalse(Path(record["scratch"]).exists())
                self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                                 [self.terminal["window"]])

    def test_a_task_whose_server_ended_reads_controller_ended(self):
        # A task whose server is gone, or whose socket another server now
        # answers, reads failed with controller-ended, and its cleanup
        # completes: nothing remains to complete it.
        gone, replaced = self.launch("codex", "gone", model="gpt-5"), self.launch("codex", "replaced", model="gpt-5")
        for task in (gone, replaced):
            self.acknowledgement(task)
        self.tmux("kill-server")
        rows = (("gone", gone), ("replaced", replaced))
        for name, task in rows:
            with self.subTest(server=name):
                if name == "replaced":
                    self.tmux("new-session", "-d", "-s", "other", self.env["JARVIS_TEST_BASH"], "--noprofile", "--norc")
                path = self.record_path.parent / "tasks" / (task["id"] + ".json")
                read = self.call("status", "--id", task["id"])
                self.assertEqual((read["state"], (read["completion"] or {}).get("outcome"), read.get("failure")),
                                 ("failed", "failed", {"reason": "controller-ended", "detail": ""}))
                self.assertEqual(json.loads(path.read_text()), read)
                self.assertEqual(self.call("cleanup", "--id", task["id"])["cleanup"]["state"], "done")

    def test_model_classes_use_production_picker(self):
        if not REAL_KENDEX:
            self.skipTest("kendex executable unavailable")
        self.bin.joinpath("kendex").unlink()
        self.bin.joinpath("kendex").symlink_to(REAL_KENDEX)
        isolated = self.root / "empty-home"
        isolated.mkdir()
        self.env.update(HOME=str(isolated), XDG_CONFIG_HOME=str(isolated / ".config"))
        for harness in ("codex", "copilot"):
            with self.subTest(harness=harness):
                record = self.launch(harness)
                self.assertEqual(record["model"], "native-default")
                self.acknowledgement(record)
        # A resolved alias must spend the bucket of that native model. The
        # project's fast override deliberately points at the other bucket.
        self.home.joinpath("kendex.toml").write_text('schema = 7\n[model-classes]\n'
            'standard = "anthropic/claude-haiku-5-5"\nfast = "anthropic/claude-opus-5-5"\n')
        self.plant("claude", 0, limits=(("Haiku", 5), ("Opus", 99)))
        record = self.launch("claude")
        self.assertEqual(record["model"], "haiku")
        observed = self.acknowledgement(record)
        self.assertEqual(observed["argv"][observed["argv"].index("--model") + 1], "haiku")

    def test_launch_directory_control(self):
        self.regression_controls((("fixed-home", "task.py", ((
            '            # Results outlive scratch cleanup; the caller selects their home.\n',
            '            cwd = self.home\n            # Results outlive scratch cleanup; the caller selects their home.\n'),),
            "test_launch_directory_contract"),))

    def test_browser_profile_control(self):
        path = self.skills / "jarvis/scripts/lib/task.py"
        source = path.read_text()
        old = '"JARVIS_BROWSER_PROFILE": str(profile) if profile else ""'
        replacement = '"JARVIS_BROWSER_PROFILE": "/parent/browser"'
        self.assertEqual(source.count(old), 1)
        changed = source.replace(old, replacement)
        self.assertNotEqual(changed, source)
        self.assertFalse(path.is_symlink())
        path.write_text(changed)
        env = dict(self.env, JARVIS_TEST_SKILLS=str(self.skills))
        result = subprocess.run([sys.executable, "-B", str(Path(__file__).resolve()),
                                 "TaskContract.test_launch_contract"], env=env,
                                capture_output=True, text=True, timeout=60)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("FAIL: test_launch_contract", result.stderr)

    def test_regression_controls(self):
        rows = (
            ("setup-readiness", "session.py", (("    if not ready:\n", "    if False:\n"),),
             "test_first_run_account_is_refused_before_trust_preparation"),
            ("startup", "task.py", (
                ('if not shutil.which(chosen["harness"], path=self.env["PATH"]):',
                 'if False and not shutil.which(chosen["harness"], path=self.env["PATH"]):'),
                ('if self.ended(seen) or (state == "exited" and seen.get("harness_process")):', 'if False:')),
             "test_native_start_failure_is_recoverable"),
            ("rollback", "task.py", (("self.deadline = time.monotonic() + ROLLBACK_SECONDS",
                "self.deadline = time.monotonic() + ROLLBACK_SECONDS if False else self.deadline"),),
             "test_expired_launch_retains_rollback_ownership"),
            ("ready-wait", "task.py", (('if state in ("idle", "working") or (state == "unjudged" and self.briefed(brief_file)):',
                "if True:"),), "test_setup_screen_refuses"),
            ("picker", "task.py", (('pick += ["--native-model", chosen["model"]]', 'pick += []'),),
             "test_model_classes_use_production_picker"),
            ("short-bound", "task.py", (('pick += ["--max-pct", "100"] + ', 'pick += '),),
             "test_a_short_task_is_judged_up_to_the_wall_and_on_its_projected_wall"),
            ("short-projected", "task.py", (('(["--projected"] if args.account else [])', '[]'),),
             "test_a_short_task_is_judged_up_to_the_wall_and_on_its_projected_wall"),
            ("admit-unbilled", "task.py", (('pick += ["--admit-unbilled", window]', "pass"),),
             "test_a_pi_task_on_a_provider_nothing_measures_starts_on_its_key"),
            ("live-front", "task.py", (('            self.tmux("select-window", "-t", live["window"], socket=terminal["server"], check=False)',
                '            pass'),), "test_cleanup_front_window"),
            ("front-only", "task.py", (("        if not front:", "        if False:"),), "test_cleanup_front_window"),
            ("reserved-name", "task.py", (("if args.name.casefold() == SESSION_NAME:", "if False:"),),
             "test_no_task_window_takes_the_live_window_name"),
            ("task-ended", "task.py", (("            if ended:\n", "            if False:\n"),),
             "test_a_task_whose_server_ended_reads_controller_ended"),
            ("replaced-server", "task.py", (('SERVER_ENDED = {"server-gone", "server-replaced"}',
                'SERVER_ENDED = {"server-gone"}'),), "test_a_task_whose_server_ended_reads_controller_ended"),
            ("rollback-browser", "task.py", (("self.stop_browser(record)\n                    shutil.rmtree(scratch)",
                "shutil.rmtree(scratch)"),), "test_failed_browser_launch_stops_its_browser"),
            ("cleanup-browser", "task.py", (("self.stop_browser(record)\n                if scratch.exists():",
                "if scratch.exists():"),), "test_failed_browser_launch_stops_its_browser"),
            ("complete-teardown", "task.py", ((
                '        if not record["cleanup"]:\n            # A refused teardown', "        if False:\n            # A refused teardown"),),
             "test_complete_closes_the_task_s_window_and_browser"),
            ("complete-retry", "task.py", (
                ('                return self.finish_worker(record, outcome)\n            if record["completion"] is None:',
                 '                return self.finish_worker(record, outcome)\n'
                 '            first_completion = record["completion"] is None\n'
                 '            if record["completion"] is None:'),
                ('            return record if INSIDE else self.tear_down(record)\n',
                 '            return record if INSIDE or not first_completion else self.tear_down(record)\n')),
             "test_an_unconfirmed_close_keeps_the_cleanup_pending"),
            ("browser-endpoint", "task.py", (('env["JARVIS_BROWSER_PORT"] = "0"',
                'env["JARVIS_BROWSER_PORT"] = "9222"'),), "test_launch_contract"),
            ("desktop", "task.py", (("                        env.update({name: os.environ[name] for name in DESKTOP_DISPLAY if name in os.environ})\n", "                        pass\n"),),
             "test_launch_contract"),
            ("unconfirmed-close", "task.py", (('if code or stopped["window"]["close"] == "unreadable":', 'if code:'),),
             "test_an_unconfirmed_close_keeps_the_cleanup_pending"),
        )
        self.regression_controls(rows)

    def regression_controls(self, rows):
        for name, filename, edits, case in rows:
            with self.subTest(control=name):
                if name == "picker" and not REAL_KENDEX:
                    self.skipTest("picker: kendex executable unavailable")
                with tempfile.TemporaryDirectory() as allocation:
                    root = Path(allocation).resolve()
                    install(root)
                    path = root / "jarvis/scripts/lib" / filename
                    self.assertFalse(path.is_symlink())
                    source = path.read_text()
                    env = dict(self.env, JARVIS_TEST_SKILLS=str(root))
                    if name == "picker":
                        clean = subprocess.run([sys.executable, "-B", str(Path(__file__).resolve()),
                            "TaskContract." + case], env=env, capture_output=True, text=True, timeout=120)
                        self.assertEqual(clean.returncode, 0, clean.stderr)
                        self.assertNotIn("skipped", clean.stderr)
                    for old, replacement in edits:
                        self.assertEqual(source.count(old), 1)
                        changed = source.replace(old, replacement)
                        self.assertNotEqual(changed, source)
                        source = changed
                    path.write_text(source)
                    result = subprocess.run([sys.executable, "-B", str(Path(__file__).resolve()),
                        "TaskContract." + case], env=env,
                        capture_output=True, text=True, timeout=240)
                    self.assertNotEqual(result.returncode, 0, name)
                    self.assertIn("FAIL: " + case, result.stderr)
                    self.assertNotIn("ERROR: ", result.stderr)

    def browser_harness(self, name, exit_status):
        """Make the codex fixture start the task's browser as a service unit
        does: the real jarvis-browser in its own session, outliving the task
        window. The fixture browser writes B once running and, on SIGTERM, T1
        while its profile still exists or T0 once it is gone, to a FIFO the
        test reads; the FIFO's end is the browser's exit."""
        alive = self.root / ("browser-" + name)
        os.mkfifo(alive, 0o600)
        reader = os.open(alive, os.O_RDONLY | os.O_NONBLOCK)
        self.addCleanup(os.close, reader)
        browser = self.bin / ("browser-" + name)
        # The fixture also exits once the test's root is removed, so a
        # browser no stop reached does not outlive the test.
        browser.write_text("#!" + sys.executable + "\nimport os,signal,sys,time\nfrom pathlib import Path\n"
            + "profile=Path(next(a.split('=',1)[1] for a in sys.argv if a.startswith('--user-data-dir=')))\n"
            + "alive=os.open(os.environ['JARVIS_TEST_BROWSER_ALIVE'],os.O_WRONLY)\n"
            + "def stop(*_):\n os.write(alive,b'T1' if profile.is_dir() else b'T0')\n os._exit(0)\n"
            + "signal.signal(signal.SIGTERM,stop)\n"
            + "os.write(alive,b'B')\n"
            + "profile.joinpath('running').touch()\n"
            + "while os.path.isdir(" + repr(str(self.root)) + "): time.sleep(0.1)\n")
        browser.chmod(0o755)
        harness = self.bin / "codex"
        harness.write_text("#!" + sys.executable + "\nimport os,signal,subprocess,sys,time\nfrom pathlib import Path\n"
            + "profile=Path(os.environ['JARVIS_BROWSER_PROFILE'])\n"
            + "env=dict(os.environ,JARVIS_BROWSER_COMMAND=" + repr(str(browser))
            + ",JARVIS_TEST_BROWSER_ALIVE=" + repr(str(alive)) + ")\n"
            + "subprocess.Popen([sys.executable,'-B'," + repr(str(self.skills / "jarvis/scripts/jarvis-browser"))
            + ",'about:blank'],env=env,start_new_session=True,stdin=subprocess.DEVNULL,"
            + "stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)\n"
            + "deadline=time.monotonic()+10\n"
            + "while not profile.joinpath('running').exists() and time.monotonic()<deadline: time.sleep(0.02)\n"
            + ("sys.exit(" + str(exit_status) + ")\n" if exit_status is not None
               else "sys.stdout.write(Path(" + repr(str(IDLE / "codex-idle.txt")) + ").read_text()); sys.stdout.flush()\nwhile True: signal.pause()\n"))
        harness.chmod(0o755)
        return reader

    def browser_signals(self, reader, until_exit=True):
        """What the fixture browser wrote: through its exit, or its first byte."""
        seen, deadline = b"", time.monotonic() + 10
        while time.monotonic() < deadline:
            select.select([reader], [], [], max(0, deadline - time.monotonic()))
            try:
                chunk = os.read(reader, 16)
            except BlockingIOError:
                continue
            # Before the browser opens the FIFO, macOS reads it as ended.
            if not chunk and not seen:
                time.sleep(0.02)
                continue
            seen += chunk
            if not chunk or not until_exit:
                return seen + (b"" if chunk else b"$")
        return seen

    def test_failed_browser_launch_stops_its_browser(self):
        # Keep ownership readable until the fixture browser starts, then fail
        # the cleanup probe against that live browser.
        unread_ps = "#!" + self.env["JARVIS_TEST_BASH"] + "\n" + \
            '[[ " $* " != *" -A "*" args= "* || ! -e "${JARVIS_BROWSER_PROFILE:-}/running" ]] || exit 1\nexec ' + shlex.quote(shutil.which("ps")) + ' "$@"\n'
        for row, readable in (("stopped", True), ("unread", False)):
            with self.subTest(row=row):
                reader = self.browser_harness(row, exit_status=3)
                if not readable:
                    self.bin.joinpath("ps").write_text(unread_ps)
                    self.bin.joinpath("ps").chmod(0o755)
                refused = self.launch("codex", "-" + row, success=False, model="1")
                self.assertIn("refused=native-exited", refused.stderr)
                record = next(task for task in self.saved_tasks() if task["name"] == "Inspect codex-" + row)
                self.assertEqual(record["failure"]["reason"], "native-exited")
                if readable:
                    self.assertEqual(record["cleanup"]["state"], "done")
                    self.assertFalse(Path(record["scratch"]).exists())
                    self.assertEqual(self.browser_signals(reader), b"BT1$")
                    continue
                self.assertEqual({key: record["cleanup"].get(key) for key in ("state", "reason", "detail")},
                                 {"state": "pending", "reason": "browser-running",
                                  "detail": "jarvis-browser: stop=failed cause=process-unread"})
                self.assertTrue(Path(record["browser_profile"]).is_dir())
                self.bin.joinpath("ps").unlink()
                self.assertEqual(self.call("cleanup", "--id", record["id"])["cleanup"]["state"], "done")
                self.assertFalse(Path(record["scratch"]).exists())
                self.assertEqual(self.browser_signals(reader), b"BT1$")

    def test_complete_closes_the_task_s_window_and_browser(self):
        # Complete leaves no window or browser running. A succeeded task's
        # scratch goes with them; a failed task's stays for cleanup.
        for outcome, cleanup in (("succeeded", "done"), ("failed", "kept")):
            with self.subTest(outcome=outcome):
                reader = self.browser_harness(outcome, exit_status=None)
                record = self.launch("codex", "-" + outcome, model="1")
                self.assertEqual(self.browser_signals(reader, until_exit=False), b"B")
                Path(record["result_path"]).write_text("Output: checked\n")
                completed = self.call("complete", "--id", record["id"], "--outcome", outcome)
                self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                                 [self.terminal["window"]])
                self.assertEqual(self.browser_signals(reader), b"T1$")
                self.assertEqual(Path(record["scratch"]).exists(), outcome == "failed")
                self.assertEqual(completed["cleanup"]["state"], cleanup)
                self.assertEqual(self.call("cleanup", "--id", record["id"])["cleanup"]["state"], "done")
                self.assertFalse(Path(record["scratch"]).exists())

    def test_an_unconfirmed_close_keeps_the_cleanup_pending(self):
        # A window close agent-runtime could not confirm leaves the task's
        # cleanup pending and its scratch kept, for a retried complete and a
        # cleanup that can.
        record = self.launch("codex")
        self.acknowledgement(record)
        wrapper = self.bin / "tmux"
        wrapper.write_text("#!" + self.env["JARVIS_TEST_BASH"] + "\nset -euo pipefail\n"
            + 'for arg in "$@"; do if [[ $arg == kill-window ]]; then exit 2; fi; done\n'
            + "exec " + shlex.quote(shutil.which("tmux")) + ' "$@"\n')
        wrapper.chmod(0o755)
        self.call("complete", "--id", record["id"], "--outcome", "failed", success=False)
        status = self.call("status", "--id", record["id"])
        self.assertEqual(status["completion"]["outcome"], "failed")
        self.assertIsNone(status["cleanup"])
        self.assertNotIn("terminal_closed_at", status)
        self.assertTrue(Path(record["scratch"]).is_dir())
        wrapper.unlink()
        retried = self.call("complete", "--id", record["id"], "--outcome", "failed")
        self.assertEqual(self.tmux("list-windows", "-t", "=jarvis", "-F", "#{window_id}").stdout.splitlines(),
                         [self.terminal["window"]])
        self.assertEqual((retried["cleanup"] or {}).get("state"), "kept")
        self.assertGreaterEqual(retried["terminal_closed_at"], retried["completion"]["at"])
        self.assertTrue(Path(record["scratch"]).is_dir())
        self.assertEqual(self.call("cleanup", "--id", record["id"])["cleanup"]["state"], "done")
        self.assertFalse(Path(record["scratch"]).exists())


    @unittest.skipUnless(sys.platform == "linux", "only Linux has the wrapper")
    def test_a_task_starts_without_grants_where_the_computer_has_no_wrapper(self):
        # A computer that cannot protect a task keeps its helpers: the task
        # starts as it did, and its record says that it runs unprotected.
        tools = self.root / "no-wrapper"
        tools.mkdir()
        for entry in reversed(self.env["PATH"].split(os.pathsep)):
            for tool in Path(entry).iterdir() if Path(entry).is_dir() else ():
                if tool.name != "bwrap":
                    (tools / tool.name).unlink(missing_ok=True)
                    (tools / tool.name).symlink_to(tool)
        self.env["PATH"] = str(tools)
        record = self.launch("codex")
        observed = self.acknowledgement(record)
        self.assertEqual((record["confinement"]["state"], record["confinement"]["cause"]),
                         ("unconfined", "confinement-unavailable"))
        self.assertIn("cause=bwrap-missing", record["confinement"]["detail"])
        self.assertNotIn("AGENT_RUNTIME_CONFINED", observed["env_keys"])
        launched = self.record_path.parent / "tasks/launches" / (record["id"] + ".json")
        self.assertIsNone(json.loads(launched.read_text()).get("confinement"))

    @unittest.skipUnless(sys.platform == "linux", "only Linux asks orch for grants")
    def test_a_launch_refusal_reports_the_path_and_repair_before_opening_a_window(self):
        runtime = self.skills / "orch/scripts/orch-runtime"
        real = runtime.with_name("orch-runtime-real")
        runtime.rename(real)
        key = "grant-project-input"
        path = self.root / "fixture-settings"
        detail = f"path={path} fix=restore the settings file"
        refusal = json.dumps({"result": {"refused": {"key": key, "detail": detail}}})
        runtime.write_text("#!/bin/sh\n[ \"$1\" != task-launch ] || { printf '%s\\n' "
                           + shlex.quote(refusal) + "; exit; }\nexec " + shlex.quote(str(real)) + ' "$@"\n')
        runtime.chmod(0o755)
        windows = self.task_windows()
        for strict in (False, True):
            with self.subTest(refuse_unprotected=strict):
                if strict:
                    self.refuse_unprotected()
                response = self.launch("codex", suffix=str(strict), success=False)
                task_id = re.search(r"\bid=(\S+)", response.stderr).group(1)
                record = self.call("status", "--id", task_id)
                self.assertEqual(record["state"], "failed")
                self.assertEqual(record["failure"], {"reason": key, "detail": detail})
                self.assertEqual(response.stderr.splitlines(), [f"jarvis-task: refused={key} id={task_id} {detail}"])
                self.assertEqual(self.task_windows(), windows)


    @unittest.skipUnless(sys.platform == "linux", "only Linux has the wrapper")
    def test_a_task_refuses_an_unreadable_grant_answer(self):
        runtime = self.skills / "orch/scripts/orch-runtime"
        real = runtime.with_name("orch-runtime-real")
        runtime.rename(real)
        windows = self.task_windows()
        for name, answer in (
            ("refusal", "echo '{\"refusal\":{\"key\":\"settings-unread\",\"fields\":[[\"path\",\"/fixture-cause\"],"
                        "[\"value\",\"fixture-value\"]]}}'; exit 1"),
            ("no answer", "echo fixture-cause >&2; exit 69"),
            ("other shape", "echo '{\"result\":null}'; echo fixture-cause >&2"),
            ("unknown confinement", "echo '{\"result\":{\"confinement\":{\"state\":\"unknown\"}}}'"),
            ("missing cause", "echo '{\"result\":{\"confinement\":{\"state\":\"unconfined\"}}}'"),
        ):
            with self.subTest(answer=name):
                runtime.write_text("#!/bin/sh\n[ \"$1\" != task-launch ] || { " + answer + "; exit; }\nexec "
                                   + shlex.quote(str(real)) + ' "$@"\n')
                runtime.chmod(0o755)
                reply = self.launch("codex", suffix=name.replace(" ", "-"), success=False)
                [line] = reply.stderr.splitlines()
                self.assertIn("refused=grant-project-input", line)
                self.assertIn("cause=", line)
                if "fixture-cause" in answer:
                    self.assertIn("fixture-cause", line)
                # The launch deletes its own request, and a setting's value is private.
                self.assertNotIn("request.json", line)
                self.assertNotIn("fixture-value", line)
                self.assertRegex(line, r"fix=\S")
                self.assertEqual(self.task_windows(), windows)

    @unittest.skipUnless(sys.platform == "linux", "only Linux has the wrapper")
    def test_a_task_with_a_closed_network_starts_only_with_an_answer_from_orch(self):
        runtime = self.skills / "orch/scripts/orch-runtime"
        real = runtime.with_name("orch-runtime-real")
        runtime.rename(real)
        def unbuilt(cause):
            runtime.write_text("#!/bin/sh\n[ \"$1\" != task-launch ] || { echo 'orch-runtime: setup-required fixture-cause' >&2; "
                               "echo 'orch-runtime-fetch: fetch-unavailable cause=" + cause + " artifact=fixture' >&2; exit 69; }\nexec "
                               + shlex.quote(str(real)) + ' "$@"\n')
            runtime.chmod(0o755)
        unbuilt("no-published-artifact")
        settings = self.home / "kendex.settings.toml"
        unset = settings.read_text()
        closed = unset + 'ORCH_LANE_NETWORK = "closed"\n'
        # A retired key makes orch's settings read refuse, whatever it holds.
        unread = unset + 'ORCH_CONSUMER_REPOS = "owner/repo"\n'
        for name, text, options, causes in (
                ("closed", closed, (), ("ORCH_LANE_NETWORK", "fixture-cause")),
                ("unread", unread, (), ("ORCH_LANE_NETWORK", "ORCH_CONSUMER_REPOS")),
                ("unset", unset, (), None), ("browser", closed, ("--browser",), None)):
            with self.subTest(setting=name):
                settings.write_text(text)
                windows = self.task_windows()
                answer = self.launch("codex", suffix=name, options=options, success=causes is None)
                if causes:
                    self.assertIn("refused=grants-unread", answer.stderr)
                    for cause in causes:
                        self.assertIn(cause, answer.stderr)
                    self.assertEqual(self.task_windows(), windows)
                else:
                    self.assertEqual((answer["state"], answer["confinement"]["state"], answer["confinement"]["cause"]),
                                     ("running", "unconfined", "grants-unread"))
        # An empty entry of PATH is the current folder. The task writes below it, and not in it.
        path = self.env["PATH"]
        self.env["PATH"] += os.pathsep
        answer = self.call("launch", "--name", "Above", "--harness", "codex", "--model", "standard", "--task-file", self.task_file,
                           "--result-file", self.root / "above/result.md", "--account", self.accounts["codex"], "--browser", cwd=self.root)
        self.assertEqual((answer["confinement"]["state"], answer["confinement"]["cause"]), ("unconfined", "grants-unread"))
        self.env["PATH"] = path
        # A start that can write the packages orch is built from tells nothing of this computer.
        windows = self.task_windows()
        refused = self.launch("codex", suffix="held", options=("--browser", "--write", self.skills / "mailbox"), success=False)
        [line] = refused.stderr.splitlines()
        self.assertIn("refused=grant-project-input", line)
        self.assertIn("path=" + str(self.skills) + " ", line)
        self.assertEqual(self.task_windows(), windows)
        # A download that failed this time tells nothing of it either.
        unbuilt("listing")
        [line] = self.launch("codex", suffix="listing", success=False).stderr.splitlines()
        self.assertIn("refused=grant-project-input", line)
        self.assertIn("grant-cause=grants-unread cause=listing ", line)
        self.assertRegex(line, r"fix=\S")
        self.assertEqual(self.task_windows(), windows)
        # Nor does a tool that the task could have had in a folder of PATH.
        unbuilt("tool-missing tool=fixture-tool")
        self.env["PATH"] += os.pathsep + str(self.home / "tools")
        [line] = self.launch("codex", suffix="tool", success=False).stderr.splitlines()
        self.assertIn("refused=grant-project-input", line)
        self.assertIn("path=" + str(self.home / "tools/fixture-tool") + " ", line)
        self.assertEqual(self.task_windows(), windows)

    @unittest.skipUnless(sys.platform == "linux", "only Linux has the wrapper")
    def test_a_task_never_starts_unprotected_while_orch_is_being_built(self):
        # The wrapper of an unbuilt orch prints this line, then waits for the
        # build past the question's time.
        session = self.skills / "jarvis/scripts/lib/session.py"
        text = session.read_text()
        self.assertEqual(text.count("\nCALL_SECONDS = 55\n"), 1)
        session.write_text(text.replace("\nCALL_SECONDS = 55\n", "\nCALL_SECONDS = 12\n"))
        runtime = self.skills / "orch/scripts/orch-runtime"
        real = runtime.with_name("orch-runtime-real")
        runtime.rename(real)
        runtime.write_text("#!/bin/sh\n[ \"$1\" != task-launch ] || { echo 'orch-runtime: setup-building key=k run=r' >&2; exec sleep 60; }\n"
                           + "exec " + shlex.quote(str(real)) + ' "$@"\n')
        runtime.chmod(0o755)
        self.assertIn("refused=orch-building", self.launch("codex", success=False).stderr)
        self.assertEqual(self.task_windows(), [self.terminal["window"]])

    def refuse_unprotected(self):
        """This computer's own settings, which refuse an unprotected start."""
        settings = Path(self.env["XDG_CONFIG_HOME"], "kendex/user-settings/env.toml")
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text('[env]\nAGENT_RUNTIME_UNCONFINED_START = "refuse"\n')

    def assert_unprotected_refused(self, answer, cause):
        self.assertIn("refused=launch-refused", answer.stderr)
        self.assertIn("agent-runtime: launch-unconfined ", answer.stderr)
        self.assertIn("cause=" + cause, answer.stderr)


# What a protected harness finds: its answers to the probes its launch makes,
# then what it reads, writes and records from inside the wrapper.
PROTECTED = "#!" + sys.executable + r"""
import json, os, shlex, signal, socket, subprocess, sys
from pathlib import Path
name, words = Path(sys.argv[0]).name, sys.argv[1:]
if "--version" in words:
    sys.exit(print({"claude": "2.1.358 (Claude Code)"}.get(name, "9.9.9")))
if name == "copilot" and words[:1] == ["--no-auto-update"]:
    sys.exit(print("  --session-id <id>\n  --secret-env-vars [<vars>...]" if words[1] == "--help"
                   else "`COPILOT_GITHUB_TOKEN`"))
if words[:2] == ["auth", "check"]:
    held = json.loads(Path(os.environ["PI_CODING_AGENT_DIR"], "auth.json").read_text())
    ready = words[words.index("--model") + 1].split("/")[0] in held
    print(json.dumps({"status": "ready" if ready else "not_ready"}))
    sys.exit(0 if ready else 1)
plan = json.loads(Path(os.environ["JARVIS_TASK_PLAN"]).read_text())
def attempt(act):
    try:
        act()
    except OSError as error:
        return type(error).__name__
    return "done"
def dial():
    with socket.socket(socket.AF_UNIX) as probe:
        probe.connect(plan["terminal"])
for path, target in plan["link"].items():
    Path(path).parent.mkdir(exist_ok=True)
    Path(path).symlink_to(target)
seen = {"cwd": os.getcwd(), "env": dict(os.environ),
        "read": {path: attempt(lambda: Path(path).stat()) for path in plan["read"]},
        "text": {path: Path(path).read_text() for path in plan["text"]},
        "write": {path: attempt(lambda: open(Path(path, "planted") if Path(path).is_dir() else path, "a").write("planted"))
                  for path in plan["write"]},
        "move": {path: attempt(lambda: Path(path).rename(path + ".moved")) for path in plan["move"]},
        "scratch": attempt(lambda: Path(os.environ["JARVIS_TASK_SCRATCH"], "planted").write_text("planted")),
        "terminal": attempt(dial)}
if plan["browser"]:
    ran = subprocess.run(plan["browser"], capture_output=True, text=True, timeout=15)
    seen["browser"] = [ran.returncode, ran.stderr]
if plan.get("copilot_lock"):
    session_id = words[words.index("--session-id") + 1]
    store = Path(os.environ["COPILOT_HOME"], "session-state")
    lock = store / ".session-operation-locks" / (session_id + ".lock")
    seen["copilot_store"] = {
        "lock": attempt(lambda: lock.write_text("task lock")),
        "store": attempt(lambda: (store / "probe").write_text("probe")),
    }
if plan["commit"]:
    seen["commit"] = []
    for step in (["switch", "-qc", "inside"], ["commit", "-qm", "From inside", "--allow-empty"],
                 ["worktree", "add", "-q", "--detach", "within"],
                 ["-c", "protocol.file.allow=always", "submodule", "add", "-q", plan["commit"], "part"]):
        ran = subprocess.run(["git", "-C", plan["commit"], *step], capture_output=True, text=True)
        seen["commit"].append([ran.returncode, ran.stderr])
if plan["claude_view"]:
    sign_in = Path(os.environ["CLAUDE_CONFIG_DIR"], ".credentials.json")
    seen["sign_in"] = json.loads(sign_in.read_text())
    seen["account_entries"] = sorted(path.name for path in sign_in.resolve().parent.iterdir())
    for project in sign_in.with_name("projects").iterdir():
        attempt(lambda: project.joinpath("own.jsonl").write_text("own"))
if plan["complete"]:
    Path(plan["result"]).write_text("Output: from inside\n")
    command = words[-1].split("record completion with ", 1)[1].split(" --outcome ", 1)[0]
    done = subprocess.run([*shlex.split(command), "--outcome", plan["complete"]], capture_output=True, text=True)
    seen["complete"] = [done.returncode, done.stdout, done.stderr]
Path(plan["report"]).write_text(json.dumps(seen))
if plan["exit_on_start"]:
    sys.exit(1)
sys.stdout.write(plan["screens"][name])
sys.stdout.flush()
while True:
    signal.pause()
"""


BROWSER_XDG_PROBE = "#!" + sys.executable + r"""
import http.server, json, os, socketserver, sys
from pathlib import Path

for key in ("XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
    folder = Path(os.environ[key]) / "chromium"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "started").write_text(key)
if sys.argv[-1] == "about:blank":
    sys.exit(0)

port = int(next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--remote-debugging-port=")))
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"webSocketDebuggerUrl": f"ws://127.0.0.1:{port}/devtools/browser/fixture"}).encode()
        self.send_response(200)
        self.end_headers()
        self.wfile.write(body)
with socketserver.TCPServer(("127.0.0.1", port), Handler) as server:
    server.serve_forever()
"""


@unittest.skipUnless(sys.platform == "linux", "only Linux has the wrapper")
class ProtectedTaskContract(TaskContract):
    """A task whose computer has the wrapper, launched and ended through it."""
    # Outside /tmp, where an installed harness and its folders stand.
    scratch = ROOT / "tmp"

    def setUp(self):
        self.scratch.mkdir(exist_ok=True)
        trial = subprocess.run(["bwrap", "--unshare-user", "--ro-bind", "/", "/", "true"], capture_output=True, timeout=10)
        if trial.returncode:
            self.skipTest("the wrapper needs an unprivileged user namespace: " + trial.stderr.decode().strip())
        super().setUp()
        for harness in HARNESSES:
            self.bin.joinpath(harness).write_text(PROTECTED)
        # A Copilot account that holds its login is measured: no live quota
        # endpoint is read.
        self.bin.joinpath("curl").write_text("#!/bin/sh\nprintf 'HTTP/1.1 200 OK\\r\\n\\r\\n%s\\n200' '" + json.dumps({
            "copilot_plan": "pro", "quota_reset_date_utc": "2099-10-01",
            "quota_snapshots": {"premium_interactions": {"entitlement": 100, "remaining": 95}}}) + "'\n")
        self.bin.joinpath("curl").chmod(0o755)
        self.accounts["copilot"].joinpath("config.json").write_text(json.dumps({"copilotTokens": "fixture-token"}))
        self.accounts["pi"].joinpath("auth.json").write_text(json.dumps({"github-copilot": {"type": "api_key", "key": "k"}}))
        # The program a Copilot launch line reads its token through.
        self.env["ORCH_AGENT_RUNTIME"] = str(self.skills / "agent-runtime/scripts/agent-runtime")
        self.work = self.root / "work"
        self.results = self.root / "results"
        self.outside = self.root / "login/private"
        for folder in (self.work, self.results, self.outside):
            folder.mkdir()
        self.tasks = self.record_path.parent / "tasks"

    def open_controller(self):
        # Either host hands a task the environment it started with.
        self.env["JARVIS_TASK_PLAN"] = str(self.root / "work/plan.json")
        return super().open_controller()

    def protected(self, harness, *options, complete="succeeded", read=(), write=(), success=True, account=None,
                  cwd=None, commit=None, text=(), move=(), link={}, copilot_lock=False,
                  claude_view=False, exit_on_start=False, browser=()):
        """HARNESS launched on what this row names, and what it found. Its
        work folder is `work`, or CWD, where "" names none."""
        cwd = self.work if cwd is None else cwd
        result, report = self.results / "result.md", self.work / "report.json"
        report.unlink(missing_ok=True)
        plan = self.work / "plan.json"
        plan.write_text(json.dumps({
            "read": list(map(str, read)), "write": list(map(str, write)), "terminal": self.env.get("HC_SOCKET", self.terminal["server"]),
            "text": list(map(str, text)), "complete": complete, "commit": commit and str(commit),
            "move": list(map(str, move)), "result": str(result.resolve()), "report": str(report),
            "claude_view": claude_view, "exit_on_start": exit_on_start,
            "copilot_lock": copilot_lock, "browser": list(map(str, browser)),
            "link": {str(path): str(target) for path, target in link.items()},
            "screens": {name: IDLE.joinpath(name + "-idle.txt").read_text().rstrip("\n") for name in HARNESSES}}))
        answer = self.call("launch", "--name", "Protected " + harness, "--harness", harness,
                           "--model", "github-copilot/gpt-5" if harness == "pi" else "standard",
                           "--task-file", self.task_file, "--result-file", result,
                           *(("--cwd", cwd) if cwd else ()), *(() if cwd == self.work else ("--write", self.work)),
                           "--account", account or self.accounts[harness], *options, success=success)
        return (answer, json.loads(report.read_text())) if success else answer

    def test_a_protected_task_starts_with_absent_or_linked_project_settings(self):
        settings = self.outside / "owner-settings"
        settings.write_text("FIXTURE_VALUE=example\n")
        link = self.work / ".env.local"
        for linked in (False, True):
            with self.subTest(linked=linked):
                if linked:
                    link.symlink_to(settings)
                record, _ = self.protected("codex")
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")

    def test_a_protected_task_reads_a_configured_extra_input_folder(self):
        extra = self.root / "tool-notes"
        extra.mkdir()
        note = extra / "sample.txt"
        note.write_text("Example tool input.\n")
        self.env["ORCH_LANE_READABLE"] = str(extra)
        record, seen = self.protected("codex", text=(note,))
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["text"], {str(note): "Example tool input.\n"})
        self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        windows, server = self.task_windows(), Path(self.terminal["server"]).parent
        self.env["ORCH_LANE_READABLE"] = str(server)
        [line] = self.protected("codex", success=False).stderr.splitlines()
        self.assertIn("grant-cause=grant-terminal-server", line)
        self.assertIn("path=" + str(server) + " ", line)
        self.assertEqual(self.task_windows(), windows)

    def test_a_protected_task_mounts_an_empty_owner_settings_view(self):
        for linked in ("none", "file", "folder"):
            with self.subTest(linked=linked):
                config = self.root / ("config-" + linked)
                directory = config / "kendex/user-settings"
                directory.parent.mkdir(parents=True)
                self.env["XDG_CONFIG_HOME"] = str(config)
                if linked == "folder":
                    stored = self.outside / "owner-config"
                    stored.mkdir()
                    directory.symlink_to(stored, target_is_directory=True)
                else:
                    directory.mkdir()
                settings = directory / "env.toml"
                if linked == "file":
                    settings.symlink_to(self.outside / "owner.toml")
                target = settings.resolve()
                original = '[env]\nFIXTURE_SETTING = "example"\n'
                target.write_text(original)
                record, seen = self.protected("codex", "--input", config, text=(settings,))
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.assertEqual(seen["text"], {str(settings): ""})
                self.assertEqual(target.read_text(), original)
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")

    def test_browser_writes_its_settings_and_cache_in_the_task_profile(self):
        browser = self.bin / "chromium"
        browser.write_text(BROWSER_XDG_PROBE)
        browser.chmod(0o755)
        launcher = self.skills / "jarvis/scripts/jarvis-browser"
        homes = {"XDG_CONFIG_HOME": "config", "XDG_CACHE_HOME": "cache"}
        for args in (("about:blank",), ("--detach", "about:blank#detached")):
            with self.subTest(args=args):
                record, seen = self.protected("codex", "--browser", browser=(launcher, *args))
                try:
                    self.assertEqual(record["confinement"], {"state": "confined"})
                    self.assertEqual(seen["browser"][0], 0, seen["browser"][1])
                    profile = Path(record["browser_profile"])
                    self.assertEqual(seen["env"]["XDG_CONFIG_HOME"], self.env["XDG_CONFIG_HOME"])
                    self.assertEqual(seen["env"]["XDG_CACHE_HOME"], str(profile.parent / "cache-home"))
                    for key, folder in homes.items():
                        self.assertEqual((profile / folder / "chromium/started").read_text(), key)
                        self.assertFalse(Path(seen["env"][key], "chromium").exists())
                finally:
                    self.call("complete", "--id", record["id"], "--outcome", "succeeded")
                self.assertFalse(profile.parent.exists())

    def test_browser_task_brief_names_the_full_launcher(self):
        record, _ = self.protected("codex", "--browser")
        self.assertEqual(record["confinement"], {"state": "confined"})
        brief = Path(record["scratch"], "brief.txt").read_text()
        launcher = self.skills / "jarvis/scripts/jarvis-browser"
        self.assertIn(shlex.quote(str(launcher)), brief)

    def test_browser_task_settings_override_private_settings(self):
        settings = {
            "JARVIS_BROWSER_DOWNLOADS": str(self.outside / "downloads"),
            "JARVIS_BROWSER_CLASS": "fixture-window",
            "JARVIS_BROWSER_COMMAND": str(self.outside / "browser"),
        }
        self.home.joinpath(".env.local").write_text("".join(f"export {key}={shlex.quote(value)}\n"
                                                         for key, value in settings.items()))
        self.env.update(settings)
        for key, value in settings.items():
            self.tmux("set-environment", "-g", key, value)
        record, seen = self.protected("codex", "--browser")
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual({key: seen["env"].get(key) for key in settings},
                         {"JARVIS_BROWSER_DOWNLOADS": str(Path(record["scratch"], "downloads")),
                          "JARVIS_BROWSER_CLASS": settings["JARVIS_BROWSER_CLASS"],
                          "JARVIS_BROWSER_COMMAND": None})

    def test_a_protected_task_reaches_what_its_launch_names_and_records_its_outcome(self):
        self.outside.joinpath("key").write_text("private")
        # A task that commits signs its work as the user, whose stored Git
        # sign-ins stand beside that setting.
        settings, stored = (self.root / "login/.config/git" / name for name in ("config", "credentials"))
        settings.parent.mkdir(parents=True)
        for path in (settings, stored):
            path.write_text("")
        given = self.root / "input.md"
        given.write_text("Input.\n")
        for harness in HARNESSES:
            with self.subTest(harness=harness):
                other = self.accounts["codex" if harness == "claude" else "claude"]
                record, seen = self.protected(
                    harness, "--input", given, "--write", self.root / "work",
                    read=(given, self.task_file, settings, self.outside / "key", stored, other), write=(self.work, self.results, self.home))
                task = self.tasks / (record["id"] + ".json")
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.assertEqual(json.loads((self.tasks / "launches" / task.name).read_text())["confinement"],
                                 {"state": "confined"})
                self.assertEqual(seen["cwd"], str(self.work))
                self.assertEqual(seen["env"]["AGENT_RUNTIME_CONFINED"], "1")
                self.assertEqual({path for path, found in seen["read"].items() if found == "done"},
                                 {str(given), str(self.task_file), str(settings)})
                self.assertEqual({seen["read"][str(path)] for path in (self.outside / "key", stored, other)},
                                 {"FileNotFoundError"})
                self.assertEqual(seen["write"], {str(self.work): "done", str(self.results): "done",
                                                 str(self.home): "OSError"})
                self.assertEqual(seen["terminal"], "FileNotFoundError")
                # A task that asks for no screen is handed none.
                self.assertNotIn("WAYLAND_DISPLAY", seen["env"])
                # The task's own command records the outcome, and the window
                # it ran in stays for a command outside to close.
                self.assertEqual(seen["complete"][0], 0, seen["complete"])
                status = self.call("status", "--id", record["id"])
                self.assertEqual((status["state"], status["completion"]["outcome"], status["cleanup"]),
                                 ("completed", "succeeded", None))
                self.assertIn(record["terminal"]["window"], self.task_windows())
                self.assertEqual(json.loads(task.read_text()), status)
                inputs = next((Path(self.env["HOME"]) / ".cache/kendex/pi-sign-in").iterdir())
                self.assertTrue((inputs / "grants.json").is_file())
                closed = self.call("complete", "--id", record["id"], "--outcome", "failed")
                self.assertEqual((closed["completion"]["outcome"], closed["cleanup"]["state"]), ("succeeded", "done"))
                self.assertEqual(self.task_windows(), [self.terminal["window"]])
                for folder in (record["scratch"], inputs, task.with_suffix("")):
                    self.assertFalse(Path(folder).exists(), folder)
                self.assertEqual(Path(record["result_path"]).read_text(), "Output: from inside\n")

    def test_a_protected_copilot_task_writes_its_operation_lock(self):
        record, seen = self.protected("copilot", copilot_lock=True)
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["copilot_store"], {"lock": "done", "store": "OSError"})
        locks = self.accounts["copilot"] / "session-state/.session-operation-locks"
        self.assertEqual((locks / (record["id"] + ".lock")).read_text(), "task lock")
        self.assertEqual(seen["complete"][0], 0, seen["complete"])
        closed = self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        self.assertEqual(closed["cleanup"]["state"], "done")

    def test_a_task_without_a_work_folder_only_reads_the_home(self):
        self.results = self.home / "results"
        added = self.home / "projects/notes"
        added.mkdir(parents=True)
        record, seen = self.protected("claude", "--write", added, cwd="", read=(self.home / "kendex.settings.toml",),
                                      write=(self.home, added.parent, added, self.results))
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual((seen["cwd"], seen["complete"][0]), (str(self.home), 0))
        self.assertEqual(seen["read"], {str(self.home / "kendex.settings.toml"): "done"})
        self.assertEqual(seen["write"], {str(self.home): "OSError", str(added.parent): "OSError",
                                         str(added): "done", str(self.results): "done"})
        self.assertEqual(seen["scratch"], "done")

    def test_a_task_commits_in_an_added_repository(self):
        # The repository's own folder holds its history, and the user's Git
        # settings name who commits.
        identity = self.root / "login/.config/git/config"
        identity.parent.mkdir(parents=True)
        identity.write_text("[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n")
        repository = self.root / "second repository"
        git = lambda *words: subprocess.run(["git", "-C", str(repository), *words], env=self.env, check=True,
                                            capture_output=True, text=True).stdout
        repository.mkdir()
        # Made without hooks, as from a template of the user's own.
        for words in (("init", "-q", "--template="), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false"),
                      ("commit", "-qm", "First", "--allow-empty"),
                      ("-c", "protocol.file.allow=always", "submodule", "add", "-q", repository, "nested"),
                      ("commit", "-qm", "First", "--amend"), ("worktree", "add", "-q", self.root / "linked")):
            git(*map(str, words))
        store, linked = repository / ".git", self.root / "linked"
        held = [store / name for name in ("hooks", "config", "config.worktree", "commondir", "worktrees/linked", "modules/nested")]
        settings = held[1].read_text()
        status = lambda: [git("-C", str(checkout), "status", "--porcelain") for checkout in (repository, linked)]
        self.assertEqual(status(), ["", ""])
        record, seen = self.protected("codex", "--write", repository, cwd="", commit=repository,
                                      write=(*held, store, repository), move=(*held, store))
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["commit"][:2], [[0, ""], [0, ""]])
        self.assertEqual([ran[0] for ran in seen["commit"][2:]], [128, 128], seen["commit"][2:])
        self.assertEqual(git("log", "--format=%an %s", "inside"), "Fixture From inside\nFixture First\n")
        self.assertEqual(seen["write"], {**{str(path): "OSError" for path in held}, str(store): "done", str(repository): "done"})
        self.assertEqual(seen["move"], {str(path): "OSError" for path in (*held, store)})
        # A linked checkout's settings stand in the main repository, and a
        # file names the place.
        self.call("cleanup", "--id", record["id"])
        record, seen = self.protected("codex", cwd=linked, write=(*held, linked / ".git", linked), move=(linked / ".git",))
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["write"], {**{str(path): "OSError" for path in (*held, linked / ".git")}, str(linked): "done"})
        self.assertEqual(seen["move"], {str(linked / ".git"): "OSError"})
        self.assertEqual((held[1].read_text(), held[2].read_text(), list(held[0].iterdir())), (settings, "", []))
        # The user's own Git works there as before, once what the task wrote
        # in each work folder is gone.
        for folder in (repository, linked):
            folder.joinpath("planted").unlink()
        self.assertEqual(status(), ["", ""])
        for words in (("commit", "-qm", "After", "--allow-empty"), ("branch", "after"),
                      ("worktree", "add", "-q", self.root / "added", "after"), ("config", "fixture.after", "yes")):
            git(*map(str, words))
        self.assertEqual((git("-C", str(self.root / "added"), "log", "-1", "--format=%s"), git("config", "fixture.after")),
                         ("After\n", "yes\n"))

    def test_a_link_a_task_left_in_a_git_folder_refuses_the_next_start(self):
        """Each link is refused by its own path until all of them are gone,
        and no start reads or makes the place one leads to."""
        repository, plain = self.root / "repository", self.root / "plain"
        for folder in (repository, plain):
            folder.mkdir()
        subprocess.run(["git", "init", "-q", str(repository)], env=self.env, check=True)
        checkouts = self.outside / "checkouts"
        checkouts.mkdir()
        files = [checkouts / "key", *(self.outside / name for name in ("config", "config.worktree", "commondir", "modules"))]
        for path in files:
            path.write_text(".\n")
        links = {repository / ".git/worktrees": checkouts, plain / ".git/hooks": self.outside / "absent",
                 **{plain / ".git" / path.name: path for path in files[1:]}}
        options = ("--write", repository, "--write", plain)
        record, seen = self.protected("codex", *options, cwd="", read=files, link=links)
        self.assertEqual(seen["read"], dict.fromkeys(map(str, files), "FileNotFoundError"))
        self.assertEqual({path: path.readlink() for path in links}, links)
        self.call("cleanup", "--id", record["id"])
        left = set(map(str, links))
        while left:
            [line] = self.protected("codex", *options, cwd="", success=False).stderr.splitlines()
            self.assertRegex(line, "grant-cause=(grant-link-changed|grant-git-commondir) ")
            path = re.search(r" path=(\S+) ", line)[1]
            left.remove(path)
            Path(path).unlink()
        record, _ = self.protected("codex", *options, cwd="")
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertFalse((self.outside / "absent").exists())

    def test_no_private_setting_reaches_a_task(self):
        # The terminal server holds what the session loaded from its private
        # settings file, and a task inherits that server's environment.
        value = "made-up value"
        settings = self.home / "kendex.settings.toml"
        settings.write_text(settings.read_text() + 'KENDEX_ENV_FILE = "config/private.env"\n')
        linked = self.outside / "linked.env"
        linked.write_text("export LINKED_KEY='%s'\n" % value)
        self.work.joinpath(".env.local").symlink_to(linked)
        private = [self.home / ".env.local", self.home / "config/private.env", self.work / "config/private.env"]
        for index, path in enumerate(private):
            path.parent.mkdir(exist_ok=True)
            path.write_text("# Fixture\nFIRST_%d_KEY='%s'; export SECOND_%d_KEY='%s'\nPATH=$PATH:/fixture\n"
                            % (index, value, index, value))
        names = ["LINKED_KEY"] + [place + "_%d_KEY" % index for index in range(3) for place in ("FIRST", "SECOND")]
        for name in (*names, "PLAIN_KEY"):
            self.tmux("set-environment", "-g", name, value)
        # A login profile exports these to the terminal itself.
        tokens = ("GH_TOKEN", "GITHUB_TOKEN", "GH_BOT_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN")
        self.root.joinpath("login/.bash_profile").write_text("".join("export %s=made-up\n" % name for name in (*tokens, "PROFILE_KEY")))
        broker = self.home / "broker"
        broker.mkdir()
        broker.joinpath("socket").write_text("")
        self.env["JARVIS_OP_DIRECTORY"] = str(broker)
        hidden = [*private, self.work / ".env.local"]
        for cwd in ("", self.home, self.work):
            with self.subTest(cwd=cwd):
                in_view = hidden[2:] if cwd == self.work else hidden
                record, seen = self.protected("claude", cwd=cwd, text=in_view, read=(broker / "socket",))
                # The first start that writes the work folder names its link.
                self.assertEqual(record["confinement"]["state"], "confined")
                self.assertEqual(seen["text"], {str(path): "" for path in in_view})
                self.assertEqual({name for name in (*names, *tokens, "PLAIN_KEY", "PROFILE_KEY") if name in seen["env"]},
                                 {"PLAIN_KEY", "PROFILE_KEY"})
                self.assertEqual(seen["read"], {str(broker / "socket"): "FileNotFoundError"})
                self.assertEqual(seen["complete"][0], 0, seen["complete"])
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        self.assertEqual([path.read_text().count(value) for path in hidden], [2, 2, 2, 1])
        # A task signs in on its account's token under a name that file sets.
        private[0].write_text("COPILOT_GITHUB_TOKEN='%s'\n" % value)
        record, seen = self.protected("copilot")
        self.assertEqual((record["confinement"], seen["env"].get("COPILOT_GITHUB_TOKEN")),
                         ({"state": "confined"}, "fixture-token"))

    def test_a_pi_task_on_the_gateway_browses_on_its_own_profile(self):
        sign_in = self.accounts["pi"] / "auth.json"
        sign_in.write_text(json.dumps({"vercel-ai-gateway": {"type": "api_key", "key": "made-up-key"}}))
        record, seen = self.protected("pi", "--model", "vercel-ai-gateway/zai/glm-5.3-fast", "--browser", text=(sign_in,))
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["env"]["PI_CODING_AGENT_DIR"], str(self.accounts["pi"]))
        self.assertIn("made-up-key", seen["text"][str(sign_in)])
        self.assertEqual((seen["env"]["JARVIS_BROWSER_PROFILE"], seen["env"]["JARVIS_BROWSER_PORT"]),
                         (record["scratch"] + "/browser", "0"))
        self.assertEqual((seen["scratch"], seen["complete"][0]), ("done", 0))

    def test_a_task_cannot_write_a_record(self):
        # Commands outside act on what these records say.
        first, _ = self.protected("claude", complete=None)
        _, seen = self.protected("codex", complete=None,
                                 write=(self.tasks, self.tasks / "launches", self.record_path.parent,
                                        self.tasks / first["id"]))
        self.assertEqual(set(seen["write"].values()) - {"OSError", "FileNotFoundError"}, set(), seen["write"])

    def test_the_sweep_closes_a_task_that_recorded_its_own_outcome(self):
        for outcome, cleaned, state in (("succeeded", True, "done"), ("failed", False, "kept")):
            with self.subTest(outcome=outcome):
                record, seen = self.protected("claude", complete=outcome)
                self.assertEqual(seen["complete"][0], 0, seen["complete"])
                self.assertEqual(self.call("cleanup", "--expired"),
                                 {"cleaned": [record["id"]] if cleaned else [], "kept": []})
                self.assertEqual(self.task_windows(), [self.terminal["window"]])
                self.assertEqual(self.call("status", "--id", record["id"])["cleanup"]["state"], state)
                self.assertEqual(Path(record["scratch"]).exists(), not cleaned)

    def test_an_outcome_the_task_planted_is_not_followed(self):
        # The task writes that folder, and commands outside read it under
        # the record's lock: a pipe or a link there ends nothing.
        record, _ = self.protected("claude", complete=None)
        outcome = self.tasks / record["id"] / "own/outcome"
        self.outside.joinpath("word").write_text("succeeded")
        for name, plant in (("pipe", lambda: os.mkfifo(outcome)),
                            ("link", lambda: outcome.symlink_to(self.outside / "word")),
                            ("word", lambda: outcome.write_text("cancelled"))):
            with self.subTest(planted=name):
                plant()
                self.assertIsNone(self.call("status", "--id", record["id"])["completion"])
                outcome.unlink()

    def test_the_screen_is_handed_only_to_a_task_that_asks(self):
        runtime = self.root / "runtime"
        runtime.mkdir()
        self.env["XDG_RUNTIME_DIR"] = str(runtime)
        screen, bus = runtime / "fixture-wayland", runtime / "bus"
        for name in (screen, bus):
            # A path past a socket's length binds through its folder's descriptor.
            folder = os.open(runtime, os.O_RDONLY)
            with socket.socket(socket.AF_UNIX) as server:
                server.bind("/proc/self/fd/%d/%s" % (folder, name.name))
            os.close(folder)
        _, unasked = self.protected("codex", read=(screen,))
        self.assertEqual(unasked["read"], {str(screen): "FileNotFoundError"})
        for options in (("--desktop",), ("--browser",)):
            with self.subTest(options=options):
                record, seen = self.protected("codex", *options, read=(screen, bus))
                self.assertEqual(record["confinement"]["state"], "confined")
                # The runtime folder holds the session bus beside the screen.
                self.assertEqual(seen["read"], {str(screen): "done", str(bus): "FileNotFoundError"})
                self.assertEqual((seen["env"].get("WAYLAND_DISPLAY"), seen["env"].get("DISPLAY")),
                                 ("fixture-wayland", ":fixture"))
                self.call("cleanup", "--id", record["id"])

    def test_a_task_reads_its_own_account_alone_in_the_folders_it_reads(self):
        folders = {"claude": self.root / "login/.agents/skills", "codex": self.root / "given"}
        signed_in, notes = [], []
        for harness, folder in folders.items():
            folder.mkdir(parents=True)
            notes.append(folder / "note.md")
            notes[-1].write_text("")
            self.accounts[harness] = self.plant(harness, 5, folder / "account")
            signed_in.append(self.accounts[harness] / {"claude": ".credentials.json", "codex": "auth.json"}[harness])
        self.configure()
        for harness, own in (("copilot", None), *zip(folders, signed_in)):
            with self.subTest(harness=harness):
                record, seen = self.protected(harness, "--input", folders["codex"], read=(*notes, *signed_in))
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.assertEqual({path for path, found in seen["read"].items() if found == "done"},
                                 {str(path) for path in (*notes, own) if path})
                self.assertEqual(seen["complete"][0], 0, seen["complete"])

    def test_a_claude_task_keeps_a_narrow_sign_in_until_the_launch_ends(self):
        account = self.accounts["claude"]
        sign_in = account / ".credentials.json"
        measured_time = sign_in.stat().st_mtime_ns
        planted = json.loads(sign_in.read_text())
        planted["otherService"] = {"token": "separate"}
        expected = {"claudeAiOauth": {key: planted["claudeAiOauth"][key]
                                    for key in ("accessToken", "expiresAt", "subscriptionType")}}
        sibling = account / "account-note"
        sibling.write_text("outside the task's view")
        other_project = account / "projects/-another-project"
        for folder in (other_project, account / "file-history/another-session"):
            folder.mkdir(parents=True)
            (folder / "saved").write_text("another session")
        for ending in ("complete", "cleanup", "failed-start"):
            with self.subTest(ending=ending):
                sign_in.write_text(json.dumps(planted))
                os.utime(sign_in, ns=(measured_time, measured_time))
                work = self.root / ending
                work.mkdir()
                before = {task["id"] for task in self.saved_tasks()}
                started = ending != "failed-start"
                launched = self.protected("claude", claude_view=True, exit_on_start=not started,
                                          complete="succeeded" if started else None, success=started,
                                          cwd=work, read=(other_project / "saved",))
                record, = [task for task in self.saved_tasks() if task["id"] not in before]
                private = self.tasks / record["id"]
                if started:
                    _, seen = launched
                    copies = [path for path in private.rglob(".credentials.json") if not path.is_symlink()]
                    original = [json.loads(path.read_text()) for path in copies]
                    renewed = json.loads(sign_in.read_text())
                    renewed["claudeAiOauth"]["accessToken"] = "renewed"
                    fresh = account / "fresh"
                    fresh.write_text(json.dumps(renewed))
                    fresh.replace(sign_in)
                    after_renewal = [json.loads(path.read_text()) for path in copies]
                    closed = self.call(ending, "--id", record["id"],
                                       *(("--outcome", "succeeded") if ending == "complete" else ()))
                else:
                    self.assertEqual(record["failure"]["reason"], "native-exited")
                    seen = json.loads((self.work / "report.json").read_text())
                    closed = record
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.assertEqual(closed["cleanup"]["state"], "done")
                self.assertFalse(private.exists(), private)
                self.assertEqual((seen["sign_in"], seen["account_entries"]), (expected, [".credentials.json"]))
                self.assertEqual(seen["read"][str(other_project / "saved")], "FileNotFoundError")
                if started:
                    self.assertEqual((original, after_renewal), ([expected], [expected]))
        self.assertEqual(len(list(account.glob("projects/*/own.jsonl"))), 3)
        self.assertFalse((other_project / "own.jsonl").exists())

    def test_a_folder_that_cannot_be_added_refuses_before_a_window_opens(self):
        rows = ((self.root / "absent", "path-missing"), (self.task_file, "path-missing"),
                (self.root / "login", "lane-writable-home"), (self.accounts["codex"], "lane-writable-seat"),
                (self.root, "lane-writable-home"),
                (Path(self.terminal["server"]).parent, "grant-terminal-server"),
                (self.root / "login/.cache/kendex", "grant-controller-sign-in-overlap"))
        rows[-1][0].mkdir(parents=True)
        for path, reason in rows:
            with self.subTest(path=path):
                refused = self.protected("claude", "--write", path, success=False)
                self.assertIn("refused=" + reason, refused.stderr)
                self.assertIn(str(path), refused.stderr)
                self.assertEqual(self.task_windows(), [self.terminal["window"]])

    def test_a_tasks_writable_folders_stay_outside_the_controller_records(self):
        state = Path(self.env["XDG_STATE_HOME"])
        results = self.results
        for option, added, cwd, destination, blocked in (
            ("--write", ("--write", state), self.work, results, state),
            ("--cwd", (), state, results, state),
            ("--result-file", (), self.work, self.tasks, self.tasks),
        ):
            with self.subTest(option=option):
                self.results = destination
                windows = self.task_windows()
                refused = self.protected("claude", *added, cwd=cwd, success=None)
                self.assertEqual(self.task_windows(), windows, refused.stderr)
                self.assertEqual(refused.returncode, 1, refused.stderr)
                self.assertIn("refused=grant-task-records-overlap", refused.stderr)
                self.assertIn(str(blocked), refused.stderr)
        self.results = results
        record, _ = self.protected("claude", cwd="")
        self.assertEqual(record["confinement"], {"state": "confined"})

    def test_a_task_refuses_paths_it_cannot_protect(self):
        stray = self.outside / "state.sqlite"
        stray.write_text("")
        linked = self.plant("codex", 5, self.root / "linked-codex")
        linked.joinpath("state_5.sqlite").symlink_to(stray)
        accounts = {}
        for harness, entry, target in (("codex", "config.toml", self.outside / "absent"), ("codex", "skills", "/dev/shm"),
                                       ("claude", "hooks", self.outside / "absent"), ("claude", "skills", "/dev/shm")):
            account = self.plant(harness, 5, self.root / (harness + "-" + entry))
            account.joinpath(entry).symlink_to(target)
            accounts[harness, entry] = account
        for strict in (False, True):
            if strict:
                self.refuse_unprotected()
            for harness, account, options, cause, path in (
                ("codex", linked, (), "linked-seat", linked / "state_5.sqlite"),
                # A broken link at an entry the harness needs, and a link to a place no start shows.
                ("codex", accounts["codex", "config.toml"], (), "config-unreadable", accounts["codex", "config.toml"] / "config.toml"),
                ("codex", accounts["codex", "skills"], (), "linked-seat", accounts["codex", "skills"] / "skills"),
                ("claude", accounts["claude", "hooks"], (), "grant-link-unreadable", accounts["claude", "hooks"] / "hooks"),
                ("claude", accounts["claude", "skills"], (), "grant-source-overlap", "/dev/shm"),
                ("claude", None, ("--cwd", self.root / "login"), "lane-writable-home", self.root / "login"),
            ):
                with self.subTest(cause=cause, path=path, strict=strict):
                    windows = self.task_windows()
                    reply = self.protected(harness, *options, account=account, success=False)
                    [line] = reply.stderr.splitlines()
                    self.assertIn("refused=grant-project-input", line)
                    self.assertIn("grant-cause=" + cause, line)
                    self.assertIn(str(path), line)
                    self.assertIn("fix=", line)
                    self.assertEqual(self.task_windows(), windows)

    def assert_second_start_refused(self, place, path, cause, account=None, harness="codex", options=()):
        """A protected start ends, PLACE changes PATH, and the next start on
        the same folders is refused in one line with no window opened."""
        record, seen = self.protected(harness, *options, account=account)
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual(seen["env"]["AGENT_RUNTIME_CONFINED"], "1")
        self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        place()
        windows = self.task_windows()
        # A start that goes on stays running, so the exit alone tells it apart.
        reply = self.protected(harness, *options, account=account, complete=None, success=None)
        self.assertEqual(reply.returncode, 1, "the second start went on: " + reply.stdout)
        [line] = reply.stderr.splitlines()
        self.assertIn("refused=grant-project-input ", line)
        self.assertIn("grant-cause=" + cause, line)
        self.assertIn("path=" + str(path) + " ", line)
        self.assertRegex(line, r"fix=\S")
        self.assertEqual(self.task_windows(), windows)
        self.assertFalse((self.work / "report.json").exists())

    def test_a_second_start_is_refused_over_the_private_settings_file(self):
        path = self.work / ".env.local"
        self.assert_second_start_refused(lambda: path.symlink_to(self.root / "absent"), path, "lane-settings-unread")

    def test_a_second_start_is_refused_over_the_git_entry(self):
        path = self.work / ".git"
        self.assert_second_start_refused(lambda: path.symlink_to(path), path, "io-failed")

    def test_a_second_start_is_refused_over_the_common_git_folder_file(self):
        path = self.work / ".git/commondir"

        def place():
            path.parent.mkdir()
            path.write_text("other\n")
        self.assert_second_start_refused(place, path, "grant-git-commondir")

    def test_a_second_start_is_refused_over_an_account_entry(self):
        stored = self.outside / "state.sqlite"
        stored.write_text("")
        account = self.plant("codex", 5, self.root / "second-codex")
        path = account / "state_5.sqlite"
        self.assert_second_start_refused(lambda: path.symlink_to(stored), path, "linked-seat", account)

    def test_a_second_start_is_refused_over_each_path_its_launch_names(self):
        """A link that stands at a named path of a folder an earlier task
        wrote is refused by that path, and nothing is made behind it. The
        owner's own link at a path outside each such folder works. A deeper
        link whose path goes on through the owner's recorded link, and ends
        outside, is refused the same way."""
        note, folder = self.outside / "note.md", self.outside / "folder"
        note.write_text("fixture\n")
        folder.mkdir()
        self.work.joinpath("own").symlink_to(self.outside)
        self.work.joinpath("deep").mkdir()
        record, seen = self.protected("codex", read=(note,))
        self.assertEqual(seen["read"], {str(note): "FileNotFoundError"})
        self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        task_file, results = self.task_file, self.results

        def start(option, path, **launch):
            self.task_file, self.results = task_file, results
            options = ()
            if option == "--task-file":
                self.task_file = path
            elif option == "--result-file":
                self.results = path / "new"
            elif option == "--cwd":
                launch["cwd"] = path
            else:
                options = (option, path)
            return self.protected("codex", *options, **launch)

        rows = (("--task-file", note), ("--input", note), ("--result-file", folder), ("--cwd", folder), ("--write", folder))
        named = [(option, self.work / ("named" + option), target) for option, target in rows]
        named += [(option, self.work / "deep" / ("named" + option), Path("../own") / target.name) for option, target in rows]
        for option, link, target in named:
            with self.subTest(option=option, folder=link.parent.name):
                link.symlink_to(target)
                windows = self.task_windows()
                reply = start(option, link, complete=None, success=None)
                self.assertEqual(reply.returncode, 1, "the second start went on: " + reply.stdout)
                line = " ".join(reply.stderr.splitlines())
                self.assertIn("grant-link-changed", line)
                self.assertIn("path=" + str(link) + " ", line)
                self.assertRegex(line, r"fix=\S")
                self.assertEqual(self.task_windows(), windows)
                self.assertFalse((self.work / "report.json").exists())
                self.assertEqual(list(folder.iterdir()), [])
                link.unlink()
        for option, target in rows:
            with self.subTest(own=option):
                link = self.root / ("own" + option)
                link.symlink_to(target)
                record, _ = start(option, link)
                self.assertEqual(record["confinement"]["state"], "confined")
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")

    def task_program(self, name, text=PROTECTED):
        """NAME in a folder the task can write, first on PATH."""
        path = self.work / "tools" / name
        path.parent.mkdir(exist_ok=True)
        path.write_text(text)
        path.chmod(0o755)
        if str(path.parent) not in self.env["PATH"].split(os.pathsep):
            self.env["PATH"] = str(path.parent) + os.pathsep + self.env["PATH"]
        return path

    def program(self, old, new):
        """The harness program with OLD replaced."""
        self.assertEqual(PROTECTED.count(old), 1)
        return PROTECTED.replace(old, new)

    def old_claude(self):
        return self.program("2.1.358 (Claude Code)", "1.0.0 (Claude Code)")

    def failing(self):
        return self.program('if "--version" in words:\n', 'if "--version" in words:\n    sys.exit(3)\n')

    def test_a_second_start_is_refused_over_an_old_program_in_a_task_folder(self):
        path = self.task_program("claude")
        self.assert_second_start_refused(lambda: path.write_text(self.old_claude()), path, "claude-project-version",
                                         harness="claude")

    def test_a_second_start_is_refused_over_a_failed_program_in_a_task_folder(self):
        path = self.task_program("codex")
        # A launch passes a failed program over for the next one on PATH.
        self.bin.joinpath("codex").unlink()
        self.assert_second_start_refused(lambda: path.write_text(self.failing()), path,
                                         "harness-binary-unavailable-in-view")

    def test_a_second_start_is_refused_over_a_program_s_helper_in_a_task_folder(self):
        helper = self.task_program("fixture-helper", "#!/bin/sh\nexit 0\n")
        self.bin.joinpath("codex").write_text(self.program(
            'if "--version" in words:\n', 'if "--version" in words:\n    subprocess.run(["fixture-helper"], check=True)\n'))
        self.assert_second_start_refused(lambda: helper.write_text("#!/bin/sh\nexit 3\n"), helper.parent,
                                         "harness-binary-unavailable-in-view")

    def test_a_second_start_is_refused_over_a_gone_program_folder(self):
        path = self.task_program("claude")
        self.bin.joinpath("claude").write_text(self.old_claude())
        self.assert_second_start_refused(lambda: shutil.rmtree(path.parent), path.parent, "claude-project-version",
                                         harness="claude")

    def test_a_second_start_is_refused_over_a_copilot_program_in_a_task_folder(self):
        # The computer's own Copilot starts first: its help runs outside the wrapper.
        folder = self.work / "tools"
        self.env["PATH"] = str(folder) + os.pathsep + self.env["PATH"]
        self.assert_second_start_refused(lambda: self.task_program("copilot"), folder / "copilot",
                                         "copilot-capability-unread", harness="copilot")

    def test_a_second_start_is_refused_over_a_wrapper_in_a_task_folder(self):
        path = self.task_program("fixture-tool", "#!/bin/sh\n").with_name("bwrap")
        self.assert_second_start_refused(lambda: self.task_program("bwrap", "#!/bin/sh\nexit 1\n"), path,
                                         "confinement-unavailable")

    def test_a_second_start_is_refused_over_a_manager_s_settings_in_a_task_folder(self):
        # A harness installed through mise is a link of mise, whose settings name the program.
        places = [Path(self.env["XDG_CONFIG_HOME"]) / "mise", *(Path(self.env["HOME"], name) for name in ("mise", ".mise"))]
        mise = self.root / "manager/mise"
        for name, text in (("current", PROTECTED), ("older", self.old_claude())):
            program = self.root / name / "claude"
            program.parent.mkdir()
            program.write_text(text)
            program.chmod(0o755)
        mise.parent.mkdir()
        mise.write_text('#!/bin/sh\ncat "$XDG_CONFIG_HOME/mise/$2" "$HOME/mise/$2" "$HOME/.mise/$2" 2>/dev/null || true\n')
        mise.chmod(0o755)
        self.bin.joinpath("claude").unlink()
        self.bin.joinpath("claude").symlink_to(mise)
        for settings in places:
            with self.subTest(settings=settings.name):
                settings.mkdir(parents=True)
                settings.joinpath("claude").write_text(str(self.root / "current/claude"))
                self.assert_second_start_refused(
                    lambda: settings.joinpath("claude").write_text(str(self.root / "older/claude")), settings,
                    "claude-project-version", harness="claude", options=("--write", settings))
                settings.joinpath("claude").unlink()

    def test_a_failed_program_of_the_computer_keeps_its_fallback(self):
        # An interpreter the protected view does not show.
        hidden = self.outside / "python"
        hidden.symlink_to(sys.executable)
        for harness, text, cause in (("claude", self.old_claude(), "claude-project-version"),
                                     ("codex", self.program("#!" + sys.executable, "#!" + str(hidden)),
                                      "harness-binary-unavailable-in-view")):
            with self.subTest(harness=harness):
                self.bin.joinpath(harness).write_text(text)
                record, seen = self.protected(harness, complete=None)
                self.assertEqual((record["state"], record["confinement"]["state"], record["confinement"]["cause"]),
                                 ("running", "unconfined", cause))
                self.assertNotIn("AGENT_RUNTIME_CONFINED", seen["env"])

    def test_a_program_that_fails_on_its_own_refuses_the_start(self):
        # Its exit tells nothing of the computer: the next start can pass.
        program = self.bin / "codex"
        program.write_text(self.failing())
        windows = self.task_windows()
        [line] = self.protected("codex", success=False).stderr.splitlines()
        self.assertIn("refused=grant-project-input ", line)
        self.assertIn("grant-cause=harness-binary-unavailable-in-view", line)
        self.assertIn("path=" + str(program) + " ", line)
        self.assertIn("exit status: 3", line)
        self.assertRegex(line, r"fix=\S")
        self.assertEqual(self.task_windows(), windows)

    def installed_home(self):
        """The home's own installation, which starts its tasks."""
        skills = self.home / ".agents/skills"
        install(skills)
        self.script = skills / "jarvis/scripts/task"
        return skills

    def test_a_task_in_the_home_cannot_change_what_starts_the_next_one(self):
        skills = self.installed_home()
        # A linked package, and links that lead back to where they stand.
        package = self.root / "package"
        package.mkdir()
        package.joinpath("again").symlink_to(package)
        skills.joinpath("linked").symlink_to(package)
        skills.joinpath("itself").symlink_to(skills)
        settings = [self.home / name for name in ("kendex.settings.toml", ".kendex", ".env.local")]
        text = settings[0].read_text()
        for start in range(2):
            with self.subTest(start=start):
                record, seen = self.protected("codex", cwd=self.home, move=(skills, skills.parent, *settings),
                                              write=(skills / "jarvis/scripts/task", skills, *settings, skills.parent))
                self.assertEqual(record["confinement"], {"state": "confined"})
                self.assertEqual(seen["write"], {**dict.fromkeys(map(str, (skills / "jarvis/scripts/task", skills, *settings)), "OSError"),
                                                 str(skills.parent): "done"})
                self.assertEqual(seen["move"], dict.fromkeys(map(str, (skills, skills.parent, *settings)), "OSError"))
                self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        self.assertEqual((settings[0].read_text(), list(settings[1].iterdir()), settings[2].read_text()), (text, [], ""))

    def test_a_task_changes_the_skills_and_settings_of_another_repository(self):
        self.installed_home()
        skills, settings = self.work / ".agents/skills", self.work / "kendex.settings.toml"
        skills.mkdir(parents=True)
        settings.write_text("[env]\n")
        record, seen = self.protected("codex", write=(skills, settings))
        self.assertEqual((record["confinement"], seen["write"]),
                         ({"state": "confined"}, {str(skills): "done", str(settings): "done"}))

    def test_a_task_refuses_a_held_program_it_could_still_change(self):
        skills = self.installed_home()
        link, settings = skills / "fixture-skill", self.home / ".kendex"
        package = self.root / "package"
        package.mkdir()
        package.joinpath("inner").symlink_to(self.work)

        def relink(target):
            link.unlink()
            link.symlink_to(target)
        for name, place, options, path in (
            ("folder inside", lambda: None, ("--write", skills / "orch"), skills / "orch"),
            ("linked skill", lambda: link.symlink_to(self.work), (), link),
            ("linked skill around a folder", lambda: relink(self.root), (), link),
            ("link in a linked skill", lambda: relink(package), (), package / "inner"),
            ("linked settings", lambda: (link.unlink(), settings.symlink_to(self.outside)), (), settings),
        ):
            with self.subTest(held=name):
                place()
                windows = self.task_windows()
                [line] = self.protected("codex", *options, cwd=self.home, success=False).stderr.splitlines()
                self.assertIn("refused=grant-project-input ", line)
                self.assertIn("grant-cause=grant-program-unheld", line)
                self.assertIn("path=" + str(path) + " ", line)
                self.assertRegex(line, r"fix=\S")
                self.assertEqual(self.task_windows(), windows)

    def test_a_pi_account_pair_without_a_protected_home_keeps_its_fallback(self):
        account = self.accounts["claude"]
        record, seen = self.protected("pi", "--model", "pi-claude/standard", account=account, complete=None)
        self.assertEqual((record["state"], record["confinement"]["state"], record["confinement"]["cause"]),
                         ("running", "unconfined", "grant-home"))
        self.assertNotIn("AGENT_RUNTIME_CONFINED", seen["env"])
        self.assertEqual(seen["env"]["DISPLAY"], ":fixture")
        self.refuse_unprotected()
        windows = self.task_windows()
        refused = self.protected("pi", "--model", "pi-claude/standard", account=account, success=False)
        self.assert_unprotected_refused(refused, "grant-home")
        self.assertEqual(self.task_windows(), windows)

    def test_a_task_without_a_browser_takes_the_closed_network(self):
        # The launcher may be denied a user namespace before it reaches pasta.
        self.bin.joinpath("pasta").write_text("#!/bin/sh\nexit 1\n")
        self.bin.joinpath("pasta").chmod(0o755)
        self.env["ORCH_LANE_NETWORK"] = "closed"
        refused = self.protected("codex", "--desktop", success=False)
        self.assertIn("refused=confinement-unavailable", refused.stderr)
        self.assertRegex(refused.stderr, r"confinement-unavailable cause=(?:pasta-failed|launcher-userns-off)(?:\s|$)")
        self.assertEqual(self.task_windows(), [self.terminal["window"]])
        record, _ = self.protected("codex", "--browser")
        self.assertEqual(record["confinement"], {"state": "confined"})


# The rows of the unprotected world stay there.
for _name in dir(TaskContract):
    if _name.startswith("test_"):
        setattr(ProtectedTaskContract, _name, ProtectedTaskContract.__dict__.get(_name))


@herdr_row_class
class HerdrTaskContract(TaskContract):
    """A task beside a controller adopted in a terminal of a private Herdr
    core: the task opens on that core."""

    def open_controller(self):
        self.core = PrivateHerdr(self.env)
        self.addCleanup(self.core.stop)
        self.env = self.core.env
        # A process the kernel names claude, at rest on its terminal.
        stub = self.root / "controller/claude"
        stub.parent.mkdir()
        stub.write_text("#!/bin/sh\nread -r _\n")
        stub.chmod(0o755)
        address = self.core.engine("run", "--json", "--bg", "--keep", "--cwd", str(self.home), "--", str(stub))["address"]
        pid = self.core.detail(address)["pid"]
        deadline = time.monotonic() + 10
        while Path("/proc/%d/comm" % pid).read_text().strip() != "claude":
            self.assertLess(time.monotonic(), deadline, "the controller stub never ran")
            time.sleep(0.02)
        self.fleet.write_text('{"intents":[]}')
        adopted = subprocess.run([str(self.skills / "agent-runtime/scripts/agent-runtime"), "controller", "adopt",
                                  "--record", str(self.fleet), "--terminal", address, "--harness", "claude"],
                                 env=self.env, cwd=self.home, capture_output=True, text=True, timeout=120)
        self.assertEqual(adopted.returncode, 0, adopted.stdout + adopted.stderr)
        return dict(server=self.core.id, session=address, window=address, pane=address)

    def task_windows(self):
        return self.core.live()

    def tmux(self, *args):
        """A row's read of the windows beside the controller, answered on the
        core: each live terminal stands for a window, its address for the
        window id. Any other tmux command has no Herdr counterpart."""
        if args[0] != "list-windows":
            raise AssertionError("tmux-only: " + " ".join(args))
        assert args[args.index("-F") + 1] == "#{window_id}", args
        return SimpleNamespace(stdout="".join(address + "\n" for address in self.core.live()))

    def test_a_task_whose_harness_is_lost_keeps_its_terminal_named(self):
        # The failure it stops: a kept Herdr terminal that recovered another
        # program after its task's harness was lost, read as closed, so
        # complete drops the launch record and the live terminal is left
        # with nothing that names it.
        record = self.launch("codex")
        self.acknowledgement(record)
        address = record["terminal"]["pane"]
        harness = self.core.detail(address)["pid"]
        os.kill(harness, signal.SIGKILL)
        deadline = time.monotonic() + 10
        while self.core.detail(address)["pid"] in (None, harness):
            self.assertLess(time.monotonic(), deadline, "the kept terminal never recovered a program")
            time.sleep(0.05)
        task_path = self.record_path.parent / "tasks" / (record["id"] + ".json")
        launch = task_path.parent / "launches" / task_path.name
        # Status settles the lost harness as an ended one.
        status = self.call("status", "--id", record["id"])
        self.assertEqual((status["state"], (status.get("failure") or {}).get("reason")), ("failed", "controller-ended"))
        # The expiry sweep inside retention, and then complete, each refuse
        # by name: neither stamps the terminal closed nor drops its record.
        for verb in (("cleanup", "--expired"), ("complete", "--id", record["id"], "--outcome", "failed")):
            refused = self.call(*verb, success=False)
            self.assertIn("refused=hc-program-mismatch id=" + record["id"], refused.stderr)
            self.assertIn(address, refused.stderr)
            self.assertIsNone(json.loads(task_path.read_text()).get("terminal_closed_at"))
            self.assertIsNone(self.call("status", "--id", record["id"])["cleanup"])
            self.assertTrue(launch.is_file())
            self.assertIn(address, self.core.live())


# Rows whose surface is tmux's alone: their tmux run is the proof.
HERDR_TASK_SKIPS = {
    "test_cleanup_front_window": "tmux-only: a session's front window; a Herdr terminal is attached on its own",
    "test_no_task_window_takes_the_live_window_name": "tmux-only: tmux window names and their format strings",
    "test_a_task_whose_server_ended_reads_controller_ended":
        "tmux-only: a tmux server that ended or whose socket another server took",
    "test_expiry_preserves_a_live_task_after_a_terminal_timeout":
        "tmux-only fault: a stopped tmux server that cannot answer the identity probe",
    "test_expired_failed_task_scratch_is_removed_and_results_are_kept":
        "tmux-only: a person closing a task's window; a guarded Herdr terminal recovers its program",
    "test_an_unconfirmed_close_keeps_the_cleanup_pending": "tmux-only fault: the planted close refusal is tmux's kill-window",
    "test_expired_launch_retains_rollback_ownership": "tmux-only fault: the planted close refusal is tmux's kill-window",
    "test_automatic_pick_reads_a_renewal_from_the_same_tmux_server": "tmux-only: both picks run under its persistent environment",
    "test_regression_controls": "host-neutral, runs on tmux",
    "test_launch_directory_control": "host-neutral, runs on tmux",
    "test_browser_profile_control": "host-neutral, runs on tmux",
    "test_a_short_task_is_judged_up_to_the_wall_and_on_its_projected_wall":
        "host-neutral: the account judge's seat read; the row seats the tmux record's harness identity",
}
for _name, _reason in HERDR_TASK_SKIPS.items():
    setattr(HerdrTaskContract, _name, unittest.skip(_reason)(getattr(TaskContract, _name)))


class HerdrProtectedTaskContract(ProtectedTaskContract, HerdrTaskContract):
    """A protected task beside a controller on a private Herdr core, whose
    launch prepares its start by a route of its own."""

    def test_a_protected_task_ends_on_its_herdr_core(self):
        beside = self.task_windows()
        record, seen = self.protected("claude", write=(self.home,))
        address = record["terminal"]["pane"]
        self.assertEqual(record["confinement"], {"state": "confined"})
        self.assertEqual((seen["env"]["AGENT_RUNTIME_CONFINED"], seen["write"]), ("1", {str(self.home): "OSError"}))
        self.assertEqual(seen["terminal"], "FileNotFoundError")
        self.assertEqual(seen["complete"][0], 0, seen["complete"])
        self.assertIn(address, self.task_windows())
        closed = self.call("complete", "--id", record["id"], "--outcome", "succeeded")
        self.assertEqual((closed["completion"]["outcome"], closed["cleanup"]["state"]), ("succeeded", "done"))
        self.assertEqual(self.task_windows(), beside)


for _name in {*dir(ProtectedTaskContract), *dir(HerdrTaskContract)}:
    if _name.startswith("test_"):
        setattr(HerdrProtectedTaskContract, _name, None)


@unittest.skipUnless(sys.platform == "linux", "only Linux asks orch for task grants")
class UnbuiltOrchTaskProtection(unittest.TestCase):
    def test_task_refuses_when_an_unbuilt_orch_needs_a_tool_in_a_writable_folder(self):
        from unittest.mock import patch

        lib = SKILLS / "jarvis/scripts/lib"
        with patch.object(sys, "path", [str(lib), *sys.path]), \
                patch.dict(os.environ, JARVIS_BASH=os.environ["JARVIS_TEST_BASH"]):
            task = runpy.run_path(str(lib / "task.py"))
        unavailable = SimpleNamespace(stdout="",
                                      stderr="orch-runtime: setup-required fixture\n"
                                             "orch-runtime-fetch: fetch-unavailable cause=tool-missing tool=fixture-tool\n")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home, account = root / "home", root / "account"
            for name, harness, entry, folder, added in (
                    ("relative", "pi", "tools", home / "tools", True),
                    ("empty", "pi", "", home, True),
                    ("claude", "claude", str(account / "plans"), account / "plans", False),
                    ("copilot", "copilot", str(account / "session-state"), account / "session-state", False)):
                with self.subTest(name=name), patch.dict(os.environ, PATH=entry):
                    private = root / name
                    fixture = SimpleNamespace(home=str(home), private=private, own=private / "own",
                                              path=root / "records/tasks/task.json", deadline=time.monotonic() + 10,
                                              run=lambda *args, **kwargs: unavailable, write=lambda record: None)
                    record = {"id": name, "cwd": str(home), "account": str(account), "inputs": [],
                              "result_path": str(root / "results/output"), "task_file": str(root / "brief"),
                              "scratch": str(root / "scratch")}
                    with self.assertRaises(task["Refusal"]) as caught:
                        task["Task"].protection(fixture, record, {"harness": harness, "model": None},
                                                SimpleNamespace(cwd=None, browser=True, desktop=False),
                                                [str(folder)] if added else [], [], {"host": "herdr"})
                    self.assertEqual(caught.exception.reason, "grant-project-input")
                    self.assertEqual(dict(word.split("=", 1) for word in caught.exception.detail.split()[:2]),
                                     {"path": str(folder / "fixture-tool"), "grant-cause": "grants-unread"})


if __name__ == "__main__":
    if os.environ.get("WORKER_NAMESPACE_EVIDENCE_SUITE") == "skills/jarvis/tests/task.test.sh":
        hosts = runpy.run_path(str(ROOT / "skills/orch/tests/lib/lane-host-ssh-tests.py"))
        hosts["run_required_worker_fixture"](
            TaskContract("test_worker_task_result_and_cancel_stay_bound_to_the_assignment")
        )
    unittest.main()
