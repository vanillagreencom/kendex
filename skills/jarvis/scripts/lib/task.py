"""Task-owned records and windows within the managed Jarvis session."""
import argparse
import base64
from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import uuid

from session import BASH, ORCH_RUNTIME, SESSION_NAME, SKILLS, Refusal, Session, environment, setup_problem


# A pane agent-runtime reads under this cause stands on no server the task's
# launch recorded: the server ended, or another one answers its socket.
SERVER_ENDED = {"server-gone", "server-replaced"}
# The desktop's display names, which agent-runtime clears from every launch
# but a controller's: a task opens its browser and the desktop tools on the
# owner's screen, so it keeps the ones its caller holds.
DESKTOP_DISPLAY = ("WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE")
WORKER_PROVIDER = SKILLS / "orch/scripts/lane-host-ssh"
WORKER_PROCESS_STATES = {"starting", "running", "stopped", "failed"}
WORKER_LAUNCH_STATES = WORKER_PROCESS_STATES | {"preparing", "prepared"}
WORKER_CANCEL_STATES = WORKER_LAUNCH_STATES | {"stopping", "closing", "absent"}
FAILED_SCRATCH_SECS = 72 * 60 * 60
# The rollback's hang backstop: its window close ends on agent-runtime's own
# reply that the task stopped. One record write under disk load measured up
# to 1.4 s, and the rollback's inspect and stop each write the record, so a
# rollback still running at about ten times both is hung, never slow.
ROLLBACK_SECONDS = 30
# Set by agent-runtime inside its wrapper, where a task's own commands run:
# the terminal server and every task's records are out of reach there.
INSIDE = os.environ.get("AGENT_RUNTIME_CONFINED") == "1"
OUTCOMES = ("succeeded", "failed")
TASK_ERRORS = (Refusal, OSError, ValueError, KeyError, subprocess.TimeoutExpired)


def report_failure(error, identifier=None):
    reason = error.reason if isinstance(error, Refusal) else type(error).__name__
    line = "jarvis-task: refused=" + reason + (" id=" + identifier if identifier else "")
    if reason == "grant-project-input":
        print(line + " " + " ".join(error.detail.splitlines()), file=sys.stderr)
        return
    print(line, file=sys.stderr)
    if isinstance(error, Refusal) and error.detail:
        print(error.detail, file=sys.stderr)


def named_path(path, *, folder=False):
    """PATH as the caller named it, resolved; one that is missing is named."""
    try:
        found = Path(path).resolve(strict=True)
    except OSError as error:
        raise Refusal("path-missing", "path=" + str(path) + " cause=" + type(error).__name__) from error
    if folder and not found.is_dir():
        raise Refusal("path-missing", "path=" + str(path) + " cause=not-a-folder")
    return str(found)


def unfollowed(path):
    """PATH as the caller named it, absolute, with no link followed."""
    name = os.path.abspath(path)
    if os.path.realpath(name) != os.path.realpath(path):
        raise Refusal("path-missing", "path=" + str(path) + " cause=parent-of-a-link")
    return name


def worker_refusal(answer, action):
    if answer.stderr.startswith("lane-host-ssh: worker-mode-disabled "):
        return Refusal("worker-mode-disabled")
    try:
        reply = json.loads(answer.stdout)
        if reply["protocol"] == "worker-task-v1":
            key, cause = reply["refusal"]["key"], reply["refusal"]["cause"]
            if isinstance(key, str) and re.fullmatch(r"[a-z][a-z0-9-]{0,63}", key):
                detail = ("cause=" + cause if isinstance(cause, str)
                          and re.fullmatch(r"[A-Za-z][A-Za-z0-9-]{0,63}", cause) else "")
                return Refusal(key, detail)
    except (ValueError, TypeError, KeyError):
        pass
    return Refusal("worker-" + action + "-refused")


def worker_payload(args, limit):
    remaining = limit

    def data(path):
        nonlocal remaining
        fd = os.open(Path(path).resolve(strict=True), os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        with os.fdopen(fd, "rb") as source:
            if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
                raise Refusal("worker-input-not-file")
            content = source.read(remaining + 1)
        if len(content) > remaining:
            raise Refusal("worker-input-too-large")
        encoded = base64.b64encode(content).decode("ascii")
        remaining -= len(encoded)
        if remaining < 0:
            raise Refusal("worker-input-too-large")
        return encoded

    payload = json.dumps({
        "harness": args.harness, "model": args.model, "effort": args.effort,
        "brief": data(args.task_file),
        "inputs": [{"name": Path(path).name, "data": data(path)} for path in args.input],
    }, separators=(",", ":"))
    if len(payload.encode("utf-8")) > limit:
        raise Refusal("worker-input-too-large")
    return payload


class Task(Session):
    def __init__(self, home, identifier):
        super().__init__(home)
        self.path = self.path.parent / "tasks" / (str(uuid.UUID(identifier)) + ".json")
        # agent-runtime's record of the task's window and harness.
        self.launched = self.path.parent / "launches" / self.path.name
        # A protected task's folder, and the part of it the task can write:
        # the outcome its own `task complete` records.
        self.private = self.path.with_suffix("")
        self.own = self.private / "own"
        self.outcome = self.own / "outcome"

    @contextmanager
    def locked(self):
        # The lock stands beside the records, which the wrapper keeps from
        # the task. Inside, one command writes one file whole.
        if INSIDE:
            yield
            return
        with super().locked():
            yield

    def fold_outcome(self, record):
        """Take the outcome RECORD's protected task wrote into RECORD. The
        task writes that folder, so what stands there is read as data of
        its own making: a plain file holding one of two words."""
        try:
            fd = os.open(self.outcome, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        except FileNotFoundError:
            return
        except OSError as error:
            print("jarvis-task: outcome=unread cause=" + type(error).__name__, file=sys.stderr)
            return
        with os.fdopen(fd, "rb") as stream:
            found = os.fstat(stream.fileno())
            word = stream.read(64).decode("ascii", "replace") if stat.S_ISREG(found.st_mode) else ""
        if word not in OUTCOMES:
            print("jarvis-task: outcome=unread cause=unknown-word", file=sys.stderr)
            return
        # `reported` marks a completion whose teardown is still owed.
        record.update(state="completed", completion={"at": min(found.st_mtime, time.time()), "outcome": word,
                                                     "reported": True})
        if not INSIDE:
            self.write(record)

    def report_outcome(self, outcome):
        fd, staged = tempfile.mkstemp(dir=self.own, prefix=".outcome-")
        with os.fdopen(fd, "w") as stream:
            stream.write(outcome)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(staged, self.outcome)

    def retire_launch(self):
        """Remove what the closed task's launch left beside its record."""
        self.launched.with_name(self.launched.name + ".launch").unlink(missing_ok=True)
        self.launched.unlink(missing_ok=True)
        # Match agent-runtime's launch_grants_path for this task's grants.
        key = sha256(os.fsencode(self.private / "grants.json")).hexdigest()
        inputs = Path.home() / ".cache/kendex/pi-sign-in" / ("lane-" + key)
        for folder in (self.private, inputs):
            if folder.exists():
                shutil.rmtree(folder)

    def inspected(self):
        """agent-runtime's reading of the task's pane and harness."""
        seen, code, refusal, errors = self.runtime("inspect", "--record", self.launched)
        if code:
            raise Refusal("terminal-unread", errors.strip() or refusal)
        return seen

    @staticmethod
    def ended(seen, *, require_read=False):
        """Whether the task's window is gone: its harness ended and the
        window closed with it, or its server ended."""
        pane = seen["pane"]
        if pane["reading"] == "gone" or pane.get("cause") in SERVER_ENDED:
            return True
        if require_read and pane["reading"] != "live":
            raise Refusal("terminal-unread", pane.get("cause", ""))
        return False

    @staticmethod
    def closure_proved(seen):
        """Whether SEEN proves the task's terminal closed: ended, and not a
        Herdr harness read lost. Inspect reads a kept terminal standing
        under another program as it reads a gone one; agent-runtime's stop
        tells them apart, so a lost reading proves nothing until it ran."""
        return Task.ended(seen) and (seen.get("herdr_program") or {}).get("program") != "lost"

    def read(self, *, inspect_worker=False, require_terminal=False):
        # Callers hold this task's lock: an ended controller is recorded here,
        # so status, completion and cleanup read one verdict.
        with self.path.open() as stream:
            record = json.load(stream)
        if record["home"] != self.home or record["id"] != self.path.stem:
            raise Refusal("record-unreadable", cause="task-record-names-another-task")
        if record["v"] == 2:
            self.worker_binding(record)
            if inspect_worker and record["completion"] is None:
                self.observe_worker(record)
            return record
        if record["v"] != 1 or "worker" in record:
            raise Refusal("record-unreadable", cause="task-record-version-unknown")
        if record["completion"] is None:
            self.fold_outcome(record)
        if record["completion"] is None and record["terminal"] and not INSIDE:
            seen = None
            try:
                seen = self.inspected()
                ended = self.ended(seen, require_read=require_terminal)
            except Refusal as unread:
                if require_terminal:
                    raise
                # Unread evidence ends nothing; the record keeps its state.
                print(unread.detail, file=sys.stderr)
                ended = False
            if ended:
                # The task ran in that window. Its harness or its server has
                # ended, so nothing remains to complete it.
                closed_at = time.time()
                record.update(state="failed", completion={"at": closed_at, "outcome": "failed"},
                              failure={"reason": "controller-ended", "detail": ""})
                if self.closure_proved(seen):
                    record["terminal_closed_at"] = closed_at
                self.write(record)
        return record

    def observe_worker(self, record):
        pending = record["state"] == "cancelling"
        try:
            state = self.worker_call(record, "status")["state"]
            states = WORKER_CANCEL_STATES if pending else WORKER_LAUNCH_STATES
            if state not in states:
                raise Refusal("worker-identity-unread")
        except (Refusal, OSError, subprocess.TimeoutExpired) as error:
            if not pending:
                raise
            key = error.reason if isinstance(error, Refusal) else type(error).__name__
            observation = {"state": "unreadable", "reason": key}
            if isinstance(error, Refusal) and error.detail.startswith("cause="):
                observation["cause"] = error.detail.removeprefix("cause=")
            record["worker_observation"] = observation
            return
        if pending:
            record["worker_observation"] = {"state": state}
        elif state in WORKER_PROCESS_STATES:
            record["state"] = state

    def worker_binding(self, record, *, unbound=False):
        binding = record.get("worker")
        if (not isinstance(binding, dict) or not isinstance(binding.get("row"), str)
                or not binding["row"] or not isinstance(binding.get("assignment"), str)
                or not binding["assignment"] or record.get("terminal") is not None
                or not unbound and (not isinstance(binding.get("provider"), str) or not binding["provider"])):
            raise Refusal("worker-identity-unread")
        return binding

    def worker_call(self, record, action, payload=None, *, unbound=False):
        worker = self.worker_binding(record, unbound=unbound)
        env = {"PATH": self.env["PATH"], "LC_ALL": "C"}
        if "LANE_HOST_SSH_INVENTORY" in os.environ:
            env["LANE_HOST_SSH_INVENTORY"] = os.environ["LANE_HOST_SSH_INVENTORY"]
        command = [
            str(WORKER_PROVIDER), "task", action, "--item", worker["row"],
            "--task-id", record["id"], "--assignment", worker["assignment"],
        ]
        if not unbound:
            command.extend(("--provider", worker["provider"]))
        answer = self.run(command, input=payload, check=False, env=env)
        if answer.returncode:
            raise worker_refusal(answer, action)
        try:
            reply = json.loads(answer.stdout)
            provider = reply["provider"]
            if (reply["protocol"] == "worker-task-v1" and reply["item"] == record["id"]
                    and reply["assignment"] == worker["assignment"] and isinstance(reply["state"], str)
                    and isinstance(provider, str) and provider
                    and (unbound or worker["provider"] == provider)):
                return reply
        except (ValueError, TypeError, KeyError):
            pass
        raise Refusal("worker-identity-unread")

    def launch_worker(self, args):
        if args.browser or args.desktop or args.write or args.account is not None or args.cwd is not None or args.short:
            raise Refusal("worker-desktop-options")
        parent = Session(self.home)
        with parent.locked(), self.locked():
            if not (parent.status(reconcile=False) or {}).get("live"):
                raise Refusal("session-not-running")
            result = Path(args.result_file).resolve()
            protected = (self.path.parent.parent, (Path(self.home) / "tmp/scratch").resolve())
            if any(result == root or root in result.parents for root in protected):
                raise Refusal("worker-result-destination")
            target = result.parent.stat()
            if not stat.S_ISDIR(target.st_mode):
                raise Refusal("worker-result-destination")
            record = {
                "v": 2, "id": self.path.stem, "home": self.home, "name": args.name,
                "harness": args.harness, "model": args.model, "effort": args.effort,
                "worker": {"row": args.worker, "assignment": uuid.uuid4().hex},
                "state": "launching", "completion": None, "cleanup": None, "terminal": None,
                "result_path": str(result), "result_parent": [target.st_dev, target.st_ino],
            }
            observed = self.worker_call(record, "status", unbound=True)
            limit = observed.get("limit")
            if observed["state"] != "absent" or type(limit) is not int or limit <= 0:
                raise Refusal("worker-identity-unread")
            payload = worker_payload(args, limit)
            record["worker"]["limit"] = limit
            record["worker"]["provider"] = observed["provider"]
            self.write(record)
            started = self.worker_call(record, "launch", payload)
            if started["state"] not in WORKER_PROCESS_STATES:
                raise Refusal("worker-identity-unread")
            record.update(state=started["state"], launched_at=time.time())
            self.write(record)
            return record

    def launch(self, args):
        if args.worker is not None:
            return self.launch_worker(args)
        # The window list tells the live session from a helper by this name.
        if args.name.casefold() == SESSION_NAME:
            raise Refusal("name-reserved", "fix=launch the task under another --name")
        parent = Session(self.home)
        with parent.locked():
            controller = parent.controller()
            if not controller:
                raise Refusal("session-not-running")
            terminal = controller["terminal"]
            task_file = named_path(args.task_file)
            result = Path(args.result_file).resolve()
            inputs = [named_path(path) for path in args.input]
            added = [unfollowed(path) for path in args.write if named_path(path, folder=True)]
            try:
                cwd = str(Path(args.cwd).resolve(strict=True)) if args.cwd else self.home
            except OSError as error:
                raise Refusal("cwd-unavailable", "resolve cwd " + repr(args.cwd) + ": " + str(error)) from error
            if args.cwd == "" or not Path(cwd).is_dir() or not os.access(cwd, os.X_OK):
                raise Refusal("cwd-unavailable", cwd)
            # Orch judges each link on the way from these names to the places used here.
            named = list(zip(map(unfollowed, [args.task_file, args.result_file, *args.input, *filter(None, [args.cwd])]),
                             [task_file, str(result), *inputs, cwd]))
            # Results outlive scratch cleanup; the caller selects their home.
            scratch_root = Path(self.home) / "tmp/scratch"
            scratch_root.mkdir(parents=True, exist_ok=True)
            scratch_root = scratch_root.resolve(strict=True)
            if result == scratch_root or scratch_root in result.parents:
                raise Refusal("result-in-scratch")
            scratch = Path(tempfile.mkdtemp(prefix="task-", dir=scratch_root)).resolve()
            profile = scratch / "browser" if args.browser else None
            record = {"v": 1, "id": self.path.stem, "home": self.home, "name": args.name,
                      "state": "launching", "task_file": task_file, "cwd": cwd,
                      "inputs": inputs,
                      "result_path": str(result), "scratch": str(scratch),
                      "browser_profile": str(profile) if profile else None,
                      "browser_port": 0 if profile else None,
                      "server_pid": controller["server_pid"],
                      "server_started_at": controller["server_started_at"],
                      "terminal": None, "completion": None, "cleanup": None}
            recorded = False
            try:
                self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                with self.path.open("x") as stream:
                    recorded = True
                    json.dump(record, stream)
                if profile:
                    profile.mkdir(mode=0o700)
                    (scratch / "downloads").mkdir(mode=0o700)
                with self.locked():
                    scripts = Path(__file__).resolve().parents[1]
                    brief = ("Read the task file " + json.dumps(task_file) + ". Write the requested Output to "
                             + json.dumps(str(result)) + ". Your absolute scratch directory is "
                             + json.dumps(str(scratch)) + ". "
                             + "Additional inputs: " + json.dumps(inputs) + ". "
                             + (f"Use {shlex.quote(str(scripts / 'jarvis-browser'))} with JARVIS_BROWSER_PROFILE "
                                "and JARVIS_BROWSER_PORT for this task's browser. " if profile else "")
                             + "After writing the result, record completion with "
                             + shlex.join([str(scripts / "task"), "complete",
                                           "--home", self.home, "--id", self.path.stem,
                                           "--outcome", "succeeded"]) + ".")
                    chosen = json.loads(self.backend("task-model", args.harness, args.model, args.effort,
                                                     self.home).stdout)
                    account, reading = self.account(chosen, args, parent.fleet(), scratch)
                    problem = setup_problem(chosen["harness"], account)
                    if problem:
                        raise Refusal("harness-setup-pending", "fix=" + problem)
                    record.update(harness=chosen["harness"], model=chosen["model"] or "native-default",
                                  account=account, reading=reading, effort=chosen["effort"])
                    if not shutil.which(chosen["harness"], path=self.env["PATH"]):
                        raise Refusal("app-missing", chosen["harness"])
                    env = {"JARVIS_TASK_ID": record["id"], "JARVIS_BASH": BASH, "JARVIS_TASK_SCRATCH": str(scratch),
                           "JARVIS_BROWSER_PROFILE": str(profile) if profile else ""}
                    if profile:
                        env["JARVIS_BROWSER_PORT"] = "0"
                        env["JARVIS_BROWSER_DOWNLOADS"] = str(scratch / "downloads")
                        if "JARVIS_BROWSER_CLASS" in os.environ:
                            env["JARVIS_BROWSER_CLASS"] = os.environ["JARVIS_BROWSER_CLASS"]
                    # Only Linux has the wrapper.
                    view = (self.protection(record, chosen, args, added, named, terminal)
                            if sys.platform == "linux" else {})
                    protected = view.get("confinement", {}).get("state") == "confined"
                    if protected:
                        env.update(view["env"])
                        brief += (" You run protected: you see the system's programs, your account and the folders named here"
                                  " and nothing else of this user's. If you need a path that is missing, name it in the"
                                  " Output and record the outcome failed.")
                    if not protected or args.desktop or args.browser:
                        env.update({name: os.environ[name] for name in DESKTOP_DISPLAY if name in os.environ})
                    brief_file = scratch / "brief.txt"
                    brief_file.write_text(brief)
                    # Nobody is at the pane: the task runs at the full bypass
                    # with no question tool, its account's home trusting its
                    # directory before the window opens.
                    intent = {"harness": chosen["harness"], "account": account, "cwd": cwd,
                              "model": chosen["model"] or None, "effort": chosen["effort"] or None,
                              "permission": "bypass", "question_tool": "off",
                              "brief": {"kind": "file", "path": str(brief_file)}, "env": env}
                    if view.get("grants"):
                        intent["grants"] = view["grants"]
                    if protected:
                        # The grants name the prepared home, whichever
                        # folder the harness keeps it in.
                        del intent["account"]
                        intent["env_remove"] = view["env_remove"]
                        intent.update(home=view["home"], program=view["program"])
                        if chosen["harness"] == "copilot":
                            intent["session_id"] = record["id"]
                    intent_file = scratch / "intent.json"
                    intent_file.write_text(json.dumps(intent))
                    self.launched.parent.mkdir(mode=0o700, exist_ok=True)
                    # A task opens beside the controller, on its host.
                    where, host = controller["seat"].task_place(terminal)
                    opened, code, refusal, errors = self.runtime(
                        "launch", "--intent", intent_file, "--record", self.launched, *where,
                        "--window-name", args.name, host=host)
                    if refusal == "hc-program-exited":
                        # A Herdr launch reads the harness that ended before
                        # it drew as its own refusal; a tmux one reads it below.
                        raise Refusal("native-exited", errors.strip())
                    if refusal == "launch-unconfined":
                        # That line names the grants the intent lacks, the
                        # record why this task has none.
                        why = view["confinement"]
                        errors += "cause=" + why["cause"] + " " + (why.get("detail") or "")
                    if code:
                        raise Refusal("launch-refused", errors.strip())
                    record["terminal"] = controller["seat"].task_terminal(terminal, opened["pane"])
                    self.write(record)
                    if record["terminal"]["server"] != terminal["server"]:
                        raise Refusal("launch-refused", "server-mismatch server=" + record["terminal"]["server"])
                    # A started harness can still stop on a first-run, trust
                    # or selection dialog, or a sign-in or usage wall, or end
                    # before it draws. A reading that failed decides nothing
                    # and is taken again. The last read must finish inside the
                    # bound, so the refusal keeps its screen. A screen that
                    # settles nothing, such as a Pi dialog drawn in place of
                    # its composer, is ready once the harness recorded the
                    # brief as its user turn: every setup screen stands before
                    # that turn, and the task's own
                    # completion waits on this lock.
                    while True:
                        try:
                            seen, unread = self.inspected(), ""
                        except Refusal as failed:
                            seen, unread = None, failed.detail
                        if seen:
                            state = seen["state"]["state"]
                            if self.ended(seen) or (state == "exited" and seen.get("harness_process")):
                                raise Refusal("native-exited", "\n".join(seen["screen_tail"]))
                            if seen["pane"]["reading"] != "live":
                                seen, unread = None, seen["pane"].get("cause", "")
                            elif state in ("idle", "working") or (state == "unjudged" and self.briefed(brief_file)):
                                break
                        if self.deadline - time.monotonic() < 1:
                            if not seen:
                                raise Refusal("terminal-unread", unread)
                            raise Refusal("harness-not-ready", "fix=open " + chosen["harness"] + " once on account "
                                          + account + ", finish the screen below, then launch the task again\n"
                                          + "\n".join(seen["screen_tail"]))
                        time.sleep(0.1)
                    record.update(state="running", launched_at=time.time())
                    self.write(record)
                    return record
            except BaseException as failure:
                record.update(state="failed", completion={"at": time.time(), "outcome": "failed"},
                              failure={"reason": failure.reason if isinstance(failure, Refusal) else type(failure).__name__,
                                       "detail": failure.detail if isinstance(failure, Refusal) else str(failure)},
                              cleanup={"state": "pending"})
                # Rollback owns a separate cleanup budget. Unknown ownership
                # keeps scratch.
                self.deadline = time.monotonic() + ROLLBACK_SECONDS
                try:
                    if recorded:
                        self.write(record)
                    if self.launched.exists():
                        self.close_window(record)
                    self.retire_launch()
                    self.stop_browser(record)
                    shutil.rmtree(scratch)
                    record["cleanup"] = {"at": time.time(), "state": "done"}
                except (Refusal, OSError, ValueError, subprocess.TimeoutExpired) as teardown:
                    record["cleanup"]["reason"] = teardown.reason if isinstance(teardown, Refusal) else type(teardown).__name__
                    if isinstance(teardown, Refusal) and teardown.detail:
                        record["cleanup"]["detail"] = teardown.detail
                if recorded:
                    try:
                        self.write(record)
                    except OSError as write_error:
                        print("jarvis-task: record=write-failed id=" + self.path.stem
                              + " cause=" + type(write_error).__name__, file=sys.stderr)
                raise

    def protection(self, record, chosen, args, added, named, terminal):
        """What the wrapper lets the task reach, as orch answers for the
        paths the launch names, recorded with the cause where this computer
        cannot protect the task."""
        self.own.mkdir(mode=0o700, parents=True)
        result = Path(record["result_path"])
        # A task whose launch names no folder only reads the home it starts in.
        work = [record["cwd"]]
        request = self.private / "request.json"
        writable = [str(result.parent), *(work if args.cwd else [])]
        request.write_text(json.dumps({
            "harness": chosen["harness"], "account": record["account"], "model": chosen["model"] or None,
            "cwd": record["cwd"], "private": str(self.private), "own": str(self.own),
            "records": str(self.path.parents[2]),
            "scratch": record["scratch"], "session_id": record["id"],
            "writable": writable, "added": added, "named": named, "skills": str(SKILLS),
            # The brief names this package's own command, and its record.
            "readable": [*work, record["task_file"], *record["inputs"], str(SKILLS), str(self.path)],
            "terminal": terminal["server"] if terminal["host"] == "tmux" else None,
            "desktop": args.desktop or args.browser, "browser": args.browser}))
        detail = ""
        try:
            answer = self.run([str(ORCH_RUNTIME), "task-launch", str(request)], check=False, env=dict(os.environ),
                              timeout=(self.deadline - time.monotonic()) / 2)
            detail = answer.stderr.strip()
            packet = json.loads(answer.stdout.splitlines()[-1])
            if isinstance(packet, dict) and isinstance(refused := packet.get("refusal"), dict):
                # Orch's own fields and repair, without a setting's value.
                fields = {name: value for name, value in refused.get("fields", []) if name != "value"}
                fix = fields.pop("fix", "correct " + fields.get("key", "the input") + " and launch the task again")
                raise Refusal("grant-project-input", " ".join(
                    name + "=" + str(value) for name, value in
                    {**fields, "grant-cause": refused.get("key", "grants-unread"), "fix": fix}.items()))
            view = packet["result"]
            if "refused" in view:
                # A person named that folder, or closed the network.
                raise Refusal(view["refused"]["key"], view["refused"]["detail"])
            state = view["confinement"]["state"]
            if state != "confined" and (state != "unconfined" or not view["confinement"].get("cause")):
                raise ValueError("unreadable task confinement")
        except (OSError, subprocess.TimeoutExpired, LookupError, TypeError, ValueError) as unread:
            if b"setup-building" in (getattr(unread, "stderr", None) or b""):
                # The build outlives this call, and the next launch finds it.
                raise Refusal("orch-building", "fix=launch the task again once orch is built") from unread
            if not any(line.startswith("orch-runtime: setup-required ") for line in detail.splitlines()):
                cause = ("no answer in %d seconds" % unread.timeout if isinstance(unread, subprocess.TimeoutExpired)
                         else detail.rsplit("\n", 1)[-1] or str(unread) or type(unread).__name__)
                raise Refusal("grant-project-input", f"grant-cause=grants-unread cause={cause} "
                              "fix=repair what the cause names and launch the task again") from unread
            # Each other end of the download can pass with the next launch.
            fetch = re.search(r"^orch-runtime-fetch: fetch-unavailable cause=(\S+)(?: tool=(\S+))?", detail, re.M)
            if not fetch or fetch[1] not in ("tool-missing", "platform-unsupported", "no-published-artifact"):
                raise Refusal("grant-project-input", f"grant-cause=grants-unread cause={fetch[1] if fetch else 'unread'} "
                              "fix=orch's program is not there yet: launch the task again, "
                              "and run orch's setup if it fails again") from unread
            # An unbuilt orch tells of this computer only where no task can
            # write the packages it builds from or a place for its tools.
            tools = [Path(self.home, entry, fetch[2] or "gh") for entry in os.get_exec_path()]
            packages = [SKILLS, *(entry.resolve() for entry in SKILLS.iterdir()),
                        *(path for tool in tools for path in (tool, tool.resolve()))]
            # The account folders are from agent-runtime's Harness::home_writes.
            names = {"claude": ("projects", "sessions", "shell-snapshots", "session-env", "file-history",
                                "plans", "tasks", "todos", "paste-cache", "telemetry"),
                     "copilot": ("session-state",)}.get(chosen["harness"], ("",))
            account = [Path(record["account"], name) for name in names]
            for folder in map(Path, (*writable, *added, record["scratch"], self.own, *account)):
                folder = folder.resolve()
                if place := next((place for place in packages
                                  if folder in (place, *place.parents) or place in folder.parents), None):
                    raise Refusal("grant-project-input", f"path={place} grant-cause=grants-unread "
                                  "fix=run orch's setup in the home's own session") from unread
            if not args.browser:
                # Orch alone makes the closed network, so only its answer
                # starts a task where that network is set.
                setting = self.run([BASH, str(ORCH_RUNTIME.with_name("orch-env")), "ORCH_LANE_NETWORK", ""],
                                   check=False, env=dict(os.environ))
                if setting.returncode:
                    raise Refusal("grants-unread", "ORCH_LANE_NETWORK could not be read and orch gave no answer"
                                  " for this start: " + setting.stderr.strip()) from unread
                if setting.stdout != "\n":
                    raise Refusal("grants-unread", "ORCH_LANE_NETWORK is set and orch gave no answer"
                                  " for this start: " + detail) from unread
            view = {"confinement": {"state": "unconfined", "cause": "grants-unread", "detail": detail}}
        # Each folder a mount needs stands before the window opens, and none is made before orch judged its path.
        result.parent.mkdir(parents=True, exist_ok=True)
        record["confinement"] = view["confinement"]
        self.write(record)
        return view

    def briefed(self, brief_file):
        """Whether the harness wrote BRIEF_FILE's text as a user turn in the
        session file its launch bound: agent-runtime's read, which types
        nothing. An unread answer is no turn, so the launch reads again."""
        try:
            read, code, _, _ = self.reply("deliver", "--record", self.launched, "--file", brief_file,
                                          "--no-paste", "--turns-before", "0", "--bound-secs", "0",
                                          timeout_answers=True)
        except (Refusal, subprocess.TimeoutExpired):
            return False
        return code == 0 and read["delivery"] == "confirmed"

    def account(self, chosen, args, fleet, scratch):
        """The account the task spends and how it was read: agent-runtime's
        one judge asked once."""
        pick = ["accounts", "pick", "--harness", chosen["harness"], "--record", fleet]
        if chosen["model"]:
            pick += ["--native-model", chosen["model"]]
        self.env = environment(chosen["harness"], policy=True)
        if args.account:
            pick += ["--account", args.account]
        if args.account or chosen["harness"] == "pi":
            # The local keyed route checks the Pi root a task actually
            # spends, including for Pi's native Codex OAuth. The judge
            # takes a ready key and the task records it as unmeasured.
            # The check reads the window's names, which hold no provider
            # key, at this process's current values. The window takes its
            # server's values, fixed when the server started: they match
            # these when the task is launched from the managed session
            # inside that server, and may differ when it is launched from
            # elsewhere.
            window = scratch / "window-env.json"
            window.write_text(json.dumps(self.env))
            pick += ["--admit-unbilled", window]
        # A short task admits an account's room up to its wall, and on a named
        # account is judged on its projected wall, as the chooser judges every
        # account; a full task on a named account is judged on its reading.
        if args.short:
            pick += ["--max-pct", "100"] + (["--projected"] if args.account else [])
        result, code, refusal, errors = self.runtime(*pick)
        if "--admit-unbilled" in pick:
            # The task reads its scratch, and never the caller's environment.
            window.unlink()
        sys.stderr.write(errors)
        if code or (result or {}).get("answer") != "lane":
            answer = (result or {}).get("answer") or refusal or "unjudged"
            raise Refusal("account-" + answer, json.dumps((result or {}).get("record"), separators=(",", ":")))
        return result["record"]["config_dir"], result["record"].get("scope", "measured")

    def in_front(self, record):
        """Whether RECORD's window is the current window of its tmux session."""
        # Only a closed current window leaves tmux to pick the next one; any
        # other the owner chose stays. Focus is presentation, so an unread
        # answer moves nothing.
        terminal = record["terminal"]
        # A Herdr terminal is attached on its own, never chosen by a session.
        if not terminal or terminal.get("host") == "herdr":
            return False
        shown = self.tmux("display-message", "-p", "-t", terminal["pane"], "#{window_active}",
                          socket=terminal["server"], check=False)
        return shown.returncode == 0 and shown.stdout.strip() == "1"

    def close_window(self, record):
        """The task's harness ended and its window closed by agent-runtime's
        stop, where its window still stands on its server, or where a
        reading does not prove it closed."""
        if self.closure_proved(self.inspected()):
            return
        front = self.in_front(record)
        stopped, code, _, errors = self.runtime("stop", "--record", self.launched)
        if not code and stopped["window"].get("cause") == "hc-program-mismatch":
            # The terminal stands under another program: nothing here may
            # close it, so the record keeps naming it for the owner.
            terminal = record["terminal"]
            raise Refusal("hc-program-mismatch", "fix=close Herdr terminal " + terminal["pane"] + " on core "
                          + terminal["server"] + "; its task harness is lost")
        if code or stopped["window"]["close"] == "unreadable":
            raise Refusal("terminal-unread", errors.strip() or json.dumps(stopped["window"]))
        # A closed current window leaves tmux to pick the next one, which can
        # be another task's: the live controller's window takes the front.
        # Focus is presentation, so an unread controller closes the task all
        # the same and selects nothing.
        if not front:
            return
        terminal = record["terminal"]
        try:
            controller = Session(self.home).controller()
        except (Refusal, OSError, ValueError, subprocess.TimeoutExpired):
            return
        live = (controller or {}).get("terminal")
        if live and live["server"] == terminal["server"] and controller["server_pid"] == record["server_pid"]:
            self.tmux("select-window", "-t", live["window"], socket=terminal["server"], check=False)

    def stop_browser(self, record):
        # A browser started in its own session can outlive the task window
        # and write its profile back into scratch after cleanup.
        if record["browser_profile"]:
            env = dict(self.env, JARVIS_BROWSER_PROFILE=record["browser_profile"], JARVIS_BROWSER_PORT="0")
            stopped = self.run([sys.executable, "-I", "-B", str(Path(__file__).resolve().parents[1] / "jarvis-browser"),
                                "--stop"], check=False, env=env)
            if stopped.returncode:
                raise Refusal("browser-running", stopped.stderr.strip())

    def complete(self, outcome):
        with self.locked():
            record = self.read()
            if record["v"] == 2:
                if record["state"] == "cancelling":
                    raise Refusal("worker-cancel-pending")
                return self.finish_worker(record, outcome)
            if record["completion"] is None:
                # The task can leave a link there, which leads to another file than its own.
                result = Path(record["result_path"])
                if outcome == "succeeded" and not (result.resolve() == result and result.is_file()):
                    raise Refusal("result-missing")
                if INSIDE:
                    self.report_outcome(outcome)
                    self.fold_outcome(record)
                else:
                    record.update(state="completed", completion={"at": time.time(), "outcome": outcome})
                    self.write(record)
            return record if INSIDE else self.tear_down(record)

    def tear_down(self, record):
        """End the completed task's browser, scratch and window."""
        if not record["cleanup"]:
            # A refused teardown leaves the cleanup unset, so a retry runs
            # it on the recorded outcome. A failed task's scratch stays
            # for inspection; `cleanup` removes it. The record is written
            # before the window closes: a task completing from its own
            # window ends with it.
            outcome = record["completion"]["outcome"]
            self.stop_browser(record)
            if (record.get("confinement") or {}).get("state") == "confined" and record.get("terminal_closed_at") is None:
                # A protected harness keeps its caches in the scratch and
                # writes them until it ends.
                self.close_window(record)
                record["terminal_closed_at"] = time.time()
                self.write(record)
            if outcome == "succeeded" and Path(record["scratch"]).exists():
                shutil.rmtree(record["scratch"])
            record["cleanup"] = {"at": time.time(), "state": "done" if outcome == "succeeded" else "kept"}
            self.write(record)
        if self.launched.exists() and record["cleanup"]["state"] in ("done", "kept"):
            if record.get("terminal_closed_at") is None:
                try:
                    self.close_window(record)
                except BaseException:
                    record["cleanup"] = None
                    self.write(record)
                    raise
                # A retry can retire the launch once the closure is durable.
                record["terminal_closed_at"] = time.time()
                self.write(record)
            self.retire_launch()
        return record

    def finish_worker(self, record, outcome):
        if record["completion"] is None:
            if outcome == "succeeded":
                reply = self.worker_call(record, "result")
                limit = record["worker"]["limit"]
                try:
                    encoded = reply["data"]
                    if reply["state"] != "result" or len(encoded) > ((limit + 2) // 3) * 4:
                        raise ValueError
                    data = base64.b64decode(encoded, validate=True)
                    if len(data) > limit:
                        raise ValueError
                except (ValueError, TypeError, KeyError):
                    raise Refusal("worker-result-unreadable") from None
                self.publish_worker_result(record, data)
            record.update(state="completed", completion={"at": time.time(), "outcome": outcome})
            self.write(record)
        if not record["cleanup"]:
            record["cleanup"] = self.close_worker(record)
            self.write(record)
        return record

    def close_worker(self, record):
        reply = self.worker_call(record, "close")
        if reply["state"] not in ("closed", "absent"):
            raise Refusal("worker-identity-unread")
        return {"at": time.time(), "state": "done"}

    @staticmethod
    def publish_worker_result(record, data):
        destination = Path(record["result_path"])
        directory = os.open(destination.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            reading = os.fstat(directory)
            if [reading.st_dev, reading.st_ino] != record["result_parent"]:
                raise Refusal("worker-result-destination")
            staged = ".task-result-" + uuid.uuid4().hex
            fd = os.open(staged, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=directory)
            try:
                with os.fdopen(fd, "wb") as stream:
                    stream.write(data)
                    stream.flush()
                    os.fsync(stream.fileno())
                os.replace(staged, destination.name, src_dir_fd=directory, dst_dir_fd=directory)
                os.fsync(directory)
            finally:
                try:
                    os.unlink(staged, dir_fd=directory)
                except FileNotFoundError:
                    pass
        finally:
            os.close(directory)

    def cancel(self):
        with self.locked():
            record = self.read()
            if record["v"] != 2:
                raise Refusal("worker-task-required")
            if record["completion"] is not None:
                return self.finish_worker(record, record["completion"]["outcome"])
            record["state"] = "cancelling"
            self.write(record)
            cleanup = self.close_worker(record)
            record.update(state="completed", cleanup=cleanup,
                          completion={"at": time.time(), "outcome": "cancelled"})
            self.write(record)
            return record

    def cleanup(self, *, expired_before=None):
        with self.locked():
            automatic = expired_before is not None
            record = self.read(require_terminal=automatic)
            completion = record["completion"]
            done = record["cleanup"] and record["cleanup"]["state"] == "done"
            if automatic and completion and completion.get("reported") and not record["cleanup"]:
                # The task recorded its outcome and could not end its own
                # window. A failed one's scratch keeps its time to be read.
                self.tear_down(record)
                return record if record["cleanup"]["state"] == "done" else None
            if automatic and (record["v"] != 1 or not completion or done or completion["outcome"] != "failed"):
                return None
            if completion is None:
                raise Refusal("task-not-completed")
            if record["v"] == 2:
                return self.finish_worker(record, completion["outcome"])
            if not done:
                has_launch = self.launched.exists()
                scratch = Path(record["scratch"])
                if automatic:
                    closed_at = record.get("terminal_closed_at")
                    if closed_at is None:
                        if not has_launch:
                            return record
                        seen = self.inspected()
                        if not self.ended(seen, require_read=True):
                            return record
                        if not self.closure_proved(seen):
                            # The stop proves the closure (already gone) or
                            # refuses a terminal still standing, by name and
                            # with no stamp.
                            self.close_window(record)
                        closed_at = time.time()
                        record["terminal_closed_at"] = closed_at
                        self.write(record)
                    # A legacy controller-ended stamp can predate actual absence.
                    controller_ended = (record.get("failure") or {}).get("reason") == "controller-ended"
                    age_from = closed_at if controller_ended else completion["at"]
                    if age_from > expired_before:
                        return None
                result = Path(record["result_path"])
                contains_result = result == scratch or scratch in result.parents
                if not contains_result:
                    resolved_scratch, resolved_result = scratch.resolve(), result.resolve()
                    contains_result = resolved_result == resolved_scratch or resolved_scratch in resolved_result.parents
                if contains_result:
                    raise Refusal("result-in-scratch", str(result))
                if has_launch and not automatic:
                    self.close_window(record)
                self.stop_browser(record)
                if scratch.exists():
                    shutil.rmtree(scratch)
                self.retire_launch()
                record["cleanup"] = {"at": time.time(), "state": "done"}
                self.write(record)
            return record

    @classmethod
    def cleanup_expired(cls, home, now):
        tasks = Session(home).path.parent / "tasks"
        try:
            paths = sorted(tasks.iterdir())
        except FileNotFoundError:
            paths = []
        cleaned, kept, failed = [], [], False
        for path in paths:
            if path.suffix != ".json":
                continue
            try:
                task = cls(home, path.stem)
                record = task.cleanup(expired_before=now - FAILED_SCRATCH_SECS)
                if record is not None:
                    cleanup = record["cleanup"]
                    (cleaned if cleanup and cleanup["state"] == "done" else kept).append(task.path.stem)
            except TASK_ERRORS as error:
                if isinstance(error, Refusal) and error.reason == "terminal-unread":
                    kept.append(path.stem)
                report_failure(error, path.stem)
                failed = True
        return {"cleaned": cleaned, "kept": kept}, int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    verbs = parser.add_subparsers(dest="verb", required=True)
    launch = verbs.add_parser("launch")
    launch.add_argument("--name", required=True)
    launch.add_argument("--task-file", required=True)
    launch.add_argument("--result-file", required=True)
    launch.add_argument("--input", action="append", default=[])
    launch.add_argument("--cwd", help="Existing task working directory; defaults to Jarvis home")
    launch.add_argument("--harness", choices=("claude", "codex", "copilot", "pi"), required=True)
    launch.add_argument("--model", required=True)
    launch.add_argument("--effort", default="high")
    launch.add_argument("--account")
    launch.add_argument("--browser", action="store_true")
    launch.add_argument("--desktop", action="store_true",
                        help="Let a protected task use the owner's screen; --browser includes it")
    launch.add_argument("--write", action="append", default=[], metavar="PATH",
                        help="One more folder a protected task may write; repeatable")
    launch.add_argument("--worker", metavar="ROW", help="Explicit worker-host inventory row")
    launch.add_argument("--short", action="store_true",
                        help="A task of a few minutes: the account pick admits room up to the wall"
                             " (accounts pick --max-pct 100). The seat reserve and the projected wall still apply.")
    complete = verbs.add_parser("complete")
    complete.add_argument("--outcome", choices=OUTCOMES, required=True)
    cleanup = verbs.add_parser("cleanup")
    target = cleanup.add_mutually_exclusive_group(required=True)
    target.add_argument("--id")
    target.add_argument("--expired", action="store_true", help="clean failed desktop tasks at least 72 hours old")
    for verb in (launch, complete, verbs.add_parser("cancel"), cleanup, verbs.add_parser("status")):
        verb.add_argument("--home", required=True)
        if verb not in (launch, cleanup):
            verb.add_argument("--id", required=True)
    args = parser.parse_args()
    task = None
    try:
        if args.verb == "cleanup" and args.expired:
            record, code = Task.cleanup_expired(args.home, time.time())
            print(json.dumps(record, separators=(",", ":")))
            return code
        task = Task(args.home, str(uuid.uuid4()) if args.verb == "launch" else args.id)
        if args.verb == "launch":
            record = task.launch(args)
        elif args.verb == "complete":
            record = task.complete(args.outcome)
        elif args.verb == "cleanup":
            record = task.cleanup()
        elif args.verb == "cancel":
            record = task.cancel()
        else:
            with task.locked():
                record = task.read(inspect_worker=True)
        print(json.dumps(record, separators=(",", ":")))
        return 0
    except TASK_ERRORS as error:
        report_failure(error, task.path.stem if task else None)
        return 1


if __name__ == "__main__":
    sys.exit(main())
