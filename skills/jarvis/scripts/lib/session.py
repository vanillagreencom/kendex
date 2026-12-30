"""One controller per home: agent-runtime's controller record holds it."""

import argparse
from contextlib import contextmanager
import fcntl
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from typing import NamedTuple
import unicodedata
import uuid


BACKEND = Path(__file__).with_name("session-backend.sh")
# The package's own command, which no install puts on PATH.
ENTRY = Path(__file__).resolve().parent.parent / "jarvis-session"
SKILLS = Path(__file__).resolve().parents[3]
AGENT_RUNTIME = SKILLS / "agent-runtime/scripts/agent-runtime"
ORCH_RUNTIME = SKILLS / "orch/scripts/orch-runtime"
LANE_MAIL = SKILLS / "mailbox/scripts/lane-mail"
BASH = os.environ["JARVIS_BASH"]
# VGS bounds each call at 60 seconds. Leave time to print its answer.
CALL_SECONDS = 55
# The bound on a hand-over's wait for its transfer's own report, past the
# call's deadline: a Herdr successor that never takes its brief settles
# failed only after about 90 seconds.
SETTLE_SECONDS = 600
# A resume step's own launch bounds its wait; this ends only a call that
# never answers, as the detached start's bound does.
RESUME_SECONDS = 3600
START_BRIEF = (
    "Read .agents/skills/jarvis/SKILL.md. Read and follow the Start section using "
    "`.agents/skills/jarvis/scripts/jarvis-section .agents/skills/jarvis/workflows/session.md 'Start'`. "
    "Read each other named section with `jarvis-section` when its step comes, using its owning file and exact heading."
)
# Without a checkpoint, Start reconciles against the live homes.
RECOVERY_HANDOFF = ("## State\n\nPredecessor: The last session wrote no handoff.{}\n\n"
                    "## Sub-agents\n\n## Instructions in force\n\n## Progress log\n")
# The line a provider-stopped session resumes on.
PROVIDER_RESUME = "Continue your work: your last turn ended on a provider error."
STATE_REASONS = {
    "running": {"resumed", "new-no-record", "new-history-gone", "new-selection-changed", "new-requested", "existing"},
    "starting": {"launching"}, "handing-over": {"succession"}, "stopping": {"stop-requested"},
    "stopped": {"never-started", "stopped", "ended"}, "off": {"app-off"},
    "blocked": {"app-off", "name-conflict", "record-unreadable", "sign-in-required", "selection-conflict", "tmux-missing", "app-missing",
                "trust-required", "home-not-dedicated", "account-walled"},
    "failed": {"launch-failed", "handover-failed"},
}
# The seat the controller record keeps through every hand-over: the turn end
# hands a seat that names it Jarvis's own succession.
SEAT = "jarvis"
# The tmux session and window the seat runs in on the home's private server.
SESSION_NAME = "jarvis"
# What a failed attempt's note tells the person, by agent-runtime's note.
BLOCKED_NOTES = {"successor-not-signed-in": "sign-in-required", "successor-wrong-account": "selection-conflict"}
# Published user-manager policy only; shell-only exports are outside this
# contract. Extend this one list through a package change.
POLICY_NAMES = ("AGENT_RUNTIME_ACCOUNT_EXCLUDE", "AGENT_RUNTIME_ACCOUNT_RETIRE", "AGENT_RUNTIME_ACCOUNT_ALIASES",
                "FLEET_USER", "AGENT_TMPDIR", "CLAUDE_CODE_TMPDIR")
ACCOUNT_NOTICES = ("agent-runtime: account-retired ", "agent-runtime: settings-migration ")
# An intent of agent-runtime's open on the controller record, by its op.
OPEN_STATES = {"start-controller": ("starting", "launching"), "request-transfer": ("handing-over", "succession"),
               "stop-controller": ("stopping", "stop-requested")}


def controller_binding(status):
    """The controller instance a watch recovery can authorize, from runtime status."""
    status = status or {}
    recorded = status.get("recorded") or {}
    pane = recorded.get("pane")
    if pane is None:
        pane = recorded.get("session")
    start = status.get("server_start")
    pid, process_start = recorded.get("harness_pid"), recorded.get("harness_start")
    if (not recorded.get("session_id") or not pane or recorded.get("server") is None
            or (start is None and (pid is None or not process_start))):
        return None
    return {**{key: recorded.get(key) for key in ("session_id", "server", "generation", "account")},
            "pane": pane, "server_start": start, "harness_pid": pid, "harness_start": process_start}


def unproved_account(recorded, account):
    return next((row for row in recorded.get("unproved") or [] if row.get("account") == account), {})


def transfer_failure(recorded, submission):
    mark = unproved_account(recorded, submission["account"])
    at = mark.get("at")
    return mark if at is not None and at != submission["unproved_at"] else None


def transfer_admission_refused(refusal):
    fields = refusal.get("fields")
    # Only controller::run can attest that a fresh transfer was refused.
    return bool(refusal.get("key") and isinstance(fields, list) and ["transfer_admission", "refused"] in fields)


# Reasons that name no cause by themselves: a refusal of one carries its
# cause, in its detail or, where the answer's contract keeps the detail
# empty, beside it.
GENERIC_REASONS = {"record-unreadable", "selection-conflict"}


class Refusal(Exception):
    def __init__(self, reason, detail="", state="blocked", *, cause=""):
        if reason in GENERIC_REASONS and not (cause or detail):
            raise TypeError("refusal-without-cause reason=" + reason)
        self.reason, self.detail, self.state = reason, detail, state
        self.cause = cause or detail or reason


class TmuxSeat(NamedTuple):
    """A controller in a tmux pane: agent-runtime names it by its pane."""
    pane: str
    server: object
    socket: object
    start: object

    @property
    def name(self):
        return self.pane

    @property
    def key(self):
        # The watch names a walled or provider-stopped seat by its server and pane.
        return f"{self.server} {self.pane}"

    @property
    def server_pid(self):
        return int(self.server)

    @property
    def server_started_at(self):
        return int(self.start)

    def intent_socket(self, home):
        """The tmux server the controller's intents act on: its own, else the home's."""
        return self.socket or home

    def terminal(self, session):
        """The pane on its server, its session and window read there."""
        if not self.socket:
            return None
        if not shutil.which("tmux"):
            raise Refusal("tmux-missing")
        # tmux replaces format tabs with underscores for a non-UTF-8 client.
        read = session.tmux("-u", "display-message", "-p", "-t", self.pane, "#{session_name}\t#{window_id}\t#{pane_id}",
                            check=False, socket=self.socket, encoding="utf-8")
        fields = read.stdout.strip().split("\t")
        if read.returncode or len(fields) != 3 or fields[2] != self.pane:
            return None
        return {"host": "tmux", "server": self.socket, "session": fields[0], "window": fields[1], "pane": self.pane}

    def deliver_facts(self, session, recorded):
        """`agent-runtime deliver`'s facts of the session in the pane."""
        args = []
        for flag, field in (("harness", "harness"), ("socket", "server_socket"), ("server-pid", "server"),
                            ("server-start", "server_start"), ("pane", "pane"), ("cwd", "cwd"),
                            ("pid", "harness_pid"), ("start", "harness_start"), ("session-id", "session_id")):
            if not recorded.get(field):
                raise Refusal("record-unreadable", cause="controller-field-missing field=" + field)
            args.extend(("--" + flag, recorded[field]))
        if recorded.get("home"):
            args.extend(("--home", recorded["home"]))
        return args

    def attach(self, session, terminal):
        argv = ["tmux", "-S", terminal["server"], "attach-session", "-t", "=" + terminal["session"]]
        # The caller's own environment holds its live desktop. A window
        # holding its TMUX or TMUX_PANE reads as a pane of
        # the caller's server, so the terminal starts without them.
        own = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        if os.environ.get("TMUX"):
            # A client inside the caller's pane would nest, so the user's
            # terminal opens one in a window of its own and the caller's
            # client stays where it is.
            try:
                opened = session.backend("open-window", terminal["server"], terminal["session"], check=False, env=own)
            except (OSError, subprocess.TimeoutExpired) as failure:
                raise Refusal("terminal-launch-failed", str(failure))
            if opened.returncode == 3:
                raise Refusal("terminal-unresolved", opened.stderr.strip())
            if opened.returncode != 0:
                raise Refusal("terminal-launch-failed", opened.stderr.strip())
            return
        os.execvp("tmux", argv)

    def task_place(self, terminal):
        """Where a task opens beside the controller: a window of its session,
        and no Herdr core to put the launch on."""
        return ["--socket", terminal["server"], "--session", SESSION_NAME], None

    def task_terminal(self, terminal, pane):
        return {"host": "tmux", "server": terminal["server"], "session": pane["session"], "window": pane["window"],
                "pane": pane["id"]}


class HerdrSeat(NamedTuple):
    """A controller in a Herdr terminal: agent-runtime names it by its core
    id and local terminal address; a recorded socket selects that core.
    Its terminal has no session or window: the core stands for the server
    and the address for the rest, under the `herdr` host tag."""
    core: str
    socket: object
    address: str

    # A Herdr core has no server process a task could outlive.
    server_pid = None
    server_started_at = None

    @property
    def name(self):
        return self.core + "/" + self.address

    key = name

    @property
    def pane(self):
        # The terminal's address stands where a tmux pane id would.
        return self.address

    def intent_socket(self, home):
        """A Herdr controller's intents name no tmux server: agent-runtime
        reads its core from the record."""
        return None

    def terminal(self, session):
        # The runtime's binding read proved the terminal live.
        return {"host": "herdr", "server": self.core, "session": self.address, "window": self.address,
                "pane": self.address}

    def deliver_facts(self, session, recorded):
        """An adopted or managed Herdr controller is reached through the
        record at its generation, which agent-runtime checks against the binding."""
        if recorded.get("generation") is None:
            raise Refusal("record-unreadable", cause="controller-field-missing field=generation")
        return ["--controller-record", session.fleet(), "--controller-generation", recorded["generation"]]

    def attach(self, session, terminal):
        """Stock `hc attach` on the recorded terminal, once the core hc reads
        at the recorded socket, or the one the caller's hc selects where the
        record names none, is the recorded one: an address alone names a
        terminal only on its own core. The owner's local seat takes no
        account check or lifecycle lock."""
        status = session.hc_json("core-unread", "server", "status", "--json", socket=self.socket)
        core = (status.get("core") or {}).get("id") if isinstance(status, dict) else None
        if not core:
            raise Refusal("core-unread", short("hc server status names no core id"))
        if core != self.core:
            raise Refusal("core-mismatch", short("hc reads core " + str(core) + ", not " + self.core))
        os.execvpe("hc", ["hc", "attach", self.address], session.hc_env(self.socket))

    def task_place(self, terminal):
        """A task opens as a terminal on the controller's core."""
        return [], self

    def task_terminal(self, terminal, pane):
        core, address = pane["terminal"]["core"]["id"], pane["terminal"]["address"]
        return {"host": "herdr", "server": core, "session": address, "window": address, "pane": address}


def predecessor(recorded):
    """The controller RECORDED names, by its host tag: a `herdr` member is a
    Herdr terminal, else a tmux pane; None where it records neither."""
    binding = (recorded or {}).get("herdr")
    if binding is None:
        if not (recorded or {}).get("pane"):
            return None
        return TmuxSeat(recorded["pane"], recorded.get("server"), recorded.get("server_socket"),
                        recorded.get("server_start"))
    try:
        terminal = binding["terminal"]
        core, address, socket = terminal["core"]["id"], terminal["address"], terminal["core"].get("socket")
    except (KeyError, TypeError):
        raise Refusal("record-unreadable", "herdr-binding-unreadable") from None
    if not (clean(core) and core and clean(address) and address and (socket is None or clean(socket) and socket)):
        raise Refusal("record-unreadable", "herdr-binding-unreadable")
    return HerdrSeat(core, socket, address)


class CommandNotStarted(Exception):
    """The shared deadline elapsed or spawning the command was refused."""


def clean(value):
    return isinstance(value, str) and all(c.isprintable() for c in value)


def printable_detail(text):
    return "".join(c for c in text if c.isprintable())


def short(text):
    return printable_detail(text)[:200]


def read_detail(operation, diagnostic, fallback):
    if isinstance(diagnostic, bytes):
        diagnostic = diagnostic.decode(errors="replace")
    first = (diagnostic or "").strip().splitlines()
    return short(operation + ": " + (first[0] if first else fallback))


def failed_read(operation, diagnostic, fallback):
    return Refusal("record-unreadable", read_detail(operation, diagnostic, fallback))


def start_brief(private):
    return START_BRIEF + " " + private if private else START_BRIEF


def setup_problem(harness, account):
    # Trust preparation writes the onboarding marker. Read it before that
    # write: only the account owner can finish the harness's first-run UI.
    if harness != "claude":
        return None
    path = Path(account) / ".claude.json"
    try:
        ready = json.loads(path.read_text()).get("hasCompletedOnboarding") is True
    except FileNotFoundError:
        ready = False
    except (OSError, ValueError, AttributeError) as failure:
        raise Refusal("record-unreadable", str(path) + ": " + str(failure)) from failure
    if not ready:
        return "open claude once with CLAUDE_CONFIG_DIR=" + shlex.quote(str(account)) + " and finish its first-run setup, then retry"
    return None


def environment(harness=None, *, policy=False):
    # Keep desktop and transport access. Credentials and parent harness
    # identity come from the selected account, never the calling session.
    keys = {"PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "TERM", "COLORTERM",
            "DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK",
            "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "CURL_CA_BUNDLE",
            "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy",
            "all_proxy", "no_proxy", "JARVIS_BASH"}
    # Pi's Claude provider home is independent of its selected Pi account.
    if harness == "pi" and os.environ.get("CLAUDE_CONFIG_DIR"):
        keys.add("CLAUDE_CONFIG_DIR")
    selected = {key: value for key, value in os.environ.items()
                if key in keys or key.startswith(("XDG_", "LC_"))}
    if policy:
        names = POLICY_NAMES
        deadline = time.monotonic() + 10
        def read(argv):
            try:
                result = subprocess.run(argv, env=selected, capture_output=True, timeout=max(0.001, deadline - time.monotonic()))
                if result.returncode:
                    raise subprocess.CalledProcessError(result.returncode, argv)
                return result.stdout.decode("utf-8")
            except (OSError, subprocess.SubprocessError, UnicodeError) as failure:
                print("jarvis-session: policy-source=unavailable operation=" + Path(argv[0]).name
                      + " cause=" + type(failure).__name__, file=sys.stderr)
                raise Refusal("launch-failed", "The user-session policy source could not be read.", "failed") from None
        if sys.platform == "darwin":
            for name in names:
                value = read(["launchctl", "getenv", name])
                if value:
                    selected[name] = value[:-1] if value.endswith("\n") else value
        else:
            # systemctl(1) show-environment documents Bash dollar-single-quote
            # assignments. Let Bash decode selected assignments, including NL.
            source = read(["systemctl", "--user", "show-environment"])
            assignments = [line for line in source.split("\n") if line.partition("=")[0] in names]
            present = [line.partition("=")[0] for line in assignments]
            values = read([BASH, "--noprofile", "--norc", "-ec",
                           'eval "$1"; shift; for name; do printf "%s\\0" "${!name}"; done',
                           "policy", "\n".join(assignments), *present]).split("\0")
            selected.update(zip(present, values[:-1]))
    return selected


def home_module():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import home
    return home


class Session:
    def __init__(self, home, env=None):
        self.home = str(Path(home).resolve(strict=True))
        state = home_module().home_state(self.home)
        self.path = state / "jarvis-session.json"
        # tmux places its socket in its own runtime root, whose pathname fits
        # Unix socket limits even when XDG_STATE_HOME is a deep directory.
        self.label = "jarvis-" + state.name[:32]
        # Where tmux(1) puts the socket `-L LABEL` names, whether or not its
        # server runs now: a reconcile reads a server that ended there too.
        self.socket = str(Path(os.environ.get("TMUX_TMPDIR") or "/tmp") / ("tmux-" + str(os.getuid())) / self.label)
        self.deadline = time.monotonic() + CALL_SECONDS
        self.env = environment() if env is None else env
        self.emitted = False
        self.fleet_path = None
        self.host = None
        self.request_account_notices = None

    def run(self, argv, *, input=None, check=True, env=None, timeout=None, encoding=None, track_launch=False, cwd=None,
            timeout_answers=False):
        remaining = self.deadline - time.monotonic() if timeout is None else timeout
        if remaining <= 0:
            if track_launch:
                raise CommandNotStarted("deadline")
            raise subprocess.TimeoutExpired(argv, CALL_SECONDS)
        try:
            process = subprocess.Popen(argv, stdin=subprocess.PIPE if input is not None else None,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding=encoding,
                                       cwd=cwd or self.home, env=env or self.env)
        except OSError as error:
            if track_launch:
                raise CommandNotStarted("spawn") from error
            raise
        try:
            with process:
                try:
                    stdout, stderr = process.communicate(input, timeout=remaining)
                except BaseException:
                    process.kill()
                    raise
        except subprocess.TimeoutExpired as error:
            # A call past its deadline keeps the stderr it held, such as a
            # runtime wrapper's setup-building line for the build it waited
            # on; the caller's answer stands. A caller that takes the
            # timeout as its answer failed nothing, so nothing is noted.
            if timeout_answers:
                raise
            held = error.stderr or b""
            print("jarvis-session: operation=" + " ".join(map(str, argv[:3])) + " timeout=" + str(error.timeout),
                  file=sys.stderr)
            print(held.decode(errors="backslashreplace") if isinstance(held, bytes) else held, end="",
                  file=sys.stderr)
            raise
        result = subprocess.CompletedProcess(argv, process.returncode, stdout, stderr)
        if check and result.returncode:
            print("jarvis-session: operation=" + " ".join(argv[:3]) + " exit=" + str(result.returncode), file=sys.stderr)
            print(result.stderr, end="", file=sys.stderr)
            raise Refusal("launch-failed", "The session operation failed. Check the Jarvis session log.", "failed")
        return result

    def backend(self, verb, *args, check=True, env=None):
        return self.run([BASH, str(BACKEND), verb, *map(str, args)], check=check, env=env)

    def tmux(self, *args, check=True, socket=None, encoding=None):
        # The server this starts reads the user's own tmux config, found by
        # tmux's own search, or runs on tmux's defaults where there is none:
        # the attached session looks and behaves as the user's others do.
        target = ["-S", socket] if socket else ["-L", self.label]
        return self.run(["tmux", *target, *map(str, args)], check=check, encoding=encoding)

    @staticmethod
    def hc_env(socket, env=None):
        """ENV, the caller's own by default, with hc on the core at SOCKET
        where one is recorded, else on the core the caller's hc selects."""
        return dict(os.environ if env is None else env, **({"HC_SOCKET": str(socket)} if socket else {}))

    def hc(self, *args, socket=None):
        """hc's answer to ARGS on the core SOCKET selects."""
        return self.run(["hc", *map(str, args)], check=False, env=self.hc_env(socket))

    def hc_json(self, reason, *args, socket=None):
        """hc's JSON answer to ARGS; a refusal of REASON names hc missing,
        its exit and its first stderr line, or an answer that is no JSON."""
        if not shutil.which("hc"):
            raise Refusal("hc-missing")
        try:
            read = self.hc(*args, socket=socket)
        except (OSError, subprocess.TimeoutExpired) as failure:
            raise Refusal(reason, short("hc " + str(args[0]) + ": " + type(failure).__name__)) from failure
        if read.returncode:
            first = (read.stderr.strip().splitlines() or [""])[0]
            raise Refusal(reason, short("hc " + str(args[0]) + " exit=" + str(read.returncode) + " " + first))
        try:
            return json.loads(read.stdout)
        except ValueError:
            raise Refusal(reason, short("hc " + str(args[0]) + ": answer-not-json")) from None

    def runtime(self, *args, timeout=None, track_launch=False, host=None):
        """agent-runtime's reply to ARGS: (result, status, refusal key, diagnostic)."""
        result, code, refusal, diagnostic = self.reply(*args, timeout=timeout, track_launch=track_launch, host=host)
        return result, code, refusal.get("key"), diagnostic

    def reply(self, *args, timeout=None, track_launch=False, host=None, timeout_answers=False):
        """agent-runtime's reply to ARGS: (result, status, refusal, diagnostic),
        the refusal whole, its key, its fields as pairs and its text, or empty.

        The caller's own environment reaches it, since its settings and its
        installed binary are read from there, with the user manager's
        published policy over it; the window a launch opens inherits the
        private server's environment instead. HOST, a recorded Herdr seat,
        puts the call on that seat's core."""
        env = dict(os.environ, **{name: self.env[name] for name in POLICY_NAMES if name in self.env})
        if host is not None:
            env = dict(self.hc_env(host.socket, env), AGENT_RUNTIME_HOST="hc")
        operation = "agent-runtime " + " ".join(map(str, args[:2]))
        reading_status = args[:2] == ("controller", "status")
        try:
            result = self.run([str(AGENT_RUNTIME), *map(str, args)], check=False, env=env, timeout=timeout,
                              track_launch=track_launch, timeout_answers=timeout_answers)
        except (OSError, subprocess.TimeoutExpired) as failure:
            if reading_status:
                raise failed_read(operation, getattr(failure, "stderr", None), str(failure)) from failure
            raise
        try:
            reply = json.loads(result.stdout.splitlines()[-1])
        except (IndexError, ValueError):
            print("jarvis-session: operation=" + operation + " exit=" + str(result.returncode), file=sys.stderr)
            print(result.stderr, end="", file=sys.stderr)
            if reading_status:
                detail = read_detail(operation, result.stderr, "exit=" + str(result.returncode))
                raise Refusal("launch-failed", detail, "failed")
            raise Refusal("launch-failed", "agent-runtime did not answer. Check the Jarvis session log.", "failed")
        refusal = reply.get("refusal") or {}
        diagnostic = result.stderr
        if reading_status and not diagnostic.strip():
            diagnostic = refusal.get("text") or refusal.get("key") or ""
        return reply.get("result"), result.returncode, refusal, diagnostic

    def fleet(self, *, allow_unstarted=False):
        """The home's controller record: orch's fleet record under its state directory."""
        if self.fleet_path is None:
            operation = "orch-runtime state path"
            try:
                result = self.run([str(ORCH_RUNTIME), "state", "path", "--fleet"], check=False, env=dict(os.environ))
            except (OSError, subprocess.TimeoutExpired) as failure:
                raise failed_read(operation, getattr(failure, "stderr", None), str(failure)) from failure
            if (allow_unstarted and result.returncode == 69
                    and result.stderr.startswith("orch-runtime: setup-required ")):
                return None
            try:
                if not result.returncode:
                    self.fleet_path = Path(json.loads(result.stdout.splitlines()[-1])["result"]["path"])
            except (IndexError, KeyError, TypeError, ValueError):
                pass
            if self.fleet_path is None:
                print("jarvis-session: operation=" + operation + " exit=" + str(result.returncode), file=sys.stderr)
                print(result.stderr, end="", file=sys.stderr)
                raise failed_read(operation, result.stderr, "exit=" + str(result.returncode))
        return self.fleet_path

    def initialized_fleet(self):
        # A home's first start writes its fleet record, whose owner is orch.
        if not self.fleet().exists():
            result = self.run([str(ORCH_RUNTIME), "state", "init", "--fleet"], check=False, env=dict(os.environ))
            if result.returncode:
                print("jarvis-session: operation=orch-runtime state init exit=" + str(result.returncode), file=sys.stderr)
                print(result.stderr, end="", file=sys.stderr)
                raise Refusal("record-unreadable", cause="fleet-init-failed exit=" + str(result.returncode))

    def reach(self, socket):
        # A Herdr controller names no tmux server: agent-runtime reads its
        # core from the record, or from AGENT_RUNTIME_HOST for a new one.
        return ["--record", self.fleet(), "--mail-program", LANE_MAIL, "--notice-to", "overseer",
                "--mail-root", self.home, *(["--socket", socket] if socket else [])]

    def recorded_socket(self, recorded):
        """The tmux server the RECORDED controller's intents act on: its own,
        none for a Herdr one, else the home's for a controller still to open."""
        seat = predecessor(recorded)
        if seat:
            return seat.intent_socket(self.socket)
        return None if self.herdr_host() else self.socket

    def read(self):
        try:
            with self.path.open() as stream:
                record = json.load(stream)
            if not isinstance(record, dict) or record.get("v") not in (1, 2):
                raise ValueError("record")
            if record.get("home") != self.home:
                raise Refusal("record-unreadable", short("record names home " + str(record.get("home"))))
            if record["v"] == 1:
                record = self.previous(record)
            for field in ("private_brief", "reason", "origin", "boot"):
                if record.get(field) is not None and not clean(record[field]):
                    raise ValueError(field)
            failure = record.get("failure")
            if failure is not None and (failure.get("reason") not in STATE_REASONS.get(failure.get("state"), set())
                                        or not clean(failure.get("detail", "")) or len(failure.get("detail", "")) > 200):
                raise ValueError("failure")
            return record
        except FileNotFoundError:
            return None
        except (OSError, ValueError, TypeError, AttributeError) as failure:
            raise Refusal("record-unreadable", cause=short("session-record-unread " + type(failure).__name__)) from failure

    def previous(self, record):
        """A version 1 record as version 2: its session fields carry over, and
        a block or failure it recorded becomes the failure."""
        state = record.get("state")
        failure = {"state": state, "reason": record.get("reason"), "detail": record.get("detail", "")}
        return dict(self.fresh(record.get("origin"), record.get("boot")), app_off=bool(record.get("app_off")),
                    report_started_at=record.get("report_started_at"), private_brief=record.get("private_brief"),
                    reason=record.get("reason") if state == "running" else None, intent=record.get("intent"),
                    failure=failure if state in ("blocked", "failed") else None)

    def write(self, record):
        # Exclusive scratch acquisition prevents replacement of another
        # writer's staging file. Every caller holds the record's lock.
        fd, name = tempfile.mkstemp(dir=self.path.parent, prefix=".session-")
        try:
            with os.fdopen(fd, "w") as stream:
                json.dump(record, stream, separators=(",", ":"))
                stream.write("\n")
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(name, self.path)
        finally:
            if os.path.exists(name):
                os.unlink(name)

    @contextmanager
    def locked(self):
        self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with open(str(self.path) + ".lock", "a") as lock:
            while True:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    if time.monotonic() >= min(self.deadline, time.monotonic() + 12):
                        raise Refusal("record-unreadable", "session-lock-held")
                    time.sleep(0.05)
            try:
                yield
            finally:
                fcntl.flock(lock, fcntl.LOCK_UN)

    def fresh(self, origin, boot):
        return {"v": 2, "home": self.home, "origin": origin, "boot": boot, "app_off": False,
                "report_started_at": None, "private_brief": None, "reason": None, "intent": None, "failure": None}

    def status(self, reconcile=True, *, allow_unstarted=False):
        """agent-runtime's status of the home's controller, its open intents
        reconciled first where any stands: an intent whose owner still runs
        is left as it is. None where the home recorded no controller."""
        fleet = self.fleet(allow_unstarted=allow_unstarted)
        if fleet is None:
            return None
        result, code, refusal, diagnostic = self.runtime("controller", "status", "--record", fleet)
        if refusal == "record-missing":
            return None
        if code:
            raise failed_read("agent-runtime controller status", diagnostic, "exit=" + str(code))
        recorded = result.get("recorded") or {}
        if reconcile and result.get("open_intents"):
            self.runtime("controller", "reconcile", *self.reach(self.recorded_socket(recorded)))
            result, code, _, diagnostic = self.runtime("controller", "status", "--record", fleet)
            if code:
                raise failed_read("agent-runtime controller status", diagnostic, "exit=" + str(code))
        return result

    def terminal(self, status):
        """The live controller's terminal on its host, tagged with that host."""
        recorded = (status or {}).get("recorded") or {}
        seat = predecessor(recorded)
        if not (status or {}).get("live") or not seat:
            return None
        return seat.terminal(self)

    def controller(self):
        """The live controller for a task launched beside it: its terminal,
        its seat and its server's identity."""
        status = self.status()
        terminal = self.terminal(status)
        if not terminal:
            return None
        seat = predecessor(status["recorded"])
        return {"terminal": terminal, "seat": seat, "server_pid": seat.server_pid,
                "server_started_at": seat.server_started_at}

    def answer(self, record=None, status=None, *, state=None, reason=None, detail=""):
        terminal = None
        recorded = (status or {}).get("recorded") or {}
        if state is None:
            open_ops = [intent["op"] for intent in (status or {}).get("open_intents", [])]
            terminal = self.terminal(status)
            failure = (record or {}).get("failure")
            opened = next((OPEN_STATES[op] for op in open_ops if op in OPEN_STATES), None)
            if opened:
                state, reason = opened
            elif terminal:
                state, reason = "running", (record or {}).get("reason") or "existing"
            elif failure:
                state, reason, detail = failure["state"], failure["reason"], failure["detail"]
            elif record and record.get("app_off"):
                state, reason = "off", "app-off"
            elif not record and not recorded:
                state, reason = "stopped", "never-started"
            else:
                state, reason = "stopped", "stopped" if (record or {}).get("intent") == "stop" else "ended"
        return {"v": 1, "state": state, "reason": reason,
                "home": self.home, "harness": recorded.get("harness"), "account": recorded.get("account"),
                "origin": (record or {}).get("origin"), "boot": (record or {}).get("boot"),
                # The answer's terminal keeps the four keys its consumer's
                # contract names; on Herdr its server is the core id.
                "terminal": terminal and {key: terminal[key] for key in ("server", "session", "window", "pane")},
                "detail": detail}

    def plain_status(self, record, status):
        answer = self.answer(record, status)
        if answer["reason"] != "launch-failed":
            return answer
        import watch

        try:
            settings = json.loads(watch.checked([BASH, BACKEND.with_name("jarvis-env.sh"), "config", self.home],
                                                timeout=self.deadline - time.monotonic()))
        except (watch.Failure, ValueError):
            # Preserve the recorded answer when the role cannot be established.
            return answer
        if watch.role(settings).kind == "satellite":
            answer.update(state="stopped", reason="never-started", detail="")
        return answer

    def attach(self):
        # Lock-free, as status reads: the answer names the live controller,
        # a predecessor's during succession included.
        try:
            status = self.status()
            terminal = self.terminal(status)
        except (OSError, ValueError, subprocess.TimeoutExpired) as failure:
            raise Refusal("record-unreadable", short(type(failure).__name__ + ": " + str(failure))) from failure
        if not terminal:
            raise Refusal("no-controller")
        return predecessor(status["recorded"]).attach(self, terminal)

    def _emit(self, answer):
        if self.request_account_notices:
            answer = {**answer, "account_notices": list(self.request_account_notices)}
        print(json.dumps(answer, separators=(",", ":")), flush=True)
        self.emitted = True

    def report_due(self, inputs=False):
        # The controller owns the session start; orch owns cadence and receipts.
        # INPUTS adds what the answer stands on, for a caller that holds it; a
        # runtime that names no inputs leaves them null.
        record = self.read()
        if not record or not record.get("report_started_at"):
            raise Refusal("record-unreadable", cause="report-start-unrecorded")
        result = self.run([str(ORCH_RUNTIME), "report", "due", "--session-start", str(record["report_started_at"])],
                          check=False, env=os.environ)
        self.emitted = True
        code, line = result.returncode, None
        try:
            if not code:
                answer = json.loads(result.stdout.splitlines()[-1])["result"]
                line, named = answer["line"], answer.get("inputs")
        except (IndexError, KeyError, TypeError, ValueError):
            code = 1
        if code:
            print("jarvis-session: operation=orch-runtime report due exit=" + str(result.returncode), file=sys.stderr)
            sys.stderr.write(result.stdout + result.stderr)
        elif inputs:
            print(json.dumps({"line": line, "inputs": named and [str(self.path), *named], "next": answer.get("next")}))
        elif line:
            print(line)
        return None, code

    @staticmethod
    def private_brief(args):
        # The record keeps the checked text, not the path: a consumer may
        # remove the file before a later hand-over.
        if not args.brief_file:
            return None
        private = Path(args.brief_file).read_text().strip()
        if not private or not clean(private):
            raise Refusal("record-unreadable", cause="brief-unreadable")
        return private

    def update_brief(self, args):
        private = self.private_brief(args)
        if private is None:
            raise Refusal("record-unreadable", cause="brief-missing")
        with self.locked():
            record = self.read()
            # A start or a hand-over already holds its delivery text.
            if not record or record.get("app_off"):
                raise Refusal("record-unreadable", cause="app-off" if record else "no-session-record")
            answer = self.answer(record, self.status())
            if answer["state"] != "running":
                raise Refusal("record-unreadable", cause="controller-not-running state=" + answer["state"])
            record["private_brief"] = private
            self.write(record)
            return answer, 0

    def server(self, harness):
        """The home's private tmux server and its one session, made where none
        stands: an idle shell the first start runs its controller in."""
        if not shutil.which("tmux"):
            raise Refusal("tmux-missing")
        read = self.tmux("display-message", "-p", "-t", "=" + SESSION_NAME + ":", "#{socket_path}", check=False)
        if read.returncode == 0 and read.stdout.strip():
            return read.stdout.strip()
        # The server's environment is what every window it opens inherits.
        env = environment(harness, policy=True)
        made = self.run([*self.server_scope(env), "tmux", "-L", self.label, "new-session", "-d", "-s", SESSION_NAME, "-n", SESSION_NAME,
                         "-c", self.home, "-P", "-F", "#{socket_path}"], env=env)
        return made.stdout.strip()

    def server_scope(self, env):
        # A service's stop must not stop the server it started. A login
        # session keeps its own lifetime, independent of the user manager.
        try:
            cgroup = Path("/proc/self/cgroup").read_text()
        except OSError:
            return []
        own = next((line[3:] for line in cgroup.splitlines() if line.startswith("0::")), "")
        parts = own.split("/")
        manager = next((i for i, part in enumerate(parts) if part == "user@" + str(os.getuid()) + ".service"), None)
        if manager is None:
            return []
        slice_name = next((part for part in reversed(parts[manager + 1:]) if part.endswith(".slice")), None)
        if not slice_name:
            return []
        scope = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--slice=" + slice_name]
        try:
            probe = self.run([*scope, "true"], check=False, env=env)
            cause = None if probe.returncode == 0 else (probe.stderr.strip().split("\n")[0] or "exit=" + str(probe.returncode))
        except OSError as failure:
            cause = type(failure).__name__ + ": " + str(failure)
        if cause is None:
            return scope
        print("jarvis-session: tmux-scope=unavailable slice=" + slice_name + " cause=" + json.dumps(cause), file=sys.stderr)
        return []

    def unattended(self, harness):
        # The home names the harnesses whose managed session runs with nobody
        # at its pane: those launch under the full bypass.
        result = self.backend("unattended", harness, self.home, check=False)
        if result.returncode:
            print(result.stderr, end="", file=sys.stderr)
            raise Refusal("record-unreadable", cause="unattended-unread exit=" + str(result.returncode))
        return "named" in result.stdout.split()

    def herdr_host(self):
        """Whether agent-runtime opens this home's next controller on Herdr:
        its AGENT_RUNTIME_HOST reads `hc`, the caller's environment over the
        home's settings, as agent-runtime reads it. Any other word leaves the
        tmux route, where agent-runtime's own read refuses a word it does
        not know."""
        if self.host is None:
            reader = ('source "$1/jarvis-env.sh"\n'
                      'kendex_load_project_env "$2" -- AGENT_RUNTIME_HOST || exit 1\n'
                      'printf "%s" "${AGENT_RUNTIME_HOST-}"\n')
            result = self.run([BASH, "--noprofile", "--norc", "-c", reader, "launch-host", str(BACKEND.parent),
                               self.home], check=False, env=dict(os.environ))
            if result.returncode:
                print(result.stderr, end="", file=sys.stderr)
                raise Refusal("record-unreadable", "launch-host-unread")
            self.host = result.stdout.strip()
        return self.host == "hc"

    def destination(self, harness, seat=None):
        """The tmux server a successor opens on: the predecessor SEAT's own
        where it has one, else the home's; None where it opens on Herdr."""
        if self.herdr_host():
            return None
        return (seat and seat.intent_socket(None)) or self.server(harness)

    def pick_diagnostics(self, code, errors, seen=None):
        """Forward account notices from answered picks and keep other diagnostics for the caller."""
        if seen is None:
            seen = self.request_account_notices
        if seen is None:
            seen = {}
        remaining = []
        for line in errors.splitlines(keepends=True):
            if line.startswith(ACCOUNT_NOTICES):
                notice = line.rstrip("\r\n")
                if seen.get(notice):
                    continue
                # The caller still writes failed calls' diagnostics in their original order.
                seen[notice] = not code
                if not code:
                    sys.stderr.write(line)
                    continue
            remaining.append(line)
        return "".join(remaining)

    def ready_successor(self, *args):
        words = list(args)
        omitted = set()
        seen = self.request_account_notices if self.request_account_notices is not None else {}
        while True:
            result, code, refusal, errors = self.reply(*words)
            errors = self.pick_diagnostics(code, errors, seen)
            successor = (result or {}).get("successor")
            if code or not successor:
                return result, code, refusal, errors
            account = successor.get("account") or self.env["HOME"]
            problem = setup_problem(successor["harness"], account)
            if not problem:
                return result, code, refusal, errors
            if account in omitted:
                raise Refusal("selection-conflict", "The setup exclusion did not reach " + account + ".")
            omitted.add(account)
            words.extend(("--omit-account", account))
            print("jarvis-session: successor-lane-excluded account=" + account
                  + " reason=harness-setup-pending fix=" + problem, file=sys.stderr)

    def choose(self, args, recorded, resume_only=False):
        """The pending a start opens: the recorded launch resumed where the
        person asks for it and states nothing else, else the stated account,
        else the account the controller walk picks for the stated harness.
        A resume-only start refuses with the reason in place of any other."""
        resumable = (args.mode == "resume" and recorded.get("session_id") and recorded.get("harness") == args.harness
                     and (args.account is None or recorded.get("account") == args.account)
                     and (args.model is None or recorded.get("model") == args.model))
        if resumable:
            result, code, refusal, errors = self.runtime("controller", "successor", "--record", self.fleet(), "--resume")
            if not code:
                return result["successor"], "resumed"
            if refusal != "session-missing":
                sys.stderr.write(errors)
                raise Refusal("record-unreadable", cause="resume-refused " + str(refusal))
            reason = "new-history-gone"
        elif recorded.get("harness"):
            same = recorded.get("harness") == args.harness and recorded.get("account") in (None, args.account)
            reason = "new-requested" if same or args.account is None else "new-selection-changed"
        else:
            reason = "new-no-record"
        if resume_only:
            raise Refusal(reason)
        pending = {"harness": args.harness}
        if args.model is not None or args.account is None:
            # The walk is the one judge of an account and the one reader of a
            # model's class; a stated account takes the walk's model alone.
            entry = ":".join([args.harness] + ([args.model, args.effort] if args.model is not None else []))
            chooser = self.ready_successor if args.account is None else self.reply
            result, code, refusal, errors = chooser("controller", "successor", "--record", self.fleet(),
                                                    "--cwd", self.home, "--preference", entry)
            if args.account is not None:
                errors = self.pick_diagnostics(code, errors)
            if code or not result.get("successor"):
                sys.stderr.write(errors)
                print("jarvis-session: selection-failed walk=" + json.dumps((result or {}).get("walk")), file=sys.stderr)
                raise Refusal("selection-conflict", cause="selection-failed " + str(refusal.get("key") or "no-successor"))
            pending = result["successor"]
        if args.account is not None:
            pending["account"] = str(Path(args.account).resolve(strict=True))
            pending.pop("home", None)
        pending["cwd"] = self.home
        # The handoff each successor reads; the record keeps it for every
        # later hand-over.
        pending["handoff"] = str(Path(self.home) / "state/handoff.md")
        if self.unattended(args.harness):
            pending.update(permission="bypass", extra_args=[])
        else:
            pending.update(permission="native", extra_args=[])
        return pending, reason

    def start(self, args, resume_only=False):
        boot = None
        if args.origin == "boot":
            boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip() + ":" + os.environ.get("XDG_SESSION_ID", "")
        with self.locked():
            record = self.read()
            if args.origin == "manual" and record is None:
                self.initialize()
            if not self.herdr_host() and not shutil.which("tmux"):
                raise Refusal("tmux-missing")
            status = self.status()
            if boot and record and record.get("boot") == boot:
                return self.answer(record, status), 0
            record = record or self.fresh(args.origin, boot)
            if boot:
                record["boot"] = boot
            if args.origin == "app-on":
                record["app_off"] = False
            if record.get("app_off"):
                self.write(record)
                if boot:
                    return self.answer(record, status), 0
                return self.answer(record, status, state="blocked", reason="app-off"), 1
            answer = self.answer(record, status)
            if answer["state"] in ("starting", "handing-over", "stopping"):
                self.write(record)
                return answer, 0
            if not shutil.which(args.harness):
                raise Refusal("app-missing")
            self.env = environment(args.harness, policy=True)
            recorded = (status or {}).get("recorded") or {}
            if args.adopt_pane or args.adopt_terminal:
                if answer["state"] == "running":
                    # An adopted session would be a second controller beside this one.
                    raise Refusal("name-conflict")
                return self._adopt(args, record)
            if answer["state"] == "running":
                matching = (recorded.get("harness") == args.harness
                            and args.account in (None, recorded.get("account"))
                            and args.model in (None, recorded.get("model")))
                if matching:
                    record.update(origin=record.get("origin") or args.origin, app_off=False)
                    record["report_started_at"] = record.get("report_started_at") or int(time.time())
                    self.write(record)
                    return self.answer(record, status, state="running", reason="existing") | {"terminal": answer["terminal"]}, 0
                # Another selection replaces the running controller: its stop
                # settles before the new start opens.
                self.runtime("controller", "stop", *self.reach(self.recorded_socket(recorded)), "--effect-exit")
                status = self.status()
                recorded = (status or {}).get("recorded") or {}
            self.initialized_fleet()
            pending, reason = self.choose(args, recorded, resume_only)
            if pending.get("account") and (reason == "resumed" or args.account is not None):
                # No walk judged this account. A window opened on a spent one
                # closes at once; refused before the start intent, the record
                # still reads the controller ended, so the watch loop hands it
                # to an account with room. The bound is 100 percent: below it
                # the account still runs, past the selection bound too. A
                # judge that cannot answer leaves Start as it was before it
                # judged.
                room = self.room(pending["harness"], pending["account"], pending.get("model"), max_pct=100)
                if room is None:
                    print("jarvis-session: account-judge=unavailable account=" + pending["account"], file=sys.stderr)
                elif room.get("answer") == "walled":
                    raise Refusal("account-walled", short(pending["account"] + " has no room left."
                                                          " Start Jarvis on an account with room."))
            problem = setup_problem(pending["harness"], pending.get("account") or self.env["HOME"])
            if problem:
                raise Refusal("trust-required", problem)
            socket = self.destination(pending["harness"])
            # A restart's resume names no brief, and --keep-brief asks for the
            # recorded one: the recorded one still holds.
            private = record.get("private_brief") if resume_only or args.keep_brief else self.private_brief(args)
            record.update(origin=args.origin, app_off=False, report_started_at=int(time.time()), private_brief=private,
                          reason=reason, intent="start", failure=None)
            self.write(record)
            self.detach(dict(pending, window=SESSION_NAME, seat=SEAT), socket, start_brief(private), resume_only)
            # The detached start records its outcome under this lock, so until
            # this call returns a start that is not running is still starting.
            answer = self.answer(record, self.status())
            return (answer if answer["state"] == "running" else
                    self.answer(record, state="starting", reason="launching")), 0

    def detach(self, pending, socket, brief, resume_only=False):
        # The start runs to its confirmation past this call's bound, so a
        # process of its own runs it and records a failure's words here.
        state = self.path.parent
        brief_file = state / ("start-brief-" + uuid.uuid4().hex + ".txt")
        brief_file.write_text(brief)
        request = state / ("start-request-" + uuid.uuid4().hex + ".json")
        request.write_text(json.dumps({"controller": pending, "brief_file": str(brief_file), "session": SESSION_NAME,
                                       "resume_only": resume_only}))
        record = self.read()
        record["start_request"] = str(request)
        self.write(record)
        with (state / "session.log").open("a") as log:
            subprocess.Popen([sys.executable, "-B", "-c",
                              "import os, runpy, sys; runpy.run_path(sys.argv[1], run_name='jarvis_start')['Session'](sys.argv[2], dict(os.environ)).started(sys.argv[3], sys.argv[4], sys.argv[5])",
                              str(Path(__file__).resolve()), self.home, str(request), str(brief_file), socket or ""],
                             stdin=subprocess.DEVNULL, stdout=log, stderr=log, cwd=self.home,
                             env=dict(os.environ, JARVIS_BASH=BASH), start_new_session=True)
        # The answer reads the start's intent once it stands.
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            status = self.status()
            if status and (status.get("open_intents") or status.get("live")):
                return
            if request.exists() is False:
                return
            time.sleep(0.1)

    def started(self, request, brief_file, socket):
        """The detached start: agent-runtime's start, its failure's words kept for the answer."""
        try:
            self.deadline = time.monotonic() + 3600
            if (self.read() or {}).get("start_request") != request:
                return
            print("jarvis-session: start record=" + str(self.fleet()) + " socket=" + (socket or "none"), flush=True)
            try:
                result, code, refusal, errors = self.runtime("controller", "start", *self.reach(socket),
                                                             "--request", request, "--effect-exit", timeout=3600)
            except Refusal as failure:
                # A start that ended without its answer is failed all the same.
                print("jarvis-session: start refused " + failure.reason, flush=True)
                self.start_failed(request, {"state": failure.state, "reason": failure.reason,
                                            "detail": short(failure.detail)})
                return
            print("jarvis-session: start exit=" + str(code) + " " + json.dumps(result if result else refusal))
            sys.stdout.write(errors)
            with self.locked():
                record = self.read()
                if (record or {}).get("start_request") != request:
                    if record and record.get("intent") == "stop":
                        status = self.status()
                        if (status or {}).get("live"):
                            _, stopped, _, errors = self.runtime("controller", "stop", *self.reach(socket),
                                                                 "--effect-exit", timeout=3600)
                            if stopped:
                                sys.stderr.write(errors)
                                raise Refusal("record-unreadable", cause="stop-refused exit=" + str(stopped))
                    return
            if code == 0:
                return
            settled = (result or {}).get("settled") or {}
            observation = settled.get("observation") or {}
            note = observation.get("note") or refusal or "start-failed"
            body = json.loads(Path(request).read_text())
            if note == "session-missing" and body["controller"].get("resume") and not body.get("resume_only"):
                # The recorded session is gone: the start opens a new one.
                for key in ("resume", "resume_file"):
                    body["controller"].pop(key, None)
                Path(request).write_text(json.dumps(body))
                with self.locked():
                    record = self.read()
                    if (record or {}).get("start_request") != request:
                        return
                    record["reason"] = "new-history-gone"
                    self.write(record)
                return self.started(request, brief_file, socket)
            blocked = BLOCKED_NOTES.get(note)
            failure = ({"state": "blocked", "reason": blocked,
                        "detail": short("Sign in to the chosen account and retry Start." if blocked == "sign-in-required" else "")}
                       if blocked else {"state": "failed", "reason": "launch-failed",
                                        "detail": short("Jarvis could not start: " + note + ". Check the Jarvis session log.")})
            if failure["state"] == "blocked" and failure["reason"] == "selection-conflict":
                failure["detail"] = ""
            self.start_failed(request, failure)
        finally:
            for path in (request, brief_file):
                Path(path).unlink(missing_ok=True)

    def start_failed(self, request, failure):
        """Record FAILURE for the start REQUEST names, while the record still asks for that start."""
        with self.locked():
            record = self.read()
            if record and record.get("start_request") == request and record.get("intent") == "start":
                record["failure"] = failure
                self.write(record)

    def _adopt(self, args, record):
        # The session a person runs by hand takes the predecessor's place:
        # the record binds its terminal and the posture it was launched
        # under, then the one hand-over opens the managed successor where a
        # fresh start opens, unattended where the home names its harness, as
        # a fresh start is. Every refusal before the adoption leaves both
        # sessions and every record as they were.
        terminal = args.adopt_pane or args.adopt_terminal

        def refused(cause, detail=""):
            raise Refusal("selection-conflict", cause="adopt cause=" + cause + " terminal=" + terminal
                          + (" " + detail if detail else ""))
        if args.adopt_pane:
            if not os.environ.get("TMUX"):
                refused("no-tmux")
            caller_socket = os.environ["TMUX"].split(",")[0]
            read = self.tmux("display-message", "-p", "-t", args.adopt_pane, "#{pane_id}\t#{pane_dead}",
                             check=False, socket=caller_socket)
            fields = read.stdout.strip().split("\t")
            if read.returncode or len(fields) != 2 or fields[0] != args.adopt_pane:
                refused("terminal-missing")
            if fields[1] != "0":
                refused("terminal-finished")
            where = ["--pane", args.adopt_pane, "--socket", caller_socket]
        else:
            # The caller's own hc selects the core the terminal is on.
            try:
                detail = self.hc_json("terminal-unread", "get", "--json", args.adopt_terminal)
            except Refusal as failure:
                if failure.reason == "hc-missing":
                    raise
                refused("terminal-missing", failure.detail)
            if not isinstance(detail, dict) or detail.get("address") != args.adopt_terminal:
                refused("terminal-missing")
            if detail.get("state") != "live":
                refused("terminal-finished")
            where = ["--terminal", args.adopt_terminal]
        posture = {"permission": "bypass", "extra_args": []} if self.unattended(args.harness) else {}
        private = self.private_brief(args)
        destination = self.destination(args.harness)
        self.initialized_fleet()
        argv = ["controller", "adopt", "--record", self.fleet(), *where, "--harness", args.harness]
        if args.account is not None:
            argv += ["--account", str(Path(args.account).resolve(strict=True))]
        # agent-runtime is the one judge of which process in the terminal
        # runs the harness: PID must be the harness its check reads there,
        # or run inside it, before the adoption writes anything.
        checked, code, refusal, errors = self.runtime(*argv, "--check")
        if code:
            sys.stderr.write(errors)
            refused(str(refusal))
        if not runs_under(args.adopt_pid, checked["identity"]["pid"]):
            refused("pid-not-harness")
        result, code, refusal, errors = self.runtime(*argv)
        if code:
            sys.stderr.write(errors)
            refused(str(refusal))
        record.update(origin=args.origin, app_off=False, report_started_at=int(time.time()),
                      private_brief=private, reason="new-requested", intent="succeed", failure=None)
        self.write(record)
        return self._hand_over(record, "context", destination, posture)

    def initialize(self):
        # The first manual Start in a home this machine never recorded writes
        # its missing starting files. Boot and app starts never do: an app
        # calls init itself.
        home = home_module()
        if home.complete(self.home):
            return
        try:
            report = home.init(self.home)
        except home.Refused as refusal:
            print(refusal.line(), file=sys.stderr)
            raise Refusal("home-not-dedicated", home.SEPARATE_FOLDER)
        except home.Failed as failure:
            print(failure.line(), file=sys.stderr)
            raise Refusal("launch-failed", "Jarvis could not set up its starting files. Check the init line in the output.", "failed")
        for line in home.settings_lines(report):
            print(line, file=sys.stderr)

    def auth_recovery_status(self, auth_wall):
        """The status of the controller observed at the auth wall."""
        status = self.status()
        current = controller_binding(status)
        if current is None:
            raise Refusal("record-unreadable", "auth-controller-unreadable")
        if current != auth_wall:
            raise Refusal("record-unreadable", "auth-controller-changed")
        return status

    def succeed(self, account_walled=False, usage_wall=None, reset_passed=False, resume_cursor=None, exited=False,
                provider_stop=None, episode=None, *, auth_wall=None, policy_failed=None):
        with self.locked():
            record = self.read()
            if record and record.get("app_off"):
                raise Refusal("app-off")
            if not record:
                raise Refusal("record-unreadable", "no-session-record")
            status = self.status() if auth_wall is None else self.auth_recovery_status(auth_wall)
            if policy_failed is not None:
                self.check_policy_controller(status, policy_failed)
            answer = self.answer(record, status)
            if (auth_wall is not None and status["live"]
                    and (answer["state"], answer["reason"]) == ("stopped", "ended")):
                # Tmux may observe the exit after the runtime reads a live
                # predecessor. Confirm the same instance before moving it.
                status = self.auth_recovery_status(auth_wall)
                answer = self.answer(record, status)
            if answer["state"] == "handing-over":
                return answer, 0
            auth_ended = auth_wall is not None and (answer["state"], answer["reason"]) == ("stopped", "ended")
            if exited or auth_ended:
                # An ended controller needs a headroom successor without
                # retiring a live pane. An asked Stop or an open start owns
                # its own transition.
                if (not status or status.get("live") or status.get("open_intents") or record.get("intent") == "stop"
                        or not (status.get("recorded") or {}).get("harness")):
                    raise Refusal("record-unreadable", "controller-not-exited")
                recorded = status["recorded"]
                self.env = environment(recorded.get("harness"), policy=True)
                record.update(intent="succeed", failure=None, reason="new-requested")
                self.write(record)
                return self._hand_over(record, "headroom", self.destination(recorded["harness"]), cause="dead")
            if answer["state"] != "running":
                raise Refusal("record-unreadable", "controller-not-running state=" + answer["state"]
                              + " reason=" + answer["reason"])
            recorded = status["recorded"]
            seat = predecessor(recorded)
            self.env = environment(recorded.get("harness"), policy=True)
            if policy_failed is not None:
                return self.recover_policy_failure(record, status, seat, policy_failed)
            if provider_stop:
                if not seat or provider_stop != [recorded.get("session_id"), seat.key]:
                    raise Refusal("record-unreadable", "provider-stop-names-another-controller")
                return self.provider_stop(record, status, episode)
            choice = None
            if usage_wall:
                if not seat or usage_wall != [recorded.get("session_id"), seat.key]:
                    raise Refusal("record-unreadable", "usage-wall-names-another-controller")
                recovery = None
                if resume_cursor is not None:
                    try:
                        recovery = self.resume_wall(recorded, resume_cursor)
                    except (Refusal, OSError, subprocess.SubprocessError) as failure:
                        print("jarvis-session: resume-read=unavailable cause=" + type(failure).__name__, file=sys.stderr)
                        recovery = {"wall_recovery": "pending"}
                    if recovery["wall_recovery"] == "confirmed":
                        return {**answer, **recovery}, 0
                choice = self.wall_choice(recorded, "headroom", Path(self.home) / "state/handoff.md")
                if not choice.get("successor"):
                    if recovery is None:
                        recovery = self.resume_wall(recorded) if reset_passed else {"wall_recovery": "waiting"}
                    return {**answer, **recovery}, 0
            record.update(intent="succeed", failure=None, reason="new-requested")
            self.write(record)
            return self._hand_over(record, "headroom" if account_walled else "context",
                                   self.destination(recorded["harness"], seat), choice=choice)

    def wall_choice(self, recorded, mark, handoff):
        choice, code, refusal, errors = self.ready_successor(
            "controller", "successor", "--record", self.fleet(), "--cwd", self.home,
            "--predecessor", predecessor(recorded).name, "--mark", mark, "--handoff", handoff)
        if code:
            self.refuse_successor(refusal, errors, "The successor could not be chosen: ")
        return choice

    @staticmethod
    def policy_refusal_detail(refusal):
        refusal = refusal or {}
        fields = dict(refusal.get("fields") or [])
        path = fields.get("path")
        if not path or Path(path).name != "account-policy.env":
            return ""
        line = " line=" + fields["line"] if "line" in fields else ""
        reason = fields.get("reason") or fields.get("cause") or refusal.get("text") or refusal["key"]
        # Keep the complete path so the operator can locate the file.
        return printable_detail("Account policy" + line + " cause=" + reason + " path=" + path)

    def refuse_successor(self, refusal, errors, message):
        sys.stderr.write(errors)
        message += str(refusal.get("key")) + "."
        detail = self.policy_refusal_detail(refusal) or message
        raise Refusal("handover-failed", detail, "failed", cause=message)

    def room(self, harness, account, model=None, max_pct=None):
        """The controller's own judgement of ACCOUNT for HARNESS and MODEL,
        under the bound MAX_PCT where given, else the selection bound:
        `accounts pick --for-controller`'s reply, or None where the judge
        refused to answer, its diagnostic on stderr."""
        pick = ["accounts", "pick", "--harness", harness, "--account", account, "--record", self.fleet(),
                "--for-controller"]
        if model:
            pick.extend(("--native-model", model))
        if max_pct is not None:
            pick.extend(("--max-pct", str(max_pct)))
        room, code, _, errors = self.runtime(*pick)
        errors = self.pick_diagnostics(code, errors)
        if code:
            sys.stderr.write(errors)
            return None
        return room

    def check_policy_controller(self, status, binding):
        if (controller_binding(status) != binding or not status.get("live")
                or status["recorded"].get("harness") != "copilot"):
            raise Refusal("record-unreadable", "policy-controller-changed")

    def recover_policy_failure(self, record, status, seat, binding):
        recorded = status["recorded"]
        submission = record.get("policy_submission")
        # succeed already reconciled any open intent. Without a fresh failure
        # mark on this binding, a missing receipt cannot authorize a retry.
        if (submission and submission["binding"] == binding
                and not transfer_failure(recorded, submission)):
            raise Refusal("handover-failed", "The previous policy recovery transfer has no retry evidence.", "failed")
        _, code, refusal, errors = self.reply("deliver", "--no-paste", *self.session_facts(recorded))
        state = dict(refusal.get("fields") or []).get("state")
        if not (code and refusal.get("key") == "deliver-refused" and state == "managed-policy-failed"):
            sys.stderr.write(errors)
            raise Refusal("handover-failed", "The managed policy failure is no longer confirmed: "
                          + str(state or refusal.get("key") or "idle") + ".", "failed")

        socket = self.destination(recorded["harness"], seat)
        # The pane cannot take another turn, but the runtime still owns
        # retirement of the recorded foreground after proving the successor.
        return self._hand_over(record, "dead", socket, cause="dead", policy_binding=binding)

    def session_facts(self, recorded):
        """`agent-runtime deliver`'s facts of the RECORDED controller's session."""
        seat = predecessor(recorded)
        if not seat:
            raise Refusal("record-unreadable", cause="controller-unrecorded")
        return seat.deliver_facts(self, recorded)

    def provider_stop(self, record, status, episode):
        """agent-runtime's decision for a provider stop of the recorded
        controller, taken: a resume types the continue line into its pane, a
        move hands it over to the entry on another provider the decision
        chose. EPISODE is the start and latest failure an earlier answer
        named. The decision is asked only of a pane that sits idle: a pane
        still working, as with the turn the last resume started, decides
        nothing, so a turn that runs never ages the episode. A pane in any
        other state, at a dialog or unjudged, is a failure that names it."""
        recorded = status["recorded"]
        facts = self.session_facts(recorded)
        answer = self.answer(record, status)
        _, code, refusal, errors = self.reply("deliver", "--no-paste", *facts)
        if code:
            # `deliver` names the screen's state, and no unjudged cause, in
            # its refusal's fields.
            state = dict(refusal.get("fields") or []).get("state")
            if refusal.get("key") == "deliver-refused" and state == "working":
                return {**answer, "provider_recovery": "busy"}, 0
            sys.stderr.write(errors)
            raise Refusal("handover-failed", "The session's pane could not be read: " + str(refusal.get("key"))
                          + (" state=" + state if state else "") + ".", "failed")
        handoff = Path(self.home) / "state/handoff.md"
        since = ["--since", episode[0], "--last", episode[1]] if episode else []

        def decide(recorded):
            decision, code, refusal, errors = self.ready_successor(
                "controller", "successor", "--record", self.fleet(), "--cwd", self.home, "--predecessor",
                predecessor(recorded).name, "--stop", "provider", *since, "--handoff", handoff)
            if code:
                self.refuse_successor(refusal, errors, "The provider stop was not decided: ")
            return decision

        decision = decide(recorded)
        action = decision["action"]["action"]
        if action == "move-provider":
            record.update(intent="succeed", failure=None, reason="new-requested")
            self.write(record)
            # A provider-stopped session is retired as a walled one is: its
            # harness runs and takes no turn.
            moved, code = self._hand_over(record, "headroom", self.destination(recorded["harness"], predecessor(recorded)),
                                          choice=decision, choose=decide)
            return {**moved, "provider_recovery": "moved", "episode": decision["episode"]}, code
        if action != "resume":
            raise Refusal("handover-failed", "agent-runtime answered " + str(action) + " for a provider stop.", "failed")
        # A resume past the patience whose walk could not judge another
        # provider is why the session never moves: the answer names it.
        unjudged = walk_unjudged(decision)
        if unjudged:
            print(" ".join(filter(None, ("jarvis-session: provider-walk=" + str(unjudged[0]), unjudged[1]))),
                  file=sys.stderr)
            detail = self.policy_refusal_detail(decision.get("walk_refused"))
            if detail:
                answer["detail"] = detail
        result, code, refusal, errors = self.runtime("deliver", "--line", PROVIDER_RESUME, *facts)
        if code or result.get("delivery") not in ("confirmed", "unconfirmed"):
            sys.stderr.write(errors)
            raise Refusal("handover-failed", "The session could not resume: " +
                          str(refusal or (result or {}).get("cause")) + ".", "failed")
        return {**answer, "provider_recovery": "resumed" if result["delivery"] == "confirmed" else "unconfirmed",
                "episode": decision["episode"], **({"provider_walk": unjudged[0]} if unjudged else {})}, 0

    def resume_wall(self, recorded, cursor=None):
        if cursor is None:
            if not recorded.get("account"):
                return {"wall_recovery": "waiting"}
            room = self.room(recorded["harness"], recorded["account"], recorded.get("model"))
            if room is None:
                raise Refusal("record-unreadable", cause="room-unread")
            if room.get("exit") != 0:
                return {"wall_recovery": "waiting"}
        args = ["deliver", "--line", "Continue your work after the usage limit reset."]
        if cursor is None:
            args.append("--account-room")
        else:
            args.extend(("--no-paste", "--turns-before", cursor, "--bound-secs", "0"))
        args.extend(self.session_facts(recorded))
        try:
            result, code, refusal, errors = self.runtime(*args, track_launch=True)
        except CommandNotStarted as failure:
            print("jarvis-session: resume-not-started cause=" + str(failure), file=sys.stderr)
            return {"wall_recovery": "waiting" if cursor is None else "pending"}
        except (Refusal, OSError, subprocess.SubprocessError) as failure:
            print("jarvis-session: resume-answer=unavailable cause=" + type(failure).__name__, file=sys.stderr)
            return {"wall_recovery": "pending"}
        if cursor is not None and (code or result.get("delivery") != "confirmed"):
            if errors:
                sys.stderr.write(errors)
            return {"wall_recovery": "pending"}
        if code or result.get("delivery") not in ("confirmed", "unconfirmed"):
            sys.stderr.write(errors)
            raise Refusal("handover-failed", "The session could not resume: " +
                          str(refusal or (result or {}).get("cause")) + ".", "failed")
        if result["delivery"] == "unconfirmed":
            return {"wall_recovery": "unconfirmed",
                    "wall_resume": {"cause": result["cause"], "turns_before": result["turns_before"]}}
        return {"wall_recovery": "confirmed"}

    def prepare_handoff(self, record, handoff, cause, policy_binding):
        try:
            contents = handoff.read_bytes()
        except FileNotFoundError:
            contents = None
        digest = sha256(contents).hexdigest() if contents is not None else None
        if policy_binding is not None:
            prepared = record.get("policy_handoff")
            generation = policy_binding["generation"]
            if contents and prepared == {"generation": generation, "sha256": digest}:
                return
        # Confirmation changes the fleet generation without rewriting the note.
        missing = contents is None or digest == record.get("recovery_handoff_sha256")
        recovery = missing or not contents.strip()
        if recovery:
            if cause not in ("walled", "dead"):
                raise Refusal("record-unreadable", "handoff-missing" if missing else "handoff-empty")
            recorded = (self.status(reconcile=False) or {}).get("recorded") or {}
            session_id = printable_detail(recorded.get("session_id") or "")
            text = RECOVERY_HANDOFF.format(f" Recorded session ID: {session_id}." if session_id else "")
        else:
            text = contents.decode("utf-8")
        # The header an earlier attempt put on the handoff is agent-runtime's
        # to write again: the body it takes holds none.
        body = self.path.parent / ("succeed-body-" + uuid.uuid4().hex + ".md")
        body.write_text("".join(line for line in text.splitlines(keepends=True)
                                if not line.startswith("Start here:")))
        try:
            _, code, _, errors = self.runtime("controller", "handoff", "--record", self.fleet(), "--body", body,
                                              "--handoff", handoff)
        finally:
            body.unlink(missing_ok=True)
        if code:
            sys.stderr.write(errors)
            raise Refusal("record-unreadable", "handoff-refused")
        if recovery or policy_binding is not None:
            # Cache the installed bytes, not the walk or transfer outcome.
            installed = sha256(handoff.read_bytes()).hexdigest()
            if recovery:
                record["recovery_handoff_sha256"] = installed
            if policy_binding is not None:
                record["policy_handoff"] = {"generation": generation, "sha256": installed}
            self.write(record)

    def _hand_over(self, record, mark, socket, posture=None, choice=None, cause=None, choose=None, *,
                   policy_binding=None):
        # The caller holds the lock. Every successor takes the record's stored
        # private brief and `posture` over the one the walk carried.
        handoff = Path(self.home) / "state/handoff.md"
        cause = cause or ("walled" if mark == "headroom" else "live")
        self.prepare_handoff(record, handoff, cause, policy_binding)
        brief = self.path.parent / ("succeed-brief-" + uuid.uuid4().hex + ".txt")
        request = self.path.parent / ("succeed-request-" + uuid.uuid4().hex + ".json")
        # The accounts this call already tried: a mark the walk let expire
        # while later attempts ran must not send it back to one, so each
        # account is tried at most once and the call ends.
        tried = set()
        kept = "" if cause == "dead" else " Jarvis keeps running."
        try:
            while True:
                status = self.status(reconcile=False)
                if policy_binding is not None:
                    self.check_policy_controller(status, policy_binding)
                recorded = status["recorded"]
                choice = choice or (choose(recorded) if choose else self.wall_choice(recorded, mark, handoff))
                if not choice.get("successor") or choice["successor"].get("account") in tried:
                    detail = self.policy_refusal_detail(choice.get("walk_refused"))
                    if not detail:
                        unproved = (self.status().get("recorded") or {}).get("unproved") or []
                        named = "; ".join(entry.get("account", "") + " (" + entry.get("note", "") + ")"
                                          for entry in unproved)
                        # The walk's key leads the accounts, which the detail's
                        # bound can cut.
                        walk = walk_unjudged(choice)
                        detail = short("No account is left to take over"
                                       + (" (walk " + str(walk[0]) + ")" if walk else "")
                                       + (": " + named if named else "") + "." + kept)
                    raise Refusal("handover-failed", detail, "failed")
                successor = dict(choice["successor"], window=SESSION_NAME, seat=SEAT, **(posture or {}))
                attempted = successor.get("account")
                # An older account mark cannot prove this submission failed.
                submission = {"account": attempted, "unproved_at": unproved_account(recorded, attempted).get("at")}
                if not tried:
                    brief.write_text(start_brief(record.get("private_brief")))
                request.write_text(json.dumps({"expected": choice["expected"], "successor": successor,
                                               "brief_file": str(brief), "session": SESSION_NAME,
                                               "cause": cause,
                                               **({"exclude_account": recorded["account"]} if cause == "walled" else {})}))
                choice = None
                transfer = ("controller", "transfer", *self.reach(socket), "--request", request, "--effect-exit")
                if policy_binding is None:
                    result, code, refusal_key, errors = self.runtime(*transfer, timeout=3600)
                else:
                    # The walk reads the fleet again. Keep the predecessor's
                    # binding only once the request is ready to submit.
                    self.check_policy_controller(self.status(reconcile=False), policy_binding)
                    record.update(intent="succeed", failure=None, reason="new-requested",
                                  policy_submission=dict(submission, binding=policy_binding))
                    self.write(record)
                    result, code, refusal, errors = self.reply(*transfer, timeout=3600)
                    refusal_key = refusal.get("key")
                    if code == 1 and transfer_admission_refused(refusal):
                        del record["policy_submission"]
                        self.write(record)
                        sys.stderr.write(errors)
                        detail = refusal.get("text") or refusal_key
                        raise Refusal("handover-failed", short("Controller transfer refused: " + detail),
                                      "failed", cause=refusal_key)
                print(errors, end="", file=sys.stderr)
                # From here the transfer's own report decides: every read
                # runs under the settle's bound, the call's deadline its
                # backstop.
                self.deadline = max(self.deadline, time.monotonic() + SETTLE_SECONDS)
                # The runner stands at its composer: the job proves it, then
                # retires the predecessor, this call's own pane as often as
                # not. An open transfer whose outcome is unconfirmed (75) is
                # settled by the reconcile. The settled read alone answers the
                # hand-over, a failed one's unproved marks included.
                code, settled = self.settled_transfer(recorded.get("generation"))
                if code == 0:
                    return self.answer(record, settled), 0
                if code == 75:
                    return self.answer(record, state="handing-over", reason="succession"), 0
                if attempted:
                    tried.add(attempted)
                failure = transfer_failure(settled.get("recorded") or {}, submission) if attempted else None
                if failure:
                    print("jarvis-session: successor-unproved account=" + attempted
                          + " note=" + str(failure.get("note")), file=sys.stderr)
                    continue
                note = ((((result or {}).get("settled") or {}).get("observation")) or {}).get("note") or refusal_key
                raise Refusal("handover-failed", short("The successor on " + str(attempted) + " failed"
                                                       + (": " + note if note else "") + "." + kept), "failed")
        finally:
            for path in (brief, request):
                path.unlink(missing_ok=True)

    def settled_transfer(self, generation):
        """How the transfer the job runs ended, with the status read that
        showed it: 0 its successor published (a new generation), 3 failed
        with the predecessor in control, 75 still open past the bound. Each read reconciles: a job that ended with
        its outcome unconfirmed, as a Herdr predecessor's terminal read
        while its guard recovers it ends, leaves the intent to a reconcile,
        and a reconcile leaves an intent whose job still runs as it stands.
        The wait runs to the deadline the hand-over set from the settle's
        bound. A read that is unread decides nothing: the wait goes on to
        the transfer's own report, and a bound reached on an unread read
        refuses with its cause."""
        unread = None
        while time.monotonic() < self.deadline:
            try:
                status = self.status()
            except Refusal as failure:
                if failure.reason != "record-unreadable":
                    raise
                unread = failure
            else:
                unread = None
                if not any(intent["op"] == "request-transfer" for intent in status.get("open_intents", [])):
                    return 0 if (status.get("recorded") or {}).get("generation") != generation else 3, status
            time.sleep(0.5)
        if unread:
            raise unread
        return 75, None

    def stop(self, origin):
        with self.locked():
            record = self.read() or self.fresh(None, None)
            record["intent"] = "stop"
            record["start_request"] = None
            record["failure"] = None
            record["app_off"] = origin == "app-off" or record.get("app_off", False)
            self.write(record)
            status = self.status()
            recorded = (status or {}).get("recorded") or {}
            if any(intent["op"] == "start-controller" for intent in (status or {}).get("open_intents", [])):
                return self.answer(record, status, state="stopping", reason="stop-requested"), 0
            if (status or {}).get("live") and predecessor(recorded):
                _, code, refusal, errors = self.runtime("controller", "stop", *self.reach(self.recorded_socket(recorded)))
                if code:
                    sys.stderr.write(errors)
                    raise Refusal("record-unreadable", cause="stop-refused " + str(refusal))
                return self.answer(record, status, state="stopping", reason="stop-requested"), 0
            return self.answer(record, status), 0

    def resume(self):
        """After a restart, each recorded session through its owner's verb, one
        at a time: the delegate, then each lane the restart left down, then
        each registered checkout's overseer. An overseer resumed first reads
        its not-yet-relaunched lanes `window-gone` and relaunches them beside
        this loop. One line each; exit 1 where any refused."""
        refused = 0

        def report(kind, refusal, **names):
            nonlocal refused
            words = ["refused" if refusal else "resumed", "kind=" + kind]
            words += [name + "=" + shlex.quote(str(value)) for name, value in names.items()]
            if refusal:
                refused += 1
                key, fields = refusal
                words.append("cause=" + key)
                # A field the line already spells keeps its value under orch_,
                # unless it only repeats the line's own.
                words += [("orch_" + name if name in ("kind", "cause") or name in names else name) + "="
                          + shlex.quote(str(value)) for name, value in fields
                          if name not in names or str(names[name]) != str(value)]
            print(" ".join(words), flush=True)

        self.emitted = True
        self.deadline = time.monotonic() + RESUME_SECONDS
        report("delegate", self.resume_delegate(), checkout=self.home)
        # watch owns which registered folders are project roots.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import watch
        try:
            roots = watch.project_roots(every=True)
        except watch.Failure as failure:
            print("jarvis-session: project-list=unread " + json.dumps(failure.record), file=sys.stderr)
            report("projects", ("project-list-unread", ()))
            return None, 1
        read, overseers, lanes = set(), [], []
        for root, unread in roots:
            if unread:
                print("jarvis-session: fleet=unread " + json.dumps(unread.record), file=sys.stderr)
                report("fleet", (unread.record["key"][2], ()), checkout=root)
                continue
            refusal, path, state = self.inspected(root)
            if refusal:
                report("fleet", refusal, checkout=root)
            if path is None or path in read:
                continue
            read.add(path)
            controller = state.get("controller")
            # The home's controller is the delegate. A controller stopped on
            # purpose keeps `off` until a start opens it again.
            if (isinstance(controller, dict) and controller.get("off") is None
                    and path != self.fleet_path and root != Path(self.home)):
                overseers.append(root)
            # A lane reads down where it was running, or where orch's own
            # restart-recovery close stopped it and no launch has confirmed
            # since: orch writes `restart_closed` there and relaunches it alone.
            lanes += [(root, lane["item"]) for lane in state.get("lanes") or []
                      if lane.get("status") == "running"
                      or (lane.get("status") == "stopped" and lane.get("restart_closed"))]
        for root, item in lanes:
            self.deadline = time.monotonic() + RESUME_SECONDS
            refusal, fields = self.orch_step(root, "lane", "relaunch", "--fleet", item)
            # A hosted lane runs on its own host: this machine's restart left it.
            if refusal and refusal[0] == "lane-hosted":
                continue
            # A fresh route lost the conversation, so its work may need a look.
            route = {name: value for name, value in fields if name == "route"}
            report("lane", None if still_running("lane", refusal) else refusal, checkout=root, item=item, **route)
        for root in overseers:
            self.deadline = time.monotonic() + RESUME_SECONDS
            refusal, _ = self.orch_step(root, "resume-controller", "--fleet")
            report("overseer", None if still_running("overseer", refusal) else refusal, checkout=root)
        return None, 1 if refused else 0

    def resume_delegate(self):
        """The recorded delegate on its own conversation, through Start's
        resume, never a new one: None once it runs, resumed or still running
        (`existing`), else Start's reason as a refusal."""
        try:
            recorded = (self.status() or {}).get("recorded") or {}
            if not recorded.get("harness"):
                return "new-no-record", ()
            args = argparse.Namespace(harness=recorded["harness"], account=None, model=None, effort=None,
                                      mode="resume", origin="manual", brief_file=None, keep_brief=False,
                                      adopt_pane=None, adopt_terminal=None, adopt_pid=None)
            answer, _ = self.start(args, resume_only=True)
            if answer["state"] == "starting":
                # The detached start removes its request when it ends: the
                # next session waits for that, never beside it.
                request = (self.read() or {}).get("start_request")
                while request and Path(request).exists() and time.monotonic() < self.deadline:
                    time.sleep(0.2)
                answer = self.answer(self.read(), self.status())
        except Refusal as failure:
            return failure.reason, ()
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return "record-unreadable", ()
        # A resume-only start opens no new conversation, so a running answer
        # is the recorded one.
        if answer["state"] == "running":
            return None
        return answer["reason"], ()

    def inspected(self, root):
        """ROOT's fleet as (refusal, path, state): path None where none stands."""
        try:
            result = self.run([str(ORCH_RUNTIME), "state", "inspect", "--fleet"], check=False, env=dict(os.environ),
                              cwd=root)
        except (OSError, subprocess.TimeoutExpired) as failure:
            print("jarvis-session: operation=orch-runtime state inspect cause=" + type(failure).__name__, file=sys.stderr)
            return ("unanswered", ()), None, None
        if result.returncode == 0:
            try:
                reply = json.loads(result.stdout.splitlines()[-1])["result"]
                if isinstance(reply["state"], dict):
                    return None, Path(reply["path"]), reply["state"]
            except (IndexError, KeyError, TypeError, ValueError):
                pass
        refusal = orch_refusal(result)
        if refusal[0] == "record-missing":
            return None, None, None
        sys.stderr.write(result.stdout + result.stderr)
        return refusal, None, None

    def orch_step(self, root, *words):
        """orch-runtime WORDS run from ROOT as (refusal, fields): at exit 0 no
        refusal and the NAME=VALUE fields of orch's outcome line, else its
        refusal and no fields."""
        try:
            result = self.run([str(ORCH_RUNTIME), *words], check=False, env=dict(os.environ), cwd=root)
        except (OSError, subprocess.TimeoutExpired) as failure:
            print("jarvis-session: operation=orch-runtime " + " ".join(words[:2]) + " cause=" + type(failure).__name__,
                  file=sys.stderr)
            return ("unanswered", ()), ()
        # The session log keeps orch's own lines, its outcome line included.
        sys.stderr.write(result.stdout + result.stderr)
        if result.returncode:
            return orch_refusal(result), ()
        line = outcome_line(result.stdout)
        return None, line[1] if line else ()


# orch's answer for a session the restart did not end, by kind: a lane's
# relaunch refuses `lane-live` with nothing closed, and a controller's resume
# fails its start `overseer-live` before anything opens
# (skills/agent-runtime/runtime/src/controller/effect.rs resolve_predecessor).
# Nothing needs doing to it, so it reads resumed.
STILL_RUNNING = {"lane": ("lane-live", ()), "overseer": ("controller-resume-failed", (("note", "overseer-live"),))}


def still_running(kind, refusal):
    key, fields = STILL_RUNNING[kind]
    return refusal is not None and refusal[0] == key and set(fields) <= set(refusal[1])


def runs_under(pid, root):
    """Whether process PID is ROOT or one of its descendants, by PID's
    parent chain: /proc where it stands, read so a link that changed
    meanwhile refuses, else ps. An unread chain is no proof."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import op_fifo
    try:
        if Path("/proc/self/stat").exists():
            return any(step == root for step, _, _ in op_fifo.process_chain(pid, op_fifo.proc_read))
        while pid > 1 and pid != root:
            read = subprocess.run(["ps", "-o", "ppid=", "-p", str(pid)], capture_output=True, text=True, timeout=10)
            pid = int(read.stdout.strip()) if read.returncode == 0 else 0
        return pid == root
    except (op_fifo.Refusal, OSError, ValueError, IndexError, subprocess.SubprocessError):
        return False


def refused(verb, reason, cause):
    """The one stderr line a refused verb names its cause in. Status keeps
    stderr silent: its answer is the read."""
    if verb != "status":
        print("jarvis-session: " + verb + "=refused reason=" + reason + " cause=" + cause, file=sys.stderr)


def walk_unjudged(decision):
    """A stop decision's walk that could not judge every entry, as (key,
    fields): its refusal (`walk_refused`), else `walk-unread` with the
    entries it read unread; None where the walk judged each one or none ran."""
    refused = decision.get("walk_refused")
    if refused:
        return refused.get("key"), " ".join(name + "=" + value for name, value in refused.get("fields") or [])
    unread = (decision.get("walk") or {}).get("unread") or []
    return ("walk-unread", "entries=" + ",".join(unread)) if unread else None


def orch_refusal(result):
    """A failed orch-runtime call as (key, fields): its reply's refusal, else
    the key that leads its last line, as a close, launch or resume that failed
    or is unconfirmed after the fact prints it, with that line's NAME=VALUE
    fields, else `answer-unread`."""
    try:
        refusal = json.loads(result.stdout.splitlines()[-1])["refusal"]
        return refusal["key"], [tuple(field) for field in refusal.get("fields") or []]
    except (IndexError, KeyError, TypeError, ValueError):
        pass
    for text in (result.stdout, result.stderr):
        line = outcome_line(text)
        if line:
            return line
    return "answer-unread", (("exit", result.returncode),)


def outcome_line(text):
    """The key leading TEXT's last line and that line's NAME=VALUE fields, or
    None. A field's value runs to the next field, since a cause is free text."""
    lines = text.strip().splitlines()
    match = re.match(r"(?:orch-runtime: )?([a-z][a-z0-9-]*)(?: (.*)|$)", lines[-1]) if lines else None
    if not match:
        return None
    return match[1], re.findall(r"([a-z_]+)=(.*?)(?= [a-z_]+=|$)", match[2] or "")


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        print("jarvis-session: arguments=invalid", file=sys.stderr)
        raise SystemExit(2)


def private_value_problem(value):
    """Why VALUE cannot be written as KEY='VALUE' in the private env file, or None.

    The settings loader reads that file as data: a single-quoted value holds
    every byte but an apostrophe, and one line ends it. The app's credential
    save refuses the same values (crates/core/src/settings_secret/env_file.rs).
    """
    if "\n" in value or "\r" in value:
        return "line-break"
    if "'" in value:
        return "apostrophe"
    if any(unicodedata.category(char) == "Cc" for char in value):
        return "control-character"
    return None


def main_host(args):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import watch

    value = args.set if args.set is not None else ""
    if not args.get and watch.role({"JARVIS_MAIN_HOST": value}).kind == "invalid":
        print("jarvis-session: main-host=refused cause=setting-invalid", file=sys.stderr)
        return 2
    problem = None if args.get else private_value_problem(value)
    if problem:
        print("jarvis-session: main-host=refused cause=value-unwritable key=JARVIS_MAIN_HOST problem=" + problem,
              file=sys.stderr)
        return 2
    # Read the selected path and this one value through the same owner as
    # watch.config. Private-file diagnostics can contain other secret values.
    reader = r'''
source "$1/jarvis-env.sh"
kendex_project_env_supports selected-private-path || exit 1
kendex_load_project_env "$2" _jarvis_selected_private -- JARVIS_MAIN_HOST || exit 1
export JARVIS_MAIN_HOST="${JARVIS_MAIN_HOST:-}"
exec "$3" -c 'import json, os, sys; print(json.dumps([sys.argv[1], os.environ["JARVIS_MAIN_HOST"]]))' "$_jarvis_selected_private"
'''
    cause = "settings-unreadable"
    try:
        home = Path(args.home).resolve(strict=True)
        result = subprocess.run([BASH, "-c", reader, "jarvis-main-host", str(BACKEND.parent), str(home), sys.executable],
                                cwd=home, capture_output=True, text=True, timeout=CALL_SECONDS)
        if result.returncode:
            raise Refusal(cause)
        private, current = json.loads(result.stdout)
        if args.get:
            value = current
        else:
            # A credential save's rule (crates/core/src/settings_secret/
            # destination.rs): git must not carry the private file. A new
            # file gets the exact ignore line first; an existing one refuses.
            cause = "private-file-unwritable"
            path = (home / private).resolve()
            destinations = [(home, os.path.relpath(home / private, home))]
            # Worktree homes share private files through a final file link.
            # Its target's checkout determines whether the written bytes leak.
            if path != home / private:
                destinations.append((path.parent, path.name))
            redirects = home_module().GIT_REDIRECTS
            env = {key: value for key, value in os.environ.items() if key not in redirects}
            env["LC_ALL"] = "C"
            for directory, named in destinations:
                git = {"cwd": directory, "capture_output": True, "timeout": CALL_SECONDS, "env": env}
                check = ["git", "check-ignore", "-q", "--", named]
                cause = "git-unreadable"
                inside = subprocess.run(["git", "rev-parse", "--is-inside-work-tree"], **git)
                if inside.returncode == 0:
                    listed = subprocess.run(["git", "ls-files", "-z", "--", named], **git)
                    ignored = subprocess.run(check, **git).returncode
                    if listed.returncode or ignored not in (0, 1):
                        raise Refusal(cause)
                    pattern = "/" + re.sub(r"([*?\[\]])", r"\\\1", named)
                    pattern = pattern[:-1] + "\\ " if pattern.endswith(" ") else pattern
                    if listed.stdout:
                        raise Refusal("private-file-tracked", "run git rm --cached -- " + named + " and commit that")
                    if ignored and (directory / named).exists():
                        raise Refusal("private-file-unignored", "add " + pattern + " to .gitignore")
                    if ignored:
                        cause = "gitignore-unwritable"
                        ignore = (directory / ".gitignore").resolve()
                        existed = ignore.exists()
                        text = ignore.read_bytes() if existed else b""
                        with open(ignore, "ab") as stream:
                            stream.write((b"\n" if text and not text.endswith(b"\n") else b"") + pattern.encode() + b"\n")
                        try:
                            # Asked again before the write, as the credential save
                            # does: a deeper .gitignore's ! rule, or a .gitignore
                            # git will not read, leaves the line without effect.
                            cause = "git-unreadable"
                            ignored = subprocess.run(check, **git).returncode
                            if ignored not in (0, 1):
                                raise Refusal(cause)
                            if ignored:
                                raise Refusal("private-file-unignored", "make git ignore " + named
                                              + " (git check-ignore -v -n -- " + named + " names the rule that decides it)")
                        except (Refusal, OSError, subprocess.SubprocessError):
                            # A failed check must not leave another ignore line
                            # for each retry, as the credential save rolls back.
                            try:
                                if existed:
                                    os.truncate(ignore, len(text))
                                else:
                                    ignore.unlink()
                            except OSError:
                                raise Refusal("gitignore-unwritable")
                            raise
                # Only Git's normal discovery failures mean there is no repository;
                # a dangling gitdir instead reports "not a git repository: <dir>".
                elif not any(phrase in inside.stderr for phrase in
                             (b"not a git repository (or any ", b"not a working tree")):
                    raise Refusal(cause)
            cause = "private-file-unwritable"
            # A final single-quoted assignment the loader reads as written.
            # Follow the loader's supported file symlink layout.
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with os.fdopen(os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600), "ab") as stream:
                stream.write(("\nJARVIS_MAIN_HOST='" + value + "'\n").encode("utf-8"))
        print(json.dumps({"JARVIS_MAIN_HOST": value}))
        return 0
    except Refusal as refusal:
        print("jarvis-session: main-host=refused cause=" + refusal.reason, file=sys.stderr)
        if refusal.detail:
            print("jarvis-session: fix: " + refusal.detail + ", then run main-host again", file=sys.stderr)
        return 2
    except (OSError, ValueError, subprocess.SubprocessError):
        print("jarvis-session: main-host=refused cause=" + cause, file=sys.stderr)
        return 2


def init_home(args):
    home = home_module()
    try:
        report = home.init(args.home)
    except home.Refused as refusal:
        print(refusal.line(), file=sys.stderr)
        print(home.SEPARATE_FOLDER, file=sys.stderr)
        return 1
    except home.Failed as failure:
        print(failure.line(), file=sys.stderr)
        return 1
    for line in home.settings_lines(report):
        print(line, file=sys.stderr)
    print(json.dumps(report, separators=(",", ":")))
    return 0


def main():
    parser = Arguments()
    verbs = parser.add_subparsers(dest="verb", required=True, parser_class=Arguments)
    for verb in ("start", "status", "stop", "succeed", "update-brief", "report-due", "attach", "forward", "forward-drain",
                 "forward-wait", "forward-answer", "main-host", "init", "resume"):
        command = verbs.add_parser(verb)
        command.add_argument("--home", required=True)
        if verb == "status":
            # The default answer's key set is the VGS-1439 contract; --main is a separate shape.
            command.add_argument("--main", action="store_true")
            command.add_argument("--agent", action="store_true", help="Omit screen-only answer text from --main output.")
            # The watch loop's read: it adds `unread` and `controller` to that key set.
            command.add_argument("--mark-unread", action="store_true")
        elif verb == "report-due":
            command.add_argument("--inputs", action="store_true")
        elif verb == "forward-drain":
            # The watch-loop's own drain, whose reach status --main reports.
            command.add_argument("--collection", action="store_true")
        elif verb in ("forward", "forward-answer"):
            # Text crosses this file, never argv.
            command.add_argument("--record", required=True)
            if verb == "forward":
                command.add_argument("--expected-destination")
                command.add_argument("--expected-mode", choices=("on", "off"))
        elif verb == "forward-wait":
            command.add_argument("--key", required=True)
            command.add_argument("--timeout", type=int)
            command.add_argument("--question")
        elif verb == "main-host":
            operation = command.add_mutually_exclusive_group(required=True)
            operation.add_argument("--set")
            operation.add_argument("--clear", action="store_true")
            operation.add_argument("--get", action="store_true")
        elif verb == "update-brief":
            command.add_argument("--brief-file", required=True)
        if verb == "start":
            command.add_argument("--harness", choices=("claude", "codex", "copilot", "pi"), required=True)
            # A person's Start names only the harness; an app states every value.
            command.add_argument("--account")
            command.add_argument("--mode", choices=("resume", "new"), default="new")
            command.add_argument("--origin", choices=("boot", "manual", "app-on"), default="manual")
            command.add_argument("--brief-file")
            command.add_argument("--keep-brief", action="store_true")
            command.add_argument("--model")
            command.add_argument("--effort")
            command.add_argument("--adopt-pane")
            command.add_argument("--adopt-terminal")
            command.add_argument("--adopt-pid", type=int)
        elif verb == "stop":
            command.add_argument("--origin", choices=("app-off",))
        elif verb == "succeed":
            command.add_argument("--account-walled", action="store_true")
            command.add_argument("--usage-wall", nargs=2, metavar=("SESSION", "PANE"))
            command.add_argument("--reset-passed", action="store_true")
            command.add_argument("--resume-cursor", type=int)
            command.add_argument("--exited", action="store_true")
            command.add_argument("--provider-stop", nargs=2, metavar=("SESSION", "PANE"))
            command.add_argument("--policy-failed", metavar="CONTROLLER_JSON")
            # The episode an earlier provider-stop answer named.
            command.add_argument("--since", type=int)
            command.add_argument("--last", type=int)
    command = verbs.add_parser("owner-asks")
    operations = command.add_subparsers(dest="action", required=True, parser_class=Arguments)
    for action in ("list", "reply", "done", "later", "present", "deliver", "render"):
        help_text = {"help": "Render the active and set-aside owner asks for Slack."} if action == "render" else {}
        operation = operations.add_parser(action, **help_text)
        operation.add_argument("--home", required=True)
        if action == "list":
            operation.add_argument("--view", choices=("active", "snoozed", "answered"), required=True)
            operation.add_argument("--cursor")
        elif action not in ("deliver", "render"):
            operation.add_argument("--id", required=True)
            if action == "present":
                operation.add_argument("--destination", required=True)
                operation.add_argument("--root", required=True)
                operation.add_argument("--reserved", action="store_true")
    args = parser.parse_args()
    # Only the watch's account-walled call carries this observation. The
    # controller launch and its successor must not inherit it.
    auth_binding = os.environ.pop("KENDEX_JARVIS_AUTH_CONTROLLER", None)
    if not clean(args.home) or (args.verb == "start" and args.account is not None and not clean(args.account)):
        parser.error("path")
    if args.verb == "start" and ((args.model is None) != (args.effort is None) or not all(
            value is None or clean(value) and value and ":" not in value for value in (args.model, args.effort))):
        # One preference entry carries both, colon-separated.
        parser.error("choice")
    adopted = None if args.verb != "start" else args.adopt_pane if args.adopt_terminal is None else args.adopt_terminal
    if args.verb == "start" and ((args.adopt_pane is not None and args.adopt_terminal is not None)
                                 or (adopted is None) != (args.adopt_pid is None)):
        # A tmux pane or a Herdr terminal, with the process the person runs in it.
        parser.error("adopt")
    if args.verb == "start" and args.keep_brief and (args.brief_file is not None or adopted is not None):
        # The stored brief stands in for a new one, on the recorded session only.
        parser.error("keep-brief")
    if args.verb == "start" and adopted is not None and not (
            clean(adopted) and adopted and args.adopt_pid > 0 and args.origin == "manual" and args.mode == "new"):
        # Adoption replaces a running session with a new one, at a person's request.
        parser.error("adopt")
    if args.verb in ("forward", "forward-answer") and not (clean(args.record) and args.record):
        parser.error("record")
    if args.verb == "status" and args.agent and not args.main:
        parser.error("--agent requires --main")
    if args.verb == "forward-wait" and not (re.fullmatch(r"forward-[0-9a-f]{64}", args.key, re.ASCII)
                                            and (args.timeout is None or args.timeout > 0)
                                            and (args.question is None or re.fullmatch(r"[A-Za-z0-9._-]+", args.question))):
        parser.error("wait")
    if args.verb == "main-host":
        return main_host(args)
    if args.verb == "init":
        try:
            Path(args.home).resolve(strict=True)
        except OSError:
            parser.error("home")
        return init_home(args)
    if args.verb == "owner-asks":
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import owner_asks
        return owner_asks.main(args, Session, Refusal)
    if args.verb in ("forward", "forward-drain", "forward-wait", "forward-answer") or (args.verb == "status" and args.main):
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import forward
        return forward.main(args, home_module().home_state)
    try:
        session = Session(args.home)
        session.request_account_notices = {}
    except OSError:
        parser.error("home")
    if args.verb == "attach":
        # Attach answers on stderr only: stdout is the terminal it hands over.
        try:
            session.attach()
        except Refusal as failure:
            print("jarvis-session: attach=refused cause=" + failure.reason, file=sys.stderr)
            if failure.detail:
                print(failure.detail, file=sys.stderr)
            return 1
        return 0
    # A status read that worked answers the record, a recorded Start failure
    # included; only a read status could not make is unread.
    unread = False
    status = None
    try:
        if args.verb == "start":
            answer, code = session.start(args)
        elif args.verb == "stop":
            answer, code = session.stop(args.origin)
        elif args.verb == "succeed":
            if (args.usage_wall and not args.account_walled) or (args.reset_passed and not args.usage_wall):
                parser.error("usage-wall")
            if args.resume_cursor is not None and (not args.reset_passed or args.resume_cursor < 0):
                parser.error("resume-cursor")
            if args.exited and (args.account_walled or args.usage_wall):
                parser.error("exited")
            if args.provider_stop and (args.account_walled or args.usage_wall or args.exited):
                parser.error("provider-stop")
            policy_failed = None
            if args.policy_failed is not None:
                if args.account_walled or args.exited or args.provider_stop:
                    parser.error("policy-failed")
                try:
                    policy_failed = json.loads(args.policy_failed)
                except ValueError:
                    parser.error("policy-failed")
                if not isinstance(policy_failed, dict) or not policy_failed:
                    parser.error("policy-failed")
            if (args.since is None) != (args.last is None) or args.since is not None and not args.provider_stop:
                parser.error("episode")
            episode = None if args.since is None else (args.since, args.last)
            auth_wall = None
            if auth_binding is not None and args.account_walled and not args.usage_wall:
                try:
                    auth_wall = json.loads(auth_binding)
                except ValueError:
                    raise Refusal("record-unreadable", "auth-controller-invalid") from None
                if not isinstance(auth_wall, dict) or not auth_wall:
                    raise Refusal("record-unreadable", "auth-controller-invalid")
            answer, code = session.succeed(args.account_walled, args.usage_wall, args.reset_passed, args.resume_cursor,
                                           args.exited, args.provider_stop, episode, auth_wall=auth_wall,
                                           policy_failed=policy_failed)
        elif args.verb == "update-brief":
            answer, code = session.update_brief(args)
        elif args.verb == "report-due":
            answer, code = session.report_due(args.inputs)
        elif args.verb == "resume":
            answer, code = session.resume()
        else:
            record = session.read()
            status = session.status(allow_unstarted=record is None)
            # The watch loop still needs the recorded failure for recovery.
            answer = session.answer(record, status) if args.mark_unread else session.plain_status(record, status)
            code = 0
            if answer["terminal"]:
                print("jarvis-session: attach=" + shlex.quote(str(ENTRY)) + " attach --home " + shlex.quote(session.home),
                      file=sys.stderr)
    except Refusal as failure:
        refused(args.verb, failure.reason, failure.cause)
        try:
            record = session.read()
        except Refusal:
            record = None
        answer = session.answer(record, state=failure.state, reason=failure.reason, detail=failure.detail)
        code = 0 if args.verb == "status" else 1
        unread = True
    except (OSError, ValueError, subprocess.TimeoutExpired) as failure:
        cause = short(type(failure).__name__ + ": " + str(failure))
        refused(args.verb, "record-unreadable", cause)
        answer = session.answer(state="blocked", reason="record-unreadable", detail=cause)
        code = 0 if args.verb == "status" else 1
        unread = True
    if args.verb == "status" and args.mark_unread:
        # The recorded controller's identity, so the loop tells the
        # controller a restart started from one started after it.
        recorded = (status or {}).get("recorded") or {}
        answer["unread"] = unread
        seat = None if unread or not recorded else predecessor(recorded)
        answer["controller"] = None if unread or not recorded else {
            **{key: recorded.get(key) for key in ("session_id", "server_start")},
            "pane": seat.pane if seat else None,
            "auth": controller_binding(status)}
    if not session.emitted:
        session._emit(answer)
    return code


if __name__ == "__main__":
    sys.exit(main())
