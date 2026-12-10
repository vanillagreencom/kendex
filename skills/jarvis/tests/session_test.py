"""Contract rows use real tmux, or a private Herdr core, and the real identity carrier, with CLI fixtures."""
import atexit
import fcntl
import contextlib
import hashlib
import io
import json
import os
import re
from pathlib import Path
import shutil
import signal
import struct
import termios
import threading
from fixtures.harness import native_launcher
from fixtures.runtime_cache import AGENT_RUNTIME_CACHE
import shlex
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
import runpy
from unittest.mock import patch
from fixtures.tmux_scope import SCOPE, isolate, reached_through_path
isolate()


ROOT = Path(__file__).resolve().parents[3]
SKILLS = Path(os.environ.get("JARVIS_TEST_SKILLS", ROOT / "skills"))
SCRIPT = Path(os.environ.get("JARVIS_TEST_SCRIPT", SKILLS / "jarvis/scripts/jarvis-session"))
HARNESS_SCRIPT = Path(__file__).with_name("fixtures") / "harness.py"
START_SECTION_COMMAND = "`.agents/skills/jarvis/scripts/jarvis-section .agents/skills/jarvis/workflows/session.md 'Start'`"
# The expected start and succession prompt before the private brief is appended.
START_BRIEF = (
    "Read .agents/skills/jarvis/SKILL.md. Read and follow the Start section using "
    f"{START_SECTION_COMMAND}. "
    "Read each other named section with `jarvis-section` when its step comes, using its owning file and exact heading."
)
# Independent VGS-1439 consumer contract. Each planted malformed answer below
# must fail this validator, rather than depending on the producer's table.
REASONS = {
    "running": {"resumed", "new-no-record", "new-history-gone", "new-selection-changed", "new-requested", "existing"},
    "starting": {"launching"}, "handing-over": {"succession"}, "stopping": {"stop-requested"},
    "stopped": {"never-started", "stopped", "ended"}, "off": {"app-off"},
    "blocked": {"app-off", "name-conflict", "record-unreadable", "sign-in-required", "selection-conflict", "tmux-missing", "app-missing",
                "trust-required", "home-not-dedicated", "account-walled"},
    "failed": {"launch-failed", "handover-failed"},
}
# The full-bypass words each harness's CLI takes for an unattended launch.
# Pi has none.
PERMISSION_WORDS = {"claude": {"--dangerously-skip-permissions"}, "codex": {"--dangerously-bypass-approvals-and-sandbox"},
                    "copilot": {"--allow-all"}, "pi": set()}
ANY_PERMISSION_WORD = set().union(*PERMISSION_WORDS.values())
# A blocked answer whose detail tells the person what to do.
DETAILED = {("blocked", "sign-in-required"), ("blocked", "trust-required"), ("blocked", "home-not-dedicated"),
            ("blocked", "account-walled")}


def validate(output, code, verb, duplicate_boot=False, adopt=False):
    lines = output.splitlines()
    assert len(lines) == 1
    answer = json.loads(lines[0])
    assert set(answer) == {"v", "state", "reason", "home", "harness", "account", "origin", "boot", "terminal", "detail"}
    assert answer["v"] == 1 and answer["reason"] in REASONS[answer["state"]]
    for field in ("home", "harness", "account", "origin", "boot"):
        assert answer[field] is None or isinstance(answer[field], str) and all(c.isprintable() for c in answer[field])
    assert answer["harness"] in (None, "claude", "codex", "copilot", "pi")
    assert answer["origin"] in (None, "boot", "manual", "app-on")
    assert isinstance(answer["detail"], str) and len(answer["detail"]) <= 200
    assert all(c.isprintable() for c in answer["detail"])
    if answer["state"] == "failed" or (answer["state"], answer["reason"]) in DETAILED:
        assert answer["detail"]
    elif answer["reason"] != "record-unreadable":
        assert answer["detail"] == ""
    if answer["terminal"] is not None:
        assert set(answer["terminal"]) == {"server", "session", "window", "pane"}
        assert all(isinstance(v, str) and v and all(c.isprintable() for c in v) for v in answer["terminal"].values())
    if verb == "status":
        assert code == 0
    elif code == 1:
        assert answer["state"] in ("blocked", "failed")
    else:
        assert code == 0
        if verb == "start" and adopt:
            # An adopting Start answers the succession it began, or its end.
            assert answer["state"] in ("handing-over", "running")
        elif verb == "start" and not duplicate_boot:
            assert answer["state"] in ("running", "starting")
        elif verb == "stop":
            assert answer["state"] in ("off", "stopped", "stopping")
    return answer


def herdr_available():
    hc = shutil.which("hc")
    return bool(hc) and subprocess.run([hc, "--version"], capture_output=True, timeout=30).returncode == 0


def herdr_row_class(cls):
    if sys.platform == "darwin":
        return unittest.skip("macOS: Herdr fixture provisioning awaits KEN-6399")(cls)
    return unittest.skipUnless(herdr_available(), "hc-missing: Herdr's hc is not installed here")(cls)


# Every private core this run started and has not stopped. The suite's exit
# and the SIGTERM a battery runner stops an overdue suite with stop each
# one, so neither the core nor a harness in its terminals outlives the run.
LIVE_CORES = {}


def stop_cores():
    for core in list(LIVE_CORES.values()):
        core.stop()


def _cores_on_term(previous):
    def stopped(signum, frame):
        stop_cores()
        if callable(previous):
            previous(signum, frame)
        else:
            signal.signal(signum, signal.SIG_DFL)
            os.kill(os.getpid(), signum)
    return stopped


atexit.register(stop_cores)
signal.signal(signal.SIGTERM, _cores_on_term(signal.getsignal(signal.SIGTERM)))


class PrivateHerdr:
    """A scratch Herdr core whose terminals run under the guarded entry
    agent-runtime requires (`$HOME/.local/bin/agent-terminal-shell` in the
    core's `shell` list), on a socket of its own. ENV is the world's
    environment: the core and every terminal it opens inherit it."""

    def __init__(self, env):
        login = Path(env["HOME"])
        # A Unix socket path fits 108 bytes: a lane's deep TMPDIR does not hold one.
        base = tempfile.gettempdir() if len(tempfile.gettempdir()) < 40 else "/tmp"
        self.sockets = Path(tempfile.mkdtemp(prefix="jarvis-hc-", dir=base))
        self.sockets.chmod(0o700)
        self.env = dict(env, HC_SOCKET=str(self.sockets / "hc.sock"), XDG_RUNTIME_DIR=str(self.sockets))
        # Named whole: a row that narrows the world's PATH still reaches its core.
        self.hc = shutil.which("hc")
        guard = login / ".local/bin/agent-terminal-shell"
        guard.parent.mkdir(parents=True, exist_ok=True)
        # A first start runs its launch words with the managed mark cleared.
        # A recovery holds the terminal and opens no shell.
        guard.write_text("#!/bin/sh\n"
                         "if [ \"${AGENT_RUNTIME_MANAGED+x}\" = x ] && [ \"$1\" = --first-start ] && [ \"$2\" = -- ]; then\n"
                         "  shift 2\n  unset AGENT_RUNTIME_MANAGED\n  exec \"$@\"\nfi\nexec sleep 600\n")
        guard.chmod(0o755)
        config = Path(env.get("XDG_CONFIG_HOME") or login / ".config") / "herdr-core/config.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text("shell = " + json.dumps([str(guard)]) + "\nnotes = false\n")
        self.engine("server", "start")
        LIVE_CORES[id(self)] = self
        self.id = self.engine("server", "status", "--json")["core"]["id"]

    def engine(self, *words, check=True):
        result = subprocess.run([self.hc, *words], env=self.env, capture_output=True, text=True, timeout=30)
        if check and result.returncode:
            raise AssertionError("hc " + " ".join(words) + " exit=" + str(result.returncode) + "\n" + result.stderr)
        try:
            return json.loads(result.stdout)
        except ValueError:
            return result

    def detail(self, address):
        return self.engine("get", "--json", address)

    def live(self):
        """The addresses of the core's live terminals."""
        return [row["address"] for row in self.engine("ls", "--json")["terminals"] if row["state"] == "live"]

    def stop(self):
        LIVE_CORES.pop(id(self), None)
        subprocess.run([self.hc, "server", "stop"], env=self.env, capture_output=True, timeout=30)
        shutil.rmtree(self.sockets, ignore_errors=True)


class BootReceiptScenario:
    # The specified receipt producer owns applicability for its contract rows.
    applicable = Path("/proc/sys/kernel/random/boot_id").is_file()


class MainHostContract(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        self.home = self.root / "home"
        self.home.mkdir()
        # This settings-only consumer inherits transport lookup, not the
        # calling session's credentials, role or selected private path.
        self.env = {"PATH": os.environ["PATH"], "HOME": str(self.root),
                    "XDG_STATE_HOME": str(self.root / "state")}

    def command(self, *words, code=0):
        result = subprocess.run([str(SCRIPT), *words, "--home", str(self.home)],
                                env=self.env, capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, code, result.stderr)
        return result

    def value(self, *words):
        # Consumer apps parse only this named setting, never the secret file.
        answer = json.loads(self.command("main-host", *words).stdout)
        self.assertEqual(set(answer), {"JARVIS_MAIN_HOST"})
        return answer["JARVIS_MAIN_HOST"]

    def test_main_host_private_file_contract(self):
        original = (b"# fixture private settings\r\nSECRET='first line "
                    b"JARVIS_MAIN_HOST=literal-secret-text last line'\n"
                    b"export OTHER_SECRET='keep these bytes'\nJARVIS_MAIN_HOST='old:/home/old'")
        rows = (("default", None, None), ("configured", "private/role.env", None),
                ("override", "unused.env", "nested/selected.env"), ("linked", None, None))
        for name, configured, inherited in rows:
            with self.subTest(name=name):
                self.home = self.root / name
                self.home.mkdir()
                if configured:
                    (self.home / "kendex.settings.toml").write_text('[env]\nKENDEX_ENV_FILE = "' + configured + '"\n')
                self.env.pop("KENDEX_ENV_FILE", None)
                if inherited:
                    self.env["KENDEX_ENV_FILE"] = inherited
                private = self.home / (inherited or configured or ".env.local")
                private.parent.mkdir(parents=True, exist_ok=True)
                if name == "linked":
                    target = self.root / "shared-private.env"
                    private.symlink_to(target)
                private.write_bytes(original)
                private.chmod(0o640)
                self.assertEqual(self.value("--get"), "old:/home/old")
                sentinel = self.root / "evaluated"
                literal = "host:/home/O Neil $USER `id` $(touch " + str(sentinel) + ")"
                for words, expected in ((("--set", literal), literal), (("--set", "next:/main"), "next:/main"),
                                        (("--clear",), ""), (("--clear",), "")):
                    self.assertEqual(self.value(*words), expected)
                    self.assertEqual(self.value("--get"), expected)
                    # Independently compare the complete pre-existing bytes
                    # and mode; a quoted secret is not an assignment list.
                    self.assertEqual(private.read_bytes()[:len(original)], original)
                    self.assertEqual(private.stat().st_mode & 0o777, 0o640)
                    status = json.loads(self.command("status", "--main").stdout)
                    self.assertEqual(status["role"], "satellite" if expected else "main")
                    if expected:
                        self.assertEqual(status["main"], expected.partition(":")[0])
                    self.assertFalse(sentinel.exists())
                self.assertEqual(private.is_symlink(), name == "linked")
                if inherited:
                    self.assertFalse((self.home / configured).exists())

    def test_main_host_preservation_control(self):
        skills = self.root / "control/skills"
        scripts = skills / "jarvis/scripts"
        shutil.copytree(SKILLS / "jarvis/scripts", scripts)
        for dependency in ("mailbox", "orch"):
            (skills / dependency).symlink_to(SKILLS / dependency, target_is_directory=True)
        source = scripts / "lib/session.py"
        self.assertFalse(source.is_symlink())
        before = source.read_text()
        match = "os.O_WRONLY | os.O_APPEND | os.O_CREAT"
        self.assertEqual(before.count(match), 1)
        after = before.replace(match, "os.O_WRONLY | os.O_TRUNC | os.O_CREAT")
        self.assertNotEqual(after, before)
        source.write_text(after)
        # The nested suite retains its installed compiler environment; its
        # settings cases select only their own fixture homes and environment.
        result = subprocess.run([str(ROOT / "skills/jarvis/tests/session.test.sh"),
                                 "MainHostContract.test_main_host_private_file_contract", "-v"],
                                env=os.environ | {"JARVIS_TEST_SCRIPT": str(scripts / "jarvis-session")},
                                capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("self.assertEqual(private.read_bytes()[:len(original)], original)", result.stderr)

    def test_main_host_initialization_and_precedence(self):
        self.env["KENDEX_ENV_FILE"] = "private/new.env"
        private = self.home / "private/new.env"
        self.assertEqual(self.value("--get"), "")
        self.assertFalse(private.exists())
        self.assertEqual(self.value("--set", "saved:/main"), "saved:/main")
        self.assertEqual(private.stat().st_mode & 0o777, 0o600)
        self.env["JARVIS_MAIN_HOST"] = "caller:/main"
        self.assertEqual(self.value("--get"), "caller:/main")
        self.assertEqual(self.value("--clear"), "")
        self.assertEqual(self.value("--get"), "caller:/main")
        self.env.pop("JARVIS_MAIN_HOST")
        self.assertEqual(self.value("--get"), "")
        (self.home / "kendex.settings.toml").write_text('[env]\nJARVIS_MAIN_HOST = "shared:/main"\n')
        self.assertEqual(self.value("--get"), "")

    def test_main_host_refusals_do_not_mutate(self):
        private = self.home / ".env.local"
        original = b"SECRET='keep me'\n"
        private.write_bytes(original)
        private.chmod(0o640)
        for value in ("host", "-host:/main", "host:relative", "host name:/main", "host:/main\nother"):
            with self.subTest(value=value):
                result = self.command("main-host", "--set=" + value, code=2)
                self.assertEqual(result.stdout, "")
                self.assertIn("main-host=refused cause=setting-invalid", result.stderr)
                self.assertEqual(private.read_bytes(), original)
                self.assertEqual(private.stat().st_mode & 0o777, 0o640)
        # A valid role the private file cannot hold as a single-quoted value.
        for value, problem in (("host:/home/O'Neil", "apostrophe"), ("host\x01:/main", "control-character")):
            with self.subTest(value=value):
                result = self.command("main-host", "--set=" + value, code=2)
                self.assertEqual(result.stdout, "")
                self.assertIn("main-host=refused cause=value-unwritable key=JARVIS_MAIN_HOST problem=" + problem,
                              result.stderr)
                self.assertEqual(private.read_bytes(), original)
        for words in ((), ("--get", "--clear"), ("--set", "host:/main", "--clear")):
            with self.subTest(words=words):
                self.assertEqual(self.command("main-host", *words, code=2).stdout, "")
                self.assertEqual(private.read_bytes(), original)
        # The shared resolver, rather than a parallel path validator, refuses
        # paths outside the selected home. Loader output may contain secrets.
        self.env["KENDEX_ENV_FILE"] = "../outside.env"
        result = self.command("main-host", "--set", "host:/main", code=2)
        self.assertIn("main-host=refused cause=settings-unreadable", result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertEqual(private.read_bytes(), original)
        self.env.pop("KENDEX_ENV_FILE")
        private.write_bytes(original + b"echo private-secret >&2\nreturn 1\n")
        result = self.command("main-host", "--get", code=2)
        self.assertNotIn("private-secret", result.stderr + result.stdout)

    def ignored(self):
        return subprocess.run(["git", "check-ignore", "-q", ".env.local"], cwd=self.home,
                              env=self.env, capture_output=True).returncode == 0

    def test_main_host_set_ignores_new_private_file(self):
        # A credential save's rule: a new private file gets its exact ignore line.
        subprocess.run(["git", "init", "-q"], cwd=self.home, env=self.env, check=True)
        (self.home / ".gitignore").write_text("/tmp/")
        self.assertFalse(self.ignored())
        self.assertEqual(self.value("--set", "host:/main"), "host:/main")
        self.assertTrue(self.ignored())
        self.assertEqual((self.home / ".gitignore").read_text(), "/tmp/\n/.env.local\n")

    def test_main_host_set_refuses_unignored_private_file(self):
        # An existing unignored private file is the person's: refuse, write nothing.
        subprocess.run(["git", "init", "-q"], cwd=self.home, env=self.env, check=True)
        private = self.home / ".env.local"
        private.write_bytes(b"SECRET='keep me'\n")
        result = self.command("main-host", "--set", "host:/main", code=2)
        self.assertEqual(result.stdout, "")
        self.assertIn("main-host=refused cause=private-file-unignored", result.stderr)
        self.assertIn("fix: add /.env.local to .gitignore, then run main-host again", result.stderr)
        self.assertEqual(private.read_bytes(), b"SECRET='keep me'\n")
        self.assertFalse((self.home / ".gitignore").exists())

    def test_main_host_set_refuses_dangling_gitdir(self):
        (self.home / ".git").write_text("gitdir: " + str(self.root / "gone") + "\n")
        result = self.command("main-host", "--set", "host:/main", code=2)
        self.assertEqual(result.stdout, "")
        self.assertIn("main-host=refused cause=git-unreadable\n", result.stderr)
        self.assertFalse((self.home / ".env.local").exists())
        self.assertFalse((self.home / ".gitignore").exists())

    def test_main_host_linked_private_git_contract(self):
        rows = (("tracked", "private-file-tracked"), ("unignored", "private-file-unignored"),
                ("ignored", None), ("outside-repository", None))
        for name, cause in rows:
            with self.subTest(name=name):
                self.home = self.root / name
                self.home.mkdir()
                subprocess.run(["git", "init", "-q"], cwd=self.home, env=self.env, check=True)
                (self.home / ".gitignore").write_text("/.env.local\n")
                target = self.root / (name + "-target") / "shared.env"
                target.parent.mkdir()
                original = b"SECRET='keep me'\n"
                target.write_bytes(original)
                if name != "outside-repository":
                    subprocess.run(["git", "init", "-q"], cwd=target.parent, env=self.env, check=True)
                if name == "tracked":
                    subprocess.run(["git", "add", "shared.env"], cwd=target.parent, env=self.env, check=True)
                elif name == "ignored":
                    (target.parent / ".gitignore").write_text("/shared.env\n")
                private = self.home / ".env.local"
                private.symlink_to(target)
                for words, expected in ((("--set", "host:/main"), "host:/main"), (("--clear",), "")):
                    if cause is None:
                        self.assertEqual(self.value(*words), expected)
                        self.assertEqual(self.value("--get"), expected)
                        self.assertTrue(target.read_bytes().startswith(original))
                    else:
                        result = self.command("main-host", *words, code=2)
                        self.assertEqual(result.stdout, "")
                        self.assertIn("main-host=refused cause=" + cause + "\n", result.stderr)
                        self.assertEqual(target.read_bytes(), original)
                    self.assertTrue(private.is_symlink())

    def test_main_host_git_checks_ignore_inherited_redirects(self):
        foreign = self.root / "foreign"
        foreign.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=foreign, env=self.env, check=True)
        (foreign / ".gitignore").write_text("/.env.local\n")
        redirects = {"GIT_DIR": str(foreign / ".git"), "GIT_COMMON_DIR": str(foreign / ".git"),
                     "GIT_WORK_TREE": str(foreign), "GIT_INDEX_FILE": str(foreign / ".git/index")}
        rows = (("index", {"GIT_INDEX_FILE": redirects["GIT_INDEX_FILE"]}), ("repository", redirects))
        for name, inherited in rows:
            with self.subTest(name=name):
                self.home = self.root / name
                self.home.mkdir()
                subprocess.run(["git", "init", "-q"], cwd=self.home, env=self.env, check=True)
                (self.home / ".gitignore").write_text("/.env.local\n")
                private = self.home / ".env.local"
                original = b"SECRET='keep me'\n"
                private.write_bytes(original)
                subprocess.run(["git", "add", "-f", ".env.local"], cwd=self.home, env=self.env, check=True)
                self.env.update(inherited)
                try:
                    result = self.command("main-host", "--set", "host:/main", code=2)
                finally:
                    for key in inherited:
                        self.env.pop(key)
                self.assertEqual(result.stdout, "")
                self.assertIn("main-host=refused cause=private-file-tracked\n", result.stderr)
                self.assertEqual(private.read_bytes(), original)

    def test_main_host_set_rolls_back_ineffective_ignore_append(self):
        rows = (("absent", None), ("existing", b"# existing rules\r\n/tmp/"))
        for name, original in rows:
            with self.subTest(name=name):
                self.home = self.root / name
                self.home.mkdir()
                subprocess.run(["git", "init", "-q"], cwd=self.home, env=self.env, check=True)
                (self.home / "kendex.settings.toml").write_text('[env]\nKENDEX_ENV_FILE = "keys/private.env"\n')
                (self.home / "keys").mkdir()
                (self.home / "keys/.gitignore").write_text("!private.env\n")
                ignore = self.home / ".gitignore"
                if original is not None:
                    ignore.write_bytes(original)
                for _ in range(2):
                    result = self.command("main-host", "--set", "host:/main", code=2)
                    self.assertEqual(result.stdout, "")
                    self.assertIn("main-host=refused cause=private-file-unignored\n", result.stderr)
                    self.assertEqual(ignore.read_bytes() if ignore.exists() else None, original)
                    self.assertFalse((self.home / "keys/private.env").exists())


def scratch_base():
    """A scratch base outside every Git work tree: a home fixture there qualifies.

    A lane's TMPDIR can lie under its worktree's tmp/, as the comment above
    TEMP_BASE in skills/reviewer/scripts/mutation-stability records.
    """
    base = tempfile.gettempdir()
    env = {key: value for key, value in os.environ.items()
           if key not in {"GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE"}}
    found = subprocess.run(["git", "-c", "safe.directory=*", "-C", base, "rev-parse", "--show-toplevel"],
                           env=env, capture_output=True, text=True, timeout=30)
    return base if found.returncode == 128 else "/tmp"


# The fixture's Codex file, comment included: a merge keeps every other byte.
CODEX_FIXTURE = "# features this home turns on\n[features]\nhooks = true\n"


class HomeInitContract(unittest.TestCase):
    """jarvis-session init and the first manual Start write one set of starting files."""

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(dir=scratch_base())
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        # No tmux on this PATH: every Start refuses after its initialization
        # step, so a row reads that step's effect without a launch.
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        for tool in ("bash", "git", "cat", "flock", "mkdir", "rmdir", "sleep", "rm"):
            found = shutil.which(tool)
            if found:
                (bin_dir / tool).symlink_to(found)
        (bin_dir / "python3").symlink_to(sys.executable)
        login = self.root / "login"
        login.mkdir()
        self.account = self.root / "account"
        self.account.mkdir()
        # git reads no caller repository: GIT_DIR and its siblings stay unset.
        self.env = {"PATH": str(bin_dir), "HOME": str(login), "XDG_STATE_HOME": str(self.root / "state"),
                    "XDG_CONFIG_HOME": str(login / ".config"), "GIT_CONFIG_NOSYSTEM": "1", "LANG": "C.UTF-8"}

    def git_init(self, folder):
        for words in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
            subprocess.run(["git", "-C", str(folder), *words], env=self.env, check=True, capture_output=True)

    def home(self, name, *, git=True):
        """A folder after git init and kendex add: its harness files beside the layout."""
        home = self.root / name
        (home / ".agents/skills").mkdir(parents=True)
        (home / ".claude").mkdir()
        (home / ".claude/settings.json").write_text('{\n  "hooks": {\n    "Stop": []\n  }\n}\n')
        (home / ".codex").mkdir()
        (home / ".codex/config.toml").write_text(CODEX_FIXTURE)
        (home / "kendex.toml").write_text("")
        (home / ".gitignore").write_text("/tmp/\n")
        if git:
            self.git_init(home)
        return home

    def snapshot(self, home):
        tree = {}
        for path in sorted(home.rglob("*")):
            relative = path.relative_to(home)
            if relative.parts[0] == ".git":
                continue
            tree[str(relative)] = ("link", os.readlink(path)) if path.is_symlink() else (
                ("dir",) if path.is_dir() else ("file", path.read_bytes()))
        return tree

    def run_init(self, home):
        return subprocess.run([str(SCRIPT), "init", "--home", str(home)], env=self.env,
                              capture_output=True, text=True, timeout=60)

    def start(self, home, *words):
        result = subprocess.run([str(SCRIPT), "start", "--home", str(home), "--harness", "claude",
                                 "--account", str(self.account), *words],
                                env=self.env, capture_output=True, text=True, timeout=60)
        return validate(result.stdout, result.returncode, "start"), result

    @staticmethod
    def keyed(line):
        # The init line is a program's read: a leading key, then key=value,
        # where a value with spaces is a JSON string.
        return dict(re.findall(r'(\S+?)=("(?:[^"\\]|\\.)*"|\S*)', line.split(" ", 1)[1]))

    def unreadable(self, repository):
        # A config line git cannot parse: every git version refuses to read
        # this repository with exit 128.
        with (repository / ".git/config").open("a") as config:
            config.write("[core\n")

    def record(self, home):
        key = hashlib.sha256(os.fsencode(str(home))).hexdigest()
        return self.root / "state/kendex/jarvis" / key / "jarvis-session.json"

    def test_unqualified_folders_stay_unchanged(self):
        project = self.root / "project"
        project.mkdir()
        self.git_init(project)
        broken = self.root / "broken"
        broken.mkdir()
        self.git_init(broken)

        def planted(home):
            (home / "README.md").write_text("an ordinary project\n")
            return home

        def enclosed_by_unreadable():
            home = self.home("broken/jarvis")
            self.unreadable(broken)
            return home

        def own_unreadable():
            home = self.home("unreadable")
            self.unreadable(home)
            return home

        blocked, failed = ("blocked", "home-not-dedicated"), ("failed", "launch-failed")
        enclosing = {"init": "refused", "cause": "inside-work-tree", "work-tree": json.dumps(str(project))}
        rows = (
            # name, folder, the init line's keys but git's detail, Start's answer
            ("no-git", lambda: self.home("plain", git=False), {"init": "refused", "cause": "no-git"}, blocked),
            ("inside-project", lambda: self.home("project/jarvis", git=False), enclosing, blocked),
            ("nested-repository", lambda: self.home("project/nested"), enclosing, blocked),
            ("other-entry", lambda: planted(self.home("busy")),
             {"init": "refused", "cause": "other-entry", "entry": '"README.md"'}, blocked),
            # git exits 128 for a repository it cannot read, as for none: an
            # enclosing one must still keep the home from qualifying.
            ("enclosing-unreadable", enclosed_by_unreadable,
             {"init": "failed", "path": "..", "cause": "git-exit-128", "created": ""}, failed),
            ("own-unreadable", own_unreadable, {"init": "failed", "path": ".", "cause": "git-exit-128", "created": ""}, failed),
        )
        for name, make, line, (state, reason) in rows:
            with self.subTest(name=name):
                home = make()
                before = self.snapshot(home)
                result = self.run_init(home)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertEqual(result.stdout, "")
                refusal = self.keyed(result.stderr.splitlines()[0])
                refusal.pop("detail", None)
                self.assertEqual(refusal, line)
                self.assertEqual(self.snapshot(home), before)
                answer, started = self.start(home)
                self.assertEqual((answer["state"], answer["reason"], started.returncode), (state, reason, 1))
                refusal = self.keyed(started.stderr.splitlines()[0])
                refusal.pop("detail", None)
                self.assertEqual(refusal, line)
                self.assertEqual(self.snapshot(home), before)
                self.assertFalse(self.record(home).exists())

    def test_init_and_first_manual_start_write_the_same_home(self):
        try:
            import tomllib
        except ImportError:
            tomllib = None
        homes = {}
        for caller in ("init", "start"):
            with self.subTest(caller=caller):
                home = self.home(caller)
                if caller == "init":
                    result = self.run_init(home)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    report = json.loads(result.stdout)
                    self.assertEqual((report["home"], sorted(report["created"]), report["kept"]),
                                     (str(home), ["AGENTS.md", "memory/MEMORY.md", "state"], []))
                    outcomes = {row["path"]: (row["key"], row["outcome"], row.get("cause")) for row in report["settings"]}
                    self.assertEqual(outcomes, {
                        "kendex.settings.toml": ("COMMIT_GUARDS_PRE_COMMIT_LOCAL",) + (("merged", None) if tomllib else ("refused", "toml-reader-missing")),
                        ".claude/settings.json": ("autoMemoryEnabled", "merged", None),
                        ".codex/config.toml": ("features.memories",) + (("merged", None) if tomllib else ("refused", "toml-reader-missing"))})
                else:
                    # A person's Start names the harness alone: manual and new.
                    started = subprocess.run([str(SCRIPT), "start", "--home", str(home), "--harness", "claude"],
                                             env=self.env, capture_output=True, text=True, timeout=60)
                    answer = validate(started.stdout, started.returncode, "start")
                    self.assertEqual((answer["state"], answer["reason"]), ("blocked", "tmux-missing"))
                self.assertIn(".agents/skills/jarvis/persona.md", (home / "AGENTS.md").read_text())
                self.assertEqual((home / ".claude/settings.json").read_text(),
                                 '{\n  "autoMemoryEnabled": false,\n  "hooks": {\n    "Stop": []\n  }\n}\n')
                self.assertEqual((home / ".codex/config.toml").read_text(),
                                 "# features this home turns on\n[features]\nmemories = false\nhooks = true\n"
                                 if tomllib else CODEX_FIXTURE)
                homes[caller] = self.snapshot(home)
                # Repeating either caller keeps every file it finds.
                repeat = self.run_init(home)
                self.assertEqual(repeat.returncode, 0, repeat.stderr)
                report = json.loads(repeat.stdout)
                self.assertEqual((report["created"], sorted(report["kept"])), ([], ["AGENTS.md", "memory/MEMORY.md", "state"]))
                self.assertTrue(all(row["outcome"] in ("kept", "refused") for row in report["settings"]))
                self.assertEqual(self.snapshot(home), homes[caller])
        self.assertEqual(homes["init"], homes["start"])

    def test_init_local_lane(self):
        if not self.has_tomllib():
            self.skipTest("toml reader unavailable")
        key = "COMMIT_GUARDS_PRE_COMMIT_LOCAL"
        check = ".agents/skills/jarvis/scripts/progress-log"
        for name, before, kept in (("absent", "# home settings\n", False),
                                   ("empty", '[env]\n' + key + ' = "" # retained\n', False),
                                   ("own", '[env]\n' + key + ' = "tools/own" # retained\n', True)):
            with self.subTest(row=name):
                home = self.home(name)
                path = home / "kendex.settings.toml"
                path.write_text(before)
                result = self.run_init(home)
                self.assertEqual(result.returncode, 0, result.stderr)
                if kept:
                    self.assertEqual(path.read_text(), before)
                    self.assertIn("init-local-lane=kept check=" + check, result.stderr)
                else:
                    import tomllib
                    self.assertEqual(tomllib.loads(path.read_text())["env"][key], check)
                after = self.snapshot(home)
                self.assertEqual(self.run_init(home).returncode, 0)
                self.assertEqual(self.snapshot(home), after)

    def test_initialized_home_clone_starts(self):
        # A clone carries AGENTS.md and memory/MEMORY.md but not an empty
        # state/. Its first manual Start on another machine adds state/ alone,
        # whatever else the person keeps in the home.
        home = self.home("clone")
        initialized = self.run_init(home)
        self.assertEqual(initialized.returncode, 0, initialized.stderr)
        (home / "state").rmdir()
        (home / "README.md").write_text("my notes\n")
        before = self.snapshot(home)
        answer, started = self.start(home)
        self.assertEqual((answer["state"], answer["reason"]), ("blocked", "tmux-missing"), started.stderr)
        self.assertEqual(self.snapshot(home), dict(before, state=("dir",)))

    def test_boot_and_app_starts_never_initialize(self):
        origins = ("app-on", "boot") if BootReceiptScenario.applicable else ("app-on",)
        for origin in origins:
            with self.subTest(origin=origin):
                home = self.home(origin)
                before = self.snapshot(home)
                answer, _ = self.start(home, "--mode", "resume", "--origin", origin)
                self.assertEqual(answer["reason"], "tmux-missing")
                self.assertEqual(self.snapshot(home), before)

    def test_partial_home_keeps_user_content(self):
        home = self.home("partial")
        (home / "AGENTS.md").write_text("My own standing instructions.\n")
        (home / ".claude/settings.json").write_text('{"autoMemoryEnabled": true}')
        (home / ".codex/config.toml").write_text("[features]\nmemories = true\n")
        kept = {path: (home / path).read_bytes() for path in ("AGENTS.md", ".claude/settings.json", ".codex/config.toml")}
        result = self.run_init(home)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual((sorted(report["created"]), report["kept"]), (["memory/MEMORY.md", "state"], ["AGENTS.md"]))
        self.assertEqual({row["path"]: row["outcome"] for row in report["settings"]},
                         {"kendex.settings.toml": "merged" if self.has_tomllib() else "refused",
                          ".claude/settings.json": "kept", ".codex/config.toml": "kept" if self.has_tomllib() else "refused"})
        self.assertEqual({path: (home / path).read_bytes() for path in kept}, kept)

    @staticmethod
    def has_tomllib():
        try:
            import tomllib  # noqa: F401
        except ImportError:
            return False
        return True

    def test_native_settings_preserve_content(self):
        # Native settings belong to the person. Compare bytes, including the
        # line endings their editor wrote, not universal-newline readback.
        outside = self.root / "outside.json"
        outside.write_bytes(b"{}\r\n")
        rows = (
            # name, harness, input (None is absent), expected text, outcome, cause
            ("claude-absent", "claude", None, '{\n  "autoMemoryEnabled": false\n}\n', "merged", None),
            ("claude-empty-object", "claude", "{ \n}\n", '{\n  "autoMemoryEnabled": false\n \n}\n', "merged", None),
            ("claude-compact", "claude", "{}", '{\n  "autoMemoryEnabled": false\n}', "merged", None),
            ("claude-missing", "claude", ' \n{\n\t"theme": "café"\n}\n ',
             ' \n{\n  "autoMemoryEnabled": false,\n\t"theme": "café"\n}\n ', "merged", None),
            ("claude-true", "claude", '{\n"autoMemoryEnabled": true\n}\n', None, "kept", None),
            ("claude-false", "claude", '{"autoMemoryEnabled": false}', None, "kept", None),
            ("claude-unreadable", "claude", "{", None, "refused", "unreadable"),
            ("claude-not-object", "claude", "[]\n", None, "refused", "shape"),
            ("claude-linked", "claude", "linked", None, "refused", "linked"),
            ("codex-absent", "codex", None, "[features]\nmemories = false\n", "merged", None),
            ("codex-empty", "codex", "", "[features]\nmemories = false\n", "merged", None),
            ("codex-no-table", "codex", 'model = "café"\n',
             'model = "café"\n\n[features]\nmemories = false\n', "merged", None),
            ("codex-no-final-newline", "codex", 'model = "café"',
             'model = "café"\n\n[features]\nmemories = false\n', "merged", None),
            ("codex-header", "codex", CODEX_FIXTURE,
             "# features this home turns on\n[features]\nmemories = false\nhooks = true\n", "merged", None),
            ("codex-commented-header", "codex", "# café\n\t[ features ] \t# native choices\nhooks = true\n",
             "# café\n\t[ features ] \t# native choices\nmemories = false\nhooks = true\n", "merged", None),
            ("codex-header-at-eof", "codex", "# café\n[features]",
             "# café\n[features]\nmemories = false", "merged", None),
            ("codex-true", "codex", "[features]\nmemories = true\n", None, "kept", None),
            ("codex-false", "codex", "[features]\nmemories = false\n", None, "kept", None),
            ("codex-unreadable", "codex", "[features\n", None, "refused", "unreadable"),
            ("codex-inline-table", "codex", "features = { hooks = true }\n", None, "refused", "shape"),
        )
        for newline_name, newline in (("lf", "\n"), ("crlf", "\r\n")):
            for name, harness, text, updated, outcome, cause in rows:
                # Files with no newline have no convention; new lines use LF.
                ending = newline if text and "\n" in text else "\n"
                expected = (updated.replace("\n", ending).encode("utf-8") if updated is not None else
                            text.replace("\n", newline).encode("utf-8"))
                with self.subTest(newline=newline_name, name=name):
                    home = self.home(newline_name + "-" + name)
                    relative = ".claude/settings.json" if harness == "claude" else ".codex/config.toml"
                    path = home / relative
                    if text is None or cause == "linked":
                        path.unlink()
                        if cause == "linked":
                            path.symlink_to(outside)
                    else:
                        path.write_bytes(text.replace("\n", newline).encode("utf-8"))
                    before = self.snapshot(home).get(relative)
                    if harness == "codex" and not self.has_tomllib():
                        outcome, cause = "refused", "toml-reader-missing"
                    result = self.run_init(home)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    row = next(row for row in json.loads(result.stdout)["settings"] if row["path"] == relative)
                    self.assertEqual((row["outcome"], row.get("cause")), (outcome, cause))
                    if outcome == "refused":
                        refusals = [self.keyed(line) for line in result.stderr.splitlines()
                                    if line.startswith("jarvis-session: init-settings=")]
                        self.assertIn({"init-settings": "refused", "path": relative, "cause": cause}, refusals)
                        self.assertEqual(self.snapshot(home).get(relative), before)
                    else:
                        self.assertEqual(path.read_bytes(), expected)
                    after = self.snapshot(home)
                    repeated = self.run_init(home)
                    self.assertEqual(repeated.returncode, 0, repeated.stderr)
                    self.assertEqual(self.snapshot(home), after)
                    self.assertEqual(outside.read_bytes(), b"{}\r\n")

    def test_home_init_controls(self):
        # A source copy drops each guarantee while leaving its input reachable.
        rows = (
            ("enclosing-search", 'root = toplevel(home.parent, "..") if home.parent != home else None', "root = None",
             "test_unqualified_folders_stay_unchanged", "(name='nested-repository')"),
            ("unreadable-as-none", "if result.returncode == 128 and NOT_A_REPOSITORY.search(result.stderr):",
             "if result.returncode == 128:", "test_unqualified_folders_stay_unchanged", "(name='enclosing-unreadable')"),
            ("newline-translation", 'path.open(encoding="utf-8", newline="")', 'path.open(encoding="utf-8")',
             "test_native_settings_preserve_content", "(newline='crlf', name='claude-missing')"),
        )
        for name, match, mutant, contract, row in rows:
            with self.subTest(name=name):
                skills = self.root / "control" / name / "skills"
                scripts = skills / "jarvis/scripts"
                shutil.copytree(SKILLS / "jarvis/scripts", scripts)
                for dependency in ("mailbox", "orch"):
                    (skills / dependency).symlink_to(SKILLS / dependency, target_is_directory=True)
                source = scripts / "lib/home.py"
                before = source.read_text()
                self.assertEqual(before.count(match), 1)
                changed = before.replace(match, mutant)
                self.assertNotEqual(changed, before)
                source.write_text(changed)
                result = subprocess.run([str(ROOT / "skills/jarvis/tests/session.test.sh"),
                                         "HomeInitContract." + contract, "-v"],
                                        env=os.environ | {"JARVIS_TEST_SCRIPT": str(scripts / "jarvis-session")},
                                        capture_output=True, text=True, timeout=120)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(row, result.stderr)
                self.assertNotIn("name='no-git'", result.stderr)


class SessionContract(unittest.TestCase):
    """jarvis-session over agent-runtime's controller record: the built
    runtime opens the fixture harness on the home's private tmux server."""

    # The home's settings that select the host a controller opens on.
    HOST_SETTINGS = {}

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        # unittest releases later acquisitions first, including on failure.
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        self.home = self.root / "home"
        self.home.mkdir()
        # The home is its own repository, so its settings and its state
        # directory are its own wherever the scratch stands, a checkout
        # included. Its starting files skip the initialization step.
        for words in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
            subprocess.run(["git", "-C", str(self.home), *words], check=True, capture_output=True,
                           env={"PATH": os.environ["PATH"], "HOME": str(self.root), "GIT_CONFIG_NOSYSTEM": "1"})
        (self.home / "AGENTS.md").write_text("fixture standing instructions\n")
        (self.home / "memory").mkdir()
        (self.home / "memory/MEMORY.md").write_text("# Memory index\n")
        (self.home / "state").mkdir()
        (self.home / "state/handoff.md").write_text("# Handoff\nWhere the work stands.\n")
        self.rows = self.root / "rows.jsonl"
        self.fixture = {"rows": str(self.rows), "unsigned": [], "mute": [], "asking": []}
        self.write_fixture()
        shutil.copyfile(HARNESS_SCRIPT, self.home / ".fixture-harness.py")
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        shutil.copyfile(HARNESS, bin_dir / "claude")
        (bin_dir / "claude").chmod(0o755)
        # The platform manager publishes no policy, and no job reaches the
        # host's user manager: the runtime's jobs run under setsid.
        for tool, body in (("systemctl", "exit 0"), ("launchctl", "exit 0"), ("systemd-run", "exit 1")):
            (bin_dir / tool).write_text("#!/bin/sh\n" + body + "\n")
            (bin_dir / tool).chmod(0o755)
        login = self.root / "login"
        login.mkdir()
        # This fixture changes account identity: inherit control transport only.
        self.env = {key: value for key, value in os.environ.items()
                    if key in {"PATH", "USER", "LOGNAME", "SHELL", "LANG", "TERM"}
                    or key.startswith("LC_")} | {
                        "PATH": str(bin_dir) + os.pathsep + os.environ["PATH"], "HOME": str(login),
                        "XDG_STATE_HOME": str(self.root / "state"), "XDG_CONFIG_HOME": str(login / ".config"),
                        "XDG_SESSION_ID": "fixture-login", "WAYLAND_DISPLAY": "fixture-wayland", "DISPLAY": ":fixture",
                        "JARVIS_TEST_BASH": os.environ["JARVIS_TEST_BASH"], "AGENT_RUNTIME_CACHE": AGENT_RUNTIME_CACHE}
        self.account_state = self.root / "account-state"
        self.accounts = []
        self.account = self.plant_account("claude-a", 10)
        key = hashlib.sha256(os.fsencode(str(self.home))).hexdigest()
        self.record = self.root / "state/kendex/jarvis" / key / "jarvis-session.json"
        self.label = "jarvis-" + key[:32]
        self.fleet = self.root / "orch-state/workflow-state-oversee.json"

    def tearDown(self):
        try:
            if self.fleet.exists():
                self.call("stop")
                self.settled()
        finally:
            subprocess.run(["tmux", "-L", self.label, "kill-server"], capture_output=True, env=self.env)

    def write_fixture(self):
        (self.home / ".fixture.json").write_text(json.dumps(self.fixture))

    def plant_account(self, name, used):
        """A Claude account the account judge reads measured: its sign-in
        and a usage record of `used` percent of its week, fresh."""
        account = self.root / "accounts" / name
        account.mkdir(parents=True)
        (account / ".claude.json").write_text('{"hasCompletedOnboarding":true}')
        now = int(time.time())
        credential = account / ".credentials.json"
        credential.write_text(json.dumps({"claudeAiOauth": {
            "accessToken": "token-" + name, "refreshToken": "refresh-" + name,
            "expiresAt": (now + 365 * 86400) * 1000, "subscriptionType": "max"}}))
        os.utime(credential, (now - 60, now - 60))
        self.measure(account, used)
        self.accounts.append(str(account))
        self.write_settings()
        return account

    def write_settings(self):
        # The home's state directory is the scratch's own: a home under a
        # checkout would otherwise resolve that checkout's common root.
        # No preference: a context succession keeps its own entry, a wall
        # walks the caller's own harness, and no model class is read.
        settings = {"ORCH_STATE_DIR": str(self.root / "orch-state"), "AGENT_RUNTIME_CONTROLLER_PREFERENCE": "",
                    "AGENT_RUNTIME_ACCOUNT_STATE_DIR": str(self.account_state),
                    "AGENT_RUNTIME_ACCOUNT_DIRS": ":".join(self.accounts),
                    "AGENT_RUNTIME_ACCOUNT_BURN_PCT_PER_HOUR": "0", **self.HOST_SETTINGS}
        (self.home / "kendex.settings.toml").write_text("[env]\n" + "".join(
            key + " = " + json.dumps(value) + "\n" for key, value in settings.items()))

    def measure(self, account, used):
        """ACCOUNT's usage record, fresh: `used` percent of its week."""
        now = int(time.time())
        iso = lambda seconds: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + seconds))
        text = str(account)
        crc = subprocess.run(["cksum"], input=text.encode(), capture_output=True, check=True).stdout.split()[0].decode()
        usage = self.account_state / "usage" / ("claude-" + crc + "-" + str(len(text.encode())) + ".json")
        usage.parent.mkdir(parents=True, exist_ok=True)
        usage.write_text(json.dumps({"harness": "claude", "config_dir": text, "fetched_at": now, "sample_claims": 1,
                                     "prior": None, "usage": {
                                         "five_hour": {"utilization": 5, "resets_at": iso(3600)},
                                         "seven_day": {"utilization": used, "resets_at": iso(60 * 3600)}}}))

    def call(self, verb, harness="claude", mode="resume", origin="manual", **kwargs):
        argv = [str(SCRIPT), verb, "--home", str(self.home)]
        if verb == "start":
            argv += ["--harness", harness, "--account", str(kwargs.get("account", self.account)), "--mode", mode, "--origin", origin]
        elif verb == "stop" and origin == "app-off":
            argv += ["--origin", origin]
        elif verb == "succeed" and kwargs.get("account_walled"):
            argv += ["--account-walled"]
        if kwargs.get("brief") is not None:
            argv += ["--brief-file", str(kwargs["brief"])]
        if kwargs.get("keep_brief"):
            argv.append("--keep-brief")
        result = subprocess.run(argv, env=kwargs.get("env", self.env), capture_output=True, text=True, timeout=120)
        self.stderr = result.stderr
        try:
            return validate(result.stdout, result.returncode, verb, kwargs.get("duplicate_boot", False)), result.returncode
        except AssertionError:
            self.fail(verb + " exit=" + str(result.returncode) + " answered " + result.stdout + result.stderr
                      + "\n" + self.diagnostics())

    def marked(self):
        """status --mark-unread's answer, its default key set checked once its
        two added fields, unread and controller, are taken out beside it."""
        result = subprocess.run([str(SCRIPT), "status", "--home", str(self.home), "--mark-unread"],
                                env=self.env, capture_output=True, text=True, timeout=120)
        answer = json.loads(result.stdout)
        added = answer.pop("unread"), answer.pop("controller")
        validate(json.dumps(answer), result.returncode, "status")
        return (answer, *added)

    def wait(self, state="running", reason=None, seconds=90):
        deadline = time.monotonic() + seconds
        answer = None
        while time.monotonic() < deadline:
            answer, _ = self.call("status")
            if answer["state"] == state and (reason is None or answer["reason"] == reason):
                return answer
            if answer["state"] in ("blocked", "failed") and state not in ("blocked", "failed"):
                break
            time.sleep(0.2)
        self.fail("state did not settle: " + str(answer) + "\n" + self.diagnostics())

    def settled(self, seconds=90):
        # No intent of the runtime's open: its jobs and the detached start ended.
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if not self.fleet.exists() or not [intent for intent in json.loads(self.fleet.read_text()).get("intents", [])
                                               if not intent.get("completed_at")]:
                return
            time.sleep(0.2)

    def diagnostics(self):
        log = self.record.with_name("session.log")
        parts = [self.fleet.read_text() if self.fleet.exists() else "fleet=absent",
                 " ".join(str(path.relative_to(self.home)) for path in sorted(self.home.rglob("*"))
                          if ".agents" not in path.parts),
                 log.read_text() if log.exists() else "session-log=absent",
                 self.rows.read_text() if self.rows.exists() else "rows=absent"]
        return "\n".join(parts)

    def started(self):
        if not self.rows.exists():
            return []
        return [json.loads(line) for line in self.rows.read_text().splitlines() if "argv" in json.loads(line)]

    def prompts(self):
        return [json.loads(line)["prompt"] for line in self.rows.read_text().splitlines() if "prompt" in json.loads(line)]

    def controller(self):
        return json.loads(self.fleet.read_text())["controller"]

    def windows(self):
        return subprocess.run(["tmux", "-L", self.label, "list-windows", "-t", "=jarvis", "-F", "#{window_id}"],
                              capture_output=True, text=True, env=self.env).stdout.split()

    def assert_session_kept(self):
        self.assertEqual(len(self.windows()), 1, "the stop ended the home's session")

    @staticmethod
    def seat_of(controller):
        """The terminal a recorded controller runs in on its host."""
        return controller.get("pane")

    @staticmethod
    def watch_key(controller):
        """How `succeed --usage-wall` and `--provider-stop` name a recorded controller's terminal."""
        return f'{controller["server"]} {controller["pane"]}'

    # The Start flag that names the terminal a person started a session in.
    ADOPT_FLAG = "--adopt-pane"

    def hand_started(self, name, argv):
        """ARGV started by hand in the home, in a pane of the owner's own
        server: the pane, the environment of a caller in another pane
        there, and whether that other pane still stands. A pane whose
        program ends stays, dead, as a finished terminal does."""
        owner = self.stand_in(name, "kept-" + name)
        self.tmux_read(owner, "set-option", "-w", "-t", "=" + name + ":", "remain-on-exit", "on")
        self.tmux_read(owner, "send-keys", "-t", "=" + name + ":",
                       "cd " + shlex.quote(str(self.home)) + " && exec " + shlex.join(argv), "Enter")
        return SimpleNamespace(terminal=self.pane_of(owner, name), env=self.inside_env(owner, "kept-" + name),
                               server=owner,
                               unrelated=lambda: self.tmux_read(owner, "has-session", "-t", "=kept-" + name).returncode == 0)

    def finish(self, hand, pid):
        """HAND's terminal finished: its program ended, the pane kept dead."""
        os.kill(pid, signal.SIGKILL)
        deadline = time.monotonic() + 10
        while self.tmux_read(hand.server, "display-message", "-p", "-t", hand.terminal, "#{pane_dead}").stdout.strip() != "1":
            self.assertLess(time.monotonic(), deadline, "the pane never read dead")
            time.sleep(0.05)

    def restart_host(self):
        """A machine restart as the home's host sees it: every session on it ended."""
        subprocess.run(["tmux", "-L", self.label, "kill-server"], capture_output=True, env=self.env)

    def home_terminal(self):
        """Where the home's controller runs: the private server and its session.
        With no private server running, the server reads empty and matches no terminal."""
        return (subprocess.run(["tmux", "-L", self.label, "display-message", "-p", "#{socket_path}"], env=self.env,
                               capture_output=True, text=True).stdout.strip(), "jarvis")

    def test_terminal_reads_the_pane_under_the_c_locale(self):
        name = "café controller"
        socket = self.stand_in(name.encode("utf-8"))
        ids = self.tmux_read(socket, "display-message", "-p", "#{window_id} #{pane_id}")
        self.assertEqual(ids.returncode, 0, ids.stderr)
        window, pane = ids.stdout.split()
        # Python picks the subprocess decoder from its own locale at startup.
        probe = """
import codecs
import json
import locale
import runpy
import sys

assert codecs.lookup(locale.getpreferredencoding(False)).name == "ascii"
script, home, socket, pane = sys.argv[1:]
session = runpy.run_path(script)["Session"](home)
status = {"live": True, "recorded": {"server_socket": socket, "pane": pane}}
print(json.dumps(session.terminal(status)))
"""
        result = subprocess.run(
            [sys.executable, "-c", probe, str(SKILLS / "jarvis/scripts/lib/session.py"), str(self.home), socket, pane],
            env=self.env | {"JARVIS_BASH": self.env["JARVIS_TEST_BASH"], "LC_ALL": "C", "PYTHONUTF8": "0"},
            capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         {"host": "tmux", "server": socket, "session": name, "window": window, "pane": pane})

    def test_start_status_stop_and_resume_on_the_controller_record(self):
        # The failure each step stops: a controller opened on the caller's own
        # server, a second launch beside a live one, a stop that ends the
        # home's session or recalls delivered work, a resume that opens a new
        # native session, and a dead harness still read as running.
        self.assertEqual(self.call("status")[0]["reason"], "never-started")
        other = self.stand_in("caller")
        brief = self.root / "brief.md"
        brief.write_text("Keep notes in the progress log.\n")
        inside = self.inside_env(other, "caller")
        answer, code = self.call("start", brief=brief, env=inside)
        self.assertIn((answer["state"], code), (("starting", 0), ("running", 0)), self.stderr)
        first = self.wait(reason="new-no-record")
        self.assertEqual((first["home"], first["account"], first["harness"]), (str(self.home), str(self.account), "claude"))
        self.assertEqual((first["terminal"]["server"], first["terminal"]["session"]), self.home_terminal())
        under_c, _ = self.call("status", env=self.env | {"LC_ALL": "C"})
        self.assertEqual((under_c["state"], under_c["terminal"]), ("running", first["terminal"]))
        caller_panes = self.tmux_read(other, "list-panes", "-a", "-F", "#{pane_id}").stdout.split()
        self.assertEqual(len(caller_panes), 1, "the caller's server took a window")
        launched = self.started()
        self.assertEqual(len(launched), 1)
        # The watch loop's read names the controller by its native session
        # and its pane.
        _, unread, first_identity = self.marked()
        self.assertEqual((unread, first_identity["session_id"], first_identity["pane"]),
                         (False, launched[0]["id"], first["terminal"]["pane"]))
        self.assertEqual((launched[0]["cwd"], launched[0]["account"]), (str(self.home), str(self.account)))
        # Jarvis acts on the owner's desktop: its session keeps the live
        # display. On Herdr only DISPLAY is held: WAYLAND_DISPLAY in a Herdr
        # controller's terminal is the open Herdr display Proposal's.
        if self.HOST_SETTINGS:
            self.assertEqual(launched[0]["display"][1], ":fixture")
        else:
            self.assertEqual(launched[0]["display"], ["fixture-wayland", ":fixture"])
        self.assertIn("--session-id", launched[0]["argv"])
        (prompt,) = self.prompts()
        self.assertIn(START_SECTION_COMMAND, prompt)
        self.assertEqual(prompt, START_BRIEF + " Keep notes in the progress log.")
        self.assertEqual(self.controller().get("seat"), "jarvis", "the start names the Jarvis seat")
        self.assertEqual(self.call("start")[0]["reason"], "existing")
        self.assertEqual(len(self.started()), 1, "a second launch beside the live one")
        # A version 1 record kept no report start: the matching start gives it one.
        self.record.write_text(json.dumps({"v": 1, "home": str(self.home), "state": "running", "reason": "existing"}))
        self.assertEqual(self.call("start")[0]["reason"], "existing")
        self.assertIsInstance(json.loads(self.record.read_text())["report_started_at"], int)
        # Delivered work outlives a stop.
        outbox = self.record.with_name("forward.json")
        outbox.write_text('{"entries":[{"id":"k1"}]}\n')
        mail = self.home / "tmp/lane-mail/overseer/inbox.jsonl"
        mail.parent.mkdir(parents=True, exist_ok=True)
        mail.write_text('{"id":"m1"}\n')
        self.assertEqual(self.call("stop")[0]["state"], "stopping")
        self.wait("stopped", "stopped")
        self.assertEqual((outbox.read_text(), mail.read_text()), ('{"entries":[{"id":"k1"}]}\n', '{"id":"m1"}\n'))
        self.assert_session_kept()
        self.call("start")
        self.wait(reason="resumed")
        resumed = self.started()[-1]["argv"]
        self.assertEqual(resumed[resumed.index("--resume") + 1], launched[0]["id"])
        # A resume of the same conversation is another controller.
        self.assertNotEqual(self.marked()[2], first_identity)
        self.call("stop")
        self.wait("stopped", "stopped")
        self.call("start", mode="new")
        self.wait(reason="new-requested")
        self.assertNotEqual(self.started()[-1]["id"], launched[0]["id"])
        running_identity = self.marked()[2]
        os.kill(self.started()[-1]["pid"], signal.SIGKILL)
        self.wait("stopped", "ended", seconds=30)
        # The exited controller is named as it was while it ran.
        self.assertEqual(self.marked()[1:], (False, running_identity))

    def test_a_start_on_a_walled_account_refuses_before_its_window_opens(self):
        # The failure it stops: a Start on the spent account an ended
        # controller ran on opens a window that closes at once and leaves a
        # start failure, so the watch loop never hands Jarvis to an account
        # with room. An account past the selection bound but not spent still
        # runs the start, as it did before Start judged it.
        roomy = self.plant_account("claude-b", 20)
        self.call("start", mode="new")
        self.wait(reason="new-no-record")
        os.kill(self.started()[-1]["pid"], signal.SIGKILL)
        self.wait("stopped", "ended", seconds=30)
        # Each row starts from an ended controller, its accounts reading the
        # percent of their week USED names. OPENED is the reason the start
        # runs under, None for a refusal. The roomy row's recorded account is
        # still spent, so a judge of the recorded account in place of the
        # stated one refuses it.
        rows = (("resume", self.account, {self.account: 100}, None),
                ("new", self.account, {self.account: 100}, None),
                ("new", roomy, {self.account: 100, roomy: 20}, "new-selection-changed"),
                ("new", self.account, {self.account: 96}, "new-selection-changed"))
        for mode, account, used, opened in rows:
            with self.subTest(mode=mode, account=account.name, used=used[account]):
                for measured, percent in used.items():
                    self.measure(measured, percent)
                identity = self.marked()[2]
                windows, launched = self.windows(), len(self.started())
                answer, code = self.call("start", mode=mode, account=account)
                if opened:
                    self.assertIn((answer["state"], code), (("starting", 0), ("running", 0)), self.stderr)
                    after = self.wait(reason=opened)
                    self.assertEqual((after["account"], len(self.started())), (str(account), launched + 1))
                    os.kill(self.started()[-1]["pid"], signal.SIGKILL)
                    self.wait("stopped", "ended", seconds=30)
                    continue
                self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "account-walled", 1),
                                 self.stderr)
                self.assertIn(str(account), answer["detail"])
                self.assertEqual((self.windows(), len(self.started())), (windows, launched))
                status, unread, controller = self.marked()
                self.assertEqual((status["state"], status["reason"], unread, controller),
                                 ("stopped", "ended", False, identity))
                self.assertIsNone(json.loads(self.record.read_text()).get("failure"))

    def test_stop_and_off_during_start_end_the_pending_controller(self):
        scoped_tmux = reached_through_path(self.root)
        ready, release = self.root / "launch-ready", self.root / "launch-release"
        barrier = Path(self.env["PATH"].split(os.pathsep)[0]) / "tmux"
        # Only the launch waits: status and Stop still reach the private server.
        barrier.write_text("#!" + sys.executable + "\n"
                           "import os, sys, time\nfrom pathlib import Path\n"
                           "if 'load-buffer' in sys.argv[1:]:\n"
                           "    Path(" + repr(str(ready)) + ").touch()\n"
                           "    deadline = time.monotonic() + 90\n"
                           "    while not Path(" + repr(str(release)) + ").exists():\n"
                           "        if time.monotonic() >= deadline: sys.exit(124)\n"
                           "        time.sleep(0.05)\n"
                           "os.execv(" + repr(scoped_tmux) + ", ['tmux', *sys.argv[1:]])\n")
        barrier.chmod(0o755)
        for origin, state, reason in (("manual", "stopped", "stopped"), ("app-off", "off", "app-off")):
            with self.subTest(origin=origin):
                ready.unlink(missing_ok=True)
                release.unlink(missing_ok=True)
                try:
                    answer, code = self.call("start", mode="new")
                    self.assertEqual((answer["state"], code), ("starting", 0), self.stderr)
                    deadline = time.monotonic() + 30
                    while not ready.exists() and time.monotonic() < deadline:
                        time.sleep(0.05)
                    self.assertTrue(ready.exists(), self.diagnostics())
                    self.assertIsNone(self.call("status")[0]["terminal"], "controller published before the barrier")
                    stopped = subprocess.run([str(SCRIPT), "stop", "--home", str(self.home),
                                              *(["--origin", origin] if origin == "app-off" else [])],
                                             env=self.env, capture_output=True, text=True, timeout=120)
                    self.assertEqual(stopped.returncode, 0, stopped.stderr)
                finally:
                    release.touch()
                try:
                    deadline = time.monotonic() + 90
                    while list(self.record.parent.glob("start-request-*.json")) and time.monotonic() < deadline:
                        time.sleep(0.1)
                    self.assertFalse(list(self.record.parent.glob("start-request-*.json")), self.diagnostics())
                    self.settled()
                    answer, _ = self.call("status")
                    self.assertEqual((answer["state"], answer["reason"], answer["terminal"]),
                                     (state, reason, None), self.diagnostics())
                    validate(stopped.stdout, stopped.returncode, "stop")
                    if origin == "app-off":
                        self.assertEqual(self.call("start")[0]["reason"], "app-off")
                        if BootReceiptScenario.applicable:
                            self.assertEqual(self.call("start", origin="boot", duplicate_boot=True)[0]["state"], "off")
                        self.assertIsNone(self.call("status")[0]["terminal"])
                finally:
                    self.call("stop")
                    self.wait(state, reason)
                    self.settled()

    def test_a_start_that_fails_after_its_brief_is_written_settles_and_succeed_runs(self):
        # The failure it stops: a start that ends unconfirmed, or with no
        # answer at all, after Jarvis wrote and removed its brief, leaves the
        # record `starting` for good or names no failure, and `succeed`
        # refuses record-unreadable once the session runs. Copilot kept its
        # brief unsent past the bound (its Enter swallowed here, then pressed
        # by hand as the live run did); a runtime can die at the paste.
        scoped_tmux = reached_through_path(self.root)
        fault, answered = self.root / "start-fault", self.root / "start-answered"
        shim = Path(self.env["PATH"].split(os.pathsep)[0]) / "tmux"
        shim.write_text("#!" + sys.executable + "\n"
                        "import os, signal, subprocess, sys, time\nfrom pathlib import Path\n"
                        "fault = Path(" + repr(str(fault)) + ")\n"
                        "mode = fault.read_text() if fault.exists() else ''\n"
                        "real = [" + repr(scoped_tmux) + ", *sys.argv[1:]]\n"
                        "if 'load-buffer' in sys.argv:\n"
                        "    data = sys.stdin.buffer.read()\n"
                        "    if mode in ('swallow', 'kill') and b'jarvis/SKILL.md' in data:\n"
                        "        if mode == 'kill':\n"
                        # The kill waits for Start's answer: a kill before
                        # Start's last status read lets that read settle the
                        # dead start and answer running.
                        "            deadline = time.monotonic() + 90\n"
                        "            while not Path(" + repr(str(answered)) + ").exists():\n"
                        "                if time.monotonic() >= deadline: sys.exit(124)\n"
                        "                time.sleep(0.05)\n"
                        "            fault.unlink()\n"
                        "            os.kill(os.getppid(), signal.SIGKILL)\n"
                        "            sys.exit(1)\n"
                        "        fault.write_text('armed')\n"
                        "    sys.exit(subprocess.run(real, input=data).returncode)\n"
                        "if mode == 'armed' and 'send-keys' in sys.argv and sys.argv[-1] == 'Enter':\n"
                        "    fault.unlink()\n"
                        "    sys.exit(0)\n"
                        "os.execv(real[0], ['tmux', *sys.argv[1:]])\n")
        shim.chmod(0o755)
        for mode in ("swallow", "kill"):
            with self.subTest(mode=mode):
                answered.unlink(missing_ok=True)
                fault.write_text(mode)
                try:
                    answer, code = self.call("start", mode="new")
                finally:
                    answered.touch()
                self.assertEqual((answer["state"], code), ("starting", 0), self.stderr)
                deadline = time.monotonic() + 90
                while list(self.record.parent.glob("start-request-*.json")) and time.monotonic() < deadline:
                    time.sleep(0.1)
                self.assertFalse(list(self.record.parent.glob("start-request-*.json")), self.diagnostics())
                self.assertFalse(fault.exists(), "the fault never fired\n" + self.diagnostics())
                failure = json.loads(self.record.read_text())["failure"]
                self.assertEqual((failure or {}).get("state"), "failed", self.diagnostics())
                if mode == "swallow":
                    opened = [intent for intent in json.loads(self.fleet.read_text())["intents"]
                              if not intent.get("completed_at")]
                    pane = opened[0]["phase"]["pane"]
                    subprocess.run([scoped_tmux, "-L", self.label, "send-keys", "-t", pane, "Enter"],
                                   env=self.env, check=True)
                self.wait("running")
                answer, code = self.call("succeed")
                self.assertEqual((answer["state"], answer["reason"], code), ("running", "new-requested", 0), self.stderr)
                self.settled()
                self.call("stop")
                self.wait("stopped", "stopped")
                self.settled()

    def test_a_register_from_the_managed_pane_keeps_jarvis_s_own_succession(self):
        # Wanted outcome 1: no command the session runs from its own managed
        # pane changes which hand-over its seat gets. A register there binds
        # the same pane again; its turn end past the context mark is still
        # told Jarvis's own succession, never orch's.
        self.call("start")
        terminal = self.wait(reason="new-no-record")["terminal"]
        server = subprocess.run(["tmux", "-S", terminal["server"], "display-message", "-p", "#{pid}"], env=self.env,
                                capture_output=True, text=True, check=True).stdout.strip()
        pane = self.env | {"TMUX": terminal["server"] + "," + server + ",0", "TMUX_PANE": terminal["pane"],
                           "CLAUDE_CONFIG_DIR": str(self.account), "PWD": str(self.home)}
        registered = subprocess.run([str(SKILLS / "orch/scripts/orch-runtime"), "register", "--fleet"], cwd=self.home, env=pane,
                                    capture_output=True, text=True, timeout=60)
        self.assertEqual(registered.returncode, 0, registered.stdout + registered.stderr)
        self.assertEqual(self.controller().get("seat"), "jarvis", "the register dropped the seat")
        session = self.started()[-1]["id"]
        transcript = next(self.account.glob("projects/*/" + session + ".jsonl"))
        with transcript.open("a") as stream:
            stream.write(json.dumps({"type": "assistant", "message": {"model": "claude-opus-4-5", "usage": {
                "input_tokens": 1, "cache_read_input_tokens": 649992, "cache_creation_input_tokens": 0,
                "output_tokens": 7}}}) + "\n")
        hooks = self.root / "install/.claude/hooks"
        hooks.mkdir(parents=True)
        ended = subprocess.run([str(SKILLS / "orch/scripts/orch-runtime"), "turn-end", "--hook-dir", str(hooks)],
                               input=json.dumps({"session_id": session, "transcript_path": str(transcript)}),
                               cwd=self.home, env=pane, capture_output=True, text=True, timeout=60)
        self.assertEqual(ended.returncode, 2, ended.stdout + ended.stderr)
        self.assertIn("jarvis-session succeed --home " + str(self.home), ended.stderr)

    def test_start_leaves_first_run_setup_to_the_account_owner(self):
        config = self.account / ".claude.json"
        config.write_text("{}")
        answer, code = self.call("start")
        self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "trust-required", 1), self.stderr)
        self.assertIn(str(self.account), answer["detail"])
        self.assertEqual(config.read_text(), "{}")
        self.assertEqual(self.started(), [])

    def test_server_outlives_the_unit_that_started_it(self):
        # The manager is a fixture: it records the scope and executes only
        # the test's command. No row reaches the host's user manager.
        manager = self.root / "bin/systemd-run"
        calls = self.root / "scope.jsonl"
        manager.write_text("#!" + sys.executable + "\nimport json,os,sys\n"
                           + "with open(" + repr(str(calls)) + ",'a') as out: out.write(json.dumps(sys.argv[1:])+'\\n')\n"
                           + "if os.environ.get('FIXTURE_SCOPE_REFUSED'): sys.exit('scope fixture refused')\n"
                           + "os.execvp(sys.argv[6],sys.argv[6:])\n")
        manager.chmod(0o755)
        uid = str(os.getuid())
        user = "/user.slice/user-" + uid + ".slice/user@" + uid + ".service/"
        read = Path.read_text
        for name, cgroup, refused in (("scope", "0::" + user + "agents.slice/start.service\n", False),
                                      ("refused", "0::" + user + "agents.slice/start.service\n", True),
                                      ("login", "0::/user.slice/session-1.scope\n", False)):
            with self.subTest(row=name):
                self.tmux_read(self.server_path(), "kill-server")
                env = self.env | {"JARVIS_BASH": self.env["JARVIS_TEST_BASH"]}
                if refused:
                    env["FIXTURE_SCOPE_REFUSED"] = "1"
                def planted(path, *args, **kwargs):
                    return cgroup if str(path) == "/proc/self/cgroup" else read(path, *args, **kwargs)
                with patch.dict(os.environ, env, clear=True), patch.object(Path, "read_text", planted):
                    module = runpy.run_path(str(SKILLS / "jarvis/scripts/lib/session.py"))
                    session = module["Session"](self.home)
                    errors = io.StringIO()
                    # environment() keeps only transport. A fixture refusal
                    # travels in the manager's executable, as a real refusal does.
                    if refused:
                        manager.write_text("#!/bin/sh\necho scope-fixture-refused >&2\nexit 1\n")
                    with contextlib.redirect_stderr(errors):
                        socket = session.server("claude")
                self.assertEqual(self.tmux_read(socket, "has-session", "-t", "=jarvis").returncode, 0)
                self.assertEqual("tmux-scope=unavailable" in errors.getvalue(), refused)
                self.assertEqual(self.tmux_read(socket, "kill-server").returncode, 0)
                if name == "scope":
                    self.assertTrue(calls.exists(), "the server did not ask for its own scope")
                    rows = [json.loads(line) for line in calls.read_text().splitlines()]
                    self.assertEqual([row[:5] for row in rows], [["--user", "--scope", "--quiet", "--collect", "--slice=agents.slice"]] * 2)
                    self.assertEqual([row[5] for row in rows], ["true", "tmux"])

    def server_path(self):
        scope = Path(os.environ[SCOPE])
        return str(scope / "sockets" / ("tmux-" + str(os.getuid())) / self.label)

    def test_a_start_whose_account_cannot_sign_in_asks_for_the_sign_in(self):
        # A start on an account the harness reports signed out answers what
        # the person must do, never running.
        self.fixture["unsigned"] = [str(self.account)]
        self.write_fixture()
        self.call("start")
        answer = self.wait("blocked", "sign-in-required")
        self.assertTrue(answer["detail"])
        self.assertIsNone(answer["terminal"])

    def test_app_off_blocks_starts_and_a_repeated_boot_never_relaunches(self):
        # The VGS contract: Off holds until app-on, and a boot start the
        # machine already made answers without a second launch.
        self.assertEqual(self.call("stop", origin="app-off")[0]["state"], "off")
        answer, code = self.call("start")
        self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "app-off", 1))
        self.assertEqual(self.started(), [])
        self.call("start", origin="app-on")
        self.wait()
        if BootReceiptScenario.applicable:
            self.call("stop")
            self.wait("stopped", "stopped")
            self.call("start", origin="boot")
            self.wait()
            self.call("stop")
            self.wait("stopped", "stopped")
            answer, _ = self.call("start", origin="boot", duplicate_boot=True)
            self.assertEqual((answer["state"], len(self.started())), ("stopped", 2), "the same boot launched again")

    def test_resume_brings_back_the_delegate_then_each_lane_then_each_overseer(self):
        # The failures it stops: a delegate started fresh in place of its
        # recorded conversation, two sessions launching at once, an overseer
        # opening before its lanes are back, one refusal ending the run, a
        # fresh lane read as resumed, and a session that was not running
        # brought back.
        # The skills tree runs this package with orch-runtime behind a
        # recorder: each call passes to the real one unless an answer stands
        # for its folder and words, as KEN-5605's verbs print them
        # (skills/orch/runtime/src/main.rs resume_controller, relaunch_lane).
        tree = self.root / "skills"
        tree.mkdir()
        shutil.copytree(SKILLS / "jarvis", tree / "jarvis", symlinks=True)
        for package in ("agent-runtime", "mailbox"):
            (tree / package).symlink_to(SKILLS / package, target_is_directory=True)
        (tree / "orch/scripts").mkdir(parents=True)
        for entry in (SKILLS / "orch").iterdir():
            if entry.name != "scripts":
                (tree / "orch" / entry.name).symlink_to(entry)
        for entry in (SKILLS / "orch/scripts").iterdir():
            if entry.name != "orch-runtime":
                (tree / "orch/scripts" / entry.name).symlink_to(entry)
        calls, answers = self.root / "orch-calls.jsonl", self.root / "orch-answers.json"
        answers.write_text("{}")
        recorder = tree / "orch/scripts/orch-runtime"
        recorder.write_text("#!" + sys.executable + "\n" + "\n".join((
            "import json, os, subprocess, sys, time",
            "from pathlib import Path",
            "real, calls, answers, fleet, rows = " + repr((str(SKILLS / "orch/scripts/orch-runtime"), str(calls),
                                                         str(answers), str(self.fleet), str(self.rows))),
            "key = os.getcwd() + ' ' + ' '.join(sys.argv[1:])",
            "begin = time.monotonic()",
            "intents = json.loads(Path(fleet).read_text()).get('intents', []) if Path(fleet).exists() else []",
            "launches = [json.loads(l) for l in Path(rows).read_text().splitlines()] if Path(rows).exists() else []",
            "planted = json.loads(Path(answers).read_text()).get(key)",
            "if planted:",
            "    time.sleep(0.2)",
            "    sys.stdout.write(planted.get('stdout', '')); sys.stderr.write(planted.get('stderr', ''))",
            "    code = planted['code']",
            "else:",
            "    code = subprocess.run([real, *sys.argv[1:]]).returncode",
            "with open(calls, 'a') as stream:",
            "    stream.write(json.dumps({'key': key, 'begin': begin, 'end': time.monotonic(),",
            "                             'open': [i['id'] for i in intents if not i.get('completed_at')],",
            "                             'resumed': any('--resume' in l.get('argv', []) for l in launches)}) + '\\n')",
            "sys.exit(code)")) + "\n")
        recorder.chmod(0o755)
        registry = self.root / "registry.json"
        registry.write_text("[]")
        kendex = Path(self.env["PATH"].split(os.pathsep)[0]) / "kendex"
        kendex.write_text('#!/bin/sh\n[ "$*" = "project list --json" ] || exit 97\ncat ' + shlex.quote(str(registry)) + "\n")
        kendex.chmod(0o755)

        def resume():
            result = subprocess.run([str(tree / "jarvis/scripts/jarvis-session"), "resume", "--home", str(self.home)],
                                    env=self.env, capture_output=True, text=True, timeout=300)
            lines = []
            for line in result.stdout.splitlines():
                outcome, *fields = shlex.split(line)
                lines.append((outcome, dict(field.split("=", 1) for field in fields)))
            return lines, result.returncode, result.stderr

        def delegate(outcome, cause=None):
            return (outcome, {"kind": "delegate", "checkout": str(self.home), **({"cause": cause} if cause else {})})

        # No recorded delegate: nothing starts.
        lines, code, err = resume()
        self.assertEqual((lines, code), ([delegate("refused", "new-no-record")], 1), err)
        self.assertEqual(self.started(), [])

        self.call("start")
        self.wait(reason="new-no-record")
        clean = {k: v for k, v in self.env.items() if not k.startswith(("ORCH_", "KENDEX_", "GIT_"))}

        def checkout(name, controller, lanes):
            path = self.root / name
            path.mkdir()
            for words in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
                subprocess.run(["git", "-C", str(path), *words], check=True, capture_output=True, env=clean)
            runtime = str(SKILLS / "orch/scripts/orch-runtime")
            for words in (("state", "init", "--fleet"), ("state", "set", "--fleet", "/controller", json.dumps(controller)),
                          ("state", "set", "--fleet", "/lanes", json.dumps(lanes))):
                subprocess.run([runtime, *words], cwd=path, env=clean, check=True, capture_output=True)
            return path

        socket = str(self.root / "fleet.sock")
        overseer = {"pane": "%1", "server": "1", "server_socket": socket, "harness": "claude", "cwd": "/"}
        lane = lambda item, harness="claude", **more: dict({"item": item, "status": "running", "harness": harness,
                                                            "session_id": "s-" + item}, **more)
        a = checkout("a", dict(overseer, session_id="overseer-a"),
                     [lane("KEN-1"), lane("KEN-2", "copilot", session_id=None), lane("KEN-5", host="vm1"),
                      lane("KEN-7", status="stopped")])
        # B's overseer recorded no native id, and its KEN-3 no harness: the
        # real verbs refuse both, closing nothing.
        b = checkout("b", overseer, [lane("KEN-3", harness=None), lane("KEN-4")])
        c = checkout("c", dict(overseer, session_id="overseer-c", off={"at": "2026-11-01T00:00:00Z", "generation": 1}),
                     [lane("KEN-6")])
        resumed_line = lambda text: {"code": 0, "stdout": text + "\n"}
        answers.write_text(json.dumps({
            str(a) + " resume-controller --fleet": resumed_line(
                "controller-resumed intent=i1 generation=2 pane=%9 session=overseer-a socket=" + socket),
            str(a) + " lane relaunch --fleet KEN-1": resumed_line("resumed item=KEN-1 route=resume account=-"),
            str(a) + " lane relaunch --fleet KEN-2": resumed_line("resumed item=KEN-2 route=fresh account=-"),
            str(b) + " lane relaunch --fleet KEN-4": resumed_line("resumed item=KEN-4 route=resume account=-"),
            str(c) + " lane relaunch --fleet KEN-6": {"code": 3, "stderr": "orch-runtime: launch-failed item=KEN-6 "
                                                                         "close=i8 refusal=account-walled\n"}}))
        registry.write_text(json.dumps([{"folder": str(folder), "state": "ok", "worktree": None}
                                        for folder in (self.home, a, b, c)]))
        # The restart: the home's server and the delegate in it are gone.
        self.restart_host()
        self.wait("stopped", "ended", seconds=30)

        lines, code, err = resume()
        lane_line = lambda outcome, root, item, **more: (outcome, dict(kind="lane", checkout=str(root), item=item, **more))
        self.assertEqual(lines, [
            delegate("resumed"),
            lane_line("resumed", a, "KEN-1", route="resume"), lane_line("resumed", a, "KEN-2", route="fresh"),
            lane_line("refused", b, "KEN-3", cause="harness-unrecorded"),
            lane_line("resumed", b, "KEN-4", route="resume"),
            lane_line("refused", c, "KEN-6", cause="launch-failed", close="i8", refusal="account-walled"),
            ("resumed", {"kind": "overseer", "checkout": str(a)}),
            ("refused", {"kind": "overseer", "checkout": str(b), "cause": "session-unrecorded",
                         "field": "session_id", "pane": "%1"})],
            err + self.diagnostics())
        self.assertEqual(code, 1)
        resumed = self.started()[-1]["argv"]
        self.assertEqual((len(self.started()), resumed[resumed.index("--resume") + 1]), (2, self.started()[0]["id"]))
        steps = [row for row in map(json.loads, calls.read_text().splitlines())
                 if row["key"].split(" ", 1)[1].startswith(("resume-controller", "lane relaunch"))]
        self.assertEqual([row["key"] for row in steps], [
            *(str(root) + " lane relaunch --fleet " + item for root, item in
              ((a, "KEN-1"), (a, "KEN-2"), (a, "KEN-5"), (b, "KEN-3"), (b, "KEN-4"), (c, "KEN-6"))),
            str(a) + " resume-controller --fleet", str(b) + " resume-controller --fleet"])
        # Each step began once the delegate's start had settled and the step
        # before it had ended.
        self.assertTrue(all(row["open"] == [] and row["resumed"] for row in steps), steps)
        self.assertTrue(all(later["begin"] >= earlier["end"] for earlier, later in zip(steps, steps[1:])), steps)

        # The rerun with every session still running, as orch answers a live
        # overseer (skills/orch/tests/rust/controller.rs overseer-live) and a
        # live lane (skills/orch/tests/rust/effects.rs lane-live): nothing
        # starts and it succeeds, a linked worktree of a checkout passed over.
        # A checkout not mounted yet then fails it, beside an overseer whose
        # start failed for another cause. KEN-6's relaunch closed it and then
        # failed its launch, so orch left it stopped and marked with that
        # close (skills/orch/tests/rust/effects.rs
        # lane_relaunch_whose_launch_fails_after_the_close_names_the_close):
        # each rerun relaunches it.
        subprocess.run([str(SKILLS / "orch/scripts/orch-runtime"), "state", "set", "--fleet", "/lanes",
                        json.dumps([lane("KEN-6", status="stopped", restart_closed="i8")])],
                       cwd=c, env=clean, check=True, capture_output=True)
        lane_live = lambda item: {"code": 1, "stdout": json.dumps({"protocol": "orch-runtime-v1", "ok": False, "refusal": {
            "key": "lane-live", "fields": [["item", item], ["status", "running"]]}}) + "\n"}
        resume_failed = lambda intent, note: {"code": 3, "stdout": "controller-resume-failed intent=" + intent + " note="
                                                                   + note + " cause=x\n"}
        lanes = [lane_line("resumed", a, "KEN-1"), lane_line("resumed", a, "KEN-2"),
                 lane_line("resumed", c, "KEN-6", route="resume")]
        live = [delegate("resumed"), *lanes, ("resumed", {"kind": "overseer", "checkout": str(a)})]
        unmounted = self.root / "unmounted"
        for listed, overseer_answer, expected, exit in (
                ([{"folder": str(self.root / "a-linked"), "state": "ok", "worktree": {"main": str(a)}}],
                 resume_failed("i2", "overseer-live"), live, 0),
                ([{"folder": str(unmounted), "state": "folder-not-found", "worktree": None}],
                 resume_failed("i3", "tmux-server-unstarted"),
                 [delegate("resumed"),
                  ("refused", {"kind": "fleet", "checkout": str(unmounted), "cause": "folder-not-found"}), *lanes,
                  ("refused", {"kind": "overseer", "checkout": str(a), "cause": "controller-resume-failed",
                               "intent": "i3", "note": "tmux-server-unstarted", "orch_cause": "x"})], 1)):
            answers.write_text(json.dumps({
                str(a) + " resume-controller --fleet": overseer_answer,
                str(a) + " lane relaunch --fleet KEN-1": lane_live("KEN-1"),
                str(a) + " lane relaunch --fleet KEN-2": lane_live("KEN-2"),
                str(c) + " lane relaunch --fleet KEN-6": resumed_line("resumed item=KEN-6 route=resume account=-")}))
            registry.write_text(json.dumps([{"folder": str(folder), "state": "ok", "worktree": None}
                                            for folder in (self.home, a, c)] + listed))
            lines, code, err = resume()
            self.assertEqual((lines, code), (expected, exit), err + self.diagnostics())
            self.assertEqual(len(self.started()), 2, self.started())

        # The delegate's conversation is gone: the start that tried it fails,
        # as status answers it, and no new conversation opens.
        registry.write_text("[]")
        self.restart_host()
        self.wait("stopped", "ended", seconds=30)
        for transcript in Path(self.started()[0]["account"]).glob("projects/*/" + self.started()[0]["id"] + ".jsonl"):
            transcript.unlink()
        lines, code, err = resume()
        self.assertEqual((lines, code), ([delegate("refused", "launch-failed")], 1), err)
        self.assertEqual(self.call("status")[0]["state"], "failed")
        self.assertTrue(all("--resume" in launch["argv"] for launch in self.started()[1:]), self.started())

    def test_a_version_1_record_is_read_as_the_previous_version(self):
        # The previous writer's shape: its state, reason and detail at the top.
        self.record.parent.mkdir(parents=True)
        planted = json.dumps({"v": 1, "home": str(self.home), "harness": None, "account": None, "origin": "boot",
                              "generation": 0, "terminal": None, "state": "failed", "reason": "launch-failed",
                              "detail": "fixture launch failed", "boot": "boot-1", "app_off": False})
        self.record.write_text(planted)
        answer, code = self.call("status")
        self.assertEqual((answer["state"], answer["reason"], answer["detail"], answer["origin"], answer["boot"], code),
                         ("failed", "launch-failed", "fixture launch failed", "boot", "boot-1", 0), answer)
        self.assertEqual(self.record.read_text(), planted, "the read changed the record")
        answer, code = self.call("stop")
        self.assertEqual((json.loads(self.record.read_text())["v"], answer["state"], code), (2, "stopped", 0), answer)
        self.record.write_text(json.dumps({"v": 1, "home": "/elsewhere", "state": "stopped", "reason": "stopped"}))
        answer, code = self.call("status")
        self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "record-unreadable", 0))
        self.assertIn("/elsewhere", answer["detail"])

    def test_a_record_of_another_form_is_unreadable(self):
        # No record form but this one and the previous is read: a record of
        # another version is never taken for a controller.
        self.record.parent.mkdir(parents=True)
        self.record.write_text(json.dumps({"v": 3, "home": str(self.home), "origin": "manual"}))
        answer, code = self.call("status")
        self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "record-unreadable", 0))
        answer, code = self.call("start")
        self.assertEqual((answer["reason"], code), ("record-unreadable", 1))
        self.assertEqual(self.started(), [])

    def status_with_runtime(self, command, body):
        shim = self.root / "runtime"
        shim.write_text("#!/bin/sh\n" + body)
        shim.chmod(0o755)
        output, errors = io.StringIO(), io.StringIO()
        env = self.env | {"JARVIS_BASH": self.env["JARVIS_TEST_BASH"]}
        argv = [str(SCRIPT), "status", "--home", str(self.home)]
        with patch.dict(os.environ, env, clear=True), patch.object(sys, "argv", argv):
            main = runpy.run_path(str(SCRIPT.parent / "lib/session.py"))["main"]
            main.__globals__[command] = shim
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
                code = main()
        return validate(output.getvalue(), code, "status"), errors.getvalue()

    def test_status_marks_only_a_read_it_could_not_make_unread(self):
        # A recorded Start failure and a refused read both answer blocked or
        # failed with no harness; the watch loop reports only the refused read.
        self.record.parent.mkdir(parents=True)
        for name, record, unread in (
                ("recorded failure", {"v": 1, "home": str(self.home), "harness": None, "account": None, "origin": "boot",
                                      "generation": 0, "terminal": None, "state": "failed", "reason": "launch-failed",
                                      "detail": "fixture launch failed", "boot": "boot-1", "app_off": False}, False),
                ("unreadable record", {"v": 3, "home": str(self.home), "origin": "manual"}, True)):
            with self.subTest(row=name):
                self.record.write_text(json.dumps(record))
                answer, marked, controller = self.marked()
                # Neither row records a controller to name.
                self.assertEqual((marked, controller), (unread, None), answer)

    def test_plain_status_reports_no_local_session_over_a_satellites_saved_start_failure(self):
        self.record.parent.mkdir(parents=True)
        failure = {"state": "failed", "reason": "launch-failed", "detail": "fixture launch failed"}
        planted = json.dumps({"v": 2, "home": str(self.home), "intent": "start", "failure": failure})
        self.record.write_text(planted)
        failed = ("failed", "launch-failed", failure["detail"])
        for name, main_host, expected in (
                ("satellite", "main:/remote/jarvis", ("stopped", "never-started", "")),
                ("main", "", failed),
                ("invalid binding", "not-a-destination", failed)):
            with self.subTest(role=name):
                (self.home / ".env.local").write_text(f"JARVIS_MAIN_HOST='{main_host}'\n")
                answer, code = self.call("status")
                self.assertEqual((answer["state"], answer["reason"], answer["detail"]), expected, answer)
                self.assertEqual((code, answer["terminal"]), (0, None), answer)
                self.assertEqual(self.record.read_text(), planted)

    def test_status_without_setup_or_record(self):
        self.assertFalse(self.record.exists())
        answer, stderr = self.status_with_runtime(
            "ORCH_RUNTIME", "printf '%s\\n' 'orch-runtime: setup-required key=fixture run=setup' >&2\nexit 69\n")
        self.assertEqual((answer["state"], answer["reason"], stderr), ("stopped", "never-started", ""), answer)

    def test_status_names_runtime_that_failed(self):
        self.record.parent.mkdir(parents=True)
        self.record.write_text(json.dumps({"v": 2, "home": str(self.home), "origin": "manual"}))
        with self.subTest(command="orch-runtime state path"):
            answer, _ = self.status_with_runtime(
                "ORCH_RUNTIME", "printf '%s\\n' 'orch-runtime: setup-required key=fixture run=setup' 'second line' >&2\nexit 69\n")
            self.assertEqual((answer["state"], answer["reason"]), ("blocked", "record-unreadable"))
            self.assertEqual(answer["detail"], "orch-runtime state path: orch-runtime: setup-required key=fixture run=setup")
        with self.subTest(command="agent-runtime controller status", reply=False):
            # The shipped wrapper reports exit 69 before it can reply in JSON.
            diagnostic = "agent-runtime: setup-required key=fixture run=setup"
            answer, _ = self.status_with_runtime(
                "AGENT_RUNTIME", "printf '%s\\n' " + shlex.quote(diagnostic) + " 'second line' >&2\nexit 69\n")
            self.assertEqual((answer["state"], answer["reason"]), ("failed", "launch-failed"))
            self.assertEqual(answer["detail"], "agent-runtime controller status: " + diagnostic)
        self.fleet.parent.mkdir()
        self.fleet.write_text("{")
        try:
            with self.subTest(command="agent-runtime controller status"):
                # agent-runtime gives a JSON refusal and a diagnostic; the
                # status CLI keeps stderr silent for a structured refusal.
                answer, _ = self.call("status")
                self.assertEqual(self.stderr, "")
                self.assertEqual((answer["state"], answer["reason"]), ("blocked", "record-unreadable"))
                self.assertEqual(answer["detail"], "agent-runtime controller status: agent-runtime: json-invalid path=" + str(self.fleet))
            with self.subTest(command="agent-runtime controller status", stderr=False):
                agent_runtime = shlex.quote(str(SKILLS / "agent-runtime/scripts/agent-runtime"))
                answer, stderr = self.status_with_runtime("AGENT_RUNTIME", f'exec {agent_runtime} "$@" 2>/dev/null\n')
                self.assertEqual(stderr, "")
                self.assertEqual((answer["state"], answer["reason"]), ("blocked", "record-unreadable"))
                self.assertTrue(answer["detail"].startswith("agent-runtime controller status: " + str(self.fleet)), answer)
        finally:
            self.fleet.unlink()

    # Attach rows drive real tmux clients on pseudo-terminals. A client
    # outside tmux carries no TMUX; one the command runs inside sets both.
    def outside_env(self):
        return {key: value for key, value in self.env.items() if key not in ("TMUX", "TMUX_PANE")} | {"TERM": "xterm-256color"}

    def tmux_read(self, socket, *args):
        return subprocess.run(["tmux", "-S", socket, *args], env=self.outside_env(), capture_output=True, text=True, timeout=10)

    def stand_in(self, *sessions):
        # The owner's default server, played by a server of this fixture's own.
        label = self.label + "-owner"
        tmux = ["tmux", "-L", label, "-f", os.devnull]
        for name in sessions:
            subprocess.run([*tmux, "new-session", "-d", "-s", name, os.environ["JARVIS_TEST_BASH"], "--noprofile", "--norc"],
                           check=True, env=self.outside_env())
        self.addCleanup(subprocess.run, ["tmux", "-L", label, "kill-server"], capture_output=True, env=self.outside_env())
        return subprocess.run([*tmux, "display-message", "-p", "#{socket_path}"], check=True, env=self.outside_env(),
                              capture_output=True, text=True).stdout.strip()

    def pane_of(self, socket, session):
        return self.tmux_read(socket, "display-message", "-p", "-t", "=" + session + ":", "#{pane_id}").stdout.strip()

    def inside_env(self, socket, session):
        line = self.tmux_read(socket, "display-message", "-p", "-t", "=" + session + ":", "#{socket_path},#{pid},#{session_id}")
        return self.outside_env() | {"TMUX": line.stdout.strip(), "TMUX_PANE": self.pane_of(socket, session)}

    def pty_client(self, argv, sockets):
        # The drain keeps the client's terminal writes from filling the pty.
        # Cleanup reaps the client before the stand-in and scratch cleanups.
        primary, secondary = os.openpty()
        fcntl.ioctl(secondary, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        client = subprocess.Popen(argv, stdin=secondary, stdout=secondary, stderr=secondary, env=self.outside_env(),
                                  start_new_session=True)
        os.close(secondary)
        drain = threading.Thread(target=lambda: self.drain(primary), daemon=True)
        drain.start()

        def release():
            for socket in sockets:
                for line in self.tmux_read(socket, "list-clients", "-F", "#{client_pid} #{client_name}").stdout.splitlines():
                    pid, name = line.split(" ", 1)
                    if int(pid) == client.pid:
                        self.tmux_read(socket, "detach-client", "-t", name)
            try:
                client.wait(timeout=5)
            except subprocess.TimeoutExpired:
                client.kill()
                client.wait(timeout=5)
            drain.join(timeout=5)
            os.close(primary)
        self.addCleanup(release)
        return client

    @staticmethod
    def drain(fd):
        try:
            while os.read(fd, 4096):
                pass
        except OSError:
            pass

    def clients(self, socket, deadline=10, until=None):
        # The client rows of one server, once they satisfy until.
        limit = time.monotonic() + deadline
        while True:
            listed = self.tmux_read(socket, "list-clients", "-F", "#{client_pid} #{session_name}")
            rows = listed.stdout.splitlines() if listed.returncode == 0 else []
            if until is None or until(rows) or time.monotonic() >= limit:
                return rows
            time.sleep(0.05)

    def attach(self, env):
        # No terminal on stdin: a regressed exec of tmux attach-session then
        # fails at once rather than drawing on the runner's terminal.
        return subprocess.run([str(SCRIPT), "attach", "--home", str(self.home)], env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=60)

    def test_attach_outside_tmux(self):
        self.call("start")
        terminal = self.wait()["terminal"]
        # The command status prints runs as printed, from a PATH without it.
        prefix = "jarvis-session: attach="
        printed = [line[len(prefix):] for line in self.stderr.splitlines() if line.startswith(prefix)]
        self.assertEqual(len(printed), 1)
        command = shlex.split(printed[0])
        self.assertTrue(os.path.isabs(command[0]), command)
        self.assertEqual(command[1:], ["attach", "--home", str(self.home)])
        client = self.pty_client(command, [terminal["server"]])
        # The command execs the client: the attached client is its process.
        rows = self.clients(terminal["server"], until=bool)
        self.assertEqual(rows, [str(client.pid) + " jarvis"])
        self.call("stop")
        self.wait("stopped")
        self.assertFalse([line for line in self.stderr.splitlines() if line.startswith("jarvis-session: attach=")])

    # The terminals the rows put on PATH. fixture-term takes its command after
    # -e, as a terminal a $TERMINAL names does, and xdg-terminal-exec takes it
    # bare; each runs it on a pseudo-terminal of its own and records its name
    # and what it was handed. FIXTURE_TERMINAL_MODE fail exits 1 with a
    # reason on stderr; idle exits 0 at once, as a launcher handing off to a
    # server can.
    TERMINAL_STUB = """#!/usr/bin/env python3
import fcntl, json, os, pty, struct, sys, termios
name = os.path.basename(sys.argv[0])
if os.environ.get("FIXTURE_TERMINAL_MODE") == "fail":
    sys.exit(name + ": display unavailable")
if os.environ.get("FIXTURE_TERMINAL_MODE") == "idle":
    sys.exit(0)
command = sys.argv[1:] if name == "xdg-terminal-exec" else sys.argv[2:]
assert name == "xdg-terminal-exec" or sys.argv[1] == "-e", sys.argv
assert command[:2] == ["bash", "-lc"], sys.argv
with open(os.environ["FIXTURE_TERMINAL_RECORD"], "w") as stream:
    json.dump({"name": name, "pid": os.getpid(),
               "env": {key: os.environ.get(key) for key in ("TMUX", "TMUX_PANE", "WAYLAND_DISPLAY")}}, stream)
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.execvp(command[0], command)
try:
    while os.read(fd, 4096):
        pass
except OSError:
    pass
os.waitpid(pid, 0)
"""

    def terminal_stubs(self, desktop):
        # fixture-term on PATH always, beside xdg-terminal-exec on the
        # desktop's PATH and beside every other command but it otherwise.
        stubs = self.root / ("terminals" if desktop else "terminals-bare")
        stubs.mkdir(exist_ok=True)
        for name in ("fixture-term", "xdg-terminal-exec") if desktop else ("fixture-term",):
            (stubs / name).write_text(self.TERMINAL_STUB)
            (stubs / name).chmod(0o755)
        return str(stubs) + os.pathsep + (self.env["PATH"] if desktop else self.bare_path())

    def bare_path(self):
        # Every command on PATH but xdg-terminal-exec, so no row resolves the
        # developer's own terminal.
        farm = self.root / "bare-path"
        if farm.exists():
            return str(farm)
        farm.mkdir()
        for directory in self.env["PATH"].split(os.pathsep):
            if not os.path.isdir(directory):
                continue
            for entry in os.scandir(directory):
                if entry.name != "xdg-terminal-exec" and not os.path.lexists(farm / entry.name):
                    (farm / entry.name).symlink_to(entry.path)
        self.assertIsNone(shutil.which("xdg-terminal-exec", path=str(farm)))
        return str(farm)

    # open-window's terminal choice, one row per case: the $TERMINAL the
    # caller sets (None for unset), whether xdg-terminal-exec is on PATH, and
    # the outcome. A $TERMINAL that names a terminal on PATH changes no
    # outcome. The window and refusal tests each run the rows of their
    # outcome.
    TERMINAL_CHOICE = (
        ("xdg-terminal-exec", None, True, "window"),
        ("TERMINAL beside xdg-terminal-exec", "fixture-term", True, "window"),
        ("no xdg-terminal-exec", None, False, "refused"),
        ("TERMINAL, no xdg-terminal-exec", "fixture-term", False, "refused"),
    )

    def choices(self, outcome):
        # The rows of one outcome, each with the TERMINAL (None for unset)
        # and PATH it runs under.
        return [(label, terminal, self.terminal_stubs(desktop))
                for label, terminal, desktop, result in self.TERMINAL_CHOICE if result == outcome]

    @staticmethod
    def chosen(env, terminal, path):
        return {key: value for key, value in env.items() if key != "TERMINAL"} | {"PATH": path} | (
            {"TERMINAL": terminal} if terminal else {})

    def test_attach_opens_a_terminal_window(self):
        self.call("start")
        home = self.wait()["terminal"]["server"]
        owner = self.stand_in("owner")
        original = self.pty_client(["tmux", "-S", owner, "attach-session", "-t", "=owner"], [owner, home])
        before = [str(original.pid) + " owner"]
        self.assertEqual(self.clients(owner, until=bool), before)
        inside = self.inside_env(owner, "owner")

        def release(handed):
            # The terminal ends once its client leaves the home server.
            self.tmux_read(home, "detach-client", "-s", "=jarvis")
            if not handed.exists():
                return
            pid, limit = json.loads(handed.read_text())["pid"], time.monotonic() + 10
            while time.monotonic() < limit:
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    break
                time.sleep(0.05)
        for index, (label, terminal, path) in enumerate(self.choices("window")):
            with self.subTest(label):
                handed = self.root / ("terminal-" + str(index) + ".json")
                env = self.chosen(inside, terminal, path) | {"HOME": str(self.root), "FIXTURE_TERMINAL_RECORD": str(handed)}
                result = self.attach(env)
                try:
                    self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))
                    # The window's own client attached; the caller's client,
                    # its server and its session are where they were.
                    record = json.loads(handed.read_text())
                    self.assertEqual(record["name"], "xdg-terminal-exec")
                    rows = self.clients(home)
                    self.assertEqual([row.split(" ")[1] for row in rows], ["jarvis"])
                    parent = subprocess.run(["ps", "-o", "ppid=", "-p", rows[0].split(" ")[0]], capture_output=True, text=True)
                    self.assertEqual(parent.stdout.strip(), str(record["pid"]))
                    self.assertEqual(self.clients(owner), before)
                    self.assertEqual(self.tmux_read(owner, "has-session", "-t", "=owner").returncode, 0)
                    self.assertEqual(record["env"], {"TMUX": None, "TMUX_PANE": None, "WAYLAND_DISPLAY": "fixture-wayland"})
                finally:
                    release(handed)

    def test_attach_refuses_a_terminal_that_does_not_open(self):
        self.call("start")
        home = self.wait()["terminal"]["server"]
        owner = self.stand_in("owner")
        desktop = self.terminal_stubs(True)
        # Jarvis already open in another window: its client is no proof that
        # this attach's window opened.
        held = self.pty_client(["tmux", "-S", home, "attach-session", "-t", "=jarvis"], [home])
        existing = [str(held.pid) + " jarvis"]
        self.assertEqual(self.clients(home, until=bool), existing)
        # A launcher that does not open a window, and a missing launcher,
        # refuse rather than attach in the caller's pane.
        unresolved = ("terminal-unresolved", "jarvis-session: terminal=unresolved launcher=xdg-terminal-exec")
        rows = [("launcher exits non-zero", None, desktop, "fail", ("terminal-launch-failed",
                 "jarvis-session: terminal=xdg-terminal-exec exit=1\nxdg-terminal-exec: display unavailable")),
                ("no client within the bound", None, desktop, "idle",
                 ("terminal-launch-failed", "jarvis-session: terminal=xdg-terminal-exec client=none seconds=5")),
                *((label, terminal, path, None, unresolved) for label, terminal, path in self.choices("refused"))]
        for label, terminal, path, mode, (cause, detail) in rows:
            with self.subTest(label):
                env = self.chosen(self.inside_env(owner, "owner"), terminal, path) | (
                    {"FIXTURE_TERMINAL_MODE": mode} if mode else {})
                result = self.attach(env)
                self.assertEqual((result.returncode, result.stdout, result.stderr),
                                 (1, "", "jarvis-session: attach=refused cause=" + cause + "\n" + detail + "\n"))
                self.assertEqual(self.clients(home), existing)

    def test_attach_refuses_without_a_controller(self):
        for label in ("never started", "stopped"):
            with self.subTest(label):
                if label == "stopped":
                    self.call("stop")
                saved = self.record.read_bytes() if self.record.exists() else None
                result = self.attach(self.outside_env())
                self.assertEqual((result.returncode, result.stdout, result.stderr),
                                 (1, "", "jarvis-session: attach=refused cause=no-controller\n"))
                self.assertEqual(self.record.read_bytes() if self.record.exists() else None, saved)
                self.assertNotEqual(subprocess.run(["tmux", "-L", self.label, "list-sessions"], capture_output=True,
                                                   env=self.outside_env()).returncode, 0)


class HerdrWorld:
    """A session world on Herdr, before SessionContract among a row class's
    bases: the home's settings select the host, and the controller opens on
    a private core's guarded terminal."""

    HOST_SETTINGS = {"AGENT_RUNTIME_HOST": "hc"}

    def setUp(self):
        super().setUp()
        self.core = PrivateHerdr(self.env)
        # Released before the scratch it stands in, after tearDown's stop.
        self.addCleanup(self.core.stop)
        self.env = self.core.env

    def windows(self):
        return self.core.live()

    def assert_session_kept(self):
        # A Herdr controller has no session around it for a stop to end.
        pass

    def restart_host(self):
        # A stopped core parks its kept terminals, ending every program in
        # them; a restart alone keeps them under their holder.
        self.core.engine("server", "stop")
        self.core.engine("server", "start")

    def home_terminal(self):
        return self.core.id, self.seat_of(self.controller())

    ADOPT_FLAG = "--adopt-terminal"

    def hand_started(self, name, argv):
        # A kept terminal, as a person's `hc run --keep` opens it, beside
        # another terminal of theirs on the same core.
        unrelated = self.core.engine("run", "--json", "--bg", "--keep", "--", "/bin/sleep", "600")["address"]
        address = self.core.engine("run", "--json", "--bg", "--keep", "--cwd", str(self.home), "--", *argv)["address"]
        return SimpleNamespace(terminal=address, env=self.core.env, server=self.core.id,
                               unrelated=lambda: unrelated in self.core.live())

    def finish(self, hand, pid):
        # A kept terminal recovers a program that dies; hc kill finishes it.
        self.core.engine("kill", "--json", hand.terminal)
        deadline = time.monotonic() + 10
        while self.core.detail(hand.terminal)["state"] != "finished":
            self.assertLess(time.monotonic(), deadline, "the terminal never finished")
            time.sleep(0.05)

    @staticmethod
    def seat_of(controller):
        return (controller.get("herdr") or {}).get("terminal", {}).get("address")

    @staticmethod
    def watch_key(controller):
        terminal = controller["herdr"]["terminal"]
        return terminal["core"]["id"] + "/" + terminal["address"]


@herdr_row_class
class HerdrSessionContract(HerdrWorld, SessionContract):
    def test_attach_runs_hc_attach_on_the_recorded_terminal(self):
        # The failure it stops: an attach that reaches for a tmux server a
        # Herdr controller never had, or puts the owner's terminal on another
        # terminal than the recorded one.
        self.call("start")
        terminal = self.wait()["terminal"]
        client = self.pty_client([str(SCRIPT), "attach", "--home", str(self.home)], [])
        deadline = time.monotonic() + 10
        argv = None
        while time.monotonic() < deadline:
            try:
                argv = Path("/proc/%d/cmdline" % client.pid).read_bytes().split(b"\0")[:-1]
            except OSError:
                argv = None
            if argv and Path(argv[0].decode()).name == "hc":
                break
            time.sleep(0.05)
        # The attach became stock hc, on the recorded terminal of this core.
        self.assertEqual([Path(argv[0].decode()).name, *map(bytes.decode, argv[1:])], ["hc", "attach", terminal["pane"]])
        self.assertEqual(terminal["server"], self.core.id)


# Rows whose surface is tmux's alone, or that read no host: their tmux run is the proof.
HERDR_SKIPS = {
    "test_terminal_reads_the_pane_under_the_c_locale": "tmux-only: a pane read under the C locale",
    "test_server_outlives_the_unit_that_started_it": "tmux-only: the private server's scope",
    "test_a_register_from_the_managed_pane_keeps_jarvis_s_own_succession": "tmux-only: a register from a tmux pane",
    "test_attach_outside_tmux": "tmux-only: test_attach_runs_hc_attach_on_the_recorded_terminal holds Herdr's attach",
    "test_attach_opens_a_terminal_window": "tmux-only: a nested tmux client",
    "test_attach_refuses_a_terminal_that_does_not_open": "tmux-only: a nested tmux client",
    "test_a_version_1_record_is_read_as_the_previous_version": "host-neutral: a record read",
    "test_a_record_of_another_form_is_unreadable": "host-neutral: a record read",
    "test_status_marks_only_a_read_it_could_not_make_unread": "host-neutral: a status read",
    "test_plain_status_reports_no_local_session_over_a_satellites_saved_start_failure": "host-neutral: a status read",
    "test_status_without_setup_or_record": "host-neutral: a status read",
    "test_status_names_runtime_that_failed": "host-neutral: a status read",
    "test_attach_refuses_without_a_controller": "host-neutral: no controller",
    "test_stop_and_off_during_start_end_the_pending_controller": "tmux-only fault: the barrier holds tmux's paste",
    "test_a_start_that_fails_after_its_brief_is_written_settles_and_succeed_runs":
        "tmux-only fault: the fault is planted on tmux's paste",
}
for _name, _reason in HERDR_SKIPS.items():
    setattr(HerdrSessionContract, _name, unittest.skip(_reason)(getattr(SessionContract, _name)))


class PolicyRecoveryContract(unittest.TestCase):
    def test_policy_recovery_retries_only_with_runtime_evidence(self):
        with patch.dict(os.environ, {"JARVIS_BASH": os.environ["JARVIS_TEST_BASH"]}):
            module = runpy.run_path(str(SCRIPT.parent / "lib/session.py"))
        Session, Refusal = module["Session"], module["Refusal"]
        rows = (
            ("single-account", None, ["handoff", "walk", "transfer"]),
            ("roomless", "handover-failed", ["handoff", "walk", "walk", "walk", "transfer"]),
            ("admission-refused", "handover-failed", ["handoff", "walk", "transfer", "walk", "transfer"]),
            ("terminal-failure", "handover-failed",
             ["handoff", "walk", "transfer", "reconcile", "walk", "walk", "transfer"]),
            ("unclaimed-no-mark", "handover-failed", ["handoff", "walk", "transfer", "reconcile"]),
            ("settle-unread", "handover-failed", ["handoff", "walk", "transfer", "reconcile"]),
            ("binary-missing", "handover-failed", ["handoff", "walk", "transfer"]),
            ("lost-reply", "launch-failed", ["handoff", "walk", "transfer", "reconcile", "reconcile"]),
        )
        for row, first_refusal, expected_effects in rows:
            with self.subTest(row=row), tempfile.TemporaryDirectory() as directory:
                retry_blocked = row in ("unclaimed-no-mark", "settle-unread", "binary-missing")
                root = Path(directory).resolve()
                handoff = root / "state/handoff.md"
                handoff.parent.mkdir()
                handoff.write_text("# Handoff\n")
                account = root / ".copilot"
                controller = {"harness": "copilot", "account": str(account), "generation": 1,
                              "pane": "%1", "session_id": "caller", "server": "2", "server_start": 3,
                              "harness_pid": 4, "harness_start": "5", "cwd": str(root),
                              "server_socket": str(root / "tmux.sock")}
                status = {"recorded": controller, "live": True, "open_intents": [], "server_start": 3}
                binding = module["controller_binding"](status)
                successor = {"harness": "copilot", "account": str(root / "successor")}
                fallback = dict(successor, account=str(root / "fallback"))
                repaired = False
                effects, submissions = [], []

                if row == "single-account":
                    # Exercise the real successor judge, with a fresh cached
                    # figure in the format its account listing writes.
                    account.mkdir()
                    config = account / "config.json"
                    config.write_text(json.dumps({"copilot_tokens": "fixture-token"}))
                    now = int(time.time())
                    os.utime(config, (now - 60, now - 60))
                    path = os.fsencode(account)
                    crc = subprocess.run(["cksum"], input=path, capture_output=True, check=True).stdout.split()[0].decode()
                    usage = root / "usage" / f"copilot-{crc}-{len(path)}.json"
                    usage.parent.mkdir()
                    usage.write_text(json.dumps({
                        "harness": "copilot", "config_dir": str(account), "fetched_at": now,
                        "sample_claims": 1, "prior": None,
                        "usage": {"quota_snapshots": {"premium_interactions": {"entitlement": 100, "remaining": 90}},
                                  "quota_reset_date_utc": time.strftime("%Y-%m-%d", time.gmtime(now + 86400))},
                    }))
                    (root / "fleet.json").write_text(json.dumps({"controller": dict(controller, runtime="tmux")}))
                    selection_env = {
                        "HOME": str(root), "PATH": os.environ["PATH"], "AGENT_RUNTIME_CACHE": AGENT_RUNTIME_CACHE,
                        "AGENT_RUNTIME_ACCOUNT_DIRS": str(account), "AGENT_RUNTIME_ACCOUNT_STATE_DIR": str(root),
                        **{f"XDG_{kind.upper()}_HOME": str(root / kind) for kind in ("config", "data", "state", "cache")},
                    }
                    successor["account"] = str(account)

                def publish(selected):
                    status.update(recorded=dict(controller, **selected, generation=2, pane="%2",
                                                session_id="successor"), open_intents=[])

                def refused(argv, key, fields, text=""):
                    refusal = {"key": key, "fields": fields, "text": text}
                    return subprocess.CompletedProcess(argv, 1, json.dumps({"ok": False, "refusal": refusal}), "")

                def run(argv, *, env=None, **_):
                    if argv[0] == "tmux":
                        return subprocess.CompletedProcess(argv, 0, "jarvis\t@1\t" + status["recorded"]["pane"], "")
                    self.assertEqual(Path(argv[0]).name, "agent-runtime")
                    command = tuple(argv[1:3])
                    result = {}
                    if command == ("controller", "status"):
                        result = status
                    elif command == ("deliver", "--no-paste"):
                        return refused(argv, "deliver-refused", [["state", "managed-policy-failed"]])
                    elif command == ("controller", "handoff"):
                        effects.append("handoff")
                        body = Path(argv[argv.index("--body") + 1]).read_text()
                        handoff.write_text("Start here: fixture generation=1\n\n" + body)
                        result = {"generation": 1}
                    elif command == ("controller", "successor"):
                        if row == "single-account":
                            effects.append("walk")
                            return subprocess.run(argv, cwd=root, env=selection_env | {
                                key: env[key] for key in ("AGENT_RUNTIME_CONTROLLER_PREFERENCE",) if key in env
                            }, capture_output=True, text=True, timeout=30)
                        if env.get("AGENT_RUNTIME_CONTROLLER_PREFERENCE") == "":
                            result = {"walk": {"chosen": None}, "successor": None}
                            return subprocess.CompletedProcess(argv, 0, json.dumps({"ok": True, "result": result}), "")
                        effects.append("walk")
                        selected = successor
                        if row == "roomless" and not repaired:
                            selected = None
                        elif row == "terminal-failure" and status["recorded"].get("unproved"):
                            selected = fallback if repaired else None
                        result = {"expected": {"generation": 1}, "successor": selected}
                    elif command == ("controller", "transfer"):
                        effects.append("transfer")
                        request = json.loads(Path(argv[argv.index("--request") + 1]).read_text())
                        self.assertEqual(request["expected"]["generation"], 1)
                        submissions.append(request["successor"]["account"])
                        if row == "single-account":
                            self.assertEqual(request["cause"], "dead")
                            self.assertIsNone(request["successor"].get("resume"))
                        if row == "admission-refused" and not repaired:
                            return refused(argv, "setting-invalid", [["key", "AGENT_RUNTIME_JOB_CLAIM_SECS"],
                                                                      ["value", "0"]])
                        if row == "binary-missing" and not repaired:
                            # A launch can fail without marking the account.
                            # Only controller transfer --effect-exit includes
                            # the closed intent's observation in this receipt.
                            result = {"effect": {"intent": "transfer"}}
                            if "--effect-exit" in argv:
                                result["settled"] = {"outcome": "failed", "observation": {
                                    "note": "harness-binary-missing", "program": "/missing/claude"}}
                                return subprocess.CompletedProcess(
                                    argv, 3, json.dumps({"ok": True, "result": result}), "")
                            return subprocess.CompletedProcess(argv, 0, json.dumps({"ok": True, "result": result}), "")
                        if row in ("lost-reply", "terminal-failure", "unclaimed-no-mark", "settle-unread") and not repaired:
                            status["open_intents"] = [{"id": "transfer", "op": "request-transfer",
                                                       "target": "controller"}]
                            if row == "lost-reply":
                                return subprocess.CompletedProcess(argv, 75, "", "")
                            if row == "settle-unread":
                                # The effect-exit settle read can refuse after
                                # the transfer dispatcher already admitted it.
                                return refused(argv, "io-failed", [["operation", "read"],
                                                                 ["path", str(root / "fleet.json")]])
                            return refused(argv, "job-unclaimed", [["persisted_intent", "transfer"]])
                        publish(successor if row != "terminal-failure" else fallback)
                    elif command == ("controller", "reconcile"):
                        effects.append("reconcile")
                        if row == "terminal-failure":
                            status.update(open_intents=[], recorded=dict(controller, unproved=[
                                {"account": successor["account"], "note": "successor-not-ready",
                                 "at": "2026-12-10T00:00:00Z"}]))
                        elif row in ("unclaimed-no-mark", "settle-unread"):
                            status.update(open_intents=[])
                        elif repaired:
                            publish(successor)
                    else:
                        self.fail(f"unexpected runtime command: {command}")
                    return subprocess.CompletedProcess(argv, 0, json.dumps({"ok": True, "result": result}), "")

                def session():
                    instance = Session(root, env={})
                    instance.path = root / "jarvis-session.json"
                    instance.fleet_path = root / "fleet.json"
                    instance.host = "tmux"
                    return instance

                instance = session()
                instance.write(instance.fresh(None, None))
                with patch.dict(Session.succeed.__globals__, {"environment": lambda *args, **kwargs: {}}), \
                        patch.object(Session, "run", side_effect=run), contextlib.redirect_stderr(io.StringIO()):
                    if row == "single-account":
                        answer, code = instance.succeed(policy_failed=binding)
                        self.assertEqual((answer["state"], answer["account"], code), ("running", str(account), 0))
                        self.assertEqual(submissions, [str(account)])
                        self.assertEqual(effects, expected_effects)
                        continue
                    with self.assertRaises(Refusal) as failed:
                        instance.succeed(policy_failed=binding)
                    self.assertEqual(failed.exception.reason, first_refusal)
                    self.assertEqual(status["recorded"]["generation"], 1)
                    if row == "admission-refused":
                        self.assertEqual(failed.exception.cause, "setting-invalid")
                    if row == "binary-missing":
                        # The watch routes detail into the policy recovery event.
                        self.assertIn("harness-binary-missing", failed.exception.detail)
                    if row == "roomless":
                        with self.assertRaises(Refusal) as refused_again:
                            session().succeed(policy_failed=binding)
                        self.assertEqual(refused_again.exception.reason, first_refusal)
                    if row == "lost-reply":
                        answer, code = session().succeed(policy_failed=binding)
                        self.assertEqual((answer["state"], code), ("handing-over", 0))
                        repaired = True
                        with self.assertRaises(Refusal) as stale:
                            session().succeed(policy_failed=binding)
                        self.assertEqual(stale.exception.cause, "policy-controller-changed")
                    elif retry_blocked:
                        repaired = True
                        with self.assertRaises(Refusal) as without_evidence:
                            session().succeed(policy_failed=binding)
                        self.assertEqual(without_evidence.exception.reason, "handover-failed")
                        self.assertEqual(submissions, [successor["account"]])
                    else:
                        repaired = True
                        answer, code = session().succeed(policy_failed=binding)
                        selected = fallback if row == "terminal-failure" else successor
                        self.assertEqual((answer["account"], code), (selected["account"], 0))
                    self.assertEqual(effects, expected_effects)
                    if row == "terminal-failure":
                        self.assertEqual(submissions, [successor["account"], fallback["account"]])
                    self.assertEqual(status["recorded"]["generation"], 1 if retry_blocked else 2)


class FixtureLifetimeContract(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()

    def assert_holder_released(self, lock, holder, timeout=15):
        deadline = time.monotonic() + timeout
        while True:
            state = subprocess.run(["ps", "-p", str(holder), "-o", "stat="],
                                   capture_output=True, text=True, timeout=5)
            self.assertIn(state.returncode, (0, 1), state.stderr)
            # A zombie has exited and closed its descriptors, even before reaping.
            if state.returncode == 1 or state.stdout.strip().startswith("Z"):
                break
            self.assertLess(time.monotonic(), deadline, f"lock holder pid={holder} lock={lock}")
            time.sleep(0.05)
        with lock.open() as held:
            try:
                fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                self.fail(f"lock still held after holder pid={holder} exited: {lock}")

    def test_live_lock_holder_is_rejected(self):
        lock = self.root / "leaked.lock"
        with lock.open("w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(1000)"],
                                     pass_fds=(held.fileno(),))
        try:
            with self.assertRaises(AssertionError) as rejected:
                self.assert_holder_released(lock, child.pid, timeout=0.1)
            self.assertIn(f"pid={child.pid}", str(rejected.exception))
            with lock.open() as held:
                with self.assertRaises(BlockingIOError):
                    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        finally:
            child.terminate()
            child.wait(timeout=15)

    def test_failed_run_leaves_no_tmux_server(self):
        # A run that starts a server in a pane holding a lock, then fails on
        # purpose or takes the SIGTERM the battery runner stops an overdue
        # suite with, starts outside this run's tmux folder as a developer's does.
        # The SIGKILL a control's timeout sends ends it with no exit at all.
        scope = Path(os.environ[SCOPE])
        env = {key: value for key, value in os.environ.items() if key not in (SCOPE, "TMUX_TMPDIR", "TMUX", "TMUX_PANE")}
        env["PATH"] = os.pathsep.join(entry for entry in env["PATH"].split(os.pathsep) if Path(entry).parent != scope)
        for ending, status, code in (("failed", 1, "self.fail('planted failure')"),
                                     ("terminated", -signal.SIGTERM, "os.kill(os.getpid(), signal.SIGTERM)"),
                                     ("killed", -signal.SIGKILL, "os.kill(os.getpid(), signal.SIGKILL)")):
            with self.subTest(ending=ending):
                lock = self.root / (ending + ".lock")
                lock.touch()
                row = self.root / (ending + ".py")
                row.write_text(
                    "import fcntl, os, signal, subprocess, sys, time, unittest\n"
                    "sys.path.insert(0, " + repr(str(Path(__file__).resolve().parent)) + ")\n"
                    "from fixtures.tmux_scope import isolate\n"
                    "guard = isolate()\n"
                    "class Row(unittest.TestCase):\n"
                    "    def test_ends(self):\n"
                    "        pane = 'exec python3 -c ' + repr('import fcntl, sys, time; f = open(sys.argv[1]); fcntl.flock(f, fcntl.LOCK_EX); time.sleep(1000)') + ' ' + repr(sys.argv[1])\n"
                    "        subprocess.run(['tmux', '-L', 'row', '-f', os.devnull, 'new-session', '-d', pane], check=True)\n"
                    "        with open(sys.argv[1]) as held:\n"
                    "            deadline = time.monotonic() + 15\n"
                    "            while True:\n"
                    "                try:\n"
                    "                    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)\n"
                    "                except BlockingIOError:\n"
                    "                    break\n"
                    "                fcntl.flock(held, fcntl.LOCK_UN)\n"
                    "                self.assertLess(time.monotonic(), deadline)\n"
                    "                time.sleep(0.05)\n"
                    "        with open(sys.argv[1] + '.guard', 'w') as noted:\n"
                    "            noted.write(str(guard.pid))\n"
                    "        print(subprocess.run(['tmux', '-L', 'row', 'display-message', '-p', '#{socket_path}\\n#{pane_pid}'], check=True,\n"
                    "                             capture_output=True, text=True).stdout, end='', file=sys.__stdout__, flush=True)\n"
                    "        " + code + "\n"
                    "unittest.main(argv=sys.argv[:1])\n")
                result = subprocess.run([sys.executable, "-B", str(row), str(lock)], env=env, capture_output=True, text=True, timeout=60)
                server_path, holder = result.stdout.strip().splitlines()
                server = Path(server_path)
                self.addCleanup(subprocess.run, ["tmux", "-S", str(server), "kill-server"], capture_output=True)
                self.assertEqual((result.returncode, server.is_absolute()), (status, True), result.stderr)
                self.assertNotEqual(server.parent, Path("/tmp") / ("tmux-%d" % os.getuid()))
                self.assertFalse(server.exists())
                self.assertFalse(server.parents[2].exists())
                self.assert_holder_released(lock, int(holder))
                if ending == "failed":
                    # The exit a passing run takes too: it reaps its guard before it ends.
                    with self.assertRaises(ProcessLookupError):
                        os.kill(int(Path(str(lock) + ".guard").read_text()), 0)


if __name__ == "__main__":
    with native_launcher() as HARNESS:
        unittest.main()
